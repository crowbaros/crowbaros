// SPDX-License-Identifier: MIT
//! Client for Base's root helper service (`crowbar-root-helper`).
//!
//! Off the desktop, or with Fulcrum away, the root helper takes the person's
//! own act only with their password. A front end that may ask the person for it
//! registers a [`PasswordSource`] once with [`set_password_source`], as the
//! `crowbar` command does for its controlling terminal. Any other caller is
//! told the act needs a terminal, and nothing runs.

use crate::error::{ActionError, ErrorKind};
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_from_proc_cgroup_bytes_under, is_valid_thread_cgroup_name,
};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{
    BeginError, Exchange, MAX_REPLY_FRAME, OutputStream, RootAct, RootErrorCode, RootReply, RootRequest, UpdateAnswer,
    UpdateRequest, UpdateTurn, password_frame, resolve_socket_path,
};
use crowbar_ipc::secret::Secret;
use serde_json::Value;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub use crowbar_ipc::root_helper::{
    ENV_THREAD_ID, batch_failure, if_no_update_waits, refusal_of_an_install, waits_for_an_update, without_its_batch,
};

/// What the person gave when asked for their password.
#[derive(Debug)]
pub enum PasswordAnswer {
    /// The password typed, ended by Enter.
    Password(Secret),
    /// The person pressed `Ctrl+C`, or `Ctrl+D` on an empty line, or the
    /// terminal closed.
    Cancelled,
    /// The program has no controlling terminal to ask at.
    NoTerminal,
    /// The root helper spoke, or hung up, before the person finished: its
    /// own word, such as that it gave up waiting, ends the prompt.
    HelperSpoke,
    /// A signal from elsewhere came while the prompt waited.
    Interrupted,
}

/// How a wait for the root helper's answer ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// The root helper spoke, or hung up.
    Helper,
    /// The person pressed `Ctrl+C`, or the terminal went.
    Cancelled,
    /// A caught signal came.
    Signal,
}

/// Where a caller takes the person's password when the root helper asks for
/// it, held for one exchange.
pub trait PasswordPrompt {
    /// Asks for the password for `act`, saying whether the last was wrong,
    /// while watching `helper`, the root helper's socket.
    fn ask(&mut self, act: &str, account: &str, wrong: bool, helper: BorrowedFd<'_>) -> PasswordAnswer;
    /// Waits for the root helper's next word on `helper` while the prompt
    /// holds the terminal: until it speaks, the person cancels, or a
    /// signal comes.
    fn wait_for_helper(&mut self, _helper: BorrowedFd<'_>) -> Waited {
        Waited::Helper
    }
    /// The exchange is over, or the root helper spoke: put the terminal back.
    fn done(&mut self) {}
}

/// A front end's factory for per-exchange [`PasswordPrompt`] handles.
pub trait PasswordSource: Send + Sync {
    /// Creates a fresh prompt for one exchange with the root helper.
    fn prompt(&self) -> Box<dyn PasswordPrompt>;
}

static PASSWORD_SOURCE: OnceLock<Box<dyn PasswordSource>> = OnceLock::new();

/// Registers the front end's [`PasswordSource`] for asking the person for
/// their password when the root helper takes it, off the desktop or with
/// Fulcrum away. The `crowbar` command registers its controlling terminal;
/// an app registers none.
pub fn set_password_source(source: Box<dyn PasswordSource>) {
    let _ = PASSWORD_SOURCE.set(source);
}

struct NoPasswordPrompt;

impl PasswordPrompt for NoPasswordPrompt {
    fn ask(&mut self, _act: &str, _account: &str, _wrong: bool, _helper: BorrowedFd<'_>) -> PasswordAnswer {
        PasswordAnswer::NoTerminal
    }
}

fn interrupted() -> ActionError {
    ActionError::permission_denied("Cancelled by a signal at the password. Nothing more ran.")
}

fn no_terminal() -> ActionError {
    ActionError::unavailable(
        "This act as root takes the person's password at a terminal, since it was not asked on the desktop, and this program has none. Nothing ran.",
    )
}

const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns the default root helper socket path (or `CROWBAR_ROOT_HELPER_SOCKET`
/// when set and non-empty).
pub fn default_socket_path() -> PathBuf {
    resolve_socket_path()
}

/// Reads `CROWBAR_THREAD_ID` from the process environment, treating empty as unset.
pub fn thread_id_from_env() -> Option<String> {
    std::env::var(ENV_THREAD_ID).ok().filter(|s| !s.is_empty())
}

/// Why nobody can say which thread a process belongs to, or whether it is the
/// person's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnknownCaller {
    StartedByBus,
    Unreadable,
}

/// The thread a process belongs to, or `None` for the person's own. Its
/// control group says, which it cannot leave, and `named` in its environment
/// only where that group is no thread's.
pub(crate) fn thread_of(named: Option<String>, cgroup: &[u8]) -> Result<Option<String>, UnknownCaller> {
    let named = named.filter(|thread| !thread.is_empty());
    if named
        .as_deref()
        .is_some_and(|thread| !is_valid_thread_cgroup_name(thread))
    {
        return Err(UnknownCaller::Unreadable);
    }
    match caller_from_proc_cgroup_bytes_under(cgroup, DEFAULT_LEVER_CGROUP_PATH) {
        CgroupCaller::Thread(thread) => Ok(Some(thread)),
        CgroupCaller::Other => Ok(named),
        CgroupCaller::Lever if named.is_some() => Ok(named),
        CgroupCaller::Lever | CgroupCaller::UnderLever => Err(UnknownCaller::Unreadable),
        CgroupCaller::StartedByBus => Err(UnknownCaller::StartedByBus),
    }
}

pub(crate) fn own_cgroup() -> io::Result<Vec<u8>> {
    #[cfg(feature = "test-support")]
    if let Some(stand_in) = std::env::var_os("CROWBAR_TEST_CGROUP") {
        return std::fs::read(stand_in);
    }
    std::fs::read("/proc/self/cgroup")
}

/// The thread this process belongs to, or `None` for the person's own. Its
/// control group says, and `CROWBAR_THREAD_ID` where that names no thread.
pub fn own_thread() -> Option<String> {
    let named = thread_id_from_env().filter(|thread| is_valid_thread_cgroup_name(thread));
    thread_of(named.clone(), &own_cgroup().unwrap_or_default()).unwrap_or(named)
}

fn map_error_code(code: RootErrorCode) -> ErrorKind {
    match code {
        RootErrorCode::InvalidInput => ErrorKind::InvalidInput,
        RootErrorCode::Conflict => ErrorKind::Conflict,
        RootErrorCode::Unavailable => ErrorKind::Unavailable,
        RootErrorCode::PermissionDenied => ErrorKind::PermissionDenied,
        RootErrorCode::CorruptState => ErrorKind::CorruptState,
        RootErrorCode::NotApplied | RootErrorCode::IoError => ErrorKind::IoError,
        RootErrorCode::Internal => ErrorKind::Internal,
    }
}

const DISCONNECTED: &str = "The root helper disconnected during";

/// Whether the root helper went away after a request was sent, so that only it
/// can say what the act did.
pub(crate) fn lost_the_answer(error: &ActionError) -> bool {
    error.kind == ErrorKind::Unavailable && error.message.starts_with(DISCONNECTED)
}

fn map_frame_error(err: FrameError, stage: &str) -> ActionError {
    let pre_handshake = matches!(stage, "connect" | "handshake");
    match err {
        FrameError::Closed => {
            if pre_handshake {
                ActionError::permission_denied(format!(
                    "The root helper refused or closed the connection during {stage}."
                ))
            } else {
                ActionError::unavailable(format!("{DISCONNECTED} {stage}."))
            }
        }
        FrameError::TimedOut => {
            ActionError::unavailable(format!("Timed out waiting for the root helper during {stage}."))
        }
        FrameError::VersionMismatch { expected } => {
            ActionError::unavailable(format!("The root helper does not speak protocol version {expected}."))
        }
        FrameError::TooLong { len, limit } => ActionError::corrupt_state(format!(
            "The root helper reply exceeded the frame limit ({len} bytes > {limit})."
        )),
        FrameError::Json(e) => ActionError::corrupt_state(format!("Invalid JSON from the root helper: {e}")),
        FrameError::Io(e) => match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                ActionError::unavailable(format!("The root helper is unavailable: {e}"))
            }
            io::ErrorKind::PermissionDenied => {
                ActionError::permission_denied(format!("Permission denied connecting to the root helper: {e}"))
            }
            io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe => {
                if pre_handshake {
                    ActionError::permission_denied(format!(
                        "The root helper refused or closed the connection during {stage}."
                    ))
                } else {
                    ActionError::unavailable(format!("{DISCONNECTED} {stage}: {e}"))
                }
            }
            _ => ActionError::io(format!("Root helper I/O error during {stage}: {e}")),
        },
    }
}

fn begin(socket: &Path, request: &RootRequest, deadline: Instant) -> Result<Exchange, ActionError> {
    let framed =
        FramedStream::connect_before(socket, MAX_REPLY_FRAME, deadline).map_err(|e| map_frame_error(e, "connect"))?;
    Exchange::begin(framed, request, deadline).map_err(|e| match e {
        BeginError::Handshake(e) => map_frame_error(e, "handshake"),
        BeginError::Request(e) => map_frame_error(e, "request"),
    })
}

/// Sends one typed [`RootRequest`] to the root helper at `socket` and reads its
/// terminal [`RootReply`] (used for fast read-only queries with a 10 s timeout).
pub fn call(socket: &Path, request: &RootRequest) -> Result<RootReply, ActionError> {
    let deadline = Instant::now() + CALL_TIMEOUT;
    let mut exchange = begin(socket, request, deadline)?;
    loop {
        match exchange
            .next_reply_before(deadline)
            .map_err(|e| map_frame_error(e, "reply"))?
        {
            RootReply::Output { .. } | RootReply::Running | RootReply::Step { .. } => {}
            // A query that takes a password is not one to ask in 10 seconds.
            RootReply::Password { .. } => return Err(no_terminal()),
            terminal => return Ok(terminal),
        }
    }
}

fn output_alone(mut on_output: impl FnMut(OutputStream, &str)) -> impl FnMut(RootReply) {
    move |reply| {
        if let RootReply::Output { stream, text } = reply {
            on_output(stream, &text);
        }
    }
}

fn taking_no_turn(mut on_reply: impl FnMut(RootReply)) -> impl FnMut(RootReply) -> Option<UpdateTurn> {
    move |reply| {
        on_reply(reply);
        None
    }
}

fn call_told(
    socket: &Path,
    request: &RootRequest,
    on_reply: impl FnMut(RootReply) -> Option<UpdateTurn>,
) -> Result<RootReply, ActionError> {
    call_streaming_with_source(
        socket,
        request,
        CALL_TIMEOUT,
        on_reply,
        PASSWORD_SOURCE.get().map(Box::as_ref),
        ROOT_UID,
    )
}

fn call_streaming_with_source(
    socket: &Path,
    request: &RootRequest,
    handshake_timeout: Duration,
    on_reply: impl FnMut(RootReply) -> Option<UpdateTurn>,
    source: Option<&dyn PasswordSource>,
    password_peer_uid: u32,
) -> Result<RootReply, ActionError> {
    let mut registered = source.map(PasswordSource::prompt);
    let mut fallback = NoPasswordPrompt;
    let prompt: &mut dyn PasswordPrompt = match registered.as_deref_mut() {
        Some(prompt) => prompt,
        None => &mut fallback,
    };
    call_streaming_with(socket, request, handshake_timeout, on_reply, prompt, password_peer_uid)
}

/// The root helper runs as root: the only peer a password goes to.
const ROOT_UID: u32 = 0;

#[cfg(test)]
fn call_streaming_with_handshake_timeout(
    socket: &Path,
    request: &RootRequest,
    handshake_timeout: Duration,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<RootReply, ActionError> {
    call_streaming_with_source(
        socket,
        request,
        handshake_timeout,
        taking_no_turn(output_alone(on_output)),
        None,
        ROOT_UID,
    )
}

/// How long the caller has to send the password once it has it.
const PASSWORD_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const TURN_SEND_TIMEOUT: Duration = Duration::from_secs(10);

fn call_streaming_with(
    socket: &Path,
    request: &RootRequest,
    handshake_timeout: Duration,
    mut on_reply: impl FnMut(RootReply) -> Option<UpdateTurn>,
    prompt: &mut dyn PasswordPrompt,
    password_peer_uid: u32,
) -> Result<RootReply, ActionError> {
    let mut exchange = begin(socket, request, Instant::now() + handshake_timeout)?;
    // Clear SO_RCVTIMEO after handshake/request so interactive asks and long XBPS runs never time out.
    exchange
        .wait_without_limit()
        .map_err(|e| ActionError::io(format!("Root helper failed clearing read timeout: {e}")))?;
    loop {
        // Wait on helper fd and signal wake pipe so signals restore the terminal and abort cleanly.
        match prompt.wait_for_helper(exchange.as_fd()) {
            Waited::Helper => {}
            Waited::Cancelled => {
                prompt.done();
                return Err(ActionError::permission_denied(
                    "Cancelled at the password. Nothing ran.",
                ));
            }
            Waited::Signal => {
                prompt.done();
                return Err(interrupted());
            }
        }
        let reply = exchange.next_reply().map_err(|e| map_frame_error(e, "reply"))?;
        let RootReply::Password { act, account, wrong } = &reply else {
            // Restore the terminal once the helper moves past password prompts.
            prompt.done();
            match reply {
                RootReply::Output { .. } | RootReply::Running | RootReply::Step { .. } => {
                    on_reply(reply);
                }
                RootReply::YourTurn { .. } => {
                    let Some(turn) = on_reply(reply.clone()) else {
                        return Ok(reply);
                    };
                    let _ = exchange.answer_turn(&turn, Instant::now() + TURN_SEND_TIMEOUT);
                }
                terminal => return Ok(terminal),
            }
            continue;
        };
        // Verify SO_PEERCRED UID before prompting so a non-root CROWBAR_ROOT_HELPER_SOCKET never sees a password.
        let peer = crowbar_ipc::peer_uid(&exchange)
            .map_err(|e| ActionError::io(format!("Could not tell who serves the root helper's socket: {e}")))?;
        if peer != password_peer_uid {
            return Err(ActionError::permission_denied(format!(
                "The root helper's socket is served by user ID {peer}, not root, so no password was asked for or sent. Nothing ran."
            )));
        }
        on_reply(reply.clone());
        let password = match prompt.ask(act, account, *wrong, exchange.as_fd()) {
            PasswordAnswer::Password(password) => password,
            PasswordAnswer::Cancelled => {
                prompt.done();
                return Err(ActionError::permission_denied(
                    "Cancelled at the password. Nothing ran.",
                ));
            }
            PasswordAnswer::Interrupted => {
                prompt.done();
                return Err(interrupted());
            }
            PasswordAnswer::NoTerminal => return Err(no_terminal()),
            // Helper already sent a reply frame (e.g. timeout/error); continue to read it.
            PasswordAnswer::HelperSpoke => {
                prompt.done();
                continue;
            }
        };
        let frame = password_frame(password.as_bytes())
            .ok_or_else(|| ActionError::invalid_input("The password is too long."))?;
        drop(password);
        exchange
            .answer_password(&frame, Instant::now() + PASSWORD_SEND_TIMEOUT)
            .map_err(|e| map_frame_error(e, "password"))?;
    }
}

/// Asks the root helper at `socket` for one read-only act, which it answers
/// with no ask, within the 10 s of [`call`], forwarding `CROWBAR_THREAD_ID`
/// when set and non-empty.
pub fn run_query(socket: &Path, act: RootAct) -> Result<Value, ActionError> {
    query_answer(socket, act)?
}

pub(crate) type Answered<T> = Result<Result<T, ActionError>, ActionError>;

pub(crate) fn query_answer(socket: &Path, act: RootAct) -> Answered<Value> {
    let req = RootRequest::Act {
        act,
        thread_id: thread_id_from_env(),
    };
    match call(socket, &req)? {
        RootReply::Ok { result } => Ok(Ok(result)),
        RootReply::Error { code, message } => Ok(Err(ActionError::new(map_error_code(code), message))),
        _ => Err(ActionError::internal("Unexpected reply from the root helper.")),
    }
}

/// Carries out one or more privileged acts through the root helper at `socket`
/// behind one ask (sending [`RootRequest::Act`] for a single act and
/// [`RootRequest::Batch`] for an ordered list of several), forwarding
/// `CROWBAR_THREAD_ID` when set and streaming live output to `on_output`.
pub fn run_acts_streaming(
    socket: &Path,
    acts: &[RootAct],
    on_output: impl FnMut(OutputStream, &str),
) -> Result<Value, ActionError> {
    run_acts_streaming_with_thread(socket, acts, thread_id_from_env(), on_output)
}

/// Same as [`run_acts_streaming`] with an explicit optional `thread_id` tag.
pub fn run_acts_streaming_with_thread(
    socket: &Path,
    acts: &[RootAct],
    thread_id: Option<String>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<Value, ActionError> {
    run_acts_told_with_thread(socket, acts, thread_id, output_alone(on_output))
}

/// As [`run_acts_streaming`], handing on each [`RootReply`] before the last,
/// [`RootReply::Running`] at the person's yes among them.
pub fn run_acts_told(socket: &Path, acts: &[RootAct], on_reply: impl FnMut(RootReply)) -> Result<Value, ActionError> {
    run_acts_told_with_thread(socket, acts, thread_id_from_env(), on_reply)
}

fn run_acts_told_with_thread(
    socket: &Path,
    acts: &[RootAct],
    thread_id: Option<String>,
    on_reply: impl FnMut(RootReply),
) -> Result<Value, ActionError> {
    if acts.is_empty() {
        return Err(ActionError::invalid_input(
            "At least one root act is required for the root helper.",
        ));
    }
    let thread_id = thread_id.filter(|s| !s.is_empty());
    let req = if acts.len() == 1 {
        RootRequest::Act {
            act: acts[0].clone(),
            thread_id,
        }
    } else {
        RootRequest::Batch {
            acts: acts.to_vec(),
            thread_id,
        }
    };
    match call_told(socket, &req, taking_no_turn(on_reply))? {
        RootReply::Ok { result } => Ok(result),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        _ => Err(ActionError::internal("Unexpected reply from the root helper.")),
    }
}

pub(crate) fn apply_selection(
    socket: &Path,
    act: &RootAct,
    current: impl FnOnce() -> bool,
) -> Result<(String, Value), ActionError> {
    use crowbar_ipc::root_helper::{APPLIED_ANSWER_LOST, is_valid_applied_record};
    let request = RootRequest::Act {
        act: act.clone(),
        thread_id: None,
    };
    let mut exchange = begin(socket, &request, Instant::now() + CALL_TIMEOUT)?;
    exchange
        .wait_without_limit()
        .map_err(|error| ActionError::io(error.to_string()))?;
    let next = |exchange: &mut Exchange| match exchange.next_reply() {
        Ok(RootReply::Error { code, message }) => Err(ActionError::new(map_error_code(code), message)),
        Ok(reply) => Ok(reply),
        Err(error) => Err(ActionError::unavailable(format!("{error}. {APPLIED_ANSWER_LOST}"))),
    };
    let RootReply::CheckSelection { record } = next(&mut exchange)? else {
        return Err(ActionError::corrupt_state(
            "The root helper did not check the selection.",
        ));
    };
    let confirmed = is_valid_applied_record(&record) && current();
    exchange
        .answer_selection(confirmed, Instant::now() + TURN_SEND_TIMEOUT)
        .map_err(|error| ActionError::unavailable(format!("{error}. {APPLIED_ANSWER_LOST}")))?;
    if !confirmed {
        return Err(ActionError::conflict(
            "The system copy or selection changed. No files were applied.",
        ));
    }
    if next(&mut exchange)? != RootReply::Running {
        return Err(ActionError::corrupt_state(APPLIED_ANSWER_LOST));
    }
    match next(&mut exchange)? {
        RootReply::Ok { result } => Ok((record, result)),
        _ => Err(ActionError::corrupt_state(APPLIED_ANSWER_LOST)),
    }
}

pub(crate) fn run_update(
    socket: &Path,
    request: &UpdateRequest,
    on_reply: impl FnMut(RootReply) -> Option<UpdateTurn>,
) -> Result<UpdateAnswer, ActionError> {
    let request = RootRequest::Act {
        act: RootAct::software_update_everything(request),
        thread_id: thread_id_from_env(),
    };
    match call_told(socket, &request, on_reply)? {
        RootReply::Ok { result } => serde_json::from_value(result)
            .map_err(|e| ActionError::corrupt_state(format!("Unreadable update result from root helper: {e}"))),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        _ => Err(ActionError::internal("Unexpected reply from the root helper.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames;
    use crowbar_ipc::root_helper::{MAX_PASSWORD_FRAME, MAX_REQUEST_FRAME, PROTOCOL_VERSION, password_from_frame};
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_socket(label: &str) -> PathBuf {
        let sock = PathBuf::from("/tmp").join(format!(
            "cb-actions-rh-{label}-{}-{}.sock",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&sock);
        sock
    }

    /// A stand-in root helper that takes the person's password: it asks
    /// once, and again while the answer is not `right`, at most three times,
    /// and then says what it heard. Returns each password it got.
    fn password_taking_helper(listener: UnixListener, right: &'static [u8]) -> std::thread::JoinHandle<Vec<Vec<u8>>> {
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _req: RootRequest = framed.read_frame_before(deadline).unwrap();
            let mut heard = Vec::new();
            for wrong in [false, true, true] {
                framed
                    .write_frame_before(
                        &RootReply::Password {
                            act: "Install software\nPackages: tree".into(),
                            account: "crowbar".into(),
                            wrong,
                        },
                        deadline,
                    )
                    .unwrap();
                let Ok(frame) = framed.read_secret_frame_before(MAX_PASSWORD_FRAME, deadline) else {
                    return heard;
                };
                let password = password_from_frame(frame.as_bytes()).expect("a password frame");
                heard.push(password.as_bytes().to_vec());
                if password.as_bytes() == right {
                    framed.write_frame_before(&RootReply::Running, deadline).unwrap();
                    framed
                        .write_frame_before(
                            &RootReply::Ok {
                                result: json!({ "ran": true }),
                            },
                            deadline,
                        )
                        .unwrap();
                    return heard;
                }
            }
            framed
                .write_frame_before(
                    &RootReply::Error {
                        code: RootErrorCode::PermissionDenied,
                        message: "Wrong password, 3 times. Nothing ran.".into(),
                    },
                    deadline,
                )
                .unwrap();
            heard
        })
    }

    /// A prompt that answers with `F`, as a person at a terminal would.
    struct FnPrompt<F>(F);

    impl<F: FnMut(&str, &str, bool) -> PasswordAnswer> PasswordPrompt for FnPrompt<F> {
        fn ask(&mut self, act: &str, account: &str, wrong: bool, _helper: BorrowedFd<'_>) -> PasswordAnswer {
            (self.0)(act, account, wrong)
        }
    }

    /// This test's own user ID, which its stand-in root helper runs as.
    fn own_uid() -> u32 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").unwrap().uid()
    }

    fn install_request() -> RootRequest {
        RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["tree"] }),
            },
            thread_id: None,
        }
    }

    #[test]
    fn the_password_the_person_types_answers_the_root_helper_until_it_is_right() {
        let sock = temp_socket("password");
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let asked = std::sync::Mutex::new(Vec::new());
        let typed = std::sync::Mutex::new(vec![&b"test-only-pw"[..], b"wrong-guess"]);
        let ask = |act: &str, account: &str, wrong: bool| {
            asked
                .lock()
                .unwrap()
                .push((act.to_string(), account.to_string(), wrong));
            let mut secret = Secret::with_capacity(64);
            secret.extend_from_slice(typed.lock().unwrap().pop().unwrap());
            PasswordAnswer::Password(secret)
        };
        let reply = call_streaming_with(
            &sock,
            &install_request(),
            CALL_TIMEOUT,
            |_| None,
            &mut FnPrompt(ask),
            own_uid(),
        )
        .unwrap();
        let heard = helper.join().unwrap();
        let _ = std::fs::remove_file(&sock);
        assert_eq!(
            reply,
            RootReply::Ok {
                result: json!({ "ran": true })
            }
        );
        assert_eq!(heard, vec![b"wrong-guess".to_vec(), b"test-only-pw".to_vec()]);
        let asked = asked.into_inner().unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0].0, "Install software\nPackages: tree");
        assert_eq!(asked[0].1, "crowbar");
        assert_eq!((asked[0].2, asked[1].2), (false, true));
    }

    #[test]
    fn three_wrong_passwords_are_refused_by_the_root_helper() {
        let sock = temp_socket("password-wrong");
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let ask = |_: &str, _: &str, _: bool| {
            let mut secret = Secret::with_capacity(16);
            secret.extend_from_slice(b"wrong-guess");
            PasswordAnswer::Password(secret)
        };
        let reply = call_streaming_with(
            &sock,
            &install_request(),
            CALL_TIMEOUT,
            |_| None,
            &mut FnPrompt(ask),
            own_uid(),
        )
        .unwrap();
        assert_eq!(helper.join().unwrap().len(), 3);
        let _ = std::fs::remove_file(&sock);
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    ..
                }
            ),
            "{reply:?}"
        );
    }

    #[test]
    fn a_password_goes_to_a_root_helper_served_by_root_alone() {
        let sock = temp_socket("password-not-root");
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let asked = std::sync::atomic::AtomicBool::new(false);
        let ask = |_: &str, _: &str, _: bool| {
            asked.store(true, Ordering::Relaxed);
            let mut secret = Secret::with_capacity(16);
            secret.extend_from_slice(b"test-only-pw");
            PasswordAnswer::Password(secret)
        };
        let err = call_streaming_with(
            &sock,
            &install_request(),
            CALL_TIMEOUT,
            |_| None,
            &mut FnPrompt(ask),
            ROOT_UID,
        )
        .unwrap_err();
        assert!(helper.join().unwrap().is_empty(), "the stand-in heard no password");
        let _ = std::fs::remove_file(&sock);
        assert!(!asked.load(Ordering::Relaxed), "the person was never asked");
        assert_eq!(err.kind, ErrorKind::PermissionDenied);
        assert!(err.message.contains("not root"), "{}", err.message);
    }

    #[test]
    fn a_cancel_or_no_terminal_hangs_up_and_runs_nothing() {
        let sock = temp_socket("password-cancel");
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let err = call_streaming_with(
            &sock,
            &install_request(),
            CALL_TIMEOUT,
            |_| None,
            &mut FnPrompt(|_: &str, _: &str, _: bool| PasswordAnswer::Cancelled),
            own_uid(),
        )
        .unwrap_err();
        assert!(helper.join().unwrap().is_empty(), "the helper heard no password");
        assert_eq!(err.kind, ErrorKind::PermissionDenied);
        assert!(err.message.contains("Cancelled"), "{}", err.message);

        let _ = std::fs::remove_file(&sock);
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let err =
            call_streaming_with_source(&sock, &install_request(), CALL_TIMEOUT, |_| None, None, own_uid()).unwrap_err();
        assert!(helper.join().unwrap().is_empty(), "the helper heard no password");
        let _ = std::fs::remove_file(&sock);
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("password at a terminal"), "{}", err.message);
    }

    #[test]
    fn a_registered_password_source_supplies_a_prompt_for_the_exchange() {
        struct FixedSource(&'static [u8]);

        impl PasswordSource for FixedSource {
            fn prompt(&self) -> Box<dyn PasswordPrompt> {
                let bytes = self.0;
                Box::new(FnPrompt(move |_: &str, _: &str, _: bool| {
                    let mut secret = Secret::with_capacity(bytes.len());
                    secret.extend_from_slice(bytes);
                    PasswordAnswer::Password(secret)
                }))
            }
        }

        let sock = temp_socket("password-source");
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let source = FixedSource(b"test-only-pw");
        let reply = call_streaming_with_source(
            &sock,
            &install_request(),
            CALL_TIMEOUT,
            |_| None,
            Some(&source),
            own_uid(),
        )
        .unwrap();
        let heard = helper.join().unwrap();
        let _ = std::fs::remove_file(&sock);
        assert_eq!(
            reply,
            RootReply::Ok {
                result: json!({ "ran": true })
            }
        );
        assert_eq!(heard, vec![b"test-only-pw".to_vec()]);
    }

    #[test]
    fn call_streaming_clears_handshake_timeout_for_slow_interactive_ask() {
        const HANDSHAKE: Duration = Duration::from_secs(2);
        let sock = PathBuf::from("/tmp").join(format!(
            "cb-actions-rh-stream-{}-{}.sock",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let accepted = Instant::now();
            let deadline = accepted + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _req: RootRequest = framed.read_frame_before(deadline).unwrap();
            let past_the_handshake = accepted + HANDSHAKE + Duration::from_millis(100);
            std::thread::sleep(past_the_handshake.saturating_duration_since(Instant::now()));
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "ok\n".into(),
                    },
                    Instant::now() + Duration::from_secs(20),
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({ "done": true }),
                    },
                    Instant::now() + Duration::from_secs(20),
                )
                .unwrap();
        });

        let mut chunks = Vec::new();
        let reply = call_streaming_with_handshake_timeout(
            &sock,
            &RootRequest::Status { thread_id: None },
            HANDSHAKE,
            |stream, text| chunks.push((stream, text.to_string())),
        )
        .expect("call_streaming must not inherit handshake SO_RCVTIMEO");
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);

        assert_eq!(chunks, vec![(OutputStream::Stdout, "ok\n".to_string())]);
        assert_eq!(
            reply,
            RootReply::Ok {
                result: json!({ "done": true })
            }
        );
    }

    #[test]
    fn run_acts_streaming_sends_single_act_or_one_batch_and_maps_refusal() {
        let missing = temp_socket("empty-acts");
        let err = run_acts_streaming_with_thread(&missing, &[], None, |_, _| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidInput);

        let sock = temp_socket("batch");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in [
                RootReply::Ok {
                    result: json!({ "results": [{ "exit_code": 0 }, { "exit_code": 0 }] }),
                },
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    message: "Refused by person.".into(),
                },
            ] {
                let (stream, _) = listener.accept().unwrap();
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
                let hello = framed.read_frame_bytes_before(deadline).unwrap();
                assert!(frames::states_version(&hello, PROTOCOL_VERSION));
                framed
                    .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                    .unwrap();
                let req: RootRequest = framed.read_frame_before(deadline).unwrap();
                seen.push(req);
                framed.write_frame_before(&reply, deadline).unwrap();
            }
            seen
        });

        let acts = vec![
            RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["libfoo"] }),
            },
            RootAct::Command {
                argv: vec!["/usr/bin/true".into()],
                cwd: "/".into(),
            },
        ];
        let val = run_acts_streaming_with_thread(&sock, &acts, Some("t-123".into()), |_, _| {}).unwrap();
        assert_eq!(val["results"].as_array().unwrap().len(), 2);

        let err = run_acts_streaming_with_thread(&sock, &acts[..1], None, |_, _| {}).unwrap_err();
        assert_eq!(err.kind, ErrorKind::PermissionDenied);

        let seen = server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
        assert!(matches!(
            &seen[0],
            RootRequest::Batch { acts: a, thread_id: Some(t) } if a.len() == 2 && t == "t-123"
        ));
        assert!(matches!(&seen[1], RootRequest::Act { thread_id: None, .. }));
    }

    #[test]
    fn an_act_that_takes_no_turn_ends_when_it_is_offered_one() {
        let sock = temp_socket("turn");
        let listener = UnixListener::bind(&sock).unwrap();
        let helper = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            let _request: RootRequest = framed.read_frame_before(deadline).unwrap();
            let offered = RootReply::YourTurn {
                restart: Vec::new(),
                packages: Vec::new(),
            };
            framed.write_frame_before(&offered, deadline).unwrap();
            framed.read_frame_bytes_before(deadline).is_err()
        });
        let error = run_acts_streaming_with_thread(&sock, &[RootAct::software_update()], None, |_, _| {}).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Internal);
        assert!(helper.join().unwrap(), "nothing is answered");
        std::fs::remove_file(&sock).unwrap();
    }
}

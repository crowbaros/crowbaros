// SPDX-License-Identifier: MIT
//! Client for Base's root helper service (`crowbar-root-helper`, ADR 0054).
//!
//! Off the desktop, or with Fulcrum away, the root helper takes the person's
//! own act only with their password. A program that may ask the person for it
//! at its controlling terminal, as the `crowbar` command does, says so once
//! with [`take_password_at_terminal`]. Any other caller is told the act needs
//! a terminal, and nothing runs.

use crate::error::{ActionError, ErrorKind};
use crate::terminal::{PasswordAnswer, PasswordTerminal, Waited};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{
    MAX_REPLY_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest, password_frame,
    resolve_socket_path,
};
use serde_json::Value;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Whether this program asks the person for their password at its
/// controlling terminal when the root helper takes it.
static PASSWORD_AT_TERMINAL: AtomicBool = AtomicBool::new(false);

/// Says this program may ask the person for their password at its
/// controlling terminal when the root helper takes it, off the desktop or
/// with Fulcrum away. The `crowbar` command does; an app does not.
pub fn take_password_at_terminal() {
    PASSWORD_AT_TERMINAL.store(true, Ordering::Relaxed);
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

/// The controlling terminal, if this program said it may ask there, held
/// quiet from the first prompt until the root helper says something else,
/// so echo stays off while it checks a password.
#[derive(Default)]
struct TerminalPrompt {
    terminal: Option<PasswordTerminal>,
}

impl PasswordPrompt for TerminalPrompt {
    fn ask(&mut self, act: &str, account: &str, wrong: bool, helper: BorrowedFd<'_>) -> PasswordAnswer {
        if !PASSWORD_AT_TERMINAL.load(Ordering::Relaxed) {
            return PasswordAnswer::NoTerminal;
        }
        if self.terminal.is_none() {
            self.terminal = PasswordTerminal::open();
        }
        match &mut self.terminal {
            Some(terminal) => terminal.ask(act, account, wrong, helper),
            None => PasswordAnswer::NoTerminal,
        }
    }

    fn wait_for_helper(&mut self, helper: BorrowedFd<'_>) -> Waited {
        match &mut self.terminal {
            Some(terminal) => terminal.wait_for(helper),
            None => Waited::Helper,
        }
    }

    fn done(&mut self) {
        self.terminal = None;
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

/// Environment variable set by Lever when running `crowbar` on a thread's behalf.
pub const ENV_THREAD_ID: &str = "CROWBAR_THREAD_ID";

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

fn map_error_code(code: RootErrorCode) -> ErrorKind {
    match code {
        RootErrorCode::InvalidInput => ErrorKind::InvalidInput,
        RootErrorCode::Conflict => ErrorKind::Conflict,
        RootErrorCode::Unavailable => ErrorKind::Unavailable,
        RootErrorCode::PermissionDenied => ErrorKind::PermissionDenied,
        RootErrorCode::CorruptState => ErrorKind::CorruptState,
        RootErrorCode::IoError => ErrorKind::IoError,
        RootErrorCode::Internal => ErrorKind::Internal,
    }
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
                ActionError::unavailable(format!("The root helper disconnected during {stage}."))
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
                    ActionError::unavailable(format!("The root helper disconnected during {stage}: {e}"))
                }
            }
            _ => ActionError::io(format!("Root helper I/O error during {stage}: {e}")),
        },
    }
}

/// Sends one typed [`RootRequest`] to the root helper at `socket` and reads its
/// terminal [`RootReply`] (used for fast read-only queries with a 10 s timeout).
pub fn call(socket: &Path, request: &RootRequest) -> Result<RootReply, ActionError> {
    let deadline = Instant::now() + CALL_TIMEOUT;
    let mut framed =
        FramedStream::connect_before(socket, MAX_REPLY_FRAME, deadline).map_err(|e| map_frame_error(e, "connect"))?;
    framed
        .handshake_before(PROTOCOL_VERSION, deadline)
        .map_err(|e| map_frame_error(e, "handshake"))?;
    framed
        .write_frame_before(request, deadline)
        .map_err(|e| map_frame_error(e, "request"))?;
    loop {
        match framed
            .read_frame_before::<RootReply>(deadline)
            .map_err(|e| map_frame_error(e, "reply"))?
        {
            RootReply::Output { .. } | RootReply::Running => continue,
            // A query that takes a password is not one to ask in 10 seconds.
            RootReply::Password { .. } => return Err(no_terminal()),
            terminal => return Ok(terminal),
        }
    }
}

/// Sends one typed [`RootRequest`] to the root helper at `socket`, streaming
/// intermediate [`RootReply::Output`] frames to `on_output` with no reply
/// timeout so interactive asks and long-running package transactions can finish.
pub fn call_streaming(
    socket: &Path,
    request: &RootRequest,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<RootReply, ActionError> {
    call_streaming_with(
        socket,
        request,
        CALL_TIMEOUT,
        on_output,
        &mut TerminalPrompt::default(),
        ROOT_UID,
    )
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
    call_streaming_with(
        socket,
        request,
        handshake_timeout,
        on_output,
        &mut TerminalPrompt::default(),
        ROOT_UID,
    )
}

/// How long the caller has to send the password once it has it.
const PASSWORD_SEND_TIMEOUT: Duration = Duration::from_secs(10);

fn call_streaming_with(
    socket: &Path,
    request: &RootRequest,
    handshake_timeout: Duration,
    mut on_output: impl FnMut(OutputStream, &str),
    prompt: &mut dyn PasswordPrompt,
    password_peer_uid: u32,
) -> Result<RootReply, ActionError> {
    let deadline = Instant::now() + handshake_timeout;
    let mut framed =
        FramedStream::connect_before(socket, MAX_REPLY_FRAME, deadline).map_err(|e| map_frame_error(e, "connect"))?;
    framed
        .handshake_before(PROTOCOL_VERSION, deadline)
        .map_err(|e| map_frame_error(e, "handshake"))?;
    framed
        .write_frame_before(request, deadline)
        .map_err(|e| map_frame_error(e, "request"))?;
    // Clear the handshake/request SO_RCVTIMEO so interactive asks and long
    // package downloads never time out waiting for the person or XBPS.
    framed
        .set_read_timeout(None)
        .map_err(|e| ActionError::io(format!("Root helper failed clearing read timeout: {e}")))?;
    loop {
        // While the terminal is held quiet, a signal ends the wait for the
        // root helper's answer: the terminal is put back, and the program
        // ends by the signal (`terminal::reraise_caught_signal`).
        match prompt.wait_for_helper(framed_fd(&framed)) {
            Waited::Helper => {}
            // Hanging up before the act begins runs nothing.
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
        let reply = framed
            .read_frame::<RootReply>()
            .map_err(|e| map_frame_error(e, "reply"))?;
        let RootReply::Password { act, account, wrong } = reply else {
            // Past the password, the terminal is the person's again.
            prompt.done();
            match reply {
                RootReply::Output { stream, text } => on_output(stream, &text),
                RootReply::Running => {}
                terminal => return Ok(terminal),
            }
            continue;
        };
        // The password goes to the root helper alone: a socket named by
        // `CROWBAR_ROOT_HELPER_SOCKET` that another account serves is never
        // asked, and never sent it.
        let peer = crowbar_ipc::peer_uid(&framed.raw_fd())
            .map_err(|e| ActionError::io(format!("Could not tell who serves the root helper's socket: {e}")))?;
        if peer != password_peer_uid {
            return Err(ActionError::permission_denied(format!(
                "The root helper's socket is served by user ID {peer}, not root, so no password was asked for or sent. Nothing ran."
            )));
        }
        // Hanging up, on a cancel or with no terminal, runs nothing.
        let helper = framed_fd(&framed);
        let password = match prompt.ask(&act, &account, wrong, helper) {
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
            // The root helper's own word, read next, says why.
            PasswordAnswer::HelperSpoke => {
                prompt.done();
                continue;
            }
        };
        let frame = password_frame(password.as_bytes())
            .ok_or_else(|| ActionError::invalid_input("The password is too long."))?;
        drop(password);
        framed
            .write_secret_frame_before(frame.as_bytes(), Instant::now() + PASSWORD_SEND_TIMEOUT)
            .map_err(|e| map_frame_error(e, "password"))?;
    }
}

/// The root helper's socket, for the prompt to watch while it reads.
fn framed_fd(framed: &FramedStream) -> BorrowedFd<'_> {
    // SAFETY: the descriptor is the stream's own, open for as long as the
    // borrow of `framed` lasts.
    unsafe { BorrowedFd::borrow_raw(framed.raw_fd()) }
}

/// Invokes a named typed OS action (`<thing> <act>`) through the root helper at
/// `socket`, forwarding `CROWBAR_THREAD_ID` when set and non-empty.
pub fn run_action(socket: &Path, thing: &str, act: &str, args: Value) -> Result<Value, ActionError> {
    run_action_with_thread(socket, thing, act, args, thread_id_from_env())
}

/// Same as [`run_action`] with an explicit optional `thread_id` tag.
pub fn run_action_with_thread(
    socket: &Path,
    thing: &str,
    act: &str,
    args: Value,
    thread_id: Option<String>,
) -> Result<Value, ActionError> {
    let thread_id = thread_id.filter(|s| !s.is_empty());
    let req = RootRequest::Act {
        act: RootAct::Action {
            thing: thing.to_string(),
            act: act.to_string(),
            args,
        },
        thread_id,
    };
    match call(socket, &req)? {
        RootReply::Ok { result } => Ok(result),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        RootReply::Status { .. } | RootReply::Output { .. } | RootReply::Running | RootReply::Password { .. } => {
            Err(ActionError::internal("Unexpected reply from the root helper."))
        }
    }
}

/// Invokes a named typed mutating OS action through the root helper at
/// `socket`, streaming command output chunks to `on_output` with no reply timeout.
pub fn run_action_streaming(
    socket: &Path,
    thing: &str,
    act: &str,
    args: Value,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<Value, ActionError> {
    run_action_streaming_with_thread(socket, thing, act, args, thread_id_from_env(), on_output)
}

/// Same as [`run_action_streaming`] with an explicit optional `thread_id` tag.
pub fn run_action_streaming_with_thread(
    socket: &Path,
    thing: &str,
    act: &str,
    args: Value,
    thread_id: Option<String>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<Value, ActionError> {
    let thread_id = thread_id.filter(|s| !s.is_empty());
    let req = RootRequest::Act {
        act: RootAct::Action {
            thing: thing.to_string(),
            act: act.to_string(),
            args,
        },
        thread_id,
    };
    match call_streaming(socket, &req, on_output)? {
        RootReply::Ok { result } => Ok(result),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        RootReply::Status { .. } | RootReply::Output { .. } | RootReply::Running | RootReply::Password { .. } => {
            Err(ActionError::internal("Unexpected reply from the root helper."))
        }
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
    match call_streaming(socket, &req, on_output)? {
        RootReply::Ok { result } => Ok(result),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        RootReply::Status { .. } | RootReply::Output { .. } | RootReply::Running | RootReply::Password { .. } => {
            Err(ActionError::internal("Unexpected reply from the root helper."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames;
    use crowbar_ipc::root_helper::{MAX_PASSWORD_FRAME, MAX_REQUEST_FRAME, password_from_frame};
    use crowbar_ipc::secret::Secret;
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
            let deadline = Instant::now() + Duration::from_secs(3);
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
                            act: "action: software install\npackages: tree".into(),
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
            |_, _| {},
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
        assert_eq!(asked[0].0, "action: software install\npackages: tree");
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
            |_, _| {},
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
        // The stand-in runs as this test's account, not root: as one would
        // at a socket `CROWBAR_ROOT_HELPER_SOCKET` names. It is never asked
        // for the password, and never sent it.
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
            |_, _| {},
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
            |_, _| {},
            &mut FnPrompt(|_: &str, _: &str, _: bool| PasswordAnswer::Cancelled),
            own_uid(),
        )
        .unwrap_err();
        assert!(helper.join().unwrap().is_empty(), "the helper heard no password");
        assert_eq!(err.kind, ErrorKind::PermissionDenied);
        assert!(err.message.contains("Cancelled"), "{}", err.message);

        // A program that never said it may ask at its terminal, as an app:
        // `password_for` asks nowhere.
        let _ = std::fs::remove_file(&sock);
        let helper = password_taking_helper(UnixListener::bind(&sock).unwrap(), b"test-only-pw");
        let err = call_streaming_with(
            &sock,
            &install_request(),
            CALL_TIMEOUT,
            |_, _| {},
            &mut TerminalPrompt::default(),
            own_uid(),
        )
        .unwrap_err();
        assert!(helper.join().unwrap().is_empty(), "the helper heard no password");
        let _ = std::fs::remove_file(&sock);
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("password at a terminal"), "{}", err.message);
    }

    #[test]
    fn call_streaming_clears_handshake_timeout_for_slow_interactive_ask() {
        let sock = PathBuf::from("/tmp").join(format!(
            "cb-actions-rh-stream-{}-{}.sock",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _req: RootRequest = framed.read_frame_before(deadline).unwrap();
            // Sleep well past the 150 ms handshake timeout before emitting output and terminal reply.
            std::thread::sleep(Duration::from_millis(320));
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "ok\n".into(),
                    },
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({ "done": true }),
                    },
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap();
        });

        let mut chunks = Vec::new();
        let reply = call_streaming_with_handshake_timeout(
            &sock,
            &RootRequest::Status { thread_id: None },
            Duration::from_millis(150),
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
                let deadline = Instant::now() + Duration::from_secs(3);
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
}

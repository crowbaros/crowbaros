use super::acts::{Resolver, refused_before_ask, sanitize_token};
use super::exec::run_approved_plan;
use super::fulcrum::{AskOutcome, ask_fulcrum_waiting_for_thread, is_protocol_refusal};
use super::plan::ResolvedPlan;
use super::update::{TakeTurn, UpdatePlan};
use super::{
    AtomicSlot, AuditEvent, Backend, MAX_BATCH_ACTS, MAX_FULCRUM_ACT_BYTES, MAX_FULCRUM_FRAME, MAX_THREAD_ACTS,
    REPLY_TIMEOUT, REQUEST_TIMEOUT, result_value,
};
use crate::root_password::{self, PasswordWord, Taken, Taking};
use crowbar_ipc::cgroup::{CgroupCaller, is_valid_thread_cgroup_name};
use crowbar_ipc::frames::{self, FrameError, FramedStream};
use crowbar_ipc::peer::PeerCred;
#[cfg(test)]
use crowbar_ipc::peer::peer_cred;
use crowbar_ipc::root_helper::{
    AskAct, AskRefusal, CallerIdentity, CleanUpRequest, FulcrumAskRequest, MAX_PASSWORD_FRAME, MAX_REQUEST_FRAME,
    PROTOCOL_VERSION, RootAct, RootAction, RootErrorCode, RootReply, RootRequest, UpdateTurn, password_from_frame,
};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::io;
#[cfg(test)]
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Attributes a request to a Lever thread or the person's own program per
/// `libs/crowbar-actions/README.md` §4:
///
/// 1. **Control group first:** a peer in `<cgroup-dir>/threads/<thread_id>` is
///    always attributed to that `<thread_id>`, even if `tagged_thread_id` is
///    absent or differs.
/// 2. **Fallback tag:** a non-empty `tagged_thread_id` is honored only when the
///    peer is in Lever's own `<cgroup-dir>/lever` leaf or when
///    `<cgroup-dir>/threads` does not exist (thread cgroups unavailable).
/// 3. **Person's own program:** any caller outside Lever's control groups while
///    `<cgroup-dir>/threads` exists, or with no thread cgroup and no tag, is
///    attributed to the person. So is a program one of the person's buses
///    started, though it may be a thread's: [`CallerLink::persons_own`] says so.
fn attribute_caller(
    cgroup: &CgroupCaller,
    threads_dir_exists: bool,
    tagged_thread_id: Option<&str>,
) -> Result<CallerIdentity, String> {
    let parse_tag = || -> Result<Option<&str>, String> {
        match tagged_thread_id {
            None | Some("") => Ok(None),
            Some(tid) if is_valid_thread_cgroup_name(tid) => Ok(Some(tid)),
            Some(_) => Err("Invalid thread_id in root helper request.".into()),
        }
    };

    match cgroup {
        CgroupCaller::Thread(tid) => Ok(CallerIdentity::Thread { thread_id: tid.clone() }),
        CgroupCaller::Lever => Ok(match parse_tag()? {
            Some(tid) => CallerIdentity::Thread {
                thread_id: tid.to_string(),
            },
            None => CallerIdentity::Person,
        }),
        CgroupCaller::Other | CgroupCaller::UnderLever | CgroupCaller::StartedByBus => {
            if !threads_dir_exists && let Some(tid) = parse_tag()? {
                return Ok(CallerIdentity::Thread {
                    thread_id: tid.to_string(),
                });
            }
            Ok(CallerIdentity::Person)
        }
    }
}

const TURN_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);

/// What the root helper knows of a caller beyond who it is, and how it takes
/// the person's password from it off the desktop.
struct CallerLink<'a> {
    /// Whether the caller came from a login, a text console or SSH.
    off_desktop: bool,
    /// Whether the caller is outside Lever's control group subtree and the
    /// buses' group. Only such a caller is ever asked for the person's
    /// password: one inside Lever's is the Agent's side, whatever it is
    /// attributed to, and one a bus started may be.
    persons_own: bool,
    /// Sends the caller [`RootReply::Password`] for this exact act, saying
    /// whether the last password was wrong, and takes its answer.
    take_password: &'a mut dyn FnMut(&str, bool) -> Taken,
    take_turn: TakeTurn<'a>,
    selection_current: &'a mut dyn FnMut(String) -> bool,
}

fn takes_no_arguments(thing: &str, act: &str, args: &Value) -> Result<(), (RootErrorCode, String)> {
    let takes_none = match args {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        _ => false,
    };
    if takes_none {
        return Ok(());
    }
    Err((
        RootErrorCode::InvalidInput,
        format!("Action '{thing} {act}' takes no arguments."),
    ))
}

fn answer_query(
    thing: &str,
    act: &str,
    answered: Result<Value, (RootErrorCode, String)>,
) -> (RootReply, String, String) {
    let op = format!("act:{thing}.{act}");
    match answered {
        Ok(result) => (RootReply::Ok { result }, op, "ok".to_string()),
        Err((code, message)) => (
            RootReply::Error { code, message },
            op,
            format!("error:{}", code.as_str()),
        ),
    }
}

/// The plan for one act asked for by itself, checked against the system.
fn resolve_one(
    act: &RootAct,
    caller: &CallerIdentity,
    backend: &dyn Backend,
) -> Result<ResolvedPlan, (RootErrorCode, String)> {
    if let RootAct::Action { thing, act, args } = act {
        match RootAction::named(thing, act) {
            Some(RootAction::SystemCopyApply) => return backend.files().apply(args, caller).map(ResolvedPlan::Files),
            Some(RootAction::SystemCopyUndo) => return backend.files().undo(args, caller).map(ResolvedPlan::Files),
            Some(RootAction::SoftwareUpdateEverything) => {
                return UpdatePlan::resolve(args, backend).map(ResolvedPlan::Update);
            }
            _ => {}
        }
    }
    Resolver::for_one_request(backend)
        .resolve(act)
        .map(ResolvedPlan::Single)
}

/// Handles one parsed, authenticated, and attributed request, streaming any
/// intermediate [`RootReply::Output`] frames directly via `emit`.
///
/// Returns `(terminal_reply, audit_op, audit_outcome)`.
fn handle_request(
    request: RootRequest,
    caller: CallerIdentity,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit: &mut dyn FnMut(RootReply),
    link: &mut CallerLink,
) -> (RootReply, String, String) {
    match request {
        RootRequest::Status { .. } => (
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller,
            },
            "status".to_string(),
            "ok".to_string(),
        ),
        RootRequest::Act { act, .. } => match act {
            RootAct::Action { thing, act, args }
                if RootAction::named(&thing, &act) == Some(RootAction::SnapshotsList) =>
            {
                let listed = takes_no_arguments(&thing, &act, &args).and_then(|()| backend.list_snapshots());
                answer_query(&thing, &act, listed.and_then(|inventory| result_value(&inventory)))
            }
            RootAct::Action { thing, act, args }
                if RootAction::named(&thing, &act) == Some(RootAction::SystemCopyApplied) =>
            {
                let applied = takes_no_arguments(&thing, &act, &args).and_then(|()| backend.files().applied());
                answer_query(&thing, &act, applied.and_then(|records| result_value(&records)))
            }
            RootAct::Action { thing, act, args }
                if RootAction::named(&thing, &act) == Some(RootAction::SystemFilesInstalled) =>
            {
                let installed = backend.system_files().installed(&args);
                answer_query(&thing, &act, installed.and_then(|installed| result_value(&installed)))
            }
            other => {
                let label = match &other {
                    RootAct::Action { thing, act, .. } => {
                        format!("act:{}.{}", sanitize_token(thing), sanitize_token(act))
                    }
                    RootAct::Command { .. } => "act:command".to_string(),
                };
                let plan = match resolve_one(&other, &caller, backend) {
                    Ok(plan) => plan,
                    Err((code, message)) => {
                        let outcome = refused_before_ask(&other, code, "refused:mutating_or_unsupported");
                        return (RootReply::Error { code, message }, label, outcome);
                    }
                };
                execute_plan_behind_ask(plan, &caller, caller_closed, backend, emit, link)
            }
        },
        RootRequest::Batch { acts, .. } => {
            let label = format!("batch:{}", acts.len());
            if acts.is_empty() || acts.len() > MAX_BATCH_ACTS {
                return (
                    RootReply::Error {
                        code: RootErrorCode::InvalidInput,
                        message: format!("A batch takes between 1 and {MAX_BATCH_ACTS} acts."),
                    },
                    label,
                    "error:invalid-input".to_string(),
                );
            }
            let mut resolved = Vec::with_capacity(acts.len());
            let resolver = Resolver::for_one_request(backend);
            for act in &acts {
                match resolver.resolve(act) {
                    Ok(r) => resolved.push(r),
                    Err((code, message)) => {
                        let outcome = refused_before_ask(act, code, "refused:batch_unsupported_act");
                        return (RootReply::Error { code, message }, label, outcome);
                    }
                }
            }
            execute_plan_behind_ask(
                ResolvedPlan::Batch(resolved),
                &caller,
                caller_closed,
                backend,
                emit,
                link,
            )
        }
    }
}

/// How the word for an act came: Fulcrum's answer, the person's password,
/// YOLO mode's record in place of the password, or the person's own choice of
/// an act that needs none of them.
enum Word {
    Fulcrum(AskOutcome),
    Password(Taking),
    Yolo,
    Own,
}

/// Takes the person's password from the caller for `act`, checked against
/// `/etc/shadow`, a few tries at most. The caller is shown the act as lines
/// of text.
fn take_password_word(act: &AskAct, backend: &dyn Backend, link: &mut CallerLink) -> Taking {
    let take = &mut *link.take_password;
    let text = act.text();
    root_password::take_word(
        &mut |wrong| take(&text, wrong),
        &|password| backend.person_password_matches(password),
        &|| backend.wrong_password_pause(),
    )
}

/// The word for `act`. A thread's comes from Fulcrum alone, waiting
/// through its restart, and never from a password. The person's comes from
/// their password when they act from a login, a text console or SSH, and
/// from Fulcrum's ask on the desktop, or from their password when Fulcrum is
/// not there to ask. Where it would come from their password,
/// it comes from YOLO mode instead while its record says it is on. An act
/// that is `the_persons_to_make` takes no word from their program on the
/// desktop, outside Lever's control groups and the buses', while threads have
/// control groups to be told by.
fn word_for(
    act: &AskAct,
    the_persons_to_make: bool,
    op: &str,
    caller: &CallerIdentity,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    link: &mut CallerLink,
) -> Word {
    // Never prompt for a password inside Lever's cgroup subtree or the buses' group, even if attributed as Person.
    let person = matches!(caller, CallerIdentity::Person) && link.persons_own && !act.requires_person();
    if person && link.off_desktop {
        return password_or_yolo(act, backend, link);
    }
    if person && the_persons_to_make && backend.threads_dir_exists() {
        return Word::Own;
    }
    let ask_once = || backend.ask_fulcrum(caller_closed, act, caller);
    let on_retry = |detail: &str| {
        // Once a second at most, so a long wait leaves a trace and no flood.
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if last.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            *last = Some(Instant::now());
            println!(
                "ROOT_HELPER caller={} op={op} waiting=fulcrum detail={}",
                caller.audit_label(),
                sanitize_token(detail)
            );
        }
    };
    match ask_fulcrum_waiting_for_thread(&ask_once, caller_closed, caller, on_retry) {
        AskOutcome::FulcrumUnavailable(detail) if person && !is_protocol_refusal(&detail) => {
            password_or_yolo(act, backend, link)
        }
        outcome => Word::Fulcrum(outcome),
    }
}

fn password_or_yolo(act: &AskAct, backend: &dyn Backend, link: &mut CallerLink) -> Word {
    if backend.yolo_on() {
        Word::Yolo
    } else {
        Word::Password(take_password_word(act, backend, link))
    }
}

/// The bytes of the ask that carries `act` for `caller` to Fulcrum, with the
/// longest ID the root helper numbers an ask by.
fn longest_ask_frame(act: &AskAct, caller: &CallerIdentity) -> usize {
    let id = format!("rh-{}-{}", u32::MAX, u64::MAX);
    serde_json::to_vec(&FulcrumAskRequest::ask_for(id, caller, act.clone())).map_or(usize::MAX, |frame| frame.len())
}

fn execute_plan_behind_ask(
    plan: ResolvedPlan,
    caller: &CallerIdentity,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit: &mut dyn FnMut(RootReply),
    link: &mut CallerLink,
) -> (RootReply, String, String) {
    let op = plan.audit_op();
    let act = plan.ask_act();
    let act_bytes = act.words_bytes();
    let frame_bytes = longest_ask_frame(&act, caller);
    let parts = match &act {
        AskAct::One(_) => 1,
        AskAct::Batch(batch) => batch.acts.len(),
    };
    let too_long = if parts > MAX_BATCH_ACTS {
        Some(format!(
            "The act has {parts} parts to show, more than the {MAX_BATCH_ACTS} one ask holds."
        ))
    } else if act_bytes > MAX_FULCRUM_ACT_BYTES {
        Some(format!(
            "The act's words ({act_bytes} bytes) exceed the {MAX_FULCRUM_ACT_BYTES}-byte ask limit."
        ))
    } else if frame_bytes > MAX_FULCRUM_FRAME {
        Some(format!(
            "The act, written for Fulcrum's ask ({frame_bytes} bytes), exceeds its {MAX_FULCRUM_FRAME}-byte frame."
        ))
    } else {
        None
    };
    if let Some(message) = too_long {
        return (
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message,
            },
            op,
            "error:act_too_long".to_string(),
        );
    }
    let word = word_for(
        &act,
        plan.is_the_persons_to_make(),
        &op,
        caller,
        caller_closed,
        backend,
        link,
    );
    let taking = match &word {
        Word::Password(taking) => Some(*taking),
        Word::Fulcrum(_) | Word::Yolo | Word::Own => None,
    };
    let yolo = matches!(word, Word::Yolo);
    let own = matches!(word, Word::Own);
    let (code, message, outcome) = match word {
        Word::Fulcrum(AskOutcome::Approved)
        | Word::Yolo
        | Word::Own
        | Word::Password(Taking {
            word: PasswordWord::Right,
            ..
        }) => {
            let (reply, op, outcome) = run_approved_plan(
                plan,
                op,
                caller_closed,
                backend,
                emit,
                link.take_turn,
                link.selection_current,
            );
            // Record password auth and wrong-try count in the audit outcome even when the act fails.
            let outcome = match taking {
                Some(taking) if outcome == "ok" => taking.outcome(true),
                Some(taking) if taking.wrong > 0 => format!("{outcome}:password:wrong={}", taking.wrong),
                Some(_) => format!("{outcome}:password"),
                None if yolo => format!("{outcome}:yolo-mode"),
                None if own => format!("{outcome}:no-ask"),
                None => outcome,
            };
            return (reply, op, outcome);
        }
        Word::Password(
            taking @ Taking {
                word: PasswordWord::Wrong,
                ..
            },
        ) => (
            RootErrorCode::PermissionDenied,
            format!(
                "Wrong password, {} times. Nothing ran.",
                crowbar_ipc::root_helper::PASSWORD_TRIES
            ),
            taking.outcome(false),
        ),
        Word::Password(
            taking @ Taking {
                word: PasswordWord::Gone,
                ..
            },
        ) => (
            RootErrorCode::Unavailable,
            "Caller disconnected before giving the password; nothing ran.".to_string(),
            taking.outcome(false),
        ),
        Word::Password(
            taking @ Taking {
                word: PasswordWord::TimedOut,
                ..
            },
        ) => (
            RootErrorCode::Unavailable,
            format!(
                "No password came within {} minutes; nothing ran.",
                root_password::PASSWORD_TIMEOUT.as_secs() / 60
            ),
            taking.outcome(false),
        ),
        Word::Password(
            taking @ Taking {
                word: PasswordWord::Malformed,
                ..
            },
        ) => (
            RootErrorCode::InvalidInput,
            "The caller answered with something other than a password frame; nothing ran.".to_string(),
            taking.outcome(false),
        ),
        Word::Fulcrum(AskOutcome::Refused) => (
            AskRefusal::CODE,
            AskRefusal::Refused.message(),
            "refused:person_no".to_string(),
        ),
        Word::Fulcrum(AskOutcome::Stopped) => (
            AskRefusal::CODE,
            AskRefusal::Stopped.message(),
            "refused:stopped".to_string(),
        ),
        Word::Fulcrum(AskOutcome::CallerDisconnected) => (
            RootErrorCode::Unavailable,
            "Caller disconnected before confirmation.".to_string(),
            "cancelled:caller_disconnected".to_string(),
        ),
        Word::Fulcrum(AskOutcome::MismatchedAct) => (
            RootErrorCode::PermissionDenied,
            "Refused: Fulcrum's confirmation did not match the exact requested act.".to_string(),
            "refused:act_mismatch".to_string(),
        ),
        Word::Fulcrum(AskOutcome::FulcrumUnavailable(detail)) => (
            RootErrorCode::Unavailable,
            format!("Could not confirm act with Fulcrum: {detail}"),
            "refused:fulcrum_unavailable".to_string(),
        ),
    };
    (RootReply::Error { code, message }, op, outcome)
}

/// Serves one already-accepted connection using caller-supplied `PeerCred`
/// (allowing unit tests to verify UID refusal for arbitrary UIDs such as
/// `crowbar-shell` or another account without needing root).
pub(super) fn serve_connection(stream: UnixStream, cred: PeerCred, expected_uid: u32, backend: &dyn Backend) {
    if cred.uid != expected_uid {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "connect".to_string(),
            outcome: "refused:wrong_uid".to_string(),
        });
        return;
    }

    let Ok(cgroup) = backend.peer_cgroup(&stream, cred.pid) else {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "connect".to_string(),
            outcome: "refused:cgroup_unreadable".to_string(),
        });
        return;
    };
    let Ok(off_desktop) = backend.peer_logged_in(&stream, cred.pid) else {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "connect".to_string(),
            outcome: "refused:login_unreadable".to_string(),
        });
        return;
    };

    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let probe_stream = stream.try_clone().ok().map(|s| FramedStream::from_stream(s, 1));
    let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);

    let hello = match framed.read_frame_bytes_before(deadline) {
        Ok(bytes) => bytes,
        Err(err) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "handshake".to_string(),
                outcome: format!("refused:{}", frame_err_label(&err)),
            });
            return;
        }
    };
    if !frames::states_version(&hello, PROTOCOL_VERSION) {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "handshake".to_string(),
            outcome: "refused:version_mismatch".to_string(),
        });
        return;
    }
    if framed.write_version_before(PROTOCOL_VERSION, deadline).is_err() {
        return;
    }

    let raw_request = match framed.read_frame_bytes_before(deadline) {
        Ok(bytes) => bytes,
        Err(err) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "read".to_string(),
                outcome: format!("error:{}", frame_err_label(&err)),
            });
            return;
        }
    };

    let request: RootRequest = match serde_json::from_slice(&raw_request) {
        Ok(req) => req,
        Err(err) => {
            let reply = RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message: format!("Invalid root helper request: {err}"),
            };
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "parse".to_string(),
                outcome: "error:invalid-input".to_string(),
            });
            let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
            return;
        }
    };

    let caller = match attribute_caller(&cgroup, backend.threads_dir_exists(), request.thread_id()) {
        Ok(caller) => caller,
        Err(message) => {
            let reply = RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message,
            };
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "attribute".to_string(),
                outcome: "error:invalid_thread_id".to_string(),
            });
            let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
            return;
        }
    };

    // Cap thread acts at half the connection slots so waiting thread asks cannot starve the person.
    let _thread_act = if matches!(caller, CallerIdentity::Thread { .. })
        && matches!(request, RootRequest::Act { .. } | RootRequest::Batch { .. })
    {
        match AtomicSlot::try_acquire(backend.thread_acts(), MAX_THREAD_ACTS) {
            Some(slot) => Some(slot),
            None => {
                backend.record(AuditEvent {
                    uid: cred.uid,
                    pid: cred.pid,
                    caller: Some(caller),
                    op: "act".to_string(),
                    outcome: "refused:too_many_thread_acts".to_string(),
                });
                let reply = RootReply::Error {
                    code: RootErrorCode::Unavailable,
                    message: format!(
                        "{MAX_THREAD_ACTS} of the Agent's acts as root are under way already. Wait for the person's answers first."
                    ),
                };
                let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
                return;
            }
        }
    } else {
        None
    };

    let caller_closed = || probe_stream.as_ref().is_some_and(FramedStream::is_peer_closed);
    let framed = RefCell::new(framed);
    let client_broken = Cell::new(false);
    let send = |frame: RootReply| {
        if client_broken.get() || matches!(&frame, RootReply::Output { text, .. } if text.is_empty()) {
            return;
        }
        if framed
            .borrow_mut()
            .write_frame_before(&frame, Instant::now() + REPLY_TIMEOUT)
            .is_err()
        {
            // Latch write failures so a stalled caller neither corrupts stream framing nor stalls XBPS per chunk.
            client_broken.set(true);
        }
    };
    let mut emit = send;
    let account = backend.person_account();
    let mut take_password = |act: &str, wrong: bool| -> Taken {
        let mut framed = framed.borrow_mut();
        let ask = RootReply::Password {
            act: act.to_string(),
            account: account.clone(),
            wrong,
        };
        if framed.write_frame_before(&ask, Instant::now() + REPLY_TIMEOUT).is_err() {
            return Taken::Gone;
        }
        match framed.read_secret_frame_before(MAX_PASSWORD_FRAME, Instant::now() + root_password::PASSWORD_TIMEOUT) {
            Ok(frame) => password_from_frame(frame.as_bytes()).map_or(Taken::Malformed, Taken::Password),
            Err(FrameError::TimedOut) => Taken::TimedOut,
            Err(FrameError::TooLong { .. }) => Taken::Malformed,
            Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::InvalidData => Taken::Malformed,
            Err(_) => Taken::Gone,
        }
    };
    let mut take_turn = |restart, packages| {
        send(RootReply::YourTurn { restart, packages });
        if client_broken.get() {
            return Err("The caller went.".to_string());
        }
        let turn = framed.borrow_mut().read_frame_before(Instant::now() + TURN_TIMEOUT);
        let UpdateTurn::GoOn { keep } = turn.map_err(|e| match e {
            FrameError::TimedOut => "The apps were not in place within two hours.".to_string(),
            e => format!("The caller did not say that the apps are in place: {e}"),
        })?;
        let keep = CleanUpRequest { keep };
        keep.check()?;
        Ok(keep.keep.into_iter().collect())
    };
    let mut selection_current = |record| {
        send(RootReply::CheckSelection { record });
        !client_broken.get()
            && framed
                .borrow_mut()
                .read_frame_before::<crowbar_ipc::root_helper::SelectionCheck>(Instant::now() + Duration::from_secs(30))
                .is_ok_and(|answer| answer.current)
    };
    let mut link = CallerLink {
        off_desktop,
        persons_own: matches!(cgroup, CgroupCaller::Other),
        take_password: &mut take_password,
        take_turn: &mut take_turn,
        selection_current: &mut selection_current,
    };
    let (reply, op, outcome) = handle_request(request, caller.clone(), &caller_closed, backend, &mut emit, &mut link);
    backend.record(AuditEvent {
        uid: cred.uid,
        pid: cred.pid,
        caller: Some(caller),
        op,
        outcome,
    });
    if !client_broken.get() {
        let _ = framed
            .borrow_mut()
            .write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
    }
}

fn frame_err_label(err: &FrameError) -> &'static str {
    match err {
        FrameError::TooLong { .. } => "frame_too_long",
        FrameError::TimedOut => "timed_out",
        FrameError::Closed => "closed",
        FrameError::VersionMismatch { .. } => "version_mismatch",
        FrameError::Json(_) => "invalid_json",
        FrameError::Io(_) => "io_error",
    }
}

/// Accepts and serves one connection synchronously using real `SO_PEERCRED`.
#[cfg(test)]
pub(super) fn serve_one(listener: &UnixListener, expected_uid: u32, backend: &dyn Backend) {
    let Ok((stream, _)) = listener.accept() else {
        return;
    };
    let Ok(cred) = peer_cred(&stream) else {
        backend.record(AuditEvent {
            uid: u32::MAX,
            pid: 0,
            caller: None,
            op: "connect".to_string(),
            outcome: "refused:peercred_failed".to_string(),
        });
        return;
    };
    serve_connection(stream, cred, expected_uid, backend);
}

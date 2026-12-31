use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{
    AskAct, CallerIdentity, FULCRUM_ASK_VERSION, FulcrumAskDecision, FulcrumAskReply, FulcrumAskRequest,
    MAX_REPLY_FRAME,
};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const FULCRUM_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a thread's waiting ask tries Fulcrum again while Fulcrum is away.
const FULCRUM_RETRY_INTERVAL: Duration = Duration::from_millis(250);

static NEXT_ASK_ID: AtomicU64 = AtomicU64::new(1);

/// Result of consulting Fulcrum's root-only ask socket for an exact act.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AskOutcome {
    /// Fulcrum replied `yes` echoing the exact ask ID and every word of the
    /// exact act, byte for byte.
    Approved,
    /// The person refused (`no`, Escape, or No button).
    Refused,
    /// A Stop refused it at Fulcrum (`no` with the reason `stopped`).
    Stopped,
    /// The caller disconnected before the person decided; ask was cancelled.
    CallerDisconnected,
    /// Fulcrum replied `yes` with a mismatched ID, or an act that differs
    /// from the one sent in any byte of any word, in a row's kind, or in
    /// the order or count of its rows or acts.
    MismatchedAct,
    /// Fulcrum was unreachable, closed the socket, or sent a malformed reply.
    FulcrumUnavailable(String),
}

/// Asks Fulcrum over its root-only socket for a real `yes` to `act`,
/// cancelling the ask immediately if `caller_closed` becomes true while waiting.
pub(super) fn ask_fulcrum_on_socket(
    fulcrum_socket: &Path,
    caller_closed: &dyn Fn() -> bool,
    act: &AskAct,
    caller: &CallerIdentity,
) -> AskOutcome {
    let deadline = Instant::now() + FULCRUM_HANDSHAKE_TIMEOUT;
    let mut fulcrum = match FramedStream::connect_before(fulcrum_socket, MAX_REPLY_FRAME, deadline) {
        Ok(stream) => stream,
        Err(err) => return AskOutcome::FulcrumUnavailable(format!("Fulcrum ask socket unavailable: {err}")),
    };
    if let Err(err) = fulcrum.handshake_before(FULCRUM_ASK_VERSION, deadline) {
        return AskOutcome::FulcrumUnavailable(format!("Fulcrum ask handshake failed: {err}"));
    }
    let ask_id = format!(
        "rh-{}-{}",
        std::process::id(),
        NEXT_ASK_ID.fetch_add(1, Ordering::Relaxed)
    );
    let req = FulcrumAskRequest::ask_for(ask_id.clone(), caller, act.clone());
    if let Err(err) = fulcrum.write_frame_before(&req, deadline) {
        return AskOutcome::FulcrumUnavailable(format!("Failed sending ask to Fulcrum: {err}"));
    }

    loop {
        if caller_closed() {
            let _ = fulcrum.write_frame_before(
                &FulcrumAskRequest::Cancel { id: ask_id },
                Instant::now() + Duration::from_secs(1),
            );
            return AskOutcome::CallerDisconnected;
        }
        let poll_deadline = Instant::now() + Duration::from_millis(50);
        let reply: FulcrumAskReply = match fulcrum.read_frame_before(poll_deadline) {
            Ok(reply) => reply,
            Err(FrameError::TimedOut) => continue,
            Err(err) => {
                return AskOutcome::FulcrumUnavailable(format!("Lost connection to Fulcrum while waiting: {err}"));
            }
        };
        return match reply {
            FulcrumAskReply::Ask {
                id,
                decision,
                act: echoed,
                reason,
            } => match decision {
                FulcrumAskDecision::No if reason.as_deref() == Some("stopped") => AskOutcome::Stopped,
                FulcrumAskDecision::No => AskOutcome::Refused,
                FulcrumAskDecision::Yes => {
                    if id == ask_id && echoed == *act && (!act.requires_person() || reason.is_none()) {
                        AskOutcome::Approved
                    } else {
                        AskOutcome::MismatchedAct
                    }
                }
            },
            FulcrumAskReply::Error { message } => AskOutcome::FulcrumUnavailable(message),
            FulcrumAskReply::Ok => AskOutcome::FulcrumUnavailable("Unexpected ok frame from Fulcrum".into()),
        };
    }
}

/// Asks Fulcrum for `caller`'s act. The person's ask ends if Fulcrum is away
/// or goes away. A thread's ask waits through it: while the thread's caller
/// stays connected, the helper connects again every
/// [`FULCRUM_RETRY_INTERVAL`] and sends the ask again, which Fulcrum shows
/// afresh, with its half-second wait from the start.
pub(super) fn ask_fulcrum_waiting_for_thread(
    ask_once: &dyn Fn() -> AskOutcome,
    caller_closed: &dyn Fn() -> bool,
    caller: &CallerIdentity,
    mut on_retry: impl FnMut(&str),
) -> AskOutcome {
    loop {
        let outcome = ask_once();
        let AskOutcome::FulcrumUnavailable(detail) = &outcome else {
            return outcome;
        };
        if !matches!(caller, CallerIdentity::Thread { .. }) || is_protocol_refusal(detail) {
            return outcome;
        }
        on_retry(detail);
        let until = Instant::now() + FULCRUM_RETRY_INTERVAL;
        while Instant::now() < until {
            if caller_closed() {
                return AskOutcome::CallerDisconnected;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if caller_closed() {
            return AskOutcome::CallerDisconnected;
        }
    }
}

/// Whether Fulcrum answered the ask with an error of its own (it is there,
/// and said why it would not show the ask), as against being away.
pub(super) fn is_protocol_refusal(detail: &str) -> bool {
    !(detail.starts_with("Fulcrum ask socket unavailable")
        || detail.starts_with("Fulcrum ask handshake failed")
        || detail.starts_with("Failed sending ask to Fulcrum")
        || detail.starts_with("Lost connection to Fulcrum while waiting"))
}

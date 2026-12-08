//! Wire-protocol types, typed `crowbar-protocol` serializers, and shared message
//! constants for Lever's Unix socket API.

use crate::harness::{self, EffortOption, HarnessCommand, ModelCatalog};
use crate::log::{Event, Log};
use crate::store::{
    ActRecord, NoteRecord, QueuedRecord, RequestRecord, SteerRecord, SubagentRecord, ThreadRecord, ThreadSummary,
    TurnRecord,
};
use crowbar_protocol::lever::{
    self as wire, ActWire, CommandInfo, DesktopContext, EffortInfo, ModeInfo, ModelInfo, NoteWire, Offer, QueuedWire,
    RequestAnswer, RequestWire, ResumedWire, ShareAudit, ShareRequestWire, SteerWire, SubagentEventWire,
    SubagentMessage, SubagentWire, TurnWire,
};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Metadata subscription for the drawer's thread list.
pub const THREAD_LIST_SUBSCRIPTION: &str = "@thread-list";

/// The key peers that sent `watch` are subscribed under. No thread has it.
pub(super) const ACTIVITY: &str = "*activity";

/// Why a subagent the harness took up again after it restarted is shown as
/// failed, though it may go on.
pub(super) const UNFOLLOWED_MESSAGE: &str = "The Agent took up this subagent again after its harness restarted. The harness \
     does not pass on what it does or asks now, so it cannot be followed here.";
/// Why a message whose prompt was held ended unsent.
pub(super) const NOT_SENT_MESSAGE: &str =
    "Not sent: the Agent went on by itself before your message went out. Send it again.";
/// What a turn failed with when the harness finished it and Lever's database
/// did not take all of it.
pub(super) const UNSAVED_MESSAGE: &str = "Lever could not save all of this turn.";
/// What a turn failed with when the database did not take the session the
/// harness gave its thread.
pub(super) const UNSAVED_SESSION_MESSAGE: &str = "Lever could not save this thread's session.";
/// What Lever says when free hosted Models are off and no provider is signed in.
pub(super) const NO_MODEL_MESSAGE: &str =
    "No Model is available. Run `crowbar-agent free-models on` or `crowbar-agent login`.";
/// The note a thread gets when its harness session could not be picked up
/// again, and what Lever keeps as that note's source.
pub(super) const NEW_SESSION_NOTE: &str = "The harness could not pick this thread's session up again. It began a new one, which has none of the turns before.";
pub(super) const NEW_SESSION_SOURCE: &str = r#"{"lever":"new-session"}"#;
/// Why a message sent while a turn works is refused when it would change what
/// the turn runs with.
pub(super) const STEER_CHANGES_MESSAGE: &str = "A message sent while the thread works cannot change its mode, Model, or \
     effort. Send it without them, or when the turn ends.";

/// One broadcast event targeted at peers subscribed to `thread_id`.
pub struct Broadcast {
    pub thread_id: String,
    pub message: Value,
}

/// One deferred reply targeted at a specific peer connection.
pub struct PeerReply {
    pub peer_id: u64,
    pub message: Value,
    pub subscribe: Option<String>,
}

/// Outbound messages produced by harness activity or timers.
#[derive(Default)]
pub struct Effects {
    pub broadcasts: Vec<Broadcast>,
    pub replies: Vec<PeerReply>,
}

impl Effects {
    pub(super) fn extend(&mut self, other: Effects) {
        self.broadcasts.extend(other.broadcasts);
        self.replies.extend(other.replies);
    }
}

/// Result of handling one request from a peer.
pub struct RequestOutcome {
    /// Immediate reply, or `None` when the reply waits on the harness.
    pub reply: Option<Value>,
    /// Thread ID to subscribe the requesting peer to, if any.
    pub subscribe: Option<String>,
    /// Broadcasts to emit to subscribed peers after the reply is queued.
    pub broadcasts: Vec<Broadcast>,
}

/// Serializes any typed `crowbar-protocol` wire message to a JSON `Value`.
#[expect(clippy::expect_used, reason = "wire protocol messages are always JSON-serializable")]
pub(super) fn to_wire<T: Serialize>(msg: &T) -> Value {
    serde_json::to_value(msg).expect("wire protocol message always serializes to JSON")
}

/// Says in the log that the database did not take a write. The database's
/// error names what it could not do, and nothing a thread said.
pub(super) fn store_failed(log: &mut Log, err: &str) {
    let _ = log.write(Event::Error, &format!("storage: {err}"));
}

pub(super) fn ok_json() -> Value {
    to_wire(&wire::Reply::Ok)
}

/// What a `thread-updated` event says changed about a thread: each field
/// that is set is one that changed.
#[derive(Default)]
pub(super) struct ThreadChange {
    pub(super) title: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) instance: Option<String>,
    pub(super) mode: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<Option<String>>,
    pub(super) unread: Option<bool>,
    pub(super) titling: Option<bool>,
}

/// A `thread-updated` event, to whoever watches the thread.
pub(super) fn thread_updated(thread_id: &str, change: ThreadChange) -> Broadcast {
    Broadcast {
        thread_id: thread_id.to_string(),
        message: to_wire(&wire::Event::ThreadUpdated {
            thread: thread_id.to_string(),
            title: change.title,
            cwd: change.cwd,
            instance: change.instance,
            harness_name: None,
            mode: change.mode,
            model: change.model,
            effort: change.effort,
            unread: change.unread,
            titling: change.titling,
        }),
    }
}

/// The event that ends a turn with nothing more to say: `done`, `stopped`,
/// or `interrupted`.
pub(super) fn turn_ended_json(state: TurnEnd, thread_id: &str, turn: u64) -> Value {
    let thread = thread_id.to_string();
    to_wire(&match state {
        TurnEnd::Done => wire::Event::Done { thread, turn },
        TurnEnd::Stopped => wire::Event::Stopped { thread, turn },
        TurnEnd::Interrupted => wire::Event::Interrupted { thread, turn },
    })
}

#[derive(Clone, Copy)]
pub(super) enum TurnEnd {
    Done,
    Stopped,
    Interrupted,
}

pub(super) fn turn_failed_json(thread_id: &str, turn: u64, message: &str) -> Value {
    to_wire(&wire::Event::Failed {
        thread: thread_id.to_string(),
        turn,
        message: message.to_string(),
    })
}

pub(super) fn text_event_json(thread_id: &str, turn: u64, text: String) -> Value {
    to_wire(&wire::Event::Text {
        thread: thread_id.to_string(),
        turn,
        text,
    })
}

pub(super) fn subagent_text_event_json(
    thread_id: &str,
    turn: u64,
    subagent_id: &str,
    role: &str,
    text: String,
) -> Value {
    to_wire(&wire::Event::SubagentText {
        thread: thread_id.to_string(),
        turn,
        subagent: subagent_id.to_string(),
        role: role.to_string(),
        text,
    })
}

pub(super) fn mcp_result_json(ok: bool, text: String, image: Option<wire::McpImageBlock>) -> Value {
    to_wire(&wire::Reply::McpResult { ok, text, image })
}

pub(super) fn error_json(code: &str, message: &str) -> Value {
    to_wire(&wire::Reply::Error {
        code: code.to_string(),
        message: message.to_string(),
        request: None,
        thread: None,
    })
}

/// Names the thread in the refusal of an `archive` or `delete`: a client
/// that asked from a row in its list, with another thread open, does not
/// take the refusal to be about the open one. Any other reply is left as
/// it is.
pub(super) fn refusal_about(mut reply: Value, thread: &str) -> Value {
    if reply["reply"] == "error" {
        reply["thread"] = Value::String(thread.to_string());
    }
    reply
}

pub(super) fn error_outcome(code: &str, message: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(error_json(code, message)),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

pub(super) fn error_json_for_request(code: &str, message: &str, request: &str) -> Value {
    to_wire(&wire::Reply::Error {
        code: code.to_string(),
        message: message.to_string(),
        request: Some(request.to_string()),
        thread: None,
    })
}

pub(super) fn error_outcome_for_request(code: &str, message: &str, request: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(error_json_for_request(code, message, request)),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

fn offer_from_catalog(
    instance: Option<&str>,
    catalog: &ModelCatalog,
    models: Vec<ModelInfo>,
    free_hosted_models: bool,
    steering: bool,
) -> Offer {
    let modes = catalog
        .modes
        .iter()
        .map(|m| ModeInfo {
            id: m.clone(),
            name: harness::mode_name(m).unwrap_or(m).to_string(),
        })
        .collect();
    Offer {
        instance: instance.map(str::to_string),
        supported: catalog.supported,
        models,
        default_model: catalog.default_model.clone(),
        free_hosted_models,
        modes,
        steering,
    }
}

pub(super) fn models_reply_json(
    instance: Option<&str>,
    catalog: &ModelCatalog,
    models: Vec<ModelInfo>,
    free_hosted_models: bool,
    steering: bool,
) -> Value {
    to_wire(&wire::Reply::Models(offer_from_catalog(
        instance,
        catalog,
        models,
        free_hosted_models,
        steering,
    )))
}

pub(super) fn models_event_json(
    instance: Option<&str>,
    catalog: &ModelCatalog,
    models: Vec<ModelInfo>,
    free_hosted_models: bool,
    steering: bool,
) -> Value {
    to_wire(&wire::Event::Models(offer_from_catalog(
        instance,
        catalog,
        models,
        free_hosted_models,
        steering,
    )))
}

pub(super) fn efforts_reply_json(instance: Option<&str>, model: &str, levels: &[EffortOption]) -> Value {
    to_wire(&wire::Reply::Efforts {
        instance: instance.map(str::to_string),
        model: model.to_string(),
        efforts: levels
            .iter()
            .map(|level| EffortInfo {
                id: level.id.clone(),
                name: level.name.clone(),
            })
            .collect(),
    })
}

pub(super) fn commands_wire(commands: &[HarnessCommand]) -> Vec<CommandInfo> {
    commands
        .iter()
        .map(|command| CommandInfo {
            name: command.name.clone(),
            description: command.description.clone(),
            hint: command.hint.clone(),
        })
        .collect()
}

pub(super) fn thread_summary_wire(t: &ThreadSummary, harness_name: Option<String>) -> wire::ThreadSummary {
    wire::ThreadSummary {
        archived: t.archived,
        thread: t.id.clone(),
        title: t.title.clone(),
        cwd: t.cwd.clone(),
        instance: t.harness_instance.clone(),
        harness_name: harness_name.or_else(|| t.harness_name.clone()),
        model: t.model.clone(),
        effort: t.effort.clone(),
        started: t.started,
        updated: t.updated,
        turns: t.turns,
        state: t.state.clone(),
        working: t.working,
        waiting: t.waiting,
        subagents: t.subagents,
        mode: Some(t.mode.clone()),
        unread: t.unread,
        titling: false,
    }
}

pub(super) fn thread_record_json(r: &ThreadRecord, harness_name: Option<String>) -> Value {
    to_wire(&wire::Reply::Resumed(ResumedWire {
        thread: r.id.clone(),
        title: r.title.clone(),
        cwd: r.cwd.clone(),
        instance: r.harness_instance.clone(),
        harness_name: harness_name.or_else(|| r.harness_name.clone()),
        started: r.started,
        updated: r.updated,
        working: r.working,
        mode: Some(r.mode.clone()),
        model: r.model.clone(),
        effort: r.effort.clone(),
        turns: r.turns.iter().map(turn_wire).collect(),
    }))
}

fn context_from_value(value: &Option<Value>) -> Option<DesktopContext> {
    value
        .as_ref()
        .and_then(|v| serde_json::from_value::<DesktopContext>(v.clone()).ok())
}

fn turn_wire(t: &TurnRecord) -> TurnWire {
    TurnWire {
        turn: t.turn,
        message: t.message.clone(),
        answer: t.answer.clone(),
        state: t.state.clone(),
        error: t.error.clone(),
        started: Some(t.started),
        ended: t.ended,
        mode: t.mode.clone(),
        origin: t.origin.clone(),
        context: context_from_value(&t.context),
        shares: t.shares.clone(),
        acts: t.acts.iter().map(act_wire).collect(),
        requests: t.requests.iter().map(request_wire).collect(),
        share_requests: t.share_requests.clone(),
        notes: t.notes.iter().map(note_wire).collect(),
        subagents: t.subagents.iter().map(subagent_wire).collect(),
        steered: t.steered.iter().map(steer_wire).collect(),
        queued: t.queued.iter().map(queued_wire).collect(),
    }
}

fn queued_wire(q: &QueuedRecord) -> QueuedWire {
    QueuedWire {
        id: q.id.clone(),
        text: q.text.clone(),
        state: q.state.clone(),
        context: context_from_value(&q.context),
    }
}

/// A `queued` event: a message that waits behind a turn, and each change to
/// it.
pub(super) fn queued_event_json(thread_id: &str, turn: u64, q: &QueuedRecord) -> Value {
    to_wire(&wire::Event::Queued {
        thread: thread_id.to_string(),
        turn,
        queued: queued_wire(q),
    })
}

fn steer_wire(s: &SteerRecord) -> SteerWire {
    SteerWire {
        text: s.text.clone(),
        at: Some(s.at),
        context: context_from_value(&s.context),
        shares: s.shares.clone(),
    }
}

pub(super) fn share_request_event_json(thread_id: &str, turn: u64, request: &ShareRequestWire) -> Value {
    to_wire(&wire::Event::ShareRequest {
        thread: thread_id.to_string(),
        turn,
        request: request.clone(),
    })
}

pub(super) fn turn_shares_event_json(thread_id: &str, turn: u64, shares: &[ShareAudit]) -> Value {
    to_wire(&wire::Event::TurnShares {
        thread: thread_id.to_string(),
        turn,
        shares: shares.to_vec(),
    })
}

fn subagent_wire(s: &SubagentRecord) -> SubagentWire {
    SubagentWire {
        id: s.id.clone(),
        title: s.title.clone(),
        state: s.state.clone(),
        error: s.error.clone(),
        started: Some(s.started),
        ended: s.ended,
        messages: s
            .messages
            .iter()
            .map(|m| SubagentMessage {
                role: m.role.clone(),
                text: m.text.clone(),
            })
            .collect(),
        acts: s.acts.iter().map(act_wire).collect(),
    }
}

pub(super) fn subagent_event_json(thread_id: &str, turn: u64, s: &SubagentRecord) -> Value {
    to_wire(&wire::Event::Subagent {
        thread: thread_id.to_string(),
        turn,
        subagent: SubagentEventWire {
            id: s.id.clone(),
            title: s.title.clone(),
            state: s.state.clone(),
            error: s.error.clone(),
            started: Some(s.started),
            ended: s.ended,
            messages: Vec::new(),
            acts: Vec::new(),
        },
    })
}

pub(super) fn subagent_act_event_json(thread_id: &str, turn: u64, subagent_id: &str, a: &ActRecord) -> Value {
    to_wire(&wire::Event::SubagentAct {
        thread: thread_id.to_string(),
        turn,
        subagent: subagent_id.to_string(),
        act: act_wire(a),
    })
}

fn act_wire(a: &ActRecord) -> ActWire {
    ActWire {
        id: a.id.clone(),
        kind: a.kind.clone(),
        title: a.title.clone(),
        state: a.state.clone(),
        detail: a.detail.clone(),
        at: a.at,
    }
}

pub(super) fn act_event_json(thread_id: &str, turn: u64, a: &ActRecord) -> Value {
    to_wire(&wire::Event::Act {
        thread: thread_id.to_string(),
        turn,
        act: act_wire(a),
    })
}

fn request_wire(r: &RequestRecord) -> RequestWire {
    RequestWire {
        id: r.id.clone(),
        act: r.act.clone(),
        subagent: r.subagent.clone(),
        kind: r.kind.clone(),
        title: r.title.clone(),
        detail: r.detail.clone(),
        path: r.path.clone(),
        answers: r
            .answers
            .iter()
            .map(|(answer, name)| RequestAnswer {
                answer: answer.clone(),
                name: name.clone(),
            })
            .collect(),
        questions: r.questions.clone(),
        state: r.state.clone(),
        answer: r.answer.clone(),
    }
}

pub(super) fn request_event_json(thread_id: &str, turn: u64, r: &RequestRecord) -> Value {
    to_wire(&wire::Event::Request {
        thread: thread_id.to_string(),
        turn,
        request: request_wire(r),
    })
}

fn note_wire(n: &NoteRecord) -> NoteWire {
    NoteWire {
        id: n.id.clone(),
        text: n.text.clone(),
    }
}

pub(super) fn initial_title(text: &str) -> String {
    let first_line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Thread");
    let mut title = String::new();
    for ch in first_line.chars().take(80) {
        title.push(ch);
    }
    title
}

pub(super) fn default_cwd() -> String {
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty() && Path::new(h).is_absolute())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .and_then(|p| p.to_str().map(str::to_string))
        })
        .unwrap_or_else(|| "/".to_string())
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

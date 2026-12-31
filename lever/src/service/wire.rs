//! Wire-protocol types, typed `crowbar-protocol` serializers, and shared message
//! constants for Lever's Unix socket API.

pub(super) use crate::channel::{Broadcast, Effects, EventFrame, PeerReply, ReplyFrame};
use crate::harness::{self, EffortOption, HarnessCommand, ModelCatalog};
use crate::log::{Event, Log};
use crate::store::{
    ActRecord, CompactionRecord, NoteRecord, PlacedVideo, QueuedRecord, RequestRecord, SteerRecord, SubagentRecord,
    ThoughtRecord, ThreadMoveRecord, ThreadRecord, ThreadSummary, TurnRecord,
};
use crowbar_protocol::lever::{
    self as wire, ActWire, CommandInfo, CompactionWire, EffortInfo, ErrorCode, ModeInfo, ModelInfo, NoteWire, Offer,
    PendingMoveWire, QueuedWire, RequestAnswer, RequestWire, ResumedWire, ShareAudit, ShareRequestWire, SteerWire,
    SubagentEventWire, SubagentMessage, SubagentWire, ThoughtWire, ThreadMoveWire, TurnWire,
};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Metadata subscription for the drawer's thread list.
pub const THREAD_LIST_SUBSCRIPTION: &str = "@thread-list";
pub const DRAWER_LIST_SUBSCRIPTION: &str = "@drawer-list";
pub(super) const PROJECTS_SUBSCRIPTION: &str = "@projects";

/// The key peers that sent `watch` are subscribed under. No thread has it.
pub(super) const ACTIVITY: &str = "*activity";

/// The subscription a `waits` op with `watch` puts a peer under. No thread has it.
pub(super) const WAITS_SUBSCRIPTION: &str = "*waits";

/// Whether a peer subscribed under `subscription` watches a thread, and
/// not the thread list, activity, or waits.
pub fn names_a_thread(subscription: &str) -> bool {
    ![
        THREAD_LIST_SUBSCRIPTION,
        DRAWER_LIST_SUBSCRIPTION,
        ACTIVITY,
        WAITS_SUBSCRIPTION,
        PROJECTS_SUBSCRIPTION,
    ]
    .contains(&subscription)
}

pub(super) const STOP_UNSAVED: &str = "Lever asked the work to stop but could not save the Stop. It will try again.";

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
/// The note a thread gets when its harness session could not be picked up
/// again, and what Lever keeps as that note's source.
pub(super) const NEW_SESSION_NOTE: &str = "The harness could not pick this thread's session up again. It began a new one, which has none of the turns before.";
pub(super) const NEW_SESSION_SOURCE: &str = r#"{"lever":"new-session"}"#;
pub(super) const SWITCH_OFF_SOURCE: &str = r#"{"lever":"switch-off"}"#;
pub(super) const HARNESS_EXITED_SOURCE: &str = r#"{"lever":"harness-exited"}"#;
/// Why a message sent while a turn works is refused when it would change what
/// the turn runs with.
pub(super) const STEER_CHANGES_MESSAGE: &str = "A message sent while the thread works cannot change its mode, Model, \
     effort, or switches. Send it without them, or when the turn ends.";

impl ReplyFrame {
    /// The contract's reply, when this is one.
    pub(super) fn as_reply(&self) -> Option<&wire::Reply> {
        match self {
            Self::Reply(reply) => Some(reply),
            _ => None,
        }
    }

    /// The code of a reply that refuses a request.
    pub(super) fn refusal_code(&self) -> Option<&ErrorCode> {
        match self {
            Self::UnnamedThreadRefused(refused) => Some(&refused.code),
            _ => match self.as_reply()? {
                wire::Reply::Error { code, .. } | wire::Reply::ThreadRefused { code, .. } => Some(code),
                _ => None,
            },
        }
    }

    /// What a reply that refuses a request says to the person.
    pub(super) fn refusal_message(&self) -> Option<&str> {
        match self {
            Self::UnnamedThreadRefused(refused) => Some(&refused.message),
            _ => match self.as_reply()? {
                wire::Reply::Error { message, .. } | wire::Reply::ThreadRefused { message, .. } => Some(message),
                _ => None,
            },
        }
    }

    pub(super) fn for_draft(self, key: Option<String>) -> Self {
        match key {
            Some(key) => self.for_request(key),
            None => self,
        }
    }

    pub(crate) fn names_no_request(&self) -> bool {
        matches!(
            self.as_reply(),
            Some(wire::Reply::Error {
                request: None,
                thread: None,
                ..
            })
        )
    }

    pub(crate) fn for_request(mut self, key: String) -> Self {
        if let Self::Reply(reply) = &mut self
            && let wire::Reply::Error { request, .. } = reply.as_mut()
        {
            *request = Some(key);
        }
        self
    }

    pub(super) fn is_error(&self) -> bool {
        matches!(self.as_reply(), Some(wire::Reply::Error { .. }))
    }

    /// The turn a message became, when this reply says Lever took it as a
    /// turn of its own.
    pub(super) fn sent_turn(&self) -> Option<u64> {
        match self.as_reply()? {
            wire::Reply::Sent { turn, .. } => Some(*turn),
            _ => None,
        }
    }
}

impl Effects {
    pub(super) fn into_outcome(self) -> RequestOutcome {
        let (reply, subscribe) = self
            .replies
            .into_iter()
            .next()
            .map_or((None, None), |reply| (Some(reply.message), reply.subscribe));
        RequestOutcome {
            reply,
            subscribe,
            broadcasts: self.broadcasts,
        }
    }

    pub(super) fn extend(&mut self, other: Effects) {
        self.broadcasts.extend(other.broadcasts);
        self.replies.extend(other.replies);
    }

    pub(super) fn push_outcome(&mut self, peer_id: Option<u64>, outcome: RequestOutcome) {
        if let (Some(peer_id), Some(message)) = (peer_id, outcome.reply) {
            self.replies.push(PeerReply {
                peer_id,
                message,
                subscribe: outcome.subscribe,
            });
        }
        self.broadcasts.extend(outcome.broadcasts);
    }
}

/// Result of handling one request from a peer.
#[derive(Default)]
pub(super) struct RequestOutcome {
    /// Immediate reply, or `None` when the reply waits on the harness.
    pub(super) reply: Option<ReplyFrame>,
    /// Thread ID to subscribe the requesting peer to, if any.
    pub(super) subscribe: Option<String>,
    /// Broadcasts to emit to subscribed peers after the reply is queued.
    pub(super) broadcasts: Vec<Broadcast>,
}

impl RequestOutcome {
    pub(super) fn storage_failure(&self) -> bool {
        self.reply.as_ref().and_then(ReplyFrame::refusal_code) == Some(&ErrorCode::StorageError)
    }
}

/// Serializes a typed wire message to the JSON `Value` that goes on a socket
/// or into the record.
#[expect(clippy::expect_used, reason = "wire protocol messages are always JSON-serializable")]
pub(super) fn to_wire<T: Serialize>(msg: &T) -> Value {
    serde_json::to_value(msg).expect("wire protocol message always serializes to JSON")
}

/// Says in the log that the database did not take a write. The database's
/// error names what it could not do, and nothing a thread said.
pub(super) fn store_failed(log: &mut Log, err: &str) {
    let _ = log.write(Event::Error, &format!("storage: {err}"));
}

pub(super) fn goals_changed(project: String, thread: String) -> Broadcast {
    goal_activity(project, thread, None)
}

pub(super) fn goal_activity(project: String, thread: String, notice: Option<wire::IntegrationNotice>) -> Broadcast {
    let (check_run, review_id) = wire::IntegrationNotice::ids(notice);
    Broadcast {
        thread_id: PROJECTS_SUBSCRIPTION.to_owned(),
        message: wire::Event::GoalsChanged {
            version: wire::GOAL_VERSION,
            project,
            thread,
            check_run,
            review_id,
        }
        .into(),
    }
}

pub(super) fn notes_changed(project: String) -> Broadcast {
    Broadcast {
        thread_id: PROJECTS_SUBSCRIPTION.to_string(),
        message: wire::Event::NotesChanged { project }.into(),
    }
}

pub(super) fn files_edited(thread: Option<String>, notice: Option<wire::IntegrationNotice>) -> Broadcast {
    let (run_id, review_id) = wire::IntegrationNotice::ids(notice);
    Broadcast {
        thread_id: PROJECTS_SUBSCRIPTION.to_string(),
        message: wire::Event::FilesEdited {
            thread,
            run_id,
            review_id,
        }
        .into(),
    }
}

pub(super) fn ok_reply() -> ReplyFrame {
    wire::Reply::Ok.into()
}

/// What a `thread-updated` event says changed about a thread: each field
/// that is set is one that changed.
#[derive(Default)]
pub(super) struct ThreadChange {
    pub(super) title: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) instance: Option<String>,
    pub(super) session_instance: Option<String>,
    pub(super) harness_name: Option<String>,
    pub(super) mode: Option<String>,
    pub(super) access_source: Option<wire::AccessSource>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<Option<String>>,
    pub(super) switches: Option<harness::Switches>,
    pub(super) pending_move: Option<Option<PendingMoveWire>>,
    pub(super) unread: Option<bool>,
    pub(super) titling: Option<bool>,
}

/// A `thread-updated` event, to whoever watches the thread.
pub(super) fn thread_updated(thread_id: &str, change: ThreadChange) -> Broadcast {
    Broadcast {
        thread_id: thread_id.to_string(),
        message: wire::Event::ThreadUpdated {
            thread: thread_id.to_string(),
            title: change.title,
            cwd: change.cwd,
            instance: change.instance,
            session_instance: change.session_instance,
            harness_name: change.harness_name,
            mode: change.mode,
            access_source: change.access_source,
            model: change.model,
            effort: change.effort,
            switches: change.switches,
            pending_move: change.pending_move,
            unread: change.unread,
            titling: change.titling,
        }
        .into(),
    }
}

pub(super) fn include_name(names: &mut Vec<String>, text: &str) {
    if names.len() >= 3 {
        return;
    }
    let mut chars = text.lines().next().unwrap_or_default().trim().chars();
    let mut name: String = chars.by_ref().take(60).collect();
    if chars.next().is_some() {
        name.push('…');
    }
    if !name.is_empty() && !names.contains(&name) {
        names.push(name);
    }
}

/// A `thread-moved` event, to whoever watches the thread.
pub(super) fn thread_moved(thread_id: &str, moved: ThreadMoveWire) -> Broadcast {
    Broadcast {
        thread_id: thread_id.to_string(),
        message: wire::Event::ThreadMoved {
            thread: thread_id.to_string(),
            moved,
        }
        .into(),
    }
}

/// The event that ends a turn with nothing more to say: `done` or `stopped`.
pub(super) fn turn_ended(state: TurnEnd, thread_id: &str, turn: u64) -> EventFrame {
    let thread = thread_id.to_string();
    (match state {
        TurnEnd::Done => wire::Event::Done { thread, turn },
        TurnEnd::Stopped => wire::Event::Stopped { thread, turn },
    })
    .into()
}

#[derive(Clone, Copy)]
pub(super) enum TurnEnd {
    Done,
    Stopped,
}

pub(super) fn text_event(thread_id: &str, turn: u64, text: String) -> EventFrame {
    wire::Event::Text {
        thread: thread_id.to_string(),
        turn,
        text,
    }
    .into()
}

pub(super) fn thought_event(
    thread_id: &str,
    turn: u64,
    thought_id: &str,
    text: String,
    at: u64,
    seq: u64,
) -> EventFrame {
    wire::Event::Thought {
        thread: thread_id.to_string(),
        turn,
        thought: thought_id.to_string(),
        text,
        at: Some(at),
        seq: Some(seq),
    }
    .into()
}

pub(super) fn act_output_event(thread_id: &str, turn: u64, act_id: &str, text: String) -> EventFrame {
    wire::Event::ActOutput {
        thread: thread_id.to_string(),
        turn,
        act: act_id.to_string(),
        text,
    }
    .into()
}

pub(super) fn compaction_event(thread_id: &str, turn: u64, c: &CompactionRecord) -> EventFrame {
    wire::Event::Compaction {
        thread: thread_id.to_string(),
        turn,
        compaction: compaction_wire(c),
    }
    .into()
}

pub(super) fn subagent_text_event(
    thread_id: &str,
    turn: u64,
    subagent_id: &str,
    role: &str,
    text: String,
    seq: Option<u64>,
) -> EventFrame {
    wire::Event::SubagentText {
        thread: thread_id.to_string(),
        turn,
        subagent: subagent_id.to_string(),
        role: role.to_string(),
        text,
        seq,
    }
    .into()
}

pub(super) fn thread_receipt(reply: &ReplyFrame, link: &str, queued_note: &str) -> ReplyFrame {
    let value = match reply.as_reply() {
        Some(wire::Reply::Sent { thread, turn, .. }) => {
            serde_json::json!({"thread_id":thread,"link":link,"delivered":"started","turn":turn,"state":"working"})
        }
        Some(wire::Reply::Queued { thread, queued, .. }) => {
            serde_json::json!({
                "thread_id": thread, "link": link, "delivered": "queued", "queued_id": queued, "state": "working",
                "note": queued_note
            })
        }
        _ => return thread_failure(reply),
    };
    mcp_result(true, value.to_string(), None)
}

pub(super) fn mode_set(thread: &str, mode: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(
            wire::Reply::ModeSet {
                thread: thread.to_owned(),
                mode: mode.to_owned(),
            }
            .into(),
        ),
        subscribe: None,
        broadcasts: vec![thread_updated(
            thread,
            ThreadChange {
                mode: Some(mode.to_owned()),
                ..ThreadChange::default()
            },
        )],
    }
}

pub(super) fn thread_failure(reply: &ReplyFrame) -> ReplyFrame {
    reply
        .refusal_message()
        .map_or_else(unfinished, |message| mcp_result(false, message.into(), None))
}

pub(super) fn unfinished() -> ReplyFrame {
    mcp_result(false, "Lever could not complete the thread action.".into(), None)
}

pub(super) fn mcp_result(ok: bool, text: String, image: Option<wire::McpImageBlock>) -> ReplyFrame {
    wire::Reply::McpResult { ok, text, image }.into()
}

pub(super) fn error_reply(code: ErrorCode, message: &str) -> ReplyFrame {
    wire::Reply::Error {
        code,
        message: message.to_string(),
        request: None,
        thread: None,
    }
    .into()
}

/// Names the thread in the refusal of an `archive` or `delete`: a client
/// that asked from a row in its list, with another thread open, does not
/// take the refusal to be about the open one. Any other reply is left as
/// it is.
pub(super) fn refusal_about(mut reply: ReplyFrame, thread: &str) -> ReplyFrame {
    if let ReplyFrame::Reply(inner) = &mut reply
        && let wire::Reply::Error { thread: about, .. } = inner.as_mut()
    {
        *about = Some(thread.to_string());
    }
    reply
}

pub(super) fn without_request(mut reply: ReplyFrame) -> ReplyFrame {
    if let ReplyFrame::Reply(inner) = &mut reply
        && let wire::Reply::Error { request, .. }
        | wire::Reply::ProjectArchived { request, .. }
        | wire::Reply::Closing { request, .. }
        | wire::Reply::Kept { request, .. } = inner.as_mut()
    {
        *request = None;
    }
    reply
}

pub(super) fn error_outcome(code: ErrorCode, message: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(error_reply(code, message)),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

pub(super) fn guidance_refused(
    target: crowbar_protocol::lever::GuidanceTarget,
    code: ErrorCode,
    message: &str,
) -> RequestOutcome {
    RequestOutcome {
        reply: Some(
            wire::Reply::GuidanceRefused {
                target,
                code,
                message: message.into(),
            }
            .into(),
        ),
        subscribe: None,
        broadcasts: Vec::new(),
    }
}

pub(super) fn error_reply_for_request(code: ErrorCode, message: &str, request: &str) -> ReplyFrame {
    wire::Reply::Error {
        code,
        message: message.to_string(),
        request: Some(request.to_string()),
        thread: None,
    }
    .into()
}

pub(super) fn error_outcome_for_request(code: ErrorCode, message: &str, request: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(error_reply_for_request(code, message, request)),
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
            name: wire::AccessMode::parse(m).map_or_else(
                || harness::mode_name(m).unwrap_or(m).to_string(),
                wire::AccessMode::display_name,
            ),
        })
        .collect();
    Offer {
        instance: instance.map(str::to_string),
        supported: catalog.supported,
        models,
        default_model: catalog.default_model.clone(),
        free_hosted_models,
        modes,
        access_source: catalog.access_source,
        requires_mode: catalog.requires_mode,
        steering,
    }
}

pub(super) fn models_reply(
    instance: Option<&str>,
    catalog: &ModelCatalog,
    models: Vec<ModelInfo>,
    free_hosted_models: bool,
    steering: bool,
    project_start: wire::ProjectStart,
) -> ReplyFrame {
    wire::Reply::Models {
        offer: offer_from_catalog(instance, catalog, models, free_hosted_models, steering),
        project_start,
    }
    .into()
}

pub(super) fn models_event(
    instance: Option<&str>,
    catalog: &ModelCatalog,
    models: Vec<ModelInfo>,
    free_hosted_models: bool,
    steering: bool,
) -> EventFrame {
    wire::Event::Models(offer_from_catalog(
        instance,
        catalog,
        models,
        free_hosted_models,
        steering,
    ))
    .into()
}

pub(super) fn efforts_reply(instance: Option<&str>, model: &str, levels: &[EffortOption]) -> ReplyFrame {
    wire::Reply::Efforts {
        instance: instance.map(str::to_string),
        model: model.to_string(),
        efforts: levels
            .iter()
            .map(|level| EffortInfo {
                id: level.id.clone(),
                name: level.name.clone(),
            })
            .collect(),
    }
    .into()
}

pub(super) fn commands_wire(commands: &[HarnessCommand]) -> Vec<CommandInfo> {
    commands.to_vec()
}

pub(super) fn thread_summary_wire(t: &ThreadSummary, harness_name: String) -> wire::ThreadSummary {
    wire::ThreadSummary {
        moved_away: t.moved_away,
        conversation: t.conversation,
        copy: t.copy.clone(),
        order: Some(t.order),
        last_reply: t.last_reply,
        fork: t.fork.clone().map(Box::new),
        project: t.project.clone(),
        project_choices: t.project_choices.clone(),
        parent: t.parent.clone().map(Box::new),
        side: t.side.clone().map(Box::new),
        archived: t.archived,
        finished: t.finished,
        thread: t.id.clone(),
        title: t.title.clone(),
        cwd: t.cwd.clone(),
        instance: Some(t.harness_instance.clone()),
        harness_name: Some(harness_name),
        model: t.model.clone(),
        effort: t.effort.clone(),
        started: t.started,
        updated: t.updated,
        turns: t.turns,
        state: t.state.clone(),
        working: t.working,
        waiting: t.waiting,
        result_on_hold: t.result_on_hold,
        decisions: Vec::new(),
        pending: Vec::new(),
        queued: t.queued,
        subagents: t.subagents,
        mode: Some(t.mode.clone()),
        unread: t.unread,
        titling: false,
        closing: None,
    }
}

pub(super) fn resumed_thread(
    r: &ThreadRecord,
    harness_name: String,
    pending_move: Option<PendingMoveWire>,
    part: RecordPart,
) -> ResumedWire {
    ResumedWire {
        needs_history: r.needs_history,
        current_turn: part.current_turn,
        copy: r.copy.clone(),
        fork: r.fork.clone().map(Box::new),
        suggestion: None,
        parent: r.parent.clone().map(Box::new),
        side: r.side.clone().map(Box::new),
        earlier_tasks: part.earlier_tasks,
        thread: r.id.clone(),
        title: r.title.clone(),
        cwd: r.cwd.clone(),
        instance: Some(r.harness_instance.clone()),
        session_instance: r.session_instance.clone(),
        harness_name: Some(harness_name),
        started: r.started,
        updated: r.updated,
        working: r.working,
        mode: Some(r.mode.clone()),
        access_source: r.access_source,
        model: r.model.clone(),
        effort: r.effort.clone(),
        switches: r.switches.clone(),
        pending_move,
        moves: r.moves.iter().map(ThreadMoveRecord::to_wire).collect(),
        turns: part.turns,
        seq: part.seq,
        more: part.more,
    }
}

/// The turns of a part of a thread's record, the `seq` it was read at, and
/// whether turns older than its first are left to read.
pub(super) struct RecordPart {
    pub(super) earlier_tasks: Vec<wire::TaskSummary>,
    pub(super) current_turn: Option<u64>,
    pub(super) turns: Vec<TurnWire>,
    pub(super) seq: u64,
    pub(super) more: bool,
}

pub(super) fn turn_wire(t: &TurnRecord) -> TurnWire {
    let mut turn = TurnWire {
        turn: t.turn,
        changes: t.changes,
        message: t.message.clone(),
        answer: t.answer.clone(),
        videos: t.videos.clone(),
        state: t.state.clone(),
        error: t.error.clone(),
        failure: t.failure.clone(),
        retry: None,
        started: Some(t.started),
        ended: t.ended,
        mode: t.mode.clone(),
        origin: t.origin.clone(),
        sender: t.sender.clone(),
        shares: t.shares.clone(),
        images: t.images.clone(),
        documents: t.documents.clone(),
        delegate: t.delegate.clone(),
        acts: t.acts.iter().map(act_wire).collect(),
        thoughts: t.thoughts.iter().map(thought_wire).collect(),
        compactions: t.compactions.iter().map(compaction_wire).collect(),
        requests: t.requests.iter().map(request_wire).collect(),
        share_requests: t.share_requests.clone(),
        notes: t.notes.iter().map(note_wire).collect(),
        subagents: t.subagents.iter().map(subagent_wire).collect(),
        tasks: t.tasks.clone(),
        steered: t.steered.iter().map(steer_wire).collect(),
        queued: t.queued.iter().map(queued_wire).collect(),
        cut: Vec::new(),
    };
    separate_questions_from_acts(&mut turn);
    turn
}

fn separate_questions_from_acts(turn: &mut TurnWire) {
    let linked = |r: &RequestWire| r.kind == "question" && !r.questions.is_empty() && r.act.is_some();
    if !turn.requests.iter().any(linked) {
        return;
    }
    let mut remove_placeholders = |acts: &mut Vec<ActWire>, owner: Option<&str>| {
        acts.retain(|act| {
            if act.kind != "question"
                || act.state != wire::ActState::Pending
                || act.detail.is_some()
                || act.generated_image.is_some()
                || !act.viewed_images.is_empty()
            {
                return true;
            }
            let mut keep = true;
            for request in &mut turn.requests {
                if linked(request)
                    && request.subagent.as_deref() == owner
                    && request.act.as_ref() == Some(&act.id)
                    && request.title == act.title
                {
                    request.title = "Question".into();
                    keep = false;
                }
            }
            keep
        });
    };
    remove_placeholders(&mut turn.acts, None);
    for sub in &mut turn.subagents {
        remove_placeholders(&mut sub.acts, Some(&sub.id));
    }
    for request in turn.requests.iter_mut().filter(|r| linked(r)) {
        request.act = None;
    }
}

fn thought_wire(t: &ThoughtRecord) -> ThoughtWire {
    ThoughtWire {
        id: t.id.clone(),
        text: t.text.clone(),
        at: Some(t.at),
        seq: Some(t.seq),
    }
}

fn compaction_wire(c: &CompactionRecord) -> CompactionWire {
    CompactionWire {
        id: c.id.clone(),
        state: c.state.clone(),
        started: Some(c.started),
        ended: c.ended,
        at: Some(c.at),
        seq: Some(c.seq),
    }
}

fn queued_wire(q: &QueuedRecord) -> QueuedWire {
    QueuedWire {
        id: q.id.clone(),
        text: q.text.clone(),
        state: q.state.clone(),
        images: q.images.clone(),
        documents: q.documents.clone(),
        delegate: q.delegate.clone(),
        sender: q.sender.clone(),
    }
}

/// A `queued` event: a message that waits behind a turn, and each change to
/// it.
pub(super) fn queued_event(thread_id: &str, turn: u64, q: &QueuedRecord) -> EventFrame {
    wire::Event::Queued {
        thread: thread_id.to_string(),
        turn,
        queued: queued_wire(q),
    }
    .into()
}

fn steer_wire(s: &SteerRecord) -> SteerWire {
    SteerWire {
        text: s.text.clone(),
        at: Some(s.at),
        seq: Some(s.seq),
        created_at: Some(s.created_at),
        shares: s.shares.clone(),
        images: s.images.clone(),
        documents: s.documents.clone(),
        sender: s.sender.clone(),
    }
}

pub(super) fn share_request_event(thread_id: &str, turn: u64, request: &ShareRequestWire) -> EventFrame {
    wire::Event::ShareRequest {
        thread: thread_id.to_string(),
        turn,
        request: request.clone(),
    }
    .into()
}

pub(super) fn turn_shares_event(thread_id: &str, turn: u64, shares: &[ShareAudit]) -> EventFrame {
    wire::Event::TurnShares {
        thread: thread_id.to_string(),
        turn,
        shares: shares.to_vec(),
    }
    .into()
}

fn subagent_wire(s: &SubagentRecord) -> SubagentWire {
    SubagentWire {
        parent: s.parent.clone(),
        controls: s.controls.clone(),
        id: s.id.clone(),
        title: s.title.clone(),
        state: s.state.clone(),
        error: s.error.clone(),
        started: Some(s.started),
        ended: s.ended,
        at: s.at,
        seq: s.seq,
        messages: s
            .messages
            .iter()
            .map(|m| SubagentMessage {
                role: m.role.clone(),
                text: m.text.clone(),
                seq: m.seq,
                videos: m.videos.clone(),
            })
            .collect(),
        acts: s.acts.iter().map(act_wire).collect(),
    }
}

pub(super) fn subagent_event(thread_id: &str, turn: u64, s: &SubagentRecord) -> EventFrame {
    wire::Event::Subagent {
        thread: thread_id.to_string(),
        turn,
        subagent: SubagentEventWire {
            parent: s.parent.clone(),
            controls: s.controls.clone(),
            id: s.id.clone(),
            title: s.title.clone(),
            state: s.state.clone(),
            error: s.error.clone(),
            started: Some(s.started),
            ended: s.ended,
            at: s.at,
            seq: s.seq,
            messages: Vec::new(),
            acts: Vec::new(),
        },
    }
    .into()
}

pub(super) fn subagent_act_event(thread_id: &str, turn: u64, subagent_id: &str, a: &ActRecord) -> EventFrame {
    wire::Event::SubagentAct {
        thread: thread_id.to_string(),
        turn,
        subagent: subagent_id.to_string(),
        act: act_wire(a),
    }
    .into()
}

/// A `video` event: a video a reply embeds, and the same again with its still.
pub(super) fn video_event(thread_id: &str, placed: PlacedVideo) -> EventFrame {
    let PlacedVideo {
        turn,
        subagent,
        index,
        video,
    } = placed;
    wire::Event::Video {
        thread: thread_id.to_string(),
        turn,
        subagent,
        index,
        video,
    }
    .into()
}

fn act_wire(a: &ActRecord) -> ActWire {
    ActWire {
        generated_image: a.generated_image.clone(),
        viewed_images: a.viewed_images.clone(),
        id: a.id.clone(),
        kind: a.kind.clone(),
        title: a.title.clone(),
        state: a.state.clone(),
        detail: a.detail.clone(),
        at: a.at,
        seq: a.seq,
    }
}

pub(super) fn act_event(thread_id: &str, turn: u64, a: &ActRecord) -> EventFrame {
    wire::Event::Act {
        thread: thread_id.to_string(),
        turn,
        act: act_wire(a),
    }
    .into()
}

pub(super) fn request_wire(r: &RequestRecord) -> RequestWire {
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
        secret: r.secret.clone(),
        choice: r.choice.clone().map(Box::new),
        note: r.note.clone().map(Box::new),
        state: r.state.clone(),
        answer: r.answer.clone(),
    }
}

pub(super) fn request_event(thread_id: &str, turn: u64, r: &RequestRecord) -> EventFrame {
    wire::Event::Request {
        thread: thread_id.to_string(),
        turn,
        request: request_wire(r),
    }
    .into()
}

pub(super) fn note_wire(n: &NoteRecord) -> NoteWire {
    NoteWire {
        id: n.id.clone(),
        text: n.text.clone(),
        told: n.told,
        progress: n.progress,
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

pub(super) fn side_title(text: &str) -> String {
    let mut fence: Option<(char, usize)> = None;
    let mut quoted = false;
    let mut first_quoted = None;
    let mut typed = None;
    for line in text.lines().map(str::trim) {
        if let Some((mark, len)) = fence {
            if line.chars().take_while(|&c| c == mark).count() >= len && line.trim_start_matches(mark).is_empty() {
                fence = None;
            } else if first_quoted.is_none() && !line.is_empty() {
                first_quoted = Some(line);
            }
            continue;
        }
        if let Some(mark) = ['`', '~'].into_iter().find(|&m| line.starts_with([m; 3])) {
            fence = Some((mark, line.chars().take_while(|&c| c == mark).count()));
            quoted = true;
            continue;
        }
        if line.starts_with('>') {
            quoted = true;
            let words = line.trim_start_matches(|c: char| c == '>' || c.is_whitespace());
            if first_quoted.is_none() && !words.is_empty() {
                first_quoted = Some(words);
            }
            continue;
        }
        if quoted && !line.is_empty() {
            typed = Some(line);
            break;
        }
    }
    if !quoted {
        return initial_title(text);
    }
    typed
        .or(first_quoted)
        .map(link_labels)
        .filter(|plain| !plain.trim().is_empty())
        .map_or_else(|| "Side".to_owned(), |plain| initial_title(&plain))
}

fn link_labels(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let label_end = rest[open..].find("](").map(|i| open + i);
        let link_end = label_end.and_then(|end| rest[end..].find(')').map(|i| end + i));
        let (Some(label_end), Some(link_end)) = (label_end, link_end) else {
            break;
        };
        out.push_str(rest[..open].strip_suffix('!').unwrap_or(&rest[..open]));
        out.push_str(&rest[open + 1..label_end]);
        rest = &rest[link_end + 1..];
    }
    out.push_str(rest);
    out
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
        .map_or(0, |d| d.as_secs() as i64)
}

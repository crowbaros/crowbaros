// SPDX-License-Identifier: MIT
//! Lever surface-socket wire framing and typed `crowbar-protocol` message decoding.

use anyhow::Result;
use crowbar_ipc::frames::{self, FrameError};
use crowbar_protocol::lever::{
    ActState as WireActState, ActWire, CompactionWire, Event as WireEvent, InstanceState, IntegrationNotice, NoteWire,
    QueuedWire, Reply as WireReply, RequestState as WireRequestState, RequestWire, ResumedWire, ServerMessage,
    ShareRequestState, ShareRequestWire, SteerWire, SubagentEventWire, SubagentState as WireSubagentState,
    SubagentWire, ThoughtWire, TurnOrigin, TurnState as WireTurnState, TurnText, TurnWire,
};
use std::os::unix::net::UnixStream;

use super::types::{
    Act, ActState, AgentEvent, Compaction, EffortInfo, ErrorCode, GoalsEvent, HistoryDelivery, Note, NoteReply,
    NotesEvent, Queued, Request, RequestState, ResumedThread, ShareRequest, StatusInfo, Steer, Subagent, SubagentState,
    Thought, Turn, TurnState, calm_turn_error,
};

/// Protocol version spoken on Lever's surface socket.
pub(super) const SURFACE_VERSION: u32 = frames::VERSION_1;
/// Longest frame accepted from Lever (64 MiB, matching `crowbar-agent`, so
/// `resume` replies carrying long threads are not truncated).
pub(super) const MAX_FRAME: usize = frames::LARGE_MAX_FRAME;

/// Reads one framed message from `stream` and decodes it directly into an
/// [`AgentEvent`] without an intermediate `serde_json::Value` clone.
pub(super) fn read_agent_event(stream: &mut UnixStream) -> Result<Option<AgentEvent>> {
    let body = frames::read_frame_bytes(stream, MAX_FRAME).map_err(frame_error_to_anyhow)?;
    decode_agent_event(&body)
}

/// Decodes raw UTF-8 JSON frame bytes into the [`AgentEvent`] they become,
/// if any.
pub(super) fn decode_agent_event(bytes: &[u8]) -> Result<Option<AgentEvent>> {
    Ok(decode_server_message(bytes)?.and_then(agent_event))
}

/// Decodes raw UTF-8 JSON frame bytes directly into an optional [`ServerMessage`].
///
/// Invalid JSON returns an error (matching the transport's framing contract).
/// Valid JSON objects that are unrecognized or unsupported return `Ok(None)`
/// and log at debug level.
pub(super) fn decode_server_message(bytes: &[u8]) -> Result<Option<ServerMessage>> {
    match serde_json::from_slice::<ServerMessage>(bytes) {
        Ok(msg) => {
            if msg.is_unknown() {
                log::debug!("Ignoring unrecognized Lever message variant");
                return Ok(None);
            }
            Ok(Some(msg))
        }
        Err(err) => {
            // Parse Value on error to reject invalid JSON/UTF-8 while ignoring unknown schemas.
            if let Err(syntax_err) = serde_json::from_slice::<serde_json::Value>(bytes) {
                return Err(anyhow::Error::new(syntax_err).context("Invalid JSON frame from Lever"));
            }
            log::debug!("Ignoring undecodable Lever message: {err}");
            Ok(None)
        }
    }
}

/// Reads one framed JSON `Value` in unit tests (used by fake-Lever test servers).
#[cfg(test)]
pub(super) fn read_frame(stream: &mut UnixStream) -> Result<serde_json::Value> {
    frames::read_frame(stream, MAX_FRAME).map_err(frame_error_to_anyhow)
}

/// Translates one message from Lever's surface socket into the [`AgentEvent`]
/// it becomes, using `crowbar-protocol`'s typed [`ServerMessage`] schema.
#[cfg(test)]
pub(crate) fn parse_agent_event(msg: &serde_json::Value) -> Option<AgentEvent> {
    match ServerMessage::try_from_value(msg) {
        Ok(parsed) => {
            if parsed.is_unknown() {
                log::debug!("Ignoring unrecognized Lever message variant");
                return None;
            }
            agent_event(parsed)
        }
        Err(err) => {
            log::debug!("Ignoring undecodable Lever message: {err}");
            None
        }
    }
}

pub(super) fn status_from_wire(status: crowbar_protocol::lever::StatusInfo) -> StatusInfo {
    let sign_in = status
        .harnesses
        .iter()
        .filter_map(|h| {
            let state = h.state?;
            let available = match h.kind {
                Some(kind)
                    if state == InstanceState::NotSignedIn
                        && status.free_hosted_models
                        && kind.supports_free_hosted_models() =>
                {
                    InstanceState::Ready
                }
                Some(kind) => state.for_work(kind),
                None => state,
            };
            Some((h.id.as_str(), available))
        })
        .collect();
    let harness_ids = status.harnesses.iter().map(|h| h.id.clone()).collect();
    let harnesses = status.harnesses.into_iter().map(|h| h.name).collect();
    StatusInfo {
        lever_version: status.lever_version,
        harness_started: status.harness_started,
        harnesses,
        harness_ids,
        sign_in,
        free_hosted_models: status.free_hosted_models,
        models_chosen: status.models_chosen,
        default_mode: status.default_mode,
        new_thread: status.new_thread,
        last_pick: status.last_pick,
        settings_error: status.settings_error,
    }
}

pub(super) fn resumed_from_wire(resumed: ResumedWire) -> ResumedThread {
    ResumedThread {
        current_turn: resumed.current_turn.or_else(|| resumed.current().map(|turn| turn.turn)),
        needs_history: resumed.needs_history,
        suggestion: resumed.suggestion,
        parent: resumed.parent,
        side: resumed.side,
        earlier_tasks: resumed.earlier_tasks,
        thread: resumed.thread,
        title: resumed.title,
        cwd: resumed.cwd,
        instance: resumed.instance,
        session_instance: resumed.session_instance,
        harness_name: resumed.harness_name,
        model: resumed.model,
        effort: resumed.effort,
        switches: resumed.switches,
        mode: resumed.mode,
        access_source: resumed.access_source,
        working: resumed.working,
        pending_move: resumed.pending_move,
        moves: resumed.moves,
        turns: resumed.turns.into_iter().map(turn_from_wire).collect(),
    }
}

fn note_answered(request: Option<String>, reply: NoteReply) -> Option<AgentEvent> {
    request.map(|request| AgentEvent::Notes(NotesEvent::Answered(request, reply)))
}

/// The one translation of Lever's messages: what each reply or event is to
/// the Agent's state, or `None` for one the shell has no use for.
pub(super) fn agent_event(msg: ServerMessage) -> Option<AgentEvent> {
    match msg.into_event() {
        Ok(event) => agent_event_of_event(event),
        Err(reply) => agent_event_of_reply(reply),
    }
}

/// What a reply of Lever's is to the Agent's state.
pub(super) fn agent_event_of_reply(reply: WireReply) -> Option<AgentEvent> {
    match reply {
        WireReply::Status(status) => Some(AgentEvent::Status(status_from_wire(status))),
        WireReply::Models { offer, .. } => Some(AgentEvent::Offer(offer)),
        WireReply::FreeModels {
            instance,
            enabled,
            models_chosen,
        } => Some(AgentEvent::FreeModels {
            instance,
            enabled,
            models_chosen,
        }),
        WireReply::Efforts {
            instance,
            model,
            efforts,
        } => Some(AgentEvent::Efforts {
            instance,
            model,
            efforts: efforts
                .into_iter()
                .map(|e| {
                    let name = e.label().to_string();
                    EffortInfo { id: e.id, name }
                })
                .collect(),
        }),
        WireReply::Commands {
            thread: Some(thread),
            instance,
            commands,
            known: true,
            fallback: true,
        } => Some(AgentEvent::CommandFallback {
            thread,
            instance,
            commands,
        }),
        WireReply::Commands {
            thread,
            instance,
            commands,
            known,
            ..
        } => Some(AgentEvent::Commands {
            thread,
            instance,
            commands,
            known,
        }),
        WireReply::ModelSet {
            thread,
            model,
            instance,
            harness_name,
            mode,
        } => Some(AgentEvent::ModelSet {
            thread,
            model,
            instance,
            harness_name,
            mode,
        }),
        WireReply::EffortSet { thread, effort } => Some(AgentEvent::EffortSet { thread, effort }),
        WireReply::SwitchesSet { thread, switches } => Some(AgentEvent::SwitchesSet { thread, switches }),
        WireReply::ModeSet { thread, mode } => Some(AgentEvent::ModeSet { thread, mode }),
        WireReply::DefaultMode { mode } => Some(AgentEvent::DefaultMode(mode)),
        WireReply::Instances(snapshot) => Some(AgentEvent::Instances(snapshot)),
        WireReply::ActivityReport { request, report } => Some(AgentEvent::ActivityReport { request, report }),
        WireReply::Activity { working, waiting } => Some(AgentEvent::Activity { working, waiting }),
        WireReply::List { threads } => Some(AgentEvent::Threads {
            threads,
            finished: false,
        }),
        WireReply::Resumed(resumed) => Some(AgentEvent::Resumed(resumed_from_wire(*resumed))),
        WireReply::Guidance(guidance) => Some(AgentEvent::Guidance(Box::new(guidance))),
        WireReply::GuidanceRefused { target, .. } => Some(AgentEvent::GuidanceRefused(target)),
        WireReply::TaskEvidence { thread, evidence } => Some(AgentEvent::TaskEvidence { thread, evidence }),
        WireReply::Text(slice) if slice.text == TurnText::Message => Some(AgentEvent::MessageSlice(slice)),
        WireReply::Text(slice) if slice.text == TurnText::Answer => Some(AgentEvent::AnswerSlice(slice)),
        WireReply::Text(slice) if slice.text == TurnText::Thought => Some(AgentEvent::ThoughtSlice(slice)),
        WireReply::Text(slice) if matches!(slice.text, TurnText::Act | TurnText::SubagentAct) => {
            Some(AgentEvent::ActSlice(slice))
        }
        WireReply::HistoryResults { request, page } => {
            Some(AgentEvent::History(HistoryDelivery::Results { request, page }))
        }
        WireReply::HistorySource {
            request,
            source,
            passage,
        } => Some(AgentEvent::History(HistoryDelivery::Source {
            request,
            passage,
            source: source.map(|s| Box::new(resumed_from_wire(*s))),
        })),
        WireReply::DecisionSource { link, source } => Some(AgentEvent::DecisionSource {
            link,
            source: source.map(|s| Box::new(resumed_from_wire(*s))),
        }),
        WireReply::RequestSource { link, source } => Some(AgentEvent::RequestSource {
            link,
            source: source.map(|s| Box::new(resumed_from_wire(*s))),
        }),
        WireReply::TaskParent { thread, parent } => Some(AgentEvent::TaskParent {
            thread,
            parent: parent.map(|p| Box::new(resumed_from_wire(*p))),
        }),
        WireReply::Changes {
            thread,
            turn,
            file,
            files,
            diff,
        } => Some(AgentEvent::Changes {
            thread,
            turn,
            file,
            files,
            diff,
        }),
        WireReply::Turns(page) => Some(AgentEvent::EarlierTurns {
            thread: page.thread,
            turns: page.turns.into_iter().map(turn_from_wire).collect(),
            more: page.more,
        }),
        WireReply::Sent { thread, turn, .. } => Some(AgentEvent::Sent { thread, turn }),
        WireReply::Queued { thread, turn, .. } => Some(AgentEvent::MessageSaved { thread, turn }),
        WireReply::ThreadFinished {
            thread,
            turns,
            finished,
        } => Some(AgentEvent::ThreadFinished {
            thread,
            turns,
            finished,
        }),
        WireReply::ProjectArchivePreview(preview) => Some(AgentEvent::ProjectArchivePreview(preview)),
        WireReply::ProjectArchived {
            project,
            archive,
            request,
        } => Some(AgentEvent::ProjectArchived {
            project,
            archive,
            request,
        }),
        WireReply::ProjectUpdated { project, revision } => Some(AgentEvent::ProjectUpdated { project, revision }),
        WireReply::Closing { .. } => Some(AgentEvent::StillWaits),
        WireReply::Kept { thread, request, .. } => Some(AgentEvent::Kept { thread, request }),
        WireReply::Archived {
            thread,
            archived: false,
        } => Some(AgentEvent::ThreadRestored(thread)),
        WireReply::Archived { thread, archived: true } => Some(AgentEvent::Lifecycle {
            thread,
            deleted: false,
            warning: None,
            announced: false,
        }),
        WireReply::Deleted { thread, warning } => Some(AgentEvent::Lifecycle {
            thread,
            deleted: true,
            warning,
            announced: false,
        }),
        WireReply::Projects { projects, home, hidden } => Some(AgentEvent::Projects(hidden, projects, home)),
        WireReply::ProjectSaved { project } => Some(AgentEvent::ProjectSaved(project)),
        WireReply::ProjectGoals(page) => Some(AgentEvent::Goals(GoalsEvent::Page(Box::new(page)))),
        WireReply::GoalChanged(saved) => Some(AgentEvent::Goals(GoalsEvent::Saved(saved))),
        WireReply::ProjectNotes(found) => Some(AgentEvent::Notes(NotesEvent::Found(found))),
        WireReply::NoteKept {
            note,
            existing,
            request,
            ..
        } => note_answered(
            request,
            NoteReply::Kept {
                note: Box::new(note),
                existing,
            },
        ),
        WireReply::NoteChanged { now, request, .. } => note_answered(request, NoteReply::Changed(now.map(Box::new))),
        WireReply::NoteForgotten { request, .. } => note_answered(request, NoteReply::Forgotten),
        WireReply::ProjectMade { thread, cwd, created } => Some(AgentEvent::ProjectMade { thread, cwd, created }),
        WireReply::Dirs(listing) => Some(AgentEvent::Dirs(listing)),
        WireReply::Ok => None,
        // Refused `archive`/`delete` names its target thread, which may belong to a row rather than the open thread.
        WireReply::Error {
            code,
            message,
            thread: Some(thread),
            ..
        } => Some(AgentEvent::EndRefused { thread, code, message }),
        // Ignore `no-wait`: a wait ending just before the click is already removed by its `wait` event.
        WireReply::Error {
            code: ErrorCode::NoWait,
            ..
        } => None,
        WireReply::Error {
            code, message, request, ..
        } => Some(AgentEvent::Error { code, message, request }),
        WireReply::Waits { waits } => Some(AgentEvent::Waits(waits)),
        WireReply::Transcript { thread, markdown } => Some(AgentEvent::Transcript { thread, markdown }),
        WireReply::Attachment {
            id,
            mime_type,
            width,
            height,
            data_base64,
        } => Some(AgentEvent::Attachment {
            id,
            mime_type,
            width,
            height,
            data_base64,
        }),
        WireReply::ThreadRefused { thread, message, .. } => Some(AgentEvent::RowRefused { thread, message }),
        WireReply::DraftResolved { key, retired: true, .. } => Some(AgentEvent::DraftRetired(key)),
        WireReply::DraftResolved { key, thread, .. } => Some(AgentEvent::DraftResolved { key, thread }),
        WireReply::Forked { key, thread, origin } => Some(AgentEvent::Forked { key, thread, origin }),
        WireReply::ForkFolder { thread, cwd, copy } => Some(AgentEvent::ForkFolder { thread, cwd, copy }),
        WireReply::ProjectCopies { copies, before } => Some(AgentEvent::ProjectCopies { copies, before }),
        WireReply::DelegateTargets { .. }
        | WireReply::Decisions { .. }
        | WireReply::Delegated(_)
        | WireReply::CopyIntegration(_)
        | WireReply::CopyStorage(_)
        | WireReply::CopyReview(_)
        | WireReply::Versions(_)
        | WireReply::CopiesRemoved { .. }
        | WireReply::ProjectCopy { .. }
        | WireReply::WorkFolder(_)
        | WireReply::RecoveryPreview(_)
        | WireReply::RecoveredFiles(_)
        | WireReply::TitleModel { .. }
        | WireReply::AgentHome(_)
        | WireReply::Fleet(_)
        | WireReply::RemoteStatus(_)
        | WireReply::PairedThreads(_)
        | WireReply::LinkedProject(_)
        | WireReply::CapabilityStatus(_)
        | WireReply::ThreadImageStatus(_)
        | WireReply::GeneratedImage(_)
        | WireReply::GeneratedImageLaunch { .. }
        | WireReply::ViewedImage(_)
        | WireReply::ViewedImageLaunch(_)
        | WireReply::VideoLaunch(_)
        | WireReply::ProjectCapabilityStatus(_)
        | WireReply::ProjectList(_)
        | WireReply::ProjectScript(_)
        | WireReply::Tasks(_)
        | WireReply::ThreadLaunched(_)
        | WireReply::McpServers(_)
        | WireReply::McpPreview(_)
        | WireReply::McpServerChecked { .. }
        | WireReply::McpTools { .. }
        | WireReply::McpResult { .. }
        | WireReply::Instance { .. }
        | WireReply::InstanceAccess(_)
        | WireReply::InstanceRevision { .. }
        | WireReply::NewThread { .. }
        | WireReply::LastPick { .. }
        | WireReply::Text(_)
        | WireReply::Unknown => None,
    }
}

/// What an event of Lever's is to the Agent's state.
pub(super) fn agent_event_of_event(event: WireEvent) -> Option<AgentEvent> {
    match event {
        WireEvent::PromptSuggestion { thread, turn, text } => Some(AgentEvent::PromptSuggestion { thread, turn, text }),
        WireEvent::Activity { working, waiting } => Some(AgentEvent::Activity { working, waiting }),
        WireEvent::Models(offer) => Some(AgentEvent::HomeOffer(offer)),
        WireEvent::FreeModels {
            instance,
            enabled,
            models_chosen,
        } => Some(AgentEvent::FreeModels {
            instance,
            enabled,
            models_chosen,
        }),
        WireEvent::Instances(snapshot) => Some(AgentEvent::Instances(snapshot)),
        WireEvent::ProjectScript(run) => Some(AgentEvent::ProjectScript(run)),
        WireEvent::CapabilityStatus(_) => None,
        WireEvent::Projects { projects, hidden } => Some(AgentEvent::Projects(hidden, projects, None)),
        WireEvent::GoalsChanged {
            version,
            project,
            thread,
            check_run,
            review_id,
        } => (version == crowbar_protocol::lever::GOAL_VERSION).then_some(AgentEvent::Goals(GoalsEvent::Changed {
            project,
            thread,
            notice: IntegrationNotice::from_ids(check_run, review_id),
        })),
        WireEvent::NotesChanged { project } => Some(AgentEvent::Notes(NotesEvent::Stale(project))),
        WireEvent::FilesEdited { run_id, review_id, .. } => {
            Some(AgentEvent::FilesEdited(IntegrationNotice::from_ids(run_id, review_id)))
        }
        WireEvent::ThreadChanges {
            threads,
            removed,
            finished,
        } => Some(AgentEvent::ThreadChanges {
            threads,
            removed,
            finished,
        }),
        WireEvent::Threads { threads, finished } => Some(AgentEvent::Threads { threads, finished }),
        WireEvent::TitleFailed { thread, message } => Some(AgentEvent::RowRefused { thread, message }),
        WireEvent::Deleted { thread, warning } => Some(AgentEvent::Lifecycle {
            thread,
            deleted: true,
            warning,
            announced: true,
        }),
        WireEvent::Archived {
            thread,
            archived: false,
        } => Some(AgentEvent::ThreadRestored(thread)),
        WireEvent::Archived { thread, archived: true } => Some(AgentEvent::Lifecycle {
            thread,
            deleted: false,
            warning: None,
            announced: true,
        }),
        WireEvent::Commands {
            thread,
            instance,
            commands,
        } => Some(AgentEvent::Commands {
            thread,
            instance,
            commands,
            known: true,
        }),
        WireEvent::ThreadUpdated {
            thread,
            title,
            cwd,
            instance,
            session_instance,
            harness_name,
            mode,
            access_source,
            model,
            effort,
            switches,
            pending_move,
            ..
        } => Some(AgentEvent::ThreadUpdated {
            thread,
            title,
            cwd,
            instance,
            session_instance,
            harness_name,
            mode,
            access_source,
            model,
            effort,
            switches,
            pending_move,
        }),
        WireEvent::Message {
            thread,
            turn,
            text,
            origin,
            images,
            documents,
            delegate,
            sender,
        } => Some(AgentEvent::Message {
            thread,
            turn,
            text,
            origin,
            images,
            documents,
            delegate,
            sender,
        }),
        WireEvent::TurnChanges { thread, turn, changes } => Some(AgentEvent::TurnChanges { thread, turn, changes }),
        WireEvent::TurnShares { thread, turn, shares } => Some(AgentEvent::TurnShares { thread, turn, shares }),
        WireEvent::Text { thread, turn, text } => Some(AgentEvent::Text { thread, turn, text }),
        WireEvent::Steered {
            thread,
            turn,
            queued,
            steer,
        } => Some(AgentEvent::Steered {
            thread,
            turn,
            queued,
            steer: steer_from_wire(steer, 0),
        }),
        WireEvent::Queued { thread, turn, queued } => Some(AgentEvent::Queued {
            thread,
            turn,
            queued: queued_from_wire(queued),
        }),
        WireEvent::Act { thread, turn, act } => Some(AgentEvent::Act {
            thread,
            turn,
            act: act_from_wire(act, None),
        }),
        WireEvent::Note { thread, turn, note } => Some(AgentEvent::Note {
            thread,
            turn,
            note: note_from_wire(note),
        }),
        WireEvent::NoteGone { thread, turn, note } => Some(AgentEvent::NoteGone { thread, turn, note }),
        WireEvent::Request { thread, turn, request } => Some(AgentEvent::Request {
            thread,
            turn,
            request: request_from_wire(request),
        }),
        WireEvent::ShareRequest { thread, turn, request } => Some(AgentEvent::ShareRequest {
            thread,
            turn,
            request: share_request_from_wire(request),
        }),
        WireEvent::Task { thread, task } => Some(AgentEvent::Task { thread, task: *task }),
        WireEvent::Subagent { thread, turn, subagent } => Some(AgentEvent::Subagent {
            thread,
            turn,
            subagent: subagent_from_event_wire(subagent),
        }),
        WireEvent::SubagentText {
            thread,
            turn,
            subagent,
            role,
            text,
            seq,
        } => Some(AgentEvent::SubagentText {
            thread,
            turn,
            subagent,
            role,
            text,
            seq,
        }),
        WireEvent::SubagentAct {
            thread,
            turn,
            subagent,
            act,
        } => Some(AgentEvent::SubagentAct {
            thread,
            turn,
            subagent,
            act: act_from_wire(act, None),
        }),
        WireEvent::Done { thread, turn } => Some(AgentEvent::Done { thread, turn }),
        WireEvent::Stopped { thread, turn } => Some(AgentEvent::Stopped { thread, turn }),
        WireEvent::Failed {
            thread,
            turn,
            message,
            failure,
            retry,
        } => Some(AgentEvent::Failed {
            thread,
            turn,
            message,
            failure,
            retry,
        }),
        WireEvent::Interrupted {
            thread,
            turn,
            failure,
            retry,
        } => Some(AgentEvent::Interrupted {
            thread,
            turn,
            failure,
            retry,
        }),
        WireEvent::Wait { state, wait, .. } => Some(AgentEvent::WaitChanged {
            ended: state == "ended",
            wait,
        }),
        WireEvent::ThreadMoved { thread, moved } => Some(AgentEvent::ThreadMoved { thread, moved }),
        WireEvent::ActOutput {
            thread,
            turn,
            act,
            text,
        } => Some(AgentEvent::ActOutput {
            thread,
            turn,
            act,
            text,
        }),
        WireEvent::Thought {
            thread,
            turn,
            thought,
            text,
            at,
            seq,
        } => Some(AgentEvent::Thought {
            thread,
            turn,
            thought,
            text,
            at: at.and_then(|v| usize::try_from(v).ok()),
            seq,
        }),
        WireEvent::Compaction {
            thread,
            turn,
            compaction,
        } => Some(AgentEvent::Compaction {
            thread,
            turn,
            compaction: compaction_from_wire(compaction),
        }),
        WireEvent::Video {
            thread,
            turn,
            subagent,
            index,
            video,
        } => {
            let message = match (subagent, index) {
                (None, _) => None,
                (Some(subagent), index) => Some((subagent, usize::try_from(index?).ok()?)),
            };
            Some(AgentEvent::Video {
                thread,
                turn,
                message,
                video: Box::new(video),
            })
        }
        WireEvent::Closed { .. } | WireEvent::Unknown => None,
    }
}

#[cfg(test)]
pub(crate) fn parse_turn(value: &serde_json::Value) -> Option<Turn> {
    serde_json::from_value::<TurnWire>(value.clone())
        .ok()
        .map(turn_from_wire)
}

fn queued_from_wire(q: QueuedWire) -> Queued {
    Queued {
        id: q.id,
        text: q.text,
        state: q.state,
        images: q.images,
        documents: q.documents,
        delegate: q.delegate,
        sender: q.sender,
    }
}

fn steer_from_wire(s: SteerWire, fallback_at: usize) -> Steer {
    Steer {
        text: s.text,
        sender: s.sender,
        at: s.at.and_then(|v| usize::try_from(v).ok()).unwrap_or(fallback_at),
        seq: s.seq,
        created_at: s.created_at,
        shares: s.shares,
        images: s.images,
        documents: s.documents,
    }
}

fn act_from_wire(a: ActWire, cut_bytes: Option<u64>) -> Act {
    let state = match a.state {
        WireActState::Working => ActState::Working,
        WireActState::Background => ActState::Background,
        WireActState::Stopped => ActState::Stopped,
        WireActState::Done => ActState::Done,
        WireActState::Failed => ActState::Failed,
        WireActState::Pending | WireActState::Other(_) => ActState::Pending,
    };
    let generated_image = a
        .generated_image
        .filter(|_| state == ActState::Done && a.kind == crowbar_protocol::lever::TOOL_GENERATE_IMAGE)
        .map(|image| super::types::GeneratedImageCard {
            image: image.into(),
            launch: super::types::ImageLaunch::Ready,
        });
    let viewed_images = if state == ActState::Done && a.kind != crowbar_protocol::lever::TOOL_GENERATE_IMAGE {
        a.viewed_images.into_iter().map(Into::into).collect()
    } else {
        Vec::new()
    };
    Act {
        generated_image,
        viewed_images,
        id: a.id,
        kind: a.kind,
        title: a.title,
        state,
        detail: a.detail,
        at: a.at.and_then(|at| usize::try_from(at).ok()),
        seq: a.seq,
        cut_bytes,
    }
}

fn note_from_wire(n: NoteWire) -> Note {
    Note {
        id: n.id,
        text: n.text,
        told: n.told,
        progress: n.progress,
    }
}

fn thought_from_wire(t: ThoughtWire, cut_bytes: Option<u64>) -> Thought {
    Thought {
        id: t.id,
        text: t.text,
        at: t.at.and_then(|at| usize::try_from(at).ok()),
        seq: t.seq,
        cut_bytes,
    }
}

fn compaction_from_wire(c: CompactionWire) -> Compaction {
    Compaction {
        id: c.id,
        state: c.state,
        started: c.started,
        ended: c.ended,
        at: c.at.and_then(|at| usize::try_from(at).ok()),
        seq: c.seq,
    }
}

fn request_from_wire(r: RequestWire) -> Request {
    let state = match r.state {
        WireRequestState::Answered => RequestState::Answered,
        WireRequestState::Withdrawn => RequestState::Withdrawn,
        WireRequestState::Waiting | WireRequestState::Other(_) => RequestState::Waiting,
    };
    Request {
        id: r.id,
        act: r.act,
        subagent: r.subagent,
        kind: r.kind,
        title: r.title,
        detail: r.detail.unwrap_or_default(),
        path: r.path,
        answers: r.answers,
        questions: r.questions,
        secret: r.secret,
        choice: r.choice,
        note: r.note,
        state,
        answer: r.answer,
        sending: None,
    }
}

fn share_request_from_wire(r: ShareRequestWire) -> ShareRequest {
    let state = match r.state {
        ShareRequestState::Answered => RequestState::Answered,
        ShareRequestState::Withdrawn => RequestState::Withdrawn,
        ShareRequestState::Waiting | ShareRequestState::Other(_) => RequestState::Waiting,
    };
    ShareRequest {
        id: r.id,
        kind: r.kind,
        target: r.target,
        label: r.label,
        hears: r.hears,
        desktop_sound: r.desktop_sound,
        state,
        answer: r.answer,
        sending: None,
        error: None,
    }
}

fn subagent_state_from_wire(state: WireSubagentState, error: Option<&str>) -> SubagentState {
    match state {
        WireSubagentState::Working => SubagentState::Working,
        WireSubagentState::Stopped => SubagentState::Stopped,
        WireSubagentState::Interrupted => SubagentState::Interrupted,
        WireSubagentState::Failed => SubagentState::Failed(calm_turn_error(error.unwrap_or("The subagent failed."))),
        WireSubagentState::Done | WireSubagentState::Other(_) => SubagentState::Done,
    }
}

fn subagent_from_wire(
    mut s: SubagentWire,
    cut_subagent_acts: &std::collections::HashMap<(String, String), u64>,
) -> Subagent {
    let state = subagent_state_from_wire(s.state, s.error.as_deref());
    let sub_id = s.id;
    let acts = s
        .acts
        .into_iter()
        .map(|act| {
            let cut = cut_subagent_acts.get(&(sub_id.clone(), act.id.clone())).copied();
            act_from_wire(act, cut)
        })
        .collect();
    Subagent {
        parent: s.parent,
        controls: s.controls,
        id: sub_id,
        title: s.title,
        state,
        started: s.started,
        ended: s.ended,
        at: s.at.and_then(|at| usize::try_from(at).ok()),
        seq: s.seq,
        videos: super::types::take_videos(&mut s.messages),
        messages: s.messages,
        acts,
    }
}

fn subagent_from_event_wire(mut s: SubagentEventWire) -> Subagent {
    let state = subagent_state_from_wire(s.state, s.error.as_deref());
    Subagent {
        parent: s.parent,
        controls: s.controls,
        id: s.id,
        title: s.title,
        state,
        started: s.started,
        ended: s.ended,
        at: s.at.and_then(|at| usize::try_from(at).ok()),
        seq: s.seq,
        videos: super::types::take_videos(&mut s.messages),
        messages: s.messages,
        acts: s.acts.into_iter().map(|act| act_from_wire(act, None)).collect(),
    }
}

fn turn_from_wire(mut t: TurnWire) -> Turn {
    let cut_message = t.cut.iter().find(|c| c.text == TurnText::Message).map(|c| c.bytes);
    let cut_answer = t.cut.iter().find(|c| c.text == TurnText::Answer).map(|c| c.bytes);
    let cut_thoughts: std::collections::HashMap<String, u64> = t
        .cut
        .iter()
        .filter(|c| c.text == TurnText::Thought)
        .filter_map(|c| c.thought.clone().map(|id| (id, c.bytes)))
        .collect();
    let cut_acts: std::collections::HashMap<String, u64> = t
        .cut
        .iter()
        .filter(|c| c.text == TurnText::Act)
        .filter_map(|c| c.act.clone().map(|id| (id, c.bytes)))
        .collect();
    let cut_subagent_acts: std::collections::HashMap<(String, String), u64> = t
        .cut
        .iter()
        .filter(|c| c.text == TurnText::SubagentAct)
        .filter_map(|c| Some(((c.subagent.clone()?, c.act.clone()?), c.bytes)))
        .collect();
    for cut in std::mem::take(&mut t.cut) {
        if let Some(text) = t.text_mut(cut.name()) {
            text.push('…');
        }
    }
    let answer_len = cut_answer
        .and_then(|size| usize::try_from(size).ok())
        .unwrap_or(t.answer.len());
    let state = match t.state {
        WireTurnState::Working => TurnState::Working,
        WireTurnState::Stopped => TurnState::Stopped,
        WireTurnState::Interrupted => TurnState::Interrupted,
        WireTurnState::Failed => TurnState::Failed(calm_turn_error(t.error.as_deref().unwrap_or("The turn failed."))),
        WireTurnState::Done | WireTurnState::Other(_) => TurnState::Done,
    };
    Turn {
        turn: t.turn,
        message: t.message,
        sender: t.sender,
        shares: t.shares,
        images: t.images,
        documents: t.documents,
        delegate: t.delegate,
        acts: t
            .acts
            .into_iter()
            .map(|act| {
                let cut = cut_acts.get(&act.id).copied();
                act_from_wire(act, cut)
            })
            .collect(),
        thoughts: t
            .thoughts
            .into_iter()
            .map(|thought| {
                let cut_bytes = cut_thoughts.get(&thought.id).copied();
                thought_from_wire(thought, cut_bytes)
            })
            .collect(),
        compactions: t.compactions.into_iter().map(compaction_from_wire).collect(),
        notes: t.notes.into_iter().map(note_from_wire).collect(),
        requests: t.requests.into_iter().map(request_from_wire).collect(),
        share_requests: t.share_requests.into_iter().map(share_request_from_wire).collect(),
        subagents: t
            .subagents
            .into_iter()
            .map(|sub| subagent_from_wire(sub, &cut_subagent_acts))
            .collect(),
        tasks: t.tasks,
        mode: t.mode,
        answer: t.answer,
        videos: t.videos.into_iter().map(Into::into).collect(),
        changes: t.changes,
        cut_message,
        cut_answer,
        state,
        failure: t.failure,
        retry: t.retry,
        started: t.started,
        ended: t.ended,
        from_harness: matches!(t.origin, Some(TurnOrigin::Harness | TurnOrigin::PrivateInput)),
        from_wait: t.origin == Some(TurnOrigin::Wait),
        from_task: t.origin == Some(TurnOrigin::TaskResult),
        assignment: t.origin.as_ref().is_some_and(TurnOrigin::is_assignment),
        steered: t.steered.into_iter().map(|s| steer_from_wire(s, answer_len)).collect(),
        queued: t.queued.into_iter().map(queued_from_wire).collect(),
    }
}

/// Converts a `crowbar_ipc::frames::FrameError` from bootstrap I/O into a
/// human-readable `anyhow::Error`.
pub(super) fn frame_error_to_anyhow(err: FrameError) -> anyhow::Error {
    match err {
        FrameError::TooLong { len, .. } => anyhow::anyhow!("Lever frame too long ({len} bytes)"),
        FrameError::TimedOut => anyhow::anyhow!("Timed out waiting for Lever"),
        FrameError::Closed => {
            anyhow::anyhow!("Lever closed the surface socket before finishing the frame")
        }
        FrameError::VersionMismatch { expected } => {
            anyhow::anyhow!("Lever did not speak surface protocol version {expected}")
        }
        FrameError::Json(e) => anyhow::Error::new(e).context("Invalid JSON frame from Lever"),
        FrameError::Io(e) => anyhow::Error::new(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_socket_image_result_is_not_a_drawer_event() {
        let result = br#"{"reply":"generated-image","path":"/images/sample.png","mime_type":"image/png","width":32,"height":24,"sha256":"digest","bytes":256,"provider":"local","model":"image"}"#;
        let message = decode_server_message(result).unwrap().unwrap();
        let reply = message.into_event().unwrap_err();
        assert!(matches!(reply, WireReply::GeneratedImage(_)));
        assert!(agent_event_of_reply(reply).is_none());
    }

    #[test]
    fn a_text_lever_sent_cut_short_ends_with_an_ellipsis() {
        let resumed = br#"{"reply":"resumed","thread":"t-1","turns":[{"turn":1,"message":"Run it","answer":"The first part","state":"done","acts":[{"act":"act-1","detail":"Whole"}],"cut":[{"text":"answer","bytes":90000}]}],"seq":3,"more":true}"#;
        let Some(AgentEvent::Resumed(thread)) = decode_agent_event(resumed).unwrap() else {
            panic!("a resumed thread");
        };
        assert_eq!(thread.turns[0].answer, "The first part…");
        assert_eq!(thread.turns[0].message, "Run it");
        assert_eq!(thread.turns[0].acts[0].detail.as_deref(), Some("Whole"));
    }

    #[test]
    fn decode_agent_event_rejects_invalid_utf8_in_json_strings() {
        assert!(
            decode_agent_event(br#"{"event":"future-thing","v":1}"#)
                .unwrap()
                .is_none()
        );
        let bad = b"{\"event\":\"future-thing\",\"text\":\"\xff\"}";
        assert!(decode_agent_event(bad).is_err());
    }

    #[test]
    fn listing_copies_does_not_replace_the_project_list() {
        let page = br#"{"reply":"project-copies","copies":[],"before":"c-first"}"#;
        assert!(matches!(decode_agent_event(page).unwrap(),
            Some(AgentEvent::ProjectCopies { copies, before }) if copies.is_empty() && before.as_deref() == Some("c-first")
        ));
    }

    #[test]
    fn a_refused_archive_or_delete_keeps_the_thread_it_was_asked_about() {
        let refused =
            br#"{"reply":"error","code":"no-thread","message":"This thread no longer exists.","thread":"t-2"}"#;
        assert!(matches!(
            decode_agent_event(refused).unwrap(),
            Some(AgentEvent::EndRefused { thread, code: ErrorCode::NoThread, .. }) if thread == "t-2"
        ));
        let other = br#"{"reply":"error","code":"no-thread","message":"This thread no longer exists."}"#;
        assert!(matches!(
            decode_agent_event(other).unwrap(),
            Some(AgentEvent::Error {
                code: ErrorCode::NoThread,
                ..
            })
        ));
    }

    #[test]
    fn wire_decodes_order_key_into_timeline_sequences_without_colliding_with_stream_seq() {
        let resumed = br#"{
            "reply": "resumed",
            "thread": "t-1",
            "seq": 99,
            "turns": [{
                "turn": 1,
                "message": "Check",
                "answer": "Done.",
                "state": "done",
                "compactions": [{"compaction": "cmp-1", "state": "completed", "at": 0, "order": 1}],
                "acts": [{"act": "act-1", "kind": "command", "title": "ls", "state": "done", "at": 0, "order": 2}],
                "thoughts": [{"thought": "th-1", "text": "Plan", "at": 0, "order": 3}],
                "subagents": [{"subagent": "sub-1", "title": "Helper", "state": "done", "at": 0, "order": 4}],
                "tasks": [{"access":"files-only","mode":"read-only+never","id": "task-1", "group": "g-1", "turn": 1, "position": 0, "state": "done", "instance": "codex", "model": "gpt", "started": 10, "ended": 12, "at": 5, "order": 5}],
                "steered": [{"text": "Pivot", "at": 0, "order": 6}]
            }]
        }"#;
        let Some(AgentEvent::Resumed(thread)) = decode_agent_event(resumed).unwrap() else {
            panic!("expected resumed thread");
        };
        let turn = &thread.turns[0];
        assert_eq!(turn.compactions[0].seq, Some(1));
        assert_eq!(turn.acts[0].seq, Some(2));
        assert_eq!(turn.thoughts[0].seq, Some(3));
        assert_eq!(turn.subagents[0].seq, Some(4));
        assert_eq!(turn.subagents[0].at, Some(0));
        assert_eq!(turn.tasks[0].seq, Some(5));
        assert_eq!(turn.tasks[0].at, Some(5));
        assert_eq!(turn.steered[0].seq, Some(6));

        let live_act = br#"{"event":"act","thread":"t-1","turn":1,"act":"act-2","kind":"read","title":"a.rs","state":"done","at":0,"order":11,"seq":200}"#;
        assert!(matches!(
            decode_agent_event(live_act).unwrap(),
            Some(AgentEvent::Act { act, .. }) if act.seq == Some(11)
        ));
        let live_thought = br#"{"event":"thought","thread":"t-1","turn":1,"thought":"th-2","text":"Think","at":0,"order":12,"seq":201}"#;
        assert!(matches!(
            decode_agent_event(live_thought).unwrap(),
            Some(AgentEvent::Thought { seq: Some(12), .. })
        ));
        let live_sub = br#"{"event":"subagent","thread":"t-1","turn":1,"subagent":"sub-2","title":"Sub","state":"working","at":3,"order":13,"seq":202}"#;
        assert!(matches!(
            decode_agent_event(live_sub).unwrap(),
            Some(AgentEvent::Subagent { subagent, .. }) if subagent.at == Some(3) && subagent.seq == Some(13)
        ));
        let live_steer = br#"{"event":"steered","thread":"t-1","turn":1,"text":"Check tests","order":14,"seq":203}"#;
        assert!(matches!(
            decode_agent_event(live_steer).unwrap(),
            Some(AgentEvent::Steered { steer, .. }) if steer.seq == Some(14)
        ));
    }
}

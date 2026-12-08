// SPDX-License-Identifier: MIT
//! Lever surface-socket wire framing and typed `crowbar-ipc` message decoding.

use anyhow::Result;
use crowbar_ipc::frames::{self, FrameError};
use crowbar_ipc::protocol::{
    ActWire, Event as WireEvent, NoteWire, QueuedWire, Reply as WireReply, RequestWire, ServerMessage,
    ShareRequestWire, SteerWire, SubagentEventWire, SubagentWire, TurnWire,
};
use std::os::unix::net::UnixStream;

use super::types::{
    Act, ActState, EffortInfo, LeverMessage, Note, Queued, Request, RequestState, ResumedThread, ShareRequest,
    StatusInfo, Steer, Subagent, SubagentState, Turn, TurnState, calm_turn_error,
};

/// Protocol version spoken on Lever's surface socket.
pub(super) const SURFACE_VERSION: u32 = frames::VERSION_1;
/// Longest frame accepted from Lever (64 MiB, matching `crowbar-agent`, so
/// `resume` replies carrying long threads are not truncated).
pub(super) const MAX_FRAME: usize = frames::LARGE_MAX_FRAME;

/// Encodes one framed JSON message (4-byte big-endian length + UTF-8 JSON).
pub(super) fn encode_frame<T: serde::Serialize + ?Sized>(message: &T) -> Vec<u8> {
    frames::encode_frame(message)
}

/// Reads one framed message from `stream` and decodes it directly into a
/// [`LeverMessage`] without an intermediate `serde_json::Value` clone.
pub(super) fn read_lever_message(stream: &mut UnixStream) -> Result<Option<LeverMessage>> {
    let body = frames::read_frame_bytes(stream, MAX_FRAME).map_err(frame_error_to_anyhow)?;
    decode_lever_message(&body)
}

/// Decodes raw UTF-8 JSON frame bytes directly into an optional [`LeverMessage`].
///
/// Invalid JSON returns an error (matching the transport's framing contract).
/// Valid JSON objects that are unrecognized or unsupported return `Ok(None)`
/// and log at debug level.
pub(super) fn decode_lever_message(bytes: &[u8]) -> Result<Option<LeverMessage>> {
    match serde_json::from_slice::<ServerMessage>(bytes) {
        Ok(msg) => {
            if msg.is_unknown() {
                log::debug!("Ignoring unrecognized Lever message variant");
                return Ok(None);
            }
            Ok(from_server_message(msg))
        }
        Err(err) => {
            // Distinguish syntactically invalid JSON or invalid UTF-8 (a
            // framing error) from valid JSON whose schema we do not understand
            // (ignored). A full Value parse runs only on this error path so
            // invalid UTF-8 inside JSON strings is never silently skipped.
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

/// Translates one message from Lever's surface socket into a [`LeverMessage`]
/// using `crowbar-ipc`'s typed [`ServerMessage`] schema.
#[cfg(test)]
pub fn parse_lever_message(msg: &serde_json::Value) -> Option<LeverMessage> {
    match ServerMessage::try_from_value(msg) {
        Ok(parsed) => {
            if parsed.is_unknown() {
                log::debug!("Ignoring unrecognized Lever message variant");
                return None;
            }
            from_server_message(parsed)
        }
        Err(err) => {
            log::debug!("Ignoring undecodable Lever message: {err}");
            None
        }
    }
}

pub(super) fn from_server_message(msg: ServerMessage) -> Option<LeverMessage> {
    match msg {
        ServerMessage::Reply(reply) => match reply {
            WireReply::Status(status) => {
                let harness_ids = status.harnesses.iter().map(|h| h.id.clone()).collect();
                let harnesses = status.harnesses.into_iter().map(|h| h.name).collect();
                Some(LeverMessage::Status(StatusInfo {
                    lever_version: status.lever_version,
                    harness_started: status.harness_started,
                    harnesses,
                    harness_ids,
                    free_hosted_models: status.free_hosted_models,
                    models_chosen: status.models_chosen,
                    default_mode: status.default_mode,
                    new_thread: status.new_thread,
                    last_pick: status.last_pick,
                    settings_error: status.settings_error,
                }))
            }
            WireReply::Models(offer) => Some(LeverMessage::Models(offer)),
            WireReply::FreeModels {
                enabled, models_chosen, ..
            } => Some(LeverMessage::FreeModels { enabled, models_chosen }),
            WireReply::Efforts {
                instance,
                model,
                efforts,
            } => Some(LeverMessage::Efforts {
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
                thread,
                instance,
                commands,
                known,
            } => Some(LeverMessage::Commands {
                thread,
                instance,
                commands,
                known,
            }),
            WireReply::ModelSet { thread, model } => Some(LeverMessage::ModelSet { thread, model }),
            WireReply::EffortSet { thread, effort } => Some(LeverMessage::EffortSet { thread, effort }),
            WireReply::ModeSet { thread, mode } => Some(LeverMessage::ModeSet { thread, mode }),
            WireReply::DefaultMode { mode } => Some(LeverMessage::DefaultMode { mode }),
            WireReply::Instances(snapshot) => Some(LeverMessage::Instances(snapshot)),
            WireReply::Activity { working, waiting } => Some(LeverMessage::Activity { working, waiting }),
            WireReply::List { threads } => Some(LeverMessage::List { threads }),
            WireReply::Resumed(resumed) => Some(LeverMessage::Resumed(ResumedThread {
                thread: resumed.thread,
                title: resumed.title,
                cwd: resumed.cwd,
                instance: resumed.instance,
                harness_name: resumed.harness_name,
                model: resumed.model,
                effort: resumed.effort,
                mode: resumed.mode,
                working: resumed.working,
                turns: resumed.turns.into_iter().map(turn_from_wire).collect(),
            })),
            WireReply::Sent { thread, turn } => Some(LeverMessage::Sent { thread, turn }),
            WireReply::Steered { thread, turn } => Some(LeverMessage::SteerTaken { thread, turn }),
            WireReply::Queued { thread, turn, .. } => Some(LeverMessage::QueueTaken { thread, turn }),
            WireReply::Archived { thread, .. } => Some(LeverMessage::Lifecycle {
                thread,
                deleted: false,
                warning: None,
            }),
            WireReply::Deleted { thread, warning } => Some(LeverMessage::Lifecycle {
                thread,
                deleted: true,
                warning,
            }),
            WireReply::ProjectMade { thread, cwd, created } => Some(LeverMessage::ProjectMade { thread, cwd, created }),
            WireReply::Dirs(listing) => Some(LeverMessage::Dirs(listing)),
            WireReply::Ok => Some(LeverMessage::Ok),
            // A refused `archive` or `delete` names its thread, which may be
            // a row's and not the one in front.
            WireReply::Error {
                code,
                message,
                thread: Some(thread),
                ..
            } => Some(LeverMessage::EndRefused { thread, code, message }),
            WireReply::Error {
                code, message, request, ..
            } => Some(LeverMessage::Error { code, message, request }),
            WireReply::Waits { waits } => Some(LeverMessage::Waits(waits)),
            WireReply::Transcript { thread, markdown } => Some(LeverMessage::Transcript { thread, markdown }),
            WireReply::ThreadRefused { thread, message, .. } => Some(LeverMessage::RowRefused { thread, message }),
            WireReply::TitleModel { .. }
            | WireReply::McpTools { .. }
            | WireReply::McpResult { .. }
            | WireReply::Instance { .. }
            | WireReply::NewThread { .. }
            | WireReply::LastPick { .. }
            | WireReply::Unknown => None,
        },
        ServerMessage::Event(event) => match event {
            WireEvent::Activity { working, waiting } => Some(LeverMessage::Activity { working, waiting }),
            WireEvent::Models(offer) => Some(LeverMessage::Models(offer)),
            WireEvent::FreeModels {
                enabled, models_chosen, ..
            } => Some(LeverMessage::FreeModels { enabled, models_chosen }),
            WireEvent::Instances(snapshot) => Some(LeverMessage::Instances(snapshot)),
            WireEvent::Threads { threads, finished } => Some(LeverMessage::Threads { threads, finished }),
            WireEvent::TitleFailed { thread, message } => Some(LeverMessage::RowRefused { thread, message }),
            WireEvent::Deleted { thread } => Some(LeverMessage::Lifecycle {
                thread,
                deleted: true,
                warning: None,
            }),
            WireEvent::Archived { thread, archived } => archived.then_some(LeverMessage::Lifecycle {
                thread,
                deleted: false,
                warning: None,
            }),
            WireEvent::Commands {
                thread,
                instance,
                commands,
            } => Some(LeverMessage::Commands {
                thread,
                instance,
                commands,
                known: true,
            }),
            WireEvent::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
                ..
            } => Some(LeverMessage::ThreadUpdated {
                thread,
                title,
                cwd,
                mode,
                model,
                effort,
            }),
            WireEvent::Message {
                thread,
                turn,
                text,
                context,
                origin,
            } => Some(LeverMessage::Message {
                thread,
                turn,
                text,
                context,
                from_harness: origin.as_deref() == Some("harness"),
                from_wait: origin.as_deref() == Some("wait"),
            }),
            WireEvent::TurnContext { thread, turn, context } => {
                Some(LeverMessage::TurnContext { thread, turn, context })
            }
            WireEvent::TurnShares { thread, turn, shares } => Some(LeverMessage::TurnShares { thread, turn, shares }),
            WireEvent::Text { thread, turn, text } => Some(LeverMessage::Text { thread, turn, text }),
            WireEvent::Steered { thread, turn, steer } => Some(LeverMessage::Steered {
                thread,
                turn,
                steer: steer_from_wire(steer, 0),
            }),
            WireEvent::Queued { thread, turn, queued } => Some(LeverMessage::Queued {
                thread,
                turn,
                queued: queued_from_wire(queued),
            }),
            WireEvent::Act { thread, turn, act } => Some(LeverMessage::Act {
                thread,
                turn,
                act: act_from_wire(act),
            }),
            WireEvent::Note { thread, turn, note } => Some(LeverMessage::Note {
                thread,
                turn,
                note: note_from_wire(note),
            }),
            WireEvent::Request { thread, turn, request } => Some(LeverMessage::Request {
                thread,
                turn,
                request: request_from_wire(request),
            }),
            WireEvent::ShareRequest { thread, turn, request } => Some(LeverMessage::ShareRequest {
                thread,
                turn,
                request: share_request_from_wire(request),
            }),
            WireEvent::Subagent { thread, turn, subagent } => Some(LeverMessage::Subagent {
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
            } => Some(LeverMessage::SubagentText {
                thread,
                turn,
                subagent,
                role,
                text,
            }),
            WireEvent::SubagentAct {
                thread,
                turn,
                subagent,
                act,
            } => Some(LeverMessage::SubagentAct {
                thread,
                turn,
                subagent,
                act: act_from_wire(act),
            }),
            WireEvent::Done { thread, turn } => Some(LeverMessage::Done { thread, turn }),
            WireEvent::Stopped { thread, turn } => Some(LeverMessage::Stopped { thread, turn }),
            WireEvent::Failed { thread, turn, message } => Some(LeverMessage::Failed { thread, turn, message }),
            WireEvent::Interrupted { thread, turn } => Some(LeverMessage::Interrupted { thread, turn }),
            WireEvent::Wait { state, wait, .. } => Some(LeverMessage::Wait {
                ended: state == "ended",
                wait,
            }),
            WireEvent::Unknown => None,
        },
    }
}

#[cfg(test)]
pub(super) fn parse_turn(value: &serde_json::Value) -> Option<Turn> {
    serde_json::from_value::<TurnWire>(value.clone())
        .ok()
        .map(turn_from_wire)
}

fn queued_from_wire(q: QueuedWire) -> Queued {
    Queued {
        id: q.id,
        text: q.text,
        state: q.state,
    }
}

fn steer_from_wire(s: SteerWire, fallback_at: usize) -> Steer {
    Steer {
        text: s.text,
        at: s.at.and_then(|v| usize::try_from(v).ok()).unwrap_or(fallback_at),
        context: s.context,
        shares: s.shares,
    }
}

fn act_from_wire(a: ActWire) -> Act {
    let state = match a.state.as_str() {
        "working" => ActState::Working,
        "done" => ActState::Done,
        "failed" => ActState::Failed,
        _ => ActState::Pending,
    };
    Act {
        id: a.id,
        kind: a.kind,
        title: a.title,
        state,
        detail: a.detail,
        at: a.at.and_then(|at| usize::try_from(at).ok()),
    }
}

fn note_from_wire(n: NoteWire) -> Note {
    Note { id: n.id, text: n.text }
}

fn request_from_wire(r: RequestWire) -> Request {
    let state = match r.state.as_str() {
        "answered" => RequestState::Answered,
        "withdrawn" => RequestState::Withdrawn,
        _ => RequestState::Waiting,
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
        state,
        answer: r.answer,
        sending: None,
    }
}

fn share_request_from_wire(r: ShareRequestWire) -> ShareRequest {
    let state = match r.state.as_str() {
        "answered" => RequestState::Answered,
        "withdrawn" => RequestState::Withdrawn,
        _ => RequestState::Waiting,
    };
    ShareRequest {
        id: r.id,
        kind: r.kind,
        target: r.target,
        label: r.label,
        state,
        answer: r.answer,
        sending: None,
        error: None,
    }
}

fn subagent_state_from_wire(state: &str, error: Option<&str>) -> SubagentState {
    match state {
        "working" => SubagentState::Working,
        "stopped" => SubagentState::Stopped,
        "interrupted" => SubagentState::Interrupted,
        "failed" => SubagentState::Failed(calm_turn_error(error.unwrap_or("The subagent failed."))),
        _ => SubagentState::Done,
    }
}

fn subagent_from_wire(s: SubagentWire) -> Subagent {
    let state = subagent_state_from_wire(&s.state, s.error.as_deref());
    Subagent {
        id: s.id,
        title: s.title,
        state,
        started: s.started,
        ended: s.ended,
        messages: s.messages,
        acts: s.acts.into_iter().map(act_from_wire).collect(),
    }
}

fn subagent_from_event_wire(s: SubagentEventWire) -> Subagent {
    let state = subagent_state_from_wire(&s.state, s.error.as_deref());
    Subagent {
        id: s.id,
        title: s.title,
        state,
        started: s.started,
        ended: s.ended,
        messages: s.messages,
        acts: s.acts.into_iter().map(act_from_wire).collect(),
    }
}

fn turn_from_wire(t: TurnWire) -> Turn {
    let answer_len = t.answer.len();
    let state = match t.state.as_str() {
        "working" => TurnState::Working,
        "stopped" => TurnState::Stopped,
        "interrupted" => TurnState::Interrupted,
        "failed" => TurnState::Failed(calm_turn_error(t.error.as_deref().unwrap_or("The turn failed."))),
        _ => TurnState::Done,
    };
    Turn {
        turn: t.turn,
        message: t.message,
        context: t.context,
        shares: t.shares,
        acts: t.acts.into_iter().map(act_from_wire).collect(),
        notes: t.notes.into_iter().map(note_from_wire).collect(),
        requests: t.requests.into_iter().map(request_from_wire).collect(),
        share_requests: t.share_requests.into_iter().map(share_request_from_wire).collect(),
        subagents: t.subagents.into_iter().map(subagent_from_wire).collect(),
        mode: t.mode,
        answer: t.answer,
        state,
        started: t.started,
        ended: t.ended,
        from_harness: t.origin.as_deref() == Some("harness"),
        from_wait: t.origin.as_deref() == Some("wait"),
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
    fn decode_lever_message_rejects_invalid_utf8_in_json_strings() {
        // Valid JSON with an unknown event is ignored.
        assert!(
            decode_lever_message(br#"{"event":"future-thing","v":1}"#)
                .unwrap()
                .is_none()
        );
        // Invalid UTF-8 inside a JSON string must fail framing rather than being silently ignored.
        let bad = b"{\"event\":\"future-thing\",\"text\":\"\xff\"}";
        assert!(decode_lever_message(bad).is_err());
    }

    #[test]
    fn a_refused_archive_or_delete_keeps_the_thread_it_was_asked_about() {
        let refused =
            br#"{"reply":"error","code":"no-thread","message":"This thread no longer exists.","thread":"t-2"}"#;
        assert!(matches!(
            decode_lever_message(refused).unwrap(),
            Some(LeverMessage::EndRefused { thread, code, .. }) if thread == "t-2" && code == "no-thread"
        ));
        // Any other refusal names no thread, and is of what the shell has open.
        let other = br#"{"reply":"error","code":"no-thread","message":"This thread no longer exists."}"#;
        assert!(matches!(
            decode_lever_message(other).unwrap(),
            Some(LeverMessage::Error { code, .. }) if code == "no-thread"
        ));
    }
}

use super::super::requests;
use super::super::secrets::boottime;
use super::super::turns::RequestTarget;
use super::super::wire::{error_outcome, error_outcome_for_request, notes_changed, ok_reply};
use super::{Broadcast, Confirmation, Log, McpCall, PeerReply, RequestOutcome, Service, mcp, mcp_result};
use crate::mcp::notes::{KEEP_NOTE_WAIT, parse_search, parse_suggestion};
use crate::store::{NewRequest, NoteError, RequestRecord};
use crowbar_protocol::lever::{
    ErrorCode, ForkMessage, ForkPoint, NOTE_KIND, NOTE_SOURCE, NOTE_TEXT, NoteDraft, NoteKind, RequestState,
    message_link,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

pub(super) const RESTRICTED: &str = "Only the main session of a turn the person started can suggest a note. A native helper, a Side thread, an assigned task or an automatic turn can't.";
const TITLE: &str = "Keep this note?";
const DECLINED: &str = "The person didn't keep this note.";
const NOT_YET: &str = "The person hasn't answered yet. Nothing was kept.";
const GONE: &str = "That request no longer waits.";
const UNSAVED: &str = "Could not save the note. Try again.";

pub(super) struct PendingNote {
    id: String,
    turn: u64,
    session: String,
    project: String,
    pub(super) deadline: Duration,
}

enum Ending {
    Kept(String),
    Declined,
    TimedOut,
    Withdrawn,
}

fn refusal(message: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(false, message.to_owned(), None)),
        ..RequestOutcome::default()
    }
}

fn told(error: NoteError) -> String {
    match error {
        NoteError::Refused(message) => message.into(),
        NoteError::Storage(_) | NoteError::Changed(_) => UNSAVED.into(),
    }
}

fn kept(draft: &NoteDraft) -> String {
    json!({"kept": true, "note": draft}).to_string()
}

fn answered(fields: &BTreeMap<String, String>) -> Option<NoteDraft> {
    if fields
        .keys()
        .any(|name| ![NOTE_KIND, NOTE_TEXT, NOTE_SOURCE].contains(&name.as_str()))
    {
        return None;
    }
    Some(NoteDraft {
        kind: NoteKind::parse(fields.get(NOTE_KIND)?)?,
        text: fields.get(NOTE_TEXT)?.clone(),
        source: fields.get(NOTE_SOURCE).cloned(),
    })
}

impl Service {
    pub(super) fn find_notes(&self, thread: &str, call: &McpCall<'_>) -> RequestOutcome {
        let found = parse_search(call.arguments)
            .map_err(str::to_owned)
            .and_then(|search| self.recorded().find_notes_mcp(thread, &search));
        match found {
            Ok(text) => RequestOutcome {
                reply: Some(mcp_result(true, text, None)),
                ..RequestOutcome::default()
            },
            Err(message) => refusal(&message),
        }
    }

    pub(super) fn suggest_note(
        &mut self,
        peer: u64,
        thread: &str,
        call: &McpCall<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some((session, turn, None)) = self.request_caller(thread, call) else {
            return refusal(RESTRICTED);
        };
        if !self.recorded().may_ask_the_person(thread, turn) {
            return refusal(RESTRICTED);
        }
        let session = session.to_owned();
        let project = match self.recorded().notes_project_of(thread) {
            Ok(project) => project,
            Err(message) => return refusal(&message),
        };
        let mut draft = match parse_suggestion(call.arguments) {
            Ok(draft) => draft,
            Err(message) => return refusal(message),
        };
        if self.mcp.confirmations.contains_key(&peer) || self.pending_thread_calls().any(|other| other == peer) {
            return refusal("This request is already waiting.");
        }
        if !requests::public_scope(self.secret_files(), thread, call.arguments) {
            return refusal("Leave private data out of the note.");
        }
        let asked = ForkPoint {
            turn,
            message: ForkMessage::Message,
        };
        draft.source = draft.source.or_else(|| message_link(thread, asked));
        let draft = match self.recorded().suggested_note(thread, &project, draft) {
            Ok((draft, true)) => {
                return RequestOutcome {
                    reply: Some(mcp_result(true, kept(&draft), None)),
                    ..RequestOutcome::default()
                };
            }
            Ok((draft, false)) => draft,
            Err(error) => return refusal(&told(error)),
        };
        let request = NewRequest {
            thread_id: thread,
            turn_number: turn,
            act: None,
            subagent: None,
            kind: mcp::TOOL_KEEP_NOTE,
            title: TITLE,
            detail: None,
            path: None,
            answers: &[],
            questions: &[],
        };
        let show = |record: &mut RequestRecord| record.note = Some(draft);
        let Some((id, event)) = self
            .record()
            .hold_request(&request, RequestTarget::Bridge(peer), show, log)
        else {
            return refusal("Could not record the request.");
        };
        let pending = PendingNote {
            id,
            turn,
            session,
            project,
            deadline: boottime().saturating_add(KEEP_NOTE_WAIT),
        };
        self.mcp.confirmations.insert(peer, Confirmation::Note(pending));
        RequestOutcome {
            broadcasts: vec![event],
            ..RequestOutcome::default()
        }
    }

    pub(in crate::service) fn answer_note(
        &mut self,
        thread: &str,
        request: &str,
        answer: &str,
        responses: Option<&BTreeMap<String, String>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let refuse = |code, message: &str| error_outcome_for_request(code, message, request);
        if self.request_from_thread() {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can keep a note.");
        }
        let peer = match self.recorded().waiting_request(request).map(|waiting| waiting.target) {
            Some(RequestTarget::Bridge(peer)) => peer,
            _ => return refuse(ErrorCode::NoRequest, GONE),
        };
        let held = match self.mcp.confirmations.get(&peer) {
            Some(Confirmation::Note(held)) if held.id == request => held,
            _ => return refuse(ErrorCode::NoRequest, GONE),
        };
        let draft = match (answer, responses) {
            ("no", None) => {
                return RequestOutcome {
                    reply: Some(ok_reply()),
                    broadcasts: self.finish_note(peer, request, Ending::Declined, log),
                    subscribe: None,
                };
            }
            ("once", None) => self
                .recorded()
                .waiting_request(request)
                .and_then(|waiting| waiting.record.note.clone()),
            ("once" | "reply", Some(fields)) => answered(fields),
            _ => None,
        };
        let Some(draft) = draft else {
            return refuse(
                ErrorCode::InvalidAnswer,
                "Give the note's kind and text, or don't keep it.",
            );
        };
        let record = self.recorded();
        if record.history_turn(thread, &held.session, false) != Some((held.turn, None))
            || !record.may_ask_the_person(thread, held.turn)
            || record.notes_project_of(thread).as_ref() != Ok(&held.project)
        {
            return RequestOutcome {
                broadcasts: self.finish_note(peer, request, Ending::Withdrawn, log),
                ..refuse(ErrorCode::NoRequest, GONE)
            };
        }
        let project = held.project.clone();
        let note = match self.record().keep_suggested_note(&project, draft) {
            Ok(note) => note,
            Err(NoteError::Refused(message)) => return refuse(ErrorCode::InvalidAnswer, message),
            Err(NoteError::Storage(_) | NoteError::Changed(_)) => return refuse(ErrorCode::StorageError, UNSAVED),
        };
        let mut broadcasts = self.finish_note(peer, request, Ending::Kept(kept(&note.draft())), log);
        broadcasts.push(notes_changed(project));
        RequestOutcome {
            reply: Some(ok_reply()),
            broadcasts,
            subscribe: None,
        }
    }

    pub(super) fn expire_note(&mut self, peer: u64, log: &mut Log) -> Vec<Broadcast> {
        let Some(Confirmation::Note(held)) = self.mcp.confirmations.get(&peer) else {
            return Vec::new();
        };
        let request = held.id.clone();
        self.finish_note(peer, &request, Ending::TimedOut, log)
    }

    fn finish_note(&mut self, peer: u64, request: &str, ending: Ending, log: &mut Log) -> Vec<Broadcast> {
        self.mcp.confirmations.remove(&peer);
        let (ok, text, state, answer) = match ending {
            Ending::Kept(text) => (true, text, RequestState::Answered, Some("once")),
            Ending::Declined => (false, DECLINED.into(), RequestState::Answered, Some("no")),
            Ending::TimedOut => (false, NOT_YET.into(), RequestState::Withdrawn, Some("timed_out")),
            Ending::Withdrawn => (false, RESTRICTED.into(), RequestState::Withdrawn, None),
        };
        self.reply_later(PeerReply {
            peer_id: peer,
            subscribe: None,
            message: mcp_result(ok, text, None),
        });
        self.record().request_ended(request, state, answer, log)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn expire_notes_for_test(&mut self) {
        for held in self.mcp.confirmations.values_mut() {
            if let Confirmation::Note(pending) = held {
                pending.deadline = Duration::ZERO;
            }
        }
    }
}

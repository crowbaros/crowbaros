use super::super::requests;
use super::super::turns::{RequestTarget, ThreadRead};
use super::super::wire::{error_outcome, error_outcome_for_request, ok_reply};
use super::{Broadcast, Confirmation, Log, McpCall, PeerReply, RequestOutcome, Service, mcp, mcp_result};
use crate::mcp::thread_request::ThreadAsk;
use crate::store::{NewRequest, RequestRecord};
use crowbar_protocol::lever::{ErrorCode, RequestState, THREAD_CHOICE, ThreadRequest};
use std::collections::BTreeMap;

pub(super) const RESTRICTED: &str = "Only the main session of a turn the person started can ask for a thread. A native helper, a Side thread, an assigned task or an automatic turn can't.";
const DECLINED: &str = "The person didn't allow a thread.";
const GONE: &str = "That request no longer waits.";

pub(super) struct PendingThread {
    id: String,
    turn: u64,
    session: String,
}

fn refusal(message: &str) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(false, message.to_owned(), None)),
        ..RequestOutcome::default()
    }
}

impl Service {
    pub(super) fn request_thread(
        &mut self,
        peer: u64,
        thread: &str,
        call: &McpCall<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some((session, turn, None)) = self.request_caller(thread, call) else {
            return refusal(RESTRICTED);
        };
        if !self.recorded().may_ask_for_threads(thread, turn) {
            return refusal(RESTRICTED);
        }
        let session = session.to_owned();
        let ask = match ThreadAsk::parse(call.arguments) {
            Ok(ask) => ask,
            Err(message) => return refusal(message),
        };
        if self.mcp.confirmations.contains_key(&peer) || self.pending_thread_calls().any(|other| other == peer) {
            return refusal("This request is already waiting.");
        }
        if !requests::public_scope(self.secret_files(), thread, call.arguments) {
            return refusal("Give a reason and search words without private data.");
        }
        let request = NewRequest {
            thread_id: thread,
            turn_number: turn,
            act: None,
            subagent: None,
            kind: mcp::TOOL_REQUEST_THREAD,
            title: &ask.reason,
            detail: None,
            path: None,
            answers: &[],
            questions: &[],
        };
        let shown = ThreadRequest {
            search: ask.search.clone(),
            ..ThreadRequest::default()
        };
        let show = |record: &mut RequestRecord| record.choice = Some(shown);
        let Some((id, event)) = self
            .record()
            .hold_request(&request, RequestTarget::Bridge(peer), show, log)
        else {
            return refusal("Could not record the request.");
        };
        self.mcp
            .confirmations
            .insert(peer, Confirmation::Thread(PendingThread { id, turn, session }));
        RequestOutcome {
            broadcasts: vec![event],
            ..RequestOutcome::default()
        }
    }

    pub(in crate::service) fn answer_thread_request(
        &mut self,
        thread: &str,
        request: &str,
        answer: &str,
        responses: Option<&BTreeMap<String, String>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let refuse = |code, message| error_outcome_for_request(code, message, request);
        let missing = || refuse(ErrorCode::NoRequest, GONE);
        if self.request_from_thread() {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can choose a thread.");
        }
        let Some(RequestTarget::Bridge(peer)) = self.recorded().waiting_request(request).map(|waiting| waiting.target)
        else {
            return missing();
        };
        let Some(Confirmation::Thread(held)) = self.mcp.confirmations.get(&peer) else {
            return missing();
        };
        if held.id != request {
            return missing();
        }
        let target = match (answer, responses) {
            ("no", None) => None,
            ("once" | "reply", Some(fields)) if fields.len() == 1 => fields.get(THREAD_CHOICE),
            _ => return refuse(ErrorCode::InvalidAnswer, "Choose a thread or don't allow one."),
        };
        let Some(target) = target else {
            return RequestOutcome {
                reply: Some(ok_reply()),
                broadcasts: self.finish_thread_request(peer, request, Err((RequestState::Answered, DECLINED)), log),
                subscribe: None,
            };
        };
        if self.recorded().history_turn(thread, &held.session, false) != Some((held.turn, None))
            || !self.recorded().may_ask_for_threads(thread, held.turn)
        {
            return RequestOutcome {
                broadcasts: self.finish_thread_request(peer, request, Err((RequestState::Withdrawn, RESTRICTED)), log),
                ..missing()
            };
        }
        let Some((choice, read)) = self.recorded().choosable_thread(thread, target, request) else {
            return refuse(
                ErrorCode::InvalidAnswer,
                "The Agent can't be given that thread. Choose another.",
            );
        };
        let result = serde_json::to_string(&choice).unwrap_or_default();
        if !self.record().choose_thread(request, choice, log) {
            return refuse(ErrorCode::StorageError, "Could not save the choice. Try again.");
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            broadcasts: self.finish_thread_request(peer, request, Ok((result, read)), log),
            subscribe: None,
        }
    }

    fn finish_thread_request(
        &mut self,
        peer: u64,
        request: &str,
        result: Result<(String, ThreadRead), (RequestState, &str)>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        self.mcp.confirmations.remove(&peer);
        let (ok, text, state, answer) = match result {
            Ok((text, read)) => {
                self.record().allow_read(read);
                (true, text, RequestState::Answered, Some("once"))
            }
            Err((RequestState::Answered, text)) => (false, text.to_owned(), RequestState::Answered, Some("no")),
            Err((state, text)) => (false, text.to_owned(), state, None),
        };
        self.reply_later(PeerReply {
            peer_id: peer,
            subscribe: None,
            message: mcp_result(ok, text, None),
        });
        self.record().request_ended(request, state, answer, log)
    }

    pub(in crate::service) fn take_back_thread(&mut self, thread: &str, request: &str) -> RequestOutcome {
        if self.request_from_thread() {
            return error_outcome(ErrorCode::Unauthorized, "Only the person can take a thread back.");
        }
        let broadcasts = self.record().take_back(thread, request);
        if broadcasts.is_empty() {
            return error_outcome_for_request(
                ErrorCode::NoRequest,
                "The Agent can no longer read that thread.",
                request,
            );
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts,
        }
    }
}

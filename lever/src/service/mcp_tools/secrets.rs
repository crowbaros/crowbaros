use super::super::secrets::{DeliveryError, Origin, boottime};
use super::super::turns::RequestTarget;
use super::super::wire::{ReplyFrame, error_outcome_for_request, ok_reply, unix_now};
use super::super::{requests, thread_access};
use super::{Broadcast, Confirmation, Log, McpCall, PeerReply, RequestOutcome, Service, mcp, mcp_result};
use crate::mcp::secret::Prompt;
use crate::store::{NewRequest, RequestRecord};
use crowbar_protocol::lever::{ErrorCode, RequestState, SECRET_FILE_TTL_SECONDS, SecretRequest, SecretValue};
use std::collections::BTreeMap;
use std::time::Duration;

const DECLINED: &str = "The person declined the request.";
const TIMED_OUT: &str = "The request timed out.";
const RESTRICTED: &str = "Only a current writable turn or its native subagent can ask for a credential.";

pub(super) struct PendingSecret {
    id: String,
    origin: Origin,
    session: String,
    prompt: Prompt,
    pub(super) deadline: Duration,
}

fn bridge_reply(result: Result<String, &str>) -> ReplyFrame {
    match result {
        Ok(text) => mcp_result(true, text, None),
        Err(message) => mcp_result(false, message.to_owned(), None),
    }
}

fn immediate(result: Result<String, &str>) -> RequestOutcome {
    RequestOutcome {
        reply: Some(bridge_reply(result)),
        ..RequestOutcome::default()
    }
}

impl Service {
    fn pending_secrets(&self) -> impl Iterator<Item = (u64, &PendingSecret)> {
        self.mcp.confirmations.iter().filter_map(|(&peer, held)| match held {
            Confirmation::Secret(pending) => Some((peer, pending.as_ref())),
            _ => None,
        })
    }

    pub(super) fn request_caller<'a>(
        &'a self,
        thread: &str,
        call: &McpCall<'a>,
    ) -> Result<(&'a str, u64, Option<String>), &'static str> {
        let harness = self.thread_harness(thread).ok_or(RESTRICTED)?;
        if call.meta_session.is_none()
            && (call.session.is_empty()
                || harness.bridge_requires_confirmation().is_some()
                || harness.requires_session_token()
                    && matches!(call.tool, mcp::TOOL_REQUEST_THREAD | mcp::TOOL_READ_THREAD))
        {
            return Err(RESTRICTED);
        }
        let session = harness
            .request_call_session(thread, call.meta_session, call.tool, call.arguments)
            .ok_or(RESTRICTED)?;
        let is_subagent = harness.is_subagent_session(session);
        self.current_bridge_session(thread, call.auth, call.session, session, is_subagent)
            .ok_or(RESTRICTED)?;
        let record = self.recorded();
        if let Some((turn, subagent)) = record.history_turn(thread, session, is_subagent) {
            return Ok((session, turn, subagent));
        }
        if is_subagent
            && let Some(sub) = record.working_subagent_of_session(thread, session)
            && sub.stop_asked.is_none()
            && let Some(reason) = record.waiting_for_launcher(thread, &sub.subagent_id)
        {
            return Err(reason);
        }
        Err(RESTRICTED)
    }

    pub(super) fn request_secret(
        &mut self,
        peer: u64,
        thread: String,
        call: &McpCall<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let (session, turn, subagent) = match self.request_caller(&thread, call) {
            Ok(caller) => caller,
            Err(reason) => return immediate(Err(reason)),
        };
        if thread_access::writable_turn(self, &thread, turn).is_none() {
            return immediate(Err(RESTRICTED));
        }
        let prompt = match Prompt::parse(call.arguments) {
            Ok(prompt) => prompt,
            Err(message) => return immediate(Err(message)),
        };
        let session = session.to_owned();
        let origin = Origin { thread, turn, subagent };
        self.secret_files().expire(boottime());
        if let Some(prior) = self.secret_files().retry(&origin, &prompt) {
            return immediate(prior);
        }
        if self.mcp.confirmations.contains_key(&peer)
            || self.pending_thread_calls().any(|other| other == peer)
            || prompt.key.is_some()
                && self
                    .pending_secrets()
                    .any(|(_, held)| held.origin == origin && held.prompt.key == prompt.key)
        {
            return immediate(Err("This request is already waiting."));
        }
        if !requests::public_scope(self.secret_files(), &origin.thread, call.arguments) {
            return immediate(Err("Use public labels and instructions without private data."));
        }
        let request = NewRequest {
            thread_id: &origin.thread,
            turn_number: turn,
            act: None,
            subagent: origin.subagent.as_deref(),
            kind: mcp::TOOL_REQUEST_SECRET,
            title: &prompt.label,
            detail: None,
            path: None,
            answers: &[],
            questions: &[],
        };
        let deadline = boottime().saturating_add(prompt.timeout);
        let descriptor = SecretRequest {
            reason: prompt.reason.clone(),
            url: prompt.url.clone(),
            fields: prompt.fields.clone(),
            expires_at: unix_now() + prompt.timeout.as_millis().div_ceil(1000) as i64,
            ttl_seconds: SECRET_FILE_TTL_SECONDS,
        };
        let show = |record: &mut RequestRecord| record.secret = Some(descriptor);
        let Some((id, event)) = self
            .record()
            .hold_request(&request, RequestTarget::Bridge(peer), show, log)
        else {
            return immediate(Err("Could not record the request."));
        };
        self.mcp.confirmations.insert(
            peer,
            Confirmation::Secret(Box::new(PendingSecret {
                id,
                origin,
                session,
                prompt,
                deadline,
            })),
        );
        RequestOutcome {
            broadcasts: vec![event],
            ..RequestOutcome::default()
        }
    }

    pub(super) fn expire_secret(&mut self, peer: u64, log: &mut Log) -> Vec<Broadcast> {
        self.finish_secret(peer, Err(TIMED_OUT), log)
    }

    fn finish_secret(&mut self, peer: u64, result: Result<String, &'static str>, log: &mut Log) -> Vec<Broadcast> {
        let Some(Confirmation::Secret(held)) = self.mcp.confirmations.remove(&peer) else {
            return Vec::new();
        };
        let (state, answer) = match &result {
            Ok(_) => (RequestState::Answered, Some("provided")),
            Err(TIMED_OUT) => (RequestState::Withdrawn, Some("timed_out")),
            Err(DECLINED) => (RequestState::Answered, Some("declined")),
            Err(_) => (RequestState::Withdrawn, None),
        };
        if let Err(message) = &result {
            self.secret_files().refuse(held.origin, held.prompt, message);
        }
        self.reply_later(PeerReply {
            peer_id: peer,
            subscribe: None,
            message: bridge_reply(result),
        });
        self.record().request_ended(&held.id, state, answer, log)
    }

    pub(in crate::service) fn handle_secret_answer(
        &mut self,
        thread: &str,
        request: &str,
        values: Option<BTreeMap<String, SecretValue>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let missing = || error_outcome_for_request(ErrorCode::NoRequest, "That request no longer waits.", request);
        let Some(waiting) = self
            .recorded()
            .waiting_request(request)
            .filter(|w| w.thread_id == thread && w.record.secret.is_some())
        else {
            return missing();
        };
        let RequestTarget::Bridge(peer) = waiting.target else {
            return missing();
        };
        let Some(Confirmation::Secret(held)) = self.mcp.confirmations.get(&peer) else {
            return missing();
        };
        if held.id != request || held.origin.thread != thread || self.request_from_thread() {
            return missing();
        }
        if boottime() >= held.deadline {
            return RequestOutcome {
                broadcasts: self.finish_secret(peer, Err(TIMED_OUT), log),
                ..missing()
            };
        }
        let outcome = if let Some(values) = values {
            let origin = held.origin.clone();
            let prompt = held.prompt.clone();
            if self
                .recorded()
                .history_turn(thread, &held.session, origin.subagent.is_some())
                != Some((origin.turn, origin.subagent.clone()))
                || thread_access::writable_turn(self, thread, origin.turn).is_none()
            {
                return RequestOutcome {
                    broadcasts: self.finish_secret(peer, Err(RESTRICTED), log),
                    ..missing()
                };
            }
            match self.secret_files().provide(&origin, &prompt, values) {
                Ok(paths) => Ok(paths),
                Err(DeliveryError::Invalid) => {
                    return error_outcome_for_request(
                        ErrorCode::InvalidAnswer,
                        "Fill in every required field with one line of at most 8192 bytes.",
                        request,
                    );
                }
                Err(DeliveryError::Unavailable) => {
                    let message = "Lever could not create private temporary files in the runtime directory.";
                    return RequestOutcome {
                        broadcasts: self.finish_secret(peer, Err(message), log),
                        ..error_outcome_for_request(ErrorCode::StorageError, message, request)
                    };
                }
            }
        } else {
            Err(DECLINED)
        };
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: self.finish_secret(peer, outcome, log),
        }
    }
}

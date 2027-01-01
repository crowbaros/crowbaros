use super::super::secrets::{CallReply, DeliveryError, Origin, Recipient, boottime, submitted};
use super::super::turns::RequestTarget;
use super::super::wire::{ReplyFrame, error_outcome_for_request, ok_reply, unix_now};
use super::super::{requests, thread_access};
use super::{Broadcast, Confirmation, Log, McpCall, PeerReply, RequestOutcome, Service, mcp, mcp_result};
use crate::mcp::secret::Prompt;
use crate::store::{NewRequest, RequestRecord};
use crowbar_protocol::lever::{ErrorCode, RequestState, SECRET_FILE_TTL_SECONDS, SecretRequest, SecretValue};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;

const CARD_LIFETIME: Duration = Duration::from_secs(60 * 60);
const UNAVAILABLE: &str = "Lever could not create private temporary files in the runtime directory.";
const RESTRICTED: &str = "Only a current writable turn or its native subagent can ask for a credential.";

pub(super) struct PendingSecret {
    pub(super) id: String,
    origin: Origin,
    session: String,
    prompt: Prompt,
    recipient: Recipient,
    pub(super) deadline: Duration,
    pub(super) expires: Duration,
    expires_at: i64,
}

impl PendingSecret {
    fn open(&self) -> String {
        json!({
            "status": "pending",
            "request": self.id,
            "label": self.prompt.label,
            "expires_at": self.expires_at,
            "message": "The private request is still open. Finish this turn and do not ask again while it is open. Lever will tell this thread when the person provides the input."
        }).to_string()
    }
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
    fn pending_secrets(&self) -> impl Iterator<Item = &PendingSecret> {
        self.mcp
            .confirmations
            .values()
            .filter_map(|held| match held {
                Confirmation::Secret(pending) => Some(pending.as_ref()),
                _ => None,
            })
            .chain(self.mcp.deferred_secrets.values().map(Box::as_ref))
    }

    pub(in crate::service) fn has_private_work(&self, thread: &str) -> bool {
        self.pending_secrets().any(|held| held.origin.thread == thread)
            || self.turns.secrets().awaiting_input_delivery(thread)
    }

    pub(in crate::service) fn learn_private_model(&mut self, thread: &str, model: &str) {
        for confirmation in self.mcp.confirmations.values_mut() {
            if let Confirmation::Secret(held) = confirmation
                && held.origin.thread == thread
            {
                held.recipient.learn_model(model);
            }
        }
        for held in self
            .mcp
            .deferred_secrets
            .values_mut()
            .filter(|held| held.origin.thread == thread)
        {
            held.recipient.learn_model(model);
        }
        self.secret_files().learn_model(thread, model);
    }

    fn private_request(&self, request: &str) -> Option<(Option<u64>, &PendingSecret)> {
        match self.recorded().waiting_request(request)?.target {
            RequestTarget::Bridge(peer) => match self.mcp.confirmations.get(&peer)? {
                Confirmation::Secret(pending) if pending.id == request => Some((Some(peer), pending)),
                _ => None,
            },
            RequestTarget::DeferredSecret => Some((None, self.mcp.deferred_secrets.get(request)?)),
            _ => None,
        }
    }

    pub(in crate::service) fn can_resume_private_input(&self, link: &crowbar_protocol::lever::RequestLink) -> bool {
        !link.share
            && self.private_request(&link.request).is_some_and(|(peer, held)| {
                peer.is_none()
                    && held.origin.thread == link.thread
                    && held.origin.turn == link.turn
                    && boottime() < held.expires
                    && self.private_recipient_change(&held.origin, &held.recipient).is_none()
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
                    && (matches!(call.tool, mcp::TOOL_REQUEST_THREAD | mcp::TOOL_READ_THREAD)
                        || mcp::is_time_wait(call.tool, call.arguments)))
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
            && !sub.is_stopping()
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
        let now = boottime();
        self.secret_files().expire(now);
        let expired = self.expire_private_requests(now, log);
        self.defer_broadcasts(expired);
        let stale = self.check_private_recipients(Some(&origin.thread), log);
        self.defer_broadcasts(stale);
        if let Some(prior) = self.turns.secrets().retry(&origin, &prompt) {
            return immediate(prior);
        }
        if self.mcp.confirmations.contains_key(&peer) || self.pending_thread_calls().any(|other| other == peer) {
            return immediate(Err("This request is already waiting."));
        }
        if !requests::task_scope(self.secret_files(), &origin.thread, call.arguments) {
            return immediate(Err("Use public labels and instructions without private data."));
        }
        if let Some(id) = self.turns.secrets().submitted(&origin.thread, &prompt, |source| {
            self.same_input_goal(&origin.thread, source, turn)
        }) {
            self.secret_files().bind(&origin, &prompt, &id, CallReply::Submitted);
            return immediate(Ok(submitted(&id, &prompt)));
        }
        let open = self
            .pending_secrets()
            .find(|held| {
                held.origin.thread == origin.thread
                    && held.prompt.same_form(&prompt)
                    && self.same_input_goal(&origin.thread, held.origin.turn, turn)
            })
            .map(|held| (held.id.clone(), held.open()));
        if let Some((id, status)) = open {
            let live_peer = self.mcp.confirmations.iter().find_map(|(peer, held)| match held {
                Confirmation::Secret(pending) if pending.id == id => Some(*peer),
                _ => None,
            });
            if let Some(peer) = live_peer {
                self.defer_secret(peer);
            }
            self.secret_files().bind(&origin, &prompt, &id, CallReply::Open);
            return immediate(Ok(status));
        }
        let Ok(Some(meta)) = self.recorded().meta(&origin.thread) else {
            return immediate(Err(RESTRICTED));
        };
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
        let deadline = now.saturating_add(prompt.timeout);
        let expires_at = unix_now() + CARD_LIFETIME.as_secs() as i64;
        let descriptor = SecretRequest {
            reason: prompt.reason.clone(),
            url: prompt.url.clone(),
            fields: prompt.fields.clone(),
            expires_at,
            ttl_seconds: SECRET_FILE_TTL_SECONDS,
        };
        let show = |record: &mut RequestRecord| record.secret = Some(descriptor);
        let Some((id, event)) = self
            .record()
            .hold_request(&request, RequestTarget::Bridge(peer), show, log)
        else {
            return immediate(Err("Could not record the request."));
        };
        self.secret_files().bind(&origin, &prompt, &id, CallReply::Open);
        self.mcp.confirmations.insert(
            peer,
            Confirmation::Secret(Box::new(PendingSecret {
                id,
                origin,
                session,
                prompt,
                recipient: Recipient::new(meta),
                deadline,
                expires: now.saturating_add(CARD_LIFETIME),
                expires_at,
            })),
        );
        RequestOutcome {
            broadcasts: vec![event],
            ..RequestOutcome::default()
        }
    }

    pub(in crate::service) fn detach_expired_secret_call(&mut self, peer: u64) -> Option<PeerReply> {
        if matches!(self.mcp.confirmations.get(&peer), Some(Confirmation::Secret(held)) if held.deadline <= boottime())
        {
            return self.detach_secret(peer);
        }
        None
    }

    pub(super) fn defer_secret(&mut self, peer: u64) {
        if let Some(reply) = self.detach_secret(peer) {
            self.reply_later(reply);
        }
    }

    fn detach_secret(&mut self, peer: u64) -> Option<PeerReply> {
        let Some(Confirmation::Secret(held)) = self.mcp.confirmations.remove(&peer) else {
            return None;
        };
        self.record().defer_private_request(&held.id);
        let reply = PeerReply {
            peer_id: peer,
            subscribe: None,
            message: bridge_reply(Ok(held.open())),
        };
        self.mcp.deferred_secrets.insert(held.id.clone(), held);
        Some(reply)
    }

    pub(super) fn expire_private_requests(&mut self, now: Duration, log: &mut Log) -> Vec<Broadcast> {
        let expired: Vec<_> = self
            .pending_secrets()
            .filter(|held| held.expires <= now)
            .map(|held| held.id.clone())
            .collect();
        expired
            .into_iter()
            .flat_map(|id| self.finish_secret(&id, Err("timed_out"), log))
            .collect()
    }

    pub(in crate::service) fn close_private_requests(
        &mut self,
        thread: &str,
        turn: Option<u64>,
        why: &'static str,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let requests: Vec<_> = self
            .pending_secrets()
            .filter(|held| held.origin.thread == thread && turn.is_none_or(|turn| held.origin.turn == turn))
            .map(|held| held.id.clone())
            .collect();
        requests
            .into_iter()
            .flat_map(|id| self.finish_secret(&id, Err(why), log))
            .collect()
    }

    fn finish_secret(&mut self, request: &str, result: Result<String, &'static str>, log: &mut Log) -> Vec<Broadcast> {
        let Some((peer, _)) = self.private_request(request) else {
            return Vec::new();
        };
        let (state, answer) = match result {
            Ok(_) if peer.is_none() => (RequestState::Answered, "submitted"),
            Ok(_) => (RequestState::Answered, "provided"),
            Err("declined") => (RequestState::Answered, "declined"),
            Err(why) => (RequestState::Withdrawn, why),
        };
        if let Some(peer) = peer {
            self.mcp.confirmations.remove(&peer);
        } else {
            self.mcp.deferred_secrets.remove(request);
        }
        let reply = result.map_err(|why| match why {
            "declined" => "The person declined the request.",
            "timed_out" => "The private request expired.",
            "access_changed" | "model_changed" | "session_changed" | "folder_changed" | "goal_changed" => RESTRICTED,
            "unavailable" => UNAVAILABLE,
            "archived" => "The thread was archived.",
            "deleted" => "The thread was deleted.",
            "interrupted" => "The private request was interrupted.",
            _ => "The request was stopped.",
        });
        self.secret_files().answer_calls(
            request,
            match &reply {
                Err(message) => CallReply::Refused(message),
                Ok(_) if peer.is_none() => CallReply::Submitted,
                Ok(_) => CallReply::Provided,
            },
        );
        if let Some(peer) = peer {
            self.reply_later(PeerReply {
                peer_id: peer,
                subscribe: None,
                message: bridge_reply(reply),
            });
        }
        self.record().request_ended(request, state, Some(answer), log)
    }

    pub(in crate::service) fn private_recipient_change(
        &self,
        origin: &Origin,
        recipient: &Recipient,
    ) -> Option<&'static str> {
        let thread = &origin.thread;
        let record = self.recorded();
        if record.being_deleted(thread) {
            return Some("deleted");
        }
        match record.archived(thread) {
            Ok(true) => return Some("archived"),
            Err(_) => return Some("unavailable"),
            Ok(false) => {}
        }
        if self.machine_turns_stopped(thread) {
            return Some("stopped");
        }
        match record.goal_turn(thread, origin.turn) {
            Ok(crate::store::GoalTurn::Open | crate::store::GoalTurn::Unscoped) => {}
            Ok(crate::store::GoalTurn::Closed) => return Some("goal_changed"),
            Err(_) => return Some("unavailable"),
        }
        let Ok(Some(meta)) = record.meta(thread) else {
            return Some("unavailable");
        };
        recipient.changed(&meta).or_else(|| {
            (self.restricted_bridge(thread) || !thread_access::writable_mode(&meta.mode)).then_some("access_changed")
        })
    }

    pub(in crate::service) fn check_private_recipients(
        &mut self,
        thread: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let in_scope = |origin: &Origin| thread.is_none_or(|id| origin.thread == id);
        let stale: Vec<_> = self
            .pending_secrets()
            .filter(|held| in_scope(&held.origin))
            .filter_map(|held| {
                self.private_recipient_change(&held.origin, &held.recipient)
                    .map(|why| (held.id.clone(), why))
            })
            .collect();
        let invalid: Vec<_> = self
            .turns
            .secrets()
            .recipients()
            .filter(|(_, origin, _)| in_scope(origin))
            .filter_map(|(id, origin, recipient)| {
                self.private_recipient_change(origin, recipient)
                    .map(|why| (id.to_owned(), why))
            })
            .collect();
        for (id, why) in invalid {
            self.secret_files().finish_input(&id, why);
        }
        stale
            .into_iter()
            .flat_map(|(id, why)| self.finish_secret(&id, Err(why), log))
            .collect()
    }

    pub(in crate::service) fn handle_secret_answer(
        &mut self,
        thread: &str,
        request: &str,
        values: Option<BTreeMap<String, SecretValue>>,
        log: &mut Log,
    ) -> RequestOutcome {
        let missing = || error_outcome_for_request(ErrorCode::NoRequest, "That request no longer waits.", request);
        let Some((peer, held)) = self.private_request(request) else {
            return missing();
        };
        if held.origin.thread != thread || self.request_from_thread() {
            return missing();
        }
        let now = boottime();
        if now >= held.expires {
            return RequestOutcome {
                broadcasts: self.finish_secret(request, Err("timed_out"), log),
                ..missing()
            };
        }
        if let Err(outcome) = self.require_unpaused(thread, Some(held.origin.turn)) {
            return outcome;
        }
        if let Some(peer) = peer
            && now >= held.deadline
        {
            self.defer_secret(peer);
        }
        let outcome = if let Some(values) = values {
            let Some((peer, held)) = self.private_request(request) else {
                return missing();
            };
            let origin = held.origin.clone();
            let prompt = held.prompt.clone();
            let stale = self.private_recipient_change(&origin, &held.recipient);
            if stale.is_some()
                || peer.is_some()
                    && (self
                        .recorded()
                        .history_turn(thread, &held.session, origin.subagent.is_some())
                        != Some((origin.turn, origin.subagent.clone()))
                        || thread_access::writable_turn(self, thread, origin.turn).is_none())
            {
                return RequestOutcome {
                    broadcasts: self.finish_secret(request, Err(stale.unwrap_or("interrupted")), log),
                    ..missing()
                };
            }
            let follow_up = peer.is_none().then(|| held.recipient.clone());
            match self
                .secret_files()
                .provide(&origin, &prompt, values, request, follow_up)
            {
                Ok(paths) => Ok(paths),
                Err(DeliveryError::Invalid) => {
                    return error_outcome_for_request(
                        ErrorCode::InvalidAnswer,
                        "Fill in every required field with one line of at most 8192 bytes.",
                        request,
                    );
                }
                Err(DeliveryError::Unavailable) => {
                    return RequestOutcome {
                        broadcasts: self.finish_secret(request, Err("unavailable"), log),
                        ..error_outcome_for_request(ErrorCode::StorageError, UNAVAILABLE, request)
                    };
                }
            }
        } else {
            Err("declined")
        };
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: self.finish_secret(request, outcome, log),
        }
    }
}

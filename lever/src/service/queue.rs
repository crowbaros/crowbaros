//! Active-turn steering and queued-message drain.

use super::ops::PendingTurnInput;
use super::secrets::PrivateMessage;
use super::shares::AttachedSharePayload;
use super::turns::{PendingSteer, SubagentSteer, TurnDispatch};
use super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, STEER_CHANGES_MESSAGE, error_outcome, error_reply, ok_reply,
    queued_event, store_failed, unix_now,
};
use super::{HarnessKey, SendCaller, SendClient, Service};
use crate::log::Log;
use crate::store::{QueuedFolder, QueuedRecord, SteerAcceptance, WaitLift};
use crowbar_protocol::lever::{
    DocumentAttachmentWire, ErrorCode, Event as WireEvent, ImageAttachmentWire, QueuedState, Reply as WireReply,
    SteerWire, TurnDelegate, share_kind_is_use,
};
use std::time::{Duration, Instant};

fn subagent_steer_uncertain() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "The harness didn’t confirm delivery. Check the subagent’s work before sending again.",
    )
}

pub(super) struct QueuedMessage<'a> {
    pub(super) return_from: Option<u64>,
    pub(super) conversation: Option<&'a crate::store::ConversationSend>,
    pub(super) peer_id: Option<u64>,
    pub(super) catalog_folder: Option<QueuedFolder>,
    pub(super) thread_id: &'a str,
    pub(super) turn: u64,
    pub(super) message: PrivateMessage<'a>,
    pub(super) has_quotes: bool,
    pub(super) from_surface: bool,
    pub(super) from_person: bool,
    pub(super) requires_caller: bool,
    pub(super) sent_by: Option<crate::store::MessageSource>,
    pub(super) attached_shares: Option<AttachedSharePayload>,
    pub(super) images: Vec<ImageAttachmentWire>,
    pub(super) documents: Vec<DocumentAttachmentWire>,
    pub(super) delegate: Option<TurnDelegate>,
    pub(super) mode: Option<&'a str>,
}

impl SendCaller {
    fn awaits_outcome(self) -> bool {
        matches!(self, Self::Action { .. })
    }
}

impl PendingSteer {
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self.caller {
            SendCaller::Action { deadline, .. } => Some(deadline),
            SendCaller::Person | SendCaller::Thread => None,
        }
    }
}

impl Service {
    pub(super) fn message_accepted(&mut self, thread_id: &str, caller: SendCaller, log: &mut Log) -> Vec<Broadcast> {
        if caller != SendCaller::Person {
            return Vec::new();
        }
        self.accept_personal_message(thread_id, WaitLift::Message, log)
    }

    pub(super) fn apply_settled_steers(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut events = Vec::new();
        let retry = match self.recorded().settled_steers() {
            Ok(threads) if threads.is_empty() => false,
            Ok(threads) => {
                for thread in threads {
                    events.extend(self.accept_personal_message(&thread, WaitLift::DeferredSteer, log));
                }
                !self.recorded().settled_steers().is_ok_and(|left| left.is_empty())
            }
            Err(error) => {
                store_failed(log, &error);
                true
            }
        };
        self.record().retry_steers(retry);
        events
    }

    fn accept_personal_message(&mut self, thread_id: &str, lift: WaitLift, log: &mut Log) -> Vec<Broadcast> {
        self.turns.personal_message_accepted(thread_id);
        let mut events = match self.end_selected_retries(thread_id, lift, log) {
            Ok(events) => events,
            Err(_) if lift == WaitLift::DeferredSteer => return Vec::new(),
            Err(_) => Vec::new(),
        };
        events.extend(self.lift_waits(thread_id, lift, log));
        events
    }

    /// The person's turn a message sent now could be steered into, with its
    /// session: one whose prompt the harness is working on, that the person
    /// has not asked to stop, on a session Lever is changing nothing of.
    pub(super) fn steerable_turn(&self, thread_id: &str, from_person: bool) -> Option<(u64, String)> {
        self.steerable_prompt(thread_id)
            .filter(|(turn, _)| self.recorded().accepts_steer(thread_id, *turn, from_person))
    }

    pub(super) fn steerable_prompt(&self, thread_id: &str) -> Option<(u64, String)> {
        let active = self.turns.working_turn(thread_id)?;
        if active.stop_asked.is_some()
            || self.session_change_pending(thread_id)
            || self.compacting(thread_id, active.turn)
        {
            return None;
        }
        match &active.dispatch {
            TurnDispatch::PromptInFlight { session_id }
                if self.thread_harness(thread_id).is_some_and(|h| h.can_steer(session_id))
                    && !self.turns.has_waiting_subagent_request(thread_id) =>
            {
                Some((active.turn, session_id.clone()))
            }
            _ => None,
        }
    }

    /// Steers a message into a thread's turn under way, when its harness can
    /// take one. The message shows in the thread, and its sender is answered,
    /// once Lever has saved it. An action's reply waits on what the harness
    /// does with it, for as long as the action may take.
    pub(super) fn steer_into_turn(
        &mut self,
        client: SendClient,
        turn: u64,
        session_id: &str,
        input: PendingTurnInput<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let PendingTurnInput {
            request,
            catalog_folder,
            thread_id,
            meta,
            text,
            shares,
            pre_attached,
            wanted,
        } = input;
        if wanted.changes(meta) {
            return error_outcome(ErrorCode::Working, STEER_CHANGES_MESSAGE);
        }
        let mut attached = if let Some(pre) = pre_attached {
            pre
        } else if client.from_surface && !shares.is_empty() {
            if let Err(outcome) = self.validate_send_shares(shares, false) {
                return outcome;
            }
            match self.prepare_attached_shares(thread_id, shares, &request.secrets) {
                Ok(super::shares::PreparedAttachedShares::Ready(attached)) => attached,
                Ok(super::shares::PreparedAttachedShares::NeedsVisuals {
                    pre_attached,
                    visual_shares,
                }) => {
                    return self.start_send_visual_captures(
                        client,
                        request.clone(),
                        thread_id.to_string(),
                        pre_attached,
                        visual_shares,
                    );
                }
                Err(outcome) => return outcome,
            }
        } else {
            AttachedSharePayload::default()
        };
        let prepared_images = if !request.images.is_empty() {
            match crate::attachments::prepare_send_images(&request.images) {
                Ok(prepared) => prepared,
                Err(err) => return error_outcome(ErrorCode::InvalidRequest, &err),
            }
        } else {
            Vec::new()
        };
        let prepared_documents = if !request.documents.is_empty() {
            match crate::attachments::prepare_send_documents(&request.documents) {
                Ok(prepared) => prepared,
                Err(err) => return error_outcome(ErrorCode::InvalidRequest, &err),
            }
        } else {
            Vec::new()
        };
        let mut message = match self
            .turns
            .secrets()
            .prepare_message(thread_id, &meta.mode, text, &request.secrets)
        {
            Ok(message) => message,
            Err(outcome) => return outcome,
        };
        let combined_prompt = attached.prompt.clone();
        let saved_paths = if !prepared_images.is_empty() {
            match self.recorded().attachments_dir(thread_id) {
                Some(dir) => match crate::attachments::save_attachments(&dir, &prepared_images) {
                    Ok(paths) => paths,
                    Err(err) => {
                        store_failed(log, &err);
                        return error_outcome(ErrorCode::StorageError, &err);
                    }
                },
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let wire_images: Vec<ImageAttachmentWire> = prepared_images
            .iter()
            .map(crate::attachments::PreparedImage::to_wire)
            .collect();
        let wire_documents: Vec<DocumentAttachmentWire> = if !prepared_documents.is_empty() {
            match self.recorded().attachments_dir(thread_id) {
                Some(dir) => match crate::attachments::save_document_attachments(&dir, &prepared_documents) {
                    Ok(wires) => wires,
                    Err(err) => {
                        if !wire_images.is_empty() {
                            crate::attachments::remove_attachments(&dir, &wire_images);
                        }
                        store_failed(log, &err);
                        return error_outcome(ErrorCode::StorageError, &err);
                    }
                },
                None => prepared_documents.iter().map(|doc| doc.to_wire(None)).collect(),
            }
        } else {
            Vec::new()
        };
        let images_json = (!wire_images.is_empty())
            .then(|| serde_json::to_string(&wire_images).ok())
            .flatten();
        let documents_json = (!wire_documents.is_empty())
            .then(|| serde_json::to_string(&wire_documents).ok())
            .flatten();
        // Persist steering reservation before RPC so store errors never dispatch.
        let has_explicit_shares =
            attached.prompt.is_some() || !attached.images.is_empty() || !attached.audits.is_empty();
        let requires_confirmation = self
            .thread_harness(thread_id)
            .is_some_and(crate::harness::Harness::requires_steer_confirmation);
        let queued = match self.record().queued(crate::store::NewQueuedTurn {
            return_from: None,
            conversation: request.conversation.as_ref(),
            thread_id,
            catalog_folder,
            turn_number: turn,
            text: &message.text,
            has_quotes: request.has_quotes,
            from_surface: client.from_surface,
            from_person: client.caller == SendCaller::Person,
            requires_caller: matches!(client.caller, SendCaller::Action { .. }),
            sent_by: request.sent_by,
            had_shares: has_explicit_shares,
            images: images_json.as_deref(),
            documents: documents_json.as_deref(),
            delegate: None,
            mode: wanted.mode,
            state: if requires_confirmation {
                QueuedState::Confirming
            } else {
                QueuedState::Steering
            },
            now: unix_now(),
        }) {
            Ok(queued) => queued,
            Err(err) => {
                if let Some(dir) = self.recorded().attachments_dir(thread_id) {
                    if !wire_images.is_empty() {
                        crate::attachments::remove_attachments(&dir, &wire_images);
                    }
                    if !wire_documents.is_empty() {
                        crate::attachments::remove_document_attachments(&dir, &wire_documents);
                    }
                }
                store_failed(log, &err);
                return error_outcome(ErrorCode::StorageError, &err);
            }
        };
        self.secret_files().accept_message(&mut message, turn, Some(&queued.id));
        let steer = self.turns.next_steer_number();
        let pre_strip_shares = attached.audits.clone();
        let saved_share_images = attached.images.clone();
        let (mut resolved_images, mut image_fallback_blocks) =
            self.resolve_share_images(thread_id, attached.images, &mut attached.audits);
        if !prepared_images.is_empty() {
            let supports_images = self
                .thread_harness(thread_id)
                .is_some_and(|h| h.capabilities().supports_prompt_images);
            if supports_images {
                for img in &prepared_images {
                    resolved_images.push(img.to_prompt_image());
                }
            } else {
                for (img, path) in prepared_images.iter().zip(saved_paths.iter()) {
                    image_fallback_blocks.push(crate::attachments::format_attached_image_path(
                        img.label.as_deref(),
                        &img.mime_type,
                        path,
                    ));
                }
            }
        }
        let mut resolved_documents = Vec::new();
        if !wire_documents.is_empty()
            && let Some(att_dir) = self.recorded().attachments_dir(thread_id)
        {
            let supports_docs = self.thread_harness(thread_id).is_some_and(|h| {
                let caps = h.capabilities();
                caps.supports_prompt_documents || caps.supports_embedded_context || caps.supports_resource_links
            });
            for att in &wire_documents {
                if let Some(prompt_doc) = crate::attachments::load_prompt_document(&att_dir, att) {
                    if supports_docs {
                        resolved_documents.push(prompt_doc);
                    } else {
                        image_fallback_blocks.push(crate::attachments::format_attached_document_path(
                            &prompt_doc.name,
                            &prompt_doc.mime_type,
                            prompt_doc.size,
                            &prompt_doc.path,
                        ));
                    }
                }
            }
        }
        let mut prompt_parts: Vec<&str> = Vec::new();
        if let Some(p) = combined_prompt.as_deref() {
            self.share_cards().text_attached(thread_id, p);
            prompt_parts.push(p);
        }
        for block in &image_fallback_blocks {
            prompt_parts.push(block.as_str());
        }
        let steer_context = (!prompt_parts.is_empty()).then(|| prompt_parts.join("\n\n"));
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.revoke_background_request(None);
            harness.steer(
                thread_id,
                steer,
                session_id,
                steer_context.as_deref(),
                crate::harness::PromptAttachments {
                    images: &resolved_images,
                    documents: &resolved_documents,
                },
                &message.text,
            );
        }
        self.hurry_message(thread_id, client.caller == SendCaller::Person);
        let announced = Self::announce_queued(
            (!client.caller.awaits_outcome()).then_some(client.peer_id),
            thread_id,
            turn,
            &queued,
        );
        self.turns.push_pending_steer(PendingSteer {
            checking_queue: false,
            steer,
            caller: client.caller,
            peer_id: client.caller.awaits_outcome().then_some(client.peer_id),
            thread_id: thread_id.to_string(),
            turn,
            text: message.text.into_owned(),
            shares: attached.audits,
            pre_strip_shares,
            share_prompt: attached.prompt,
            share_images: saved_share_images,
            images: wire_images,
            documents: wire_documents,
            stopped: false,
            queued,
        });
        announced.into_outcome()
    }

    /// Whether a message sent now can wait behind the thread's turn: one of
    /// the person's works, they have not asked to stop it, and Lever is
    /// changing nothing of its session.
    pub(super) fn queueable_turn(&self, thread_id: &str) -> bool {
        self.turns.working_turn(thread_id).is_some_and(|active| {
            active.stop_asked.is_none()
                && match &active.dispatch {
                    TurnDispatch::HarnessStarted { waiting, .. } => {
                        waiting.as_ref().is_some_and(|prompt| prompt.stop_asked.is_none())
                    }
                    _ => true,
                }
        }) && !self.session_change_pending(thread_id)
    }

    /// Keeps a message to wait behind the thread's newest turn, and replies
    /// `queued`. It goes as its own turn once the turns before it end. Explicit
    /// shares are captured at send time and held in memory (never SQLite) under
    /// the queued item's ID so one-shot grants are consumed immediately and
    /// remain bound to what the person attached on send.
    pub(super) fn queue_message(
        &mut self,
        client: SendClient,
        prepared: Option<PrivateMessage<'_>>,
        input: PendingTurnInput<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let PendingTurnInput {
            request,
            catalog_folder,
            thread_id,
            meta,
            text,
            shares,
            pre_attached,
            wanted,
        } = input;
        if wanted.changes(meta) {
            return error_outcome(ErrorCode::Working, STEER_CHANGES_MESSAGE);
        }
        let attached = if let Some(pre) = pre_attached {
            Some(pre)
        } else if client.from_surface && !shares.is_empty() {
            if let Err(outcome) = self.validate_send_shares(shares, false) {
                return outcome;
            }
            if shares.iter().any(|s| share_kind_is_use(&s.kind) && s.scope == "once") {
                return error_outcome(
                    ErrorCode::Working,
                    "Wait for the current turn to finish before sharing use for the next turn, or allow use for this thread.",
                );
            }
            match self.prepare_attached_shares(thread_id, shares, &request.secrets) {
                Ok(super::shares::PreparedAttachedShares::Ready(attached)) => Some(attached),
                Ok(super::shares::PreparedAttachedShares::NeedsVisuals {
                    pre_attached,
                    visual_shares,
                }) => {
                    return self.start_send_visual_captures(
                        client,
                        request.clone(),
                        thread_id.to_string(),
                        pre_attached,
                        visual_shares,
                    );
                }
                Err(outcome) => return outcome,
            }
        } else {
            None
        };
        let prepared_images = if !request.images.is_empty() {
            match crate::attachments::prepare_send_images(&request.images) {
                Ok(prepared) => prepared,
                Err(err) => return error_outcome(ErrorCode::InvalidRequest, &err),
            }
        } else {
            Vec::new()
        };
        let prepared_documents = if !request.documents.is_empty() {
            match crate::attachments::prepare_send_documents(&request.documents) {
                Ok(prepared) => prepared,
                Err(err) => return error_outcome(ErrorCode::InvalidRequest, &err),
            }
        } else {
            Vec::new()
        };
        let message = match prepared.map_or_else(
            || {
                self.turns
                    .secrets()
                    .prepare_message(thread_id, &meta.mode, text, &request.secrets)
            },
            Ok,
        ) {
            Ok(message) => message,
            Err(outcome) => return outcome,
        };
        let turn = match self.recorded().latest_turn(thread_id) {
            Ok(Some((turn, _, _))) => turn,
            Ok(None) => 0,
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let wire_images: Vec<ImageAttachmentWire> = if !prepared_images.is_empty() {
            if let Some(dir) = self.recorded().attachments_dir(thread_id)
                && let Err(err) = crate::attachments::save_attachments(&dir, &prepared_images)
            {
                store_failed(log, &err);
                return error_outcome(ErrorCode::StorageError, &err);
            }
            prepared_images
                .iter()
                .map(crate::attachments::PreparedImage::to_wire)
                .collect()
        } else {
            request.pre_saved_images.clone()
        };
        let wire_documents: Vec<DocumentAttachmentWire> = if !prepared_documents.is_empty() {
            match self.recorded().attachments_dir(thread_id) {
                Some(dir) => match crate::attachments::save_document_attachments(&dir, &prepared_documents) {
                    Ok(wires) => wires,
                    Err(err) => {
                        if !prepared_images.is_empty() {
                            crate::attachments::remove_attachments(&dir, &wire_images);
                        }
                        store_failed(log, &err);
                        return error_outcome(ErrorCode::StorageError, &err);
                    }
                },
                None => prepared_documents.iter().map(|doc| doc.to_wire(None)).collect(),
            }
        } else {
            request.pre_saved_documents.clone()
        };
        let effects = self.queue(
            QueuedMessage {
                return_from: None,
                conversation: request.conversation.as_ref(),
                peer_id: Some(client.peer_id),
                catalog_folder,
                thread_id,
                turn,
                message,
                has_quotes: request.has_quotes,
                from_surface: client.from_surface,
                from_person: client.caller == SendCaller::Person,
                requires_caller: matches!(client.caller, SendCaller::Action { .. }),
                sent_by: request.sent_by,
                attached_shares: attached,
                images: wire_images,
                documents: wire_documents,
                delegate: request.resolved_delegate.clone(),
                mode: wanted.mode,
            },
            log,
        );
        effects.into_outcome()
    }

    pub(super) fn steer_one_subagent(
        &mut self,
        peer: u64,
        thread: &str,
        id: &str,
        run: u64,
        text: String,
    ) -> RequestOutcome {
        let Some((session, turn)) = self.subagent_target(thread, id, run, true) else {
            return error_outcome(
                ErrorCode::Refused,
                "This subagent can’t take a message in its current run.",
            );
        };
        let Some(steer) = self.turns.reserve_subagent_steer(id) else {
            return error_outcome(ErrorCode::Refused, "Wait for this subagent to take the last message.");
        };
        if !self
            .thread_harness_mut(thread)
            .is_some_and(|h| h.steer_subagent(&session, steer, &text))
        {
            return error_outcome(
                ErrorCode::Refused,
                "The harness couldn’t send this message to the subagent.",
            );
        }
        self.turns.push_subagent_steer(
            steer,
            SubagentSteer {
                peer,
                thread: thread.into(),
                turn,
                id: id.into(),
                text,
                deadline: Instant::now() + Duration::from_secs(10),
            },
        );
        RequestOutcome::default()
    }

    pub(super) fn subagent_steer_answered(
        &mut self,
        key: &HarnessKey,
        steer: u64,
        taken: Option<bool>,
        log: &mut Log,
    ) -> Option<Effects> {
        let thread = self.turns.subagent_steer_thread(steer)?;
        if key.thread_id() != Some(thread) {
            return Some(Effects::default());
        }
        let SubagentSteer {
            peer,
            thread,
            turn,
            id,
            text,
            ..
        } = self.turns.take_subagent_steer(steer)?;
        let mut effects = Effects::default();
        let outcome = match taken {
            Some(true) => {
                effects
                    .broadcasts
                    .extend(self.record().flush_subagent_text(&thread, turn, &id, None, log));
                let saved = self
                    .record()
                    .subagent_text(&thread, turn, &id, ("person", &text, true), log);
                if let Some(message) = saved {
                    effects.broadcasts.push(message);
                    effects
                        .broadcasts
                        .extend(self.record().flush_subagent_text(&thread, turn, &id, None, log));
                    RequestOutcome {
                        reply: Some(ok_reply()),
                        ..Default::default()
                    }
                } else {
                    error_outcome(
                        ErrorCode::StorageError,
                        "The subagent took the message, but Lever couldn’t save it.",
                    )
                }
            }
            Some(false) => error_outcome(ErrorCode::Refused, "The subagent didn’t take the message."),
            None => subagent_steer_uncertain(),
        };
        effects.push_outcome(Some(peer), outcome);
        Some(effects)
    }

    pub(super) fn unconfirmed_subagent_steers(&mut self, due: impl Fn(&SubagentSteer) -> bool) -> Effects {
        let mut effects = Effects::default();
        for pending in self.turns.take_unconfirmed_subagent_steers(due) {
            effects.push_outcome(Some(pending.peer), subagent_steer_uncertain());
        }
        effects
    }

    pub(super) fn next_steer_check(&self) -> Option<Duration> {
        let now = Instant::now();
        self.turns
            .pending_steers()
            .filter_map(|pending| {
                let remaining = pending.deadline()?.saturating_duration_since(now);
                if pending.checking_queue {
                    let Some(delivery) = self.turns.delivery(&pending.queued.id) else {
                        return Some(Duration::ZERO);
                    };
                    return Some(delivery.check.wait(self).unwrap_or(remaining).min(remaining));
                }
                Some(remaining)
            })
            .chain(
                self.turns
                    .subagent_steer_deadlines()
                    .map(|deadline| deadline.saturating_duration_since(now)),
            )
            .min()
    }

    pub(super) fn advance_steers(&mut self, now: Instant, log: &mut Log) -> Effects {
        let mut effects = self.unconfirmed_subagent_steers(|s| s.deadline <= now);
        for pending in self.turns.take_due_steers(now) {
            if pending.deadline().is_some_and(|deadline| deadline <= now) {
                effects.extend(self.stop_action_steer(pending, log));
            } else {
                effects.extend(self.check_steer_fallback(pending, log));
            }
        }
        effects
    }

    fn stop_action_steer(&mut self, mut pending: PendingSteer, log: &mut Log) -> Effects {
        let uncertain = !pending.checking_queue;
        pending.stopped = true;
        self.finish_untaken(pending, uncertain, log)
    }

    pub(super) fn stop_action_steers(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut effects = Effects::default();
        for pending in self.turns.take_pending_steers() {
            if matches!(pending.caller, SendCaller::Action { .. }) {
                effects.extend(self.stop_action_steer(pending, log));
            } else {
                self.turns.push_pending_steer(pending);
            }
        }
        self.reply_later_all(effects.replies);
        effects.broadcasts
    }

    fn discard_delivery(&mut self, id: &str) {
        if let Some(mut delivery) = self.turns.take_delivery(id) {
            delivery.check.cancel(self);
        }
    }

    fn check_steer_fallback(&mut self, mut pending: PendingSteer, log: &mut Log) -> Effects {
        let id = &pending.queued.id;
        if !pending.stopped
            && pending.peer_id.is_some()
            && let Some(mut delivery) = self.turns.take_delivery(id)
        {
            if let Ok(Some(meta)) = self.recorded().meta(&pending.thread_id)
                && meta.current_turn == Some(pending.turn)
                && delivery.permit.accepts_queue(self, &meta, &pending.queued)
            {
                match delivery.check.poll(self, &mut delivery.permit) {
                    std::task::Poll::Pending => {
                        self.turns.keep_delivery(id.clone(), delivery);
                        pending.checking_queue = true;
                        self.turns.push_pending_steer(pending);
                        return Effects::default();
                    }
                    std::task::Poll::Ready(Ok(())) => {
                        if !delivery.permit.bind_queue(self) {
                            pending.stopped = true;
                            return self.finish_untaken(pending, false, log);
                        }
                        delivery.check = Default::default();
                        self.turns.keep_delivery(id.clone(), delivery);
                        return self.finish_untaken(pending, false, log);
                    }
                    std::task::Poll::Ready(Err(_)) => {}
                }
            } else {
                delivery.check.cancel(self);
            }
        }
        pending.stopped = true;
        self.finish_untaken(pending, false, log)
    }

    pub(super) fn steer_uncertain(&mut self, steer: u64, log: &mut Log) -> Effects {
        let Some(pending) = self.turns.take_pending_steer(steer) else {
            return Effects::default();
        };
        self.finish_untaken(pending, true, log)
    }

    fn finish_untaken(&mut self, pending: PendingSteer, uncertain: bool, log: &mut Log) -> Effects {
        let PendingSteer {
            caller,
            peer_id,
            thread_id,
            turn,
            stopped,
            pre_strip_shares,
            share_prompt,
            share_images,
            mut queued,
            ..
        } = pending;
        let action = caller.awaits_outcome();
        let strict = matches!(caller, SendCaller::Action { steer_only: true, .. });
        let to = if uncertain {
            QueuedState::Uncertain
        } else if stopped || strict {
            QueuedState::Dropped
        } else {
            QueuedState::Queued
        };
        // Drop cached capture sessions so the active turn never gets a false "unchanged" against queued FreshBaseline frames.
        if !share_images.is_empty() {
            self.drop_thread_capture_sessions(&thread_id);
        }
        let permit = self
            .turns
            .delivery(&queued.id)
            .filter(|delivery| delivery.permit.can_report(self))
            .map(|delivery| delivery.permit.clone());
        if to != QueuedState::Queued {
            self.discard_delivery(&queued.id);
        }
        if let Err(err) = self.record().settle_steer(&thread_id, &queued, &to) {
            self.secret_files().settle_steer(&queued.id, false);
            self.discard_delivery(&queued.id);
            self.record().could_not_save(&thread_id, &err, log);
            queued.state = QueuedState::Uncertain;
            let mut effects = Self::announce_queued(None, &thread_id, turn, &queued);
            effects.replies.extend(peer_id.map(|peer_id| PeerReply {
                peer_id,
                message: super::wire::mcp_result(false, "Could not record the steering result.".into(), None),
                subscribe: None,
            }));
            return effects;
        }
        let is_archived = self.recorded().archived(&thread_id).unwrap_or(true);
        self.secret_files()
            .settle_steer(&queued.id, to == QueuedState::Queued && !is_archived);
        if to == QueuedState::Queued
            && !is_archived
            && (share_prompt.is_some() || !share_images.is_empty() || !pre_strip_shares.is_empty())
        {
            self.turns.shares_mut().keep_queued_share(
                queued.id.clone(),
                AttachedSharePayload {
                    thread_id: thread_id.clone(),
                    prompt: share_prompt,
                    images: share_images,
                    audits: pre_strip_shares,
                    pending_alias: None,
                },
            );
        }
        queued.state = to;
        if queued.state == QueuedState::Queued {
            self.want_queued(&thread_id, false);
        }
        let mut effects = Self::announce_queued(peer_id, &thread_id, turn, &queued);
        if action {
            for reply in &mut effects.replies {
                reply.subscribe = None;
                reply.message = if queued.state == QueuedState::Dropped {
                    super::wire::mcp_result(
                        false,
                        "The active turn did not take the message. It was not queued.".into(),
                        None,
                    )
                } else {
                    permit.as_ref().map_or_else(
                        || super::wire::thread_failure(&reply.message),
                        |permit| permit.receipt(&reply.message),
                    )
                };
            }
        }
        if queued.state == QueuedState::Queued && !is_archived {
            effects
                .broadcasts
                .extend(self.message_accepted(&thread_id, caller, log));
        }
        effects
    }

    pub(super) fn settle_unanswered_steers(&mut self, tid: &str, log: &mut Log) -> Effects {
        self.turns.forget_notices(tid);
        let mut untaken = self.unconfirmed_subagent_steers(|s| s.thread == tid);
        self.secret_files().unanswered_inputs(tid);
        let mut remaining_steers = Vec::new();
        for mut pending in self.turns.take_pending_steers() {
            if pending.thread_id == tid {
                let uncertain = !pending.checking_queue && pending.queued.state == QueuedState::Confirming;
                if matches!(pending.caller, SendCaller::Action { .. }) {
                    pending.stopped = true;
                }
                let effects = self.finish_untaken(pending, uncertain, log);
                untaken.replies.extend(effects.replies);
                untaken.broadcasts.extend(effects.broadcasts);
            } else {
                remaining_steers.push(pending);
            }
        }
        self.turns.keep_pending_steers(remaining_steers);
        untaken
    }

    /// Keeps a message behind `turn`, tells who watches the thread, and
    /// answers `peer_id` with `queued`.
    pub(super) fn queue(&mut self, msg: QueuedMessage<'_>, log: &mut Log) -> Effects {
        let QueuedMessage {
            return_from,
            conversation,
            peer_id,
            catalog_folder,
            thread_id,
            turn,
            mut message,
            has_quotes,
            from_surface,
            from_person,
            requires_caller,
            sent_by,
            attached_shares,
            images,
            documents,
            delegate,
            mode,
        } = msg;
        let had_shares = attached_shares
            .as_ref()
            .is_some_and(|a| a.prompt.is_some() || !a.images.is_empty() || !a.audits.is_empty());
        // Drop cached capture sessions so the active turn never gets a false "unchanged" against queued FreshBaseline frames.
        if attached_shares.as_ref().is_some_and(|a| !a.images.is_empty()) {
            self.drop_thread_capture_sessions(thread_id);
        }
        let images_json = (!images.is_empty())
            .then(|| serde_json::to_string(&images).ok())
            .flatten();
        let documents_json = (!documents.is_empty())
            .then(|| serde_json::to_string(&documents).ok())
            .flatten();
        let delegate_json = delegate.as_ref().and_then(|target| serde_json::to_string(target).ok());
        let queued = match self.record().queued(crate::store::NewQueuedTurn {
            return_from,
            conversation,
            thread_id,
            catalog_folder,
            turn_number: turn,
            text: &message.text,
            has_quotes,
            from_surface,
            from_person,
            requires_caller,
            sent_by,
            had_shares,
            images: images_json.as_deref(),
            documents: documents_json.as_deref(),
            delegate: delegate_json.as_deref(),
            mode,
            state: QueuedState::Queued,
            now: unix_now(),
        }) {
            Ok(queued) => queued,
            Err(err) => {
                if let Some(dir) = self.recorded().attachments_dir(thread_id) {
                    if !images.is_empty() {
                        crate::attachments::remove_attachments(&dir, &images);
                    }
                    if !documents.is_empty() {
                        crate::attachments::remove_document_attachments(&dir, &documents);
                    }
                }
                store_failed(log, &err);
                return Effects {
                    broadcasts: Vec::new(),
                    replies: peer_id
                        .map(|peer_id| PeerReply {
                            peer_id,
                            message: error_reply(ErrorCode::StorageError, &err),
                            subscribe: None,
                        })
                        .into_iter()
                        .collect(),
                };
            }
        };
        self.secret_files().accept_message(&mut message, 0, Some(&queued.id));
        if let Some(attached) = attached_shares
            && (attached.prompt.is_some() || !attached.images.is_empty() || !attached.audits.is_empty())
        {
            self.turns.shares_mut().keep_queued_share(queued.id.clone(), attached);
        }
        if from_person && let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.revoke_background_request(None);
        }
        self.want_queued(thread_id, from_person);
        Self::announce_queued(peer_id, thread_id, turn, &queued)
    }

    fn want_queued(&mut self, thread_id: &str, person_goes_on: bool) {
        if !self.turns.has_working_turn(thread_id) && (person_goes_on || !self.recorded().waits_for_retry(thread_id)) {
            self.turns.want_drain(thread_id.to_string());
        }
    }

    /// Tells who watches a thread of a message that now waits behind `turn` or
    /// for its harness, or was dropped there, and answers `peer_id` with
    /// `queued`.
    fn announce_queued(peer_id: Option<u64>, thread_id: &str, turn: u64, queued: &QueuedRecord) -> Effects {
        Effects {
            broadcasts: vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: queued_event(thread_id, turn, queued),
            }],
            replies: peer_id
                .map(|peer_id| PeerReply {
                    peer_id,
                    message: if queued.state == QueuedState::Uncertain {
                        error_reply(ErrorCode::HarnessError, "The harness may have received the message. Lever won't resend it. Check the thread before sending again.")
                    } else {
                        WireReply::Queued {
                            thread: thread_id.to_string(),
                            turn,
                            queued: queued.id.clone(),
                            state: queued.state.clone(),
                        }.into()
                    },
                    subscribe: queued.from_person.then(|| thread_id.to_string()),
                })
                .into_iter()
                .collect(),
        }
    }

    /// Drops what waits behind a thread's turn, or all it has waiting, and
    /// tells who watches the thread.
    pub(super) fn drop_queued(&mut self, thread_id: &str) -> Result<Vec<Broadcast>, String> {
        self.turns.drain_done(thread_id);
        let dropped = self.record().queued_dropped(thread_id, None)?;
        Ok(self.announce_dropped(thread_id, dropped))
    }

    pub(super) fn announce_dropped(&mut self, thread_id: &str, dropped: Vec<(u64, QueuedRecord)>) -> Vec<Broadcast> {
        let mut dropped_images = false;
        let broadcasts = dropped
            .into_iter()
            .map(|(turn, q)| {
                self.discard_delivery(&q.id);
                self.secret_files().discard_queued(&q.id);
                if self
                    .turns
                    .shares_mut()
                    .take_queued_share(&q.id)
                    .is_some_and(|share| !share.images.is_empty())
                {
                    dropped_images = true;
                }
                Broadcast {
                    thread_id: thread_id.to_string(),
                    message: queued_event(thread_id, turn, &q),
                }
            })
            .collect();
        if dropped_images {
            self.drop_thread_capture_sessions(thread_id);
        }
        broadcasts
    }

    /// `unqueue`: the person takes back a message that waits.
    pub(super) fn handle_unqueue(&mut self, thread_id: &str, id: &str, log: &mut Log) -> RequestOutcome {
        let waiting = match self.recorded().queued(thread_id) {
            Ok(waiting) => waiting,
            Err(err) => return error_outcome(ErrorCode::StorageError, &err),
        };
        let Some((turn, mut queued)) = waiting.into_iter().find(|(_, q)| q.id == id) else {
            return match self.recorded().meta(thread_id) {
                Ok(None) => error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
                Err(err) => error_outcome(ErrorCode::StorageError, &err),
                Ok(Some(_)) => error_outcome(ErrorCode::NoQueued, "That message no longer waits."),
            };
        };
        match self.record().queued_taken_back(thread_id, id) {
            Ok(true) => {}
            Ok(false) => return error_outcome(ErrorCode::NoQueued, "That message no longer waits."),
            Err(err) => {
                store_failed(log, &err);
                return error_outcome(ErrorCode::StorageError, &err);
            }
        }
        self.discard_delivery(id);
        self.secret_files().discard_queued(id);
        if (!queued.images.is_empty() || !queued.documents.is_empty())
            && let Some(dir) = self.recorded().attachments_dir(thread_id)
        {
            if !queued.images.is_empty() {
                crate::attachments::remove_attachments(&dir, &queued.images);
            }
            if !queued.documents.is_empty() {
                crate::attachments::remove_document_attachments(&dir, &queued.documents);
            }
        }
        if self
            .turns
            .shares_mut()
            .take_queued_share(id)
            .is_some_and(|share| !share.images.is_empty())
        {
            self.drop_thread_capture_sessions(thread_id);
        }
        queued.state = QueuedState::Removed;
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: queued_event(thread_id, turn, &queued),
            }],
        }
    }

    /// The harness answered a message steered into a turn. One it took is
    /// kept with its turn, at the place in the answer it came to, and told
    /// to who watches the thread; one it did not take is queued behind it.
    pub(super) fn steer_answered(
        &mut self,
        steer: u64,
        taken: Result<(), String>,
        now: Instant,
        log: &mut Log,
    ) -> Effects {
        let Some(pending) = self.turns.take_pending_steer(steer) else {
            return Effects::default();
        };
        if pending.deadline().is_some_and(|deadline| deadline <= now) {
            return self.stop_action_steer(pending, log);
        }
        if taken.is_err() {
            if matches!(pending.caller, SendCaller::Action { steer_only: false, .. }) {
                return self.check_steer_fallback(pending, log);
            }
            return self.finish_untaken(pending, false, log);
        }
        self.secret_files().delivered(&pending.queued.id, pending.turn);
        let mut delivery = self.turns.take_delivery(&pending.queued.id);
        if let Some(delivery) = delivery.as_mut() {
            delivery.check.cancel(self);
        }
        let thread_id = pending.thread_id;
        let acceptance = if pending.stopped {
            SteerAcceptance::Stopped
        } else {
            self.recorded().steer_acceptance(&thread_id, pending.turn, log)
        };
        let shares_json = (!pending.shares.is_empty())
            .then(|| serde_json::to_string(&pending.shares).ok())
            .flatten();
        let images_json = (!pending.images.is_empty())
            .then(|| serde_json::to_string(&pending.images).ok())
            .flatten();
        let documents_json = (!pending.documents.is_empty())
            .then(|| serde_json::to_string(&pending.documents).ok())
            .flatten();
        let now = super::unix_now();
        let seq = match self.record().steer_taken(
            &pending.queued.id,
            crate::store::NewSteer {
                thread_id: &thread_id,
                turn_number: pending.turn,
                text: &pending.text,
                shares: shares_json.as_deref(),
                images: images_json.as_deref(),
                documents: documents_json.as_deref(),
                now,
            },
            acceptance,
        ) {
            Ok(seq) => Some(seq),
            Err(err) => {
                self.record().could_not_save(&thread_id, &err, log);
                self.record().queued_forgotten(&pending.queued.id, log);
                None
            }
        };
        let event = WireEvent::Steered {
            thread: thread_id.clone(),
            turn: pending.turn,
            queued: Some(pending.queued.id),
            steer: SteerWire {
                text: pending.text,
                at: None,
                seq,
                created_at: Some(now),
                shares: pending.shares,
                images: pending.images,
                documents: pending.documents,
                sender: pending.queued.sender,
            },
        }
        .into();
        let mut broadcasts = vec![Broadcast {
            thread_id: thread_id.clone(),
            message: event,
        }];
        if acceptance == SteerAcceptance::Immediate {
            broadcasts.extend(self.message_accepted(&thread_id, pending.caller, log));
        }
        Effects {
            broadcasts,
            replies: pending
                .peer_id
                .map(|peer_id| PeerReply {
                    peer_id,
                    message: delivery
                        .filter(|delivery| delivery.permit.can_report(self))
                        .map_or_else(super::wire::unfinished, |delivery| {
                            delivery.permit.steered(pending.turn)
                        }),
                    subscribe: None,
                })
                .into_iter()
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::catalog::CatalogState;
    use crate::harness::HarnessCommand;
    use crowbar_protocol::lever::CommandKind;

    #[test]
    fn controls_wait_for_their_own_turn_and_skills_can_still_steer() {
        let mut catalog = CatalogState::default();
        let commands = [
            ("plan", CommandKind::Planning),
            ("compact", CommandKind::Compact),
            ("check", CommandKind::Skill),
            ("explain", CommandKind::Slash),
        ]
        .map(|(name, kind)| HarnessCommand {
            kind,
            name: name.into(),
            ..Default::default()
        });
        catalog.note_thread_commands("first", commands.to_vec());
        assert!(catalog.is_thread_control("first", "/plan on"));
        assert!(catalog.is_thread_control("first", "/compact"));
        for input in ["/COMPACT", "/compact focus", "/compact\nmore"] {
            assert!(!catalog.is_thread_control("first", input));
        }
        assert!(!catalog.is_thread_control("second", "/compact"));
        assert!(!catalog.is_thread_control("first", "/explain"));
        assert!(!catalog.is_thread_control("first", "$check"));
        assert!(!catalog.is_thread_control("second", "/plan on"));
        catalog.note_thread_commands(
            "second",
            vec![HarnessCommand {
                name: "compact".into(),
                ..Default::default()
            }],
        );
        assert!(catalog.is_thread_control("second", "/compact keep decisions"));
        for input in ["/compactly", "/COMPACT", "/compact\nmore"] {
            assert!(!catalog.is_thread_control("second", input));
        }
    }
}

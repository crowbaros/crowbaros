//! Active-turn steering and queued-message drain (ADR 0037).

use super::Service;
use super::shares::AttachedSharePayload;
use super::turns::{PendingSteer, TurnDispatch, Wanted};
use super::wire::{
    Broadcast, Effects, PeerReply, ReplyFrame, RequestOutcome, STEER_CHANGES_MESSAGE, error_outcome, error_reply,
    ok_reply, queued_event, store_failed, to_wire, unix_now,
};
use crate::log::{Event, Log};
use crate::store::{QueuedRecord, ThreadMeta};
use crowbar_protocol::lever::{Event as WireEvent, Reply as WireReply, SendShare, SteerWire};
use serde_json::{Value, json};

pub(super) struct PendingTurnInput<'a> {
    pub(super) value: &'a Value,
    pub(super) thread_id: &'a str,
    pub(super) meta: &'a ThreadMeta,
    pub(super) text: &'a str,
    pub(super) shares: &'a [SendShare],
    pub(super) pre_attached: Option<AttachedSharePayload>,
    pub(super) wanted: Wanted<'a>,
}

pub(super) struct QueuedMessage<'a> {
    pub(super) peer_id: Option<u64>,
    pub(super) thread_id: &'a str,
    pub(super) turn: u64,
    pub(super) text: &'a str,
    pub(super) from_surface: bool,
    pub(super) attached_shares: Option<AttachedSharePayload>,
}

impl Service {
    /// The person's turn a message sent now could be steered into, with its
    /// session: one whose prompt the harness is working on, that the person
    /// has not asked to stop, on a session Lever is changing nothing of.
    pub(super) fn steerable_turn(&self, thread_id: &str) -> Option<(u64, String)> {
        let active = self.turns.working_turns.get(thread_id)?;
        if active.stop_asked.is_some() || self.session_change_pending(thread_id) {
            return None;
        }
        match &active.dispatch {
            TurnDispatch::PromptInFlight { session_id } => Some((active.turn, session_id.clone())),
            _ => None,
        }
    }

    /// Steers a message into a thread's turn under way, when its harness can
    /// take one. The reply waits on the harness's answer: `steered`, or
    /// `not-steered` with why.
    pub(super) fn steer_into_turn(
        &mut self,
        peer_id: u64,
        is_person: bool,
        turn: u64,
        session_id: &str,
        input: PendingTurnInput<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        // Queue if the harness cannot steer or a subagent request is waiting (all harnesses, ADR 0037).
        if !self
            .thread_harness(input.thread_id)
            .is_some_and(|h| h.can_steer(session_id))
            || self.turns.has_waiting_subagent_request(input.thread_id)
        {
            return self.queue_message(peer_id, is_person, input, log);
        }
        let PendingTurnInput {
            value,
            thread_id,
            meta,
            text,
            shares,
            pre_attached,
            wanted,
        } = input;
        if wanted.changes(meta) {
            return error_outcome("working", STEER_CHANGES_MESSAGE);
        }
        let mut attached = if let Some(pre) = pre_attached {
            pre
        } else if !is_person && !shares.is_empty() {
            if let Err(outcome) = self.validate_send_shares(shares, false) {
                return outcome;
            }
            match self.prepare_attached_shares(thread_id, shares, log) {
                Ok(super::shares::PreparedAttachedShares::Ready(attached)) => attached,
                Ok(super::shares::PreparedAttachedShares::NeedsVisuals {
                    pre_attached,
                    visual_shares,
                }) => {
                    return self.start_send_visual_captures(
                        super::ops::SendOrigin {
                            peer_id,
                            is_person,
                            from_queue: false,
                        },
                        value.clone(),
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
        // Send a fresh baseline and invalidate cached context on overlapping steers (e.g. OpenCode out-of-order RPCs).
        let overlapped = self.turns.has_pending_context_steer(thread_id, session_id);
        let delta_base = (!overlapped).then_some(session_id);
        let ambient = self.ambient_desktop_context(is_person, thread_id, delta_base);
        let combined_prompt = match (&ambient.prompt, &attached.prompt) {
            (Some(a), Some(s)) => Some(format!("{a}\n\n{s}")),
            (Some(a), None) => Some(a.clone()),
            (None, Some(s)) => Some(s.clone()),
            (None, None) => None,
        };
        // Persist steering reservation before RPC so store errors never dispatch; drain recomputes ambient context via from_surface.
        let has_explicit_shares =
            attached.prompt.is_some() || !attached.images.is_empty() || !attached.audits.is_empty();
        let queued = match self.store.insert_queued(crate::store::NewQueuedTurn {
            thread_id,
            turn_number: turn,
            text,
            context: None,
            from_surface: !is_person,
            had_shares: has_explicit_shares,
            state: "steering",
            now: unix_now(),
        }) {
            Ok(queued) => queued,
            Err(err) => {
                store_failed(log, &err);
                return error_outcome("storage-error", &err);
            }
        };
        let steer = self.turns.next_steer;
        self.turns.next_steer += 1;
        let pre_strip_shares = attached.audits.clone();
        let saved_share_images = attached.images.clone();
        let (resolved_images, image_fallback_blocks) =
            self.resolve_share_images(thread_id, attached.images, &mut attached.audits);
        let mut prompt_parts: Vec<&str> = Vec::new();
        if let Some(p) = combined_prompt.as_deref() {
            prompt_parts.push(p);
        }
        for block in &image_fallback_blocks {
            prompt_parts.push(block.as_str());
        }
        let steer_context = (!prompt_parts.is_empty()).then(|| prompt_parts.join("\n\n"));
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.steer(
                thread_id,
                steer,
                session_id,
                steer_context.as_deref(),
                &resolved_images,
                text,
            );
        }
        let had_context = ambient.prompt.is_some();
        let ambient_snapshot = if overlapped && had_context {
            self.turns.mark_overlapping_steers_ambiguous(thread_id, session_id);
            None
        } else {
            ambient.snapshot
        };
        self.turns.pending_steers.push(PendingSteer {
            steer,
            peer_id: Some(peer_id),
            thread_id: thread_id.to_string(),
            session_id: session_id.to_string(),
            turn,
            text: text.to_string(),
            context: ambient.record,
            shares: attached.audits,
            pre_strip_shares,
            share_prompt: attached.prompt,
            share_images: saved_share_images,
            ambient_snapshot,
            had_context,
            stopped: false,
            queued,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Whether a thread has messages that wait behind a turn.
    pub(super) fn has_queued(&self, thread_id: &str) -> bool {
        self.store.queued_of(thread_id, false).is_ok_and(|q| !q.is_empty())
    }

    /// Whether a message sent now can wait behind the thread's turn: one of
    /// the person's works, they have not asked to stop it, and Lever is
    /// changing nothing of its session.
    pub(super) fn queueable_turn(&self, thread_id: &str) -> bool {
        self.turns.working_turns.get(thread_id).is_some_and(|active| {
            active.stop_asked.is_none() && !matches!(active.dispatch, TurnDispatch::HarnessStarted { .. })
        }) && !self.session_change_pending(thread_id)
    }

    /// Keeps a message to wait behind the thread's newest turn, and replies
    /// `queued`. It goes as its own turn once the turns before it end. Explicit
    /// shares are captured at send time and held in memory (never SQLite) under
    /// the queued item's ID so one-shot grants are consumed immediately and
    /// remain bound to what the person attached on send (ADR 0044).
    pub(super) fn queue_message(
        &mut self,
        peer_id: u64,
        is_person: bool,
        input: PendingTurnInput<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let PendingTurnInput {
            value,
            thread_id,
            meta,
            text,
            shares,
            pre_attached,
            wanted,
        } = input;
        if wanted.changes(meta) {
            return error_outcome("working", STEER_CHANGES_MESSAGE);
        }
        let attached = if let Some(pre) = pre_attached {
            Some(pre)
        } else if !is_person && !shares.is_empty() {
            if let Err(outcome) = self.validate_send_shares(shares, false) {
                return outcome;
            }
            if shares
                .iter()
                .any(|s| matches!(s.kind.as_str(), "use_window" | "use_display") && s.scope == "once")
            {
                return error_outcome(
                    "working",
                    "Wait for the current turn to finish before sharing use for the next turn, or allow use for this thread.",
                );
            }
            match self.prepare_attached_shares(thread_id, shares, log) {
                Ok(super::shares::PreparedAttachedShares::Ready(attached)) => Some(attached),
                Ok(super::shares::PreparedAttachedShares::NeedsVisuals {
                    pre_attached,
                    visual_shares,
                }) => {
                    return self.start_send_visual_captures(
                        super::ops::SendOrigin {
                            peer_id,
                            is_person,
                            from_queue: false,
                        },
                        value.clone(),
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
        let turn = match self.store.latest_turn(thread_id) {
            Ok(Some((turn, _, _))) => turn,
            Ok(None) => 0,
            Err(err) => return error_outcome("storage-error", &err),
        };
        let effects = self.queue(
            QueuedMessage {
                peer_id: Some(peer_id),
                thread_id,
                turn,
                text,
                from_surface: !is_person,
                attached_shares: attached,
            },
            log,
        );
        let mut replies = effects.replies.into_iter();
        let reply = replies.next();
        RequestOutcome {
            reply: reply.as_ref().map(|r| r.message.clone()),
            subscribe: reply.and_then(|r| r.subscribe),
            broadcasts: effects.broadcasts,
        }
    }

    /// A message the harness did not take into its turn, or had yet to say
    /// it took when it ended, waits behind that turn. Its turn stopped, it is
    /// dropped.
    pub(super) fn queue_untaken(&mut self, pending: PendingSteer, log: &mut Log) -> Effects {
        let PendingSteer {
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
        let to = if stopped { "dropped" } else { "queued" };
        // Drop cached capture sessions so the active turn never gets a false "unchanged" against queued FreshBaseline frames.
        if !share_images.is_empty() {
            self.drop_thread_capture_sessions(&thread_id);
        }
        if let Err(err) = self.store.set_queued_state(&thread_id, &queued.id, "steering", to) {
            store_failed(log, &err);
            return Effects {
                broadcasts: Vec::new(),
                replies: peer_id
                    .map(|peer_id| PeerReply {
                        peer_id,
                        message: error_reply("storage-error", &err),
                        subscribe: None,
                    })
                    .into_iter()
                    .collect(),
            };
        }
        let is_archived = self.store.is_thread_archived(&thread_id).unwrap_or(true);
        if !stopped
            && !is_archived
            && (share_prompt.is_some() || !share_images.is_empty() || !pre_strip_shares.is_empty())
        {
            self.turns.queued_shares.insert(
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
        queued.state = to.to_string();
        self.announce_queued(peer_id, &thread_id, turn, &queued)
    }

    /// Keeps a message behind `turn`, tells who watches the thread, and
    /// answers `peer_id` with `queued`.
    pub(super) fn queue(&mut self, msg: QueuedMessage<'_>, log: &mut Log) -> Effects {
        let QueuedMessage {
            peer_id,
            thread_id,
            turn,
            text,
            from_surface,
            attached_shares,
        } = msg;
        let had_shares = attached_shares
            .as_ref()
            .is_some_and(|a| a.prompt.is_some() || !a.images.is_empty() || !a.audits.is_empty());
        // Drop cached capture sessions so the active turn never gets a false "unchanged" against queued FreshBaseline frames.
        if attached_shares.as_ref().is_some_and(|a| !a.images.is_empty()) {
            self.drop_thread_capture_sessions(thread_id);
        }
        let queued = match self.store.insert_queued(crate::store::NewQueuedTurn {
            thread_id,
            turn_number: turn,
            text,
            context: None,
            from_surface,
            had_shares,
            state: "queued",
            now: unix_now(),
        }) {
            Ok(queued) => queued,
            Err(err) => {
                store_failed(log, &err);
                return Effects {
                    broadcasts: Vec::new(),
                    replies: peer_id
                        .map(|peer_id| PeerReply {
                            peer_id,
                            message: error_reply("storage-error", &err),
                            subscribe: None,
                        })
                        .into_iter()
                        .collect(),
                };
            }
        };
        if let Some(attached) = attached_shares
            && (attached.prompt.is_some() || !attached.images.is_empty() || !attached.audits.is_empty())
        {
            self.turns.queued_shares.insert(queued.id.clone(), attached);
        }
        self.announce_queued(peer_id, thread_id, turn, &queued)
    }

    /// Tells who watches a thread of a message that now waits behind `turn`,
    /// or was dropped there, and answers `peer_id` with `queued`.
    fn announce_queued(&mut self, peer_id: Option<u64>, thread_id: &str, turn: u64, queued: &QueuedRecord) -> Effects {
        if queued.state == "queued" && !self.turns.working_turns.contains_key(thread_id) {
            self.turns.drain_wanted.insert(thread_id.to_string());
        }
        Effects {
            broadcasts: vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: queued_event(thread_id, turn, queued),
            }],
            replies: peer_id
                .map(|peer_id| PeerReply {
                    peer_id,
                    message: WireReply::Queued {
                        thread: thread_id.to_string(),
                        turn,
                        queued: queued.id.clone(),
                    }
                    .into(),
                    subscribe: Some(thread_id.to_string()),
                })
                .into_iter()
                .collect(),
        }
    }

    /// Drops what waits behind a thread's turn, or all it has waiting, and
    /// tells who watches the thread.
    pub(super) fn drop_queued(&mut self, thread_id: &str, turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        self.turns.drain_wanted.remove(thread_id);
        let mut dropped_images = false;
        let broadcasts = match self.store.drop_queued(thread_id, turn) {
            Ok(dropped) => dropped
                .into_iter()
                .map(|(turn, q)| {
                    if self
                        .turns
                        .queued_shares
                        .remove(&q.id)
                        .is_some_and(|share| !share.images.is_empty())
                    {
                        dropped_images = true;
                    }
                    Broadcast {
                        thread_id: thread_id.to_string(),
                        message: queued_event(thread_id, turn, &q),
                    }
                })
                .collect(),
            Err(err) => {
                store_failed(log, &err);
                Vec::new()
            }
        };
        if dropped_images {
            self.drop_thread_capture_sessions(thread_id);
        }
        broadcasts
    }

    /// `unqueue`: the person takes back a message that waits.
    pub(super) fn handle_unqueue(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let (Some(thread_id), Some(id)) = (
            value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()),
            value.get("queued").and_then(Value::as_str).filter(|s| !s.is_empty()),
        ) else {
            return error_outcome("invalid-request", "Expected non-empty string thread and queued fields.");
        };
        let waiting = match self.store.queued_of(thread_id, false) {
            Ok(waiting) => waiting,
            Err(err) => return error_outcome("storage-error", &err),
        };
        let Some((turn, mut queued)) = waiting.into_iter().find(|(_, q)| q.id == id) else {
            return match self.store.thread_meta(thread_id) {
                Ok(None) => error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
                Err(err) => error_outcome("storage-error", &err),
                Ok(Some(_)) => error_outcome("no-queued", "That message no longer waits."),
            };
        };
        match self.store.remove_queued(thread_id, id) {
            Ok(true) => {}
            Ok(false) => return error_outcome("no-queued", "That message no longer waits."),
            Err(err) => {
                store_failed(log, &err);
                return error_outcome("storage-error", &err);
            }
        }
        if self
            .turns
            .queued_shares
            .remove(id)
            .is_some_and(|share| !share.images.is_empty())
        {
            self.drop_thread_capture_sessions(thread_id);
        }
        queued.state = "removed".to_string();
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: queued_event(thread_id, turn, &queued),
            }],
        }
    }

    /// Sends the next message that waits on each thread that may go on, as
    /// its own turn: one whose turn ended done or failed, or to which the
    /// person sent another message, once nothing of the thread holds it. One
    /// Lever cannot begin now is tried again at the next pass.
    pub(super) fn drain_queues(&mut self, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let wanted: Vec<String> = self.turns.drain_wanted.iter().cloned().collect();
        for thread_id in wanted {
            if self.turns.working_turns.contains_key(&thread_id) {
                self.turns.drain_wanted.remove(&thread_id);
                continue;
            }
            // Stop draining archived threads so we never respawn their ended harness.
            if self.store.is_thread_archived(&thread_id).unwrap_or(false) {
                self.turns.drain_wanted.remove(&thread_id);
                continue;
            }
            if self.session_change_pending(&thread_id)
                || self.turns.has_pending_steer(&thread_id)
                || self.turns.has_waiting_subagent_request(&thread_id)
            {
                continue;
            }
            let next = match self.store.queued_of(&thread_id, false) {
                Ok(waiting) => waiting.into_iter().next(),
                Err(err) => {
                    store_failed(log, &err);
                    continue;
                }
            };
            let Some((behind, queued)) = next else {
                self.turns.drain_wanted.remove(&thread_id);
                continue;
            };
            // Mark "going" before sending so a later store failure cannot replay the message.
            match self.store.set_queued_state(&thread_id, &queued.id, "queued", "going") {
                Ok(true) => {}
                Ok(false) => continue,
                Err(err) => {
                    store_failed(log, &err);
                    continue;
                }
            }
            let is_person = !(queued.from_surface || queued.context.is_some());
            let queued_share = self.turns.queued_shares.remove(&queued.id);
            let effective_share = match queued_share.clone() {
                Some(share) => Some(share),
                None if queued.had_shares => Some(AttachedSharePayload {
                    thread_id: thread_id.clone(),
                    prompt: Some(
                        "[Note: the share attached when this message was queued was cleared when Lever restarted and was not delivered. Ask the person or use a share tool if you still need it.]"
                            .to_string(),
                    ),
                    images: Vec::new(),
                    audits: Vec::new(),
                    pending_alias: None,
                }),
                None => None,
            };
            let value = json!({ "op": "send", "thread": thread_id, "text": queued.text });
            let outcome = self.send_message_with_shares(0, is_person, &value, true, effective_share, log);
            if outcome.reply.as_ref().and_then(ReplyFrame::sent_turn).is_none() {
                if let Some(share) = queued_share {
                    self.turns.queued_shares.insert(queued.id.clone(), share);
                }
                if let Err(err) = self.store.set_queued_state(&thread_id, &queued.id, "going", "queued") {
                    store_failed(log, &err);
                }
                if self.turns.drain_stuck.insert(thread_id.clone()) {
                    let _ = log.write(Event::Error, "a queued message could not begin its turn yet");
                }
                continue;
            }
            self.turns.drain_wanted.remove(&thread_id);
            self.turns.drain_stuck.remove(&thread_id);
            if let Err(err) = self.store.forget_queued(&queued.id) {
                store_failed(log, &err);
            }
            let mut sent = queued.clone();
            sent.state = "sent".to_string();
            broadcasts.push(Broadcast {
                thread_id: thread_id.clone(),
                message: queued_event(&thread_id, behind, &sent),
            });
            broadcasts.extend(outcome.broadcasts);
        }
        broadcasts
    }

    /// The harness answered a message steered into a turn. One it took is
    /// kept with its turn, at the place in the answer it came to, and told
    /// to who watches the thread; one it did not take is queued behind it.
    pub(super) fn steer_answered(&mut self, steer: u64, taken: Result<(), String>, log: &mut Log) -> Effects {
        let Some(at) = self.turns.pending_steers.iter().position(|p| p.steer == steer) else {
            return Effects::default();
        };
        let pending = self.turns.pending_steers.remove(at);
        if taken.is_err() {
            return self.queue_untaken(pending, log);
        }
        if let Err(err) = self.store.forget_queued(&pending.queued.id) {
            store_failed(log, &err);
        }
        let thread_id = pending.thread_id;
        if let Some((seq, snapshot)) = pending.ambient_snapshot {
            self.turns
                .remember_desktop_context(&thread_id, &pending.session_id, seq, snapshot);
        }
        // Broadcast even if insert_steer failed; could_not_save marks the turn unsaved.
        let context_json = pending.context.as_ref().map(|context| to_wire(context).to_string());
        let shares_json = (!pending.shares.is_empty())
            .then(|| serde_json::to_string(&pending.shares).ok())
            .flatten();
        if let Err(err) = self.store.insert_steer(
            &thread_id,
            pending.turn,
            &pending.text,
            context_json.as_deref(),
            shares_json.as_deref(),
            unix_now(),
        ) {
            self.could_not_save(&thread_id, &err, log);
        }
        let event = WireEvent::Steered {
            thread: thread_id.clone(),
            turn: pending.turn,
            steer: SteerWire {
                text: pending.text,
                at: None,
                context: pending.context,
                shares: pending.shares,
            },
        }
        .into();
        Effects {
            broadcasts: vec![Broadcast {
                thread_id: thread_id.clone(),
                message: event,
            }],
            replies: pending
                .peer_id
                .map(|peer_id| PeerReply {
                    peer_id,
                    message: WireReply::Steered {
                        thread: thread_id.clone(),
                        turn: pending.turn,
                    }
                    .into(),
                    subscribe: Some(thread_id.clone()),
                })
                .into_iter()
                .collect(),
        }
    }
}

//! Fulcrum-enforced Shares, turn-attached clipboard delivery, paused MCP inline
//! Share requests, volatile capture fallback, and SQLite privacy enforcement
//! (ADR 0044).

mod attach;
mod input;

pub use attach::sweep_stale_captures_dir;
pub(super) use attach::{AttachedShareImage, AttachedSharePayload, CAPTURE_TTL, CaptureEntry, PreparedAttachedShares};
pub(super) use input::{
    PendingInputOp, describe_input_done, format_input_refusal, format_mcp_capture, format_mcp_unchanged,
};

pub(super) use crate::fulcrum::normalize_window_id;

use super::Service;
use super::share_audit_state::{ShareActState, ShareAuditMatch};
use super::wire::{
    Broadcast, PeerReply, RequestOutcome, error_outcome_for_request, mcp_result, ok_reply, share_request_event,
};
use crate::fulcrum::{self, FulcrumError};
use crate::mcp;
use crowbar_protocol::lever::{ActState, ErrorCode, ShareRequestWire};
use std::time::{Duration, Instant};

pub(super) struct ShareActTarget<'a> {
    pub(super) thread_id: &'a str,
    pub(super) scope_id: &'a str,
    pub(super) turn: u64,
    pub(super) harness_call_id: &'a str,
    pub(super) is_new: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ShareActFields<'a> {
    pub(super) kind: Option<&'a str>,
    pub(super) title: Option<&'a str>,
    pub(super) state: Option<&'a ActState>,
    pub(super) detail: Option<&'a str>,
}

pub(super) struct InputOpCall<'a> {
    pub(super) peer_id: u64,
    pub(super) thread_id: &'a str,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) tool: &'a str,
}

#[derive(Clone, Copy)]
pub(super) struct CaptureSite<'a> {
    pub(super) peer_id: u64,
    pub(super) thread_id: &'a str,
    pub(super) turn: u64,
}

pub(super) struct VisualCaptureRequest<'a> {
    pub(super) tool: &'a str,
    pub(super) kind: &'a str,
    pub(super) target: String,
    pub(super) fresh: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ZoomRegion {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

pub(super) struct PostInputOutcome {
    pub(super) subagent_id: Option<String>,
    pub(super) op: PendingInputOp,
    pub(super) drawn: bool,
}

/// Context retained when an inline Share card's `answer-share` kicked off an
/// asynchronous capture job on [`CaptureWorker`].
#[derive(Debug, Clone)]
pub(super) struct AnswerShareCtx {
    pub(super) shell_peer_id: u64,
    pub(super) request_id: String,
    pub(super) answer: String,
}

/// Maximum time an inline Share card pauses an MCP tool call before expiring.
pub(super) const SHARE_REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

/// An MCP `read_clipboard`, `read_selection`, `capture_window`,
/// `capture_display`, `capture`, `zoom`, or input tool call paused while
/// waiting for the person to answer an inline Share card in the drawer.
pub(super) struct WaitingShare {
    pub(super) id: String,
    pub(super) peer_id: u64,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) kind: String,
    pub(super) target: Option<String>,
    pub(super) tool: String,
    pub(super) input_op: Option<PendingInputOp>,
    pub(super) record: ShareRequestWire,
    pub(super) created_at: Instant,
    /// True while an asynchronous off-loop Wayland capture is fulfilling this
    /// card's `answer-share` approval.
    pub(super) resolving: bool,
}

impl Service {
    /// Confirms the desktop did not lock while clipboard or selection bytes
    /// were streaming over pipe descriptors, failing closed and discarding any
    /// drained bytes if the desktop locked or lock state cannot be verified.
    fn ensure_unlocked_after_read(&mut self) -> Result<(), FulcrumError> {
        if self.fulcrum_wayland.is_none() {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        }
        match self.fetch_fulcrum_snapshot() {
            Some(snap) if snap.locked => Err(FulcrumError::Locked),
            Some(_) => Ok(()),
            None => Err(FulcrumError::Unavailable(
                "Could not verify desktop lock state with Fulcrum.".to_string(),
            )),
        }
    }

    pub(in crate::service) fn resolve_share_request_label(
        &mut self,
        thread_id: &str,
        kind: &str,
        target: Option<&str>,
    ) -> Option<String> {
        let target = target?;
        match kind {
            "display" | "use_display" => Some(target.to_string()),
            "window" | "use_window" => {
                let norm_target = normalize_window_id(target);
                let cached = self
                    .turns
                    .latest_desktop_context_for_thread(thread_id)
                    .and_then(|s| s.windows.iter().find(|w| normalize_window_id(&w.id) == norm_target))
                    .cloned();
                let win = cached.or_else(|| {
                    self.fetch_fulcrum_snapshot().and_then(|s| {
                        s.windows
                            .into_iter()
                            .find(|w| normalize_window_id(&w.id) == norm_target)
                    })
                });
                if let Some(win) = win {
                    let app = short_app_label(&win.app_id);
                    let title = win.title.trim();
                    if !app.is_empty() && !title.is_empty() && !title.eq_ignore_ascii_case(app) {
                        return Some(format!("{app} — {title}"));
                    }
                    if !title.is_empty() {
                        return Some(title.to_string());
                    }
                    if !app.is_empty() {
                        return Some(app.to_string());
                    }
                }
                Some(target.to_string())
            }
            _ => None,
        }
    }

    /// Handles `op: "answer-share"` from the drawer's inline Share card.
    pub(super) fn handle_answer_share(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        request_id: &str,
        answer: &str,
    ) -> RequestOutcome {
        if !matches!(answer, "once" | "allowance" | "no") {
            return error_outcome_for_request(
                ErrorCode::InvalidAnswer,
                &format!("Share requests offer once, allowance, or no, not {answer}."),
                request_id,
            );
        }
        self.turns.fulcrum_turn_active.insert(thread_id.to_string());
        let Some((waiting_peer_id, tool, kind, target, turn, subagent_id, input_op, resolving)) = self
            .turns
            .waiting_shares
            .get(request_id)
            .filter(|w| w.thread_id == thread_id)
            .map(|w| {
                (
                    w.peer_id,
                    w.tool.clone(),
                    w.kind.clone(),
                    w.target.clone(),
                    w.turn,
                    w.subagent_id.clone(),
                    w.input_op.clone(),
                    w.resolving,
                )
            })
        else {
            return error_outcome_for_request(ErrorCode::NoRequest, "That share request no longer waits.", request_id);
        };
        if resolving {
            return error_outcome_for_request(
                ErrorCode::Working,
                "That share request is already being answered.",
                request_id,
            );
        }

        if answer == "no" {
            let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                return error_outcome_for_request(
                    ErrorCode::NoRequest,
                    "That share request no longer waits.",
                    request_id,
                );
            };
            let what = share_kind_noun(&kind);
            let refusal = if kind == "use_window" || kind == "use_display" {
                format!(
                    "The person chose not to share the use of that {what}. Ask before trying again or explain what needs to be done."
                )
            } else {
                format!("The person chose not to share the {what}.")
            };
            let mut broadcasts = Vec::new();
            if let Some(op) = input_op.as_ref()
                && !matches!(op, PendingInputOp::Zoom { .. } | PendingInputOp::ReadTerminal { .. })
            {
                broadcasts.extend(self.record_input_act(
                    thread_id,
                    turn,
                    subagent_id.as_deref(),
                    op,
                    false,
                    Some(&refusal),
                ));
            }
            self.pending_peer_replies.push(PeerReply {
                peer_id: waiting.peer_id,
                message: mcp_result(false, refusal, None),
                subscribe: None,
            });
            let mut record = waiting.record;
            record.state = "answered".to_string();
            record.answer = Some("no".to_string());
            self.turns.heard_from(thread_id);
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: share_request_event(thread_id, turn, &record),
            });
            return RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts,
            };
        }

        if let Some(op) = input_op {
            if let PendingInputOp::ReadTerminal { id, scope } = op {
                return self.handle_answer_share_read_terminal(request_id, thread_id, answer, &id, &scope);
            }
            let answer_ctx = AnswerShareCtx {
                shell_peer_id: peer_id,
                request_id: request_id.to_string(),
                answer: answer.to_string(),
            };
            if let PendingInputOp::Zoom {
                id,
                x,
                y,
                width,
                height,
            } = op
            {
                if let Some(w) = self.turns.waiting_shares.get_mut(request_id) {
                    w.resolving = true;
                }
                return self.start_mcp_zoom_capture(
                    CaptureSite {
                        peer_id: waiting_peer_id,
                        thread_id,
                        turn,
                    },
                    id,
                    ZoomRegion { x, y, width, height },
                    Some(answer_ctx),
                );
            }
            if let PendingInputOp::Wait { .. } = op {
                if let Some(w) = self.turns.waiting_shares.get_mut(request_id) {
                    w.resolving = true;
                }
                return self.start_draw_wait(waiting_peer_id, thread_id, turn, subagent_id, op, Some(answer_ctx));
            }
            return match self.execute_input_op(thread_id, &op) {
                Ok(done) => {
                    if op.wants_capture() {
                        if let Some(w) = self.turns.waiting_shares.get_mut(request_id) {
                            w.resolving = true;
                        }
                        return self.start_post_input_capture(
                            CaptureSite {
                                peer_id: waiting_peer_id,
                                thread_id,
                                turn,
                            },
                            PostInputOutcome {
                                subagent_id,
                                op,
                                drawn: done.drawn,
                            },
                            Some(answer_ctx),
                        );
                    }
                    let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                        return error_outcome_for_request(
                            ErrorCode::NoRequest,
                            "That share request no longer waits.",
                            request_id,
                        );
                    };
                    let text = describe_input_done(&op, done.drawn);
                    let mut broadcasts =
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, true, None);
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result(true, text, None),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(answer.to_string());
                    self.turns.heard_from(thread_id);
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event(thread_id, turn, &record),
                    });
                    RequestOutcome {
                        reply: Some(ok_reply()),
                        subscribe: None,
                        broadcasts,
                    }
                }
                Err(FulcrumError::NotShared) => error_outcome_for_request(
                    ErrorCode::NotShared,
                    "Fulcrum has no active use share for this thread; answer the share card in the Agent's surface first.",
                    request_id,
                ),
                Err(err) => {
                    let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                        return error_outcome_for_request(
                            ErrorCode::NoRequest,
                            "That share request no longer waits.",
                            request_id,
                        );
                    };
                    let msg = format_input_refusal(&err, &kind, true);
                    let mut broadcasts =
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg));
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result(false, msg, None),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(answer.to_string());
                    self.turns.heard_from(thread_id);
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event(thread_id, turn, &record),
                    });
                    RequestOutcome {
                        reply: Some(ok_reply()),
                        subscribe: None,
                        broadcasts,
                    }
                }
            };
        }

        if matches!(
            tool.as_str(),
            mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE | mcp::TOOL_CAPTURE_DISPLAY
        ) {
            let Some(target) = target else {
                return error_outcome_for_request(ErrorCode::InvalidRequest, "Missing capture target.", request_id);
            };
            if let Some(w) = self.turns.waiting_shares.get_mut(request_id) {
                w.resolving = true;
            }
            return self.start_mcp_visual_capture(
                CaptureSite {
                    peer_id: waiting_peer_id,
                    thread_id,
                    turn,
                },
                VisualCaptureRequest {
                    tool: &tool,
                    kind: &kind,
                    target,
                    fresh: true,
                },
                Some(AnswerShareCtx {
                    shell_peer_id: peer_id,
                    request_id: request_id.to_string(),
                    answer: answer.to_string(),
                }),
            );
        }

        // Verify the grant with Fulcrum first (authoritative trust boundary); try request-bound token then untokened fallback.
        let read_result = if answer == "once" {
            match self.read_share_from_fulcrum(thread_id, &tool, target.as_deref(), Some(request_id)) {
                Err(FulcrumError::NotShared) => self.read_share_from_fulcrum(thread_id, &tool, target.as_deref(), None),
                other => other,
            }
        } else {
            self.read_share_from_fulcrum(thread_id, &tool, target.as_deref(), None)
        };
        match read_result {
            Ok((text, image, audit)) => {
                let Some(waiting) = self.turns.waiting_shares.remove(request_id) else {
                    return error_outcome_for_request(
                        ErrorCode::NoRequest,
                        "That share request no longer waits.",
                        request_id,
                    );
                };
                let payload_hint = (audit.mime != "empty"
                    && (image.is_none() || matches!(kind.as_str(), "window" | "display")))
                .then_some(text.as_str());
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, &kind, audit, payload_hint, extra_payload);
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result(true, text, image),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "answered".to_string();
                record.answer = Some(answer.to_string());
                self.turns.heard_from(thread_id);
                RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event(thread_id, turn, &record),
                    }],
                }
            }
            Err(FulcrumError::NotShared) => error_outcome_for_request(
                ErrorCode::NotShared,
                "Fulcrum has no active share for this thread; approve it in the Agent's surface first.",
                request_id,
            ),
            // Post-answer read failure does not undo the person's answer or Fulcrum grant.
            Err(err) => {
                let text = act_failed_text(&kind, tool == mcp::TOOL_READ_TREE, err);
                RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts: self
                        .answer_card_after_failed_act(request_id, answer, text)
                        .into_iter()
                        .collect(),
                }
            }
        }
    }

    /// Takes the person's answer to a card that still waited when the act it
    /// let through then failed: the card ends answered with what they chose,
    /// so the shell keeps the share they gave, and the paused tool call hears
    /// why the act failed. None when the card no longer waits.
    pub(super) fn answer_card_after_failed_act(
        &mut self,
        request_id: &str,
        answer: &str,
        text: String,
    ) -> Option<Broadcast> {
        let waiting = self.turns.waiting_shares.remove(request_id)?;
        self.pending_peer_replies.push(PeerReply {
            peer_id: waiting.peer_id,
            message: mcp_result(false, text, None),
            subscribe: None,
        });
        Some(self.answered_card_event(waiting, answer))
    }

    /// The event for a card the person answered while it waited, whatever
    /// became of the act it let through: it shows what they chose.
    pub(super) fn answered_card_event(&mut self, waiting: WaitingShare, answer: &str) -> Broadcast {
        let mut record = waiting.record;
        record.state = "answered".to_string();
        record.answer = Some(answer.to_string());
        self.turns.heard_from(&waiting.thread_id);
        Broadcast {
            thread_id: waiting.thread_id.clone(),
            message: share_request_event(&waiting.thread_id, waiting.turn, &record),
        }
    }

    /// Withdraws all paused MCP share requests matching `which`, replying
    /// `reason` to each paused tool peer so it unblocks cleanly.
    pub(super) fn withdraw_waiting_shares(
        &mut self,
        which: impl Fn(&WaitingShare) -> bool,
        reason: &str,
    ) -> Vec<Broadcast> {
        let mut ids: Vec<String> = self
            .turns
            .waiting_shares
            .iter()
            .filter(|(_, w)| !w.resolving && which(w))
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        let mut broadcasts = Vec::new();
        for id in ids {
            if let Some(mut waiting) = self.turns.waiting_shares.remove(&id) {
                if let Some(op) = waiting.input_op.as_ref()
                    && !matches!(op, PendingInputOp::Zoom { .. } | PendingInputOp::ReadTerminal { .. })
                {
                    broadcasts.extend(self.record_input_act(
                        &waiting.thread_id,
                        waiting.turn,
                        waiting.subagent_id.as_deref(),
                        op,
                        false,
                        Some(reason),
                    ));
                }
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result(false, reason.to_string(), None),
                    subscribe: None,
                });
                waiting.record.state = "withdrawn".to_string();
                waiting.record.answer = None;
                broadcasts.push(Broadcast {
                    thread_id: waiting.thread_id.clone(),
                    message: share_request_event(&waiting.thread_id, waiting.turn, &waiting.record),
                });
            }
        }
        broadcasts
    }

    /// Time until the next paused inline Share card expires, if any.
    pub(super) fn next_share_request_timeout(&self) -> Option<Duration> {
        self.turns
            .waiting_shares
            .values()
            .filter(|w| !w.resolving)
            .map(|w| self.share_request_timeout.saturating_sub(w.created_at.elapsed()))
            .min()
    }

    /// Withdraws paused inline Share cards whose wait exceeded `share_request_timeout`.
    pub(super) fn expire_waiting_shares(&mut self) -> Vec<Broadcast> {
        let timeout = self.share_request_timeout;
        self.withdraw_waiting_shares(
            |w| !w.resolving && w.created_at.elapsed() >= timeout,
            "The share request timed out before the person answered.",
        )
    }

    /// Tells Fulcrum a turn ended so turn-scoped (`once`) use shares and active
    /// window ownership for `thread_id` (and any pending alias) end immediately.
    pub(super) fn end_turn_in_fulcrum(&mut self, thread_id: &str) {
        self.turns
            .suppressed_input_act_calls
            .retain(|(tid, _)| tid != thread_id);
        if !self.turns.fulcrum_turn_active.remove(thread_id) {
            return;
        }
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            let mut ok = mgr.end_turn(thread_id, fulcrum::SNAPSHOT_TIMEOUT);
            if let Some(alias) = alias {
                ok &= mgr.end_turn(&alias, fulcrum::SNAPSHOT_TIMEOUT);
            }
            if !ok {
                // Keep thread marked active so the next turn end or cleanup retries.
                self.turns.fulcrum_turn_active.insert(thread_id.to_string());
            }
        }
        self.sync_fulcrum_wayland_generation();
    }

    /// Revokes a thread's Fulcrum shares and removes any volatile capture files
    /// and buffered in-memory share payloads when a thread is archived or deleted.
    pub(super) fn cleanup_thread_shares(&mut self, thread_id: &str) {
        let alias = self.turns.pending_share_aliases.remove(thread_id);
        self.turns.fulcrum_turn_active.remove(thread_id);
        self.turns
            .suppressed_input_act_calls
            .retain(|(tid, _)| tid != thread_id);
        self.turns.clear_share_audits_for_thread(thread_id);
        self.turns.clear_window_captures_for_thread(thread_id);
        self.turns
            .queued_shares
            .retain(|_, payload| payload.thread_id != thread_id);
        if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
            active.share_prompt = None;
            active.share_images.clear();
            active.share_audits.clear();
        }
        for steer in &mut self.turns.pending_steers {
            if steer.thread_id == thread_id {
                steer.share_prompt = None;
                steer.share_images.clear();
                steer.pre_strip_shares.clear();
            }
        }
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            mgr.revoke_thread_shares(thread_id, fulcrum::SNAPSHOT_TIMEOUT);
            if let Some(alias) = alias {
                mgr.revoke_thread_shares(&alias, fulcrum::SNAPSHOT_TIMEOUT);
            }
            if let Some(path) = mgr.destroy_thread_socket(thread_id) {
                self.captures.drop_socket(path);
            }
        }
        self.sync_fulcrum_wayland_generation();
        if let Some(entries) = self.capture_files.remove(thread_id) {
            for entry in entries {
                attach::remove_volatile_capture_entry(&entry);
            }
        }
    }

    /// Sanitizes an act's `detail` before persisting to SQLite so raw clipboard
    /// or primary selection contents returned by MCP can never enter the database
    /// or its WAL.
    ///
    /// - Keyed by `(thread_id, scope_id, harness_call_id)` (`""` for root acts,
    ///   subagent ID for child acts) so root and subagent call IDs stay isolated.
    /// - When `is_new` is true (`ToolCall`), resets prior tracking ONLY when
    ///   `prev_turn != turn` to match `Store::upsert_act`, so a call ID reused
    ///   on a later turn records its own fresh `ShareAudit` while duplicate
    ///   same-turn `ToolCall`s keep their classification and consumed state.
    /// - Matches exact/strong payload fingerprints in priority order (even when
    ///   the share title is already known) so concurrent reads bind their own
    ///   exact `ShareAudit` and raw text from the current turn never leaks.
    ///
    /// Returns `(safe_detail, replace_detail)`.
    pub(super) fn sanitize_share_act_detail(
        &mut self,
        target: ShareActTarget<'_>,
        fields: ShareActFields<'_>,
    ) -> (Option<String>, bool) {
        let ShareActTarget {
            thread_id,
            scope_id,
            turn,
            harness_call_id,
            is_new,
        } = target;
        let ShareActFields {
            kind: act_kind,
            title,
            state,
            detail: raw_detail,
        } = fields;
        let call_key = (thread_id.to_string(), scope_id.to_string(), harness_call_id.to_string());
        if is_new {
            if self
                .turns
                .share_act_calls
                .get(&call_key)
                .is_some_and(|s| s.turn != turn)
            {
                self.turns.share_act_calls.remove(&call_key);
            }
            if self
                .turns
                .known_non_share_acts
                .get(&call_key)
                .is_some_and(|&prev_turn| prev_turn != turn)
            {
                self.turns.known_non_share_acts.remove(&call_key);
            }
        }
        let known_non_share = self.turns.known_non_share_acts.contains_key(&call_key);
        let title_or_prior_kind = title
            .and_then(fulcrum::share_tool_kind)
            .or_else(|| self.turns.share_act_calls.get(&call_key).map(|s| s.kind));
        let mut matched_audit = None;
        let mut ambiguous_audit = false;
        let mut fingerprint_only_redaction = false;
        let detected = if let Some(kind) = title_or_prior_kind {
            let needs_audit = self
                .turns
                .share_act_calls
                .get(&call_key)
                .is_none_or(|s| !s.audit_consumed && s.pending_audit.is_none());
            if needs_audit && let Some(d) = raw_detail {
                match self
                    .turns
                    .take_matching_share_audit(thread_id, Some(kind), act_kind, true, d)
                {
                    ShareAuditMatch::Matched(_, audit) => matched_audit = Some(audit),
                    ShareAuditMatch::Ambiguous => ambiguous_audit = true,
                    ShareAuditMatch::None => {}
                }
            }
            Some(kind)
        } else if let Some(d) = raw_detail {
            match self.turns.take_matching_share_audit(thread_id, None, act_kind, true, d) {
                ShareAuditMatch::Matched(kind, audit) => {
                    matched_audit = Some(audit);
                    Some(kind)
                }
                ShareAuditMatch::Ambiguous => {
                    ambiguous_audit = true;
                    fingerprint_only_redaction = true;
                    Some("window")
                }
                ShareAuditMatch::None => {
                    if let Some(kind) = self.turns.matches_turn_share_fingerprint(thread_id, d) {
                        // Redact echoed payload via turn-wide fingerprint without consuming another read's queued audit.
                        fingerprint_only_redaction = true;
                        Some(kind)
                    } else if crate::store::contains_base64_png_payload(d) {
                        if let Some((kind, audit)) = self.turns.take_pending_image_share_audit(thread_id) {
                            matched_audit = Some(audit);
                            Some(kind)
                        } else {
                            fingerprint_only_redaction = true;
                            Some("window")
                        }
                    } else {
                        None
                    }
                }
            }
        } else {
            None
        };
        let Some(kind) = detected else {
            debug_assert!(
                !raw_detail.is_some_and(crate::store::contains_base64_png_payload),
                "raw base64 PNG payload must never pass sanitize_share_act_detail"
            );
            if known_non_share {
                return (raw_detail.map(str::to_string), false);
            }
            if self.turns.has_pending_share_audit(thread_id) {
                if title.is_none_or(is_placeholder_act_title) {
                    return (None, false);
                }
                // Cache unmatched concrete-title acts as non-share so concurrent unrelated acts keep their output.
                self.turns.known_non_share_acts.insert(call_key, turn);
                return (raw_detail.map(str::to_string), false);
            }
            if let Some(t) = title
                && !is_placeholder_act_title(t)
            {
                self.turns.known_non_share_acts.insert(call_key, turn);
            }
            return (raw_detail.map(str::to_string), false);
        };
        self.turns.known_non_share_acts.remove(&call_key);
        let entry = self.turns.share_act_calls.entry(call_key).or_insert(ShareActState {
            kind,
            turn,
            pending_audit: None,
            ambiguous_audit,
            audit_consumed: fingerprint_only_redaction,
        });
        entry.kind = kind;
        if let Some(audit) = matched_audit {
            entry.pending_audit = Some(audit);
            entry.ambiguous_audit = false;
        } else if ambiguous_audit {
            entry.ambiguous_audit = true;
        }
        if entry.audit_consumed {
            // Preserve already-saved `ShareAudit` rows (`replace_detail=false`) unless redacting a fingerprint-only echo.
            return (None, fingerprint_only_redaction);
        }
        if state == Some(&ActState::Done) {
            entry.audit_consumed = true;
            let is_ambiguous = entry.ambiguous_audit;
            let audit = entry.pending_audit.take().or_else(|| {
                (!is_ambiguous)
                    .then(|| self.turns.take_share_audit(thread_id, kind))
                    .flatten()
            });
            let detail = audit.and_then(|a| serde_json::to_string(&a).ok());
            (detail, true)
        } else {
            (None, true)
        }
    }
}

/// What the paused tool call hears when the act an answered share card let
/// through fails. A tree that cannot be read says why in its own words.
pub(super) fn act_failed_text(kind: &str, tree: bool, err: FulcrumError) -> String {
    match err {
        FulcrumError::Locked => share_locked_message(kind).to_string(),
        FulcrumError::NotFound(msg) | FulcrumError::NotVisible(msg) => msg,
        FulcrumError::InUse(msg)
        | FulcrumError::SteppedIn(msg)
        | FulcrumError::Stopped(msg)
        | FulcrumError::InvalidRequest(msg)
        | FulcrumError::Unavailable(msg) => {
            if tree {
                msg
            } else {
                share_unavailable_message(kind, &msg)
            }
        }
        FulcrumError::NotShared => share_unavailable_message(kind, "not shared"),
    }
}

pub(super) fn share_kind_noun(kind: &str) -> &'static str {
    match kind {
        "selection" => "primary selection",
        "window" | "use_window" => "window",
        "display" | "use_display" => "display",
        _ => "clipboard",
    }
}

pub(super) fn share_locked_message(kind: &str) -> &'static str {
    match kind {
        "window" | "display" => "The desktop is locked; captures cannot be taken while locked.",
        "use_window" | "use_display" => "The desktop is locked; windows cannot be used while locked.",
        _ => "The desktop is locked; clipboard and primary selection cannot be read while locked.",
    }
}

pub(super) fn share_unavailable_message(kind: &str, msg: &str) -> String {
    match kind {
        "window" => format!("Window capture is not available right now: {msg}"),
        "display" => format!("Display capture is not available right now: {msg}"),
        "use_window" | "use_display" => format!("Window input is not available right now: {msg}"),
        _ => format!("Clipboard is not available right now: {msg}"),
    }
}

fn short_app_label(app_id: &str) -> &str {
    let trimmed = app_id.trim();
    trimmed.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(trimmed)
}

fn is_placeholder_act_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("tool")
        || trimmed.eq_ignore_ascii_case("act")
        || trimmed.eq_ignore_ascii_case("mcp")
}

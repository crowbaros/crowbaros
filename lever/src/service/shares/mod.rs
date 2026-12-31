//! Fulcrum-enforced Shares, turn-attached clipboard delivery, paused MCP inline
//! Share requests, volatile capture fallback, and SQLite privacy enforcement.

mod attach;
mod input;

pub(super) use attach::{AttachedShareImage, AttachedSharePayload, PreparedAttachedShares};
pub(super) use input::{
    PendingInputOp, describe_input_done, format_input_act_record, format_input_refusal, format_mcp_capture,
    format_mcp_unchanged,
};

pub(super) use crate::fulcrum::normalize_window_id;

use super::Service;
use super::wire::{
    Broadcast, PeerReply, RequestOutcome, error_outcome_for_request, mcp_result, ok_reply, share_request_event,
};
use crate::fulcrum::{self, FulcrumError};
use crate::mcp;
use crowbar_protocol::lever::{
    ActState, ErrorCode, SHARE_KIND_DISPLAY, SHARE_KIND_SELECTION, SHARE_KIND_USE_DISPLAY, SHARE_KIND_USE_WINDOW,
    SHARE_KIND_WINDOW, ShareRequestState, ShareRequestWire, share_kind_is_capture, share_kind_is_recording,
    share_kind_is_use,
};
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
    pub(super) subagent_id: Option<&'a str>,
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

/// What an answered Share card comes to.
pub(super) enum ShareAnswer {
    /// The answer was taken or refused, and this is what its sender is told.
    Given(RequestOutcome),
    /// The card was for a wait on a window's next frame, which starts now.
    DrawWait(DrawWaitOwed),
    /// The card was for a recording, by the request's ID, which is asked for
    /// again now.
    Recording(String),
}

impl From<RequestOutcome> for ShareAnswer {
    fn from(outcome: RequestOutcome) -> Self {
        Self::Given(outcome)
    }
}

/// The wait on a window's next frame that an answered Share card leaves to
/// start, for the tool call that waits on the card.
pub(super) struct DrawWaitOwed {
    pub(super) peer_id: u64,
    pub(super) turn: u64,
    pub(super) subagent_id: Option<String>,
    pub(super) op: PendingInputOp,
    pub(super) answer: AnswerShareCtx,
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
    /// Handles `op: "answer-share"` from the drawer's inline Share card, but
    /// for a card of a wait on a window's next frame, which is left to start.
    pub(super) fn handle_answer_share(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        request_id: &str,
        answer: &str,
    ) -> ShareAnswer {
        if !matches!(answer, "once" | "allowance" | "no") {
            return error_outcome_for_request(
                ErrorCode::InvalidAnswer,
                &format!("Share requests offer once, allowance, or no, not {answer}."),
                request_id,
            )
            .into();
        }
        let Some((waiting_peer_id, tool, kind, target, turn, subagent_id, input_op, resolving)) = self
            .share_cards()
            .waiting_share(request_id)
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
            return error_outcome_for_request(ErrorCode::NoRequest, "That share request no longer waits.", request_id)
                .into();
        };
        if let Err(outcome) = self.require_unpaused(thread_id, Some(turn)) {
            return outcome.into();
        }
        self.share_cards().turn_reached_fulcrum(thread_id);
        if resolving {
            return error_outcome_for_request(
                ErrorCode::Working,
                "That share request is already being answered.",
                request_id,
            )
            .into();
        }

        if answer == "no" {
            let Some(waiting) = self.share_cards().take(request_id) else {
                return error_outcome_for_request(
                    ErrorCode::NoRequest,
                    "That share request no longer waits.",
                    request_id,
                )
                .into();
            };
            let what = share_kind_noun(&kind);
            let refusal = if share_kind_is_recording(&kind) {
                self.recordings().take_with_card(request_id);
                "The person did not allow this recording. Ask what they want before you try again.".to_owned()
            } else if share_kind_is_use(&kind) {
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
            self.reply_later(PeerReply {
                peer_id: waiting.peer_id,
                message: mcp_result(false, refusal, None),
                subscribe: None,
            });
            broadcasts.push(self.share_cards().answered(waiting, "no"));
            return RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts,
            }
            .into();
        }

        if let Some(op) = input_op {
            if let PendingInputOp::ReadTerminal { id, scope } = op {
                return self
                    .handle_answer_share_read_terminal(request_id, thread_id, answer, &id, &scope)
                    .into();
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
                self.share_cards().answer_under_way(request_id);
                return self
                    .start_mcp_zoom_capture(
                        CaptureSite {
                            peer_id: waiting_peer_id,
                            thread_id,
                            turn,
                            subagent_id: subagent_id.as_deref(),
                        },
                        id,
                        ZoomRegion { x, y, width, height },
                        Some(answer_ctx),
                    )
                    .into();
            }
            if let PendingInputOp::Wait { .. } = op {
                self.share_cards().answer_under_way(request_id);
                return ShareAnswer::DrawWait(DrawWaitOwed {
                    peer_id: waiting_peer_id,
                    turn,
                    subagent_id,
                    op,
                    answer: answer_ctx,
                });
            }
            return match self.execute_input_op(thread_id, &op) {
                Ok(done) => {
                    if op.wants_capture() {
                        self.share_cards().answer_under_way(request_id);
                        return self
                            .start_post_input_capture(
                            CaptureSite {
                                peer_id: waiting_peer_id,
                                thread_id,
                                turn,
                                subagent_id: subagent_id.as_deref(),
                            },
                            PostInputOutcome {
                                op,
                                drawn: done.drawn,
                            },
                            Some(answer_ctx),
                        )
                        .into();
                    }
                    let Some(waiting) = self.share_cards().take(request_id) else {
                        return error_outcome_for_request(
                            ErrorCode::NoRequest,
                            "That share request no longer waits.",
                            request_id,
                        )
                        .into();
                    };
                    let text = describe_input_done(&op, done.drawn);
                    let mut broadcasts =
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, true, None);
                    self.reply_later(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result(true, text, None),
                        subscribe: None,
                    });
                    broadcasts.push(self.share_cards().answered(waiting, answer));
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
                    let Some(waiting) = self.share_cards().take(request_id) else {
                        return error_outcome_for_request(
                            ErrorCode::NoRequest,
                            "That share request no longer waits.",
                            request_id,
                        )
                        .into();
                    };
                    let msg = format_input_refusal(&err, &kind, true);
                    let mut broadcasts =
                        self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, false, Some(&msg));
                    self.reply_later(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result(false, msg, None),
                        subscribe: None,
                    });
                    broadcasts.push(self.share_cards().answered(waiting, answer));
                    RequestOutcome {
                        reply: Some(ok_reply()),
                        subscribe: None,
                        broadcasts,
                    }
                }
            }
            .into();
        }

        if tool == mcp::TOOL_START_RECORDING {
            return ShareAnswer::Recording(request_id.to_owned());
        }

        if matches!(
            tool.as_str(),
            mcp::TOOL_CAPTURE_WINDOW | mcp::TOOL_CAPTURE | mcp::TOOL_CAPTURE_DISPLAY
        ) {
            let Some(target) = target else {
                return error_outcome_for_request(ErrorCode::InvalidRequest, "Missing capture target.", request_id)
                    .into();
            };
            self.share_cards().answer_under_way(request_id);
            return self
                .start_mcp_visual_capture(
                    CaptureSite {
                        peer_id: waiting_peer_id,
                        thread_id,
                        turn,
                        subagent_id: subagent_id.as_deref(),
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
                )
                .into();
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
        let outcome = match read_result {
            Ok((text, image, audit)) => {
                let Some(waiting) = self.share_cards().take(request_id) else {
                    return error_outcome_for_request(
                        ErrorCode::NoRequest,
                        "That share request no longer waits.",
                        request_id,
                    )
                    .into();
                };
                let payload_hint = (audit.mime != "empty" && (image.is_none() || share_kind_is_capture(&kind)))
                    .then_some(text.as_str());
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.share_cards()
                    .shown(thread_id, &kind, audit, payload_hint, extra_payload);
                self.reply_later(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result(true, text, image),
                    subscribe: None,
                });
                RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts: vec![self.share_cards().answered(waiting, answer)],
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
                        .share_cards()
                        .answered_after_failed_act(request_id, answer, text)
                        .into_iter()
                        .collect(),
                }
            }
        };
        outcome.into()
    }

    /// Withdraws all paused MCP share requests matching `which`, replying
    /// `reason` to each paused tool peer so it unblocks cleanly.
    pub(super) fn withdraw_waiting_shares(
        &mut self,
        which: impl Fn(&WaitingShare) -> bool,
        reason: &str,
    ) -> Vec<Broadcast> {
        let mut ids: Vec<String> = self
            .share_cards()
            .waiting_shares_by_id()
            .filter(|(_, w)| !w.resolving && which(w))
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        let mut broadcasts = Vec::new();
        for id in ids {
            if let Some(mut waiting) = self.share_cards().take(&id) {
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
                self.reply_later(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result(false, reason.to_string(), None),
                    subscribe: None,
                });
                waiting.record.state = ShareRequestState::Withdrawn;
                waiting.record.answer = None;
                broadcasts.push(Broadcast {
                    thread_id: waiting.thread_id.clone(),
                    message: share_request_event(&waiting.thread_id, waiting.turn, &waiting.record),
                });
            }
        }
        broadcasts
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
        self.share_cards().forget_suppressed_input_acts(thread_id);
        if !self.share_cards().end_fulcrum_turn(thread_id) {
            return;
        }
        let alias = self.share_cards().alias(thread_id);
        if !self
            .fulcrum
            .end_turn(thread_id, alias.as_deref(), fulcrum::SNAPSHOT_TIMEOUT)
        {
            self.share_cards().turn_reached_fulcrum(thread_id);
        }
        self.sync_fulcrum_wayland_generation();
    }

    /// Revokes the shares Fulcrum holds under an alias that a thread's
    /// newer one put out.
    pub(super) fn revoke_alias_shares(&mut self, alias: &str) {
        self.fulcrum.revoke_thread_shares(alias, fulcrum::SNAPSHOT_TIMEOUT);
        self.sync_fulcrum_wayland_generation();
    }

    pub(super) fn revoke_moved_shares(&mut self, thread: &str) {
        let alias = self.share_cards().forget_thread(thread);
        self.fulcrum.revoke_thread_shares(thread, fulcrum::SNAPSHOT_TIMEOUT);
        if let Some(alias) = alias {
            self.fulcrum.revoke_thread_shares(&alias, fulcrum::SNAPSHOT_TIMEOUT);
        }
        self.sync_fulcrum_wayland_generation();
        self.captures.remove_files_for_thread(thread);
    }

    /// Revokes a thread's Fulcrum shares and removes any volatile capture files
    /// and buffered in-memory share payloads when a thread is archived or deleted.
    pub(super) fn cleanup_thread_shares(&mut self, thread_id: &str) {
        let alias = self.share_cards().forget_thread(thread_id);
        if let Some(path) =
            self.fulcrum
                .revoke_and_destroy_thread_socket(thread_id, alias.as_deref(), fulcrum::SNAPSHOT_TIMEOUT)
        {
            self.captures.drop_socket(path);
        }
        self.sync_fulcrum_wayland_generation();
        self.captures.remove_files_for_thread(thread_id);
    }
}

/// What the paused tool call hears when the act an answered share card let
/// through fails. A tree that cannot be read says why in its own words.
pub(super) fn act_failed_text(kind: &str, tree: bool, err: FulcrumError) -> String {
    match err {
        FulcrumError::Locked => share_locked_message(kind).to_string(),
        FulcrumError::NotFound(msg) | FulcrumError::NotVisible(msg) | FulcrumError::PersonOnly(msg) => msg,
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
        SHARE_KIND_SELECTION => "primary selection",
        SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW => "window",
        SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY => "display",
        _ => "clipboard",
    }
}

pub(super) fn share_locked_message(kind: &str) -> &'static str {
    match kind {
        SHARE_KIND_WINDOW | SHARE_KIND_DISPLAY => "The desktop is locked; captures cannot be taken while locked.",
        SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY => "The desktop is locked; windows cannot be used while locked.",
        _ => "The desktop is locked; clipboard and primary selection cannot be read while locked.",
    }
}

pub(super) fn share_unavailable_message(kind: &str, msg: &str) -> String {
    match kind {
        SHARE_KIND_WINDOW => format!("Window capture is not available right now: {msg}"),
        SHARE_KIND_DISPLAY => format!("Display capture is not available right now: {msg}"),
        SHARE_KIND_USE_WINDOW | SHARE_KIND_USE_DISPLAY => format!("Window input is not available right now: {msg}"),
        _ => format!("Clipboard is not available right now: {msg}"),
    }
}

pub(super) fn short_app_label(app_id: &str) -> &str {
    let trimmed = app_id.trim();
    trimmed.rsplit('.').next().filter(|s| !s.is_empty()).unwrap_or(trimmed)
}

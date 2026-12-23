use super::super::Service;
use super::super::ops::CapturedSend;
use super::super::share_audit_state::Waits;
use super::super::shares::{
    AnswerShareCtx, AttachedShareImage, CaptureSite, PendingInputOp, PostInputOutcome, WaitingShare, ZoomRegion,
    act_failed_text, format_input_refusal, format_mcp_capture, format_mcp_unchanged, share_kind_noun,
    share_locked_message, share_unavailable_message,
};
use super::super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, error_outcome, error_reply, error_reply_for_request, mcp_result,
    ok_reply, share_request_event, unix_now,
};
use super::ShareCaptureTarget;
use super::coordinator::PendingCaptureKind;
use crate::fulcrum::FulcrumError;
use crate::harness::PromptImage;
use crate::sys;
use crate::wayland::{CaptureOutcome, CaptureTarget};
use crowbar_protocol::lever::{
    ErrorCode, McpImageBlock, SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY, SHARE_KIND_WINDOW, ShareAudit,
    ShareRequestState, ShareRequestWire, share_kind_is_of_display, share_kind_is_use,
};
use std::time::Instant;

impl Service {
    /// Drains completed off-loop Wayland captures from [`CaptureWorker`] and
    /// finishes the waiting MCP tool calls and inline Share resolutions. A
    /// `send` request whose captures came is handed to `send`, with them
    /// attached.
    pub(in super::super) fn finish_captures(
        &mut self,
        mut send: impl FnMut(&mut Self, u64, Box<CapturedSend>, &mut Effects),
    ) -> Effects {
        let Some(completions) = self.captures.take_finished() else {
            return Effects::default();
        };
        let mut effects = Effects::default();
        for comp in completions {
            let Some(pending) = self.captures.take_pending(comp.id) else {
                continue;
            };
            self.release_ephemeral_sockets(&pending.ephemeral_socket_ids);
            if let Some(reason) = pending.cancelled_reason {
                self.finish_cancelled_capture(pending.kind, &reason, &mut effects);
                continue;
            }
            if let Some(turn) = pending.turn()
                && let Some(scope) = self.desktop_slot(pending.thread_id())
                && (scope.turn != turn || !self.desktop_workspace_live(pending.thread_id()))
            {
                self.finish_cancelled_capture(pending.kind, "This desktop task is no longer active.", &mut effects);
                continue;
            }
            match pending.kind {
                PendingCaptureKind::McpShare {
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    tool,
                    kind,
                    target,
                    answer_share,
                } => {
                    let capture_target = if kind == SHARE_KIND_DISPLAY {
                        CaptureTarget::Display { name: target.clone() }
                    } else {
                        CaptureTarget::Window { id: target.clone() }
                    };
                    let res = comp
                        .results
                        .into_iter()
                        .next()
                        .map_or_else(
                            || Err(FulcrumError::Unavailable("Missing capture result.".to_string())),
                            |r| r.result,
                        )
                        .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e));
                    self.complete_mcp_share_capture(
                        CaptureSite {
                            peer_id,
                            thread_id: &thread_id,
                            turn,
                            subagent_id: subagent_id.as_deref(),
                        },
                        ShareCaptureTarget {
                            tool: &tool,
                            kind: &kind,
                            target,
                        },
                        answer_share,
                        res,
                        &mut effects,
                    );
                }
                PendingCaptureKind::McpZoom {
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    id,
                    x,
                    y,
                    width,
                    height,
                    answer_share,
                } => {
                    let capture_target = CaptureTarget::Window { id: id.clone() };
                    let res = comp
                        .results
                        .into_iter()
                        .next()
                        .map_or_else(
                            || Err(FulcrumError::Unavailable("Missing capture result.".to_string())),
                            |r| r.result,
                        )
                        .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e));
                    self.complete_mcp_zoom_capture(
                        CaptureSite {
                            peer_id,
                            thread_id: &thread_id,
                            turn,
                            subagent_id: subagent_id.as_deref(),
                        },
                        id,
                        ZoomRegion { x, y, width, height },
                        answer_share,
                        res,
                        &mut effects,
                    );
                }
                PendingCaptureKind::PostInput {
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    op,
                    drawn,
                    answer_share,
                } => {
                    let capture_target = CaptureTarget::Window {
                        id: op.window_id().to_string(),
                    };
                    let res = comp
                        .results
                        .into_iter()
                        .next()
                        .map_or_else(
                            || Err(FulcrumError::Unavailable("Missing capture result.".to_string())),
                            |r| r.result,
                        )
                        .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e));
                    let outcome = self.finish_post_input_immediately(
                        CaptureSite {
                            peer_id,
                            thread_id: &thread_id,
                            turn,
                            subagent_id: subagent_id.as_deref(),
                        },
                        PostInputOutcome { op, drawn },
                        res,
                        answer_share.clone(),
                    );
                    effects.broadcasts.extend(outcome.broadcasts);
                    let reply_peer = answer_share.as_ref().map_or(peer_id, |a| a.shell_peer_id);
                    if let Some(reply) = outcome.reply {
                        effects.replies.push(PeerReply {
                            peer_id: reply_peer,
                            message: reply,
                            subscribe: outcome.subscribe,
                        });
                    }
                }
                PendingCaptureKind::SendAttach {
                    send: mut message,
                    visual_shares,
                } => {
                    let thread_id = &message.thread_id;
                    let pre_attached = &mut message.attached;
                    let now = unix_now();
                    let mut failed_outcome: Option<RequestOutcome> = None;
                    for (share, item) in visual_shares.iter().zip(comp.results) {
                        let target = share.target.as_deref().unwrap_or("");
                        let capture_target = match share.kind.as_str() {
                            SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY => CaptureTarget::Display {
                                name: target.to_string(),
                            },
                            _ => CaptureTarget::Window { id: target.to_string() },
                        };
                        match item
                            .result
                            .map_err(|e| self.reclassify_if_not_shared(thread_id, &capture_target, e))
                        {
                            Ok(CaptureOutcome::Captured(cap)) => {
                                let is_display = share_kind_is_of_display(&share.kind);
                                if !is_display {
                                    self.share_cards().captured(thread_id, &cap.target, &cap);
                                }
                                pre_attached.images.push(AttachedShareImage {
                                    kind: if is_display {
                                        SHARE_KIND_DISPLAY.to_string()
                                    } else {
                                        SHARE_KIND_WINDOW.to_string()
                                    },
                                    use_share: share_kind_is_use(&share.kind),
                                    target: Some(cap.target.clone()),
                                    app_id: if is_display { None } else { cap.app_id.clone() },
                                    title: if is_display { None } else { cap.title.clone() },
                                    width: Some(cap.width),
                                    height: Some(cap.height),
                                    scale: Some(cap.scale),
                                    image: PromptImage {
                                        mime_type: cap.mime.clone(),
                                        data_base64: cap.data_base64,
                                    },
                                });
                                pre_attached.audits.push(ShareAudit {
                                    kind: share.kind.clone(),
                                    target: Some(cap.target),
                                    title: if is_display { None } else { cap.title },
                                    app_id: if is_display { None } else { cap.app_id },
                                    width: Some(cap.width),
                                    height: Some(cap.height),
                                    scale: Some(cap.scale),
                                    mime: cap.mime,
                                    bytes: cap.bytes as u64,
                                    truncated: false,
                                    timestamp: now,
                                });
                            }
                            Ok(CaptureOutcome::Unchanged(_)) => {
                                failed_outcome = Some(send_attach_capture_error(
                                    &share.kind,
                                    FulcrumError::Unavailable(
                                        "Attached capture unexpectedly reported unchanged.".to_string(),
                                    ),
                                ));
                                break;
                            }
                            Err(err) => {
                                failed_outcome = Some(send_attach_capture_error(&share.kind, err));
                                break;
                            }
                        }
                    }
                    message.refused = failed_outcome;
                    send(self, comp.id, message, &mut effects);
                }
            }
        }
        effects.replies.extend(self.drain_peer_replies());
        effects.broadcasts.extend(self.peers.take_broadcasts());
        self.refresh_idle_timers();
        effects
    }

    pub(in super::super) fn hold_captured_send(&mut self, id: u64, send: Box<CapturedSend>) {
        self.captures.hold_send(id, send);
    }

    pub(in super::super) fn take_captured_send(&mut self, id: u64, effects: &mut Effects) -> Option<CapturedSend> {
        let pending = self.captures.take_pending(id)?;
        if let Some(reason) = pending.cancelled_reason {
            self.finish_cancelled_capture(pending.kind, &reason, effects);
            return None;
        }
        let PendingCaptureKind::SendAttach { send, .. } = pending.kind else {
            return None;
        };
        Some(*send)
    }

    fn finish_cancelled_capture(&mut self, kind: PendingCaptureKind, reason: &str, effects: &mut Effects) {
        // Drop cached baselines because the worker may have cached a frame the harness never received.
        let cancelled_thread = match &kind {
            PendingCaptureKind::McpShare { thread_id, .. }
            | PendingCaptureKind::McpZoom { thread_id, .. }
            | PendingCaptureKind::PostInput { thread_id, .. } => thread_id.clone(),
            PendingCaptureKind::SendAttach { send, .. } => send.thread_id.clone(),
        };
        if !matches!(kind, PendingCaptureKind::McpZoom { .. }) {
            self.drop_thread_capture_sessions(&cancelled_thread);
        }
        match kind {
            PendingCaptureKind::McpShare {
                peer_id, answer_share, ..
            }
            | PendingCaptureKind::McpZoom {
                peer_id, answer_share, ..
            } => {
                if let Some(ctx) = answer_share {
                    let had_waiting = if let Some(waiting) = self.share_cards().take(&ctx.request_id) {
                        // Cancelling the act does not undo the person's share answer already received.
                        let answered = self.share_cards().answered(waiting, &ctx.answer);
                        effects.broadcasts.push(answered);
                        true
                    } else {
                        false
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: if had_waiting {
                            ok_reply()
                        } else {
                            error_reply_for_request(ErrorCode::Cancelled, reason, &ctx.request_id)
                        },
                        subscribe: None,
                    });
                    if had_waiting {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: mcp_result(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                } else {
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result(false, reason.to_string(), None),
                        subscribe: None,
                    });
                }
            }
            PendingCaptureKind::PostInput {
                peer_id,
                thread_id,
                turn,
                subagent_id,
                op,
                answer_share,
                ..
            } => {
                if let Some(ctx) = answer_share {
                    let had_waiting = if let Some(waiting) = self.share_cards().take(&ctx.request_id) {
                        effects.broadcasts.extend(self.record_input_act(
                            &thread_id,
                            turn,
                            subagent_id.as_deref(),
                            &op,
                            false,
                            Some(reason),
                        ));
                        // Cancelling the act does not undo the person's share answer already received.
                        let answered = self.share_cards().answered(waiting, &ctx.answer);
                        effects.broadcasts.push(answered);
                        true
                    } else {
                        false
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: if had_waiting {
                            ok_reply()
                        } else {
                            error_reply_for_request(ErrorCode::Cancelled, reason, &ctx.request_id)
                        },
                        subscribe: None,
                    });
                    if had_waiting {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: mcp_result(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                } else {
                    effects.broadcasts.extend(self.record_input_act(
                        &thread_id,
                        turn,
                        subagent_id.as_deref(),
                        &op,
                        false,
                        Some(reason),
                    ));
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result(false, reason.to_string(), None),
                        subscribe: None,
                    });
                }
            }
            PendingCaptureKind::SendAttach { send, .. } => {
                effects.replies.push(PeerReply {
                    peer_id: send.client.peer_id,
                    message: error_reply(ErrorCode::Cancelled, reason).for_draft(send.request.draft_key),
                    subscribe: None,
                });
            }
        }
    }

    /// Notes what a capture gave the harness. A picture of a window the
    /// thread opened waits for the act that shows it. Any other is a share.
    fn capture_shown(
        &mut self,
        site: CaptureSite<'_>,
        kind: &str,
        own: bool,
        audit: ShareAudit,
        text: &str,
        image: Option<&McpImageBlock>,
    ) {
        let data = image.map(|image| image.data.as_str());
        let waits = Waits {
            subagent: site.subagent_id.map(str::to_owned),
            capture: data
                .filter(|_| own)
                .map(|data| self.hold_capture(site, data.to_owned())),
            of_input: false,
        };
        self.share_cards()
            .captured_shown(site.thread_id, kind, audit, text, data, waits);
    }

    fn complete_mcp_share_capture(
        &mut self,
        site: CaptureSite<'_>,
        share: ShareCaptureTarget<'_>,
        answer_share: Option<AnswerShareCtx>,
        res: Result<CaptureOutcome, FulcrumError>,
        effects: &mut Effects,
    ) {
        let CaptureSite {
            peer_id,
            thread_id,
            turn,
            subagent_id,
        } = site;
        let ShareCaptureTarget { tool, kind, target } = share;
        let now = unix_now();
        if let Some(ctx) = answer_share {
            match res {
                Ok(outcome) => {
                    let own = matches!(&outcome, CaptureOutcome::Captured(cap) if cap.owned);
                    let (text, image, audit) = match outcome {
                        CaptureOutcome::Captured(cap) => {
                            if kind == SHARE_KIND_WINDOW {
                                self.share_cards().captured(thread_id, &cap.target, &cap);
                            }
                            format_mcp_capture(cap, now)
                        }
                        CaptureOutcome::Unchanged(unchanged) => format_mcp_unchanged(unchanged, now),
                    };
                    if let Some(waiting) = self.share_cards().take(&ctx.request_id) {
                        self.capture_shown(site, kind, own, audit, &text, image.as_ref());
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result(true, text, image),
                            subscribe: None,
                        });
                        effects
                            .broadcasts
                            .push(self.share_cards().answered(waiting, &ctx.answer));
                        effects.replies.push(PeerReply {
                            peer_id: ctx.shell_peer_id,
                            message: ok_reply(),
                            subscribe: None,
                        });
                    }
                }
                Err(FulcrumError::NotShared) => {
                    effects
                        .broadcasts
                        .extend(self.share_cards().restore_answer(&ctx.request_id));
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_reply_for_request(
                            ErrorCode::NotShared,
                            "Fulcrum has no active share for this thread; approve it in the Agent's surface first.",
                            &ctx.request_id,
                        ),
                        subscribe: None,
                    });
                }
                // Post-answer capture failure does not undo the person's share answer or grant.
                Err(err) => {
                    let text = act_failed_text(kind, false, err);
                    let message = match self
                        .share_cards()
                        .answered_after_failed_act(&ctx.request_id, &ctx.answer, text)
                    {
                        Some(answered) => {
                            effects.broadcasts.push(answered);
                            ok_reply()
                        }
                        None => error_reply_for_request(
                            ErrorCode::NoRequest,
                            "That share request no longer waits.",
                            &ctx.request_id,
                        ),
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message,
                        subscribe: None,
                    });
                }
            }
            return;
        }

        match res {
            Ok(outcome) => {
                let own = matches!(&outcome, CaptureOutcome::Captured(cap) if cap.owned);
                let (text, image, audit) = match outcome {
                    CaptureOutcome::Captured(cap) => {
                        if kind == SHARE_KIND_WINDOW {
                            self.share_cards().captured(thread_id, &cap.target, &cap);
                        }
                        format_mcp_capture(cap, now)
                    }
                    CaptureOutcome::Unchanged(unchanged) => format_mcp_unchanged(unchanged, now),
                };
                self.capture_shown(site, kind, own, audit, &text, image.as_ref());
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(true, text, image),
                    subscribe: None,
                });
            }
            Err(FulcrumError::Locked) => {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(false, share_locked_message(kind).to_string(), None),
                    subscribe: None,
                });
            }
            Err(
                FulcrumError::NotFound(msg)
                | FulcrumError::NotVisible(msg)
                | FulcrumError::InUse(msg)
                | FulcrumError::SteppedIn(msg)
                | FulcrumError::Stopped(msg)
                | FulcrumError::InvalidRequest(msg),
            ) => {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(false, msg, None),
                    subscribe: None,
                });
            }
            Err(FulcrumError::Unavailable(msg)) => {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(false, share_unavailable_message(kind, &msg), None),
                    subscribe: None,
                });
            }
            Err(FulcrumError::NotShared) => {
                if !self.peers.has_surface() {
                    let what = share_kind_noun(kind);
                    let ask_what = match kind {
                        SHARE_KIND_WINDOW => "share that window",
                        SHARE_KIND_DISPLAY => "share that display",
                        _ => "share the clipboard",
                    };
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result(
                            false,
                            format!(
                                "The {what} is not shared with this thread and no Agent's surface is attached. Ask the person to open the Agent's surface and {ask_what}."
                            ),
                            None,
                        ),
                        subscribe: None,
                    });
                    return;
                }
                let label = self.resolve_share_request_label(thread_id, kind, Some(target.as_str()));
                let id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: id.clone(),
                    kind: kind.to_string(),
                    target: Some(target.clone()),
                    label,
                    hears: None,
                    desktop_sound: false,
                    state: ShareRequestState::Waiting,
                    answer: None,
                };
                self.share_cards().hold(WaitingShare {
                    id,
                    peer_id,
                    thread_id: thread_id.to_string(),
                    turn,
                    subagent_id: subagent_id.map(str::to_owned),
                    kind: kind.to_string(),
                    target: Some(target),
                    tool: tool.to_string(),
                    input_op: None,
                    record: record.clone(),
                    created_at: Instant::now(),
                    resolving: false,
                });
                effects.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event(thread_id, turn, &record),
                });
            }
        }
    }

    fn complete_mcp_zoom_capture(
        &mut self,
        site: CaptureSite<'_>,
        id: String,
        region: ZoomRegion,
        answer_share: Option<AnswerShareCtx>,
        res: Result<CaptureOutcome, FulcrumError>,
        effects: &mut Effects,
    ) {
        let CaptureSite {
            peer_id,
            thread_id,
            turn,
            subagent_id,
        } = site;
        let ZoomRegion { x, y, width, height } = region;
        let res = res.and_then(|outcome| match outcome {
            CaptureOutcome::Captured(cap) => Ok(cap),
            CaptureOutcome::Unchanged(_) => Err(FulcrumError::Unavailable(
                "Zoom capture unexpectedly reported unchanged.".to_string(),
            )),
        });
        let now = unix_now();
        if let Some(ctx) = answer_share {
            match res {
                Ok(cap) => {
                    let own = cap.owned;
                    let (base_text, image, audit) = format_mcp_capture(cap, now);
                    let text = format!("Zoomed region ({x}, {y}, {width}x{height}): {base_text}");
                    if let Some(waiting) = self.share_cards().take(&ctx.request_id) {
                        self.capture_shown(site, SHARE_KIND_WINDOW, own, audit, &text, image.as_ref());
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result(true, text, image),
                            subscribe: None,
                        });
                        effects
                            .broadcasts
                            .push(self.share_cards().answered(waiting, &ctx.answer));
                        effects.replies.push(PeerReply {
                            peer_id: ctx.shell_peer_id,
                            message: ok_reply(),
                            subscribe: None,
                        });
                    }
                }
                Err(FulcrumError::NotShared) => {
                    effects
                        .broadcasts
                        .extend(self.share_cards().restore_answer(&ctx.request_id));
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_reply_for_request(
                            ErrorCode::NotShared,
                            "Fulcrum has no active capture or use share for this thread; answer the share card in the Agent's surface first.",
                            &ctx.request_id,
                        ),
                        subscribe: None,
                    });
                }
                Err(err) => {
                    let msg = format_input_refusal(&err, SHARE_KIND_WINDOW, true);
                    if let Some(waiting) = self.share_cards().take(&ctx.request_id) {
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result(false, msg, None),
                            subscribe: None,
                        });
                        effects
                            .broadcasts
                            .push(self.share_cards().answered(waiting, &ctx.answer));
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: ok_reply(),
                        subscribe: None,
                    });
                }
            }
            return;
        }

        match res {
            Ok(cap) => {
                let own = cap.owned;
                let (base_text, image, audit) = format_mcp_capture(cap, now);
                let text = format!("Zoomed region ({x}, {y}, {width}x{height}): {base_text}");
                self.capture_shown(site, SHARE_KIND_WINDOW, own, audit, &text, image.as_ref());
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(true, text, image),
                    subscribe: None,
                });
            }
            Err(FulcrumError::NotShared) => {
                if !self.peers.has_surface() {
                    let msg = format_input_refusal(&FulcrumError::NotShared, SHARE_KIND_WINDOW, false);
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result(false, msg, None),
                        subscribe: None,
                    });
                    return;
                }
                let label = self.resolve_share_request_label(thread_id, SHARE_KIND_WINDOW, Some(id.as_str()));
                let req_id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: req_id.clone(),
                    kind: SHARE_KIND_WINDOW.to_string(),
                    target: Some(id.clone()),
                    label,
                    hears: None,
                    desktop_sound: false,
                    state: ShareRequestState::Waiting,
                    answer: None,
                };
                self.share_cards().hold(WaitingShare {
                    id: req_id,
                    peer_id,
                    thread_id: thread_id.to_string(),
                    turn,
                    subagent_id: subagent_id.map(str::to_owned),
                    kind: SHARE_KIND_WINDOW.to_string(),
                    target: Some(id.clone()),
                    tool: crate::mcp::TOOL_ZOOM.to_string(),
                    input_op: Some(PendingInputOp::Zoom {
                        id,
                        x,
                        y,
                        width,
                        height,
                    }),
                    record: record.clone(),
                    created_at: Instant::now(),
                    resolving: false,
                });
                effects.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event(thread_id, turn, &record),
                });
            }
            Err(err) => {
                let msg = format_input_refusal(&err, SHARE_KIND_WINDOW, true);
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result(false, msg, None),
                    subscribe: None,
                });
            }
        }
    }
}

fn send_attach_capture_error(share_kind: &str, err: FulcrumError) -> RequestOutcome {
    let is_display = share_kind_is_of_display(share_kind);
    match err {
        FulcrumError::Locked => error_outcome(
            ErrorCode::Locked,
            if is_display {
                "The desktop is locked; displays cannot be captured or used right now."
            } else {
                "The desktop is locked; windows cannot be captured or used right now."
            },
        ),
        FulcrumError::NotShared => error_outcome(
            ErrorCode::NotShared,
            if is_display {
                "Fulcrum has no active share for that display."
            } else {
                "Fulcrum has no active share for that window."
            },
        ),
        FulcrumError::NotFound(_) => error_outcome(
            ErrorCode::ShareFailed,
            if is_display {
                "The shared display is no longer connected."
            } else {
                "The shared window is no longer open."
            },
        ),
        FulcrumError::NotVisible(msg) => error_outcome(
            ErrorCode::ShareFailed,
            &if is_display {
                "The shared display is not currently visible.".to_string()
            } else {
                format!("That window cannot be captured right now: {msg}")
            },
        ),
        FulcrumError::InUse(msg)
        | FulcrumError::SteppedIn(msg)
        | FulcrumError::Stopped(msg)
        | FulcrumError::InvalidRequest(msg)
        | FulcrumError::Unavailable(msg) => error_outcome(
            ErrorCode::ShareFailed,
            &if is_display {
                format!("Could not capture the shared display: {msg}")
            } else {
                format!("Could not capture the shared window: {msg}")
            },
        ),
    }
}

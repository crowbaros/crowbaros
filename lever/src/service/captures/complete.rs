use super::super::Service;
use super::super::ops::SendOrigin;
use super::super::shares::{
    AttachedShareImage, PendingInputOp, WaitingShare, act_failed_text, format_input_refusal, format_mcp_capture,
    format_mcp_unchanged, mcp_result_json, share_kind_noun, share_locked_message, share_unavailable_message,
};
use super::super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, error_json, error_json_for_request, error_outcome,
    share_request_event_json, unix_now,
};
use super::coordinator::{AnswerShareCtx, PendingCaptureKind};
use super::{CaptureSite, PostInputOutcome, ShareCaptureTarget, ZoomRegion};
use crate::fulcrum::FulcrumError;
use crate::harness::PromptImage;
use crate::log::Log;
use crate::sys;
use crate::wayland::{CaptureOutcome, CaptureTarget};
use crowbar_protocol::lever::{ShareAudit, ShareRequestWire};
use serde_json::{Value, json};
use std::time::Instant;

impl Service {
    /// Drains completed off-loop Wayland captures from [`CaptureWorker`] and
    /// finishes the waiting MCP tool calls, inline Share resolutions, or
    /// `send` requests.
    pub fn on_capture_ready(&mut self, log: &mut Log) -> Effects {
        let completions = match self.captures.worker.as_ref() {
            Some(worker) => worker.drain(),
            None => return Effects::default(),
        };
        let mut effects = Effects::default();
        for comp in completions {
            let Some(pending) = self.captures.pending.remove(&comp.id) else {
                continue;
            };
            self.release_ephemeral_sockets(&pending.ephemeral_socket_ids);
            if let Some(reason) = pending.cancelled_reason {
                self.finish_cancelled_capture(pending.kind, &reason, &mut effects);
                continue;
            }
            match pending.kind {
                PendingCaptureKind::McpShare {
                    peer_id,
                    thread_id,
                    turn,
                    tool,
                    kind,
                    target,
                    answer_share,
                } => {
                    let capture_target = if kind == "display" {
                        CaptureTarget::Display { name: target.clone() }
                    } else {
                        CaptureTarget::Window { id: target.clone() }
                    };
                    let res = comp
                        .results
                        .into_iter()
                        .next()
                        .map(|r| r.result)
                        .unwrap_or_else(|| Err(FulcrumError::Unavailable("Missing capture result.".to_string())))
                        .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e));
                    self.complete_mcp_share_capture(
                        CaptureSite {
                            peer_id,
                            thread_id: &thread_id,
                            turn,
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
                        .map(|r| r.result)
                        .unwrap_or_else(|| Err(FulcrumError::Unavailable("Missing capture result.".to_string())))
                        .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e));
                    self.complete_mcp_zoom_capture(
                        CaptureSite {
                            peer_id,
                            thread_id: &thread_id,
                            turn,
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
                        .map(|r| r.result)
                        .unwrap_or_else(|| Err(FulcrumError::Unavailable("Missing capture result.".to_string())))
                        .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e));
                    let outcome = self.finish_post_input_immediately(
                        CaptureSite {
                            peer_id,
                            thread_id: &thread_id,
                            turn,
                        },
                        PostInputOutcome { subagent_id, op, drawn },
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
                    peer_id,
                    is_person,
                    value,
                    from_queue,
                    thread_id,
                    mut pre_attached,
                    visual_shares,
                    lifts_hold,
                } => {
                    let now = unix_now();
                    let mut failed_outcome: Option<RequestOutcome> = None;
                    for (share, item) in visual_shares.iter().zip(comp.results) {
                        let target = share.target.as_deref().unwrap_or("");
                        let capture_target = match share.kind.as_str() {
                            "display" | "use_display" => CaptureTarget::Display {
                                name: target.to_string(),
                            },
                            _ => CaptureTarget::Window { id: target.to_string() },
                        };
                        match item
                            .result
                            .map_err(|e| self.reclassify_if_not_shared(&thread_id, &capture_target, e))
                        {
                            Ok(CaptureOutcome::Captured(cap)) => {
                                let is_display = matches!(share.kind.as_str(), "display" | "use_display");
                                if !is_display {
                                    self.turns.remember_window_capture(&thread_id, &cap.target, &cap);
                                }
                                pre_attached.images.push(AttachedShareImage {
                                    kind: if is_display {
                                        "display".to_string()
                                    } else {
                                        "window".to_string()
                                    },
                                    use_share: matches!(share.kind.as_str(), "use_window" | "use_display"),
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
                    let outcome = if let Some(err_outcome) = failed_outcome {
                        // Drop baselines cached earlier in this batch because the message was never sent.
                        self.drop_thread_capture_sessions(&thread_id);
                        err_outcome
                    } else {
                        let mut out = self.send_message_with_shares_and_thread(
                            SendOrigin {
                                peer_id,
                                is_person,
                                from_queue,
                            },
                            &value,
                            Some(pre_attached),
                            Some(thread_id.clone()),
                            log,
                        );
                        if out
                            .reply
                            .as_ref()
                            .is_some_and(|r| r.get("reply").and_then(Value::as_str) == Some("error"))
                        {
                            self.drop_thread_capture_sessions(&thread_id);
                        }
                        if lifts_hold {
                            out = self.lift_holds_on_message(out, log);
                        }
                        out
                    };
                    effects.broadcasts.extend(outcome.broadcasts);
                    if let Some(reply) = outcome.reply {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: reply,
                            subscribe: outcome.subscribe,
                        });
                    }
                }
            }
        }
        effects.replies.extend(self.take_peer_replies());
        effects
            .broadcasts
            .extend(std::mem::take(&mut self.pending_peer_broadcasts));
        self.refresh_idle_timers();
        effects
    }

    fn finish_cancelled_capture(&mut self, kind: PendingCaptureKind, reason: &str, effects: &mut Effects) {
        // Drop cached baselines because the worker may have cached a frame the harness never received.
        let cancelled_thread = match &kind {
            PendingCaptureKind::McpShare { thread_id, .. }
            | PendingCaptureKind::McpZoom { thread_id, .. }
            | PendingCaptureKind::PostInput { thread_id, .. }
            | PendingCaptureKind::SendAttach { thread_id, .. } => thread_id.clone(),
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
                    let had_waiting = if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        // Cancelling the act does not undo the person's share answer already received.
                        let answered = self.answered_card_event(waiting, &ctx.answer);
                        effects.broadcasts.push(answered);
                        true
                    } else {
                        false
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: if had_waiting {
                            json!({ "reply": "ok" })
                        } else {
                            error_json_for_request("cancelled", reason, &ctx.request_id)
                        },
                        subscribe: None,
                    });
                    if had_waiting {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: mcp_result_json(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                } else {
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result_json(false, reason.to_string(), None),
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
                    let had_waiting = if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        effects.broadcasts.extend(self.record_input_act(
                            &thread_id,
                            turn,
                            subagent_id.as_deref(),
                            &op,
                            false,
                            Some(reason),
                        ));
                        // Cancelling the act does not undo the person's share answer already received.
                        let answered = self.answered_card_event(waiting, &ctx.answer);
                        effects.broadcasts.push(answered);
                        true
                    } else {
                        false
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: if had_waiting {
                            json!({ "reply": "ok" })
                        } else {
                            error_json_for_request("cancelled", reason, &ctx.request_id)
                        },
                        subscribe: None,
                    });
                    if had_waiting {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: mcp_result_json(false, reason.to_string(), None),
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
                        message: mcp_result_json(false, reason.to_string(), None),
                        subscribe: None,
                    });
                }
            }
            PendingCaptureKind::SendAttach { peer_id, .. } => {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: error_json("cancelled", reason),
                    subscribe: None,
                });
            }
        }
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
        } = site;
        let ShareCaptureTarget { tool, kind, target } = share;
        let now = unix_now();
        if let Some(ctx) = answer_share {
            match res {
                Ok(outcome) => {
                    let (text, image, audit) = match outcome {
                        CaptureOutcome::Captured(cap) => {
                            if kind == "window" {
                                self.turns.remember_window_capture(thread_id, &cap.target, &cap);
                            }
                            format_mcp_capture(cap, now)
                        }
                        CaptureOutcome::Unchanged(unchanged) => format_mcp_unchanged(unchanged, now),
                    };
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        let extra_payload = image.as_ref().map(|img| img.data.as_str());
                        self.turns
                            .record_share_audit(thread_id, kind, audit, Some(text.as_str()), extra_payload);
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(true, text, image),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "answered".to_string();
                        record.answer = Some(ctx.answer);
                        self.turns.heard_from(thread_id);
                        effects.broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        });
                        effects.replies.push(PeerReply {
                            peer_id: ctx.shell_peer_id,
                            message: json!({ "reply": "ok" }),
                            subscribe: None,
                        });
                    }
                }
                Err(FulcrumError::NotShared) => {
                    if let Some(waiting) = self.turns.waiting_shares.get_mut(&ctx.request_id) {
                        waiting.resolving = false;
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_json_for_request(
                            "not-shared",
                            "Fulcrum has no active share for this thread; approve it in the Agent's surface first.",
                            &ctx.request_id,
                        ),
                        subscribe: None,
                    });
                }
                // Post-answer capture failure does not undo the person's share answer or grant.
                Err(err) => {
                    let text = act_failed_text(kind, false, err);
                    let message = match self.answer_card_after_failed_act(&ctx.request_id, &ctx.answer, text) {
                        Some(answered) => {
                            effects.broadcasts.push(answered);
                            json!({ "reply": "ok" })
                        }
                        None => {
                            error_json_for_request("no-request", "That share request no longer waits.", &ctx.request_id)
                        }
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
                let (text, image, audit) = match outcome {
                    CaptureOutcome::Captured(cap) => {
                        if kind == "window" {
                            self.turns.remember_window_capture(thread_id, &cap.target, &cap);
                        }
                        format_mcp_capture(cap, now)
                    }
                    CaptureOutcome::Unchanged(unchanged) => format_mcp_unchanged(unchanged, now),
                };
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, kind, audit, Some(text.as_str()), extra_payload);
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result_json(true, text, image),
                    subscribe: None,
                });
            }
            Err(FulcrumError::Locked) => {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result_json(false, share_locked_message(kind).to_string(), None),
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
                    message: mcp_result_json(false, msg, None),
                    subscribe: None,
                });
            }
            Err(FulcrumError::Unavailable(msg)) => {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result_json(false, share_unavailable_message(kind, &msg), None),
                    subscribe: None,
                });
            }
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let what = share_kind_noun(kind);
                    let ask_what = match kind {
                        "window" => "share that window",
                        "display" => "share that display",
                        _ => "share the clipboard",
                    };
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result_json(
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
                    state: "waiting".to_string(),
                    answer: None,
                };
                self.turns.waiting_shares.insert(
                    id.clone(),
                    WaitingShare {
                        id,
                        peer_id,
                        thread_id: thread_id.to_string(),
                        turn,
                        subagent_id: None,
                        kind: kind.to_string(),
                        target: Some(target),
                        tool: tool.to_string(),
                        input_op: None,
                        record: record.clone(),
                        created_at: Instant::now(),
                        resolving: false,
                    },
                );
                effects.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event_json(thread_id, turn, &record),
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
                    let (base_text, image, audit) = format_mcp_capture(cap, now);
                    let text = format!("Zoomed region ({x}, {y}, {width}x{height}): {base_text}");
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        let extra_payload = image.as_ref().map(|img| img.data.as_str());
                        self.turns
                            .record_share_audit(thread_id, "window", audit, Some(text.as_str()), extra_payload);
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(true, text, image),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "answered".to_string();
                        record.answer = Some(ctx.answer);
                        self.turns.heard_from(thread_id);
                        effects.broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        });
                        effects.replies.push(PeerReply {
                            peer_id: ctx.shell_peer_id,
                            message: json!({ "reply": "ok" }),
                            subscribe: None,
                        });
                    }
                }
                Err(FulcrumError::NotShared) => {
                    if let Some(waiting) = self.turns.waiting_shares.get_mut(&ctx.request_id) {
                        waiting.resolving = false;
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_json_for_request(
                            "not-shared",
                            "Fulcrum has no active capture or use share for this thread; answer the share card in the Agent's surface first.",
                            &ctx.request_id,
                        ),
                        subscribe: None,
                    });
                }
                Err(err) => {
                    let msg = format_input_refusal(&err, "window", true);
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(false, msg, None),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "answered".to_string();
                        record.answer = Some(ctx.answer);
                        self.turns.heard_from(thread_id);
                        effects.broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        });
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: json!({ "reply": "ok" }),
                        subscribe: None,
                    });
                }
            }
            return;
        }

        match res {
            Ok(cap) => {
                let (base_text, image, audit) = format_mcp_capture(cap, now);
                let text = format!("Zoomed region ({x}, {y}, {width}x{height}): {base_text}");
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, "window", audit, Some(text.as_str()), extra_payload);
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result_json(true, text, image),
                    subscribe: None,
                });
            }
            Err(FulcrumError::NotShared) => {
                if self.surface_peers.is_empty() {
                    let msg = format_input_refusal(&FulcrumError::NotShared, "window", false);
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: mcp_result_json(false, msg, None),
                        subscribe: None,
                    });
                    return;
                }
                let label = self.resolve_share_request_label(thread_id, "window", Some(id.as_str()));
                let req_id = format!("sh-{}", sys::random_hex(6));
                let record = ShareRequestWire {
                    id: req_id.clone(),
                    kind: "window".to_string(),
                    target: Some(id.clone()),
                    label,
                    state: "waiting".to_string(),
                    answer: None,
                };
                self.turns.waiting_shares.insert(
                    req_id.clone(),
                    WaitingShare {
                        id: req_id,
                        peer_id,
                        thread_id: thread_id.to_string(),
                        turn,
                        subagent_id: None,
                        kind: "window".to_string(),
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
                    },
                );
                effects.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event_json(thread_id, turn, &record),
                });
            }
            Err(err) => {
                let msg = format_input_refusal(&err, "window", true);
                effects.replies.push(PeerReply {
                    peer_id,
                    message: mcp_result_json(false, msg, None),
                    subscribe: None,
                });
            }
        }
    }
}

fn send_attach_capture_error(share_kind: &str, err: FulcrumError) -> RequestOutcome {
    let is_display = matches!(share_kind, "display" | "use_display");
    match err {
        FulcrumError::Locked => error_outcome(
            "locked",
            if is_display {
                "The desktop is locked; displays cannot be captured or used right now."
            } else {
                "The desktop is locked; windows cannot be captured or used right now."
            },
        ),
        FulcrumError::NotShared => error_outcome(
            "not-shared",
            if is_display {
                "Fulcrum has no active share for that display."
            } else {
                "Fulcrum has no active share for that window."
            },
        ),
        FulcrumError::NotFound(_) => error_outcome(
            "share-failed",
            if is_display {
                "The shared display is no longer connected."
            } else {
                "The shared window is no longer open."
            },
        ),
        FulcrumError::NotVisible(msg) => error_outcome(
            "share-failed",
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
            "share-failed",
            &if is_display {
                format!("Could not capture the shared display: {msg}")
            } else {
                format!("Could not capture the shared window: {msg}")
            },
        ),
    }
}

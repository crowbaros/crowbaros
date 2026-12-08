use super::super::Service;
use super::super::coords::map_capture_rect;
use super::super::decode::SendRequest;
use super::super::ops::SendOrigin;
use super::super::shares::{
    AnswerShareCtx, AttachedSharePayload, CaptureSite, PostInputOutcome, VisualCaptureRequest, ZoomRegion,
    act_failed_text, describe_input_done, format_input_refusal, format_mcp_capture, format_mcp_unchanged,
    normalize_window_id, share_locked_message, share_unavailable_message,
};
use super::super::wire::{
    Broadcast, PeerReply, RequestOutcome, error_outcome, error_outcome_for_request, mcp_result, ok_reply,
    share_request_event, unix_now,
};
use super::coordinator::{PendingCapture, PendingCaptureKind};
use crate::fulcrum::{self, DesktopContext, FulcrumError};
use crate::wayland::{CaptureOutcome, CaptureSpec, CaptureTarget, DamageMode, LogicalCrop};
use crowbar_protocol::lever::{ErrorCode, SendShare, ShareRequestState};
use std::path::PathBuf;

impl Service {
    /// Drops any cached damage-tracking capture sessions for `thread_id`
    /// without destroying the thread's Wayland socket (called on harness
    /// session resets, stopped/failed turns, cancelled captures, or failed
    /// `SendAttach` deliveries so the Model never gets a false `"unchanged"`
    /// reply for an image it never received).
    pub(in super::super) fn drop_thread_capture_sessions(&self, thread_id: &str) {
        if let Some(path) = self
            .fulcrum_wayland
            .as_ref()
            .and_then(|mgr| mgr.thread_socket_path(thread_id))
        {
            self.captures.drop_socket(path);
        }
    }

    fn prepare_capture_sockets(
        &mut self,
        thread_id: &str,
        alias: Option<&str>,
    ) -> Result<(PathBuf, Option<PathBuf>, Vec<u32>), FulcrumError> {
        let Some(mgr) = self.fulcrum_wayland.as_mut() else {
            return Err(FulcrumError::Unavailable(
                "Fulcrum's Wayland socket is not configured.".to_string(),
            ));
        };
        let primary_res = mgr
            .ensure_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT)
            .map_err(FulcrumError::Unavailable);
        let mut ephemeral = Vec::new();
        let alias_path = if primary_res.is_ok()
            && let Some(alias_key) = alias.filter(|a| *a != thread_id)
        {
            match mgr.create_ephemeral_socket(alias_key, fulcrum::SNAPSHOT_TIMEOUT) {
                Ok((id, path)) => {
                    ephemeral.push(id);
                    Some(path)
                }
                Err(_) => None,
            }
        } else {
            None
        };
        self.sync_fulcrum_wayland_generation();
        let primary = primary_res?;
        Ok((primary, alias_path, ephemeral))
    }

    pub(super) fn release_ephemeral_sockets(&mut self, ids: &[u32]) {
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            for &id in ids {
                mgr.destroy_ephemeral_socket(id);
            }
        }
        self.sync_fulcrum_wayland_generation();
    }

    fn fetch_capture_snapshot(&mut self) -> Option<DesktopContext> {
        self.fetch_fulcrum_snapshot()
    }

    pub(super) fn reclassify_if_not_shared(
        &mut self,
        thread_id: &str,
        target: &CaptureTarget,
        err: FulcrumError,
    ) -> FulcrumError {
        if err != FulcrumError::NotShared {
            return err;
        }
        let Some(ctx) = self.fetch_capture_snapshot() else {
            return err;
        };
        // A window this thread opened needs no share: never a share card.
        if let Some(own) = crate::wayland::owned_window_refusal(target, &ctx, Some(thread_id)) {
            return own;
        }
        if ctx.locked {
            return FulcrumError::Locked;
        }
        match target {
            CaptureTarget::Window { id } => {
                let norm = normalize_window_id(id);
                match ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm) {
                    None => FulcrumError::NotFound(format!("No open window with ID {id}.")),
                    Some(w) if w.rect.as_ref().is_some_and(|r| r.width <= 0 || r.height <= 0) => {
                        FulcrumError::NotVisible("Window has no visible area.".to_string())
                    }
                    Some(_) => FulcrumError::NotShared,
                }
            }
            CaptureTarget::Display { name } => {
                if !ctx.displays.iter().any(|d| d.name == *name) {
                    FulcrumError::NotFound(format!("No connected display named {name}."))
                } else {
                    FulcrumError::NotShared
                }
            }
        }
    }

    fn submit_capture_job(
        &mut self,
        specs: Vec<CaptureSpec>,
        kind: PendingCaptureKind,
        ephemeral_socket_ids: Vec<u32>,
    ) -> Result<(), String> {
        let worker = match self.captures.ensure_worker() {
            Ok(w) => w,
            Err(e) => {
                self.release_ephemeral_sockets(&ephemeral_socket_ids);
                return Err(e);
            }
        };
        let Some(id) = worker.submit(specs) else {
            self.release_ephemeral_sockets(&ephemeral_socket_ids);
            return Err("Capture worker channel closed.".to_string());
        };
        self.captures.pending.insert(
            id,
            PendingCapture {
                kind,
                ephemeral_socket_ids,
                cancelled_reason: None,
            },
        );
        Ok(())
    }

    /// Starts an asynchronous Wayland capture for MCP `capture_window`,
    /// `capture_display`, or `capture` (either initial tool call or
    /// `answer-share` resolution).
    pub(in super::super) fn start_mcp_visual_capture(
        &mut self,
        site: CaptureSite<'_>,
        req: VisualCaptureRequest<'_>,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let CaptureSite {
            peer_id,
            thread_id,
            turn,
        } = site;
        let VisualCaptureRequest {
            tool,
            kind,
            target,
            fresh,
        } = req;
        let alias = self.turns.pending_share_alias(thread_id).cloned();
        let (socket_path, alias_socket_path, ephemeral) =
            match self.prepare_capture_sockets(thread_id, alias.as_deref()) {
                Ok(s) => s,
                Err(err) => return self.immediate_mcp_share_error(kind, &target, err, answer_share),
            };
        let snapshot = self.fetch_capture_snapshot();
        let capture_target = if kind == "display" {
            CaptureTarget::Display { name: target.clone() }
        } else {
            CaptureTarget::Window { id: target.clone() }
        };
        let damage_mode = if fresh || answer_share.is_some() {
            DamageMode::FreshBaseline
        } else {
            DamageMode::ReuseIfUnchanged
        };
        let spec = CaptureSpec {
            socket_path,
            alias_socket_path,
            target: capture_target,
            crop: None,
            timeout: fulcrum::SHARE_READ_TIMEOUT,
            snapshot,
            damage_mode,
            thread: Some(thread_id.to_string()),
        };
        if let Err(err) = self.submit_capture_job(
            vec![spec],
            PendingCaptureKind::McpShare {
                peer_id,
                thread_id: thread_id.to_string(),
                turn,
                tool: tool.to_string(),
                kind: kind.to_string(),
                target: target.clone(),
                answer_share: answer_share.clone(),
            },
            ephemeral,
        ) {
            return self.immediate_mcp_share_error(kind, &target, FulcrumError::Unavailable(err), answer_share);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn immediate_mcp_share_error(
        &mut self,
        kind: &str,
        _target: &str,
        err: FulcrumError,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        if let Some(ctx) = answer_share {
            let msg = act_failed_text(kind, false, err);
            if let Some(answered) = self.answer_card_after_failed_act(&ctx.request_id, &ctx.answer, msg) {
                return RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts: vec![answered],
                };
            }
            return error_outcome_for_request(
                ErrorCode::NoRequest,
                "That share request no longer waits.",
                &ctx.request_id,
            );
        }
        let msg = match err {
            FulcrumError::Locked => share_locked_message(kind).to_string(),
            FulcrumError::Unavailable(m) => share_unavailable_message(kind, &m),
            FulcrumError::NotFound(m)
            | FulcrumError::NotVisible(m)
            | FulcrumError::InUse(m)
            | FulcrumError::SteppedIn(m)
            | FulcrumError::Stopped(m)
            | FulcrumError::InvalidRequest(m) => m,
            FulcrumError::NotShared => "Not shared.".to_string(),
        };
        RequestOutcome {
            reply: Some(mcp_result(false, msg, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Starts an asynchronous Wayland capture + client-side native-resolution
    /// crop for MCP `zoom`.
    pub(in super::super) fn start_mcp_zoom_capture(
        &mut self,
        site: CaptureSite<'_>,
        id: String,
        region: ZoomRegion,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let CaptureSite {
            peer_id,
            thread_id,
            turn,
        } = site;
        let ZoomRegion { x, y, width, height } = region;
        let coords = self.turns.last_window_capture(thread_id, &id);
        let (mapped, c) = match (map_capture_rect(&id, x, y, width, height, coords), coords) {
            (Ok(mapped), Some(c)) => (mapped, c),
            (Err(msg), _) => {
                if let Some(ctx) = answer_share {
                    if let Some(waiting) = self.turns.take_waiting_share(&ctx.request_id) {
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result(false, msg, None),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = ShareRequestState::Answered;
                        record.answer = Some(ctx.answer);
                        self.turns.heard_from(thread_id);
                        return RequestOutcome {
                            reply: Some(ok_reply()),
                            subscribe: None,
                            broadcasts: vec![Broadcast {
                                thread_id: thread_id.to_string(),
                                message: share_request_event(thread_id, turn, &record),
                            }],
                        };
                    }
                    return error_outcome_for_request(
                        ErrorCode::NoRequest,
                        "That share request no longer waits.",
                        &ctx.request_id,
                    );
                }
                return RequestOutcome {
                    reply: Some(mcp_result(false, msg, None)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                };
            }
            (Ok(_), None) => {
                return error_outcome(
                    ErrorCode::InvalidRequest,
                    &format!("No capture is cached for window {id}; call capture first."),
                );
            }
        };
        let snapshot = self.fetch_capture_snapshot();
        // Use Fulcrum's live logical bounds so a post-capture resize refuses out-of-bounds crops cleanly.
        let norm_id = normalize_window_id(&id);
        let (live_logical_w, live_logical_h) = snapshot
            .as_ref()
            .and_then(|snap| {
                snap.windows
                    .iter()
                    .find(|w| normalize_window_id(&w.id) == norm_id)
                    .and_then(|w| {
                        let r = w.rect.as_ref()?;
                        (r.width > 0 && r.height > 0).then_some((r.width as u32, r.height as u32))
                    })
            })
            .unwrap_or((c.logical_width, c.logical_height));
        if mapped.0 < 0
            || mapped.1 < 0
            || mapped.2 <= 0
            || mapped.3 <= 0
            || i64::from(mapped.0) + i64::from(mapped.2) > i64::from(live_logical_w)
            || i64::from(mapped.1) + i64::from(mapped.3) > i64::from(live_logical_h)
        {
            let msg = format!(
                "Requested zoom region ({}, {}, {}x{}) is outside window {}'s current {}x{} bounds. Capture the window again first.",
                mapped.0, mapped.1, mapped.2, mapped.3, id, live_logical_w, live_logical_h
            );
            if let Some(ctx) = answer_share {
                if let Some(waiting) = self.turns.take_waiting_share(&ctx.request_id) {
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result(false, msg, None),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = ShareRequestState::Answered;
                    record.answer = Some(ctx.answer);
                    self.turns.heard_from(thread_id);
                    return RequestOutcome {
                        reply: Some(ok_reply()),
                        subscribe: None,
                        broadcasts: vec![Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event(thread_id, turn, &record),
                        }],
                    };
                }
                return error_outcome_for_request(
                    ErrorCode::NoRequest,
                    "That share request no longer waits.",
                    &ctx.request_id,
                );
            }
            return RequestOutcome {
                reply: Some(mcp_result(false, msg, None)),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        let crop = LogicalCrop {
            x: mapped.0,
            y: mapped.1,
            width: mapped.2,
            height: mapped.3,
            logical_width: live_logical_w,
            logical_height: live_logical_h,
        };
        let alias = self.turns.pending_share_alias(thread_id).cloned();
        let (socket_path, alias_socket_path, ephemeral) =
            match self.prepare_capture_sockets(thread_id, alias.as_deref()) {
                Ok(s) => s,
                Err(err) => return self.immediate_zoom_error(thread_id, turn, err, answer_share),
            };
        let spec = CaptureSpec {
            socket_path,
            alias_socket_path,
            target: CaptureTarget::Window { id: id.clone() },
            crop: Some(crop),
            timeout: fulcrum::SHARE_READ_TIMEOUT,
            snapshot,
            damage_mode: DamageMode::OneShot,
            thread: Some(thread_id.to_string()),
        };
        if let Err(err) = self.submit_capture_job(
            vec![spec],
            PendingCaptureKind::McpZoom {
                peer_id,
                thread_id: thread_id.to_string(),
                turn,
                id,
                x,
                y,
                width,
                height,
                answer_share: answer_share.clone(),
            },
            ephemeral,
        ) {
            return self.immediate_zoom_error(thread_id, turn, FulcrumError::Unavailable(err), answer_share);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    fn immediate_zoom_error(
        &mut self,
        thread_id: &str,
        turn: u64,
        err: FulcrumError,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let msg = format_input_refusal(&err, "window", true);
        if let Some(ctx) = answer_share {
            if let Some(waiting) = self.turns.take_waiting_share(&ctx.request_id) {
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result(false, msg, None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = ShareRequestState::Answered;
                record.answer = Some(ctx.answer);
                self.turns.heard_from(thread_id);
                return RequestOutcome {
                    reply: Some(ok_reply()),
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event(thread_id, turn, &record),
                    }],
                };
            }
            return error_outcome_for_request(
                ErrorCode::NoRequest,
                "That share request no longer waits.",
                &ctx.request_id,
            );
        }
        RequestOutcome {
            reply: Some(mcp_result(false, msg, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Starts an asynchronous post-wait Wayland capture after an input op with
    /// `capture: true` completed on Fulcrum's JSON socket.
    pub(in super::super) fn start_post_input_capture(
        &mut self,
        site: CaptureSite<'_>,
        post: PostInputOutcome,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let CaptureSite {
            peer_id,
            thread_id,
            turn,
        } = site;
        let alias = self.turns.pending_share_alias(thread_id).cloned();
        let (socket_path, alias_socket_path, ephemeral) =
            match self.prepare_capture_sockets(thread_id, alias.as_deref()) {
                Ok(s) => s,
                Err(err) => {
                    return self.finish_post_input_immediately(site, post, Err(err), answer_share);
                }
            };
        let snapshot = self.fetch_capture_snapshot();
        let spec = CaptureSpec {
            socket_path,
            alias_socket_path,
            target: CaptureTarget::Window {
                id: post.op.window_id().to_string(),
            },
            crop: None,
            timeout: fulcrum::SHARE_READ_TIMEOUT,
            snapshot,
            damage_mode: DamageMode::ReuseIfUnchanged,
            thread: Some(thread_id.to_string()),
        };
        if let Err(err) = self.submit_capture_job(
            vec![spec],
            PendingCaptureKind::PostInput {
                peer_id,
                thread_id: thread_id.to_string(),
                turn,
                subagent_id: post.subagent_id.clone(),
                op: post.op.clone(),
                drawn: post.drawn,
                answer_share: answer_share.clone(),
            },
            ephemeral,
        ) {
            return self.finish_post_input_immediately(site, post, Err(FulcrumError::Unavailable(err)), answer_share);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn finish_post_input_immediately(
        &mut self,
        site: CaptureSite<'_>,
        post: PostInputOutcome,
        cap_res: Result<CaptureOutcome, FulcrumError>,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let CaptureSite {
            peer_id: _peer_id,
            thread_id,
            turn,
        } = site;
        let PostInputOutcome { subagent_id, op, drawn } = post;
        let summary = describe_input_done(&op, drawn);
        let (ok, text, image) = match cap_res {
            Ok(CaptureOutcome::Captured(cap)) => {
                self.turns.remember_window_capture(thread_id, &cap.target, &cap);
                let (cap_text, image, audit) = format_mcp_capture(cap, unix_now());
                let full_text = format!("{summary} {cap_text}");
                let extra_payload = image.as_ref().map(|img| img.data.as_str());
                self.turns
                    .record_share_audit(thread_id, "window", audit, Some(full_text.as_str()), extra_payload);
                (true, full_text, image)
            }
            Ok(CaptureOutcome::Unchanged(unchanged)) => {
                let (cap_text, image, audit) = format_mcp_unchanged(unchanged, unix_now());
                let full_text = format!("{summary} {cap_text}");
                self.turns
                    .record_share_audit(thread_id, "window", audit, Some(full_text.as_str()), None);
                (true, full_text, image)
            }
            Err(FulcrumError::Locked) => (false, format_input_refusal(&FulcrumError::Locked, "window", true), None),
            Err(err) => {
                let note = format_input_refusal(&err, "window", true);
                (true, format!("{summary} (Capture skipped: {note})"), None)
            }
        };
        let mut broadcasts = self.record_input_act(
            thread_id,
            turn,
            subagent_id.as_deref(),
            &op,
            ok,
            (!ok).then_some(text.as_str()),
        );
        if let Some(ctx) = answer_share {
            if let Some(waiting) = self.turns.take_waiting_share(&ctx.request_id) {
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result(ok, text, image),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = ShareRequestState::Answered;
                record.answer = Some(ctx.answer);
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
            return error_outcome_for_request(
                ErrorCode::NoRequest,
                "That share request no longer waits.",
                &ctx.request_id,
            );
        }
        RequestOutcome {
            reply: Some(mcp_result(ok, text, image)),
            subscribe: None,
            broadcasts,
        }
    }

    /// Starts off-loop Wayland captures for visual shares attached to a `send`,
    /// `steer`, or `queue` request. Clipboard shares (if any) are already
    /// populated in `pre_attached`.
    pub(in super::super) fn start_send_visual_captures(
        &mut self,
        origin: SendOrigin,
        request: SendRequest,
        thread_id: String,
        pre_attached: AttachedSharePayload,
        visual_shares: Vec<SendShare>,
    ) -> RequestOutcome {
        let SendOrigin {
            peer_id,
            is_person,
            from_queue,
        } = origin;
        if self.fulcrum_wayland.is_none() {
            return error_outcome(
                ErrorCode::ShareFailed,
                "Could not capture the attached share: Fulcrum's Wayland socket is not configured.",
            );
        }
        let snapshot = self.fetch_capture_snapshot();
        let thread_exists = self.store.thread_meta(&thread_id).ok().flatten().is_some();
        let mut specs = Vec::with_capacity(visual_shares.len());
        let mut ephemeral = Vec::new();
        for share in &visual_shares {
            let fulcrum_key = share.share_thread.as_deref().unwrap_or(&thread_id);
            let is_thread_socket = fulcrum_key == thread_id && thread_exists;
            let sock_path = if is_thread_socket {
                let Some(wayland) = self.fulcrum_wayland.as_mut() else {
                    self.release_ephemeral_sockets(&ephemeral);
                    return error_outcome(
                        ErrorCode::ShareFailed,
                        "Could not capture the attached share: Fulcrum's Wayland socket is not configured.",
                    );
                };
                let res = wayland.ensure_thread_socket(&thread_id, fulcrum::SNAPSHOT_TIMEOUT);
                self.sync_fulcrum_wayland_generation();
                match res {
                    Ok(p) => p,
                    Err(e) => {
                        self.release_ephemeral_sockets(&ephemeral);
                        return error_outcome(
                            ErrorCode::ShareFailed,
                            &format!("Could not capture the shared target: {e}"),
                        );
                    }
                }
            } else {
                let Some(wayland) = self.fulcrum_wayland.as_mut() else {
                    self.release_ephemeral_sockets(&ephemeral);
                    return error_outcome(
                        ErrorCode::ShareFailed,
                        "Could not capture the attached share: Fulcrum's Wayland socket is not configured.",
                    );
                };
                let res = wayland.create_ephemeral_socket(fulcrum_key, fulcrum::SNAPSHOT_TIMEOUT);
                self.sync_fulcrum_wayland_generation();
                match res {
                    Ok((id, p)) => {
                        ephemeral.push(id);
                        p
                    }
                    Err(e) => {
                        self.release_ephemeral_sockets(&ephemeral);
                        return error_outcome(
                            ErrorCode::ShareFailed,
                            &format!("Could not capture the shared target: {e}"),
                        );
                    }
                }
            };
            let target = share.target.as_deref().unwrap_or("").to_string();
            let capture_target = match share.kind.as_str() {
                "display" | "use_display" => CaptureTarget::Display { name: target },
                _ => CaptureTarget::Window { id: target },
            };
            specs.push(CaptureSpec {
                socket_path: sock_path,
                alias_socket_path: None,
                target: capture_target,
                crop: None,
                timeout: fulcrum::SHARE_READ_TIMEOUT,
                snapshot: snapshot.clone(),
                damage_mode: if is_thread_socket {
                    DamageMode::FreshBaseline
                } else {
                    DamageMode::OneShot
                },
                thread: Some(fulcrum_key.to_string()),
            });
        }
        let lifts_hold = !from_queue && !self.request_from_thread();
        if let Err(err) = self.submit_capture_job(
            specs,
            PendingCaptureKind::SendAttach {
                peer_id,
                is_person,
                request,
                from_queue,
                thread_id,
                pre_attached,
                visual_shares,
                lifts_hold,
            },
            ephemeral,
        ) {
            return error_outcome(
                ErrorCode::ShareFailed,
                &format!("Could not capture the attached share: {err}"),
            );
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }
}

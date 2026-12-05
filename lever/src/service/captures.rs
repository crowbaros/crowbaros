//! Off-loop Wayland capture coordination for Lever (CrowbarOS #531).
//!
//! All visual captures (`capture_window`, `capture_display`, `capture`, `zoom`,
//! attached visual shares on `send`/`steer`/`queue`, and post-wait captures on
//! input tools) run on [`CaptureWorker`]'s background thread over the thread's
//! own Fulcrum Wayland socket (`ext-image-copy-capture-v1`), scaling and PNG-
//! encoding off Lever's `poll(2)` loop and waking Lever through a non-blocking
//! pipe.

use super::Service;
use super::shares::{
    AttachedShareImage, AttachedSharePayload, PendingInputOp, WaitingShare, describe_input_done, format_input_refusal,
    format_mcp_capture, format_mcp_unchanged, mcp_result_json, normalize_window_id, share_kind_noun,
    share_locked_message, share_unavailable_message,
};
use super::turns::map_capture_rect;
use super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, error_outcome, error_outcome_for_request, share_request_event_json,
    unix_now,
};
use crate::fulcrum::{self, DesktopContext, FulcrumError};
use crate::harness::PromptImage;
use crate::log::Log;
use crate::sys;
use crate::wayland::{CaptureOutcome, CaptureSpec, CaptureTarget, CaptureWorker, DamageMode, LogicalCrop};
use crowbar_ipc::protocol::{SendShare, ShareAudit, ShareRequestWire};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::Instant;

/// Context retained when an inline Share card's `answer-share` kicked off an
/// asynchronous capture job on [`CaptureWorker`].
#[derive(Debug, Clone)]
pub(super) struct AnswerShareCtx {
    pub(super) shell_peer_id: u64,
    pub(super) request_id: String,
    pub(super) answer: String,
}

pub(super) enum PendingCaptureKind {
    McpShare {
        peer_id: u64,
        thread_id: String,
        turn: u64,
        tool: String,
        kind: String,
        target: String,
        answer_share: Option<AnswerShareCtx>,
    },
    McpZoom {
        peer_id: u64,
        thread_id: String,
        turn: u64,
        id: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        answer_share: Option<AnswerShareCtx>,
    },
    PostInput {
        peer_id: u64,
        thread_id: String,
        turn: u64,
        subagent_id: Option<String>,
        op: PendingInputOp,
        drawn: bool,
        answer_share: Option<AnswerShareCtx>,
    },
    SendAttach {
        peer_id: u64,
        is_person: bool,
        value: Value,
        from_queue: bool,
        thread_id: String,
        pre_attached: AttachedSharePayload,
        visual_shares: Vec<SendShare>,
        /// The person sent it, not a thread: once it goes with its capture,
        /// it lifts the hold a Stop put on the thread's waits (ADR 0058).
        lifts_hold: bool,
    },
}

struct PendingCapture {
    kind: PendingCaptureKind,
    ephemeral_socket_ids: Vec<u32>,
    cancelled_reason: Option<String>,
}

impl PendingCapture {
    fn thread_id(&self) -> &str {
        match &self.kind {
            PendingCaptureKind::McpShare { thread_id, .. }
            | PendingCaptureKind::McpZoom { thread_id, .. }
            | PendingCaptureKind::PostInput { thread_id, .. }
            | PendingCaptureKind::SendAttach { thread_id, .. } => thread_id,
        }
    }

    fn turn(&self) -> Option<u64> {
        match &self.kind {
            PendingCaptureKind::McpShare { turn, .. }
            | PendingCaptureKind::McpZoom { turn, .. }
            | PendingCaptureKind::PostInput { turn, .. } => Some(*turn),
            PendingCaptureKind::SendAttach { .. } => None,
        }
    }

    fn owns_peer(&self, peer_id: u64) -> bool {
        match &self.kind {
            PendingCaptureKind::McpShare {
                peer_id: p,
                answer_share,
                ..
            }
            | PendingCaptureKind::McpZoom {
                peer_id: p,
                answer_share,
                ..
            }
            | PendingCaptureKind::PostInput {
                peer_id: p,
                answer_share,
                ..
            } => *p == peer_id || answer_share.as_ref().is_some_and(|a| a.shell_peer_id == peer_id),
            PendingCaptureKind::SendAttach { peer_id: p, .. } => *p == peer_id,
        }
    }
}

/// Owns the off-loop [`CaptureWorker`] and the map of in-flight capture jobs.
#[derive(Default)]
pub(super) struct CaptureCoordinator {
    worker: Option<CaptureWorker>,
    pending: HashMap<u64, PendingCapture>,
}

impl CaptureCoordinator {
    pub(super) fn ensure_worker(&mut self) -> Result<&CaptureWorker, String> {
        if self.worker.is_none() {
            self.worker = Some(CaptureWorker::start()?);
        }
        Ok(self.worker.as_ref().expect("worker initialized"))
    }

    pub(super) fn fd(&self) -> Option<RawFd> {
        self.worker.as_ref().map(CaptureWorker::fd)
    }

    pub(super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.pending
            .values()
            .any(|p| p.cancelled_reason.is_none() && p.thread_id() == thread_id)
    }

    pub(super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.pending
            .values()
            .any(|p| p.cancelled_reason.is_none() && p.thread_id() == thread_id && p.turn() == Some(turn))
    }

    pub(super) fn cancel_for_thread(&mut self, thread_id: &str, reason: &str) {
        self.cancel_for_turn(thread_id, None, reason);
    }

    /// Cancels pending off-loop capture jobs for `thread_id`. When `turn` is
    /// `Some(t)`, cancels MCP/post-input captures belonging to turn `t`. When
    /// `turn` is `None`, cancels every pending job for `thread_id`, including
    /// pre-send `SendAttach` captures.
    pub(super) fn cancel_for_turn(&mut self, thread_id: &str, turn: Option<u64>, reason: &str) {
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none()
                && job.thread_id() == thread_id
                && turn.is_none_or(|t| job.turn() == Some(t))
            {
                job.cancelled_reason = Some(reason.to_string());
            }
        }
    }

    /// Cancels pending off-loop capture jobs for a person-requested Stop on
    /// `thread_id`: cancels captures for `requested_turn` (or all turns if
    /// `None`) AND any pre-send `SendAttach` captures (`turn == None`) so
    /// nothing runs after the person said stop.
    pub(super) fn cancel_for_stop(&mut self, thread_id: &str, requested_turn: Option<u64>, reason: &str) {
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none()
                && job.thread_id() == thread_id
                && requested_turn.is_none_or(|t| job.turn().is_none() || job.turn() == Some(t))
            {
                job.cancelled_reason = Some(reason.to_string());
            }
        }
    }

    pub(super) fn pending_thread_ids(&self) -> Vec<String> {
        self.pending
            .values()
            .filter(|p| p.cancelled_reason.is_none())
            .map(|p| p.thread_id().to_string())
            .collect()
    }

    pub(super) fn cancel_for_peer(&mut self, peer_id: u64, reason: &str) {
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none() && job.owns_peer(peer_id) {
                job.cancelled_reason = Some(reason.to_string());
            }
        }
    }

    pub(super) fn drop_socket(&self, socket_path: PathBuf) {
        if let Some(worker) = self.worker.as_ref() {
            worker.drop_socket(socket_path);
        }
    }

    pub(super) fn clear_sessions(&self) {
        if let Some(worker) = self.worker.as_ref() {
            worker.clear_sessions();
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.worker = None;
        self.pending.clear();
    }
}

impl Service {
    /// Drops any cached damage-tracking capture sessions for `thread_id`
    /// without destroying the thread's Wayland socket (called on harness
    /// session resets, stopped/failed turns, cancelled captures, or failed
    /// `SendAttach` deliveries so the Model never gets a false `"unchanged"`
    /// reply for an image it never received).
    pub(super) fn drop_thread_capture_sessions(&self, thread_id: &str) {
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

    fn release_ephemeral_sockets(&mut self, ids: &[u32]) {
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

    fn reclassify_if_not_shared(&mut self, thread_id: &str, target: &CaptureTarget, err: FulcrumError) -> FulcrumError {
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
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_mcp_visual_capture(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        tool: &str,
        kind: &str,
        target: String,
        fresh: bool,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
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
            if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                let msg = match &err {
                    FulcrumError::Locked => share_locked_message(kind).to_string(),
                    FulcrumError::Unavailable(m) => share_unavailable_message(kind, m),
                    FulcrumError::NotFound(m)
                    | FulcrumError::NotVisible(m)
                    | FulcrumError::InUse(m)
                    | FulcrumError::SteppedIn(m)
                    | FulcrumError::Stopped(m)
                    | FulcrumError::InvalidRequest(m) => m.clone(),
                    FulcrumError::NotShared => "Not shared.".to_string(),
                };
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, msg.clone(), None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "withdrawn".to_string();
                let mut outcome = error_outcome_for_request("unavailable", &msg, &ctx.request_id);
                outcome.broadcasts.push(Broadcast {
                    thread_id: waiting.thread_id.clone(),
                    message: share_request_event_json(&waiting.thread_id, waiting.turn, &record),
                });
                return outcome;
            }
            return error_outcome_for_request("no-request", "That share request no longer waits.", &ctx.request_id);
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
            reply: Some(mcp_result_json(false, msg, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Starts an asynchronous Wayland capture + client-side native-resolution
    /// crop for MCP `zoom`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_mcp_zoom_capture(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        id: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let coords = self.turns.last_window_capture(thread_id, &id);
        let mapped = match map_capture_rect(&id, x, y, width, height, coords) {
            Ok(crop) => crop,
            Err(msg) => {
                if let Some(ctx) = answer_share {
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(false, msg, None),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "answered".to_string();
                        record.answer = Some(ctx.answer);
                        self.turns.heard_from(thread_id);
                        return RequestOutcome {
                            reply: Some(json!({ "reply": "ok" })),
                            subscribe: None,
                            broadcasts: vec![Broadcast {
                                thread_id: thread_id.to_string(),
                                message: share_request_event_json(thread_id, turn, &record),
                            }],
                        };
                    }
                    return error_outcome_for_request(
                        "no-request",
                        "That share request no longer waits.",
                        &ctx.request_id,
                    );
                }
                return RequestOutcome {
                    reply: Some(mcp_result_json(false, msg, None)),
                    subscribe: None,
                    broadcasts: Vec::new(),
                };
            }
        };
        let c = coords.expect("map_capture_rect requires coords");
        let snapshot = self.fetch_capture_snapshot();
        // Prefer the window's live logical dimensions from Fulcrum's snapshot
        // so a resize since the last capture cannot silently crop the wrong
        // region; refuse cleanly if the crop now falls outside the live bounds.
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
                if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: waiting.peer_id,
                        message: mcp_result_json(false, msg, None),
                        subscribe: None,
                    });
                    let mut record = waiting.record;
                    record.state = "answered".to_string();
                    record.answer = Some(ctx.answer);
                    self.turns.heard_from(thread_id);
                    return RequestOutcome {
                        reply: Some(json!({ "reply": "ok" })),
                        subscribe: None,
                        broadcasts: vec![Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        }],
                    };
                }
                return error_outcome_for_request("no-request", "That share request no longer waits.", &ctx.request_id);
            }
            return RequestOutcome {
                reply: Some(mcp_result_json(false, msg, None)),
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
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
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
            if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(false, msg, None),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "answered".to_string();
                record.answer = Some(ctx.answer);
                self.turns.heard_from(thread_id);
                return RequestOutcome {
                    reply: Some(json!({ "reply": "ok" })),
                    subscribe: None,
                    broadcasts: vec![Broadcast {
                        thread_id: thread_id.to_string(),
                        message: share_request_event_json(thread_id, turn, &record),
                    }],
                };
            }
            return error_outcome_for_request("no-request", "That share request no longer waits.", &ctx.request_id);
        }
        RequestOutcome {
            reply: Some(mcp_result_json(false, msg, None)),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Starts an asynchronous post-wait Wayland capture after an input op with
    /// `capture: true` completed on Fulcrum's JSON socket.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_post_input_capture(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        op: PendingInputOp,
        drawn: bool,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();
        let (socket_path, alias_socket_path, ephemeral) =
            match self.prepare_capture_sockets(thread_id, alias.as_deref()) {
                Ok(s) => s,
                Err(err) => {
                    return self.finish_post_input_immediately(
                        peer_id,
                        thread_id,
                        turn,
                        subagent_id,
                        op,
                        drawn,
                        Err(err),
                        answer_share,
                    );
                }
            };
        let snapshot = self.fetch_capture_snapshot();
        let spec = CaptureSpec {
            socket_path,
            alias_socket_path,
            target: CaptureTarget::Window {
                id: op.window_id().to_string(),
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
                subagent_id: subagent_id.clone(),
                op: op.clone(),
                drawn,
                answer_share: answer_share.clone(),
            },
            ephemeral,
        ) {
            return self.finish_post_input_immediately(
                peer_id,
                thread_id,
                turn,
                subagent_id,
                op,
                drawn,
                Err(FulcrumError::Unavailable(err)),
                answer_share,
            );
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_post_input_immediately(
        &mut self,
        _peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        op: PendingInputOp,
        drawn: bool,
        cap_res: Result<CaptureOutcome, FulcrumError>,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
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
            if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                self.pending_peer_replies.push(PeerReply {
                    peer_id: waiting.peer_id,
                    message: mcp_result_json(ok, text, image),
                    subscribe: None,
                });
                let mut record = waiting.record;
                record.state = "answered".to_string();
                record.answer = Some(ctx.answer);
                self.turns.heard_from(thread_id);
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: share_request_event_json(thread_id, turn, &record),
                });
                return RequestOutcome {
                    reply: Some(json!({ "reply": "ok" })),
                    subscribe: None,
                    broadcasts,
                };
            }
            return error_outcome_for_request("no-request", "That share request no longer waits.", &ctx.request_id);
        }
        RequestOutcome {
            reply: Some(mcp_result_json(ok, text, image)),
            subscribe: None,
            broadcasts,
        }
    }

    /// Starts off-loop Wayland captures for visual shares attached to a `send`,
    /// `steer`, or `queue` request. Clipboard shares (if any) are already
    /// populated in `pre_attached`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start_send_visual_captures(
        &mut self,
        peer_id: u64,
        is_person: bool,
        value: Value,
        from_queue: bool,
        thread_id: String,
        pre_attached: AttachedSharePayload,
        visual_shares: Vec<SendShare>,
    ) -> RequestOutcome {
        if self.fulcrum_wayland.is_none() {
            return error_outcome(
                "share-failed",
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
                let res = self
                    .fulcrum_wayland
                    .as_mut()
                    .unwrap()
                    .ensure_thread_socket(&thread_id, fulcrum::SNAPSHOT_TIMEOUT);
                self.sync_fulcrum_wayland_generation();
                match res {
                    Ok(p) => p,
                    Err(e) => {
                        self.release_ephemeral_sockets(&ephemeral);
                        return error_outcome("share-failed", &format!("Could not capture the shared target: {e}"));
                    }
                }
            } else {
                let res = self
                    .fulcrum_wayland
                    .as_mut()
                    .unwrap()
                    .create_ephemeral_socket(fulcrum_key, fulcrum::SNAPSHOT_TIMEOUT);
                self.sync_fulcrum_wayland_generation();
                match res {
                    Ok((id, p)) => {
                        ephemeral.push(id);
                        p
                    }
                    Err(e) => {
                        self.release_ephemeral_sockets(&ephemeral);
                        return error_outcome("share-failed", &format!("Could not capture the shared target: {e}"));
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
                value,
                from_queue,
                thread_id,
                pre_attached,
                visual_shares,
                lifts_hold,
            },
            ephemeral,
        ) {
            return error_outcome("share-failed", &format!("Could not capture the attached share: {err}"));
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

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
                        peer_id,
                        &thread_id,
                        turn,
                        &tool,
                        &kind,
                        target,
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
                        peer_id,
                        &thread_id,
                        turn,
                        id,
                        x,
                        y,
                        width,
                        height,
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
                        peer_id,
                        &thread_id,
                        turn,
                        subagent_id,
                        op,
                        drawn,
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
                        // Drop any cached baselines established earlier in this batch
                        // because the message and its attached images were never sent.
                        self.drop_thread_capture_sessions(&thread_id);
                        err_outcome
                    } else {
                        let mut out = self.send_message_with_shares_and_thread(
                            peer_id,
                            is_person,
                            &value,
                            from_queue,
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
                        // The person's message went, with its capture: it lifts
                        // the hold a Stop put on the thread's waits (ADR 0058).
                        // One that never goes lifts nothing.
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
        // The worker may have already captured and cached a baseline frame that
        // will never reach the harness; drop this thread's cached sessions so the
        // next capture does not falsely reply "unchanged".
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
                    let had_waiting = if let Some(mut waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        waiting.record.state = "withdrawn".to_string();
                        effects.broadcasts.push(Broadcast {
                            thread_id: waiting.thread_id.clone(),
                            message: share_request_event_json(&waiting.thread_id, waiting.turn, &waiting.record),
                        });
                        true
                    } else {
                        false
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_outcome_for_request("cancelled", reason, &ctx.request_id)
                            .reply
                            .unwrap(),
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
                    let had_waiting = if let Some(mut waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        effects.broadcasts.extend(self.record_input_act(
                            &thread_id,
                            turn,
                            subagent_id.as_deref(),
                            &op,
                            false,
                            Some(reason),
                        ));
                        waiting.record.state = "withdrawn".to_string();
                        effects.broadcasts.push(Broadcast {
                            thread_id: waiting.thread_id.clone(),
                            message: share_request_event_json(&waiting.thread_id, waiting.turn, &waiting.record),
                        });
                        true
                    } else {
                        false
                    };
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_outcome_for_request("cancelled", reason, &ctx.request_id)
                            .reply
                            .unwrap(),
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
                    message: error_outcome("cancelled", reason).reply.unwrap(),
                    subscribe: None,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_mcp_share_capture(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        tool: &str,
        kind: &str,
        target: String,
        answer_share: Option<AnswerShareCtx>,
        res: Result<CaptureOutcome, FulcrumError>,
        effects: &mut Effects,
    ) {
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
                        message: error_outcome_for_request(
                            "not-shared",
                            "Fulcrum has no active share for this thread; approve it in the Agent's surface first.",
                            &ctx.request_id,
                        )
                        .reply
                        .unwrap(),
                        subscribe: None,
                    });
                }
                Err(FulcrumError::NotFound(msg)) | Err(FulcrumError::NotVisible(msg)) => {
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(false, msg.clone(), None),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "withdrawn".to_string();
                        effects.broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        });
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_outcome_for_request("not-found", &msg, &ctx.request_id)
                            .reply
                            .unwrap(),
                        subscribe: None,
                    });
                }
                Err(FulcrumError::Locked) => {
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(false, share_locked_message(kind).to_string(), None),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "withdrawn".to_string();
                        effects.broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        });
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_outcome_for_request("locked", "The desktop is locked.", &ctx.request_id)
                            .reply
                            .unwrap(),
                        subscribe: None,
                    });
                }
                Err(FulcrumError::InUse(msg))
                | Err(FulcrumError::SteppedIn(msg))
                | Err(FulcrumError::Stopped(msg))
                | Err(FulcrumError::InvalidRequest(msg))
                | Err(FulcrumError::Unavailable(msg)) => {
                    if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        effects.replies.push(PeerReply {
                            peer_id: waiting.peer_id,
                            message: mcp_result_json(false, share_unavailable_message(kind, &msg), None),
                            subscribe: None,
                        });
                        let mut record = waiting.record;
                        record.state = "withdrawn".to_string();
                        effects.broadcasts.push(Broadcast {
                            thread_id: thread_id.to_string(),
                            message: share_request_event_json(thread_id, turn, &record),
                        });
                    }
                    effects.replies.push(PeerReply {
                        peer_id: ctx.shell_peer_id,
                        message: error_outcome_for_request("unavailable", &msg, &ctx.request_id)
                            .reply
                            .unwrap(),
                        subscribe: None,
                    });
                }
            }
            return;
        }

        // Initial MCP tool call (not from answer-share).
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
            Err(FulcrumError::NotFound(msg))
            | Err(FulcrumError::NotVisible(msg))
            | Err(FulcrumError::InUse(msg))
            | Err(FulcrumError::SteppedIn(msg))
            | Err(FulcrumError::Stopped(msg))
            | Err(FulcrumError::InvalidRequest(msg)) => {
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

    #[allow(clippy::too_many_arguments)]
    fn complete_mcp_zoom_capture(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        id: String,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        answer_share: Option<AnswerShareCtx>,
        res: Result<CaptureOutcome, FulcrumError>,
        effects: &mut Effects,
    ) {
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
                        message: error_outcome_for_request(
                            "not-shared",
                            "Fulcrum has no active capture or use share for this thread; answer the share card in the Agent's surface first.",
                            &ctx.request_id,
                        )
                        .reply
                        .unwrap(),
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

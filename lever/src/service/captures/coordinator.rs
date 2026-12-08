use super::super::decode::SendRequest;
use super::super::shares::{AttachedSharePayload, PendingInputOp};
use crate::wayland::CaptureWorker;
use crowbar_protocol::lever::SendShare;
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::PathBuf;

/// Context retained when an inline Share card's `answer-share` kicked off an
/// asynchronous capture job on [`CaptureWorker`].
#[derive(Debug, Clone)]
pub(in super::super) struct AnswerShareCtx {
    pub(in super::super) shell_peer_id: u64,
    pub(in super::super) request_id: String,
    pub(in super::super) answer: String,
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
        request: SendRequest,
        from_queue: bool,
        thread_id: String,
        pre_attached: AttachedSharePayload,
        visual_shares: Vec<SendShare>,
        /// The person sent it, not a thread: once it goes with its capture,
        /// it lifts the hold a Stop put on the thread's waits (ADR 0058).
        lifts_hold: bool,
    },
}

pub(super) struct PendingCapture {
    pub(super) kind: PendingCaptureKind,
    pub(super) ephemeral_socket_ids: Vec<u32>,
    pub(super) cancelled_reason: Option<String>,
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
pub(in super::super) struct CaptureCoordinator {
    pub(super) worker: Option<CaptureWorker>,
    pub(super) pending: HashMap<u64, PendingCapture>,
}

impl CaptureCoordinator {
    pub(in super::super) fn ensure_worker(&mut self) -> Result<&CaptureWorker, String> {
        if let Some(ref worker) = self.worker {
            return Ok(worker);
        }
        let worker = CaptureWorker::start()?;
        Ok(self.worker.insert(worker))
    }

    pub(in super::super) fn fd(&self) -> Option<RawFd> {
        self.worker.as_ref().map(CaptureWorker::fd)
    }

    pub(in super::super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.pending
            .values()
            .any(|p| p.cancelled_reason.is_none() && p.thread_id() == thread_id)
    }

    pub(in super::super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.pending
            .values()
            .any(|p| p.cancelled_reason.is_none() && p.thread_id() == thread_id && p.turn() == Some(turn))
    }

    pub(in super::super) fn cancel_for_thread(&mut self, thread_id: &str, reason: &str) {
        self.cancel_for_turn(thread_id, None, reason);
    }

    /// Cancels pending off-loop capture jobs for `thread_id`. When `turn` is
    /// `Some(t)`, cancels MCP/post-input captures belonging to turn `t`. When
    /// `turn` is `None`, cancels every pending job for `thread_id`, including
    /// pre-send `SendAttach` captures.
    pub(in super::super) fn cancel_for_turn(&mut self, thread_id: &str, turn: Option<u64>, reason: &str) {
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
    pub(in super::super) fn cancel_for_stop(&mut self, thread_id: &str, requested_turn: Option<u64>, reason: &str) {
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none()
                && job.thread_id() == thread_id
                && requested_turn.is_none_or(|t| job.turn().is_none() || job.turn() == Some(t))
            {
                job.cancelled_reason = Some(reason.to_string());
            }
        }
    }

    pub(in super::super) fn pending_thread_ids(&self) -> Vec<String> {
        self.pending
            .values()
            .filter(|p| p.cancelled_reason.is_none())
            .map(|p| p.thread_id().to_string())
            .collect()
    }

    pub(in super::super) fn cancel_for_peer(&mut self, peer_id: u64, reason: &str) {
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none() && job.owns_peer(peer_id) {
                job.cancelled_reason = Some(reason.to_string());
            }
        }
    }

    pub(in super::super) fn drop_socket(&self, socket_path: PathBuf) {
        if let Some(worker) = self.worker.as_ref() {
            worker.drop_socket(socket_path);
        }
    }

    pub(in super::super) fn clear_sessions(&self) {
        if let Some(worker) = self.worker.as_ref() {
            worker.clear_sessions();
        }
    }

    pub(in super::super) fn shutdown(&mut self) {
        self.worker = None;
        self.pending.clear();
    }
}

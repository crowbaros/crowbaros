use super::super::ops::CapturedSend;
use super::super::shares::{AnswerShareCtx, PendingInputOp};
use super::files::{
    CAPTURE_TTL, CaptureEntry, captures_dir, remove_volatile_capture_entry, write_volatile_capture_bytes,
};
use super::recordings::Recordings;
use crate::fulcrum;
use crate::runtime_dir;
use crate::wayland::{CaptureCompletion, CaptureSpec, CaptureWorker};
use crowbar_protocol::lever::{SendDelegate, SendShare};
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) enum PendingCaptureKind {
    McpShare {
        peer_id: u64,
        thread_id: String,
        turn: u64,
        subagent_id: Option<String>,
        tool: String,
        kind: String,
        target: String,
        answer_share: Option<AnswerShareCtx>,
    },
    McpZoom {
        peer_id: u64,
        thread_id: String,
        turn: u64,
        subagent_id: Option<String>,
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
        send: Box<CapturedSend>,
        visual_shares: Vec<SendShare>,
    },
}

pub(super) struct PendingCapture {
    pub(super) kind: PendingCaptureKind,
    pub(super) ephemeral_socket_ids: Vec<u32>,
    pub(super) cancelled_reason: Option<String>,
}

impl PendingCapture {
    fn cancel(&mut self, reason: &str) {
        if let PendingCaptureKind::SendAttach { send, .. } = &mut self.kind {
            send.request.secrets.clear();
        }
        self.cancelled_reason = Some(reason.to_owned());
    }

    pub(super) fn thread_id(&self) -> &str {
        match &self.kind {
            PendingCaptureKind::McpShare { thread_id, .. }
            | PendingCaptureKind::McpZoom { thread_id, .. }
            | PendingCaptureKind::PostInput { thread_id, .. } => thread_id,
            PendingCaptureKind::SendAttach { send, .. } => &send.thread_id,
        }
    }

    pub(super) fn turn(&self) -> Option<u64> {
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
            PendingCaptureKind::SendAttach { send, .. } => send.client.peer_id == peer_id,
        }
    }
}

/// Owns the off-loop [`CaptureWorker`], the map of in-flight capture jobs,
/// and the volatile capture files tracked for TTL and cleanup.
pub(in super::super) struct CaptureCoordinator {
    worker: Option<CaptureWorker>,
    pending: HashMap<u64, PendingCapture>,
    files: HashMap<String, Vec<CaptureEntry>>,
    ttl: Duration,
    recordings: Recordings,
    #[cfg(any(test, feature = "test-support"))]
    runtime_override: Option<PathBuf>,
}

impl Default for CaptureCoordinator {
    fn default() -> Self {
        Self {
            worker: None,
            pending: HashMap::new(),
            files: HashMap::new(),
            ttl: CAPTURE_TTL,
            recordings: Recordings::default(),
            #[cfg(any(test, feature = "test-support"))]
            runtime_override: None,
        }
    }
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

    /// The capture jobs the worker has finished since they were last taken,
    /// or `None` when no worker runs.
    pub(super) fn take_finished(&self) -> Option<Vec<CaptureCompletion>> {
        self.worker.as_ref().map(CaptureWorker::drain)
    }

    /// Hands a capture job to the worker and keeps what waits on it. When
    /// the worker cannot take it, gives back why, with the sockets the job
    /// held for the caller to release.
    pub(super) fn submit(
        &mut self,
        specs: Vec<CaptureSpec>,
        kind: PendingCaptureKind,
        ephemeral_socket_ids: Vec<u32>,
    ) -> Result<(), (String, Vec<u32>)> {
        let worker = match self.ensure_worker() {
            Ok(w) => w,
            Err(e) => return Err((e, ephemeral_socket_ids)),
        };
        let Some(id) = worker.submit(specs) else {
            return Err(("Capture worker channel closed.".to_string(), ephemeral_socket_ids));
        };
        self.pending.insert(
            id,
            PendingCapture {
                kind,
                ephemeral_socket_ids,
                cancelled_reason: None,
            },
        );
        Ok(())
    }

    /// Takes what waited on the capture job `id`.
    pub(super) fn take_pending(&mut self, id: u64) -> Option<PendingCapture> {
        self.pending.remove(&id)
    }

    pub(super) fn hold_send(&mut self, id: u64, send: Box<CapturedSend>) {
        self.pending.insert(
            id,
            PendingCapture {
                kind: PendingCaptureKind::SendAttach {
                    send,
                    visual_shares: Vec::new(),
                },
                ephemeral_socket_ids: Vec::new(),
                cancelled_reason: None,
            },
        );
    }

    pub(super) fn send_delegates(&self) -> impl Iterator<Item = &SendDelegate> {
        self.pending.values().filter_map(|pending| match &pending.kind {
            PendingCaptureKind::SendAttach { send, .. } if pending.cancelled_reason.is_none() => {
                send.request.delegate.as_deref()
            }
            _ => None,
        })
    }

    fn pending_for_thread(&self, thread_id: &str) -> impl Iterator<Item = &PendingCapture> {
        self.pending
            .values()
            .filter(move |p| p.cancelled_reason.is_none() && p.thread_id() == thread_id)
    }

    pub(in super::super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.pending_for_thread(thread_id).next().is_some() || self.recordings.has_work_for_thread(thread_id)
    }

    pub(in super::super) fn has_turn_work_for_thread(&self, thread_id: &str) -> bool {
        self.pending_for_thread(thread_id).any(|p| p.turn().is_some()) || self.recordings.has_work_for_thread(thread_id)
    }

    pub(in super::super) fn attaching_to_send(&self, thread_id: &str) -> bool {
        self.pending_for_thread(thread_id).any(|p| p.turn().is_none())
    }

    pub(super) fn recordings_mut(&mut self) -> &mut Recordings {
        &mut self.recordings
    }

    pub(in super::super) fn recording_wake_fd(&self) -> Option<RawFd> {
        self.recordings.wake_fd()
    }

    pub(in super::super) fn next_recording_timeout(&self) -> Option<Duration> {
        self.recordings.next_timeout()
    }

    pub(in super::super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.pending_for_thread(thread_id).any(|p| p.turn() == Some(turn))
            || self.recordings.has_waiter_in(thread_id, turn)
    }

    pub(in super::super) fn cancel_for_thread(&mut self, thread_id: &str, reason: &str) {
        self.cancel_for_turn(thread_id, None, reason);
    }

    /// Cancels pending off-loop capture jobs for `thread_id`. When `turn` is
    /// `Some(t)`, cancels MCP/post-input captures belonging to turn `t`. When
    /// `turn` is `None`, cancels every pending job for `thread_id`, including
    /// pre-send `SendAttach` captures.
    pub(in super::super) fn cancel_for_turn(&mut self, thread_id: &str, turn: Option<u64>, reason: &str) {
        self.recordings.end_turn(thread_id, turn, reason);
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none()
                && job.thread_id() == thread_id
                && turn.is_none_or(|t| job.turn() == Some(t))
            {
                job.cancel(reason);
            }
        }
    }

    /// Cancels pending off-loop capture jobs for a person-requested Stop on
    /// `thread_id`: cancels captures for `requested_turn` (or all turns if
    /// `None`) AND any pre-send `SendAttach` captures (`turn == None`) so
    /// nothing runs after the person said stop.
    pub(in super::super) fn cancel_for_stop(&mut self, thread_id: &str, requested_turn: Option<u64>, reason: &str) {
        self.recordings.stop(thread_id, requested_turn, reason);
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none()
                && job.thread_id() == thread_id
                && requested_turn.is_none_or(|t| job.turn().is_none() || job.turn() == Some(t))
            {
                job.cancel(reason);
            }
        }
    }

    pub(in super::super) fn pending_thread_ids(&self) -> Vec<String> {
        self.pending
            .values()
            .filter(|p| p.cancelled_reason.is_none())
            .map(|p| p.thread_id().to_string())
            .chain(self.recordings.thread_ids())
            .collect()
    }

    pub(in super::super) fn cancel_for_peer(&mut self, peer_id: u64, reason: &str) {
        self.recordings.peer_gone(peer_id, reason);
        for job in self.pending.values_mut() {
            if job.cancelled_reason.is_none() && job.owns_peer(peer_id) {
                job.cancel(reason);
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

    /// Time until the next volatile capture file expires under TTL, if any.
    pub(super) fn next_file_expiry(&self) -> Option<Duration> {
        self.files
            .values()
            .flat_map(|entries| entries.iter())
            .map(|entry| self.ttl.saturating_sub(entry.created_at.elapsed()))
            .min()
    }

    /// Removes volatile capture PNG files older than the configured TTL.
    pub(super) fn sweep_expired_files(&mut self) {
        let ttl = self.ttl;
        self.files.retain(|_, entries| {
            entries.retain(|entry| {
                if entry.created_at.elapsed() >= ttl {
                    remove_volatile_capture_entry(entry);
                    false
                } else {
                    true
                }
            });
            !entries.is_empty()
        });
    }

    /// Removes volatile capture files belonging to `thread_id`.
    pub(in super::super) fn remove_files_for_thread(&mut self, thread_id: &str) {
        if let Some(entries) = self.files.remove(thread_id) {
            for entry in entries {
                remove_volatile_capture_entry(&entry);
            }
        }
    }

    fn runtime_root(&self) -> Option<PathBuf> {
        #[cfg(any(test, feature = "test-support"))]
        let overridden = self
            .runtime_override
            .as_deref()
            .and_then(runtime_dir::normalize_abs_dir);
        #[cfg(not(any(test, feature = "test-support")))]
        let overridden = None;
        overridden.or_else(|| runtime_dir::volatile_runtime_root(std::env::var_os("XDG_RUNTIME_DIR").as_deref()))
    }

    /// The folders that hold, or held, the volatile capture files.
    pub(in super::super) fn capture_folders(&self) -> Vec<PathBuf> {
        let written = self
            .files
            .values()
            .flatten()
            .map(|entry| captures_dir(&entry.runtime_root));
        let mut folders: Vec<_> = written
            .chain(self.runtime_root().as_deref().map(captures_dir))
            .collect();
        folders.sort();
        folders.dedup();
        folders
    }

    /// Writes a `0600` image file into volatile `$XDG_RUNTIME_DIR/crowbar-lever/captures/`
    /// (requiring an absolute, UID-owned, non-symlink `XDG_RUNTIME_DIR` — never
    /// falling back to disk-backed `/tmp`) for harnesses that do not advertise
    /// native `prompt_capabilities.image`.
    pub(in super::super) fn write_volatile_capture(
        &mut self,
        thread_id: &str,
        mime_type: &str,
        data_base64: &str,
    ) -> Option<PathBuf> {
        let runtime_root = self.runtime_root()?;
        let bytes = fulcrum::decode_base64(data_base64)?;
        let (path, filename) = write_volatile_capture_bytes(&runtime_root, thread_id, mime_type, &bytes)?;
        self.files.entry(thread_id.to_string()).or_default().push(CaptureEntry {
            runtime_root,
            filename,
            created_at: Instant::now(),
        });
        Some(path)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_ttl_for_test(&mut self, ttl: Duration) {
        self.ttl = ttl;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_runtime_dir_for_test(&mut self, dir: PathBuf) {
        self.runtime_override = Some(dir);
    }

    pub(in super::super) fn shutdown(&mut self) {
        self.worker = None;
        self.pending.clear();
        for (_, entries) in self.files.drain() {
            for entry in entries {
                remove_volatile_capture_entry(&entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{SendCaller, SendClient, decode::SendRequest};

    #[test]
    fn cancellation_drops_attached_values_before_a_delayed_capture_returns() {
        for action in ["stop", "close", "disconnect"] {
            let mut captures = CaptureCoordinator::default();
            let mut request = SendRequest::to_thread("t-1", "Continue").ok().unwrap();
            request
                .secrets
                .insert("Key".into(), crowbar_protocol::lever::SecretValue::new("dummy-only"));
            captures.hold_send(
                1,
                Box::new(CapturedSend {
                    client: SendClient {
                        peer_id: 7,
                        caller: SendCaller::Person,
                        from_surface: true,
                    },
                    thread_id: "t-1".into(),
                    request,
                    attached: Default::default(),
                    refused: None,
                }),
            );
            match action {
                "stop" => captures.cancel_for_stop("t-1", Some(1), action),
                "close" => captures.cancel_for_thread("t-1", action),
                _ => captures.cancel_for_peer(7, action),
            }
            let pending = captures.take_pending(1).unwrap();
            assert_eq!(pending.cancelled_reason.as_deref(), Some(action));
            let PendingCaptureKind::SendAttach { send, .. } = pending.kind else {
                unreachable!()
            };
            assert!(send.request.secrets.is_empty());
        }
    }
}

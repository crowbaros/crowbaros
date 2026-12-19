use super::PendingActions;
use crate::image_gen::{
    CancelHandle, DirectProviderSpec, HttpTimeouts, ImageGenError, ImageGenErrorKind, ValidatedImageRequest,
    execute_direct_image_generation,
};
use crate::service::wire::{PeerReply, error_reply, mcp_result};
use crate::sys;
use crowbar_protocol::lever::{ErrorCode, GenerateImageRequest, GeneratedImageResult, Reply};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const MAX_CONCURRENT_CAPABILITIES: usize = 4;
const PROVIDER_STATUS_TIMEOUT: Duration = Duration::from_secs(5);

pub(in crate::service) struct CapabilityJob {
    pub(in crate::service) peer_id: u64,
    pub(in crate::service) thread_id: Option<String>,
    pub(in crate::service) turn: Option<u64>,
    pub(in crate::service) store_dir: PathBuf,
    pub(in crate::service) spec: DirectProviderSpec,
    pub(in crate::service) request: ValidatedImageRequest,
    pub(in crate::service) timeouts: HttpTimeouts,
}

struct RunningCapability {
    job_id: u64,
    peer_id: u64,
    thread_id: Option<String>,
    turn: Option<u64>,
    request_id: String,
    cancel: Arc<CancelHandle>,
    deadline: Instant,
}

impl RunningCapability {
    fn matches_thread(&self, thread_id: &str, turn: Option<u64>) -> bool {
        self.thread_id.as_deref() == Some(thread_id) && turn.is_none_or(|t| self.turn == Some(t))
    }
}

struct CompletedCapability {
    job_id: u64,
    result: Result<GeneratedImageResult, ImageGenError>,
}

struct DeferredCapability {
    deadline: Instant,
    peer_id: u64,
    request: GenerateImageRequest,
}

pub(super) struct CapabilityWorkers {
    next_job_id: u64,
    tx: mpsc::Sender<CompletedCapability>,
    rx: mpsc::Receiver<CompletedCapability>,
    active: HashMap<u64, RunningCapability>,
    workers: Vec<std::thread::JoinHandle<()>>,
    deferred: Vec<DeferredCapability>,
}

impl Default for CapabilityWorkers {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            next_job_id: 0,
            tx,
            rx,
            active: HashMap::new(),
            workers: Vec::new(),
            deferred: Vec::new(),
        }
    }
}

impl Drop for CapabilityWorkers {
    fn drop(&mut self) {
        for entry in self.active.values() {
            entry.cancel.cancel();
        }
    }
}

impl CapabilityWorkers {
    fn check_capacity(&mut self) -> Result<(), ImageGenError> {
        self.workers.retain(|worker| !worker.is_finished());
        if self.active.len().max(self.workers.len()) + self.deferred.len() >= MAX_CONCURRENT_CAPABILITIES {
            return Err(ImageGenError::new(
                ImageGenErrorKind::Refused,
                "All image-generation workers are busy. Wait for a request to finish or cancel one.",
            ));
        }
        Ok(())
    }

    fn cancel_running(&mut self, job_id: u64) -> Option<RunningCapability> {
        if self.active.get(&job_id)?.cancel.cancel() {
            self.active.remove(&job_id)
        } else {
            None
        }
    }

    pub(super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.active.values().any(|entry| entry.matches_thread(thread_id, None))
    }

    pub(super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.active
            .values()
            .any(|entry| entry.matches_thread(thread_id, Some(turn)))
    }

    pub(super) fn active_thread_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.active.values().filter_map(|entry| entry.thread_id.clone())
    }

    pub(super) fn cancel_peer(&mut self, peer_id: u64) {
        self.deferred.retain(|entry| entry.peer_id != peer_id);
        let matching: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, entry)| entry.peer_id == peer_id)
            .map(|(id, _)| *id)
            .collect();
        for job_id in matching {
            self.cancel_running(job_id);
        }
    }

    pub(super) fn cancel_for_turn(&mut self, thread_id: &str, turn: Option<u64>, why: &str) -> Vec<PeerReply> {
        let matching: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, entry)| entry.matches_thread(thread_id, turn))
            .map(|(id, _)| *id)
            .collect();
        let mut replies = Vec::new();
        for job_id in matching {
            if let Some(entry) = self.cancel_running(job_id) {
                replies.push(PeerReply {
                    peer_id: entry.peer_id,
                    message: mcp_result(false, why.to_string(), None),
                    subscribe: None,
                });
            }
        }
        replies
    }
}

impl PendingActions {
    pub(in crate::service) fn defer_capability(
        &mut self,
        peer_id: u64,
        request: GenerateImageRequest,
    ) -> Result<(), ImageGenError> {
        self.capabilities.check_capacity()?;
        if let Some(id) = request.request_id.as_deref()
            && (self.capabilities.active.values().any(|entry| entry.request_id == id)
                || self
                    .capabilities
                    .deferred
                    .iter()
                    .any(|entry| entry.request.request_id.as_deref() == Some(id)))
        {
            return Err(ImageGenError::new(
                ImageGenErrorKind::AlreadyExists,
                format!("A capability request with id '{id}' is already running."),
            ));
        }
        self.capabilities.deferred.push(DeferredCapability {
            deadline: Instant::now() + PROVIDER_STATUS_TIMEOUT,
            peer_id,
            request,
        });
        Ok(())
    }

    pub(in crate::service) fn take_deferred_capabilities(&mut self) -> Vec<(u64, GenerateImageRequest)> {
        let now = Instant::now();
        self.capabilities
            .deferred
            .extract_if(.., |entry| entry.deadline > now)
            .map(|entry| (entry.peer_id, entry.request))
            .collect()
    }

    pub(in crate::service) fn start_image_generation(&mut self, job: CapabilityJob) -> Result<String, ImageGenError> {
        self.capabilities.check_capacity()?;

        let request_id = job
            .request
            .request_id
            .clone()
            .unwrap_or_else(|| format!("cap-{}", sys::random_hex(6)));
        if self
            .capabilities
            .active
            .values()
            .any(|entry| entry.request_id == request_id)
            || self
                .capabilities
                .deferred
                .iter()
                .any(|entry| entry.request.request_id.as_deref() == Some(request_id.as_str()))
        {
            return Err(ImageGenError::new(
                ImageGenErrorKind::AlreadyExists,
                format!("A capability request with id '{request_id}' is already running."),
            ));
        }

        let wake = self
            .wake_tx
            .as_ref()
            .and_then(|socket| socket.try_clone().ok())
            .ok_or_else(|| ImageGenError::storage("Could not initialize capability worker wake channel."))?;

        self.capabilities.next_job_id = self.capabilities.next_job_id.wrapping_add(1);
        let job_id = self.capabilities.next_job_id;
        let cancel = Arc::new(CancelHandle::new());
        let worker_cancel = Arc::clone(&cancel);
        let tx = self.capabilities.tx.clone();
        let worker_request_id = request_id.clone();
        let timeouts = job.timeouts;
        let store_dir = job.store_dir;
        let spec = job.spec;
        let request = job.request;

        let worker = std::thread::Builder::new()
            .name("capability-image".into())
            .spawn(move || {
                let result = execute_direct_image_generation(
                    Some(worker_request_id),
                    &store_dir,
                    &spec,
                    &request,
                    timeouts,
                    &worker_cancel,
                );
                let _ = tx.send(CompletedCapability { job_id, result });
                let mut w = wake;
                let _ = w.write_all(&[1]);
            })
            .map_err(|err| ImageGenError::storage(format!("Could not spawn image-generation worker: {err}")))?;

        self.capabilities.workers.push(worker);
        self.capabilities.active.insert(
            job_id,
            RunningCapability {
                job_id,
                peer_id: job.peer_id,
                thread_id: job.thread_id,
                turn: job.turn,
                request_id: request_id.clone(),
                cancel,
                deadline: Instant::now() + timeouts.total,
            },
        );
        Ok(request_id)
    }

    pub(in crate::service) fn cancel_capability(&mut self, request_id: &str) -> Option<PeerReply> {
        if let Some(pos) = self
            .capabilities
            .deferred
            .iter()
            .position(|entry| entry.request.request_id.as_deref() == Some(request_id))
        {
            let entry = self.capabilities.deferred.remove(pos);
            return Some(PeerReply {
                peer_id: entry.peer_id,
                message: error_reply(ErrorCode::Cancelled, "Image generation was cancelled."),
                subscribe: None,
            });
        }
        let job_id = self
            .capabilities
            .active
            .values()
            .find(|entry| entry.request_id == request_id)
            .map(|entry| entry.job_id)?;
        let entry = self.capabilities.cancel_running(job_id)?;
        let message = if entry.thread_id.is_some() {
            mcp_result(false, "Image generation was cancelled.".to_string(), None)
        } else {
            error_reply(ErrorCode::Cancelled, "Image generation was cancelled.")
        };
        Some(PeerReply {
            peer_id: entry.peer_id,
            message,
            subscribe: None,
        })
    }

    pub(in crate::service) fn cancel_all_capabilities(&mut self) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        for entry in std::mem::take(&mut self.capabilities.deferred) {
            replies.push(PeerReply {
                peer_id: entry.peer_id,
                message: error_reply(ErrorCode::Cancelled, "Image generation was stopped."),
                subscribe: None,
            });
        }
        let jobs: Vec<_> = self.capabilities.active.keys().copied().collect();
        for id in jobs {
            let Some(entry) = self.capabilities.cancel_running(id) else {
                continue;
            };
            let message = if entry.thread_id.is_some() {
                mcp_result(false, "Image generation was stopped.".to_string(), None)
            } else {
                error_reply(ErrorCode::Cancelled, "Image generation was stopped.")
            };
            replies.push(PeerReply {
                peer_id: entry.peer_id,
                message,
                subscribe: None,
            });
        }
        replies
    }

    pub(in crate::service) fn next_capability_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        self.capabilities
            .active
            .values()
            .filter(|entry| !entry.cancel.is_publishing())
            .map(|entry| entry.deadline)
            .chain(self.capabilities.deferred.iter().map(|entry| entry.deadline))
            .min()
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    pub(in crate::service) fn drain_capability_replies(&mut self) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        while let Ok(done) = self.capabilities.rx.try_recv() {
            let Some(entry) = self.capabilities.active.remove(&done.job_id) else {
                continue;
            };
            let message = match done.result {
                Ok(generated) => Reply::GeneratedImage(generated).into(),
                Err(err) => error_reply(err.kind.to_wire_code(), &err.message),
            };
            replies.push(PeerReply {
                peer_id: entry.peer_id,
                message,
                subscribe: None,
            });
        }

        let now = Instant::now();
        for entry in self.capabilities.deferred.extract_if(.., |entry| entry.deadline <= now) {
            replies.push(PeerReply {
                peer_id: entry.peer_id,
                message: error_reply(ErrorCode::KeyringError, "Checking Provider key status timed out."),
                subscribe: None,
            });
        }
        let expired: Vec<u64> = self
            .capabilities
            .active
            .iter()
            .filter(|(_, entry)| entry.deadline <= now)
            .map(|(job_id, _)| *job_id)
            .collect();
        for job_id in expired {
            if let Some(entry) = self.capabilities.cancel_running(job_id) {
                replies.push(PeerReply {
                    peer_id: entry.peer_id,
                    message: error_reply(ErrorCode::Error, "Image generation timed out."),
                    subscribe: None,
                });
            }
        }
        replies
    }

    pub(in crate::service) fn shutdown_capabilities(&mut self) {
        self.capabilities.deferred.clear();
        for (_, entry) in self.capabilities.active.drain() {
            entry.cancel.cancel();
        }
    }
}

#[test]
fn deferred_generation_has_a_deadline_while_provider_keys_are_busy() {
    let mut pending = PendingActions::default();
    let request = serde_json::from_value(serde_json::json!({"prompt":"A lake"})).unwrap();
    pending.defer_capability(12, request).unwrap();
    assert!(
        pending
            .next_capability_timeout()
            .is_some_and(|wait| wait <= PROVIDER_STATUS_TIMEOUT)
    );
    pending.capabilities.deferred[0].deadline = Instant::now();
    assert_eq!(pending.next_capability_timeout(), Some(Duration::ZERO));
    assert!(pending.take_deferred_capabilities().is_empty());
    let replies = pending.drain_capability_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, 12);
    assert!(pending.next_capability_timeout().is_none());
    assert!(pending.drain_capability_replies().is_empty());
}

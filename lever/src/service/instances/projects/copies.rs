use super::Service;
use crate::log::Log;
use crate::project::{ProjectError, copies};
use crate::service::wire::{PeerReply, RequestOutcome, error_outcome, error_reply, store_failed};
use crate::store::CopyLaunch;
use crowbar_protocol::lever::{CopyFolder, CreateProjectCopy, ErrorCode, LaunchThread, ProjectCopy, Reply};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const MAX_WORKERS: usize = 2;

enum Step {
    Prepared(Box<ProjectCopy>, mpsc::Sender<Result<(), ProjectError>>),
    Finished(Result<(), ProjectError>),
}

pub(in crate::service) enum CopyCompletion {
    Project(PeerReply),
    Launch(u64, Result<Box<ProjectCopy>, ProjectError>),
    RetryLaunch(u64),
}

pub(in crate::service) enum LaunchCopyJoin {
    None,
    Shared(Box<CreateProjectCopy>),
    WaitForCancel(Box<CreateProjectCopy>),
}

pub(in crate::service) struct CancelledCopy {
    pub(in crate::service) launch: Option<CopyLaunch>,
    pub(in crate::service) folder: Option<String>,
}

pub(in crate::service::instances) struct PendingCopy {
    peers: Vec<u64>,
    waiters: Vec<u64>,
    launch: Option<CopyLaunch>,
    request: CreateProjectCopy,
    cancel: Arc<AtomicBool>,
    wake: UnixStream,
    steps: mpsc::Receiver<Step>,
    deadline: Instant,
    saved: Option<Box<ProjectCopy>>,
}

impl Drop for PendingCopy {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl PendingCopy {
    fn complete(&self, peer_id: u64, result: Result<Box<ProjectCopy>, ProjectError>) -> CopyCompletion {
        if self.launch.is_some() {
            return CopyCompletion::Launch(peer_id, result);
        }
        let message = match result {
            Ok(copy) => Reply::ProjectCopy { copy }.into(),
            Err(error) => error_reply(error.code(), error.message()),
        };
        CopyCompletion::Project(PeerReply {
            peer_id,
            message,
            subscribe: None,
        })
    }

    pub(in crate::service::instances) fn forget(&mut self, peer: u64) {
        self.peers.retain(|&id| id != peer);
        self.waiters.retain(|&id| id != peer);
        if self.peers.is_empty() {
            self.cancel();
        }
    }

    fn cancel(&self) -> bool {
        if self.saved.is_some() {
            return false;
        }
        self.cancel.store(true, Ordering::Relaxed);
        true
    }

    fn step(&mut self) -> Result<Step, mpsc::TryRecvError> {
        let _ = self.wake.read(&mut [0; 8]);
        self.steps.try_recv()
    }
}

impl Service {
    pub(in crate::service) fn pending_copy_key(&self, project: &str) -> Option<&str> {
        self.instances
            .copies
            .iter()
            .find(|job| job.request.project == project)
            .map(|job| job.request.key.as_str())
    }

    pub(in crate::service) fn join_launch_copy(
        &mut self,
        peer: u64,
        caller: Option<&str>,
        args: &LaunchThread,
        project: Option<&str>,
        folder: &str,
    ) -> Result<LaunchCopyJoin, RequestOutcome> {
        let Some(key) = args.request_id.as_deref() else {
            return Ok(LaunchCopyJoin::None);
        };
        for job in &mut self.instances.copies {
            let Some(launch) = &job.launch else { continue };
            if launch.caller.as_deref() != caller || launch.request.request_id.as_deref() != Some(key) {
                continue;
            }
            if launch.request != *args
                || Some(job.request.project.as_str()) != project
                || job.request.folder.as_deref() != Some(folder)
            {
                return Err(error_outcome(
                    ErrorCode::InvalidRequest,
                    "This request ID already names a different launch. Use a new ID for new work.",
                ));
            }
            if job.deadline <= Instant::now() {
                return Err(error_outcome(
                    ErrorCode::Working,
                    "The copy is still being saved or cancelled. Try again shortly.",
                ));
            }
            if job.cancel.load(Ordering::Relaxed) {
                job.waiters.push(peer);
                return Ok(LaunchCopyJoin::WaitForCancel(Box::new(job.request.clone())));
            }
            job.peers.push(peer);
            return Ok(LaunchCopyJoin::Shared(Box::new(job.request.clone())));
        }
        Ok(LaunchCopyJoin::None)
    }

    pub(in crate::service) fn cancel_copy(&mut self, project: &str, key: &str) -> Option<CancelledCopy> {
        for job in &mut self.instances.copies {
            let matches = job.request.project == project
                && (job.request.key == key
                    || job.launch.as_ref().is_some_and(|launch| {
                        launch.caller.is_none() && launch.request.request_id.as_deref() == Some(key)
                    }));
            if matches && job.cancel() {
                job.peers.append(&mut job.waiters);
                return Some(CancelledCopy {
                    launch: job
                        .launch
                        .as_ref()
                        .filter(|launch| launch.request.request_id.is_some())
                        .map(|launch| CopyLaunch {
                            caller: launch.caller.clone(),
                            request: launch.request.clone(),
                        }),
                    folder: job.request.folder.clone(),
                });
            }
        }
        None
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn expire_pending_copies_for_test(&mut self) {
        let past = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        for job in &mut self.instances.copies {
            job.deadline = past;
        }
    }

    pub(in crate::service) fn cancel_launch_copy(&mut self, peer: u64) {
        for job in &mut self.instances.copies {
            if job.launch.is_some() {
                job.forget(peer);
            }
        }
    }

    pub(in crate::service) fn start_copy(
        &mut self,
        peer: u64,
        request: CreateProjectCopy,
        source: CopyFolder,
        state: PathBuf,
        launch: Option<CopyLaunch>,
    ) -> RequestOutcome {
        let pending = &mut self.instances.copies;
        if pending.len() >= MAX_WORKERS {
            return error_outcome(
                ErrorCode::Working,
                "Two project copies are in progress. Try again shortly.",
            );
        }
        let failed = || error_outcome(ErrorCode::ProjectError, "Lever could not start the copy.");
        let Ok((wake, mut signal)) = UnixStream::pair() else {
            return failed();
        };
        if wake.set_nonblocking(true).is_err() {
            return failed();
        }
        let (tx, steps) = mpsc::channel();
        let deadline = Instant::now() + copies::TIME_LIMIT;
        let cancel = Arc::new(AtomicBool::new(false));
        let job = PendingCopy {
            peers: vec![peer],
            waiters: Vec::new(),
            launch,
            request: request.clone(),
            cancel: cancel.clone(),
            wake,
            steps,
            deadline,
            saved: None,
        };
        if std::thread::Builder::new()
            .spawn(move || {
                let result = copies::create(&request, source, &state, &cancel, deadline, |copy| {
                    let (permit, answer) = mpsc::channel();
                    tx.send(Step::Prepared(copy, permit))
                        .map_err(|_| ProjectError::Cancelled)?;
                    signal.write_all(&[1]).map_err(|_| ProjectError::Cancelled)?;
                    answer
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .unwrap_or(Err(ProjectError::Cancelled))
                });
                let _ = tx.send(Step::Finished(result));
                drop(signal);
            })
            .is_err()
        {
            return failed();
        }
        pending.push(job);
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in crate::service) fn copy_fds(&self) -> impl Iterator<Item = RawFd> {
        self.instances.copies.iter().map(|job| job.wake.as_raw_fd())
    }

    pub(in crate::service) fn next_copy_deadline(&self) -> Option<Duration> {
        self.instances
            .copies
            .iter()
            .filter(|job| !job.peers.is_empty() || !job.waiters.is_empty())
            .map(|job| job.deadline.saturating_duration_since(Instant::now()))
            .min()
    }

    pub(in crate::service) fn advance_copies(&mut self, log: &mut Log) -> Vec<CopyCompletion> {
        let mut replies = Vec::new();
        let mut pending = std::mem::take(&mut self.instances.copies);
        pending.retain_mut(|job| {
            if job.deadline <= Instant::now() && (!job.peers.is_empty() || !job.waiters.is_empty()) {
                let error = if job.cancel.load(Ordering::Relaxed) {
                    ProjectError::Cancelled
                } else if job.cancel() {
                    ProjectError::Filesystem(copies::TIMEOUT.into())
                } else {
                    ProjectError::Filesystem(
                        "The copy is taking longer than expected to save. Check the project's copies before retrying."
                            .into(),
                    )
                };
                for peer_id in std::mem::take(&mut job.peers) {
                    replies.push(job.complete(peer_id, Err(error.clone())));
                }
                for peer_id in std::mem::take(&mut job.waiters) {
                    replies.push(job.complete(peer_id, Err(ProjectError::Filesystem(copies::TIMEOUT.into()))));
                }
            }
            let result = match job.step() {
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => Err(ProjectError::Filesystem(
                    "The copy was interrupted. Check the project's copies.".into(),
                )),
                Ok(Step::Prepared(copy, permit)) => {
                    let decision = if job.cancel.load(Ordering::Relaxed) {
                        Err(ProjectError::Cancelled)
                    } else {
                        self.record().save_copy(&job.request, &copy, job.launch.as_ref())
                    };
                    if decision.is_ok() {
                        job.saved = Some(copy);
                    }
                    let _ = permit.send(decision);
                    return true;
                }
                Ok(Step::Finished(result)) => {
                    if result.is_err()
                        && let Some(copy) = job.saved.take()
                        && let Err(error) = self.record().forget_unpublished_copy(&copy.id)
                    {
                        store_failed(log, error.message());
                    }
                    result
                }
            };
            if !job.peers.is_empty() {
                let result = if job.cancel.load(Ordering::Relaxed) {
                    Err(ProjectError::Cancelled)
                } else {
                    result
                };
                let finished = result.and_then(|()| {
                    job.saved
                        .take()
                        .ok_or_else(|| ProjectError::Storage("Could not find the saved copy.".into()))
                });
                for peer_id in std::mem::take(&mut job.peers) {
                    replies.push(job.complete(peer_id, finished.clone()));
                }
            }
            for peer_id in std::mem::take(&mut job.waiters) {
                replies.push(CopyCompletion::RetryLaunch(peer_id));
            }
            false
        });
        self.instances.copies = pending;
        replies
    }
}

#[cfg(test)]
mod tests;

use super::{Service, Slot};
use crate::log::{Event, Log};
use crate::observation::Observation;
use crate::project::ProjectError;
use crate::project::copies::{self, CopySource, SetAside, unavailable};
use crate::project::recovery::{Keeper, copy::SavedStart, integration};
use crate::service::wire::{PeerReply, RequestOutcome, error_outcome, error_reply, store_failed};
use crate::store::CopyLaunch;
use crate::sys::WakePipe;
use crowbar_protocol::lever::{CopyFolder, CopyStart, CreateProjectCopy, ErrorCode, LaunchThread, ProjectCopy, Reply};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

const MAX_WORKERS: usize = 4;
const MAX_TASK_WORKERS: usize = 3;
const NO_TIME: &str = "There was no time left to make this copy. Give the work again.";

enum Step {
    Updating(String, Box<ProjectCopy>, mpsc::Sender<Result<(), ProjectError>>),
    Updated(Arc<copies::Review>),
    Settled,
    Prepared(Box<ProjectCopy>, mpsc::Sender<Result<(), ProjectError>>),
    Publishing,
    Finished(Result<Option<Observation>, ProjectError>),
    Discarded(ProjectError, Result<SetAside, ProjectError>),
}

struct SavedAccess {
    start: Arc<SavedStart>,
    root: CopyFolder,
    caller: Option<String>,
    permit: mpsc::Sender<Result<(), ProjectError>>,
}

impl SavedAccess {
    fn new(start: SavedStart, root: &CopyFolder, caller: Option<&str>, keeper: Keeper) -> (Self, Publisher) {
        let start = Arc::new(start);
        let (permit, answer) = mpsc::channel();
        let access = Self {
            start: Arc::clone(&start),
            root: root.clone(),
            caller: caller.map(str::to_owned),
            permit,
        };
        (access, Publisher { start, keeper, answer })
    }

    fn check(&self, service: &Service, copy: &ProjectCopy) -> Result<(), ProjectError> {
        let current = service.saved_start(&copy.project, &copy.start, self.caller.as_deref())?;
        self.start.confirm(&current, &self.root)
    }

    fn answer(&self, service: &Service, copy: Option<&ProjectCopy>, active: bool) {
        let decision = copy.filter(|_| active).ok_or(ProjectError::Cancelled).and_then(|copy| {
            if service.recorded().managed_copy(&copy.project, &copy.id)?.as_ref() != copy {
                return Err(unavailable());
            }
            self.check(service, copy)
        });
        let _ = self.permit.send(decision);
    }
}

pub(super) struct Publication {
    access: SavedAccess,
    copy: Box<ProjectCopy>,
}

impl Publication {
    pub(super) fn answer(&self, service: &Service, mut wake: &UnixStream, active: bool) {
        if let Ok(1) = wake.read(&mut [0]) {
            self.access.answer(service, Some(&self.copy), active);
        }
    }
}

pub(super) struct Publisher {
    start: Arc<SavedStart>,
    keeper: Keeper,
    answer: mpsc::Receiver<Result<(), ProjectError>>,
}

impl Publisher {
    fn reader(&self) -> copies::ReadSaved {
        Arc::clone(&self.start).reader(self.keeper.clone())
    }

    fn permit(
        &self,
        project: &str,
        deadline: Instant,
        ask: impl FnOnce() -> Result<(), ProjectError>,
    ) -> Result<std::sync::MutexGuard<'_, ()>, ProjectError> {
        let guard = self.start.retained(&self.keeper, project, deadline)?;
        ask()?;
        self.answer
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| ProjectError::Cancelled)??;
        if Instant::now() >= deadline {
            return Err(ProjectError::Cancelled);
        }
        Ok(guard)
    }
}

pub(super) fn recover(
    copy: &ProjectCopy,
    publisher: Option<Publisher>,
    mut signal: &UnixStream,
    deadline: Instant,
) -> Result<(), ProjectError> {
    let read = publisher.as_ref().map(Publisher::reader);
    copies::recover(copy, deadline, read.as_ref(), || {
        publisher
            .as_ref()
            .ok_or_else(unavailable)?
            .permit(&copy.project, deadline, || {
                signal.write_all(&[1]).map_err(|_| ProjectError::Cancelled)
            })
    })
}

pub(in crate::service) enum CopyCompletion {
    Project(PeerReply),
    Launch(u64, Result<Box<ProjectCopy>, ProjectError>),
    RetryLaunch(u64),
    Task(String, Result<Slot, ProjectError>),
}

pub(in crate::service) struct CopyOrder {
    pub(in crate::service) request: CreateProjectCopy,
    pub(in crate::service) source: CopySource,
    pub(in crate::service) state: PathBuf,
    pub(in crate::service) launch: Option<CopyLaunch>,
    pub(in crate::service) update: Option<(String, Box<ProjectCopy>)>,
    pub(in crate::service) until: Option<Instant>,
}

pub(in crate::service) type CopyOrders = Vec<(usize, Result<Box<CopyOrder>, ProjectError>)>;

pub(in crate::service) enum LaunchCopyJoin {
    None,
    Shared(Box<CreateProjectCopy>),
    WaitForCancel(Box<CreateProjectCopy>),
}

pub(in crate::service) struct CancelledCopy {
    pub(in crate::service) launch: Option<CopyLaunch>,
    pub(in crate::service) folder: Option<String>,
}

struct Worker {
    wake: UnixStream,
    steps: mpsc::Receiver<Step>,
    deadline: Instant,
    handle: std::thread::JoinHandle<()>,
    settling: bool,
    discarding: Option<(ProjectError, SettingAside)>,
}

struct SettingAside {
    wake: WakePipe,
    result: mpsc::Receiver<Result<SetAside, ProjectError>>,
}

impl SettingAside {
    fn finished(&self) -> Option<Result<SetAside, ProjectError>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(ProjectError::Filesystem("Copy removal was interrupted.".into())))
            }
        }
    }
}

#[derive(Default)]
pub(in crate::service::instances) struct UnusedCopies {
    waiting: VecDeque<Box<ProjectCopy>>,
    active: Option<(Box<ProjectCopy>, SettingAside)>,
}

impl UnusedCopies {
    pub(super) fn push(&mut self, copy: Box<ProjectCopy>) {
        self.waiting.push_back(copy);
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &ProjectCopy> {
        self.active
            .iter()
            .map(|(copy, _)| copy.as_ref())
            .chain(self.waiting.iter().map(Box::as_ref))
    }

    pub(super) fn ready(&self) -> bool {
        self.active.is_none() && !self.waiting.is_empty()
    }
}

struct Reservation {
    child: String,
    id: String,
    key: String,
}

struct Waiting {
    publisher: Option<Publisher>,
    update: Option<(String, Box<ProjectCopy>)>,
    source: CopySource,
    state: PathBuf,
}

struct TaskCopy {
    parent: String,
    answered: bool,
}

pub(in crate::service::instances) struct PendingCopy {
    peers: Vec<u64>,
    waiters: Vec<u64>,
    launch: Option<CopyLaunch>,
    task: Option<TaskCopy>,
    request: CreateProjectCopy,
    folder: CopyFolder,
    cancel: Arc<AtomicBool>,
    changed: Arc<OnceLock<ProjectError>>,
    until: Option<Instant>,
    waiting: Option<Waiting>,
    reservation: Option<Reservation>,
    worker: Option<Worker>,
    access: Option<SavedAccess>,
    saved: Option<Box<ProjectCopy>>,
    read: Option<Observation>,
}

impl Drop for PendingCopy {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl PendingCopy {
    fn answer(&mut self, result: &Result<Box<ProjectCopy>, ProjectError>, replies: &mut Vec<CopyCompletion>) {
        let peers = std::mem::take(&mut self.peers);
        if let Some(task) = &mut self.task {
            if !std::mem::replace(&mut task.answered, true) {
                let made = result.clone().map(|copy| Slot::Made(copy, self.read.take()));
                replies.push(CopyCompletion::Task(self.request.key.clone(), made));
            }
            return;
        }
        replies.extend(peers.into_iter().map(|peer| self.complete(peer, result.clone())));
    }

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
        let before = self.peers.len();
        self.peers.retain(|&id| id != peer);
        self.waiters.retain(|&id| id != peer);
        if self.peers.is_empty() && before > 0 {
            self.cancel();
        }
    }

    fn cancel(&self) -> bool {
        if self.saved.is_some() && self.task.is_none() {
            return false;
        }
        self.cancel.store(true, Ordering::Relaxed);
        true
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn publication_error(&self) -> Option<&ProjectError> {
        self.worker.as_ref()?.discarding.as_ref().map(|(error, _)| error)
    }

    fn wanted(&self, service: &Service) -> bool {
        self.task
            .as_ref()
            .is_none_or(|task| service.saved_copy_is_wanted(&task.parent, &self.request.key))
    }

    fn awaited(&self) -> bool {
        match &self.task {
            Some(task) => !task.answered,
            None => !self.peers.is_empty() || !self.waiters.is_empty(),
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.worker.as_ref().map(|worker| worker.deadline).or(self.until)
    }

    fn late(&self) -> ProjectError {
        let ended = self.until.is_some_and(|until| self.deadline() == Some(until));
        match self.changed.get() {
            Some(changed) if !ended => changed.clone(),
            _ => ProjectError::Filesystem(if ended { NO_TIME } else { copies::TIMEOUT }.into()),
        }
    }

    fn start(&mut self) -> Result<(), ProjectError> {
        let Some(Waiting {
            source,
            state,
            update,
            publisher,
        }) = self.waiting.take()
        else {
            return Ok(());
        };
        let failed = |_: std::io::Error| ProjectError::Filesystem("Lever could not start the copy.".into());
        let (wake, signal) = UnixStream::pair().map_err(failed)?;
        wake.set_nonblocking(true).map_err(failed)?;
        let (tx, steps) = mpsc::channel();
        let limit = Instant::now() + copies::TIME_LIMIT;
        let deadline = self.until.map_or(limit, |until| until.min(limit));
        let (request, cancel, changed) = (
            self.request.clone(),
            Arc::clone(&self.cancel),
            Arc::clone(&self.changed),
        );
        let handle = std::thread::Builder::new()
            .spawn(move || {
                let send = |step| {
                    tx.send(step).map_err(|_| ProjectError::Cancelled)?;
                    (&signal).write_all(&[1]).map_err(|_| ProjectError::Cancelled)
                };
                let ask = |step, answer: mpsc::Receiver<Result<(), ProjectError>>| {
                    send(step)?;
                    answer.recv().unwrap_or(Err(ProjectError::Cancelled))
                };
                let (permit, answer) = mpsc::channel();
                if let Some((child, old)) = update {
                    let result = copies::update(&request, source, &state, (&cancel, deadline), &old, || {
                        ask(Step::Updating(child, old.clone(), permit), answer)
                    });
                    match result {
                        Ok(prepared) => {
                            let (review, journal) = prepared;
                            let step = match integration::remember(&state, &review.copy, &review.copy.working, None) {
                                Ok(()) => Step::Updated(Arc::new(review)),
                                Err(error) => {
                                    drop(review);
                                    Step::Finished(Err(error))
                                }
                            };
                            let _ = send(step);
                            journal.finish();
                            let _ = tx.send(Step::Settled);
                        }
                        Err(error) => {
                            let _ = tx.send(Step::Finished(Err(error)));
                        }
                    }
                } else {
                    let result = copies::create(&request, source, &state, &cancel, deadline, &changed, |prepared| {
                        let copy = prepared.copy;
                        integration::remember(&state, &copy, &copies::prepared_folder(&copy)?, prepared.paths)?;
                        ask(Step::Prepared(copy, permit), answer)?;
                        Ok(|| {
                            publisher
                                .as_ref()
                                .ok_or_else(unavailable)?
                                .permit(&request.project, deadline, || send(Step::Publishing))
                        })
                    });
                    let _ = tx.send(Step::Finished(result));
                }
                drop(signal);
            })
            .map_err(failed)?;
        self.worker = Some(Worker {
            wake,
            steps,
            deadline,
            handle,
            settling: false,
            discarding: None,
        });
        Ok(())
    }

    fn step(&mut self) -> Result<Step, mpsc::TryRecvError> {
        let Some(worker) = &mut self.worker else {
            return if self.cancelled() || self.deadline().is_some_and(|end| end <= Instant::now()) {
                Ok(Step::Finished(Err(ProjectError::Cancelled)))
            } else {
                Err(mpsc::TryRecvError::Empty)
            };
        };
        if let Some((error, removal)) = &worker.discarding {
            return removal
                .finished()
                .map(|done| Step::Discarded(error.clone(), done))
                .ok_or(mpsc::TryRecvError::Empty);
        }
        let _ = worker.wake.read(&mut [0; 8]);
        worker.steps.try_recv()
    }
}

fn has_room(jobs: &[PendingCopy], task: bool) -> bool {
    let running = |tasks: bool| {
        let jobs = jobs
            .iter()
            .filter(|job| job.worker.as_ref().is_some_and(|worker| !worker.settling));
        jobs.filter(|job| job.task.is_some() || !tasks).count()
    };
    running(false) < MAX_WORKERS && !(task && running(true) >= MAX_TASK_WORKERS)
}

impl Service {
    pub(in crate::service) fn updating_review(&self, child: &str) -> bool {
        self.review_reserved(child, None)
    }

    pub(in crate::service) fn review_reserved(&self, child: &str, slot: Option<&Slot>) -> bool {
        let mut updates = self
            .instances
            .copies
            .iter()
            .filter_map(|job| job.reservation.as_ref())
            .peekable();
        if updates.peek().is_none() {
            return false;
        }
        let Ok(saved) = self.recorded().copy_for_thread(child) else {
            return true;
        };
        updates.any(|reservation| {
            if reservation.child == child {
                return !matches!(slot, Some(Slot::Updated(review)) if review.copy.id == reservation.id);
            }
            saved.as_ref().is_some_and(|(copy, _)| copy.id == reservation.id)
        })
    }

    pub(in crate::service) fn stop_review_updates(&mut self) {
        self.cancel_preparing(None, None);
        let mut handles = Vec::new();
        for job in &mut self.instances.copies {
            if job.reservation.is_some() {
                job.cancel();
                if let Some(worker) = job.worker.take() {
                    handles.push(worker.handle);
                }
            }
        }
        for handle in handles {
            let _ = handle.join();
        }
    }

    pub(in crate::service) fn pending_copy_keys(&self, project: &str) -> Vec<&str> {
        let jobs = self.instances.copies.iter();
        jobs.map(|job| {
            let key = job
                .reservation
                .as_ref()
                .map_or(&job.request.key, |reserved| &reserved.key);
            (job.request.project.as_str(), key.as_str())
        })
        .chain(
            self.made_for_tasks()
                .map(|copy| (copy.project.as_str(), copy.key.as_str())),
        )
        .filter_map(|(of, key)| (of == project).then_some(key))
        .collect()
    }

    pub(in crate::service) fn releasing_copy_branch(
        &self,
        project: &str,
        branch: &str,
        source: Option<&CopyFolder>,
    ) -> bool {
        self.instances
            .copies
            .iter()
            .filter(|job| job.cancelled() || job.publication_error().is_some())
            .filter_map(|job| job.saved.as_deref())
            .chain(self.instances.unused_copies.iter())
            .any(|copy| {
                copy.project == project
                    && source.is_none_or(|folder| folder.identity == copy.source.identity)
                    && copy.git.as_ref().is_some_and(|git| git.branch == branch)
            })
    }

    pub(super) fn cancel_task_copy(&mut self, key: &str) {
        let mut jobs = self.instances.copies.iter();
        if let Some(job) = jobs.find(|job| job.task.is_some() && job.request.key == key) {
            job.cancel();
        }
    }

    pub(in crate::service) fn copy_pending(&self, project: &str, key: &str) -> bool {
        self.pending_copy_keys(project).contains(&key)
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
            if job.deadline().is_some_and(|end| end <= Instant::now()) {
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
            job.until = job.until.map(|_| past);
            if let Some(worker) = &mut job.worker {
                worker.deadline = past;
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn hold_pending_copies_for_test(&mut self, hold: bool) {
        self.instances.copies_held_for_test = hold;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn end_changing_copies_for_test(&mut self) {
        for job in &mut self.instances.copies {
            let kept_changing = format!("Files in {} kept changing.", job.folder.path);
            let _ = job.changed.set(ProjectError::SourceChanged(kept_changing));
        }
        self.expire_pending_copies_for_test();
    }

    pub(in crate::service) fn cancel_launch_copy(&mut self, peer: u64) {
        for job in &mut self.instances.copies {
            if job.launch.is_some() {
                job.forget(peer);
            }
        }
    }

    fn saved_start(&self, project: &str, choice: &CopyStart, caller: Option<&str>) -> Result<SavedStart, ProjectError> {
        let CopyStart::RecoveryPoint(start) = choice else {
            return Err(unavailable());
        };
        let record = self.recorded();
        if !start.valid()
            || !record.ordinary_thread(&start.thread)
            || caller.is_some_and(|caller| record.agent_history_access(caller, &start.thread).is_none())
        {
            return Err(unavailable());
        }
        let target = record
            .change_target(&start.thread, start.turn)?
            .filter(|target| target.project == project)
            .ok_or_else(unavailable)?;
        let (_, point) = record
            .turn_point(&start.thread, start.turn, project)?
            .filter(|(id, _)| *id == target.id)
            .ok_or_else(unavailable)?;
        Ok(SavedStart {
            point,
            scope: target.scope,
            registered: record.registered_identities()?.ok_or_else(unavailable)?,
        })
    }

    pub(super) fn saved_publication(
        &mut self,
        copy: &ProjectCopy,
        caller: Option<&str>,
    ) -> Option<(Publication, Publisher)> {
        let start = self.saved_start(&copy.project, &copy.start, caller).ok()?;
        let (access, publisher) = SavedAccess::new(start, &copy.source, caller, self.recovery_keeper()?);
        let publication = Publication {
            access,
            copy: Box::new(copy.clone()),
        };
        Some((publication, publisher))
    }

    pub(in crate::service) fn start_copy(&mut self, peer: Option<u64>, order: CopyOrder) -> RequestOutcome {
        let CopyOrder {
            request,
            mut source,
            state,
            launch,
            update,
            until,
        } = order;
        let refused = |error: ProjectError| error_outcome(error.code(), error.message());
        let (access, publisher) = if matches!(request.start, CopyStart::RecoveryPoint(_)) {
            if update.is_some() {
                return refused(ProjectError::Invalid(
                    "Start a new copy to use a recovery point.".into(),
                ));
            }
            let caller = source
                .task
                .as_ref()
                .map(|task| task.parent.as_str())
                .or_else(|| launch.as_ref()?.caller.as_deref());
            let start = match self.saved_start(&request.project, &request.start, caller) {
                Ok(start) => start,
                Err(error) => return refused(error),
            };
            let Some(keeper) = self.recovery_keeper() else {
                return refused(unavailable());
            };
            let (access, publisher) = SavedAccess::new(start, source.read(), caller, keeper);
            source.saved = Some(publisher.reader());
            (Some(access), Some(publisher))
        } else {
            (None, None)
        };
        if let Some((child, _)) = &update
            && self.updating_review(child)
        {
            return error_outcome(
                ErrorCode::Working,
                "The reviewer’s copy is being updated. Try again when it finishes.",
            );
        }
        let pending = &mut self.instances.copies;
        let folder = source.project.clone();
        if request.branch.is_some()
            && pending.iter().any(|job| {
                !job.cancelled() && job.request.branch == request.branch && job.folder.identity == folder.identity
            })
        {
            return refused(ProjectError::Invalid(copies::BRANCH_TAKEN.into()));
        }
        let task = source.task.as_ref().map(|task| TaskCopy {
            parent: task.parent.clone(),
            answered: false,
        });
        let room = has_room(pending, task.is_some());
        if !room && task.is_none() {
            return error_outcome(
                ErrorCode::Working,
                "Four project copies are in progress. Try again shortly.",
            );
        }
        let mut job = PendingCopy {
            peers: peer.into_iter().collect(),
            waiters: Vec::new(),
            launch,
            task,
            request,
            folder,
            cancel: Arc::new(AtomicBool::new(false)),
            changed: Arc::new(OnceLock::new()),
            until,
            reservation: update.as_ref().map(|(child, copy)| Reservation {
                child: child.clone(),
                id: copy.id.clone(),
                key: copy.key.clone(),
            }),
            waiting: Some(Waiting {
                source,
                state,
                update,
                publisher,
            }),
            worker: None,
            access,
            saved: None,
            read: None,
        };
        if room && let Err(error) = job.start() {
            return refused(error);
        }
        pending.push(job);
        RequestOutcome::default()
    }

    pub(in crate::service) fn copy_fds(&self) -> impl Iterator<Item = RawFd> {
        let workers = self.instances.copies.iter().filter_map(|job| job.worker.as_ref());
        let unused = self
            .instances
            .unused_copies
            .active
            .iter()
            .map(|(_, removal)| removal.wake.fd());
        workers
            .map(|worker| match &worker.discarding {
                Some((_, removal)) => removal.wake.fd(),
                None => worker.wake.as_raw_fd(),
            })
            .chain(unused)
    }

    pub(in crate::service) fn next_copy_deadline(&self) -> Option<Duration> {
        let mut jobs = self.instances.copies.iter();
        if jobs.any(|job| job.worker.is_none() && job.cancelled()) {
            return Some(Duration::ZERO);
        }
        self.instances
            .copies
            .iter()
            .filter(|job| job.awaited())
            .filter_map(PendingCopy::deadline)
            .map(|end| end.saturating_duration_since(Instant::now()))
            .min()
    }

    pub(in crate::service) fn advance_copies(&mut self, log: &mut Log) -> Vec<CopyCompletion> {
        let mut replies = Vec::new();
        let mut pending = std::mem::take(&mut self.instances.copies);
        pending.retain_mut(|job| self.advance_copy(job, &mut replies, log));
        for at in 0..pending.len() {
            if pending[at].waiting.is_some()
                && has_room(&pending, true)
                && let Err(error) = pending[at].start()
            {
                pending[at].answer(&Err(error), &mut replies);
            }
        }
        pending.retain(|job| job.waiting.is_some() || job.worker.is_some());
        self.instances.copies = pending;
        replies
    }

    fn advance_copy(&mut self, job: &mut PendingCopy, replies: &mut Vec<CopyCompletion>, log: &mut Log) -> bool {
        if job.awaited() && job.deadline().is_some_and(|end| end <= Instant::now()) {
            let error = if job.cancelled() {
                ProjectError::Cancelled
            } else if let Some(failure) = job.publication_error() {
                failure.clone()
            } else if job.cancel() {
                job.late()
            } else {
                ProjectError::Filesystem(
                    "The copy is taking longer than expected to save. Check the project's copies before retrying."
                        .into(),
                )
            };
            job.answer(&Err(error), replies);
            for peer_id in std::mem::take(&mut job.waiters) {
                replies.push(job.complete(peer_id, Err(ProjectError::Filesystem(copies::TIMEOUT.into()))));
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.instances.copies_held_for_test && !job.cancelled() {
            return true;
        }
        let result = match job.step() {
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {
                if job.task.is_some()
                    && let Some(copy) = job.saved.take()
                {
                    self.instances.unused_copies.push(copy);
                }
                Err(ProjectError::Filesystem(
                    "The copy was interrupted. Check the project's copies.".into(),
                ))
            }
            Ok(Step::Updating(child, copy, permit)) => {
                let allowed = !job.cancelled()
                    && self.update_is_wanted(&job.request.key)
                    && job
                        .task
                        .as_ref()
                        .is_some_and(|task| self.can_update_copy(&task.parent, &child, &copy));
                let decision = if allowed {
                    Ok(())
                } else {
                    Err(ProjectError::Invalid(
                        "The child or its copy changed while Lever was preparing the update.".into(),
                    ))
                };
                let _ = permit.send(decision);
                return true;
            }
            Ok(Step::Updated(review)) => {
                if let Some(worker) = &mut job.worker {
                    worker.settling = true;
                }
                if let Some(task) = &mut job.task
                    && !std::mem::replace(&mut task.answered, true)
                {
                    let result = if job.cancelled() {
                        Err(ProjectError::Cancelled)
                    } else {
                        Ok(Slot::Updated(review))
                    };
                    replies.push(CopyCompletion::Task(job.request.key.clone(), result));
                }
                return true;
            }
            Ok(Step::Settled) => return false,
            Ok(Step::Prepared(copy, permit)) => {
                let parent = job.task.as_ref().map(|task| task.parent.as_str());
                let allowed = if job.cancelled() {
                    Err(ProjectError::Cancelled)
                } else if let Some(access) = &job.access {
                    access
                        .check(self, &copy)
                        .and_then(|()| job.wanted(self).then_some(()).ok_or(ProjectError::Cancelled))
                } else {
                    Ok(())
                };
                let decision = allowed.and_then(|()| {
                    self.record()
                        .save_copy(&job.request, &copy, job.launch.as_ref(), parent)
                });
                if decision.is_ok() {
                    job.saved = Some(copy);
                }
                let _ = permit.send(decision);
                return true;
            }
            Ok(Step::Publishing) => {
                if let Some(access) = &job.access {
                    let active = !job.cancelled()
                        && job.awaited()
                        && job.wanted(self)
                        && job.deadline().is_some_and(|end| Instant::now() < end);
                    access.answer(self, job.saved.as_deref(), active);
                }
                return true;
            }
            Ok(Step::Finished(result)) => {
                if let Err(error) = &result
                    && let Some(copy) = &job.saved
                    && let Some(worker) = &mut job.worker
                {
                    match self.set_aside_copy(copy) {
                        Ok(removal) => {
                            worker.discarding = Some((error.clone(), removal));
                            return true;
                        }
                        Err(failed) => self.discard_unpublished_copy(copy, Err(failed), log),
                    }
                    job.saved = None;
                }
                result.map(|read| job.read = read)
            }
            Ok(Step::Discarded(error, result)) => {
                if let Some(copy) = job.saved.take() {
                    self.discard_unpublished_copy(&copy, result, log);
                }
                Err(error)
            }
        };
        if job.awaited() || job.task.is_some() {
            let stopped = job.cancelled();
            if stopped && let Some(copy) = job.saved.take() {
                self.instances.unused_copies.push(copy);
            }
            let finished = if stopped {
                Err(ProjectError::Cancelled)
            } else {
                result.and_then(|()| {
                    job.saved
                        .take()
                        .ok_or_else(|| ProjectError::Storage("Could not find the saved copy.".into()))
                })
            };
            job.answer(&finished, replies);
        }
        for peer_id in std::mem::take(&mut job.waiters) {
            replies.push(CopyCompletion::RetryLaunch(peer_id));
        }
        false
    }

    fn set_aside_copy(&mut self, copy: &ProjectCopy) -> Result<SettingAside, ProjectError> {
        let wake = WakePipe::new()?;
        let copy = copy.clone();
        #[cfg(test)]
        let sync = self.instances.sync_copy_removal_for_test.take();
        let result = super::super::start_worker(wake.sender(), move || {
            #[cfg(test)]
            if let Some(sync) = sync {
                return copies::set_aside_with(&copy, sync);
            }
            copies::set_aside(&copy)
        })?;
        Ok(SettingAside { wake, result })
    }

    fn discard_unpublished_copy(&mut self, copy: &ProjectCopy, result: Result<SetAside, ProjectError>, log: &mut Log) {
        let mut kept = |error: ProjectError| {
            let _ = log.write(
                Event::Error,
                &format!("the folder of an unfinished project copy is kept: {}", error.message()),
            );
        };
        let folder = match result {
            Ok(aside) => aside.folder().unwrap_or_else(|error| {
                kept(error);
                None
            }),
            Err(error) => return kept(error),
        };
        match self.record().forget_unpublished_copy(&copy.id, &copy.working.identity) {
            Ok(()) => remove_leftovers(folder.into_iter().collect()),
            Err(error) => store_failed(log, error.message()),
        }
    }

    pub(super) fn advance_unused_copies(&mut self, log: &mut Log) {
        if let Some((copy, removal)) = self.instances.unused_copies.active.take() {
            let Some(result) = removal.finished() else {
                self.instances.unused_copies.active = Some((copy, removal));
                return;
            };
            self.finish_unstarted_copy(&copy, result, log);
        }
        while let Some(copy) = self.instances.unused_copies.waiting.pop_front() {
            if !self.may_remove_unstarted_copy(&copy, log) {
                continue;
            }
            match self.set_aside_copy(&copy) {
                Ok(removal) => {
                    self.instances.unused_copies.active = Some((copy, removal));
                    return;
                }
                Err(error) => self.finish_unstarted_copy(&copy, Err(error), log),
            }
        }
    }

    fn may_remove_unstarted_copy(&mut self, copy: &ProjectCopy, log: &mut Log) -> bool {
        let kept = match self.recorded().copy_unstarted(copy) {
            Ok(true) => return true,
            Ok(false) => self.record().keep_unstarted_copy(&copy.id),
            Err(error) => Err(error),
        };
        if let Err(error) = kept {
            store_failed(log, error.message());
        }
        false
    }

    fn finish_unstarted_copy(&mut self, copy: &ProjectCopy, result: Result<SetAside, ProjectError>, log: &mut Log) {
        let record = self.record();
        let removed = match result.and_then(SetAside::folder) {
            Ok(folder) => record
                .forget_unpublished_copy(&copy.id, &copy.working.identity)
                .map(|()| folder),
            Err(error) => record.keep_unstarted_copy(&copy.id).and(Err(error)),
        };
        match removed {
            Ok(folder) => remove_leftovers(folder.into_iter().collect()),
            Err(error) => {
                let _ = log.write(
                    Event::Error,
                    &format!("a project copy that no task took is kept: {}", error.message()),
                );
            }
        }
    }

    fn remove_unstarted_copy(&mut self, copy: &ProjectCopy, log: &mut Log) {
        if self.may_remove_unstarted_copy(copy, log) {
            self.finish_unstarted_copy(copy, copies::set_aside(copy), log);
        }
    }

    /// Removes what an earlier Lever left of the project copies it was making
    /// and of those that no task took.
    pub fn clear_unfinished_copies(&mut self, log: &mut Log) {
        let record = self.recorded();
        let found = record
            .copies_directory()
            .and_then(|copies| copies::leftovers(&copies))
            .and_then(|left| record.unstarted_copies().map(|copies| (left, copies)));
        match found {
            Ok((mut left, copies)) => {
                left.retain(|folder| {
                    let forgotten = folder
                        .identity()
                        .and_then(|identity| self.record().forget_unpublished_copy(folder.id(), &identity));
                    if let Err(error) = &forgotten {
                        store_failed(log, error.message());
                    }
                    forgotten.is_ok()
                });
                remove_leftovers(left);
                for copy in copies {
                    self.remove_unstarted_copy(&copy, log);
                }
            }
            Err(error) => store_failed(log, error.message()),
        }
    }
}

fn remove_leftovers(left: Vec<copies::Leftover>) {
    if !left.is_empty() {
        let _ = std::thread::Builder::new().spawn(move || {
            for folder in left {
                let _ = folder.remove();
            }
        });
    }
}

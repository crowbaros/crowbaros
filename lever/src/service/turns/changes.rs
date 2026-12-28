use crate::project::history::{self, Comparison, Large, Snapshot, TIME_LIMITS};
use crate::project::recovery::{Ending, Keeper, KeeperNotice, Start};
use crate::service::wire::unix_now;
use crate::store::ChangeTarget;
use crate::sys::WakePipe;
use crowbar_protocol::lever::CopyFolder;
use std::collections::{BTreeSet, HashMap};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::task::Poll;
use std::time::{Duration, Instant};

const MAX_CAPTURES: usize = 6;
const TIMEOUT: Duration = Duration::from_secs(2);

struct Worker<T> {
    wake: UnixStream,
    until: Instant,
    answer: Receiver<T>,
}

impl<T: Send + 'static> Worker<T> {
    fn start(limit: &Arc<()>, task: impl FnOnce() -> T + Send + 'static) -> Option<Self> {
        if Arc::strong_count(limit) > MAX_CAPTURES {
            return None;
        }
        let slot = limit.clone();
        let (wake, signal) = UnixStream::pair().ok()?;
        let (send, answer) = mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                let result = task();
                drop(slot);
                let _ = send.send(result);
                drop(signal);
            })
            .ok()?;
        Some(Self {
            wake,
            until: Instant::now() + TIMEOUT,
            answer,
        })
    }

    fn poll(&self, now: Instant) -> Poll<Option<T>> {
        match self.answer.try_recv() {
            Ok(result) => Poll::Ready(Some(result)),
            Err(TryRecvError::Empty) if now < self.until => Poll::Pending,
            Err(_) => Poll::Ready(None),
        }
    }
}

enum Phase {
    Starting(Worker<(Snapshot, Large)>),
    Watching(Arc<Snapshot>),
    Finishing(Worker<(Comparison, i64, Ending)>),
    Unavailable,
}

impl Phase {
    fn wait(&self) -> Option<(RawFd, Instant)> {
        match self {
            Self::Starting(worker) => Some((worker.wake.as_raw_fd(), worker.until)),
            Self::Finishing(worker) => Some((worker.wake.as_raw_fd(), worker.until)),
            _ => None,
        }
    }
}

struct Capture {
    turn: u64,
    target: ChangeTarget,
    result_published: bool,
    /// The recovery point to keep, and when the turn began.
    point: Option<(String, i64)>,
    phase: Phase,
}

impl Capture {
    fn keep_ending(
        &self,
        keeper: Option<&Keeper>,
        (comparison, at, ending): (Comparison, i64, Ending),
    ) -> (Comparison, i64) {
        if let (Some(keeper), Some((point, _))) = (keeper, &self.point) {
            keeper.save_end(point.clone(), ending);
        }
        (comparison, at)
    }
}

struct Keeping {
    keeper: Keeper,
    notices: Receiver<KeeperNotice>,
    checking: Option<WakePipe>,
}

#[derive(Default)]
pub(super) struct History {
    active: HashMap<String, Capture>,
    workers: Arc<()>,
    keeping: Option<Keeping>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) held_for_test: bool,
}

pub(super) struct Finished {
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) target: ChangeTarget,
    pub(super) result: Option<(Comparison, i64)>,
    pub(super) result_published: bool,
}

impl super::TurnTracker {
    pub(in crate::service) fn published_goal_result(&mut self, destination: &CopyFolder) {
        for capture in self.changes.active.values_mut() {
            if capture
                .target
                .scope
                .folders
                .iter()
                .any(|folder| folder.is(&destination.path, &destination.identity))
            {
                capture.result_published = true;
            }
        }
    }
}

impl History {
    /// Starts keeping recovery points in Lever's state folder.
    pub(super) fn keeper(&mut self, state: &Path) -> Option<&Keeper> {
        if self.keeping.is_none() {
            let (keeper, notices) = Keeper::start(state)?;
            self.keeping = Some(Keeping {
                keeper,
                notices,
                checking: None,
            });
        }
        self.keeping.as_ref().map(|keeping| &keeping.keeper)
    }

    pub(super) fn keeps(&self) -> bool {
        self.keeping.is_some()
    }

    pub(super) fn check_links(&mut self, points: Vec<String>) {
        if let Some(keeping) = &mut self.keeping {
            keeping.checking = keeping.keeper.check_links(points);
        }
    }

    pub(super) fn checking_fd(&self) -> Option<RawFd> {
        self.keeping.as_ref()?.checking.as_ref().map(WakePipe::fd)
    }

    pub(super) fn keeping_notices(&mut self) -> Vec<KeeperNotice> {
        let Some(keeping) = &mut self.keeping else {
            return Vec::new();
        };
        if keeping.checking.as_ref().is_some_and(WakePipe::drain) {
            keeping.checking = None;
        }
        keeping.notices.try_iter().collect()
    }

    pub(super) fn prune(&self, live: BTreeSet<String>) {
        if let Some(keeping) = &self.keeping {
            keeping.keeper.prune(live);
        }
    }

    pub(super) fn waits(&self) -> impl Iterator<Item = (RawFd, Instant)> {
        self.active.values().filter_map(|entry| entry.phase.wait())
    }

    pub(super) fn pending(&self, thread: &str) -> bool {
        self.active.get(thread).is_some_and(|c| c.phase.wait().is_some())
    }

    pub(super) fn has_turn(&self, thread: &str, turn: u64) -> bool {
        self.active.get(thread).is_some_and(|entry| entry.turn == turn)
    }

    pub(super) fn forget(&mut self, thread: &str, turn: u64) -> Option<ChangeTarget> {
        self.has_turn(thread, turn)
            .then(|| self.active.remove(thread))?
            .map(|capture| capture.target)
    }

    pub(super) fn start(
        &mut self,
        thread: &str,
        turn: u64,
        target: ChangeTarget,
        point: Option<(String, i64)>,
        identities: Option<Vec<String>>,
    ) -> bool {
        let slots = self
            .active
            .values()
            .filter(|c| !matches!(c.phase, Phase::Unavailable))
            .count();
        let phase = if let Some(identities) = identities
            && !target.scope.folders.is_empty()
            && slots < MAX_CAPTURES
        {
            let scope = target.scope.clone();
            Worker::start(&self.workers, move || {
                let mut snapshot = history::capture_project(&scope, &identities, TIME_LIMITS);
                let large = snapshot.take_large();
                (snapshot, large)
            })
            .map_or(Phase::Unavailable, Phase::Starting)
        } else {
            Phase::Unavailable
        };
        let pending = phase.wait().is_some();
        self.active.insert(
            thread.into(),
            Capture {
                turn,
                target,
                result_published: false,
                point,
                phase,
            },
        );
        pending
    }

    pub(super) fn finish(
        &mut self,
        thread: &str,
        turn: u64,
        current: Option<&ChangeTarget>,
        identities: Option<Vec<String>>,
    ) -> Option<Finished> {
        if !self.has_turn(thread, turn) {
            return None;
        }
        let capture = self.active.remove(thread)?;
        if current == Some(&capture.target)
            && let Some(identities) = identities
            && let Phase::Watching(before) = capture.phase
        {
            let scope = capture.target.scope.clone();
            if let Some(worker) = Worker::start(&self.workers, move || {
                let mut after = history::capture_project(&scope, &identities, TIME_LIMITS);
                let compared_at = unix_now();
                let mut comparison = history::compare(&before, &after, TIME_LIMITS);
                let ending = Ending::new(&before, &mut after);
                for (_, patch) in &mut comparison.files {
                    if let Some(text) = patch
                        && let std::borrow::Cow::Owned(redacted) = crate::store::strip_base64_png_payloads(text)
                    {
                        *text = redacted;
                        comparison.incomplete = true;
                    }
                }
                (comparison, compared_at, ending)
            }) {
                self.active.insert(
                    thread.into(),
                    Capture {
                        phase: Phase::Finishing(worker),
                        ..capture
                    },
                );
                return None;
            }
        }
        Some(Finished {
            thread: thread.into(),
            turn,
            target: capture.target,
            result: None,
            result_published: capture.result_published,
        })
    }

    pub(super) fn advance(&mut self) -> Vec<Finished> {
        #[cfg(any(test, feature = "test-support"))]
        if self.held_for_test {
            return Vec::new();
        }
        let now = Instant::now();
        let mut finished = Vec::new();
        let keeper = self.keeping.as_ref().map(|keeping| &keeping.keeper);
        self.active.retain(|thread, capture| {
            match &capture.phase {
                Phase::Starting(worker) => {
                    if let Poll::Ready(result) = worker.poll(now) {
                        capture.phase = result.map_or(Phase::Unavailable, |(snapshot, large)| {
                            let snapshot = Arc::new(snapshot);
                            if let (Some(keeper), Some((point, at))) = (keeper, &capture.point) {
                                keeper.save_start(Start {
                                    point: point.clone(),
                                    project: capture.target.project.clone(),
                                    at: *at,
                                    scope: capture.target.scope.clone(),
                                    snapshot: snapshot.clone(),
                                    large,
                                });
                            }
                            Phase::Watching(snapshot)
                        });
                    }
                }
                Phase::Finishing(worker) => {
                    if let Poll::Ready(result) = worker.poll(now) {
                        let result = result.map(|result| capture.keep_ending(keeper, result));
                        finished.push(Finished {
                            thread: thread.clone(),
                            turn: capture.turn,
                            target: capture.target.clone(),
                            result,
                            result_published: capture.result_published,
                        });
                        return false;
                    }
                }
                _ => {}
            }
            true
        });
        finished
    }

    pub(super) fn close(&mut self) -> Vec<Finished> {
        let keeper = self.keeping.as_ref().map(|keeping| &keeping.keeper);
        let finished = self
            .active
            .drain()
            .filter_map(|(thread, capture)| {
                let Phase::Finishing(worker) = &capture.phase else {
                    return None;
                };
                let remaining = worker.until.saturating_duration_since(Instant::now());
                let result = worker.answer.recv_timeout(remaining).ok();
                let result = result.map(|result| capture.keep_ending(keeper, result));
                Some(Finished {
                    thread,
                    turn: capture.turn,
                    target: capture.target,
                    result,
                    result_published: capture.result_published,
                })
            })
            .collect();
        if let Some(keeper) = keeper {
            keeper.settled();
        }
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_out_workers_hold_their_slots_until_they_stop() {
        let slots = Arc::new(());
        let mut gates = Vec::new();
        for _ in 0..MAX_CAPTURES {
            let (gate, wait) = mpsc::channel::<()>();
            let started = Instant::now();
            let worker = Worker::start(&slots, move || wait.recv().ok()).unwrap();
            assert!(worker.poll(started).is_pending());
            assert_eq!(worker.poll(worker.until), Poll::Ready(None));
            gates.push(gate);
        }
        assert!(Worker::start(&slots, || ()).is_none());
        drop(gates);
        let until = Instant::now() + Duration::from_secs(20);
        while Arc::strong_count(&slots) != 1 {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(Worker::start(&slots, || ()).is_some());
    }
}

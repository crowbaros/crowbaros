use crate::project::history::{self, Comparison, Holding, Large, Snapshot, TIME_LIMITS, TimeLimits};
use crate::project::recovery::{Ending, Keeper, KeeperNotice, Start};
use crate::service::wire::unix_now;
use crate::store::ChangeTarget;
use crate::sys::WakePipe;
use crowbar_protocol::lever::{CopyFolder, TRUNCATED_DIFF};
use std::collections::{BTreeSet, HashMap};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::task::Poll;
use std::time::{Duration, Instant};

#[cfg(test)]
mod memory;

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
    Finishing(Worker<(Comparison, i64, Option<Ending>)>),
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
        (comparison, at, ending): (Comparison, i64, Option<Ending>),
    ) -> (Comparison, i64) {
        if let (Some(keeper), Some((point, _)), Some(ending)) = (keeper, &self.point, ending) {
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
    #[cfg(test)]
    limits_for_test: Option<TimeLimits>,
}

pub(super) struct Finished {
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) target: ChangeTarget,
    pub(super) result: Option<(Comparison, i64)>,
    pub(super) result_published: bool,
}

impl History {
    pub(in crate::service) fn published_goal_result(&mut self, destination: &CopyFolder) {
        for capture in self.active.values_mut() {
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
    fn limits(&self) -> TimeLimits {
        #[cfg(test)]
        if let Some(limits) = self.limits_for_test {
            return limits;
        }
        TIME_LIMITS
    }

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

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn finishing_for_test(&self) -> Vec<(String, u64)> {
        let finishing = |(_, entry): &(&String, &Capture)| matches!(entry.phase, Phase::Finishing(_));
        let turn = |(thread, entry): (&String, &Capture)| (thread.clone(), entry.turn);
        self.active.iter().filter(finishing).map(turn).collect()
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
            let limits = self.limits();
            let holding = Holding {
                large: point.is_some(),
                earlier: None,
            };
            Worker::start(&self.workers, move || {
                let mut snapshot = history::capture_holding(&scope, &identities, limits, holding);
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
            let recoverable = capture.point.is_some();
            let limits = self.limits();
            if let Some(worker) = Worker::start(&self.workers, move || {
                let holding = Holding {
                    large: recoverable,
                    earlier: Some(&before),
                };
                let after = history::capture_holding(&scope, &identities, limits, holding);
                let compared_at = unix_now();
                let mut comparison = history::compare(&before, &after, limits);
                let ending = recoverable.then(|| Ending::new(&before, after));
                for (_, patch) in &mut comparison.files {
                    let Some(text) = patch else { continue };
                    let (kept, end) = match text.strip_suffix(TRUNCATED_DIFF) {
                        Some(kept) => (kept, TRUNCATED_DIFF),
                        None => (text.as_str(), ""),
                    };
                    if let std::borrow::Cow::Owned(redacted) = crate::store::strip_base64_images_from_patch(kept) {
                        *text = redacted + end;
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
                            if let (Some(keeper), Some((point, at))) = (keeper, &capture.point)
                                && !keeper.save_start(Start {
                                    point: point.clone(),
                                    project: capture.target.project.clone(),
                                    at: *at,
                                    scope: capture.target.scope.clone(),
                                    snapshot: snapshot.clone(),
                                    large,
                                })
                            {
                                capture.point = None;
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
    use crate::project::Folder;
    use crate::project::history::Scope;
    use crowbar_protocol::lever::DirectoryIdentity;
    use std::fs;
    use std::path::PathBuf;

    struct Project {
        outer: PathBuf,
        target: ChangeTarget,
        history: History,
    }

    impl Project {
        fn new() -> Self {
            let outer = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("lever-changes-{}", crate::sys::random_hex(8)));
            let root = outer.join("book");
            fs::create_dir_all(&root).unwrap();
            fs::create_dir(outer.join("state")).unwrap();
            fs::write(root.join("map.bin"), vec![0; 600 * 1024]).unwrap();
            fs::write(root.join("page"), "before\n").unwrap();
            let cwd = root.to_str().unwrap().to_owned();
            let folder = Folder {
                path: cwd.clone(),
                identity: DirectoryIdentity::at(&root).unwrap().0,
            };
            Self {
                target: ChangeTarget {
                    id: 1,
                    project: "p".into(),
                    scope: Scope {
                        cwd,
                        folders: vec![folder],
                        excluded: BTreeSet::new(),
                        excluded_identities: BTreeSet::new(),
                    },
                    compared: true,
                },
                outer,
                history: History {
                    limits_for_test: Some(TimeLimits::UNHURRIED),
                    ..History::default()
                },
            }
        }

        fn start(&mut self, point: Option<(String, i64)>) {
            let target = self.target.clone();
            assert!(self.history.start("t", 1, target, point, Some(Vec::new())));
        }

        fn started(&self) -> (Snapshot, Large) {
            let Phase::Starting(worker) = &self.history.active["t"].phase else {
                panic!("the capture did not start");
            };
            worker.answer.recv().unwrap()
        }

        fn ended(&mut self) -> (Comparison, i64, Option<Ending>) {
            fs::write(self.outer.join("book/page"), "after!\n").unwrap();
            assert!(
                self.history
                    .finish("t", 1, Some(&self.target), Some(Vec::new()))
                    .is_none()
            );
            let Phase::Finishing(worker) = &self.history.active["t"].phase else {
                panic!("the comparison did not start");
            };
            worker.answer.recv().unwrap()
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.outer);
        }
    }

    #[test]
    fn a_turn_without_a_recovery_point_is_compared_and_prepares_no_recovery_data() {
        for point in [None, Some(("point".to_owned(), 1))] {
            let kept = point.is_some();
            let mut p = Project::new();
            p.start(point);
            let (snapshot, large) = p.started();
            assert_eq!(large.len(), usize::from(kept));
            p.history.active.get_mut("t").unwrap().phase = Phase::Watching(Arc::new(snapshot));
            let (comparison, _, ending) = p.ended();
            assert_eq!(ending.is_some(), kept);
            let changed: Vec<_> = comparison.files.iter().map(|(file, _)| file.path.as_str()).collect();
            assert_eq!(changed, ["page"]);
        }
    }

    #[test]
    fn a_start_the_writer_cannot_take_prepares_no_ending() {
        let mut p = Project::new();
        let state = p.outer.join("state");
        let keeper = p.history.keeper(&state).unwrap().clone();
        assert!(keeper.prune(BTreeSet::new()) && keeper.settled());
        let writer = rusqlite::Connection::open(Keeper::file(&state)).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        p.start(Some(("point".into(), 1)));
        while p.history.pending("t") {
            while keeper.prune(BTreeSet::new()) {}
            p.history.advance();
            std::thread::sleep(Duration::from_millis(1));
        }
        let (comparison, _, ending) = p.ended();
        assert!(ending.is_none());
        assert_eq!(comparison.files.len(), 1);
        writer.execute_batch("ROLLBACK").unwrap();
    }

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

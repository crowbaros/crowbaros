use crate::project::history::{self, Comparison, Snapshot, TIME_LIMITS};
use crate::service::wire::unix_now;
use crate::store::ChangeTarget;
use std::collections::HashMap;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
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
    Starting(Worker<Snapshot>),
    Watching(Snapshot),
    Finishing(Worker<(Comparison, i64)>),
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
    phase: Phase,
}

#[derive(Default)]
pub(super) struct History {
    active: HashMap<String, Capture>,
    workers: Arc<()>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) held_for_test: bool,
}

pub(super) struct Finished {
    pub(super) thread: String,
    pub(super) turn: u64,
    pub(super) target: ChangeTarget,
    pub(super) result: Option<(Comparison, i64)>,
}

impl History {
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
                history::capture(&scope, &identities, TIME_LIMITS)
            })
            .map_or(Phase::Unavailable, Phase::Starting)
        } else {
            Phase::Unavailable
        };
        let pending = phase.wait().is_some();
        self.active.insert(thread.into(), Capture { turn, target, phase });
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
                let after = history::capture(&scope, &identities, TIME_LIMITS);
                let compared_at = unix_now();
                let mut comparison = history::compare(before, after, TIME_LIMITS);
                for (_, patch) in &mut comparison.files {
                    if let Some(text) = patch
                        && let std::borrow::Cow::Owned(redacted) = crate::store::strip_base64_png_payloads(text)
                    {
                        *text = redacted;
                        comparison.incomplete = true;
                    }
                }
                (comparison, compared_at)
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
        })
    }

    pub(super) fn advance(&mut self) -> Vec<Finished> {
        #[cfg(any(test, feature = "test-support"))]
        if self.held_for_test {
            return Vec::new();
        }
        let now = Instant::now();
        let mut finished = Vec::new();
        self.active.retain(|thread, capture| {
            match &capture.phase {
                Phase::Starting(worker) => {
                    if let Poll::Ready(result) = worker.poll(now) {
                        capture.phase = result.map_or(Phase::Unavailable, Phase::Watching);
                    }
                }
                Phase::Finishing(worker) => {
                    if let Poll::Ready(result) = worker.poll(now) {
                        finished.push(Finished {
                            thread: thread.clone(),
                            turn: capture.turn,
                            target: capture.target.clone(),
                            result,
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
        self.active
            .drain()
            .filter_map(|(thread, capture)| {
                let Phase::Finishing(worker) = capture.phase else {
                    return None;
                };
                let remaining = worker.until.saturating_duration_since(Instant::now());
                Some(Finished {
                    thread,
                    turn: capture.turn,
                    target: capture.target,
                    result: worker.answer.recv_timeout(remaining).ok(),
                })
            })
            .collect()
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

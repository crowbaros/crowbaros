use super::dialect::{ReadReports, WorkerBatch, WorkerLinks};
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create, timerfd_settime,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::task::Poll;
use std::time::Duration;

enum Found {
    Launch(Option<WorkerBatch>),
    Reports(BTreeMap<String, String>),
}

static AVAILABLE_READERS: AtomicUsize = AtomicUsize::new(32);

struct Reader<'a>(&'a AtomicUsize);

impl<'a> Reader<'a> {
    fn take(available: &'a AtomicUsize) -> Option<Self> {
        available
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .ok()?;
        Some(Self(available))
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

struct Lookup {
    timer: Arc<OwnedFd>,
    result: mpsc::Receiver<Found>,
}

fn arm(timer: &OwnedFd, delay: Duration) -> Option<()> {
    let spec = Itimerspec {
        it_interval: Timespec::default(),
        it_value: delay.try_into().ok()?,
    };
    timerfd_settime(timer, TimerfdTimerFlags::empty(), &spec).ok()?;
    Some(())
}

impl Lookup {
    fn start(read: impl FnOnce() -> Found + Send + 'static) -> Option<Self> {
        let reader = Reader::take(&AVAILABLE_READERS)?;
        let timer = Arc::new(
            timerfd_create(
                TimerfdClockId::Monotonic,
                TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
            )
            .ok()?,
        );
        arm(&timer, Duration::from_secs(1))?;
        let wake = Arc::clone(&timer);
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("worker-records".into())
            .spawn(move || {
                let found = read();
                drop(reader);
                let _ = tx.send(found);
                arm(&wake, Duration::from_nanos(1));
            })
            .ok()?;
        Some(Self { timer, result })
    }

    fn poll(&self) -> Poll<Option<Found>> {
        match self.result.try_recv() {
            Ok(found) => Poll::Ready(Some(found)),
            Err(mpsc::TryRecvError::Disconnected) => Poll::Ready(None),
            Err(mpsc::TryRecvError::Empty) => {
                if rustix::io::read(&*self.timer, &mut [0u8; 8]).is_ok() {
                    Poll::Ready(self.result.try_recv().ok())
                } else {
                    Poll::Pending
                }
            }
        }
    }
}

pub(crate) struct WorkerTurn {
    pub(super) root: String,
    links: Option<Box<dyn WorkerLinks>>,
    members: BTreeSet<String>,
    readers: Vec<ReadReports>,
    replies: BTreeMap<String, String>,
    lookup: Option<Lookup>,
    pub(super) requests: Vec<u64>,
}

impl WorkerTurn {
    pub(super) fn new(root: &str, links: Box<dyn WorkerLinks>) -> Box<Self> {
        Box::new(Self {
            root: root.to_owned(),
            links: Some(links),
            members: BTreeSet::new(),
            readers: Vec::new(),
            replies: BTreeMap::new(),
            lookup: None,
            requests: Vec::new(),
        })
    }

    pub(super) fn fd(&self) -> Option<RawFd> {
        Some(self.lookup.as_ref()?.timer.as_raw_fd())
    }

    pub(super) fn observe(&mut self, update: &Value) {
        if let Some(read) = self.links.as_mut().and_then(|links| links.launch(update)) {
            self.lookup = Lookup::start(move || Found::Launch(read()));
        }
    }

    pub(super) fn poll(&mut self) -> Poll<Option<WorkerBatch>> {
        let Some(lookup) = &self.lookup else {
            return Poll::Ready(None);
        };
        let Poll::Ready(found) = lookup.poll() else {
            return Poll::Pending;
        };
        self.lookup = None;
        match found {
            Some(Found::Launch(batch)) => return Poll::Ready(batch),
            Some(Found::Reports(replies)) => self.replies = replies,
            None => self.links = None,
        }
        Poll::Ready(None)
    }

    pub(super) fn attach(&mut self, batch: &[super::Worker], reports: ReadReports) {
        self.members.extend(batch.iter().map(|w| w.session_id.clone()));
        self.readers.push(reports);
    }

    pub(super) fn contains(&self, session: &str) -> bool {
        self.members.contains(session)
    }

    pub(super) fn read_reports(&mut self) -> bool {
        if self.readers.is_empty() {
            return false;
        }
        let readers = std::mem::take(&mut self.readers);
        self.lookup = Lookup::start(move || Found::Reports(readers.into_iter().flat_map(|read| read()).collect()));
        self.lookup.is_some()
    }

    pub(super) fn reports(&self) -> impl Iterator<Item = (&String, Option<&str>)> {
        self.members
            .iter()
            .map(|id| (id, self.replies.get(id).map(String::as_str)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::event::{PollFd, PollFlags, poll};

    #[test]
    fn a_reader_counts_against_the_limit_until_it_finishes() {
        let available = AtomicUsize::new(1);
        let first = Reader::take(&available).unwrap();
        assert!(Reader::take(&available).is_none());
        drop(first);
        assert!(Reader::take(&available).is_some());
    }

    #[test]
    fn worker_lookups_release_the_stream_when_the_record_is_slow_or_missing() {
        let (tx, rx) = mpsc::channel();
        let wait = Lookup::start(move || {
            let _ = rx.recv();
            Found::Launch(None)
        })
        .unwrap();
        assert!(wait.poll().is_pending());
        arm(&wait.timer, Duration::from_nanos(1)).unwrap();
        let timeout = Timespec::try_from(Duration::from_secs(20)).unwrap();
        let mut fds = [PollFd::new(&*wait.timer, PollFlags::IN)];
        assert_eq!(poll(&mut fds, Some(&timeout)).unwrap(), 1);
        assert!(matches!(wait.poll(), Poll::Ready(None)));
        drop(wait);
        tx.send(()).unwrap();
        let next = Lookup::start(|| Found::Reports(BTreeMap::new())).unwrap();
        let mut fds = [PollFd::new(&*next.timer, PollFlags::IN)];
        assert_eq!(poll(&mut fds, Some(&timeout)).unwrap(), 1);
        assert!(matches!(next.poll(), Poll::Ready(Some(Found::Reports(_)))));
    }
}

//! The event loop: one thread, waiting on `epoll`.
//!
//! Every source the compositor watches is a descriptor registered here with a
//! [`Token`] that says what it is. The loop hands back the tokens that are
//! ready, and the compositor decides what each means. No source holds a
//! callback, so nothing here borrows the compositor while it runs.
//!
//! Timers live in the loop itself, as deadlines in a heap. The loop waits
//! until the next one, so a still compositor wakes on nothing.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashSet, VecDeque},
    io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use rustix::{
    event::{EventfdFlags, PollFd, PollFlags, Timespec, epoll, eventfd, poll},
    io::Errno,
};

/// What a ready descriptor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Token {
    /// A path socket clients connect to, by its index.
    Listener(usize),
    /// A connected client.
    Client(u64),
    /// Work handed to the compositor from another thread.
    Waker,
    /// A descriptor the backend watches, by the backend's own number.
    Backend(u64),
    /// The shell's control channel's listener.
    ControlListener,
    /// A control connection.
    Control(u64),
    /// A surface's commit held for its acquire point.
    Held(u64),
    /// The unlock authority's listener (see `lock.rs`).
    AuthorityListener,
    /// A bounded text selection read for the shell.
    Clipboard,
    /// A per-thread Wayland socket listener, by thread socket ID.
    ThreadListener(u64),
    /// The root helper's ask socket listener.
    RootHelperListener,
    /// A connected root helper ask stream.
    RootHelper(u64),
    /// A bounded primary-selection or clipboard read for a global Quote.
    Quote,
    /// The launcher has ended the visit for this Wayland client.
    IdlePermission(u64),
}

impl Token {
    fn encode(self) -> u64 {
        let (kind, value) = match self {
            Token::Listener(index) => (1, index as u64),
            Token::Client(id) => (2, id),
            Token::Waker => (5, 0),
            Token::Backend(source) => (6, source),
            Token::ControlListener => (7, 0),
            Token::Control(id) => (8, id),
            Token::Held(surface) => (9, surface),
            Token::AuthorityListener => (10, 0),
            Token::Clipboard => (12, 0),
            Token::ThreadListener(id) => (14, id),
            Token::RootHelperListener => (15, 0),
            Token::RootHelper(id) => (16, id),
            Token::Quote => (17, 0),
            Token::IdlePermission(id) => (18, id),
        };
        debug_assert!(value < 1 << 56);
        (kind << 56) | value
    }

    fn decode(data: u64) -> Option<Self> {
        let value = data & ((1 << 56) - 1);
        Some(match data >> 56 {
            1 => Token::Listener(value as usize),
            2 => Token::Client(value),
            5 => Token::Waker,
            6 => Token::Backend(value),
            7 => Token::ControlListener,
            8 => Token::Control(value),
            9 => Token::Held(value),
            10 => Token::AuthorityListener,
            12 => Token::Clipboard,
            14 => Token::ThreadListener(value),
            15 => Token::RootHelperListener,
            16 => Token::RootHelper(value),
            17 => Token::Quote,
            18 => Token::IdlePermission(value),
            _ => return None,
        })
    }
}

/// What a descriptor is ready for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readiness {
    pub readable: bool,
    pub writable: bool,
    /// The peer hung up, or the descriptor failed.
    pub hung_up: bool,
}

/// A timer the compositor set. It names what to do when it runs out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimerKey {
    /// Listen again on a path socket that could not accept.
    RetryListener(usize),
    /// Listen again on a per-thread Wayland socket that could not accept.
    RetryThreadListener(u64),
    /// One frame time after the draw with this number on this output, for a
    /// backend that does not hear when the display shows a frame.
    FrameWait(u64, u64),
    /// Render-late deadline before the next vertical blank on this output, for
    /// this schedule generation.
    DrawDeadline(u64, u64),
    /// One frame time after the off-screen draw with this number on a hidden
    /// workspace driven or captured by the Agent.
    OffscreenFrameWait(u32, u64),
    /// The session may have been idle long enough to lock (see `lock.rs`).
    IdleLock,
    /// Disconnect a retired idle client that kept its Wayland connection open.
    IdleArtGone(u64),
    /// A clipboard source did not finish in time.
    Clipboard(u64),
    /// A global Quote selection read did not finish in time.
    Quote(u64),
    /// A control connection's `lock` has waited long enough for the
    /// displays to show the session locked (see `lock.rs`).
    LockShown(u64),
    /// The lock screen has waited long enough for the recorder (see `lock.rs`).
    LockScreenHeld,
    /// A transient capture outline around a captured window or display expired.
    CaptureOutline(u64),
    /// An Agent input op waiting for a window commit timed out.
    AgentInputWait(u64),
    /// The next paced pointer glide, drag, multi-click, or typing step for an Agent input op.
    AgentInputPace(u64),
    BridgeDelivery(u64),
    /// The next capture frame on a streaming `ext_image_copy_capture_session_v1` is due.
    CapturePace(u64),
    /// A parked capture frame after frame 1 waited past the probe grace and promotes its session to a stream.
    CaptureStreamPromote(u64),
    /// An open capture stream sat idle with no waiting frame past the idle timeout.
    CaptureStreamIdle(u64),
    /// Earliest active human step-in hold deadline expired (notifies `crowbar_agent_ops_v1` watchers).
    HumanHoldCheck,
    /// An active ask has been shown unchanged and uncovered for 500 ms.
    AskDwell(u64),
    /// Periodic repaint tick while an active ask's 500 ms wait fills its progress bar.
    AskProgress(u64),
    /// Backspace is held over an identity check's field, and erases again.
    IdentityCheckRepeat,
    /// An identity check's asker left a while ago, and its card closes.
    IdentityCheckLeft,
    /// A window asked to close through `crowbar_windows_v1` neither went
    /// nor opened a dialog in time.
    CloseWait(u64),
    /// A window's tree was asked of Lever's bridge, and has not come.
    TreeWait(u64),
    /// No thread has read a watched window's tree for a while.
    TreeIdle(u64),
    /// A timed YOLO mode's deadline may have come.
    YoloDeadline,
    /// A thread's queue of virtual keyboard and pointer events may run again
    /// (`virtual_input/queue.rs`).
    VirtualInput(u64),
    /// Debounced display layout persistence after interactive scaling.
    LayoutSave,
    OutputTrial(u64),
    RetryFrame(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TimerId(u64);

/// What one wait found: the ready descriptors, and the timers that ran out.
pub type Woken = (Vec<(Token, Readiness)>, Vec<TimerKey>);

#[derive(Debug, PartialEq, Eq)]
enum Wait {
    Epoll(Option<Timespec>),
    Poll(Timespec),
}

impl Wait {
    fn for_timeout(timeout: Option<Duration>) -> Self {
        let Some(timeout) = timeout else {
            return Self::Epoll(None);
        };
        let time = Timespec {
            tv_sec: timeout.as_secs() as _,
            tv_nsec: i64::from(timeout.subsec_nanos()) as _,
        };
        if time.tv_nsec % 1_000_000 == 0 {
            Self::Epoll(Some(time))
        } else {
            Self::Poll(time)
        }
    }
}

pub struct EventLoop {
    epoll: OwnedFd,
    events: Vec<epoll::Event>,
    timers: BinaryHeap<Reverse<(Instant, TimerId)>>,
    keys: std::collections::HashMap<TimerId, TimerKey>,
    cancelled: HashSet<TimerId>,
    next_timer: u64,
    waker: Arc<Waker>,
}

/// Work from another thread, run on the compositor's.
pub type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

/// Wakes the loop from another thread. Only tests and signal handling need
/// it.
pub struct Waker {
    fd: OwnedFd,
}

impl Waker {
    pub fn wake(&self) {
        let _ = rustix::io::write(&self.fd, &1u64.to_ne_bytes());
    }

    fn drain(&self) {
        let mut buffer = [0u8; 8];
        let _ = rustix::io::read(&self.fd, &mut buffer);
    }
}

/// Jobs for the compositor's thread, and the waker that tells it they wait.
pub struct Remote<S> {
    jobs: Arc<Mutex<VecDeque<Job<S>>>>,
    waker: Arc<Waker>,
}

impl<S> Clone for Remote<S> {
    fn clone(&self) -> Self {
        Remote {
            jobs: self.jobs.clone(),
            waker: self.waker.clone(),
        }
    }
}

impl<S> Remote<S> {
    pub fn new(event_loop: &EventLoop) -> Self {
        Remote {
            jobs: Arc::default(),
            waker: event_loop.waker.clone(),
        }
    }

    pub fn send(&self, job: Job<S>) {
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(job);
        self.waker.wake();
    }

    /// The jobs that wait, taken.
    pub fn take(&self) -> VecDeque<Job<S>> {
        std::mem::take(&mut *self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    }
}

impl EventLoop {
    pub fn new() -> io::Result<Self> {
        let epoll = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        let waker = Arc::new(Waker {
            fd: eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?,
        });
        let event_loop = EventLoop {
            epoll,
            events: Vec::with_capacity(64),
            timers: BinaryHeap::new(),
            keys: Default::default(),
            cancelled: HashSet::new(),
            next_timer: 0,
            waker,
        };
        event_loop.add(event_loop.waker.fd.as_fd(), Token::Waker, false)?;
        Ok(event_loop)
    }

    fn flags(writable: bool) -> epoll::EventFlags {
        let mut flags = epoll::EventFlags::IN | epoll::EventFlags::RDHUP;
        if writable {
            flags |= epoll::EventFlags::OUT;
        }
        flags
    }

    /// Watches a descriptor. It is reported readable, and writable too if
    /// `writable`.
    pub fn add(&self, fd: BorrowedFd<'_>, token: Token, writable: bool) -> io::Result<()> {
        epoll::add(
            &self.epoll,
            fd,
            epoll::EventData::new_u64(token.encode()),
            Self::flags(writable),
        )?;
        Ok(())
    }

    /// Changes whether a watched descriptor is reported writable.
    pub fn set_writable(&self, fd: BorrowedFd<'_>, token: Token, writable: bool) -> io::Result<()> {
        epoll::modify(
            &self.epoll,
            fd,
            epoll::EventData::new_u64(token.encode()),
            Self::flags(writable),
        )?;
        Ok(())
    }

    /// Stops watching a descriptor.
    pub fn remove(&self, fd: BorrowedFd<'_>) {
        let _ = epoll::delete(&self.epoll, fd);
    }

    /// Sets a timer that runs out at `deadline`.
    pub fn set_timer(&mut self, deadline: Instant, key: TimerKey) -> TimerId {
        self.next_timer += 1;
        let id = TimerId(self.next_timer);
        self.timers.push(Reverse((deadline, id)));
        self.keys.insert(id, key);
        id
    }

    pub fn cancel_timer(&mut self, id: TimerId) {
        if self.keys.remove(&id).is_some() {
            self.cancelled.insert(id);
        }
    }

    /// Whether a timer is still to run out: set, not cancelled, and not yet
    /// handed out by [`EventLoop::wait`].
    ///
    /// A turn takes the timers that ran out before it reads its clients, so
    /// a client can replace a timer whose turn to run has already come. The
    /// old timer still runs after that. Its handler tells by asking this of
    /// the timer it holds now: if that one is still set, the handler is
    /// running for the timer it replaced.
    pub fn timer_is_set(&self, id: TimerId) -> bool {
        self.keys.contains_key(&id)
    }

    /// When a timer that has not run runs out.
    #[cfg(test)]
    pub(crate) fn timer_due_for_test(&self, id: TimerId) -> Option<Instant> {
        self.timers
            .iter()
            .find_map(|Reverse((due, timer))| (*timer == id).then_some(*due))
    }

    /// The timers that have run out, earliest first.
    fn due_timers(&mut self, now: Instant) -> Vec<TimerKey> {
        let mut due = Vec::new();
        while let Some(Reverse((deadline, id))) = self.timers.peek().copied() {
            if deadline > now {
                break;
            }
            self.timers.pop();
            if self.cancelled.remove(&id) {
                continue;
            }
            if let Some(key) = self.keys.remove(&id) {
                due.push(key);
            }
        }
        due
    }

    fn next_deadline(&mut self) -> Option<Instant> {
        while let Some(Reverse((deadline, id))) = self.timers.peek().copied() {
            if self.cancelled.remove(&id) {
                self.timers.pop();
                continue;
            }
            return Some(deadline);
        }
        None
    }

    fn wait_for_events(&mut self, timeout: Option<Duration>) -> rustix::io::Result<()> {
        self.events.clear();
        let timespec = match Wait::for_timeout(timeout) {
            Wait::Epoll(time) => time,
            Wait::Poll(time) => {
                let mut ready = [PollFd::new(&self.epoll, PollFlags::IN)];
                if poll(&mut ready, Some(&time))? == 0 {
                    return Ok(());
                }
                Some(Timespec::default())
            }
        };
        epoll::wait(
            &self.epoll,
            rustix::buffer::spare_capacity(&mut self.events),
            timespec.as_ref(),
        )?;
        Ok(())
    }

    /// Waits for descriptors or a timer, for at most `limit`. Returns the
    /// ready descriptors and the timers that ran out.
    pub fn wait(&mut self, limit: Option<Duration>) -> io::Result<Woken> {
        let now = Instant::now();
        let until_timer = self
            .next_deadline()
            .map(|deadline| deadline.saturating_duration_since(now));
        let timeout = match (limit, until_timer) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match self.wait_for_events(timeout) {
            Ok(()) | Err(Errno::INTR) => {}
            Err(errno) => return Err(errno.into()),
        }
        let mut ready = Vec::with_capacity(self.events.len());
        for event in &self.events {
            let flags = event.flags;
            let Some(token) = Token::decode(event.data.u64()) else {
                continue;
            };
            if token == Token::Waker {
                self.waker.drain();
            }
            ready.push((
                token,
                Readiness {
                    readable: flags.contains(epoll::EventFlags::IN),
                    writable: flags.contains(epoll::EventFlags::OUT),
                    hung_up: flags
                        .intersects(epoll::EventFlags::HUP | epoll::EventFlags::ERR | epoll::EventFlags::RDHUP),
                },
            ));
        }
        let timers = self.due_timers(Instant::now());
        Ok((ready, timers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn tokens_survive_the_kernel() {
        for token in [Token::Listener(3), Token::Client(1 << 40), Token::Held(7), Token::Waker] {
            assert_eq!(Token::decode(token.encode()), Some(token));
        }
        assert_eq!(Token::decode(0), None);
    }

    #[test]
    fn a_readable_socket_is_reported() {
        let mut event_loop = EventLoop::new().unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        event_loop.add(b.as_fd(), Token::Client(9), false).unwrap();
        use std::io::Write;
        (&a).write_all(b"x").unwrap();
        for timeout in [Duration::from_secs(1), Duration::from_micros(500)] {
            let (ready, _) = event_loop.wait(Some(timeout)).unwrap();
            assert!(
                ready
                    .iter()
                    .any(|(token, readiness)| *token == Token::Client(9) && readiness.readable)
            );
        }
    }

    #[test]
    fn timers_run_out_in_order_and_cancelled_ones_do_not() {
        let mut event_loop = EventLoop::new().unwrap();
        let now = Instant::now();
        event_loop.set_timer(now + Duration::from_millis(20), TimerKey::RetryListener(2));
        let cancelled = event_loop.set_timer(now + Duration::from_millis(10), TimerKey::RetryListener(9));
        event_loop.set_timer(now + Duration::from_millis(5), TimerKey::RetryListener(1));
        event_loop.cancel_timer(cancelled);
        let mut seen = Vec::new();
        while seen.len() < 2 {
            let (_, timers) = event_loop.wait(Some(Duration::from_secs(1))).unwrap();
            seen.extend(timers);
        }
        assert_eq!(seen, [TimerKey::RetryListener(1), TimerKey::RetryListener(2)]);
    }

    #[test]
    fn a_timer_is_set_until_it_runs_out_or_is_cancelled() {
        let mut event_loop = EventLoop::new().unwrap();
        let now = Instant::now();
        let due = event_loop.set_timer(now + Duration::from_millis(5), TimerKey::RetryListener(1));
        let cancelled = event_loop.set_timer(now + Duration::from_secs(60), TimerKey::RetryListener(2));
        let later = event_loop.set_timer(now + Duration::from_secs(60), TimerKey::RetryListener(3));
        assert!(event_loop.timer_is_set(due) && event_loop.timer_is_set(cancelled) && event_loop.timer_is_set(later));
        event_loop.cancel_timer(cancelled);
        assert!(!event_loop.timer_is_set(cancelled));
        let mut seen = Vec::new();
        while seen.is_empty() {
            let (_, timers) = event_loop.wait(Some(Duration::from_secs(1))).unwrap();
            seen.extend(timers);
        }
        assert_eq!(seen, [TimerKey::RetryListener(1)]);
        assert!(!event_loop.timer_is_set(due));
        assert!(event_loop.timer_is_set(later));
    }

    #[test]
    fn a_still_loop_waits_for_its_limit() {
        let mut event_loop = EventLoop::new().unwrap();
        let started = Instant::now();
        let (ready, timers) = event_loop.wait(Some(Duration::from_millis(30))).unwrap();
        assert!(ready.is_empty() && timers.is_empty());
        assert!(started.elapsed() >= Duration::from_millis(25));
    }

    #[test]
    fn only_fractional_millisecond_waits_need_poll() {
        assert_eq!(Wait::for_timeout(None), Wait::Epoll(None));
        for time in [Duration::ZERO, Duration::from_millis(1001)] {
            assert_eq!(
                Wait::for_timeout(Some(time)),
                Wait::Epoll(Some(time.try_into().unwrap()))
            );
        }
        for time in [Duration::from_micros(250), Duration::from_micros(1_001_250)] {
            assert_eq!(Wait::for_timeout(Some(time)), Wait::Poll(time.try_into().unwrap()));
        }
    }

    #[test]
    fn work_from_another_thread_wakes_the_loop() {
        let mut event_loop = EventLoop::new().unwrap();
        let remote: Remote<u32> = Remote::new(&event_loop);
        let sender = remote.clone();
        std::thread::spawn(move || sender.send(Box::new(|value| *value += 1)));
        let (ready, _) = event_loop.wait(Some(Duration::from_secs(5))).unwrap();
        assert!(ready.iter().any(|(token, _)| *token == Token::Waker));
        let mut value = 0;
        for job in remote.take() {
            job(&mut value);
        }
        assert_eq!(value, 1);
    }
}

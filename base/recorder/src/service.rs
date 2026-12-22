// SPDX-License-Identifier: MIT
//! The one recording, and everyone who asks about it.

use crate::desktop::{Notice, Word};
use crate::recording::{self, Options, Outcome, Progress, Stop};
use crowbar_fs::capture::{Abandoned, Claim, Kind};
use crowbar_ipc::cgroup::{CgroupCaller, DEFAULT_LEVER_CGROUP_PATH, caller_for_peer_under};
use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
use crowbar_ipc::peer_cred;
use crowbar_protocol::recorder::{Ending, Event, MAX_LINE, Refusal, Reply, Request, Saved, State, Target};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::io::{self, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const MAX_CLIENTS: usize = 32;
const MAX_SUBSCRIBERS: usize = 16;
const WAITING_EVENTS: usize = 32;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
const RECOVERY_INTERVAL: Duration = Duration::from_millis(250);
/// How long an encoder left by a killed recorder has to finish its file.
const RECOVERY_LIMIT: Duration = Duration::from_secs(60);

/// Who a socket is for.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Door {
    /// The shell's account.
    Shell(u32),
    /// The person's account, less the threads that run in it.
    Person(u32),
}

type Finished = Result<Saved, (Refusal, String)>;

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Starting(Target),
    Recording(Target, Instant),
    Saving,
}

#[derive(Default)]
struct Inner {
    phase: Phase,
    stop: Arc<Stop>,
    waiting: Vec<SyncSender<Finished>>,
    subscribers: Vec<SyncSender<Event>>,
    leaving: bool,
}

impl Inner {
    fn state(&self) -> State {
        match &self.phase {
            Phase::Idle => State::Idle,
            Phase::Starting(target) => State::Starting { target: target.clone() },
            Phase::Recording(target, since) => State::Recording {
                target: target.clone(),
                elapsed_ms: u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
            Phase::Saving => State::Saving,
        }
    }

    fn tell(&mut self, event: &Event) {
        self.subscribers
            .retain(|subscriber| subscriber.try_send(event.clone()).is_ok());
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        let status = self.state();
        self.tell(&Event::State { status });
    }
}

pub(crate) struct Service {
    options: Options,
    inner: Mutex<Inner>,
    idle: Condvar,
    clients: Arc<()>,
    words: SyncSender<Word>,
}

fn refused(refusal: Refusal, message: impl Into<String>) -> Reply {
    Reply::Refused {
        refusal,
        message: message.into(),
    }
}

fn thread_refused() -> Reply {
    refused(Refusal::Thread, "Only the person can record the screen.")
}

/// Whether the caller at `door` may ask, or the refusal to give it. An error
/// is a caller with nothing to say to.
fn admit(stream: &UnixStream, door: Door, lever: &str) -> io::Result<Option<Reply>> {
    let peer = peer_cred(stream)?;
    let (Door::Shell(uid) | Door::Person(uid)) = door;
    if peer.uid != uid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if matches!(door, Door::Person(_)) && caller_for_peer_under(stream, peer.pid, lever)? != CgroupCaller::Other {
        return Ok(Some(thread_refused()));
    }
    Ok(None)
}

impl Service {
    pub(crate) fn new(options: Options, words: SyncSender<Word>) -> Arc<Self> {
        Arc::new(Self {
            options,
            inner: Mutex::default(),
            idle: Condvar::new(),
            clients: Arc::new(()),
            words,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer everyone who connects to `listener`, on a thread of its own.
    pub(crate) fn listen(self: &Arc<Self>, listener: UnixListener, door: Door) -> io::Result<()> {
        let service = Arc::clone(self);
        thread::Builder::new().name("recorder-listen".into()).spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                if Arc::strong_count(&service.clients) > MAX_CLIENTS {
                    continue;
                }
                let ticket = Arc::clone(&service.clients);
                let service = Arc::clone(&service);
                let _ = thread::Builder::new().name("recorder-client".into()).spawn(move || {
                    let _ticket = ticket;
                    let _ = service.client(&stream, door);
                });
            }
        })?;
        Ok(())
    }

    fn client(self: &Arc<Self>, mut stream: &UnixStream, door: Door) -> io::Result<()> {
        stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
        stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
        let refusal = admit(stream, door, DEFAULT_LEVER_CGROUP_PATH)?;
        let line = read_buffered_bounded_bytes(&mut BufReader::new(stream), MAX_LINE, false);
        if let Some(refusal) = refusal {
            return write_json_line(&mut stream, &refusal).map_err(io::Error::other);
        }
        let Some(request) = line.ok().and_then(|line| serde_json::from_slice(&line).ok()) else {
            let reply = refused(Refusal::BadRequest, "The recorder could not read that request.");
            return write_json_line(&mut stream, &reply).map_err(io::Error::other);
        };
        let reply = match request {
            Request::Start { target, pointer } => self.start(target, pointer),
            Request::Stop => self.stop(),
            Request::Status => Reply::Status {
                status: self.lock().state(),
            },
            Request::Subscribe => return self.publish(stream),
        };
        write_json_line(&mut stream, &reply).map_err(io::Error::other)
    }

    fn start(self: &Arc<Self>, target: Target, pointer: bool) -> Reply {
        let (first, answer) = sync_channel(1);
        {
            let mut inner = self.lock();
            if inner.leaving {
                return refused(Refusal::Unavailable, "The recorder is shutting down.");
            }
            if !matches!(inner.phase, Phase::Idle) {
                return refused(Refusal::AlreadyRecording, "A recording is already running.");
            }
            inner.stop = Arc::default();
            let stop = Arc::clone(&inner.stop);
            inner.enter(Phase::Starting(target.clone()));
            let service = Arc::clone(self);
            let spawned = thread::Builder::new()
                .name("recorder-recording".into())
                .spawn(move || service.record(target, pointer, &stop, &first));
            if let Err(error) = spawned {
                inner.enter(Phase::Idle);
                return refused(Refusal::Unavailable, format!("Recording could not start: {error}"));
            }
        }
        answer
            .recv()
            .unwrap_or_else(|_| refused(Refusal::Unavailable, "Recording could not start."))
    }

    fn record(&self, target: Target, pointer: bool, stop: &Stop, first: &SyncSender<Reply>) {
        let outcome = recording::record(&self.options, &target, pointer, stop, &|progress| match progress {
            Progress::Started(at) => {
                self.lock().enter(Phase::Recording(target.clone(), at));
                let _ = first.try_send(Reply::Started);
            }
            Progress::Saving => self.lock().enter(Phase::Saving),
        });
        self.settle(outcome, first);
    }

    fn settle(&self, outcome: Outcome, first: &SyncSender<Reply>) {
        let refusal = match &outcome {
            Outcome::Refused(refusal, message) => Some(refused(*refusal, message)),
            Outcome::Saved(_) | Outcome::Lost(_) => None,
        };
        let finished = match &outcome {
            Outcome::Refused(..) => Err((Refusal::NotRecording, "The recording had not begun.".to_owned())),
            Outcome::Saved(saved) => Ok(saved.clone()),
            Outcome::Lost(message) => Err((Refusal::Unavailable, message.clone())),
        };
        self.announce(outcome);
        let mut inner = self.lock();
        inner.enter(Phase::Idle);
        for waiter in inner.waiting.drain(..) {
            let _ = waiter.try_send(finished.clone());
        }
        if let Some(refusal) = refusal {
            let _ = first.try_send(refusal);
        }
        self.idle.notify_all();
    }

    fn announce(&self, outcome: Outcome) {
        let event = match outcome {
            Outcome::Refused(..) => return,
            Outcome::Saved(saved) => Event::Saved(saved),
            Outcome::Lost(message) => Event::Lost { message },
        };
        if let Some(notice) = Notice::of(&event) {
            let _ = self.words.try_send(Word::Notice(notice));
        }
        self.lock().tell(&event);
    }

    fn stop(&self) -> Reply {
        let (finished, answer) = sync_channel(1);
        {
            let mut inner = self.lock();
            if matches!(inner.phase, Phase::Idle) {
                return refused(Refusal::NotRecording, "Nothing is being recorded.");
            }
            inner.stop.ask(Ending::Stopped, false);
            inner.waiting.push(finished);
        }
        match answer.recv() {
            Ok(Ok(saved)) => Reply::Saved(saved),
            Ok(Err((refusal, message))) => refused(refusal, message),
            Err(_) => refused(Refusal::Unavailable, "The recorder is shutting down."),
        }
    }

    fn subscribe(&self) -> Option<(State, Receiver<Event>)> {
        let mut inner = self.lock();
        if inner.subscribers.len() >= MAX_SUBSCRIBERS {
            return None;
        }
        let (sender, events) = sync_channel(WAITING_EVENTS);
        inner.subscribers.push(sender);
        Some((inner.state(), events))
    }

    fn publish(&self, mut stream: &UnixStream) -> io::Result<()> {
        let Some((status, events)) = self.subscribe() else {
            let reply = refused(Refusal::Unavailable, "Too many programs follow the recorder.");
            return write_json_line(&mut stream, &reply).map_err(io::Error::other);
        };
        write_json_line(&mut stream, &Event::State { status }).map_err(io::Error::other)?;
        while !hung_up(stream) {
            match events.recv_timeout(Duration::from_secs(1)) {
                Ok(event) => write_json_line(&mut stream, &event).map_err(io::Error::other)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    }

    /// Save what a killed recorder left, on a thread of its own. The drafts
    /// are listed before this returns, so call it before anyone can start a
    /// recording.
    pub(crate) fn recover(self: &Arc<Self>) -> io::Result<()> {
        let left = Kind::Recording.abandoned(&self.options.home)?;
        if left.is_empty() {
            return Ok(());
        }
        let service = Arc::clone(self);
        thread::Builder::new()
            .name("recorder-recover".into())
            .spawn(move || service.adopt(left, Instant::now() + RECOVERY_LIMIT))?;
        Ok(())
    }

    fn adopt(&self, mut left: Vec<Abandoned>, by: Instant) {
        loop {
            left.retain(|abandoned| match abandoned.claim() {
                Ok(Claim::Draft(draft)) => {
                    match recording::keep(draft, Ending::Interrupted, self.options.disk, false) {
                        Outcome::Lost(message) => eprintln!("An interrupted recording was not kept: {message}"),
                        outcome => self.announce(outcome),
                    }
                    false
                }
                Ok(Claim::Busy) => true,
                Ok(Claim::Gone) => false,
                Err(error) => {
                    eprintln!("Could not take over an interrupted recording: {error}");
                    false
                }
            });
            if left.is_empty() {
                return;
            }
            if Instant::now() >= by {
                eprintln!("{} interrupted recordings are still being written.", left.len());
                return;
            }
            thread::sleep(RECOVERY_INTERVAL);
        }
    }

    /// End any recording and take no more, waiting until it is saved and no
    /// longer than `most`.
    pub(crate) fn leave(&self, most: Duration) {
        let mut inner = self.lock();
        inner.leaving = true;
        inner.stop.ask(Ending::Interrupted, true);
        let _saved = self
            .idle
            .wait_timeout_while(inner, most, |inner| !matches!(inner.phase, Phase::Idle))
            .unwrap_or_else(PoisonError::into_inner);
    }
}

fn hung_up(stream: &UnixStream) -> bool {
    let mut fds = [PollFd::new(stream, PollFlags::IN)];
    loop {
        match poll(&mut fds, Some(&Timespec::default())) {
            Err(Errno::INTR) => {}
            Ok(0) => return false,
            _ => return true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own_group() -> String {
        std::fs::read_to_string("/proc/self/cgroup")
            .unwrap()
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .unwrap()
            .to_owned()
    }

    #[test]
    fn a_door_opens_to_its_own_account_and_the_persons_never_to_the_agents_side() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let uid = crowbar_ipc::current_euid();
        for door in [Door::Shell(uid + 1), Door::Person(uid + 1)] {
            let error = admit(&ours, door, DEFAULT_LEVER_CGROUP_PATH).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
        let group = own_group();
        if group == "/" {
            eprintln!("skipped: this process has no control group of its own to stand in for a thread's");
            return;
        }
        assert_eq!(admit(&ours, Door::Person(uid), &group).unwrap(), Some(thread_refused()));
        assert_eq!(admit(&ours, Door::Shell(uid), &group).unwrap(), None);
        assert_eq!(admit(&ours, Door::Person(uid), "/another-group").unwrap(), None);
    }
}

//! The recordings threads have made for them: each one's worker
//! ([`crate::recorder`]), and the tool call that waits on it. The steps that
//! start one, tell of it and keep it in a thread's record are in
//! `service/thread_recordings.rs`.

use crate::mcp;
use crate::recorder::{self, Asked, Control, News, Places};
use crate::sys;
use crowbar_protocol::lever::ThreadRecording;
use crowbar_protocol::recorder::Ending;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How long the tool waits for the person and the first picture, and how long
/// for a file to be saved: within the MCP bridge's own limit, and longer than
/// a share card waits.
const TOOL_WAIT: Duration = Duration::from_secs(195);
const _: () = assert!(TOOL_WAIT.as_secs() < mcp::BRIDGE_LONG_CALL_TIMEOUT.as_secs());
/// How long after Lever starts it looks for what recordings it no longer
/// follows became, by when the recorder has saved them.
const RECOVERY_DELAY: Duration = Duration::from_secs(10);
const RECOVERY_INTERVAL: Duration = Duration::from_secs(2);

/// The tool call that waits, and how long it may.
pub(in super::super) struct Waiter {
    pub(in super::super) peer: u64,
    pub(in super::super) until: Instant,
}

pub(in super::super) enum Stage {
    /// It asks, and waits for the person or for the first picture.
    Asking,
    /// Its share card waits, by the card's ID.
    Card(String),
    Recording,
}

/// What a tool is to say of a recording that is over, and whether there is a
/// file.
pub(in super::super) struct Finished {
    pub(in super::super) ok: bool,
    pub(in super::super) text: String,
}

pub(in super::super) struct Entry {
    pub(in super::super) thread: String,
    pub(in super::super) turn: u64,
    pub(in super::super) asked: Asked,
    pub(in super::super) places: Places,
    /// The window or display, in words.
    pub(in super::super) what: String,
    pub(in super::super) call_id: String,
    pub(in super::super) stage: Stage,
    pub(in super::super) waiter: Option<Waiter>,
    pub(in super::super) control: Arc<Control>,
    /// The file it is to be, once it has begun.
    pub(in super::super) saves_to: Option<String>,
    /// When it began, in Unix seconds.
    pub(in super::super) since: Option<u64>,
    /// The share card the person said yes to, and in which words, until the
    /// recording has used the share or does not begin.
    pub(in super::super) answered: Option<(String, String)>,
    /// Why Lever let go of it, and what to tell a tool that waits.
    pub(in super::super) ended: Option<(Ending, String)>,
}

impl Entry {
    /// What its act says before anything is known of its end.
    pub(in super::super) fn about(&self) -> ThreadRecording {
        ThreadRecording {
            what: self.what.clone(),
            since: self.since,
            saves_to: self.saves_to.clone(),
            path: None,
            length_ms: None,
            ending: None,
            desktop_sound: None,
            microphone: None,
        }
    }
}

pub(in super::super) struct Recordings {
    socket: PathBuf,
    wake: Option<(UnixStream, UnixStream)>,
    tell: mpsc::Sender<(u64, News)>,
    told: mpsc::Receiver<(u64, News)>,
    next: u64,
    entries: HashMap<u64, Entry>,
    /// What became of each thread's last recording, by the turn it was in,
    /// until a tool has said so.
    finished: HashMap<String, (u64, Finished)>,
    /// The turn of each thread in which the person ended a recording of its.
    /// It gets no other in that turn.
    ended_by_person: HashMap<String, u64>,
    tool_wait: Duration,
    /// When to look for recordings whose end Lever did not see, and since when.
    recovery: Option<(Instant, Instant)>,
}

impl Default for Recordings {
    fn default() -> Self {
        let (tell, told) = mpsc::channel();
        let wake = UnixStream::pair()
            .ok()
            .filter(|(theirs, ours)| theirs.set_nonblocking(true).is_ok() && ours.set_nonblocking(true).is_ok());
        Self {
            socket: crowbar_protocol::recorder::socket_for_caller(sys::current_uid()),
            wake,
            tell,
            told,
            next: 0,
            entries: HashMap::new(),
            finished: HashMap::new(),
            ended_by_person: HashMap::new(),
            tool_wait: TOOL_WAIT,
            recovery: None,
        }
    }
}

impl Recordings {
    pub(super) fn wake_fd(&self) -> Option<RawFd> {
        self.wake.as_ref().map(|(ours, _)| ours.as_raw_fd())
    }

    pub(super) fn next_timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        self.entries
            .values()
            .filter_map(|entry| entry.waiter.as_ref())
            .map(|waiter| waiter.until)
            .chain(self.recovery.map(|(at, _)| at))
            .map(|at| at.saturating_duration_since(now))
            .min()
    }

    pub(super) fn thread_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.entries.values().map(|entry| entry.thread.clone())
    }

    pub(in super::super) fn has_work_for_thread(&self, thread: &str) -> bool {
        self.entries.values().any(|entry| entry.thread == thread)
    }

    /// Whether the act with this call ID is of a recording that Lever follows.
    pub(in super::super) fn runs_as(&self, call_id: &str) -> bool {
        self.entries.values().any(|entry| entry.call_id == call_id)
    }

    /// Whether a tool call of the turn waits on a recording.
    pub(super) fn has_waiter_in(&self, thread: &str, turn: u64) -> bool {
        self.entries
            .values()
            .any(|entry| entry.thread == thread && entry.turn == turn && entry.waiter.is_some())
    }

    /// Lets go of each recording `picks` names, as `ending`, and has a tool
    /// that waits told `why`.
    fn end_where(&mut self, ending: Ending, why: &str, picks: impl Fn(&Entry) -> bool) {
        for entry in self.entries.values_mut() {
            if entry.ended.is_none() && picks(entry) {
                entry.ended = Some((ending, why.to_owned()));
                entry.control.let_go();
            }
        }
        if let Some((_, wake)) = &self.wake {
            let _ = (&*wake).write(&[1]);
        }
    }

    pub(super) fn end_turn(&mut self, thread: &str, turn: Option<u64>, why: &str) {
        self.end_where(Ending::TurnEnded, why, |entry| {
            entry.thread == thread && turn.is_none_or(|turn| turn == entry.turn)
        });
    }

    pub(super) fn stop(&mut self, thread: &str, turn: Option<u64>, why: &str) {
        self.end_where(Ending::PersonStopped, why, |entry| {
            entry.thread == thread && turn.is_none_or(|turn| turn == entry.turn)
        });
    }

    /// A tool's peer is gone. What it asked to begin does not, and what runs
    /// goes on.
    pub(super) fn peer_gone(&mut self, peer: u64, why: &str) {
        self.end_where(Ending::Stopped, why, |entry| {
            !matches!(entry.stage, Stage::Recording) && entry.waiter.as_ref().is_some_and(|waiter| waiter.peer == peer)
        });
        for entry in self.entries.values_mut() {
            entry.waiter = entry.waiter.take().filter(|waiter| waiter.peer != peer);
        }
    }

    /// Starts the worker of `entry` and keeps it, or gives it back with why it
    /// cannot start.
    pub(in super::super) fn work(&mut self, id: Option<u64>, entry: Entry) -> Result<(), Box<(Entry, String)>> {
        let id = id.unwrap_or_else(|| {
            self.next += 1;
            self.next
        });
        match self.start_worker(id, &entry) {
            Ok(()) => {
                self.finished.remove(&entry.thread);
                self.entries.insert(id, entry);
                Ok(())
            }
            Err(why) => Err(Box::new((entry, why))),
        }
    }

    fn start_worker(&self, id: u64, entry: &Entry) -> Result<(), String> {
        let (asked, places, control) = (entry.asked.clone(), entry.places.clone(), Arc::clone(&entry.control));
        let tell = self.tell.clone();
        let wake = self.wake.as_ref().and_then(|(_, wake)| wake.try_clone().ok());
        std::thread::Builder::new()
            .name("lever-recording".into())
            .spawn(move || {
                recorder::run(&asked, &places, &control, |news| {
                    let _ = tell.send((id, news));
                    if let Some(mut wake) = wake.as_ref() {
                        let _ = wake.write(&[1]);
                    }
                });
            })
            .map(drop)
            .map_err(|error| format!("Recording is not available right now: {error}."))
    }

    pub(in super::super) fn socket(&self) -> PathBuf {
        self.socket.clone()
    }

    /// A tool of `peer`'s waits from now.
    pub(in super::super) fn waiter(&self, peer: u64) -> Waiter {
        Waiter {
            peer,
            until: Instant::now() + self.tool_wait,
        }
    }

    pub(in super::super) fn of_thread(&mut self, thread: &str) -> Option<&mut Entry> {
        self.entries.values_mut().find(|entry| entry.thread == thread)
    }

    /// The entry whose share card is `card`.
    pub(in super::super) fn take_with_card(&mut self, card: &str) -> Option<(u64, Entry)> {
        let id = self
            .entries
            .iter()
            .find(|(_, entry)| matches!(&entry.stage, Stage::Card(held) if held == card))
            .map(|(id, _)| *id)?;
        self.entries.remove(&id).map(|entry| (id, entry))
    }

    pub(in super::super) fn take(&mut self, id: u64) -> Option<Entry> {
        self.entries.remove(&id)
    }

    pub(in super::super) fn keep(&mut self, id: u64, entry: Entry) {
        self.entries.insert(id, entry);
    }

    pub(in super::super) fn ids(&self) -> Vec<u64> {
        self.entries.keys().copied().collect()
    }

    /// What a worker told next, and of which entry.
    pub(in super::super) fn next_news(&mut self) -> Option<(u64, News)> {
        self.told.try_recv().ok()
    }

    /// Keeps what became of a thread's recording for a tool to say.
    pub(in super::super) fn finished(&mut self, thread: String, turn: u64, what: Finished) {
        self.finished.insert(thread, (turn, what));
    }

    pub(in super::super) fn person_ended_one(&mut self, thread: &str, turn: u64) {
        self.ended_by_person.insert(thread.to_owned(), turn);
    }

    /// Whether the person ended a recording that `thread` made in `turn`.
    pub(in super::super) fn person_ended_in(&self, thread: &str, turn: u64) -> bool {
        self.ended_by_person.get(thread) == Some(&turn)
    }

    /// What became of the recording that `thread` made in `turn`, once.
    pub(in super::super) fn take_finished(&mut self, thread: &str, turn: u64) -> Option<Finished> {
        self.finished
            .remove(thread)
            .filter(|(of, _)| *of == turn)
            .map(|(_, what)| what)
    }

    /// An earlier Lever left recordings whose end it did not see. The first
    /// look is in a while, and the next ones soon after.
    pub(in super::super) fn recover_later(&mut self) {
        let now = Instant::now();
        self.recovery = Some(match self.recovery {
            Some((_, since)) => (now + RECOVERY_INTERVAL, since),
            None => (now + RECOVERY_DELAY, now),
        });
    }

    /// The recorder was killed with a recording, and its next run has as long as
    /// ever to save it.
    pub(in super::super) fn recover_from_now(&mut self) {
        let now = Instant::now();
        self.recovery = Some((now + RECOVERY_INTERVAL, now));
    }

    /// How long recordings have been looked for, if it is time to look.
    pub(in super::super) fn recovery_is_due(&self) -> Option<Duration> {
        let now = Instant::now();
        self.recovery
            .filter(|(at, _)| now >= *at)
            .map(|(_, since)| now.saturating_duration_since(since))
    }

    pub(in super::super) fn recovery_is_over(&mut self) {
        self.recovery = None;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in super::super) fn set_for_test(&mut self, socket: PathBuf, tool_wait: Duration) {
        self.socket = socket;
        self.tool_wait = tool_wait;
    }

    /// Has Lever look now, as if it had looked for `past`.
    #[cfg(any(test, feature = "test-support"))]
    pub(in super::super) fn recover_now_for_test(&mut self, past: Duration) {
        if self.recovery.is_some() {
            let now = Instant::now();
            self.recovery = Some((now, now.checked_sub(past).unwrap_or(now)));
        }
    }

    pub(in super::super) fn drain_wake(&self) {
        if let Some((mut ours, _)) = self.wake.as_ref().map(|(ours, wake)| (ours, wake)) {
            let mut bytes = [0; 64];
            while matches!(ours.read(&mut bytes), Ok(count) if count > 0) {}
        }
    }
}

// SPDX-License-Identifier: MIT
//! The one recording, and everyone who asks about it.

use crate::camera::{Chosen, Lens, Loss};
use crate::capture::{NoSession, Turn};
use crate::clock::Clock;
use crate::desktop::{Notice, Word};
use crate::ffmpeg::Finish;
use crate::recording::{self, Controls, Options, Outcome, Progress};
use crate::sound::{Microphone, Sources, Wanted, default_microphone};
use crowbar_fs::capture::{Abandoned, Claim, Kind};
use crowbar_ipc::cgroup::{CgroupCaller, caller_for_peer_under};
use crowbar_ipc::line::{read_buffered_bounded_bytes, write_json_line};
use crowbar_ipc::peer_cred;
use crowbar_protocol::recorder::{
    Ending, Event, MAX_LINE, Refusal, Reply, Request, Saved, Shown, Source, Stage, State, Target,
};
use std::io::{self, BufReader, Read};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const MAX_CLIENTS: usize = 32;
const MAX_SUBSCRIBERS: usize = 16;
const WAITING_EVENTS: usize = 32;
/// How long a caller has to send its whole request, and to take each reply.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);
const RECOVERY_INTERVAL: Duration = Duration::from_millis(250);
/// How long an encoder left by a killed recorder has to finish its file.
const RECOVERY_LIMIT: Duration = Duration::from_secs(60);

/// How long a recording has to do what is asked of it while it runs.
const CHANGE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long Fulcrum has to begin the session a camera waits with.
const READY_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a start waits at the most for whoever watches that session.
const READY_SLICE: Duration = Duration::from_millis(20);

/// Who a socket is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Door {
    /// The shell's account.
    Shell(u32),
    /// The person's account, less the threads that run in it.
    Person(u32),
}

/// What became of a recording: its file, or nothing when it is in the Trash.
type Finished = Result<Option<Saved>, (Refusal, String)>;

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Starting(Target),
    Recording(Target, Clock),
    Saving,
}

/// Someone who is told of every change.
struct Subscriber {
    id: u64,
    door: Door,
    events: SyncSender<Event>,
    pending: usize,
}

#[derive(Default)]
struct Inner {
    phase: Phase,
    /// Which recording this is. It counts on from the milliseconds since the
    /// machine started, so that a recorder that starts again repeats none.
    id: u64,
    controls: Arc<Controls>,
    sources: Sources,
    camera: Source,
    /// Whether the shell started the recording.
    by_shell: bool,
    /// Counts the requests for the microphone, so that the last one stands.
    microphone_asks: u32,
    /// How much of what was asked of the recording is done.
    done: u64,
    waiting: Vec<SyncSender<Finished>>,
    subscribers: Vec<Subscriber>,
    last_subscriber: u64,
    leaving: bool,
}

impl Inner {
    fn state(&self) -> State {
        match &self.phase {
            Phase::Idle => State::Idle,
            Phase::Starting(target) => State::Starting {
                id: self.id,
                target: target.clone(),
            },
            Phase::Recording(target, clock) => State::Recording {
                id: self.id,
                target: target.clone(),
                elapsed_ms: u64::try_from(clock.elapsed(Instant::now()).as_millis()).unwrap_or(u64::MAX),
                paused: clock.is_paused(),
                desktop_sound: self.sources.desktop,
                microphone: self.sources.microphone,
                camera: self.camera,
            },
            Phase::Saving => State::Saving,
        }
    }

    /// Tell everyone who follows. Returns the shell's followers among them.
    fn tell(&mut self, event: &Event) -> Vec<u64> {
        self.subscribers.retain_mut(|subscriber| {
            if subscriber.events.try_send(event.clone()).is_err() {
                return false;
            }
            subscriber.pending += 1;
            true
        });
        self.subscribers
            .iter()
            .filter(|subscriber| matches!(subscriber.door, Door::Shell(_)))
            .map(|subscriber| subscriber.id)
            .collect()
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.tell_state();
    }

    /// Whether a camera for the shell's next recording, of `target`, has it
    /// still to come. False is one that the shell has started since.
    fn comes(&self, target: &Target) -> Result<bool, Reply> {
        match &self.phase {
            Phase::Idle if !self.leaving => Ok(true),
            Phase::Starting(started) | Phase::Recording(started, _) if self.by_shell && started == target => Ok(false),
            _ => Err(refused(Refusal::AlreadyRecording, "A recording is already running.")),
        }
    }

    /// Whether `id` names the recording there is, as no ID does.
    fn is(&self, id: Option<u64>) -> bool {
        !matches!(self.phase, Phase::Idle) && id.is_none_or(|id| id == self.id)
    }

    fn tell_state(&mut self) {
        let status = self.state();
        self.tell(&Event::State { status });
    }
}

pub(crate) struct Service {
    options: Options,
    inner: Mutex<Inner>,
    changed: Condvar,
    /// The control group of every thread.
    lever: String,
    words: SyncSender<Word>,
    lens: Arc<Lens>,
    ready: Mutex<Option<Ready>>,
}

/// A session for the recording that is about to start, open while the person
/// sees themselves before it. Fulcrum holds the lock screen back until it ends,
/// so a lock lets go of the camera first.
struct Ready {
    target: Target,
    pointer: bool,
    /// Which time the camera was asked for.
    turn: u64,
    session: Turn,
}

impl Ready {
    /// End the session, for Fulcrum to know that nothing is held for it.
    fn end(this: Option<Self>) {
        if let Some(mut ready) = this {
            let _ = ready.session.capture.close();
        }
    }
}

fn refused(refusal: Refusal, message: impl Into<String>) -> Reply {
    Reply::Refused {
        refusal,
        message: message.into(),
    }
}

fn not_recording() -> Reply {
    refused(Refusal::NotRecording, "Nothing is being recorded.")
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

/// The refusal of a camera whose session did not begin.
fn no_session(error: NoSession) -> Reply {
    match error {
        NoSession::Locked => refused(Refusal::Locked, "Unlock the desktop to record it."),
        NoSession::NoTarget => refused(Refusal::NoTarget, "That is not there to record."),
        NoSession::Failed(error) => refused(Refusal::Unavailable, format!("The camera could not be shown: {error}")),
    }
}

fn no_camera_for_others() -> Reply {
    refused(Refusal::BadRequest, "Only the desktop can turn the camera on.")
}

fn since_boot_ms() -> u64 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    now.tv_sec.unsigned_abs() * 1000 + now.tv_nsec.unsigned_abs() / 1_000_000
}

impl Service {
    pub(crate) fn new(options: Options, words: SyncSender<Word>, lever: String) -> Arc<Self> {
        Arc::new(Self {
            options,
            inner: Mutex::new(Inner {
                id: since_boot_ms(),
                ..Inner::default()
            }),
            changed: Condvar::new(),
            lever,
            words,
            lens: Arc::default(),
            ready: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer everyone who connects to `listener`, on a thread of its own. Each
    /// door has its own places, and who is refused takes none.
    pub(crate) fn listen(self: &Arc<Self>, listener: UnixListener, door: Door) -> io::Result<()> {
        let service = Arc::clone(self);
        let places = Arc::new(());
        thread::Builder::new().name("recorder-listen".into()).spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                match admit(&stream, door, &service.lever) {
                    Ok(None) => {}
                    Ok(Some(refusal)) => {
                        let _ = stream.set_nonblocking(true);
                        let _ = write_json_line(&mut &stream, &refusal);
                        continue;
                    }
                    Err(_) => continue,
                }
                if Arc::strong_count(&places) > MAX_CLIENTS {
                    continue;
                }
                let ticket = Arc::clone(&places);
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
        stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;
        let request = Before {
            stream,
            by: Instant::now() + CLIENT_TIMEOUT,
        };
        let line = read_buffered_bounded_bytes(&mut BufReader::new(request), MAX_LINE, false);
        let Some(request) = line.ok().and_then(|line| serde_json::from_slice(&line).ok()) else {
            let reply = refused(Refusal::BadRequest, "The recorder could not read that request.");
            return write_json_line(&mut stream, &reply).map_err(io::Error::other);
        };
        let reply = match request {
            Request::Start {
                target,
                pointer,
                desktop_sound,
                microphone,
            } => {
                let sound = Wanted {
                    desktop: desktop_sound,
                    microphone: microphone.then_some(Microphone { turn: 0, name: None }),
                };
                self.start(target, pointer, sound, door)
            }
            Request::Stop { id } => self.stop(id),
            Request::Discard { id } => self.discard(id),
            Request::Pause { id } => self.pause(id, true),
            Request::Resume { id } => self.pause(id, false),
            Request::Microphone { id, on } => self.turn_microphone(id, on),
            Request::Cameras | Request::Camera { .. } if !matches!(door, Door::Shell(_)) => no_camera_for_others(),
            Request::Cameras => Reply::Cameras {
                cameras: self
                    .options
                    .cameras
                    .cameras()
                    .into_iter()
                    .map(|found| found.camera)
                    .collect(),
            },
            Request::Camera { camera, stage, shown } => return self.show_camera(stream, &camera, stage, shown),
            Request::Status => Reply::Status {
                status: self.lock().state(),
            },
            Request::Subscribe => return self.publish(stream, door),
        };
        write_json_line(&mut stream, &reply).map_err(io::Error::other)
    }

    fn ready(&self) -> MutexGuard<'_, Option<Ready>> {
        self.ready.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Show the person themselves on `stream` and have their picture in the
    /// recording, as long as the connection lasts.
    fn show_camera(&self, mut stream: &UnixStream, camera: &str, stage: Stage, shown: Shown) -> io::Result<()> {
        let answer = match self.options.cameras.camera(camera) {
            Some(found) => self.hold_camera(found, stage, shown),
            None => Err(refused(Refusal::NoTarget, "That camera is not there.")),
        };
        let turn = match answer {
            Ok(turn) => turn,
            Err(refusal) => return write_json_line(&mut stream, &refusal).map_err(io::Error::other),
        };
        let ends = Unready { service: self, turn };
        write_json_line(&mut stream, &Reply::Changed).map_err(io::Error::other)?;
        let notify = |loss: Loss| {
            let _ = self.words.try_send(Word::Notice(Notice::of_camera(loss)));
        };
        thread::scope(|scope| {
            let _ends = ends;
            thread::Builder::new()
                .name("recorder-ready".into())
                .spawn_scoped(scope, || self.watch_until_started(turn))?;
            self.lens.serve(turn, stream, notify)
        })
    }

    /// Give the camera to a new connection. It may open once this returns, or
    /// once the recording is not paused.
    fn hold_camera(&self, chosen: Chosen, stage: Stage, shown: Shown) -> Result<u64, Reply> {
        let (target, pointer) = match stage {
            Stage::During { id } => {
                return self.hold_during(chosen, shown, |inner| {
                    inner.is(Some(id)) && matches!(inner.phase, Phase::Recording(..))
                });
            }
            Stage::Before { target, pointer } => (target, pointer),
        };
        let (comes, last) = {
            let inner = self.lock();
            (inner.comes(&target)?, inner.id)
        };
        let has_begun = |inner: &Inner| inner.id != last;
        if comes {
            self.lens.close();
            Ready::end(self.ready().take());
            let by = Instant::now() + READY_TIMEOUT;
            let session = self
                .options
                .fulcrum
                .capture_unless(&target, pointer, by, &|| has_begun(&self.lock()));
            let inner = self.lock();
            if !has_begun(&inner) {
                inner.comes(&target)?;
                let session = session.map_err(no_session)?;
                let (turn, left) = self.lens.seat(chosen, shown);
                let before = self.ready().replace(Ready {
                    target,
                    pointer,
                    turn,
                    session,
                });
                drop(inner);
                self.lens.finish(&left);
                Ready::end(before);
                if self.ready().as_ref().is_some_and(|ready| ready.turn == turn) {
                    self.lens.wake();
                }
                return Ok(turn);
            }
        }
        self.hold_during(chosen, shown, |inner| matches!(inner.comes(&target), Ok(false)))
    }

    /// Give the camera to a new connection for the recording that `runs`.
    fn hold_during(&self, chosen: Chosen, shown: Shown, runs: impl Fn(&Inner) -> bool) -> Result<u64, Reply> {
        if !runs(&self.lock()) {
            return Err(not_recording());
        }
        let turn = self.lens.hold(chosen, shown);
        if !runs(&self.lock()) {
            self.lens.release(turn);
            return Err(not_recording());
        }
        Ok(turn)
    }

    /// Hear Fulcrum for the session a camera waits with, until a recording
    /// takes it over. Whatever ends it lets go of the camera first.
    fn watch_until_started(&self, turn: u64) {
        loop {
            {
                let mut ready = self.ready();
                let Some(waiting) = ready.as_mut().filter(|ready| ready.turn == turn) else {
                    return;
                };
                if !matches!(waiting.session.capture.watch(Instant::now() + READY_SLICE), Ok(None)) {
                    let over = ready.take();
                    drop(ready);
                    self.lens.release(turn);
                    Ready::end(over);
                    return;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn start(self: &Arc<Self>, target: Target, pointer: bool, sound: Wanted, door: Door) -> Reply {
        let (first, answer) = sync_channel(1);
        let (controls, before) = {
            let mut inner = self.lock();
            if inner.leaving {
                return refused(Refusal::Unavailable, "The recorder is shutting down.");
            }
            if !matches!(inner.phase, Phase::Idle) {
                return refused(Refusal::AlreadyRecording, "A recording is already running.");
            }
            inner.id += 1;
            inner.sources = Sources::default();
            inner.camera = Source::Off;
            inner.by_shell = matches!(door, Door::Shell(_));
            let fits = |ready: &Ready| inner.by_shell && (&ready.target, ready.pointer) == (&target, pointer);
            let kept = self.ready().as_ref().is_some_and(fits);
            let before = (!kept).then(|| (self.lens.leave(), self.ready().take()));
            inner.done = 0;
            inner.controls = Arc::default();
            inner.controls.wish(|wishes| wishes.sound = sound);
            inner.enter(Phase::Starting(target.clone()));
            (Arc::clone(&inner.controls), before)
        };
        if let Some((left, ready)) = before {
            self.lens.finish(&left);
            Ready::end(ready);
        }
        let started_by = Arc::clone(&controls);
        let service = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("recorder-recording".into())
            .spawn(move || service.record(target, pointer, &controls, &first));
        if let Err(error) = spawned {
            self.let_go_of_the_camera();
            self.rest(&Err((Refusal::NotRecording, "The recording had not begun.".into())));
            return refused(Refusal::Unavailable, format!("Recording could not start: {error}"));
        }
        answer.recv_timeout(self.options.start_limit).unwrap_or_else(|_| {
            started_by.ask(Ending::Stopped);
            refused(Refusal::Unavailable, "Recording could not start in time.")
        })
    }

    /// Close the camera, and then end the session it waited with if no recording
    /// took that.
    fn let_go_of_the_camera(&self) {
        self.lens.close();
        Ready::end(self.ready().take());
    }

    /// Record, and leave no trace of it in the state, however that ends. The
    /// session a camera waits with is watched for a lock until the recording
    /// takes it.
    fn record(&self, target: Target, pointer: bool, controls: &Controls, first: &SyncSender<Reply>) {
        let unsettled = Unsettled(self);
        if controls.wishes().sound.microphone.is_some() {
            let name = default_microphone();
            controls.wish(|wishes| {
                if let Some(microphone) = &mut wishes.sound.microphone {
                    microphone.name = name;
                }
            });
        }
        let ready = || self.ready().take().map(|ready| ready.session);
        let seen = (&self.lens, &ready as &dyn Fn() -> Option<Turn>);
        let outcome = recording::record(&self.options, &target, pointer, seen, controls, &|progress| {
            self.advance(progress, &target, first);
        });
        self.let_go_of_the_camera();
        self.settle(outcome, first);
        std::mem::forget(unsettled);
    }

    fn advance(&self, progress: Progress, target: &Target, first: &SyncSender<Reply>) {
        let mut inner = self.lock();
        match progress {
            Progress::Saving => inner.enter(Phase::Saving),
            Progress::Started(clock) => {
                if !matches!(inner.phase, Phase::Saving) {
                    inner.enter(Phase::Recording(target.clone(), clock));
                }
                let _ = self.words.try_send(Word::Began);
                let _ = first.try_send(Reply::Started);
            }
            Progress::Turned(clock) => {
                if matches!(inner.phase, Phase::Recording(..)) {
                    inner.enter(Phase::Recording(target.clone(), clock));
                }
            }
            Progress::Done(revision) => inner.done = revision,
            Progress::Camera(camera) => {
                inner.camera = camera;
                if matches!(inner.phase, Phase::Recording(..)) {
                    inner.tell_state();
                }
            }
            Progress::Sound(sources) => {
                let before = std::mem::replace(&mut inner.sources, sources);
                if matches!(inner.phase, Phase::Recording(..)) {
                    inner.tell_state();
                }
                for notice in Notice::of_sources(before, sources) {
                    let _ = self.words.try_send(Word::Notice(notice));
                }
            }
        }
        self.changed.notify_all();
    }

    fn settle(&self, outcome: Outcome, first: &SyncSender<Reply>) {
        let refusal = match &outcome {
            Outcome::Refused(refusal, message) => Some(refused(*refusal, message)),
            Outcome::Lost(message) => Some(refused(Refusal::Unavailable, message)),
            Outcome::Saved(_) | Outcome::Discarded => None,
        };
        let finished = match &outcome {
            Outcome::Refused(..) => Err((Refusal::NotRecording, "The recording had not begun.".to_owned())),
            Outcome::Saved(saved) => Ok(Some(saved.clone())),
            Outcome::Discarded => Ok(None),
            Outcome::Lost(message) => Err((Refusal::Unavailable, message.clone())),
        };
        self.announce(outcome);
        self.rest(&finished);
        if let Some(refusal) = refusal {
            let _ = first.try_send(refusal);
        }
    }

    /// Take the next recording, and answer who waits for this one's end.
    fn rest(&self, finished: &Finished) {
        let mut inner = self.lock();
        inner.enter(Phase::Idle);
        for waiter in inner.waiting.drain(..) {
            let _ = waiter.try_send(finished.clone());
        }
        self.changed.notify_all();
    }

    fn announce(&self, outcome: Outcome) {
        let event = match outcome {
            Outcome::Refused(..) | Outcome::Discarded => return,
            Outcome::Saved(saved) => Event::Saved(saved),
            Outcome::Lost(message) => Event::Lost { message },
        };
        let mut inner = self.lock();
        let shells = inner.tell(&event);
        if let Some(notice) = Notice::of(&event) {
            let _ = self
                .words
                .try_send(if shells.is_empty() || matches!(event, Event::Lost { .. }) {
                    Word::Notice(notice)
                } else {
                    Word::Carded(shells, notice)
                });
        }
        if inner.leaving && inner.subscribers.is_empty() {
            self.changed.notify_all();
        }
    }

    fn stop(&self, id: Option<u64>) -> Reply {
        self.end(id, |controls| controls.ask(Ending::Stopped))
    }

    fn discard(&self, id: Option<u64>) -> Reply {
        self.end(id, Controls::discard)
    }

    /// End the recording as `ask` does, and answer with what became of it.
    fn end(&self, id: Option<u64>, ask: impl FnOnce(&Controls)) -> Reply {
        let (finished, answer) = sync_channel(1);
        {
            let mut inner = self.lock();
            if !inner.is(id) {
                return not_recording();
            }
            ask(&inner.controls);
            inner.waiting.push(finished);
        }
        match answer.recv() {
            Ok(Ok(Some(saved))) => Reply::Saved(saved),
            Ok(Ok(None)) => Reply::Discarded,
            Ok(Err((refusal, message))) => refused(refusal, message),
            Err(_) => refused(Refusal::Unavailable, "The recorder is shutting down."),
        }
    }

    fn pause(&self, id: Option<u64>, pause: bool) -> Reply {
        self.change(
            id,
            |inner| inner.controls.wish(|wishes| wishes.paused = pause),
            |inner| {
                let overtaken = inner.controls.wishes().paused != pause;
                overtaken || matches!(&inner.phase, Phase::Recording(_, clock) if clock.is_paused() == pause)
            },
        )
    }

    /// Turn the microphone on or off. Which one is settled here, before anything
    /// waits on it, and also while the recording is paused.
    fn turn_microphone(&self, id: Option<u64>, on: bool) -> Reply {
        let (id, ask) = {
            let mut inner = self.lock();
            if !inner.is(id) {
                return not_recording();
            }
            inner.microphone_asks += 1;
            (Some(inner.id), inner.microphone_asks)
        };
        let name = on.then(default_microphone).flatten();
        self.change(
            id,
            |inner| {
                if inner.microphone_asks != ask {
                    return inner.controls.wishes().revision;
                }
                let running = inner.sources.microphone == Source::On;
                inner.controls.wish(|wishes| {
                    let microphone = &mut wishes.sound.microphone;
                    if !on {
                        *microphone = None;
                    } else if !running || microphone.is_none() {
                        *microphone = Some(Microphone { turn: ask, name });
                    }
                })
            },
            |_| true,
        )
    }

    /// Ask something of the recording that runs, and answer once the recording
    /// has done what that revision asks, and it is `so`.
    fn change(&self, id: Option<u64>, ask: impl FnOnce(&Inner) -> u64, so: impl Fn(&Inner) -> bool) -> Reply {
        let inner = self.lock();
        if !inner.is(id) {
            return not_recording();
        }
        if !matches!(inner.phase, Phase::Recording(..)) {
            return refused(
                Refusal::NotRecording,
                "The recording is not running yet, or is being saved.",
            );
        }
        let id = Some(inner.id);
        let revision = ask(&inner);
        let done = |inner: &Inner| inner.done >= revision && so(inner);
        let runs = |inner: &Inner| inner.is(id) && matches!(inner.phase, Phase::Recording(..));
        let (inner, _) = self
            .changed
            .wait_timeout_while(inner, CHANGE_TIMEOUT, |inner| runs(inner) && !done(inner))
            .unwrap_or_else(PoisonError::into_inner);
        if !runs(&inner) {
            return refused(Refusal::NotRecording, "The recording ended first.");
        }
        if done(&inner) {
            Reply::Changed
        } else {
            refused(Refusal::Unavailable, "The recorder did not do that in time.")
        }
    }

    fn subscribe(&self, door: Door) -> Option<(u64, State, Receiver<Event>)> {
        let mut inner = self.lock();
        let here = inner.subscribers.iter().filter(|other| other.door == door).count();
        if here >= MAX_SUBSCRIBERS {
            return None;
        }
        let (events, told) = sync_channel(WAITING_EVENTS);
        inner.last_subscriber += 1;
        let id = inner.last_subscriber;
        inner.subscribers.push(Subscriber {
            id,
            door,
            events,
            pending: 0,
        });
        Some((id, inner.state(), told))
    }

    fn written(&self, id: u64) {
        let mut inner = self.lock();
        if let Some(subscriber) = inner.subscribers.iter_mut().find(|s| s.id == id) {
            subscriber.pending -= 1;
            if subscriber.pending == 0 && inner.leaving {
                self.changed.notify_all();
            }
        }
    }

    fn unsubscribe(&self, id: u64, door: Door) {
        let mut inner = self.lock();
        inner.subscribers.retain(|subscriber| subscriber.id != id);
        if matches!(door, Door::Shell(_)) {
            let _ = self.words.try_send(Word::Left(id));
        }
        if inner.leaving {
            self.changed.notify_all();
        }
    }

    fn publish(&self, mut stream: &UnixStream, door: Door) -> io::Result<()> {
        let Some((id, status, events)) = self.subscribe(door) else {
            let reply = refused(Refusal::Unavailable, "Too many programs follow the recorder.");
            return write_json_line(&mut stream, &reply).map_err(io::Error::other);
        };
        stream.set_read_timeout(None)?;
        thread::scope(|scope| {
            scope.spawn(|| {
                let _hung_up = (&*stream).read(&mut [0]);
                self.unsubscribe(id, door);
            });
            let mut told = write_json_line(&mut stream, &Event::State { status });
            while told.is_ok()
                && let Ok(event) = events.recv()
            {
                told = write_json_line(&mut stream, &event);
                if told.is_ok() {
                    self.written(id);
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
            told.map_err(io::Error::other)
        })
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
                    match recording::keep(
                        draft,
                        Ending::Interrupted,
                        &self.options,
                        Finish::Even,
                        None,
                        &Controls::default(),
                    ) {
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

    /// End any recording and take no more. Wait up to `most` for saving
    /// and the last writes to followers together.
    pub(crate) fn leave(&self, most: Duration) {
        let mut inner = self.lock();
        inner.leaving = true;
        inner.controls.hurry();
        if matches!(inner.phase, Phase::Idle) {
            drop(inner);
            self.lens.close();
            inner = self.lock();
        }
        let _saved = self
            .changed
            .wait_timeout_while(inner, most, |inner| {
                !matches!(inner.phase, Phase::Idle) || inner.subscribers.iter().any(|s| s.pending > 0)
            })
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// Ends the session a camera waits with, once the camera is let go of.
struct Unready<'a> {
    service: &'a Service,
    turn: u64,
}

impl Drop for Unready<'_> {
    fn drop(&mut self) {
        self.service.lens.release(self.turn);
        Ready::end(self.service.ready().take_if(|ready| ready.turn == self.turn));
    }
}

/// A recording whose thread ends without settling it.
struct Unsettled<'a>(&'a Service);

impl Drop for Unsettled<'_> {
    fn drop(&mut self) {
        self.0.let_go_of_the_camera();
        let message = "The recording failed. What was recorded is kept, and is saved when the recorder next starts.";
        self.0.announce(Outcome::Lost(message.into()));
        self.0.rest(&Err((Refusal::Unavailable, message.into())));
    }
}

/// Reads until one moment, however the bytes come.
struct Before<'a> {
    stream: &'a UnixStream,
    by: Instant,
}

impl Read for Before<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let left = self.by.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::{Attempt, Memory, Offer, Plan, Route};
    use crate::footage::Disk;
    use crate::pace::By;
    use crate::tests::SCENE;
    use crate::tests::fulcrum::{DISPLAY, Fulcrum, Scene};
    use crowbar_ipc::cgroup::DEFAULT_LEVER_CGROUP_PATH;
    use crowbar_ipc::line::{line_exchange_stream, read_bounded_line};
    use crowbar_protocol::recorder::Bubble;
    use std::io::{BufRead, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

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
    /// A service whose threads are in the control group `lever`.
    fn served(folder: &Path, lever: &str, disk: Disk) -> Arc<Service> {
        Service::new(options(folder, disk), sync_channel(1).0, lever.to_owned())
    }

    fn options(folder: &Path, disk: Disk) -> Options {
        Options {
            fulcrum: Arc::new(crate::capture::Fulcrum::new(folder.join("fulcrum"))),
            home: folder.to_owned(),
            disk,
            devices: folder.join("dev"),
            cameras: crate::camera::Places::nowhere(),
            routes: |_, _, _| Box::new(Deaf(None)),
            start_limit: Duration::from_millis(500),
        }
    }

    /// Such a service with both doors open.
    fn both_doors(folder: &Path, lever: &str) -> (PathBuf, PathBuf) {
        let service = served(folder, lever, Disk::PERSONS);
        let uid = crowbar_ipc::current_euid();
        let [person, shell] = ["person", "shell"].map(|name| folder.join(name));
        for (socket, door) in [(&person, Door::Person(uid)), (&shell, Door::Shell(uid))] {
            service.listen(UnixListener::bind(socket).unwrap(), door).unwrap();
        }
        (person, shell)
    }

    #[test]
    fn a_thread_is_refused_at_once_and_never_keeps_the_shell_out() {
        if own_group() == "/" {
            eprintln!("skipped: this process has no control group of its own to stand in for a thread's");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let (person, shell) = both_doors(folder.path(), &own_group());
        let silent: Vec<_> = (0..2 * MAX_CLIENTS)
            .map(|_| UnixStream::connect(&person).unwrap())
            .collect();
        let mut stream = UnixStream::connect(&shell).unwrap();
        let asked = Instant::now();
        let reply: Reply = line_exchange_stream(
            &mut stream,
            &Request::Stop { id: None },
            MAX_LINE,
            CLIENT_TIMEOUT,
            CLIENT_TIMEOUT,
        )
        .unwrap();
        assert!(
            matches!(
                reply,
                Reply::Refused {
                    refusal: Refusal::NotRecording,
                    ..
                }
            ),
            "{reply:?}"
        );
        for stream in &silent {
            stream.set_read_timeout(Some(CLIENT_TIMEOUT)).unwrap();
            let line = read_bounded_line(stream, MAX_LINE).unwrap();
            assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), thread_refused());
        }
        assert!(asked.elapsed() < CLIENT_TIMEOUT, "{:?}", asked.elapsed());
    }

    #[test]
    fn callers_who_fill_the_persons_door_leave_the_shells_open() {
        let folder = tempfile::tempdir().unwrap();
        let (person, shell) = both_doors(folder.path(), "/another-group");
        let _silent: Vec<_> = (0..2 * MAX_CLIENTS)
            .map(|_| UnixStream::connect(&person).unwrap())
            .collect();
        thread::sleep(CLIENT_TIMEOUT / 4);
        let mut stream = UnixStream::connect(&shell).unwrap();
        let reply: Reply =
            line_exchange_stream(&mut stream, &Request::Status, MAX_LINE, CLIENT_TIMEOUT, CLIENT_TIMEOUT).unwrap();
        assert_eq!(reply, Reply::Status { status: State::Idle });
    }

    #[test]
    fn a_request_that_trickles_in_is_given_up_when_its_time_is_over() {
        let folder = tempfile::tempdir().unwrap();
        let (_, shell) = both_doors(folder.path(), "/another-group");
        let mut stream = UnixStream::connect(&shell).unwrap();
        stream.set_read_timeout(Some(CLIENT_TIMEOUT / 8)).unwrap();
        let began = Instant::now();
        let mut reply = [0; 1];
        while stream.read(&mut reply).is_err() {
            assert!(began.elapsed() < CLIENT_TIMEOUT * 2, "it still waits");
            let _ = stream.write_all(b" ");
        }
        assert!(began.elapsed() >= CLIENT_TIMEOUT.mul_f32(0.9), "{:?}", began.elapsed());
    }
    /// A route whose first frame is stuck for two seconds, whatever its limit.
    struct Deaf(Option<crate::shm::Shm>);

    impl Route for Deaf {
        fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>> {
            let plan = Plan {
                attempt: Attempt::Memory,
                hardware: Vec::new(),
            };
            let shm = crate::shm::Shm::new(plan, tempfile::tempfile()?, Arc::default());
            self.0.insert(shm).allocate(offer)
        }

        fn next(&self) -> Option<Plan> {
            None
        }

        fn wear(&mut self, _: Option<crate::bubble::Worn>) {}

        fn show(&mut self, _: usize) -> io::Result<()> {
            Ok(())
        }

        fn emit(&mut self, _: By<'_>) -> io::Result<()> {
            thread::sleep(Duration::from_secs(2));
            Ok(())
        }

        fn finish(self: Box<Self>, _: By<'_>) -> io::Result<()> {
            Ok(())
        }
    }

    fn follow(socket: &Path) -> (UnixStream, String) {
        let stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(CLIENT_TIMEOUT * 3)).unwrap();
        write_json_line(&mut &stream, &Request::Subscribe).unwrap();
        let mut line = Vec::new();
        let mut byte = [0; 1];
        while byte != *b"\n" {
            (&stream).read_exact(&mut byte).unwrap();
            line.push(byte[0]);
        }
        (stream, String::from_utf8(line).unwrap())
    }

    #[test]
    fn a_start_stuck_beyond_its_limit_is_answered_and_never_begins() {
        let folder = tempfile::tempdir().unwrap();
        let _fulcrum = Fulcrum::start(folder.path(), SCENE);
        let (_, shell) = both_doors(folder.path(), "/another-group");
        let (follower, _) = follow(&shell);
        let mut stream = UnixStream::connect(&shell).unwrap();
        let target = Target::Display { output: DISPLAY.into() };
        let start = Request::Start {
            target,
            pointer: true,
            desktop_sound: false,
            microphone: false,
        };
        let asked = Instant::now();
        let reply: Reply = line_exchange_stream(&mut stream, &start, MAX_LINE, CLIENT_TIMEOUT, CLIENT_TIMEOUT).unwrap();
        assert!(
            matches!(
                reply,
                Reply::Refused {
                    refusal: Refusal::Unavailable,
                    ..
                }
            ),
            "{reply:?}"
        );
        assert!(asked.elapsed() < Duration::from_millis(1500), "{:?}", asked.elapsed());
        let states: Vec<Event> = BufReader::new(&follower)
            .lines()
            .take(2)
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert!(
            matches!(
                states.as_slice(),
                [
                    Event::State {
                        status: State::Starting { .. }
                    },
                    Event::State { status: State::Idle },
                ]
            ),
            "{states:?}"
        );
    }

    #[test]
    fn a_start_told_after_saving_began_is_answered_and_changes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let service = served(folder.path(), "/another-group", Disk::PERSONS);
        let target = Target::Window { id: "0x2a".into() };
        let (first, answer) = sync_channel(1);
        for (progress, saving) in [
            (Progress::Started(Clock::default()), false),
            (Progress::Saving, true),
            (Progress::Started(Clock::default()), true),
            (Progress::Turned(Clock::default()), true),
        ] {
            service.advance(progress, &target, &first);
            assert_eq!(service.lock().state() == State::Saving, saving);
        }
        assert_eq!(answer.recv(), Ok(Reply::Started));
    }

    #[test]
    fn who_follows_at_one_door_or_has_left_takes_no_place_from_another() {
        let folder = tempfile::tempdir().unwrap();
        let (person, shell) = both_doors(folder.path(), "/another-group");
        let followers: Vec<_> = (0..MAX_SUBSCRIBERS).map(|_| follow(&person)).collect();
        assert!(followers.iter().all(|(_, line)| line.contains("idle")));
        assert!(follow(&person).1.contains("refused"));
        assert!(follow(&shell).1.contains("idle"));
        drop(followers);
        for _ in 0..2 {
            thread::sleep(Duration::from_millis(300));
            let again: Vec<_> = (0..MAX_SUBSCRIBERS).map(|_| follow(&person).1).collect();
            assert!(again.iter().all(|line| line.contains("idle")), "{again:?}");
        }
    }

    #[test]
    fn the_person_is_told_once_by_the_shells_card_or_by_a_notification() {
        let folder = tempfile::tempdir().unwrap();
        let saved = |ending| {
            Outcome::Saved(Saved {
                path: "/home/p/Videos/Recordings/recording-20261221-120000.mp4".into(),
                bytes: 7,
                ending,
            })
        };
        for (follows, outcome, notified) in [
            (Some(Door::Shell(0)), saved(Ending::Stopped), false),
            (Some(Door::Shell(0)), saved(Ending::LowDisk), false),
            (Some(Door::Shell(0)), Outcome::Lost("Why.".into()), true),
            (Some(Door::Person(0)), saved(Ending::Stopped), true),
            (None, saved(Ending::Interrupted), true),
        ] {
            let (words, told) = sync_channel(4);
            let service = Service::new(options(folder.path(), Disk::PERSONS), words, String::new());
            let follower = follows.map(|door| service.subscribe(door).unwrap());
            let case = format!("{follows:?} {outcome:?}");
            service.announce(outcome);
            let word = told.try_recv().unwrap();
            assert_eq!(matches!(word, Word::Notice(_)), notified, "{case}");
            if let Some((id, _, events)) = follower {
                assert_eq!(events.try_iter().count(), 1, "{case}");
                if let Word::Carded(shells, _) = word {
                    assert_eq!(shells, [id]);
                }
            }
            assert!(told.try_recv().is_err(), "{case}");
        }
    }

    #[test]
    fn only_a_recording_that_started_is_said_to_have_begun() {
        let folder = tempfile::tempdir().unwrap();
        let (words, told) = sync_channel(8);
        let service = Service::new(options(folder.path(), Disk::PERSONS), words, String::new());
        let target = Target::Display { output: DISPLAY.into() };
        let locked = Scene { locked: true, ..SCENE };
        let _fulcrum = Fulcrum::start(folder.path(), locked);
        let refused = service.start(target.clone(), true, Wanted::default(), Door::Person(0));
        assert!(
            matches!(
                refused,
                Reply::Refused {
                    refusal: Refusal::Locked,
                    ..
                }
            ),
            "{refused:?}"
        );
        assert!(told.try_recv().is_err(), "a refused start says nothing");
        service.advance(Progress::Started(Clock::default()), &target, &sync_channel(1).0);
        assert!(matches!(told.try_recv(), Ok(Word::Began)));
    }

    #[test]
    fn a_start_that_is_refused_early_leaves_no_session_of_the_countdown() {
        let folder = tempfile::tempdir().unwrap();
        let _fulcrum = Fulcrum::start(folder.path(), SCENE);
        let disk = Disk {
            measure: |_| Ok(0),
            ..Disk::PERSONS
        };
        let service = served(folder.path(), "/another-group", disk);
        let places = crate::camera::with_a_camera(folder.path());
        let chosen = places.camera(&places.cameras()[0].camera.id).unwrap();
        let target = Target::Display { output: DISPLAY.into() };
        let stage = Stage::Before {
            target: target.clone(),
            pointer: true,
        };
        let of = [4, 4];
        let bubble = Bubble {
            x: 0,
            y: 0,
            side: 1,
            of,
        };
        service.hold_camera(chosen, stage, Shown { bubble, pixels: 1 }).unwrap();
        assert!(service.ready().is_some());
        let refused = service.start(target, true, Wanted::default(), Door::Shell(0));
        assert!(
            matches!(
                refused,
                Reply::Refused {
                    refusal: Refusal::LowDisk,
                    ..
                }
            ),
            "{refused:?}"
        );
        assert!(service.ready().is_none(), "Fulcrum still holds the lock screen back");
    }

    #[test]
    fn a_discarded_recording_is_told_of_by_no_card_and_a_lost_source_by_a_notification() {
        let folder = tempfile::tempdir().unwrap();
        let (words, told) = sync_channel(8);
        let service = Service::new(options(folder.path(), Disk::PERSONS), words, String::new());
        let (_, _, events) = service.subscribe(Door::Shell(0)).unwrap();
        let target = Target::Display { output: DISPLAY.into() };
        let lost = Sources {
            microphone: Source::Lost,
            ..Sources::default()
        };
        service.advance(Progress::Sound(lost), &target, &sync_channel(1).0);
        assert!(matches!(told.try_recv(), Ok(Word::Notice(_))));
        service.settle(Outcome::Discarded, &sync_channel(1).0);
        assert!(told.try_recv().is_err());
        assert!(events.try_iter().all(|event| matches!(event, Event::State { .. })));
    }

    #[test]
    fn a_discard_after_something_else_ended_the_recording_is_answered_with_its_file() {
        for ending in [Ending::Locked, Ending::WindowClosed, Ending::Stopped] {
            for saving in [false, true] {
                let case = format!("{ending:?}, saving {saving}");
                let folder = tempfile::tempdir().unwrap();
                let service = served(folder.path(), "/another-group", Disk::PERSONS);
                let socket = folder.path().join("late");
                let door = Door::Shell(crowbar_ipc::current_euid());
                service.listen(UnixListener::bind(&socket).unwrap(), door).unwrap();
                let (follower, _) = follow(&socket);
                let target = Target::Window { id: "0x2a".into() };
                let (first, _answer) = sync_channel(1);
                service.advance(Progress::Started(Clock::default()), &target, &first);
                service.lock().controls.ask(ending);
                if saving {
                    service.advance(Progress::Saving, &target, &first);
                }
                let mut stream = UnixStream::connect(&socket).unwrap();
                write_json_line(&mut stream, &Request::Discard { id: None }).unwrap();
                stream.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
                let early = (&stream).read(&mut [0; 1]);
                assert!(early.is_err(), "{case}: answered before the file is saved");
                let saved = Saved {
                    path: "/v.mp4".into(),
                    bytes: 7,
                    ending,
                };
                service.settle(Outcome::Saved(saved.clone()), &first);
                stream.set_read_timeout(Some(CLIENT_TIMEOUT)).unwrap();
                let line = read_buffered_bounded_bytes(&mut BufReader::new(&stream), MAX_LINE, false).unwrap();
                let reply: Reply = serde_json::from_slice(&line).unwrap();
                assert_eq!(reply, Reply::Saved(saved.clone()), "{case}");
                let told = BufReader::new(&follower)
                    .lines()
                    .map(|line| serde_json::from_str::<Event>(&line.unwrap()).unwrap())
                    .find(|event| !matches!(event, Event::State { .. }));
                assert_eq!(told, Some(Event::Saved(saved)), "{case}");
            }
        }
    }

    #[test]
    fn leaving_waits_for_the_last_write_but_a_blocked_follower_has_a_deadline() {
        let folder = tempfile::tempdir().unwrap();
        let service = served(folder.path(), "/another-group", Disk::PERSONS);
        let saved = Saved {
            path: "/recording.mp4".into(),
            bytes: 7,
            ending: Ending::Interrupted,
        };
        thread::scope(|scope| {
            let (mut reader, writer) = UnixStream::pair().unwrap();
            reader.set_read_timeout(Some(CLIENT_TIMEOUT)).unwrap();
            writer.set_write_timeout(Some(CLIENT_TIMEOUT)).unwrap();
            let publisher = Arc::clone(&service);
            let stream = writer.try_clone().unwrap();
            let task = scope.spawn(move || publisher.publish(&stream, Door::Shell(0)));
            let initial = read_bounded_line(&reader, MAX_LINE).unwrap();
            assert_eq!(
                serde_json::from_str::<Event>(&initial).unwrap(),
                Event::State { status: State::Idle }
            );
            writer.set_write_timeout(Some(Duration::from_millis(10))).unwrap();
            let mut queued = 0;
            loop {
                match (&writer).write(&[0; 4096]) {
                    Ok(0) => panic!("the subscriber closed"),
                    Ok(n) => queued += n,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => panic!("{error}"),
                }
            }
            writer.set_write_timeout(Some(CLIENT_TIMEOUT)).unwrap();
            service.settle(Outcome::Saved(saved.clone()), &sync_channel(1).0);
            let budget = Duration::from_millis(50);
            let start = Instant::now();
            service.leave(budget);
            let elapsed = start.elapsed();
            assert!(elapsed >= budget && elapsed < CLIENT_TIMEOUT, "{elapsed:?}");
            reader.read_exact(&mut vec![0; queued]).unwrap();
            let mut events = BufReader::new(&reader);
            for expected in [Event::Saved(saved), Event::State { status: State::Idle }] {
                let line = read_buffered_bounded_bytes(&mut events, MAX_LINE, false).unwrap();
                assert_eq!(serde_json::from_slice::<Event>(&line).unwrap(), expected);
            }
            let start = Instant::now();
            service.leave(CLIENT_TIMEOUT);
            assert!(start.elapsed() < CLIENT_TIMEOUT);
            drop(reader);
            task.join().unwrap().unwrap();
        });
    }

    fn check_shutdown_wakes(service: &Service, finish: impl FnOnce()) {
        thread::scope(|scope| {
            let start = Instant::now();
            let shutdown = scope.spawn(|| service.leave(CLIENT_TIMEOUT));
            while !service.lock().leaving {
                assert!(start.elapsed() < CLIENT_TIMEOUT);
                thread::yield_now();
            }
            assert!(!shutdown.is_finished());
            finish();
            shutdown.join().unwrap();
            assert!(start.elapsed() < CLIENT_TIMEOUT);
        });
    }

    #[test]
    fn recovering_a_file_that_overflows_the_last_queue_wakes_shutdown() {
        let folder = tempfile::tempdir().unwrap();
        let service = served(folder.path(), "/another-group", Disk::PERSONS);
        let (_, _, stalled) = service.subscribe(Door::Shell(0)).unwrap();
        for _ in 0..WAITING_EVENTS {
            service.lock().tell_state();
        }
        check_shutdown_wakes(&service, || {
            service.announce(Outcome::Saved(Saved {
                path: "/recovered.mp4".into(),
                bytes: 7,
                ending: Ending::Interrupted,
            }));
        });
        assert_eq!(stalled.try_iter().count(), WAITING_EVENTS);
    }

    #[test]
    fn the_last_follower_wakes_shutdown_by_writing_or_leaving() {
        let folder = tempfile::tempdir().unwrap();
        for disconnect in [false, true] {
            let service = served(folder.path(), "/another-group", Disk::PERSONS);
            let (first, _, fast) = service.subscribe(Door::Shell(0)).unwrap();
            let (last, _, slow) = service.subscribe(Door::Person(0)).unwrap();
            service.rest(&Ok(None));
            let idle = Event::State { status: State::Idle };
            assert_eq!(fast.try_recv().unwrap(), idle);
            service.written(first);
            assert_eq!(slow.try_recv().unwrap(), idle);
            check_shutdown_wakes(&service, || {
                if disconnect {
                    service.unsubscribe(last, Door::Person(0));
                } else {
                    service.written(last);
                }
            });
        }
    }

    #[test]
    fn a_shell_that_hangs_up_is_said_to_have_left_after_what_it_was_told() {
        let folder = tempfile::tempdir().unwrap();
        let (words, told) = sync_channel(8);
        let service = Service::new(options(folder.path(), Disk::PERSONS), words, "/another-group".into());
        let uid = crowbar_ipc::current_euid();
        for (name, door, leaves) in [("shell", Door::Shell(uid), true), ("person", Door::Person(uid), false)] {
            let socket = folder.path().join(name);
            service.listen(UnixListener::bind(&socket).unwrap(), door).unwrap();
            let (follower, _) = follow(&socket);
            service.announce(Outcome::Saved(Saved {
                path: "/v.mp4".into(),
                bytes: 7,
                ending: Ending::Locked,
            }));
            let word = told.recv_timeout(CLIENT_TIMEOUT).unwrap();
            drop(follower);
            match word {
                Word::Carded(shells, _) if leaves => {
                    let left = told.recv_timeout(CLIENT_TIMEOUT).unwrap();
                    assert!(matches!(left, Word::Left(id) if shells == [id]));
                }
                Word::Notice(_) if !leaves => {
                    assert!(told.recv_timeout(Duration::from_millis(200)).is_err());
                }
                _ => panic!("{name}"),
            }
        }
    }

    #[test]
    fn a_recording_lost_before_it_started_answers_the_start_with_why() {
        let folder = tempfile::tempdir().unwrap();
        let service = served(folder.path(), "/another-group", Disk::PERSONS);
        let (first, answer) = sync_channel(1);
        service.settle(Outcome::Lost("Why.".into()), &first);
        assert_eq!(answer.try_recv(), Ok(refused(Refusal::Unavailable, "Why.")));
    }

    #[test]
    fn a_panic_in_the_recording_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let disk = Disk {
            measure: |_| {
                thread::sleep(Duration::from_millis(300));
                panic!("a panic the test asked for")
            },
            ..Disk::PERSONS
        };
        let service = served(folder.path(), "/another-group", disk);
        let (_, _, events) = service.subscribe(Door::Person(0)).unwrap();
        thread::scope(|scope| {
            let start = scope.spawn(|| {
                service.start(
                    Target::Window { id: "0x2a".into() },
                    true,
                    Wanted::default(),
                    Door::Person(0),
                )
            });
            while service.lock().state() == State::Idle {
                thread::sleep(Duration::from_millis(1));
            }
            let (finished, answer) = sync_channel(1);
            service.lock().waiting.push(finished);
            assert!(answer.recv_timeout(CLIENT_TIMEOUT).unwrap().is_err());
            assert!(matches!(start.join().unwrap(), Reply::Refused { .. }));
        });
        assert_eq!(service.lock().state(), State::Idle);
        assert!(events.try_iter().any(|event| matches!(event, Event::Lost { .. })));
    }

    #[test]
    fn a_panic_while_it_captures_ends_the_writer_too() {
        static MEASURED: AtomicU64 = AtomicU64::new(0);
        let folder = tempfile::tempdir().unwrap();
        let _fulcrum = Fulcrum::start(folder.path(), SCENE);
        let disk = Disk {
            measure: |_| {
                assert!(
                    MEASURED.fetch_add(1, Ordering::Relaxed) == 0,
                    "a panic the test asked for"
                );
                Ok(u64::MAX)
            },
            ..Disk::PERSONS
        };
        let service = served(folder.path(), "/another-group", disk);
        let (_, _, events) = service.subscribe(Door::Person(0)).unwrap();
        service.start(
            Target::Display { output: DISPLAY.into() },
            true,
            Wanted::default(),
            Door::Person(0),
        );
        let lost = std::iter::from_fn(|| events.recv_timeout(CLIENT_TIMEOUT).ok())
            .any(|event| matches!(event, Event::Lost { .. }));
        assert!(lost);
        assert_eq!(MEASURED.load(Ordering::Relaxed), 2);
    }
}

// SPDX-License-Identifier: MIT
//! Pictures handed from the capture to the encoder, and the clock that turns
//! them into frames.
//!
//! The capture never waits for the encoder. Two pictures wait at most, the next
//! and the newest, so a slow encoder loses pictures and not time. A picture is
//! in no frame from before it was captured, so it never runs ahead of the sound.

use crate::bubble::Worn;
use crate::camera::{Lens, Look};
use crate::clock::{Clock, Timing};
use crate::ffmpeg::Encoder;
use crate::gpu::{Format, Plane};
use crate::pace::{By, RATE, Tally, due_at};
use crate::picture::Size;
use std::io;
use std::os::fd::OwnedFd;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Buffers enough for the picture shown, the one replacing it, the two waiting,
/// and the one being captured.
pub(crate) const BUFFERS: usize = 5;

/// What Fulcrum asks of the buffers it captures into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub size: Size,
    /// The `wl_shm` formats it writes.
    pub shm_formats: Vec<u32>,
    /// The GPU's memory it draws into, where it has a GPU.
    pub dmabuf: Option<DmabufOffer>,
}

/// The device Fulcrum draws with, and the formats it draws in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DmabufOffer {
    pub device: u64,
    pub formats: Vec<Format>,
}

/// Memory for one picture, as the capture makes a `wl_buffer` of it.
pub(crate) enum Memory {
    Shm {
        fd: OwnedFd,
        format: u32,
        stride: u32,
    },
    Dmabuf {
        planes: Vec<Plane>,
        format: u32,
        modifier: u64,
    },
}

/// The kinds of route, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// The GPU's memory to NVENC.
    Nvidia,
    /// The GPU's memory, read back for FFmpeg.
    Readback,
    /// Ordinary memory.
    Memory,
}

/// The ways to record that are left to try, best first: the kinds of route
/// from one on, and FFmpeg's encoders on a GPU. Its encoder on the CPU comes
/// after those with every kind of route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub attempt: Attempt,
    pub hardware: Vec<Encoder>,
}

impl Plan {
    /// What is left once every encoder failed with this kind of route.
    pub(crate) fn next(self) -> Option<Self> {
        let attempt = match self.attempt {
            Attempt::Nvidia => Attempt::Readback,
            Attempt::Readback => Attempt::Memory,
            Attempt::Memory => return None,
        };
        Some(Self { attempt, ..self })
    }

    /// What is left once an encoder of FFmpeg's failed that this one was
    /// started with. `after` are those on a GPU that come after it, or nothing
    /// when it ran on the CPU.
    pub(crate) fn past(self, after: Option<Vec<Encoder>>) -> Option<Self> {
        match after {
            Some(hardware) => Some(Self { hardware, ..self }),
            None => Self {
                hardware: Vec::new(),
                ..self
            }
            .next(),
        }
    }
}

/// How long a writer has for each step, and what it can know of its file.
#[derive(Clone, Copy)]
pub(crate) struct Limits<'a> {
    /// When a recording that has not started is given up.
    pub start: Instant,
    /// When, after the end, the frames still owed are given up.
    pub emit: By<'a>,
    /// When finishing the file is given up.
    pub finish: By<'a>,
    /// Whether anything in the file plays.
    pub playable: &'a (dyn Fn() -> bool + Sync),
}

/// One way from Fulcrum's pictures to an encoded file. Every call comes from
/// one thread. The first offer sets the size of the video, and pictures of
/// another size are fitted inside it.
pub(crate) trait Route {
    /// Make [`BUFFERS`] buffers for an offer, in place of those before. The
    /// picture shown last stays the one to repeat.
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>>;

    /// What to try when this one fails, as far as it knows.
    fn next(&self) -> Option<Plan>;

    /// Take the picture in a buffer. The buffer is left alone until the next
    /// call returns or new buffers are made.
    fn show(&mut self, buffer: usize) -> io::Result<()>;

    /// Have the camera's bubble in the frames from here on, or none. It is
    /// drawn with the next picture or frame.
    fn wear(&mut self, bubble: Option<Worn>);

    /// Write the picture shown last as one frame, giving up at `by`. The first
    /// call returns once the head of the video is in the file.
    fn emit(&mut self, by: By<'_>) -> io::Result<()>;

    /// Finish the file.
    fn finish(self: Box<Self>, by: By<'_>) -> io::Result<()>;
}

/// The most frames an encoder may be behind while recording: two seconds. Past
/// that all of them are cut, so the end of a recording never has more to wait
/// for. They are cut together, since the sound is cut with them, and all of
/// them, since the further behind it is the fewer pictures it shows.
const MOST_BEHIND: u64 = 2 * RATE as u64;
/// The most frames the sound may be ahead of the picture. Before a cut the
/// picture catches up with it, and the sound is not told, so that both skip the
/// same time.
pub(crate) const SOUND_AHEAD: u64 = 6;
/// Frames written before looking for a newer picture.
const BATCH: u64 = 8;
/// How long an encoder that failed or stopped reading has to finish its file.
const HASTY_FINISH: Duration = Duration::from_secs(4);
/// The frames an encoder takes before something in its file has to play.
const PROVING_FRAMES: u64 = 5 * RATE as u64;
const UNLIMITED: Duration = Duration::from_secs(3600);

/// A picture in a buffer, and how long the recording was when it came.
#[derive(Clone, Copy, Debug)]
struct Picture {
    buffer: usize,
    at: Duration,
}

/// The pictures no frame shows yet, in order.
#[derive(Default)]
struct Waiting {
    next: Option<Picture>,
    newest: Option<Picture>,
}

impl Waiting {
    /// Take in a picture. Gives the buffer of one it takes the place of: the
    /// newest before it, or the next where `frame` shows either.
    fn push(&mut self, picture: Picture, frame: u64) -> Option<usize> {
        if self.newest.is_none() && self.next.is_none_or(|_| picture.is_due(frame)) {
            return self.next.replace(picture).map(|passed| passed.buffer);
        }
        self.newest.replace(picture).map(|passed| passed.buffer)
    }

    /// The picture for `frame`, if one came since the last, and the buffer of
    /// one that is passed over.
    fn take(&mut self, frame: u64) -> (Option<usize>, Option<usize>) {
        let Some(next) = self.next.take_if(|next| next.is_due(frame)) else {
            return (None, None);
        };
        self.next = self.newest.take();
        match self.next.take_if(|newer| newer.is_due(frame)) {
            Some(newer) => (Some(newer.buffer), Some(next.buffer)),
            None => (Some(next.buffer), None),
        }
    }

    /// Whatever came last, for a recording that has no frame yet or whose
    /// buffers go.
    fn last(&mut self) -> (Option<usize>, Option<usize>) {
        let (next, newest) = (self.next.take(), self.newest.take());
        let buffer = |picture: Option<Picture>| picture.map(|picture| picture.buffer);
        match newest {
            Some(_) => (buffer(newest), buffer(next)),
            None => (buffer(next), None),
        }
    }
}

impl Picture {
    /// Whether it came before `frame` is over.
    fn is_due(self, frame: u64) -> bool {
        self.at < due_at(frame + 1)
    }
}

#[derive(Default)]
struct Inner {
    free: Vec<usize>,
    waiting: Waiting,
    /// The frame to be written next.
    frame: u64,
    shown: Option<usize>,
    offer: Option<Offer>,
    memory: Option<io::Result<Vec<Memory>>>,
    captured: u64,
    clock: Clock,
    /// Frames left out of the picture so far.
    cut: u64,
    end: Option<Instant>,
    started: bool,
    failed: bool,
    /// The last frame was given up in the middle.
    stuck: bool,
    next: Option<Plan>,
}

enum Work {
    Allocate(Offer, Option<usize>),
    First(usize),
    Frames(Option<usize>, Duration),
    /// What is left owed is cut.
    Finish(Option<Duration>),
}

/// What passes between the capture's thread and the encoder's.
#[derive(Default)]
pub(crate) struct Handover {
    inner: Mutex<Inner>,
    changed: Condvar,
    lens: Option<Arc<Lens>>,
}

impl Handover {
    /// One whose frames have the bubble of `lens`.
    pub(crate) fn seen_by(lens: Arc<Lens>) -> Self {
        Self {
            lens: Some(lens),
            ..Self::default()
        }
    }

    fn dress(&self, route: &mut dyn Route) {
        match self.lens.as_ref().map(|lens| lens.look()) {
            None | Some(Look::AsItWas) => {}
            Some(Look::Nothing) => route.wear(None),
            Some(Look::Bubble(worn)) => route.wear(Some(worn)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have the encoder's side make buffers. [`Handover::memory`] gives them.
    pub(crate) fn offer(&self, offer: Offer) {
        let mut inner = self.lock();
        inner.offer = Some(offer);
        inner.memory = None;
        self.changed.notify_all();
    }

    /// The buffers made for the last offer, once they are there.
    pub(crate) fn memory(&self) -> Option<io::Result<Vec<Memory>>> {
        self.lock().memory.take()
    }

    /// A buffer to capture into.
    pub(crate) fn take(&self) -> Option<usize> {
        self.lock().free.pop()
    }

    /// Return a buffer that got no picture.
    pub(crate) fn give_back(&self, buffer: usize) {
        self.lock().free.push(buffer);
    }

    /// Hand over a picture, in place of the newest still waiting.
    pub(crate) fn filled(&self, buffer: usize) {
        let mut inner = self.lock();
        inner.captured += 1;
        let at = inner.clock.elapsed(Instant::now());
        let frame = inner.frame;
        if let Some(passed) = inner.waiting.push(Picture { buffer, at }, frame) {
            inner.free.push(passed);
        }
        self.changed.notify_all();
    }

    /// End the recording at a moment. The first one given stands.
    pub(crate) fn end(&self, at: Instant) {
        self.lock().end.get_or_insert(at);
        self.changed.notify_all();
    }

    /// Leave out what comes from `at` until [`Handover::resume`]. Returns the
    /// recording's clock.
    pub(crate) fn pause(&self, at: Instant) -> Clock {
        self.turn(|clock| clock.pause(at))
    }

    /// Go on from `at`.
    pub(crate) fn resume(&self, at: Instant) -> Clock {
        self.turn(|clock| clock.resume(at))
    }

    fn turn(&self, turn: impl FnOnce(&mut Clock)) -> Clock {
        let mut inner = self.lock();
        turn(&mut inner.clock);
        self.changed.notify_all();
        inner.clock.clone()
    }

    pub(crate) fn timing(&self) -> Timing {
        let inner = self.lock();
        Timing {
            clock: inner.clock.clone(),
            cut: inner.cut,
            frame: inner.frame,
            end: inner.end,
            failed: inner.failed,
        }
    }

    /// When the recording started, once it has, or nothing if it never will.
    pub(crate) fn wait_for_start(&self) -> Option<Instant> {
        let inner = self
            .changed
            .wait_while(self.lock(), |inner| {
                !inner.started && inner.end.is_none() && !inner.failed
            })
            .unwrap_or_else(PoisonError::into_inner);
        inner.clock.started()
    }

    /// Whether an encoder has taken the first picture.
    pub(crate) fn started(&self) -> bool {
        self.lock().started
    }

    /// Whether the encoder's side gave up.
    pub(crate) fn failed(&self) -> bool {
        self.lock().failed
    }

    /// What to try in place of the route that failed.
    pub(crate) fn next_plan(&self) -> Option<Plan> {
        self.lock().next.clone()
    }

    fn fail(&self) {
        self.lock().failed = true;
        self.changed.notify_all();
    }

    /// When to give up on the frame being written.
    fn emit_by(&self, limits: Limits<'_>) -> Instant {
        let (started, end) = {
            let inner = self.lock();
            (inner.started, inner.end)
        };
        match (started, end) {
            (true, Some(_)) => (limits.emit)(),
            (true, None) => Instant::now() + UNLIMITED,
            (false, Some(end)) => end,
            (false, None) => limits.start,
        }
    }

    /// Whether a picture that waits belongs in `frame`.
    fn is_time_for_another(&self, frame: u64) -> bool {
        let mut inner = self.lock();
        inner.frame = frame;
        inner.waiting.next.is_some_and(|next| next.is_due(frame))
    }

    fn is_over(&self, limits: Limits<'_>) -> bool {
        self.lock().end.is_some() && Instant::now() >= (limits.emit)()
    }

    fn next(&self, tally: &Tally, limits: Limits<'_>) -> Work {
        let mut inner = self.lock();
        loop {
            let started = inner.clock.started().is_some();
            inner.frame = tally.next_frame();
            if !started && inner.end.is_none() {
                let (last, passed) = inner.waiting.last();
                inner.free.extend(passed);
                if let Some(buffer) = last {
                    return Work::First(buffer);
                }
            }
            if inner.end.is_none()
                && let Some(offer) = inner.offer.take()
            {
                let (picture, _) = if started {
                    let frame = inner.frame;
                    let due = inner.waiting.take(frame);
                    inner.waiting = Waiting::default();
                    due
                } else {
                    inner.waiting.last()
                };
                return Work::Allocate(offer, picture);
            }
            let wait = match (started, inner.end) {
                (false, Some(_)) => return Work::Finish(None),
                (false, None) => None,
                (true, end) => {
                    let elapsed = inner.clock.elapsed(end.unwrap_or_else(Instant::now));
                    if tally.owed(elapsed) > 0 && (end.is_none() || Instant::now() < (limits.emit)()) {
                        let (picture, passed) = inner.waiting.take(tally.next_frame());
                        inner.free.extend(passed);
                        return Work::Frames(picture, elapsed);
                    }
                    if end.is_some() {
                        return Work::Finish(Some(elapsed));
                    }
                    (!inner.clock.is_paused()).then(|| due_at(tally.next_frame()).saturating_sub(elapsed))
                }
            };
            inner = match wait {
                None => self.changed.wait(inner).unwrap_or_else(PoisonError::into_inner),
                Some(wait) => {
                    self.changed
                        .wait_timeout(inner, wait)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
    }

    fn show(&self, route: &mut dyn Route, buffer: usize) -> io::Result<()> {
        self.dress(route);
        route.show(buffer)?;
        let mut inner = self.lock();
        if let Some(before) = inner.shown.replace(buffer) {
            inner.free.push(before);
        }
        Ok(())
    }

    /// Write the recording until it ends, on the caller's thread, where the
    /// route is made and stays. `started` is told the recording's clock once
    /// the head of the video is in the file, and before anything can pause it.
    pub(crate) fn write(
        &self,
        route: impl FnOnce() -> io::Result<Box<dyn Route>>,
        started: impl FnOnce(Clock),
        limits: Limits<'_>,
    ) -> (Tally, io::Result<()>) {
        let failing = Failing(self);
        let mut tally = Tally::default();
        let result = route().and_then(|mut route| {
            let written = self.write_frames(route.as_mut(), started, limits, &mut tally);
            self.lock().next = route.next();
            if written.is_err() {
                self.fail();
            }
            let keep = self.started() && (written.is_ok() || (limits.playable)());
            let hasty_by = Instant::now() + HASTY_FINISH;
            let hasty = || (limits.finish)().min(hasty_by);
            let by: By<'_> = if written.is_err() || self.lock().stuck {
                &hasty
            } else {
                limits.finish
            };
            let finished = if keep { route.finish(by) } else { Ok(()) };
            written.and(finished)
        });
        tally.captured = self.lock().captured;
        if result.is_ok() {
            std::mem::forget(failing);
        }
        (tally, result)
    }

    /// Write one frame. Returns whether there is time for more.
    fn write_one(
        &self,
        route: &mut dyn Route,
        fresh: &mut bool,
        limits: Limits<'_>,
        tally: &mut Tally,
    ) -> io::Result<bool> {
        self.dress(route);
        match route.emit(&|| self.emit_by(limits)) {
            Ok(()) => tally.wrote(std::mem::take(fresh)),
            Err(_) if self.is_over(limits) => {
                self.lock().stuck = true;
                return Ok(false);
            }
            Err(error) => return Err(error),
        }
        Ok(!self.is_over(limits))
    }

    fn write_owed(
        &self,
        route: &mut dyn Route,
        elapsed: Duration,
        fresh: &mut bool,
        limits: Limits<'_>,
        tally: &mut Tally,
    ) -> io::Result<()> {
        if tally.owed(elapsed) > MOST_BEHIND {
            for _ in 0..SOUND_AHEAD {
                if !self.write_one(route, fresh, limits, tally)? {
                    return Ok(());
                }
            }
            tally.cut_to(elapsed, 0);
        }
        {
            let mut inner = self.lock();
            (inner.cut, inner.frame) = (tally.cut, tally.next_frame());
        }
        for _ in 0..tally.owed(elapsed).min(BATCH) {
            if !*fresh && self.is_time_for_another(tally.next_frame()) {
                return Ok(());
            }
            if !self.write_one(route, fresh, limits, tally)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Write every frame until the recording ends or is stopped before it
    /// started.
    fn write_frames(
        &self,
        route: &mut dyn Route,
        started: impl FnOnce(Clock),
        limits: Limits<'_>,
        tally: &mut Tally,
    ) -> io::Result<()> {
        let mut started = Some(started);
        let mut fresh = false;
        let mut proven = false;
        loop {
            match self.next(tally, limits) {
                Work::Allocate(offer, waiting) => {
                    if let Some(buffer) = waiting {
                        self.show(route, buffer)?;
                        fresh = true;
                    }
                    let memory = route.allocate(&offer);
                    let mut inner = self.lock();
                    inner.free = (0..memory.as_ref().map_or(0, Vec::len)).collect();
                    inner.shown = None;
                    if inner.offer.is_none() {
                        inner.memory = Some(memory);
                    }
                    self.changed.notify_all();
                }
                Work::First(buffer) => {
                    self.show(route, buffer)?;
                    route.emit(&|| self.emit_by(limits))?;
                    let now = Instant::now();
                    if now >= limits.start {
                        return Err(io::Error::other("no encoder began in time"));
                    }
                    let mut inner = self.lock();
                    if inner.end.is_some() {
                        return Ok(());
                    }
                    inner.started = true;
                    inner.clock.start(now);
                    inner.next = route.next();
                    self.changed.notify_all();
                    if let Some(started) = started.take() {
                        started(inner.clock.clone());
                    }
                    drop(inner);
                    tally.wrote(true);
                }
                Work::Frames(waiting, elapsed) => {
                    if let Some(buffer) = waiting {
                        self.show(route, buffer)?;
                        fresh = true;
                    }
                    self.write_owed(route, elapsed, &mut fresh, limits, tally)?;
                    if !proven && tally.frames >= PROVING_FRAMES {
                        if self.next_plan().is_some() && !(limits.playable)() {
                            return Err(io::Error::other("the encoder writes nothing that plays"));
                        }
                        proven = true;
                    }
                }
                Work::Finish(owed) => {
                    if let Some(elapsed) = owed {
                        tally.cut_to(elapsed, 0);
                        let mut inner = self.lock();
                        (inner.cut, inner.frame) = (tally.cut, tally.next_frame());
                    }
                    return Ok(());
                }
            }
        }
    }
}

/// Tells the capture's side that the writer is gone, however it went.
struct Failing<'a>(&'a Handover);

impl Drop for Failing<'_> {
    fn drop(&mut self) {
        self.0.fail();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::frames_by;
    use proptest::{collection::vec, prelude::*};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    const LONG: Duration = Duration::from_secs(20);
    const OFFER: Offer = Offer {
        size: Size { width: 2, height: 2 },
        shm_formats: Vec::new(),
        dmabuf: None,
    };

    struct Slow {
        per_picture: Duration,
        per_frame: Duration,
        written: Arc<AtomicU64>,
        fails_at: u64,
        finished: Arc<AtomicBool>,
    }

    impl Route for Slow {
        fn allocate(&mut self, _: &Offer) -> io::Result<Vec<Memory>> {
            (0..BUFFERS)
                .map(|_| {
                    Ok(Memory::Shm {
                        fd: std::fs::File::open("/dev/null")?.into(),
                        format: 0,
                        stride: 8,
                    })
                })
                .collect()
        }

        fn show(&mut self, _: usize) -> io::Result<()> {
            std::thread::sleep(self.per_picture);
            Ok(())
        }

        fn next(&self) -> Option<Plan> {
            None
        }

        fn wear(&mut self, _: Option<Worn>) {}

        fn emit(&mut self, _: By<'_>) -> io::Result<()> {
            std::thread::sleep(self.per_frame);
            if self.written.fetch_add(1, Ordering::Relaxed) + 1 >= self.fails_at {
                return Err(io::Error::other("full"));
            }
            Ok(())
        }

        fn finish(self: Box<Self>, _: By<'_>) -> io::Result<()> {
            self.finished.store(true, Ordering::Relaxed);
            Ok(())
        }
    }

    fn later() -> Instant {
        Instant::now() + LONG
    }

    fn patient() -> Limits<'static> {
        Limits {
            start: later(),
            emit: &later,
            finish: &later,
            playable: &|| true,
        }
    }

    fn allocate(handover: &Handover) -> io::Result<Vec<Memory>> {
        handover.offer(OFFER);
        loop {
            if let Some(memory) = handover.memory() {
                return memory;
            }
            if handover.failed() {
                return Err(io::Error::other("the encoder stopped"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn slow(millis: u64, fails_at: u64) -> (Box<Slow>, Arc<AtomicU64>) {
        let written = Arc::new(AtomicU64::new(0));
        let route = Slow {
            per_picture: Duration::from_millis(millis),
            per_frame: Duration::ZERO,
            written: Arc::clone(&written),
            fails_at,
            finished: Arc::default(),
        };
        (Box::new(route), written)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(12))]

        #[test]
        fn a_recording_keeps_time_however_slowly_pictures_come_or_are_taken(
            gaps in vec(0..40_u64, 1..12), slowness in 0..50_u64, resize in any::<bool>(),
        ) {
            let (route, written) = slow(slowness, u64::MAX);
            let handover = Handover::default();
            let start = Mutex::new(None);
            let (tally, end) = std::thread::scope(|scope| {
                let writer = scope.spawn(|| handover.write(|| Ok(route), |clock| *start.lock().unwrap() = clock.started(), patient()));
                allocate(&handover).unwrap();
                handover.filled(handover.take().unwrap());
                while start.lock().unwrap().is_none() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                for (index, gap) in gaps.iter().enumerate() {
                    std::thread::sleep(Duration::from_millis(*gap));
                    if resize && index == gaps.len() / 2 {
                        allocate(&handover).unwrap();
                    }
                    let buffer = handover.take().expect("a buffer is always free for the capture");
                    handover.filled(buffer);
                }
                let at = Instant::now();
                handover.end(at);
                let (tally, result) = writer.join().unwrap();
                result.unwrap();
                (tally, at)
            });
            let length = end - start.lock().unwrap().unwrap();
            prop_assert_eq!((tally.frames, tally.cut), (frames_by(length), 0));
            prop_assert_eq!(written.load(Ordering::Relaxed), tally.frames);
            prop_assert_eq!(tally.captured, gaps.len() as u64 + 1);
            prop_assert!(tally.shown >= 1 && tally.shown <= tally.captured);
        }
    }

    #[test]
    fn an_encoder_that_fails_is_told_to_the_capture_and_never_blocks_it() {
        let (route, _) = slow(0, 3);
        let handover = Handover::default();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| handover.write(|| Ok(route), |_| {}, patient()));
            allocate(&handover).unwrap();
            handover.filled(handover.take().unwrap());
            assert!(writer.join().unwrap().1.is_err());
        });
        assert!(handover.failed());
        assert!(allocate(&handover).is_err());
    }

    #[test]
    fn a_start_is_told_before_anything_can_pause_it() {
        let (route, _) = slow(0, u64::MAX);
        let handover = Handover::default();
        let order = Mutex::new(Vec::new());
        let tell = |what| order.lock().unwrap().push(what);
        let started = |_| {
            std::thread::sleep(Duration::from_millis(200));
            tell("started");
        };
        std::thread::scope(|scope| {
            scope.spawn(|| handover.write(|| Ok(route), started, patient()));
            allocate(&handover).unwrap();
            handover.filled(handover.take().unwrap());
            while !handover.started() {
                std::thread::yield_now();
            }
            handover.pause(Instant::now());
            tell("paused");
            handover.end(Instant::now());
        });
        assert_eq!(order.into_inner().unwrap(), ["started", "paused"]);
    }

    #[test]
    fn an_end_before_the_first_picture_writes_nothing() {
        let (route, written) = slow(0, u64::MAX);
        let handover = Handover::default();
        let now = Instant::now();
        handover.end(now);
        let (tally, result) = handover.write(|| Ok(route), |_| panic!("nothing started"), patient());
        result.unwrap();
        assert_eq!((tally, written.load(Ordering::Relaxed)), (Tally::default(), 0));
    }

    #[test]
    fn new_buffers_before_the_first_picture_is_written_still_start_the_recording() {
        let (route, written) = slow(0, u64::MAX);
        let handover = Handover::default();
        let (told, start) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let writer =
                scope.spawn(|| handover.write(|| Ok(route), |clock| told.send(clock.started()).unwrap(), patient()));
            allocate(&handover).unwrap();
            let memory = {
                let mut inner = handover.lock();
                let buffer = inner.free.pop().unwrap();
                inner.waiting.next = Some(Picture {
                    buffer,
                    at: Duration::ZERO,
                });
                inner.captured = 1;
                drop(inner);
                allocate(&handover)
            };
            assert_eq!(memory.unwrap().len(), BUFFERS);
            let started = start.recv_timeout(LONG).map(|_| handover.started());
            let at = Instant::now();
            handover.end(at);
            let (tally, result) = writer.join().unwrap();
            result.unwrap();
            assert_eq!(started, Ok(true));
            assert_eq!((tally.captured, tally.shown), (1, 1));
        });
        assert!(written.load(Ordering::Relaxed) >= 1);
    }

    #[test]
    fn an_encoder_slower_than_the_clock_is_cut_short_and_never_holds_up_the_end() {
        let (mut route, written) = slow(0, u64::MAX);
        route.per_frame = Duration::from_millis(50);
        let handover = Handover::default();
        let start = Mutex::new(None);
        let recorded = Duration::from_millis(3500);
        let emitting = Duration::from_millis(300);
        let emit_by = Mutex::new(later());
        let limits = Limits {
            emit: &|| *emit_by.lock().unwrap(),
            ..patient()
        };
        let (tally, end) = std::thread::scope(|scope| {
            let writer =
                scope.spawn(|| handover.write(|| Ok(route), |clock| *start.lock().unwrap() = clock.started(), limits));
            allocate(&handover).unwrap();
            handover.filled(handover.take().unwrap());
            std::thread::sleep(recorded);
            let at = Instant::now();
            let before = written.load(Ordering::Relaxed);
            *emit_by.lock().unwrap() = at + emitting;
            handover.end(at);
            let ending = written.load(Ordering::Relaxed);
            let (tally, result) = writer.join().unwrap();
            result.unwrap();
            let owed = written.load(Ordering::Relaxed) - ending;
            assert!(owed <= 8, "{owed} frames were waited for at the end");
            let since = written.load(Ordering::Relaxed) - before;
            assert!(since >= 2, "{since} frames after the end");
            (tally, at)
        });
        assert_eq!(tally.frames, written.load(Ordering::Relaxed));
        assert_eq!(tally.next_frame(), frames_by(end - start.lock().unwrap().unwrap()));
        assert!(tally.cut > MOST_BEHIND, "{tally:?}");
    }

    #[test]
    fn while_recording_no_more_than_two_seconds_are_owed() {
        let clock = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        let (route, written) = slow(0, u64::MAX);
        let mut route: Box<dyn Route> = route;
        let handover = Handover::default();
        handover.lock().clock.start(clock);
        let mut tally = Tally::default();
        let Work::Frames(_, elapsed) = handover.next(&tally, patient()) else {
            panic!("frames are owed");
        };
        handover
            .write_owed(route.as_mut(), elapsed, &mut false, patient(), &mut tally)
            .unwrap();
        assert_eq!((written.load(Ordering::Relaxed), tally.owed(elapsed)), (SOUND_AHEAD, 0));
        assert_eq!(handover.timing().cut, tally.cut);
        assert_eq!(handover.timing().frame, tally.next_frame());
        let later = elapsed + Duration::from_millis(500);
        handover
            .write_owed(route.as_mut(), later, &mut false, patient(), &mut tally)
            .unwrap();
        assert_eq!(written.load(Ordering::Relaxed), SOUND_AHEAD + BATCH);
        assert_eq!(handover.timing().frame + 1, tally.next_frame());
        assert!(tally.cut > 0);
    }

    #[test]
    fn a_failure_finishes_a_file_that_plays_and_leaves_one_that_does_not() {
        for plays in [true, false] {
            let (route, _) = slow(0, 3);
            let finished = Arc::clone(&route.finished);
            let handover = Handover::default();
            let limits = Limits {
                playable: &|| plays,
                ..patient()
            };
            std::thread::scope(|scope| {
                let writer = scope.spawn(|| handover.write(|| Ok(route), |_| {}, limits));
                allocate(&handover).unwrap();
                handover.filled(handover.take().unwrap());
                assert!(writer.join().unwrap().1.is_err());
            });
            assert_eq!(finished.load(Ordering::Relaxed), plays);
        }
    }

    #[test]
    fn what_is_left_to_try_ends_and_tries_the_cpu_with_every_kind_of_route() {
        let hardware = vec![Encoder::Nvenc, Encoder::Vaapi("/dev/dri/renderD128".into())];
        let all = Plan {
            attempt: Attempt::Nvidia,
            hardware: hardware.clone(),
        };
        let mut plan = all.next();
        let mut tried = Vec::new();
        while let Some(now) = plan {
            tried.push((now.attempt, now.hardware.len()));
            let after = now.hardware.get(1..).map(<[Encoder]>::to_vec);
            plan = now.past(after);
        }
        assert_eq!(
            tried,
            [
                (Attempt::Readback, 2),
                (Attempt::Readback, 1),
                (Attempt::Readback, 0),
                (Attempt::Memory, 0),
            ]
        );
    }
    #[test]
    fn an_offer_after_the_end_gets_no_buffers() {
        let handover = Handover::default();
        handover.offer(OFFER);
        handover.end(Instant::now());
        let work = handover.next(&Tally::default(), patient());
        assert!(matches!(work, Work::Finish(None)));
    }

    /// Writes which picture each frame shows, taking as long for each as told.
    struct Told {
        shown: Option<usize>,
        frames: Arc<Mutex<Vec<usize>>>,
        per_frame: Duration,
        /// A frame that takes this long.
        stall: (usize, Duration),
        holds: Arc<Mutex<[usize; BUFFERS]>>,
    }

    impl Route for Told {
        fn allocate(&mut self, _: &Offer) -> io::Result<Vec<Memory>> {
            slow(0, u64::MAX).0.allocate(&OFFER)
        }

        fn next(&self) -> Option<Plan> {
            None
        }

        fn wear(&mut self, _: Option<Worn>) {}

        fn show(&mut self, buffer: usize) -> io::Result<()> {
            self.shown = Some(self.holds.lock().unwrap()[buffer]);
            Ok(())
        }

        fn emit(&mut self, _: By<'_>) -> io::Result<()> {
            let mut frames = self.frames.lock().unwrap();
            frames.push(self.shown.unwrap());
            let stalls = frames.len() == self.stall.0;
            drop(frames);
            std::thread::sleep(if stalls { self.stall.1 } else { self.per_frame });
            Ok(())
        }

        fn finish(self: Box<Self>, _: By<'_>) -> io::Result<()> {
            Ok(())
        }
    }

    /// How far each picture is in the file from when it was captured, in
    /// seconds, the last one captured included, and the frames cut.
    fn displaced(
        per_frame: Duration,
        stall: (usize, Duration),
        length: Duration,
        resizes: bool,
    ) -> (Vec<f64>, bool, u64) {
        let (frames, holds) = (Arc::default(), Arc::default());
        let route = Told {
            shown: None,
            frames: Arc::clone(&frames),
            per_frame,
            stall,
            holds: Arc::clone(&holds),
        };
        let handover = Handover::default();
        let start = Mutex::new(None);
        let mut came = Vec::new();
        let tally = std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                handover.write(
                    || Ok(Box::new(route)),
                    |clock| *start.lock().unwrap() = clock.started(),
                    patient(),
                )
            });
            allocate(&handover).unwrap();
            let picture = |came: &mut Vec<(Instant, Instant)>| {
                let buffer = handover.take().expect("a buffer is always free for the capture");
                holds.lock().unwrap()[buffer] = came.len();
                let before = Instant::now();
                handover.filled(buffer);
                came.push((before, Instant::now()));
            };
            picture(&mut came);
            while start.lock().unwrap().is_none() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let began = Instant::now();
            while began.elapsed() < length {
                std::thread::sleep(Duration::from_millis(9));
                if resizes && came.len().is_multiple_of(40) {
                    allocate(&handover).unwrap();
                }
                picture(&mut came);
            }
            std::thread::sleep(length);
            handover.end(Instant::now());
            writer.join().unwrap().0
        });
        let started = start.lock().unwrap().unwrap();
        let frames = frames.lock().unwrap();
        let mut places = Vec::new();
        for (place, picture) in frames.iter().enumerate() {
            if place > 0 && frames[place - 1] != *picture {
                let (before, after) = came[*picture];
                let [before, after] = [before, after].map(|at| at.saturating_duration_since(started).as_secs_f64());
                let place = place as f64 / f64::from(RATE);
                places.push(place - place.clamp(before, after));
            }
        }
        (places, frames.last() == Some(&(came.len() - 1)), tally.cut)
    }

    #[test]
    fn a_picture_is_in_the_file_where_it_was_captured_however_slow_the_encoder() {
        let quick = Duration::from_millis(1);
        for (per_frame, stall, resizes) in [
            (quick, (0, quick), false),
            (Duration::from_millis(12), (0, quick), false),
            (Duration::from_millis(20), (0, quick), false),
            (Duration::from_millis(5), (20, Duration::from_millis(900)), false),
            (Duration::from_millis(20), (0, quick), true),
        ] {
            let (places, ends_with_the_last, cut) = displaced(per_frame, stall, Duration::from_millis(1500), resizes);
            let case = format!("{per_frame:?} {stall:?}: {places:?}");
            assert_eq!(cut, 0, "{case}");
            assert!(places.len() > 5, "{case}");
            assert!(places.iter().all(|off| (-0.03..0.06).contains(off)), "{case}");
            assert!(ends_with_the_last, "{case}");
        }
    }
}

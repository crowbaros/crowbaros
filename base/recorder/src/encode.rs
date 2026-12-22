// SPDX-License-Identifier: MIT
//! Pictures handed from the capture to the encoder, and the clock that turns
//! them into frames.
//!
//! The capture never waits for the encoder. One picture waits at most, and a
//! newer one takes its place, so a slow encoder loses pictures and not time.

use crate::gpu::{Format, Plane};
use crate::pace::{RATE, Tally, due_at};
use crate::picture::Size;
use std::io;
use std::os::fd::OwnedFd;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Buffers enough for the picture shown, the one replacing it, the one
/// waiting, and the one being captured.
pub(crate) const BUFFERS: usize = 4;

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

impl Attempt {
    /// What to try once this one failed.
    pub(crate) fn next(self) -> Option<Self> {
        match self {
            Self::Nvidia => Some(Self::Readback),
            Self::Readback => Some(Self::Memory),
            Self::Memory => None,
        }
    }
}

/// A moment by which something is given up. It may come nearer while it is
/// waited for.
pub(crate) type By<'a> = &'a (dyn Fn() -> Instant + Sync);

/// One way from Fulcrum's pictures to an encoded file. Every call comes from
/// one thread. The first offer sets the size of the video, and pictures of
/// another size are fitted inside it.
pub(crate) trait Route {
    /// Make [`BUFFERS`] buffers for an offer, in place of those before. The
    /// picture shown last stays the one to repeat.
    fn allocate(&mut self, offer: &Offer) -> io::Result<Vec<Memory>>;

    /// Which kind it is, once it has buffers.
    fn attempt(&self) -> Option<Attempt>;

    /// Take the picture in a buffer. The buffer is left alone until the next
    /// call returns or new buffers are made.
    fn show(&mut self, buffer: usize) -> io::Result<()>;

    /// Write the picture shown last as one frame. The first call returns once
    /// some of the video is in the file.
    fn emit(&mut self) -> io::Result<()>;

    /// Finish the file.
    fn finish(self: Box<Self>, by: By<'_>) -> io::Result<()>;
}

/// When a recording ended, and how long the frames it is still owed may take.
#[derive(Clone, Copy, Debug)]
pub(crate) struct End {
    pub at: Instant,
    pub emit_by: Instant,
}

/// The most frames an encoder may be behind while recording: two seconds.
/// Older ones are cut, so the end of a recording never has more to wait for.
const MOST_BEHIND: u64 = 2 * RATE as u64;
/// Frames written before looking for a newer picture.
const BATCH: u64 = 8;

#[derive(Default)]
struct Inner {
    free: Vec<usize>,
    waiting: Option<usize>,
    shown: Option<usize>,
    offer: Option<Offer>,
    memory: Option<io::Result<Vec<Memory>>>,
    captured: u64,
    end: Option<End>,
    started: bool,
    failed: bool,
    attempt: Option<Attempt>,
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
}

impl Handover {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Have the encoder's side make buffers, and wait for them.
    pub(crate) fn allocate(&self, offer: Offer) -> io::Result<Vec<Memory>> {
        let mut inner = self.lock();
        inner.offer = Some(offer);
        self.changed.notify_all();
        loop {
            if let Some(memory) = inner.memory.take() {
                return memory;
            }
            if inner.failed {
                return Err(io::Error::other("The encoder stopped."));
            }
            inner = self.changed.wait(inner).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// A buffer to capture into.
    pub(crate) fn take(&self) -> Option<usize> {
        self.lock().free.pop()
    }

    /// Return a buffer that got no picture.
    pub(crate) fn give_back(&self, buffer: usize) {
        self.lock().free.push(buffer);
    }

    /// Hand over a picture, in place of one still waiting.
    pub(crate) fn filled(&self, buffer: usize) {
        let mut inner = self.lock();
        inner.captured += 1;
        if let Some(passed) = inner.waiting.replace(buffer) {
            inner.free.push(passed);
        }
        self.changed.notify_all();
    }

    /// End the recording. The first end given stands.
    pub(crate) fn end(&self, end: End) {
        self.lock().end.get_or_insert(end);
        self.changed.notify_all();
    }

    /// Whether an encoder has taken the first picture.
    pub(crate) fn started(&self) -> bool {
        self.lock().started
    }

    /// Whether the encoder's side gave up.
    pub(crate) fn failed(&self) -> bool {
        self.lock().failed
    }

    /// The kind of route that made buffers, if one did.
    pub(crate) fn attempt(&self) -> Option<Attempt> {
        self.lock().attempt
    }

    fn may_emit(&self) -> bool {
        self.lock().end.is_none_or(|end| Instant::now() < end.emit_by)
    }

    fn next(&self, clock: Option<Instant>, tally: &Tally) -> Work {
        let mut inner = self.lock();
        loop {
            if clock.is_none()
                && inner.end.is_none()
                && let Some(buffer) = inner.waiting.take()
            {
                return Work::First(buffer);
            }
            if let Some(offer) = inner.offer.take() {
                return Work::Allocate(offer, inner.waiting.take());
            }
            let wait = match (clock, inner.end) {
                (None, Some(_)) => return Work::Finish(None),
                (None, None) => None,
                (Some(clock), end) => {
                    let until = end.map_or_else(Instant::now, |end| end.at);
                    let elapsed = until.saturating_duration_since(clock);
                    if tally.owed(elapsed) > 0 && end.is_none_or(|end| Instant::now() < end.emit_by) {
                        return Work::Frames(inner.waiting.take(), elapsed);
                    }
                    if end.is_some() {
                        return Work::Finish(Some(elapsed));
                    }
                    Some(due_at(tally.next_frame()).saturating_sub(elapsed))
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
        route.show(buffer)?;
        let mut inner = self.lock();
        if let Some(before) = inner.shown.replace(buffer) {
            inner.free.push(before);
        }
        Ok(())
    }

    /// Write the recording until it ends, on the caller's thread, where the
    /// route is made and stays. `started` is told the moment the recording's
    /// time counts from, once some of the video is in the file. `by` is when
    /// finishing the file is given up.
    pub(crate) fn write(
        &self,
        route: impl FnOnce() -> io::Result<Box<dyn Route>>,
        started: impl FnOnce(Instant),
        by: By<'_>,
    ) -> (Tally, io::Result<()>) {
        let mut tally = Tally::default();
        let result = route().and_then(|route| self.write_frames(route, started, by, &mut tally));
        let mut inner = self.lock();
        inner.failed |= result.is_err();
        tally.captured = inner.captured;
        self.changed.notify_all();
        (tally, result)
    }

    fn write_owed(
        &self,
        route: &mut dyn Route,
        elapsed: Duration,
        fresh: &mut bool,
        tally: &mut Tally,
    ) -> io::Result<()> {
        tally.cut_to(elapsed, MOST_BEHIND);
        for _ in 0..tally.owed(elapsed).min(BATCH) {
            route.emit()?;
            tally.wrote(std::mem::take(fresh));
            if !self.may_emit() {
                break;
            }
        }
        Ok(())
    }

    fn write_frames(
        &self,
        mut route: Box<dyn Route>,
        started: impl FnOnce(Instant),
        by: By<'_>,
        tally: &mut Tally,
    ) -> io::Result<()> {
        let mut started = Some(started);
        let mut clock = None;
        let mut fresh = false;
        loop {
            match self.next(clock, tally) {
                Work::Allocate(offer, waiting) => {
                    if let Some(buffer) = waiting {
                        self.show(route.as_mut(), buffer)?;
                        fresh = true;
                    }
                    let memory = route.allocate(&offer);
                    let mut inner = self.lock();
                    inner.attempt = route.attempt();
                    inner.free = (0..memory.as_ref().map_or(0, Vec::len)).collect();
                    inner.shown = None;
                    inner.memory = Some(memory);
                    self.changed.notify_all();
                }
                Work::First(buffer) => {
                    self.show(route.as_mut(), buffer)?;
                    route.emit()?;
                    tally.wrote(true);
                    let now = Instant::now();
                    clock = Some(now);
                    self.lock().started = true;
                    if let Some(started) = started.take() {
                        started(now);
                    }
                }
                Work::Frames(waiting, elapsed) => {
                    if let Some(buffer) = waiting {
                        self.show(route.as_mut(), buffer)?;
                        fresh = true;
                    }
                    self.write_owed(route.as_mut(), elapsed, &mut fresh, tally)?;
                }
                Work::Finish(owed) => {
                    if let Some(elapsed) = owed {
                        tally.cut_to(elapsed, 0);
                    }
                    return route.finish(by);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::frames_by;
    use proptest::{collection::vec, prelude::*};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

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

        fn attempt(&self) -> Option<Attempt> {
            Some(Attempt::Memory)
        }

        fn emit(&mut self) -> io::Result<()> {
            std::thread::sleep(self.per_frame);
            if self.written.fetch_add(1, Ordering::Relaxed) + 1 >= self.fails_at {
                return Err(io::Error::other("full"));
            }
            Ok(())
        }

        fn finish(self: Box<Self>, _: By<'_>) -> io::Result<()> {
            Ok(())
        }
    }

    fn slow(millis: u64, fails_at: u64) -> (Box<Slow>, Arc<AtomicU64>) {
        let written = Arc::new(AtomicU64::new(0));
        let route = Slow {
            per_picture: Duration::from_millis(millis),
            per_frame: Duration::ZERO,
            written: Arc::clone(&written),
            fails_at,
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
                let writer = scope.spawn(|| handover.write(|| Ok(route), |at| *start.lock().unwrap() = Some(at), &Instant::now));
                handover.allocate(OFFER).unwrap();
                handover.filled(handover.take().unwrap());
                while start.lock().unwrap().is_none() {
                    std::thread::sleep(Duration::from_millis(1));
                }
                for (index, gap) in gaps.iter().enumerate() {
                    std::thread::sleep(Duration::from_millis(*gap));
                    if resize && index == gaps.len() / 2 {
                        handover.allocate(OFFER).unwrap();
                    }
                    let buffer = handover.take().expect("a buffer is always free for the capture");
                    handover.filled(buffer);
                }
                let at = Instant::now();
                handover.end(End { at, emit_by: at + LONG });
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
            let writer = scope.spawn(|| handover.write(|| Ok(route), |_| {}, &Instant::now));
            handover.allocate(OFFER).unwrap();
            handover.filled(handover.take().unwrap());
            assert!(writer.join().unwrap().1.is_err());
        });
        assert!(handover.failed());
        assert!(handover.allocate(OFFER).is_err());
    }

    #[test]
    fn an_end_before_the_first_picture_writes_nothing() {
        let (route, written) = slow(0, u64::MAX);
        let handover = Handover::default();
        let now = Instant::now();
        handover.end(End { at: now, emit_by: now });
        let (tally, result) = handover.write(|| Ok(route), |_| panic!("nothing started"), &Instant::now);
        result.unwrap();
        assert_eq!((tally, written.load(Ordering::Relaxed)), (Tally::default(), 0));
    }
    #[test]
    fn new_buffers_before_the_first_picture_is_written_still_start_the_recording() {
        let (route, written) = slow(0, u64::MAX);
        let handover = Handover::default();
        let (told, start) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| handover.write(|| Ok(route), |at| told.send(at).unwrap(), &Instant::now));
            handover.allocate(OFFER).unwrap();
            let memory = {
                let mut inner = handover.lock();
                let buffer = inner.free.pop().unwrap();
                inner.waiting = Some(buffer);
                inner.captured = 1;
                drop(inner);
                handover.allocate(OFFER)
            };
            assert_eq!(memory.unwrap().len(), BUFFERS);
            let started = start.recv_timeout(LONG).map(|_| handover.started());
            let at = Instant::now();
            handover.end(End { at, emit_by: at + LONG });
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
        let (tally, end, ended) = std::thread::scope(|scope| {
            let writer =
                scope.spawn(|| handover.write(|| Ok(route), |at| *start.lock().unwrap() = Some(at), &Instant::now));
            handover.allocate(OFFER).unwrap();
            handover.filled(handover.take().unwrap());
            std::thread::sleep(recorded);
            let at = Instant::now();
            let before = written.load(Ordering::Relaxed);
            handover.end(End {
                at,
                emit_by: at + emitting,
            });
            let (tally, result) = writer.join().unwrap();
            result.unwrap();
            let since = written.load(Ordering::Relaxed) - before;
            assert!(since >= 2, "{since} frames after the end");
            (tally, at, at.elapsed())
        });
        assert!(ended < emitting * 3, "{ended:?}");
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
        let mut tally = Tally::default();
        let Work::Frames(_, elapsed) = handover.next(Some(clock), &tally) else {
            panic!("frames are owed");
        };
        handover
            .write_owed(route.as_mut(), elapsed, &mut false, &mut tally)
            .unwrap();
        assert_eq!(written.load(Ordering::Relaxed), BATCH);
        assert_eq!(tally.owed(elapsed), MOST_BEHIND - BATCH);
    }
}

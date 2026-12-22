// SPDX-License-Identifier: MIT
//! One recording, from its first picture to its file.

use crate::capture::{Capture, Fulcrum, Happening, NoSession};
use crate::encode::{End, Handover, Route};
use crate::footage::{self, Disk};
use crate::graphics::Fitting;
use crate::pace::Tally;
use crowbar_fs::capture::{Draft, Kind};
use crowbar_protocol::recorder::{Ending, Refusal, Saved, Target};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const FIRST_PICTURE_TIMEOUT: Duration = Duration::from_secs(5);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(30);
const REWRITE_TIMEOUT: Duration = Duration::from_secs(600);
const WAIT_SLICE: Duration = Duration::from_millis(50);
const DISK_INTERVAL: Duration = Duration::from_secs(1);
/// The least time from asking for one picture to asking for the next. A 60 Hz
/// display is asked again as soon as a picture is in, and a faster one is not
/// captured in vain.
const PICTURE_INTERVAL: Duration = Duration::from_millis(12);
const MISSES: u32 = 100;
/// The most to rewrite when the service itself is stopping.
const HURRIED_REWRITE: u64 = 256 << 20;
const HURRIED_FLUSH: Duration = Duration::from_secs(3);
const HURRIED_REWRITE_TIMEOUT: Duration = Duration::from_secs(4);

pub(crate) struct Options {
    pub fulcrum: Arc<Fulcrum>,
    /// The person's home directory.
    pub home: PathBuf,
    pub disk: Disk,
}

#[derive(Clone, Copy, Debug)]
struct Asked {
    at: Instant,
    ending: Ending,
    hurried: bool,
}

/// A request to end a recording, from any thread.
#[derive(Default)]
pub(crate) struct Stop(Mutex<Option<Asked>>);

impl Stop {
    /// End the recording now. The first request says why. `hurried` leaves out
    /// what takes long, whoever asked first.
    pub(crate) fn ask(&self, ending: Ending, hurried: bool) {
        let mut asked = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        asked
            .get_or_insert(Asked {
                at: Instant::now(),
                ending,
                hurried,
            })
            .hurried |= hurried;
    }

    fn asked(&self) -> Option<Asked> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hurried(&self) -> bool {
        self.asked().is_some_and(|asked| asked.hurried)
    }
}

/// What a recording is doing, as it goes.
pub(crate) enum Progress {
    /// Its time counts from this moment.
    Started(Instant),
    /// Capture is over.
    Saving,
}

#[derive(Debug)]
pub(crate) enum Outcome {
    /// It never started.
    Refused(Refusal, String),
    Saved(Saved),
    /// It started and nothing of it plays.
    Lost(String),
}

fn unavailable(error: impl std::fmt::Display) -> Outcome {
    Outcome::Refused(Refusal::Unavailable, format!("Recording could not start: {error}"))
}

fn no_target(target: &Target) -> Outcome {
    let what = match target {
        Target::Display { output } => format!("There is no display named {output} to record."),
        Target::Region { output, .. } => format!("That region is not on a display named {output}."),
        Target::Window { .. } => "That window is not there to record.".into(),
    };
    Outcome::Refused(Refusal::NoTarget, what)
}

fn locked() -> Outcome {
    Outcome::Refused(Refusal::Locked, "Unlock the desktop to record it.".into())
}

/// The route from Fulcrum's pictures to the draft's file.
fn route(draft: &Draft) -> io::Result<Box<dyn Route>> {
    Ok(Box::new(Fitting::new(draft.file().try_clone()?)))
}

/// Record `target` until `stop` or something else ends it.
pub(crate) fn record(
    options: &Options,
    target: &Target,
    pointer: bool,
    stop: &Stop,
    progress: &(dyn Fn(Progress) + Sync),
) -> Outcome {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let draft = match Kind::Recording.draft(&options.home, &stamp) {
        Ok(draft) => draft,
        Err(error) => return unavailable(error),
    };
    match options.disk.free(draft.file()) {
        Ok(free) if free < options.disk.start => {
            return Outcome::Refused(
                Refusal::LowDisk,
                "There is too little free disk space to record. Free up at least 1 GB and try again.".into(),
            );
        }
        Ok(_) => {}
        Err(error) => return unavailable(error),
    }
    let mut turn = match options.fulcrum.capture(target, pointer, Instant::now() + OPEN_TIMEOUT) {
        Ok(turn) => turn,
        Err(NoSession::Locked) => return locked(),
        Err(NoSession::NoTarget) => return no_target(target),
        Err(NoSession::Failed(error)) => return unavailable(error),
    };
    let handover = Handover::default();
    let started = Mutex::new(None);
    let (ended, tally, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            handover.write(
                || route(&draft),
                |at| {
                    *started.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
                    progress(Progress::Started(at));
                },
            )
        });
        let ended = follow(&mut turn.capture, &handover, &draft, options.disk, stop);
        let flush = if stop.hurried() { HURRIED_FLUSH } else { FLUSH_TIMEOUT };
        handover.end(End {
            at: ended.at,
            by: Instant::now() + flush,
        });
        if started.lock().unwrap_or_else(PoisonError::into_inner).is_some() {
            progress(Progress::Saving);
        }
        let (tally, written) = writer
            .join()
            .unwrap_or_else(|_| (Tally::default(), Err(io::Error::other("The encoder's thread failed."))));
        (ended, tally, written)
    });
    drop(turn);
    if started.into_inner().unwrap_or_else(PoisonError::into_inner).is_none() {
        return match ended.ending {
            Ending::Locked => locked(),
            Ending::WindowClosed | Ending::DisplayRemoved => no_target(target),
            Ending::LowDisk => Outcome::Refused(Refusal::LowDisk, "The disk is almost full.".into()),
            Ending::Stopped | Ending::Interrupted => Outcome::Refused(
                Refusal::Unavailable,
                "The recording was stopped before it began.".into(),
            ),
            Ending::Failed => unavailable(
                ended
                    .error
                    .or(written.err())
                    .unwrap_or_else(|| io::Error::other("no picture came")),
            ),
        };
    }
    eprintln!(
        "Recorded {} frames: {} pictures captured, {} frames repeated, {} pictures dropped.",
        tally.frames,
        tally.captured,
        tally.repeated(),
        tally.dropped()
    );
    if let Some(error) = &ended.error {
        eprintln!("Capture failed: {error}");
    }
    let mut ending = ended.ending;
    if let Err(error) = written {
        eprintln!("Encoding failed: {error}");
        let full = options
            .disk
            .free(draft.file())
            .is_ok_and(|free| free < options.disk.stop);
        if matches!(ending, Ending::Failed | Ending::Stopped) {
            ending = if full { Ending::LowDisk } else { Ending::Failed };
        }
    }
    keep(draft, ending, options.disk, stop.hurried())
}

/// Give a draft its name, and say what became of it.
pub(crate) fn keep(draft: Draft, ending: Ending, disk: Disk, hurried: bool) -> Outcome {
    let small = draft.file().metadata().is_ok_and(|file| file.len() <= HURRIED_REWRITE);
    let limit = if hurried {
        HURRIED_REWRITE_TIMEOUT
    } else {
        REWRITE_TIMEOUT
    };
    let rewrite_by = (small || !hurried).then(|| Instant::now() + limit);
    match footage::save(draft, ending, rewrite_by, disk) {
        Ok(Some(saved)) => Outcome::Saved(saved),
        Ok(None) => Outcome::Lost("The recording failed before anything could be saved.".into()),
        Err(error) => Outcome::Lost(format!("The recording could not be saved: {error}")),
    }
}

struct Ended {
    at: Instant,
    ending: Ending,
    error: Option<io::Error>,
}

impl Ended {
    fn new(ending: Ending) -> Self {
        Self {
            at: Instant::now(),
            ending,
            error: None,
        }
    }
}

fn follow(capture: &mut Capture, handover: &Handover, draft: &Draft, disk: Disk, stop: &Stop) -> Ended {
    match pictures(capture, handover, draft, disk, stop) {
        Ok(ended) => ended,
        Err(error) => Ended {
            error: Some(error),
            ..Ended::new(Ending::Failed)
        },
    }
}

fn pictures(capture: &mut Capture, handover: &Handover, draft: &Draft, disk: Disk, stop: &Stop) -> io::Result<Ended> {
    let first_by = Instant::now() + FIRST_PICTURE_TIMEOUT;
    let mut filled = false;
    let mut misses = 0;
    let mut ready = false;
    let mut ask_from = Instant::now();
    let mut disk_from = Instant::now();
    loop {
        if let Some(asked) = stop.asked() {
            return Ok(Ended {
                at: asked.at,
                ..Ended::new(asked.ending)
            });
        }
        let now = Instant::now();
        if handover.failed() {
            return Ok(Ended::new(Ending::Failed));
        }
        if !filled && now >= first_by {
            return Err(io::Error::other("no picture came"));
        }
        if now >= disk_from {
            if disk.free(draft.file())? < disk.stop {
                return Ok(Ended::new(Ending::LowDisk));
            }
            disk_from = now + DISK_INTERVAL;
        }
        let mut until = now + WAIT_SLICE;
        if ready && !capture.asked() {
            if filled && !handover.started() {
                until = now + Duration::from_millis(2);
            } else if now < ask_from {
                until = until.min(ask_from);
            } else if let Some(buffer) = handover.take() {
                capture.ask(buffer)?;
                ask_from = now + PICTURE_INTERVAL;
            } else {
                until = now + Duration::from_millis(1);
            }
        }
        match capture.next(until)? {
            None => {}
            Some(Happening::Offer(offer)) => {
                let size = offer.size;
                misses = 0;
                capture.withdraw()?;
                let memory = handover.allocate(offer)?;
                capture.attach(size, memory)?;
                ready = true;
            }
            Some(Happening::Filled(buffer)) => {
                filled = true;
                misses = 0;
                handover.filled(buffer);
            }
            Some(Happening::Missed(buffer)) => {
                misses += 1;
                if misses > MISSES {
                    return Err(io::Error::other("Fulcrum keeps failing to capture"));
                }
                handover.give_back(buffer);
            }
            Some(Happening::Over(ending)) => return Ok(Ended::new(ending)),
        }
    }
}

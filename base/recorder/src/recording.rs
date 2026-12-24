// SPDX-License-Identifier: MIT
//! One recording, from its first picture to its file.

use crate::camera::{Lens, Places};
use crate::capture::{Capture, Errand, Fulcrum, Happening, NoSession, Turn};
use crate::clock::Clock;
use crate::encode::{Attempt, Handover, Limits, Plan, Route};
use crate::ffmpeg::{self, Finish, Rewrite};
use crate::footage::{self, Disk};
use crate::pace::{Tally, due_at};
use crate::sound::{self, Feed, Sound, Sources, Wanted};
use crowbar_fs::capture::{Draft, Kind};
use crowbar_ipc::cgroup::is_valid_thread_cgroup_name;
use crowbar_protocol::recorder::{
    Ending, Heard, REWRITE_LIMIT, Refusal, SAVE_LIMIT, Saved, Source, TAKE_OVER_LIMIT, THREAD_FOLDER, Target,
};
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// How long Fulcrum has to say what ended a session that failed.
const LAST_WORD_TIMEOUT: Duration = Duration::from_secs(1);
const FIRST_PICTURE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long after its end a recording may take to get its last frames, to get
/// out of the encoder, and to be rewritten. Each counts from the end or, when
/// the service is stopping, all from the moment it was told to.
struct Patience {
    emit: Duration,
    flush: Duration,
    rewrite: Duration,
}

const USUAL: Patience = Patience {
    emit: Duration::from_secs(4),
    flush: Duration::from_secs(30),
    rewrite: REWRITE_LIMIT,
};
const _: () = {
    let ended = USUAL.emit.as_secs() + USUAL.flush.as_secs();
    let longest = if ended > TAKE_OVER_LIMIT.as_secs() {
        ended
    } else {
        TAKE_OVER_LIMIT.as_secs()
    };
    assert!(longest + REWRITE_LIMIT.as_secs() < SAVE_LIMIT.as_secs());
};
const HURRIED: Patience = Patience {
    emit: Duration::from_millis(1000),
    flush: Duration::from_millis(2500),
    rewrite: Duration::from_millis(4500),
};
/// How long after a recording is hurried the last step of its saving is given
/// up.
pub(crate) const HURRIED_LIMIT: Duration = {
    assert!(HURRIED.emit.as_millis() <= HURRIED.flush.as_millis());
    assert!(HURRIED.flush.as_millis() <= HURRIED.rewrite.as_millis());
    HURRIED.rewrite
};
/// The most to rewrite when the service is stopping.
const HURRIED_REWRITE: u64 = 64 << 20;
const WAIT_SLICE: Duration = Duration::from_millis(50);
const DISK_INTERVAL: Duration = Duration::from_secs(1);
/// The least time from asking for one picture to asking for the next. A 60 Hz
/// display is asked again as soon as a picture is in, and a faster one is not
/// captured in vain.
const PICTURE_INTERVAL: Duration = Duration::from_millis(12);
const MISSES: u32 = 100;
/// How long Fulcrum has to take back the picture asked for before a pause.
const RECALL_TIMEOUT: Duration = Duration::from_secs(1);
/// How often a paused recording with no encoder looks whether it goes on.
const PAUSE_INTERVAL: Duration = Duration::from_millis(100);
/// How often the sources of sound are looked after.
const HEAR_INTERVAL: Duration = Duration::from_millis(50);
/// How much of the time a start may take is for finding a way to record. The
/// rest is for ending the last attempt.
const BEGIN_SHARE: f32 = 0.9;
/// How many seconds past now the name of a thread's recording may say.
const MAX_LATER: u64 = 1000;

pub(crate) struct Options {
    pub fulcrum: Arc<Fulcrum>,
    /// The person's home directory.
    pub home: PathBuf,
    /// The folder with a folder of files for each thread.
    pub thread_files: Option<PathBuf>,
    pub disk: Disk,
    /// Where this machine's GPUs are found, as `/dev`.
    pub devices: PathBuf,
    pub cameras: Places,
    /// Makes the best route of a plan, which writes to a file.
    pub routes: fn(Plan, File, Arc<Feed>) -> Box<dyn Route>,
    /// The longest a start goes without an answer.
    pub start_limit: Duration,
}

impl Options {
    /// The folder a thread's recordings go in, which Lever has made. One that
    /// is not there is not made, since a thread that is deleted is gone.
    fn thread_folder(&self, thread: &str) -> io::Result<PathBuf> {
        let files = self
            .thread_files
            .as_ref()
            .filter(|_| is_valid_thread_cgroup_name(thread));
        let folder = files
            .map(|files| files.join(thread).join(THREAD_FOLDER))
            .ok_or_else(|| io::Error::other("the thread has no files."))?;
        let found = folder
            .symlink_metadata()
            .map_err(|_| io::Error::other("the thread has no folder for recordings."))?;
        if !found.is_dir() || found.uid() != crowbar_ipc::current_euid() || found.mode() & 0o077 != 0 {
            return Err(io::Error::other("the thread's folder for recordings is not private."));
        }
        Ok(folder)
    }

    /// The stamp for a thread's next recording, and the file it is to be. No
    /// other file of the thread's has that name or is to get it, so the file
    /// is known by it whatever happens to this program.
    pub(crate) fn next_file(&self, thread: &str) -> io::Result<(String, PathBuf)> {
        let folder = self.thread_folder(thread)?;
        let kind = Kind::Recording;
        let free = |stamp: &String| {
            let name = kind.name_at(stamp);
            folder.join(&name).symlink_metadata().is_err() && !kind.has_draft_for(&folder, &name)
        };
        let found = (0..MAX_LATER).map(|later| stamp(Duration::from_secs(later))).find(free);
        let stamp = found.ok_or_else(|| io::Error::other("the thread's folder has no free name."))?;
        let file = folder.join(kind.name_at(&stamp));
        Ok((stamp, file))
    }

    /// Every folder with threads' recordings in it.
    pub(crate) fn thread_folders(&self) -> Vec<PathBuf> {
        let threads = self.thread_files.as_ref().map(std::fs::read_dir);
        threads
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|thread| self.thread_folder(thread.ok()?.file_name().to_str()?).ok())
            .collect()
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Asked {
    at: Instant,
    pub(crate) ending: Ending,
    /// Its file goes to the Trash.
    discard: bool,
    hurried: Option<Instant>,
}

/// What the person wants of a recording while it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Wishes {
    /// Counts what was asked, so that who asks knows when it is done.
    pub revision: u64,
    pub paused: bool,
    pub sound: Wanted,
}

/// What is asked of a recording, from any thread.
#[derive(Default)]
pub(crate) struct Controls {
    end: Mutex<Option<Asked>>,
    wishes: Mutex<Wishes>,
}

impl Controls {
    /// End the recording now and save it. The first request says why.
    pub(crate) fn ask(&self, ending: Ending) {
        self.end(ending, false);
    }

    /// End the recording now, as `ending`, and move it to the Trash, unless
    /// something ended it before.
    pub(crate) fn discard(&self, ending: Ending) {
        self.end(ending, true);
    }

    fn end(&self, ending: Ending, discard: bool) {
        self.end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(Asked {
                at: Instant::now(),
                ending,
                discard,
                hurried: None,
            });
    }

    /// Ask for something else. Gives the revision that asks for it.
    pub(crate) fn wish(&self, wish: impl FnOnce(&mut Wishes)) -> u64 {
        let mut wishes = self.wishes.lock().unwrap_or_else(PoisonError::into_inner);
        wish(&mut wishes);
        wishes.revision += 1;
        wishes.revision
    }

    pub(crate) fn wishes(&self) -> Wishes {
        self.wishes.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn discarded(&self) -> bool {
        self.asked().is_some_and(|asked| asked.discard)
    }

    /// Have the recording end, if nothing ended it yet, and leave out what
    /// takes long.
    pub(crate) fn hurry(&self) {
        self.ask(Ending::Interrupted);
        if let Some(asked) = &mut *self.end.lock().unwrap_or_else(PoisonError::into_inner) {
            asked.hurried.get_or_insert_with(Instant::now);
        }
    }

    pub(crate) fn asked(&self) -> Option<Asked> {
        *self.end.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hurried(&self) -> Option<Instant> {
        self.asked()?.hurried
    }

    /// When to give up on a step that began at `from`.
    fn limit(&self, from: Instant, step: fn(&Patience) -> Duration) -> Instant {
        let usual = from + step(&USUAL);
        self.hurried().map_or(usual, |at| usual.min(at + step(&HURRIED)))
    }
}

/// What a recording is doing, as it goes.
pub(crate) enum Progress {
    /// Its time counts by this clock.
    Started(Clock),
    /// It was paused or goes on.
    Turned(Clock),
    /// What was asked up to this revision is done.
    Done(u64),
    /// Its sources of sound fare otherwise.
    Sound(Sources),
    /// Its camera fares otherwise.
    Camera(Source),
    /// Capture is over.
    Saving,
}

/// A recording that has its name.
#[derive(Clone, Debug)]
pub(crate) struct Kept {
    pub saved: Saved,
    /// How long its picture is, where that is known.
    pub length: Option<Duration>,
    /// How desktop sound and the microphone did.
    pub heard: [Heard; 2],
}

#[derive(Debug)]
pub(crate) enum Outcome {
    /// It never started.
    Refused(Refusal, String),
    Saved(Kept),
    /// It is in the Trash.
    Discarded,
    /// It started, and has no file, or one that nobody asked for.
    Lost(Ending, String),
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

pub(crate) fn not_allowed() -> Outcome {
    let why = "What allowed this recording has ended.";
    Outcome::Refused(Refusal::NotAllowed, why.into())
}

/// What a recording may see besides its picture: the camera, and what gives a
/// session that is open already, once the recording can hear it.
type Seen<'a> = (&'a Arc<Lens>, &'a dyn Fn() -> Option<Turn>);

/// Record what `errand` names until `stop` or something else ends it. The
/// camera is let go of once this returns.
pub(crate) fn record(
    options: &Options,
    errand: &Errand,
    pointer: bool,
    seen: Seen<'_>,
    stop: &Controls,
    progress: &(dyn Fn(Progress) + Sync),
) -> Outcome {
    let _rests = OnDrop(|| seen.0.rest());
    let sound = Sound::default();
    match make(options, errand, pointer, seen, stop, progress, &sound) {
        Outcome::Saved(kept) => Outcome::Saved(Kept {
            heard: sound.results(),
            ..kept
        }),
        outcome => outcome,
    }
}

/// The stamp of a file that is made `later` than now.
fn stamp(later: Duration) -> String {
    (chrono::Local::now() + later).format("%Y%m%d-%H%M%S").to_string()
}

fn make(
    options: &Options,
    errand: &Errand,
    pointer: bool,
    (lens, ready): Seen<'_>,
    stop: &Controls,
    progress: &(dyn Fn(Progress) + Sync),
    sound: &Sound,
) -> Outcome {
    let target = errand.target();
    let draft = match errand {
        Errand::Persons(_) => Kind::Recording.draft(&options.home, &stamp(Duration::ZERO)),
        Errand::Threads(grant, stamp) => options
            .thread_folder(&grant.thread)
            .and_then(|folder| Kind::Recording.draft_in(&folder, stamp)),
    };
    let draft = match draft {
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
    let session = Session {
        options,
        draft: &draft,
        stop,
        progress,
        sound,
        lens,
        sources: Mutex::default(),
        limit: errand.grant().map(|grant| grant.limit),
        until: Mutex::default(),
        camera: Mutex::default(),
    };
    let begin_within = options.start_limit.mul_f32(BEGIN_SHARE);
    let begin_by = Instant::now() + begin_within;
    let mut told = false;
    let mut plan = Plan {
        attempt: Attempt::Nvidia,
        hardware: ffmpeg::hardware(&options.devices),
    };
    let (taken, unread) = loop {
        if told {
            let mut standing = Clock::default();
            standing.start(Instant::now());
            standing.pause(Instant::now());
            let mut told_so = false;
            let ended = wait_out_a_pause(&options.fulcrum, stop, |wishes| {
                if !std::mem::replace(&mut told_so, true) {
                    progress(Progress::Turned(standing.clone()));
                }
                session.hear(&wishes.sound, false);
                progress(Progress::Done(wishes.revision));
            });
            if let Some(ending) = ended {
                stop.ask(ending);
                return keep(draft, ending, options, finish(sound), None, stop);
            }
        }
        let begin_by = if told { Instant::now() + begin_within } else { begin_by };
        let open_by = begin_by.min(Instant::now() + OPEN_TIMEOUT);
        let opened = ready().map_or_else(|| options.fulcrum.capture(errand, pointer, open_by), Ok);
        let mut turn = match opened {
            Ok(turn) => turn,
            Err(error) if told => {
                eprintln!("The recording could not go on: {error:?}");
                let ending = match error {
                    NoSession::NotAllowed => Ending::ShareEnded,
                    _ => Ending::Failed,
                };
                stop.ask(ending);
                return keep(draft, ending, options, finish(sound), None, stop);
            }
            Err(NoSession::NotAllowed) => return not_allowed(),
            Err(NoSession::Locked) => return locked(),
            Err(NoSession::NoTarget) => return no_target(target),
            Err(NoSession::Failed(error)) => return unavailable(error),
        };
        let mut taken = session.take(&mut turn.capture, &plan, begin_by, told);
        told |= taken.started;
        let plays = footage::plays(&draft);
        let again = taken.ending == Ending::Failed && matches!(plays, Ok(false)) && Instant::now() < begin_by;
        let next = taken.next.take().filter(|_| again);
        if next.is_some() {
            match turn.capture.ending(Instant::now() + LAST_WORD_TIMEOUT) {
                Ok(None) => {}
                Err(_) if !told => {}
                Ok(Some(ending)) => {
                    taken.ending = ending;
                    break (taken, false);
                }
                Err(error) => {
                    taken.error = Some(error);
                    break (taken, false);
                }
            }
        }
        match next {
            Some(next) => {
                let why = taken.error.unwrap_or_else(|| io::Error::other("it gave no reason"));
                eprintln!("Trying another way to record: {why}");
                plan = next;
            }
            None => break (taken, plays.is_err()),
        }
    };
    if !told && !unread {
        return match taken.ending {
            Ending::Locked => locked(),
            Ending::WindowClosed | Ending::DisplayRemoved => no_target(target),
            Ending::LowDisk => Outcome::Refused(Refusal::LowDisk, "The disk is almost full.".into()),
            Ending::ShareEnded | Ending::TurnEnded => not_allowed(),
            Ending::PersonStopped => Outcome::Refused(
                Refusal::PersonStopped,
                "The person stopped the recording before it began.".into(),
            ),
            Ending::Stopped | Ending::Interrupted | Ending::TimeLimit => Outcome::Refused(
                Refusal::Unavailable,
                "The recording was stopped before it began.".into(),
            ),
            Ending::Failed => unavailable(taken.error.unwrap_or_else(|| io::Error::other("no picture came"))),
        };
    }
    if taken.ending == Ending::Failed {
        stop.ask(Ending::Failed);
        progress(Progress::Saving);
    }
    let tally = taken.tally;
    eprintln!(
        "Recorded {} frames: {} pictures captured, {} frames repeated, {} pictures dropped, {} frames cut.",
        tally.frames,
        tally.captured,
        tally.repeated(),
        tally.dropped(),
        tally.cut
    );
    let mut ending = taken.ending;
    if let Some(error) = taken.error {
        eprintln!("The recording failed: {error}");
        let full = options
            .disk
            .free(draft.file())
            .is_ok_and(|free| free < options.disk.stop);
        if matches!(ending, Ending::Failed | Ending::Stopped) {
            ending = if full { Ending::LowDisk } else { Ending::Failed };
        }
    }
    let length = (tally.frames > 0).then(|| due_at(tally.frames));
    keep(draft, ending, options, finish(sound), length, stop)
}

/// Wait until a recording whose encoder failed is not paused, so that the next
/// one begins with nothing of the pause, doing `meanwhile` as long as it is.
/// Gives what ended it.
pub(crate) fn wait_out_a_pause(
    fulcrum: &Fulcrum,
    stop: &Controls,
    mut meanwhile: impl FnMut(&Wishes),
) -> Option<Ending> {
    loop {
        let wishes = stop.wishes();
        if !wishes.paused {
            return None;
        }
        meanwhile(&wishes);
        if let Some(asked) = stop.asked() {
            return Some(asked.ending);
        }
        if !fulcrum.unlocked() {
            return Some(Ending::Locked);
        }
        std::thread::sleep(PAUSE_INTERVAL);
    }
}

fn finish(sound: &Sound) -> Finish {
    if sound.used() { Finish::Even } else { Finish::Silent }
}

/// What every capture session of one recording shares.
struct Session<'a> {
    options: &'a Options,
    draft: &'a Draft,
    stop: &'a Controls,
    progress: &'a (dyn Fn(Progress) + Sync),
    sound: &'a Sound,
    lens: &'a Arc<Lens>,
    /// How the sources fared when that was last told.
    sources: Mutex<Sources>,
    /// The longest it may be, and when that is, once it has started.
    limit: Option<Duration>,
    until: Mutex<Option<Instant>>,
    /// How the camera fared when that was last told.
    camera: Mutex<Source>,
}

/// Does something when it goes, a panic included.
struct OnDrop<F: Fn()>(F);

impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// What one capture session made.
struct Taken {
    started: bool,
    /// What to try in place of it.
    next: Option<Plan>,
    tally: Tally,
    ending: Ending,
    error: Option<io::Error>,
}

impl Session<'_> {
    /// Record from one capture session. `told` is whether the recording has
    /// started with an earlier one.
    fn take(&self, capture: &mut Capture, plan: &Plan, begin_by: Instant, told: bool) -> Taken {
        let Self {
            options,
            draft,
            stop,
            progress,
            sound,
            lens,
            ..
        } = *self;
        let handover = Handover::seen_by(Arc::clone(lens));
        let feed = Arc::new(Feed::default());
        let ended_at = Mutex::new(None);
        let limit = |step: fn(&Patience) -> Duration| {
            let ended = *ended_at.lock().unwrap_or_else(PoisonError::into_inner);
            stop.limit(ended.unwrap_or_else(Instant::now), step)
        };
        let emit_by = || limit(|patience| patience.emit);
        let finish_by = || limit(|patience| patience.flush);
        let playable = || footage::plays(draft).unwrap_or(true);
        let limits = Limits {
            start: begin_by,
            emit: &emit_by,
            finish: &finish_by,
            playable: &playable,
        };
        std::thread::scope(|scope| {
            let _ends = OnDrop(|| {
                let now = Instant::now();
                ended_at
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert(now);
                handover.end(now);
                sound.rest();
                lens.rest();
            });
            let writer = std::thread::Builder::new()
                .name("recorder-writer".into())
                .spawn_scoped(scope, || {
                    handover.write(
                        || {
                            let output = draft.file().try_clone()?;
                            Ok((options.routes)(plan.clone(), output, Arc::clone(&feed)))
                        },
                        |clock| progress(Progress::Started(clock)),
                        limits,
                    )
                });
            let player = std::thread::Builder::new()
                .name("recorder-sound".into())
                .spawn_scoped(scope, || {
                    if let Some(started) = handover.wait_for_start() {
                        sound::play(started, || handover.timing(), sound, &feed);
                    }
                });
            let writer = match writer.and_then(|writer| player.map(|_| writer)) {
                Ok(writer) => writer,
                Err(error) => {
                    return Taken {
                        started: false,
                        next: None,
                        tally: Tally::default(),
                        ending: Ending::Failed,
                        error: Some(error),
                    };
                }
            };
            let ended = self.follow(capture, &handover, begin_by);
            *ended_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
            handover.end(ended.at);
            if ended.ending != Ending::Failed {
                stop.ask(ended.ending);
            }
            sound.rest();
            lens.rest();
            let _ = capture.close();
            if (told || handover.started()) && ended.ending != Ending::Failed {
                progress(Progress::Saving);
            }
            let joined = writer.join();
            let next = if joined.is_ok() {
                handover.next_plan()
            } else {
                plan.clone().next()
            };
            let (tally, written) =
                joined.unwrap_or_else(|_| (Tally::default(), Err(io::Error::other("The encoder's thread failed."))));
            Taken {
                started: handover.started(),
                next,
                tally,
                ending: ended.ending,
                error: written.err().or(ended.error),
            }
        })
    }
}

/// Give a draft its name, or put it in the Trash, and say what became of it.
///
/// `length` is how long its picture is, where that is known.
pub(crate) fn keep(
    draft: Draft,
    ending: Ending,
    options: &Options,
    finish: Finish,
    length: Option<Duration>,
    stop: &Controls,
) -> Outcome {
    if stop.discarded() {
        return match footage::discard(draft, &options.home) {
            Ok(true) => Outcome::Discarded,
            Ok(false) => Outcome::Lost(
                ending,
                "Nothing of the recording plays, so there is nothing in the Trash.".into(),
            ),
            Err(error) => Outcome::Lost(
                ending,
                format!("The recording could not be moved to the Trash: {error}. It is kept."),
            ),
        };
    }
    let from = Instant::now();
    let by = || stop.limit(from, |patience| patience.rewrite);
    let small = draft.file().metadata().is_ok_and(|file| file.len() <= HURRIED_REWRITE);
    let rewrite: Option<Rewrite<'_>> = if small || stop.hurried().is_none() {
        Some(Rewrite {
            finish,
            length,
            by: &by,
        })
    } else {
        None
    };
    match footage::save(draft, ending, rewrite, options.disk) {
        Ok(Some(saved)) => Outcome::Saved(Kept {
            saved,
            length,
            heard: Default::default(),
        }),
        Ok(None) => Outcome::Lost(ending, "The recording failed before anything could be saved.".into()),
        Err(error) => Outcome::Lost(
            ending,
            format!(
                "The recording could not be saved: {error}. It is kept, and is saved when the recorder next starts."
            ),
        ),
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

impl Session<'_> {
    fn follow(&self, capture: &mut Capture, handover: &Handover, begin_by: Instant) -> Ended {
        self.pictures(capture, handover, begin_by)
            .unwrap_or_else(|error| Ended {
                error: Some(error),
                ..Ended::new(Ending::Failed)
            })
    }

    /// Hold the sources the person wants while the recording runs, and tell when
    /// one fares otherwise.
    fn hear(&self, wanted: &Wanted, runs: bool) {
        let sources = self.sound.tend(wanted, runs, Instant::now());
        let before = std::mem::replace(
            &mut *self.sources.lock().unwrap_or_else(PoisonError::into_inner),
            sources,
        );
        if before != sources {
            (self.progress)(Progress::Sound(sources));
        }
    }

    /// Let the camera be open unless the recording is paused or is to be, and
    /// tell when it fares otherwise.
    fn watch(&self, paused: bool) {
        if !paused {
            self.lens.wake();
        }
        let camera = self.lens.state();
        let before = std::mem::replace(&mut *self.camera.lock().unwrap_or_else(PoisonError::into_inner), camera);
        if before != camera {
            (self.progress)(Progress::Camera(camera));
        }
    }

    /// Pause or go on, as the person wishes. Nothing more is captured, heard
    /// or seen once a pause is told.
    fn turn(&self, capture: &mut Capture, handover: &Handover, wishes: &Wishes) -> io::Result<()> {
        let clock = if wishes.paused {
            let clock = handover.pause(Instant::now());
            self.hear(&wishes.sound, false);
            self.lens.rest();
            if let Some(buffer) = capture.recall(Instant::now() + RECALL_TIMEOUT)? {
                handover.give_back(buffer);
            }
            clock
        } else {
            self.hear(&wishes.sound, true);
            handover.resume(Instant::now())
        };
        (self.progress)(Progress::Turned(clock));
        Ok(())
    }

    /// When the recording has been as long as it may be.
    fn is_due(&self, handover: &Handover) -> Option<Instant> {
        let limit = self.limit?;
        let mut until = self.until.lock().unwrap_or_else(PoisonError::into_inner);
        if until.is_none() {
            *until = handover.timing().clock.started().map(|started| started + limit);
        }
        *until
    }

    fn pictures(&self, capture: &mut Capture, handover: &Handover, begin_by: Instant) -> io::Result<Ended> {
        let Self {
            options: &Options { disk, .. },
            draft,
            stop,
            ..
        } = *self;
        let first_by = begin_by.min(Instant::now() + FIRST_PICTURE_TIMEOUT);
        let mut filled = false;
        let mut misses = 0;
        let mut ready = false;
        let mut size = None;
        let mut ask_from = Instant::now();
        let mut disk_from = Instant::now();
        let mut paused = false;
        let mut heard: Option<(Instant, (Wishes, bool))> = None;
        let mut done = None;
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
            if let Some(at) = self.is_due(handover).filter(|at| now >= *at) {
                return Ok(Ended {
                    at,
                    ..Ended::new(Ending::TimeLimit)
                });
            }
            let wishes = stop.wishes();
            let started = handover.started();
            if started && wishes.paused != paused {
                paused = wishes.paused;
                self.turn(capture, handover, &wishes)?;
                ask_from = now;
            }
            let now_is = (wishes, started);
            if heard
                .as_ref()
                .is_none_or(|(at, before)| now >= *at + HEAR_INTERVAL || *before != now_is)
            {
                self.hear(&now_is.0.sound, now_is.1 && !now_is.0.paused);
                self.watch(now_is.0.paused);
                let pauses_later = now_is.0.paused && !now_is.1;
                if done != Some(now_is.0.revision) && !pauses_later {
                    done = Some(now_is.0.revision);
                    (self.progress)(Progress::Done(now_is.0.revision));
                }
                heard = Some((now, now_is));
            }
            if !filled && now >= first_by {
                return Err(io::Error::other("no picture came"));
            }
            if now >= begin_by && !started {
                return Err(io::Error::other("no encoder began in time"));
            }
            if now >= disk_from {
                if disk.free(draft.file())? < disk.stop {
                    return Ok(Ended::new(Ending::LowDisk));
                }
                disk_from = now + DISK_INTERVAL;
            }
            if let Some(memory) = handover.memory()
                && let Some(size) = size.take()
            {
                capture.attach(size, memory?)?;
                ready = true;
            }
            let mut until = now + WAIT_SLICE;
            if size.is_some() {
                until = now + Duration::from_millis(2);
            }
            if ready && !paused && !capture.asked() {
                if filled && !started {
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
                    misses = 0;
                    ready = false;
                    size = Some(offer.size);
                    capture.withdraw()?;
                    handover.offer(offer);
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
}

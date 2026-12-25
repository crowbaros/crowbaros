// SPDX-License-Identifier: MIT
//! Writes what is kept of a video beside the original. The new file has no name
//! until it is whole and checked, and the original is only ever moved, and only
//! after that.

use crate::{
    child::{self, Failure},
    media_worker::{Source, version},
};
use crowbar_actions::ffmpeg::{
    FFMPEG,
    trim::{self, Cut, Frame, Kept},
};
use crowbar_fs::{Unfinished, placement::item_identity, trash};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

const REPORT: &str = "progress";
const REPORT_TAIL: u64 = 2048;
/// How far to look for the first key frame after the start of what is kept.
const HEAD: u64 = 4_000_000;
const MAX_HEAD_BYTES: u64 = 1 << 30;
/// How far a frame's time may be off in the new file, for the ticks it counts in.
const ROUNDING: u64 = 100;
/// How much longer than its picture the sound of a file may be.
const SOUND_TAIL: u64 = 100_000;
const FULL: u64 = 1 << 20;
/// The slowest disk to wait for while an index is moved to the front of a file.
const SLOWEST_DISK: u64 = 10 << 20;
const STOPPED_IT: &str = "Saving stopped.";
const NOT_AS_CHOSEN: &str = "The trimmed video did not come out as chosen, so it was not saved.";
const DISK_FULL: &str = "The disk is full. Free some space and try again.";
const CHANGED: &str = "The video changed, so nothing was saved. Open it again.";

const RUNS: u8 = 0;
const STOPPED: u8 = 1;
const GOES_THROUGH: u8 = 2;

/// How far a save has come, for a window to show and to stop.
#[derive(Debug, Default)]
pub(crate) struct Course {
    written: AtomicU64,
    finishing: AtomicBool,
    stage: AtomicU8,
    stopped: AtomicBool,
}

impl Course {
    /// Microseconds of video written.
    pub(crate) fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    pub(crate) fn finishing(&self) -> bool {
        self.finishing.load(Ordering::Relaxed)
    }

    /// Stops the save, unless it already goes through. Then this is false.
    pub(crate) fn stop(&self) -> bool {
        let stopped = self.settle(STOPPED);
        if stopped {
            self.stopped.store(true, Ordering::Release);
        }
        stopped
    }

    /// The one point after which nothing stops the save. False if it was stopped.
    pub(super) fn go_through(&self) -> bool {
        self.settle(GOES_THROUGH)
    }

    fn settle(&self, stage: u8) -> bool {
        let settled = self
            .stage
            .compare_exchange(RUNS, stage, Ordering::AcqRel, Ordering::Acquire);
        settled.is_ok() || settled == Err(stage)
    }

    pub(crate) fn was_stopped(&self) -> bool {
        self.stage.load(Ordering::Acquire) == STOPPED
    }

    pub(crate) fn goes_through(&self) -> bool {
        self.stage.load(Ordering::Acquire) == GOES_THROUGH
    }
}

pub(crate) struct Job {
    pub(crate) source: Arc<Source>,
    pub(crate) first: Frame,
    pub(crate) last: Frame,
    pub(crate) replace: Option<PathBuf>,
    pub(crate) writer: Writer,
}

/// Where the program that writes is found, and how long it may stand still.
#[derive(Clone, Debug)]
pub(crate) struct Writer {
    pub(crate) programs: String,
    pub(crate) stalled: Duration,
}

impl Default for Writer {
    fn default() -> Self {
        Self {
            programs: child::PROGRAMS.to_owned(),
            stalled: trim::STALLED,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Joined,
    Encoded,
}

#[derive(Default)]
struct Progress {
    before: Option<u64>,
    finishing: Option<Instant>,
}

impl Progress {
    /// Whether the writer has come further since the last look. Tells `course` how far.
    fn look(&mut self, now: Instant, report: &Path, output: &File, kept: u64, course: Option<&Course>) -> bool {
        let written = tail(report).ok().as_deref().and_then(trim::written);
        if let Some((course, written)) = course.zip(written) {
            course.written.store(written.min(kept), Ordering::Relaxed);
        }
        let bytes = output.metadata().map_or(0, |file| file.len());
        let advanced = self.advanced(now, written, kept, bytes);
        if let Some((course, since)) = course.zip(self.finishing) {
            let finishing = now.saturating_duration_since(since) > Duration::from_secs(1);
            course.finishing.store(finishing, Ordering::Relaxed);
        }
        advanced
    }

    fn advanced(&mut self, now: Instant, written: Option<u64>, kept: u64, bytes: u64) -> bool {
        if written.is_some_and(|written| written.saturating_add(1_000_000) >= kept) {
            let since = *self.finishing.get_or_insert(now);
            if now.saturating_duration_since(since) < Duration::from_secs(bytes / SLOWEST_DISK) {
                return true;
            }
        }
        let advanced = written != self.before;
        self.before = written;
        advanced
    }
}

/// What became of the original.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Original {
    Kept,
    /// It is in the Trash and the new file has its name.
    Replaced,
    /// It is in the Trash, and another file has the name the new one was to take.
    NameTaken,
    /// It was gone before the new file was whole.
    Gone,
    /// It could not be moved, for this reason.
    NotMoved(String),
    /// It was left alone, because the new file went elsewhere before it was moved.
    KeptAlone,
    /// It is in the Trash, and the new file went elsewhere before it took the name.
    InTrashAlone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    pub(crate) path: PathBuf,
    pub(crate) original: Original,
    pub(crate) way: Way,
}

/// The new file by its name, and the file itself, which stays open until all is
/// settled so that no other can be taken for it.
pub(super) struct Named {
    pub(super) path: PathBuf,
    file: File,
    written: (u64, Option<SystemTime>),
}

impl Named {
    fn new(path: PathBuf, file: File) -> io::Result<Self> {
        let written = version(&file)?;
        Ok(Self { path, file, written })
    }

    /// Whether the file at `path` is the one that was made, as it was made.
    fn is_at(&self, path: &Path) -> bool {
        let identity = self.file.metadata().map(|file| (file.dev(), file.ino())).ok();
        identity.is_some()
            && item_identity(path) == identity
            && version(&self.file).is_ok_and(|now| now == self.written)
    }

    fn is_there(&self) -> bool {
        self.is_at(&self.path)
    }
}

pub(super) enum Standing {
    AsOpened,
    Gone,
}

/// Bytes a person may still write in `dir`.
fn available(dir: &Path) -> io::Result<u64> {
    let volume = rustix::fs::statvfs(dir)?;
    Ok(volume.f_bavail.saturating_mul(volume.f_frsize))
}

fn no_file(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            "You cannot save in this video's folder. Copy the video to another folder and trim it there.".into()
        }
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => DISK_FULL.into(),
        io::ErrorKind::NotFound => "This video's folder is gone.".into(),
        _ => format!("Could not save the trimmed video. {error}"),
    }
}

impl Job {
    fn cut(&self) -> Cut {
        Cut {
            first: self.first,
            last: self.last,
        }
    }

    fn kept(&self) -> Kept {
        self.cut().kept()
    }

    fn original(&self) -> &Path {
        self.source.target.path()
    }

    /// Whether the original is the file that was opened, unchanged.
    fn standing(&self) -> Result<Standing, String> {
        if self.source.target.verify().is_ok() {
            return Ok(Standing::AsOpened);
        }
        let gone = fs::symlink_metadata(self.original()).is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
        let untouched = self.source.is_untouched();
        if gone && untouched {
            Ok(Standing::Gone)
        } else {
            Err(CHANGED.into())
        }
    }

    /// Runs the writer in `scratch`, and shows how much of `kept` it has written if `shown`.
    fn write(
        &self,
        scratch: &Path,
        args: &[OsString],
        (output, most): (&File, u64),
        (kept, shown): (Kept, bool),
        course: &Course,
    ) -> Result<(), Failure> {
        let limits = trim::writing(kept.length(), self.source.bytes());
        let limits = child::Limits {
            memory: limits.memory,
            cpu_seconds: limits.cpu_seconds,
            output: most,
            wall: self.writer.stalled,
        };
        let report = scratch.join(REPORT);
        let mut progress = Progress::default();
        let shown = shown.then_some(course);
        let advanced = || progress.look(Instant::now(), &report, output, kept.length(), shown);
        let input = (&self.source.file, output);
        let place = child::Place {
            scratch,
            programs: &self.writer.programs,
        };
        let ended = child::run_while_advancing(place, FFMPEG, args, limits, input, &course.stopped, advanced);
        let _ = fs::remove_file(report);
        ended
    }

    fn explain(failure: &Failure, dir: &Path, course: &Course) -> String {
        if course.was_stopped() {
            return STOPPED_IT.into();
        }
        match failure {
            _ if available(dir).is_ok_and(|bytes| bytes < FULL) => DISK_FULL.into(),
            Failure::TooLarge => "The trimmed video grew far larger than the original, so it was not saved.".into(),
            Failure::Start(error) => format!("Could not start the video encoder. {error}"),
            Failure::Timeout => "Saving stopped because it made no progress. Try again.".into(),
            Failure::Exit => "Could not write this video as an MP4.".into(),
            Failure::Wait(error) | Failure::Io(error) => format!("Could not save the trimmed video. {error}"),
        }
    }

    /// The frames before the first key frame, encoded into `scratch` so that a file
    /// has one set of parameters for them and for the original's frames after them. With
    /// them comes that key frame.
    fn head(&self, scratch: &Path, threads: usize, course: &Course) -> Option<(Frame, &'static str)> {
        let (source, cancelled) = (&self.source, &course.stopped);
        let sets = source.info.joins().then(|| source.parameter_sets(cancelled))?.ok()??;
        let near = source.frames_near(self.first.start, HEAD, cancelled).ok()?;
        let (at, key) = near
            .iter()
            .enumerate()
            .find(|(_, frame)| frame.key && frame.start > self.first.start && frame.start <= self.last.start)?;
        let whole = Cut {
            first: self.first,
            last: *near.get(at.checked_sub(1)?)?,
        };
        let sample = Cut {
            first: self.first,
            last: self.first,
        };
        let name = "head.mp4";
        let encoded = |cut: Cut, preset| {
            let head = cut.kept();
            let args = source.info.head_args(cut, preset, threads).ok()?;
            let file = File::options()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(scratch.join(name))
                .ok()?;
            self.write(scratch, &args, (&file, MAX_HEAD_BYTES), (head, false), course)
                .ok()?;
            let written = Source::unnamed(file, source.target.clone(), cancelled).ok()?;
            let one_set = written.parameter_sets(cancelled).ok()?.as_ref() == Some(&sets);
            let frames = written.frames_near(0, HEAD, cancelled).ok()?;
            let chosen: Vec<_> = near
                .iter()
                .filter(|frame| (head.start..head.end).contains(&frame.start))
                .map(|frame| frame.start - head.start)
                .collect();
            let same_times = chosen.len() == frames.len()
                && chosen
                    .iter()
                    .zip(&frames)
                    .all(|(chosen, written)| chosen.abs_diff(written.start) <= ROUNDING);
            (one_set && same_times).then_some(())
        };
        trim::PRESETS
            .into_iter()
            .find(|preset| encoded(sample, preset).is_some())
            .and_then(|preset| encoded(whole, preset))
            .map(|()| (*key, name))
    }

    fn fill(&self, output: &File, dir: &Path, course: &Course) -> Result<Way, String> {
        let failed = |error: io::Error| format!("Could not save the trimmed video. {error}");
        let scratch = tempfile::tempdir().map_err(failed)?;
        let threads = trim::threads(std::thread::available_parallelism().map_or(1, usize::from));
        let info = &self.source.info;
        let most = available(dir).map_err(failed)?;
        if most < FULL {
            return Err(DISK_FULL.into());
        }
        let most = most.min(trim::most_bytes(self.source.bytes()));
        let kept = self.kept();
        let cut = self.cut();
        let (args, way) = if let Some((key, encoded)) = self.head(scratch.path(), threads, course) {
            let list = "list.txt";
            fs::write(
                scratch.path().join(list),
                crowbar_actions::ffmpeg::Info::join_list(cut, key, encoded),
            )
            .map_err(failed)?;
            (info.join_args(cut, list, REPORT), Way::Joined)
        } else {
            (info.encode_args(cut, threads, REPORT)?, Way::Encoded)
        };
        self.write(scratch.path(), &args, (output, most), (kept, true), course)
            .map_err(|failure| Self::explain(&failure, dir, course))?;
        course.written.store(kept.length(), Ordering::Relaxed);
        course.finishing.store(true, Ordering::Relaxed);
        Ok(way)
    }

    /// Reads the new file back. It begins and ends with the chosen frames, both of
    /// which decode, and has every track of sound.
    fn check(&self, written: &Source, way: Way, cancelled: &AtomicBool) -> Result<(), String> {
        let kept = self.kept();
        let last = self.last.start.saturating_sub(kept.start);
        let near = written.frames_near(last, SOUND_TAIL, cancelled)?;
        let begins = written.frames_near(0, ROUNDING, cancelled)?;
        let ends = near.last().is_some_and(|frame| frame.start.abs_diff(last) <= ROUNDING);
        let starts = begins.first().is_some_and(|frame| frame.start == 0 && frame.key);
        let whole = written.info.length().abs_diff(kept.length()) <= SOUND_TAIL;
        let heard = written.info.kept_sound().count() == self.source.info.kept_sound().count();
        let one_set =
            way == Way::Encoded || written.parameter_sets(cancelled)? == self.source.parameter_sets(cancelled)?;
        if !(starts && ends && whole && heard && one_set) {
            return Err(NOT_AS_CHOSEN.into());
        }
        let last = near.last().map_or(last, |frame| frame.start);
        for at in [0, last] {
            written.decodes(at as f64 / 1_000_000., cancelled)?;
        }
        Ok(())
    }

    /// Saves the new file. Whatever goes wrong before it has its name leaves only
    /// the original, and whatever goes wrong after leaves both.
    pub(crate) fn save(&self, course: &Course) -> Result<Saved, String> {
        let (unfinished, way) = self.write_whole(course)?;
        let (named, standing) = self.publish(unfinished, course)?;
        let (path, original) = self.settle(named, standing);
        Ok(Saved { path, original, way })
    }

    /// Moves the original away if it is to be replaced, once the new file has a name.
    pub(super) fn settle(&self, named: Named, standing: Standing) -> (PathBuf, Original) {
        match (standing, &self.replace) {
            (Standing::Gone, _) => (named.path, Original::Gone),
            (Standing::AsOpened, None) => (named.path, Original::Kept),
            (Standing::AsOpened, Some(_)) if !named.is_there() => (named.path, Original::KeptAlone),
            (Standing::AsOpened, Some(trash)) => match self.discard_original(trash) {
                Ok(()) => self.take_its_name(named),
                Err(error) => (named.path, Original::NotMoved(error)),
            },
        }
    }

    fn folder(&self) -> Result<&Path, String> {
        self.original()
            .parent()
            .ok_or_else(|| "This video has no folder.".into())
    }

    /// The original's name with `mark` and `.mp4` for its ending, cut short where a
    /// folder takes no name that long. `room` is for what may still come into it.
    fn named(&self, mark: &str, room: usize) -> OsString {
        let longest = self
            .folder()
            .ok()
            .and_then(|dir| rustix::fs::statvfs(dir).ok())
            .and_then(|volume| usize::try_from(volume.f_namemax).ok())
            .unwrap_or(255);
        let ending = format!("{mark}.mp4");
        let stem = self.original().file_stem().unwrap_or(OsStr::new("Video"));
        let mut name = shortened(stem, longest.saturating_sub(ending.len() + room).max(1));
        name.push(ending);
        name
    }

    /// The new file, whole, checked and on the disk, and without a name.
    pub(super) fn write_whole(&self, course: &Course) -> Result<(Unfinished, Way), String> {
        let dir = self.folder()?;
        let unfinished = Unfinished::in_dir(dir).map_err(|error| no_file(&error))?;
        let way = self.fill(unfinished.file(), dir, course)?;
        let reader = unfinished.reader().map_err(|error| no_file(&error))?;
        Source::unnamed(reader, self.source.target.clone(), &course.stopped)
            .and_then(|written| self.check(&written, way, &course.stopped))
            .map_err(|error| {
                eprintln!("VIEWER trim=refused {error}");
                if course.was_stopped() {
                    STOPPED_IT
                } else {
                    NOT_AS_CHOSEN
                }
                .to_owned()
            })?;
        unfinished.file().sync_all().map_err(|error| no_file(&error))?;
        Ok((unfinished, way))
    }

    pub(super) fn publish(&self, unfinished: Unfinished, course: &Course) -> Result<(Named, Standing), String> {
        let standing = self.standing()?;
        if !course.go_through() {
            return Err(STOPPED_IT.into());
        }
        let mode = self
            .source
            .file
            .metadata()
            .map_or(0o600, |file| file.permissions().mode());
        let named = unfinished
            .publish(&self.named("-trimmed", " (copy 9999)".len()), mode)
            .and_then(|(path, file)| Named::new(path, file))
            .map_err(|error| no_file(&error))?;
        Ok((named, standing))
    }

    pub(super) fn discard_original(&self, trash: &Path) -> Result<(), String> {
        trash::move_file_to_trash_in(&self.source.target, trash).map(drop)
    }

    /// Gives the new file the original's name. What is at its path by then may be
    /// another file, which keeps the name it has.
    pub(super) fn take_its_name(&self, named: Named) -> (PathBuf, Original) {
        if !named.is_there() {
            return (named.path, Original::InTrashAlone);
        }
        let wanted = named.path.with_file_name(self.named("", 0));
        if crowbar_fs::placement::rename_noreplace(&named.path, &wanted).is_err() {
            let original = if named.is_there() {
                Original::NameTaken
            } else {
                Original::InTrashAlone
            };
            return (named.path, original);
        }
        if !named.is_at(&wanted) {
            let _ = crowbar_fs::placement::rename_noreplace(&wanted, &named.path);
            return (named.path, Original::InTrashAlone);
        }
        let _ = crowbar_fs::sync_parent_dir(&wanted);
        (wanted, Original::Replaced)
    }
}

/// `stem` in at most `room` bytes, ending between two letters.
fn shortened(stem: &OsStr, room: usize) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let bytes = stem.as_bytes();
    if bytes.len() <= room {
        return stem.to_owned();
    }
    let is_inside = |at: &usize| bytes.get(*at).is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000);
    let end = (room.saturating_sub(3)..=room)
        .rev()
        .find(|at| !is_inside(at))
        .unwrap_or(room);
    OsString::from_vec(bytes.get(..end).unwrap_or(bytes).to_vec())
}

fn tail(report: &Path) -> io::Result<String> {
    let mut file = File::open(report)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(REPORT_TAIL)))?;
    let mut bytes = Vec::new();
    file.take(REPORT_TAIL).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_goes_on_while_its_report_changes_and_stops_once_it_stands_still() {
        let kept = 60_000_000;
        let wall = Duration::from_secs(30);
        let step = wall * 4 / 5;
        let mut now = Instant::now();
        let mut stall = child::Stall::new(now, wall);
        let mut progress = Progress::default();
        let scratch = tempfile::tempdir().unwrap();
        let report = scratch.path().join(REPORT);
        let output = tempfile::tempfile().unwrap();
        let course = Course::default();
        let mut goes_on = |now: Instant, written: Option<u64>| {
            match written {
                Some(written) => fs::write(&report, format!("out_time_us={written}\n")).unwrap(),
                None => fs::remove_file(&report).unwrap(),
            }
            let advanced = progress.look(now, &report, &output, kept, Some(&course));
            stall.goes_on(now, advanced)
        };
        for written in 1..=8 {
            now += step;
            assert!(goes_on(now, Some(written)));
        }
        now += step;
        assert!(goes_on(now, None), "the report is removed");
        now += step;
        assert!(goes_on(now, Some(9)));
        assert!(goes_on(now + step, Some(9)));
        assert!(!goes_on(now + wall, Some(9)));
        assert_eq!(course.written(), 9);
        assert!(!course.finishing());
    }
}

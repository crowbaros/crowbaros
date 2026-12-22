// SPDX-License-Identifier: MIT
//! Writes what is kept of a video beside the original. The new file has no name
//! until it is whole and checked, and the original is only ever moved, and only
//! after that.

use crate::{
    child::{self, Failure},
    media_worker::Source,
};
use crowbar_actions::ffmpeg::{
    FFMPEG,
    trim::{self, Frame, Kept},
};
use crowbar_fs::{Unfinished, trash};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const REPORT: &str = "progress";
const REPORT_TAIL: u64 = 2048;
/// How far to look for the first key frame after the start of what is kept.
const HEAD: u64 = 4_000_000;
const MAX_HEAD_BYTES: u64 = 1 << 30;
/// A container may round a frame's time to a whole millisecond.
const ROUNDING: u64 = 1_500;
/// How much longer than its picture the sound of a file may be.
const SOUND_TAIL: u64 = 100_000;
const FULL: u64 = 1 << 20;
/// The slowest disk to wait for while an index is moved to the front of a file.
const SLOWEST_DISK: u64 = 10 << 20;
const DISK_FULL: &str = "The disk is full. Free some space and try again.";
const CHANGED: &str = "The video changed, so nothing was saved. Open it again.";

/// How far a save has come, for a window to show.
#[derive(Debug, Default)]
pub(crate) struct Progress {
    written: AtomicU64,
    finishing: AtomicBool,
}

impl Progress {
    /// Microseconds of video written.
    pub(crate) fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    pub(crate) fn finishing(&self) -> bool {
        self.finishing.load(Ordering::Relaxed)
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Saved {
    pub(crate) path: PathBuf,
    pub(crate) original: Original,
    pub(crate) way: Way,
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
    fn kept(&self) -> Kept {
        Kept {
            start: self.first.start,
            end: self.last.end,
        }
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

    /// Runs the writer in `scratch`, telling `progress` how much of `kept` it has written.
    fn write(
        &self,
        scratch: &Path,
        args: &[OsString],
        (output, most): (&File, u64),
        (kept, progress): (Kept, Option<&Progress>),
        cancelled: &AtomicBool,
    ) -> Result<(), Failure> {
        let limits = trim::writing(kept.length());
        let limits = child::Limits {
            memory: limits.memory,
            cpu_seconds: limits.cpu_seconds,
            output: most,
            wall: self.writer.stalled,
        };
        let report = scratch.join(REPORT);
        let mut before = None;
        let mut finishing = None::<Instant>;
        let advanced = || {
            let written = tail(&report).ok().as_deref().and_then(trim::written);
            if let (Some(progress), Some(written)) = (progress, written) {
                progress.written.store(written.min(kept.length()), Ordering::Relaxed);
            }
            if written.is_some_and(|written| written.saturating_add(1_000_000) >= kept.length()) {
                let since = *finishing.get_or_insert_with(Instant::now);
                if let Some(progress) = progress {
                    progress
                        .finishing
                        .store(since.elapsed() > Duration::from_secs(1), Ordering::Relaxed);
                }
                let bytes = output.metadata().map_or(0, |file| file.len());
                if since.elapsed() < Duration::from_secs(bytes / SLOWEST_DISK) {
                    return true;
                }
            }
            let advanced = written != before;
            before = written;
            advanced
        };
        let input = (&self.source.file, output);
        let place = child::Place {
            scratch,
            programs: &self.writer.programs,
        };
        let ended = child::run_while_advancing(place, FFMPEG, args, limits, input, cancelled, advanced);
        let _ = fs::remove_file(report);
        ended
    }

    fn explain(&self, failure: &Failure, dir: &Path, cancelled: &AtomicBool) -> String {
        if cancelled.load(Ordering::Acquire) {
            return "Saving stopped.".into();
        }
        match failure {
            _ if available(dir).is_ok_and(|bytes| bytes < FULL) => DISK_FULL.into(),
            Failure::TooLarge => DISK_FULL.into(),
            Failure::Start(error) => format!("Could not start the video encoder. {error}"),
            Failure::Timeout => "Saving stopped because it made no progress. Try again.".into(),
            Failure::Exit => "Could not write this video as an MP4.".into(),
            Failure::Wait(error) | Failure::Io(error) => format!("Could not save the trimmed video. {error}"),
        }
    }

    /// The frames before the first key frame, encoded into `scratch` so that a file
    /// has one set of parameters for them and for the original's frames after them.
    fn head(&self, scratch: &Path, threads: usize, cancelled: &AtomicBool) -> Option<(Kept, &'static str)> {
        let source = &self.source;
        let sets = source.info.joins().then(|| source.parameter_sets(cancelled))?.ok()??;
        let near = source.frames_near(self.first.start, HEAD, cancelled).ok()?;
        let key = near
            .iter()
            .find(|frame| frame.key && frame.start > self.first.start && frame.start <= self.last.start)?;
        let whole = Kept {
            start: self.first.start,
            end: key.start,
        };
        let sample = Kept {
            end: self.first.end,
            ..whole
        };
        let name = "head.mp4";
        let encoded = |head: Kept, preset| {
            let args = source.info.head_args(head, preset, threads).ok()?;
            let file = File::options()
                .create(true)
                .truncate(true)
                .read(true)
                .write(true)
                .open(scratch.join(name))
                .ok()?;
            self.write(scratch, &args, (&file, MAX_HEAD_BYTES), (head, None), cancelled)
                .ok()?;
            let written = Source::unnamed(file, source.target.clone(), cancelled).ok()?;
            (written.parameter_sets(cancelled).ok()?.as_ref() == Some(&sets)).then_some(())
        };
        trim::PRESETS
            .into_iter()
            .find(|preset| encoded(sample, preset).is_some())
            .and_then(|preset| encoded(whole, preset))
            .map(|()| (whole, name))
    }

    fn fill(&self, output: &File, dir: &Path, progress: &Progress, cancelled: &AtomicBool) -> Result<Way, String> {
        let failed = |error: io::Error| format!("Could not save the trimmed video. {error}");
        let scratch = tempfile::tempdir().map_err(failed)?;
        let threads = trim::threads(std::thread::available_parallelism().map_or(1, usize::from));
        let info = &self.source.info;
        let most = available(dir).map_err(failed)?;
        if most < FULL {
            return Err(DISK_FULL.into());
        }
        let kept = self.kept();
        let (args, way) = if let Some((head, encoded)) = self.head(scratch.path(), threads, cancelled) {
            let list = "list.txt";
            fs::write(
                scratch.path().join(list),
                crowbar_actions::ffmpeg::Info::join_list(kept, head, encoded),
            )
            .map_err(failed)?;
            (info.join_args(kept, list, REPORT), Way::Joined)
        } else {
            (info.encode_args(kept, threads, REPORT)?, Way::Encoded)
        };
        self.write(scratch.path(), &args, (output, most), (kept, Some(progress)), cancelled)
            .map_err(|failure| self.explain(&failure, dir, cancelled))?;
        progress.written.store(kept.length(), Ordering::Relaxed);
        progress.finishing.store(true, Ordering::Relaxed);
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
        let heard = written.info.audio_tracks().count() == self.source.info.audio_tracks().count();
        let one_set =
            way == Way::Encoded || written.parameter_sets(cancelled)? == self.source.parameter_sets(cancelled)?;
        if !(starts && ends && whole && heard && one_set) {
            return Err("The trimmed video did not come out as chosen, so it was not saved.".into());
        }
        let deadline = || Instant::now() + Duration::from_secs(12);
        for at in [0., last as f64 / 1_000_000.] {
            written.still(at, 64, deadline(), cancelled)?;
        }
        Ok(())
    }

    /// Saves the new file. Whatever goes wrong before it has its name leaves only
    /// the original, and whatever goes wrong after leaves both.
    pub(crate) fn save(&self, progress: &Progress, cancelled: &AtomicBool) -> Result<Saved, String> {
        let (unfinished, way) = self.write_whole(progress, cancelled)?;
        let (path, standing) = self.publish(unfinished, cancelled)?;
        let (path, original) = match (standing, &self.replace) {
            (Standing::Gone, _) => (path, Original::Gone),
            (Standing::AsOpened, None) => (path, Original::Kept),
            (Standing::AsOpened, Some(trash)) => match self.discard_original(trash) {
                Ok(()) => self.take_its_name(path),
                Err(error) => (path, Original::NotMoved(error)),
            },
        };
        Ok(Saved { path, original, way })
    }

    fn folder(&self) -> Result<&Path, String> {
        self.original()
            .parent()
            .ok_or_else(|| "This video has no folder.".into())
    }

    fn named(&self, mark: &str) -> OsString {
        let mut name = self.original().file_stem().unwrap_or(OsStr::new("Video")).to_owned();
        name.push(mark);
        name.push(".mp4");
        name
    }

    /// The new file, whole, checked and on the disk, and without a name.
    pub(super) fn write_whole(&self, progress: &Progress, cancelled: &AtomicBool) -> Result<(Unfinished, Way), String> {
        let dir = self.folder()?;
        let unfinished = Unfinished::in_dir(dir).map_err(|error| no_file(&error))?;
        let way = self.fill(unfinished.file(), dir, progress, cancelled)?;
        let reader = unfinished.reader().map_err(|error| no_file(&error))?;
        let written = Source::unnamed(reader, self.source.target.clone(), cancelled)?;
        self.check(&written, way, cancelled)?;
        unfinished.file().sync_all().map_err(|error| no_file(&error))?;
        Ok((unfinished, way))
    }

    pub(super) fn publish(
        &self,
        unfinished: Unfinished,
        cancelled: &AtomicBool,
    ) -> Result<(PathBuf, Standing), String> {
        let standing = self.standing()?;
        if cancelled.load(Ordering::Acquire) {
            return Err("Saving stopped.".into());
        }
        let mode = self
            .source
            .file
            .metadata()
            .map_or(0o600, |file| file.permissions().mode());
        let path = unfinished
            .publish(&self.named("-trimmed"), mode)
            .map_err(|error| no_file(&error))?;
        Ok((path, standing))
    }

    pub(super) fn discard_original(&self, trash: &Path) -> Result<(), String> {
        trash::move_file_to_trash_in(&self.source.target, trash).map(drop)
    }

    fn take_its_name(&self, path: PathBuf) -> (PathBuf, Original) {
        let wanted = path.with_file_name(self.named(""));
        match crowbar_fs::placement::rename_noreplace(&path, &wanted) {
            Ok(()) => {
                let _ = crowbar_fs::sync_parent_dir(&wanted);
                (wanted, Original::Replaced)
            }
            Err(_) => (path, Original::NameTaken),
        }
    }
}

fn tail(report: &Path) -> io::Result<String> {
    let mut file = File::open(report)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(REPORT_TAIL)))?;
    let mut bytes = Vec::new();
    file.take(REPORT_TAIL).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

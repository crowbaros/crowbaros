// SPDX-License-Identifier: MIT
//! A change to this machine's software that outlives the window or the call
//! that began it.
//!
//! The change runs in a process of its own ([`start`]), one at a time on the
//! whole machine for this person, and what it does is a small file any program
//! of theirs reads ([`Jobs::read`]) or follows ([`JobWatcher`]):
//! `~/.local/state/crowbaros/software/update.json` for an update, with its
//! raw output beside it. What the person has put away is in a file of its own,
//! `seen.json`, which no job writes. The process holds the folder's `lock` for
//! as long as it lives. The kernel lets that go with the process, so a file
//! with no result whose lock is free is a job that was cut short.

mod seen;
mod start;
#[cfg(test)]
mod tests;
mod watch;
mod writer;

pub use start::{JOB_ENV, Started, Tether, Tie, start};
pub use watch::JobWatcher;
pub(crate) use writer::now;
pub use writer::{Held, NewJob, Writer};

use crate::error::ActionError;
use crate::pending_package::PendingPackage;
use crowbar_fs::ReadError;
use crowbar_ipc::root_helper::{OutputStream, RestartReason};
use rustix::fs::OFlags;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use seen::Seen;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const FOLDER: &str = "software";
const LOCK: &str = "lock";
const LONGEST_ID: u64 = 64;
const LONGEST_FILE: u64 = 8 * 1024 * 1024;
const LOCK_PATIENCE: Duration = Duration::from_secs(1);
const CANCEL_PATIENCE: Duration = Duration::from_secs(5);

/// Which of the two files a job writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// An update of everything.
    Update,
    /// One app or package installed, updated, or removed. It has a file of
    /// its own, so that it does not take the place of the update's result.
    App,
}

impl JobKind {
    const fn file(self) -> &'static str {
        match self {
            Self::Update => "update.json",
            Self::App => "app.json",
        }
    }

    const fn log(self) -> &'static str {
        match self {
            Self::Update => "update.log",
            Self::App => "app.log",
        }
    }
}

/// What a job was asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum JobRequest {
    UpdateEverything {
        without_snapshot: bool,
    },
    Install {
        name: String,
        revision: String,
        /// The release that the person was shown, for a recipe of their own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release: Option<String>,
    },
    Update {
        name: String,
    },
    Remove {
        name: String,
        trash: bool,
    },
    /// Adds a website as the person was shown it, and asks its site for
    /// nothing.
    AddWebsite {
        address: String,
        name: String,
        /// Its icon as a PNG, which a job's file leaves out. Without one the
        /// app has the symbol for websites.
        icon: Option<Vec<u8>>,
    },
    InstallPackages {
        packages: Vec<String>,
    },
    RemovePackages {
        packages: Vec<String>,
    },
}

/// One part of a job, in plain words each program gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepName {
    Look,
    Ask,
    Snapshot,
    Download,
    Install,
    SetUp,
    Remove,
    System,
    Apps,
    CleanUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Waiting,
    Running,
    Done,
    Failed,
    /// There was nothing to do in it.
    Skipped,
}

/// Where one part of a job is. Two can run at once: a download goes on for an
/// app while the system is updated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub step: StepName,
    pub state: StepState,
    /// When it began, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// The app or package under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
}

/// A job as its file holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job<R> {
    /// When it began, in Unix time, and its process:
    /// `1766700000.123456789-4242`. No two jobs have the same.
    pub id: String,
    /// The boot it began in, so that a result is told from one before a
    /// restart.
    pub boot: String,
    pub started_at: u64,
    /// The thread that began it, by the control group of its process. `None`
    /// for the person, or when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    pub request: JobRequest,
    pub title: String,
    /// Its parts, in the order they are shown.
    pub steps: Vec<Step>,
    /// Whether it changed nothing yet, so that it can still be called off.
    pub can_stop: bool,
    #[serde(default = "Option::default", skip_serializing_if = "Option::is_none")]
    pub result: Option<R>,
    /// Whether the person has been shown its result and moved on. Only
    /// [`Jobs::read`] knows it, and what writes a job leaves it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateNotes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppNotes>,
}

/// What only a job for one vendor app knows of itself, once it is about to ask.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppNotes {
    /// The Void packages that the first act behind its ask installs or removes.
    pub packages: Vec<String>,
    /// Those of them that were noted for the app before the ask.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noted: Vec<String>,
}

/// What only an update knows of itself while it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNotes {
    /// The label of its snapshot, as soon as that is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// The updates before it that made a snapshot, newest first.
    pub before: Vec<PastUpdate>,
    /// Why a restart was still on offer when it began. From its turn before a
    /// clean-up on, also why it needs one itself, so that one cut short after
    /// that offers it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restart: Vec<RestartReason>,
}

/// An earlier update, for the snapshot that goes back to before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastUpdate {
    pub snapshot: String,
    pub at: u64,
    /// How many apps and packages it updated, or `None` when it was cut short
    /// or failed, so that nobody knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<usize>,
}

/// How a job for one app or package ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppResult {
    pub finished_at: u64,
    pub outcome: AppOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ActionError>,
    /// The step an install leaves to the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextStep>,
}

/// The step left to the person once an app is installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NextStep {
    /// What its button says, such as `Sign in`.
    pub label: String,
    /// One line that says what is left and why.
    pub says: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppOutcome {
    Done,
    Refused,
    Failed,
}

/// What carrying out a change reports as it goes.
#[derive(Clone, Copy, Debug)]
pub enum Progress<'a> {
    /// Raw output.
    Text(OutputStream, &'a str),
    /// The part that begins now.
    Step(StepName),
    /// How much of a download is here.
    Bytes { done: u64, total: Option<u64> },
    /// The Void packages that the first act behind the next ask installs or
    /// removes, and those of them that are noted for the app already.
    Packages {
        packages: &'a [String],
        noted: &'a [String],
    },
    /// What that act changes when it installs Void packages.
    Plan(&'a [PendingPackage]),
    /// An app is at its latest release. `updated_to` is that release when this
    /// update put it in place.
    UpToDate { app: &'a str, updated_to: Option<&'a str> },
}

/// Where a change reports its [`Progress`], from any thread.
pub type OnProgress<'a> = &'a (dyn Fn(Progress<'_>) + Sync);

/// A place for [`Progress`] that hands its raw output alone to `on_output`.
pub fn text_alone(on_output: impl FnMut(OutputStream, &str) + Send) -> impl Fn(Progress<'_>) + Sync {
    let on_output = Mutex::new(on_output);
    move |progress| {
        if let Progress::Text(stream, text) = progress {
            on_output.lock().unwrap_or_else(PoisonError::into_inner)(stream, text);
        }
    }
}

/// Where a job is, from its file and whether its process still lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// There was none yet.
    None,
    Looking,
    /// It waits for the person's yes.
    Asking,
    Running,
    Finished,
    /// It ended before it changed anything, called off or cut short.
    Cancelled,
    /// It was cut short after it had begun to change things.
    Interrupted,
}

impl JobState {
    pub const fn is_under_way(self) -> bool {
        matches!(self, Self::Looking | Self::Asking | Self::Running)
    }
}

impl<R> Job<R> {
    fn state(&self, lives: bool) -> JobState {
        if self.result.is_some() {
            return JobState::Finished;
        }
        match (lives, self.can_stop) {
            (false, true) => JobState::Cancelled,
            (false, false) => JobState::Interrupted,
            (true, true) if self.is_running(StepName::Ask) => JobState::Asking,
            (true, true) => JobState::Looking,
            (true, false) => JobState::Running,
        }
    }

    pub fn step(&self, name: StepName) -> Option<&Step> {
        self.steps.iter().find(|step| step.step == name)
    }

    fn is_running(&self, name: StepName) -> bool {
        self.step(name).is_some_and(|step| step.state == StepState::Running)
    }

    /// Whether the machine has restarted since it began.
    pub fn is_of_an_earlier_boot(&self) -> bool {
        this_boot().is_some_and(|boot| boot != self.boot)
    }

    fn pid(&self) -> Option<Pid> {
        Pid::from_raw(self.id.rsplit_once('-')?.1.parse().ok()?)
    }
}

fn this_boot() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|id| id.trim().to_string())
}

fn cannot_use(path: &Path, why: &dyn std::fmt::Display) -> ActionError {
    ActionError::io(format!("Cannot use {}: {why}", path.display()))
}

fn in_the_way(path: &Path) -> ActionError {
    ActionError::io(format!(
        "{} is in the way: it is not a regular file. Move it elsewhere, then try again.",
        path.display()
    ))
}

fn open_lock(path: &Path, make: bool) -> Result<Option<File>, ActionError> {
    let is_odd = |found: io::Result<fs::Metadata>| found.is_ok_and(|found| !found.is_file());
    if is_odd(fs::symlink_metadata(path)) {
        return Err(in_the_way(path));
    }
    let opened = OpenOptions::new()
        .read(true)
        .write(make)
        .create(make)
        .truncate(false)
        .mode(0o600)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path);
    match opened {
        Ok(lock) if is_odd(lock.metadata()) => Err(in_the_way(path)),
        Ok(lock) => Ok(Some(lock)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !make => Ok(None),
        Err(e) => Err(cannot_use(path, &e)),
    }
}

pub(crate) fn lock_in(folder: &Path, name: &str) -> Result<File, ActionError> {
    crowbar_fs::ensure_dir(folder, 0o700).map_err(|e| cannot_use(folder, &e))?;
    let path = folder.join(name);
    open_lock(&path, true)?.ok_or_else(|| cannot_use(&path, &"it went away"))
}

pub(crate) fn kept<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, ActionError> {
    match crowbar_fs::read_regular_bounded(path, LONGEST_FILE) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(ReadError::NotFound(_) | ReadError::NotRegularFile | ReadError::TooLarge { .. }) => Ok(None),
        Err(e) => Err(cannot_use(path, &e)),
    }
}

pub(crate) fn keep(path: &Path, value: &impl Serialize) -> Result<(), ActionError> {
    let bytes = serde_json::to_vec(value).map_err(|e| ActionError::internal(e.to_string()))?;
    crowbar_fs::write_private_atomic(path, &bytes).map_err(|e| cannot_write(path, &e))
}

fn cannot_write(path: &Path, why: &io::Error) -> ActionError {
    if path.is_dir() {
        in_the_way(path)
    } else {
        cannot_use(path, why)
    }
}

/// The folder jobs keep their files in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jobs {
    folder: PathBuf,
}

impl Jobs {
    /// Those of the person this process runs for, by its `HOME`, or an error
    /// where a sandbox hides them.
    pub fn for_user() -> Result<Self, ActionError> {
        let own = Self::of(&crate::settings_store::home_dir()?);
        crate::settings_store::visible(own.folder).map(Self::at)
    }

    /// Those of the person whose home is `home`: `.local/state/crowbaros/software`
    /// in it, whatever `XDG_STATE_HOME` says. Programs with different
    /// environments share this lock and these files.
    pub fn of(home: &Path) -> Self {
        Self::at(crowbar_fs::person_state_dir(home).join(FOLDER))
    }

    /// The jobs whose files are in `folder`.
    pub fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// Where their files are.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Whether the disk they are on is full, so that how a job ended may not
    /// have been written.
    pub fn have_no_room(&self) -> bool {
        rustix::fs::statvfs(&self.folder).is_ok_and(|disk| disk.f_bavail.saturating_mul(disk.f_frsize) < 1 << 20)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// The current or last job of `kind` and where it is, or `None` when there
    /// is none. One written in a form this version does not read counts as
    /// none.
    pub fn read<R: DeserializeOwned>(&self, kind: JobKind) -> Result<Option<(Job<R>, JobState)>, ActionError> {
        let mut read = self.as_written(kind)?;
        if let Some((job, state)) = &mut read {
            job.seen = !state.is_under_way() && Seen::read(&self.folder).last(kind).as_ref() == Some(&job.id);
        }
        Ok(read)
    }

    fn as_written<R: DeserializeOwned>(&self, kind: JobKind) -> Result<Option<(Job<R>, JobState)>, ActionError> {
        while let Some(job) = self.parsed::<R>(kind)? {
            if job.result.is_some() || self.lives(&job.id)? {
                let state = job.state(true);
                return Ok(Some((job, state)));
            }
            if let Some(last) = self.parsed::<R>(kind)?.filter(|last| last.id == job.id) {
                let state = last.state(false);
                return Ok(Some((last, state)));
            }
        }
        Ok(None)
    }

    fn parsed<R: DeserializeOwned>(&self, kind: JobKind) -> Result<Option<Job<R>>, ActionError> {
        kept(&self.path(kind.file()))
    }

    fn lives(&self, id: &str) -> Result<bool, ActionError> {
        Ok(open_lock(&self.path(LOCK), false)?
            .is_some_and(|lock| lock.try_lock_shared().is_err() && holder(lock).is_some_and(|holder| holder == id)))
    }

    /// The raw output of the current or last job of `kind`.
    pub fn log(&self, kind: JobKind) -> String {
        crowbar_fs::read_regular_prefix(&self.path(kind.log()), LONGEST_FILE)
            .map_or_else(|_| String::new(), |bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Takes the one place a job runs in, or says which job has it.
    pub fn hold(&self) -> Result<Held, ActionError> {
        self.hold_for(LOCK_PATIENCE)
    }

    fn hold_for(&self, patience: Duration) -> Result<Held, ActionError> {
        let lock = lock_in(&self.folder, LOCK)?;
        let give_up_at = Instant::now() + patience;
        while lock.try_lock().is_err() {
            if Instant::now() >= give_up_at {
                return Err(ActionError::conflict(self.what_runs(lock)));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        lock.set_len(0).map_err(|e| cannot_use(&self.path(LOCK), &e))?;
        Ok(Held::new(self.clone(), lock))
    }

    fn what_runs(&self, lock: File) -> String {
        match holder(lock).and_then(|id| self.find(&id)) {
            Some((JobKind::Update, _)) => "Another update is running. Follow it with crowbar software progress.".into(),
            Some((JobKind::App, job)) => {
                let what = match job.request {
                    JobRequest::Remove { .. } | JobRequest::RemovePackages { .. } => "removed",
                    JobRequest::Update { .. } | JobRequest::UpdateEverything { .. } => "updated",
                    _ => "installed",
                };
                format!("{} is being {what}. Try again when it is done.", job.title)
            }
            None => "Other software is being changed. Try again when it is done.".into(),
        }
    }

    fn find(&self, id: &str) -> Option<(JobKind, Job<serde_json::Value>)> {
        [JobKind::Update, JobKind::App]
            .into_iter()
            .find_map(|kind| Some((kind, self.parsed(kind).ok()?.filter(|job: &Job<_>| job.id == id)?)))
    }

    /// Notes that the person has been shown how the job `id` ended and moved
    /// on, whatever else runs. One still under way is left as it is.
    pub fn seen(&self, id: &str) -> Result<(), ActionError> {
        Seen::change(&self.folder, |seen| {
            for kind in [JobKind::Update, JobKind::App] {
                let last = self.as_written::<serde_json::Value>(kind)?;
                if last.is_some_and(|(job, state)| job.id == id && !state.is_under_way()) {
                    *seen.last(kind) = Some(id.to_owned());
                }
            }
            Ok(())
        })
    }

    pub(crate) fn amend<R: Serialize + DeserializeOwned>(
        &self,
        kind: JobKind,
        id: &str,
        amend: impl FnOnce(&mut Job<R>),
    ) -> Result<(), ActionError> {
        let held = self.hold()?;
        match self.parsed::<R>(kind)?.filter(|job| job.id == id) {
            Some(mut job) => {
                amend(&mut job);
                job.seen = false;
                held.write(kind, &job)
            }
            None => Ok(()),
        }
    }

    /// Calls off the job `id` while it has changed nothing, and with it its
    /// ask. Refused once the job noted the person's yes, even when that came in
    /// the same moment. A yes it had no time to note is not told from none.
    pub fn cancel(&self, id: &str) -> Result<(), ActionError> {
        let too_late = || ActionError::conflict("It cannot be stopped any more.");
        let find = || self.find(id).map(|(_, job)| job);
        let pid = find().and_then(|job| job.pid()).ok_or_else(too_late)?;
        let process = pidfd_open(pid, PidfdFlags::empty()).map_err(|_| too_late())?;
        if !self.lives(id)? || !find().is_some_and(|job| job.can_stop && job.result.is_none()) {
            return Err(too_late());
        }
        pidfd_send_signal(&process, Signal::TERM).map_err(|e| ActionError::io(format!("Cannot stop it: {e}")))?;
        self.was_called_off(id)
    }

    fn was_called_off(&self, id: &str) -> Result<(), ActionError> {
        let _held = self.hold_for(CANCEL_PATIENCE)?;
        let Some((_, job)) = self.find(id) else {
            return Ok(());
        };
        match job.state(false) {
            JobState::Finished => Err(ActionError::conflict("It was over before it could be stopped.")),
            JobState::Interrupted => {
                let snapshot = job.update.and_then(|notes| notes.snapshot);
                Err(had_begun(snapshot.as_deref()))
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn had_begun(snapshot: Option<&str>) -> ActionError {
    ActionError::conflict(format!(
        "It had already begun. The step under way is still finished, and nothing after it.{}",
        snapshot.map_or_default(|label| format!(" Its snapshot is {label}."))
    ))
}

fn holder(mut lock: File) -> Option<String> {
    let mut id = String::new();
    lock.rewind().ok()?;
    lock.take(LONGEST_ID).read_to_string(&mut id).ok()?;
    Some(id)
}

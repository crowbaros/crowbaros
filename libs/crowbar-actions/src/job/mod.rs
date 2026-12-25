// SPDX-License-Identifier: MIT
//! A change to this machine's software that outlives the window or the call
//! that began it.
//!
//! The change runs in a process of its own ([`start`]), one at a time on the
//! whole machine for this person, and what it does is a small file any program
//! of theirs reads ([`Jobs::read`]) or follows ([`JobWatcher`]):
//! `$XDG_STATE_HOME/crowbaros/software/update.json` for an update, with its
//! raw output beside it. The process holds the folder's `lock` for as long as
//! it lives. The kernel lets that go with the process, so a file with no
//! result whose lock is free is a job that was cut short.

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
use crowbar_ipc::root_helper::OutputStream;
use rustix::process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FOLDER: &str = "software";
const LOCK: &str = "lock";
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
    },
    Update {
        name: String,
    },
    Remove {
        name: String,
        trash: bool,
    },
    AddWebsite {
        address: String,
        name: Option<String>,
        icon: Option<PathBuf>,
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
    /// When it began, in Unix seconds, and its process: `1766700000-4242`.
    pub id: String,
    /// The boot it began in, so that a result is told from one before a
    /// restart.
    pub boot: String,
    pub started_at: u64,
    /// The thread that began it.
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
    /// Whether the person has been shown its result and moved on.
    pub seen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdateNotes>,
}

/// What only an update knows of itself while it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateNotes {
    /// The label of its snapshot, as soon as that is made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// The updates before it that made a snapshot, newest first.
    pub before: Vec<PastUpdate>,
}

/// An earlier update, for the snapshot that goes back to before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastUpdate {
    pub snapshot: String,
    pub at: u64,
    /// How many apps and packages it updated, or `None` when it was cut short.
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
}

/// Where a change reports its [`Progress`], from any thread.
pub type OnProgress<'a> = &'a (dyn Fn(Progress<'_>) + Sync);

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

fn cannot_read(e: &io::Error) -> ActionError {
    ActionError::io(format!("Cannot read what is being installed: {e}"))
}

/// The folder jobs keep their files in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jobs {
    folder: PathBuf,
}

impl Jobs {
    /// The person's own.
    pub fn for_user() -> Result<Self, ActionError> {
        let state = crowbar_fs::config::crowbar_state_dir().map_err(|e| ActionError::unavailable(e.to_string()))?;
        Ok(Self::at(crate::settings_store::visible(state.join(FOLDER))?))
    }

    /// The jobs whose files are in `folder`.
    pub fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// Where their files are.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// The current or last job of `kind` and where it is, or `None` when there
    /// is none. One written in a form this version does not read counts as
    /// none.
    pub fn read<R: DeserializeOwned>(&self, kind: JobKind) -> Result<Option<(Job<R>, JobState)>, ActionError> {
        let Some(job) = self.parsed::<R>(kind)? else {
            return Ok(None);
        };
        if job.result.is_some() {
            return Ok(Some((job, JobState::Finished)));
        }
        if self.lives(&job.id)? {
            let state = job.state(true);
            return Ok(Some((job, state)));
        }
        Ok(self.parsed::<R>(kind)?.map(|job| {
            let state = job.state(false);
            (job, state)
        }))
    }

    fn parsed<R: DeserializeOwned>(&self, kind: JobKind) -> Result<Option<Job<R>>, ActionError> {
        match fs::read(self.path(kind.file())) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(cannot_read(&e)),
        }
    }

    fn lives(&self, id: &str) -> Result<bool, ActionError> {
        match File::open(self.path(LOCK)) {
            Ok(lock) if lock.try_lock_shared().is_ok() => Ok(false),
            Ok(lock) => io::read_to_string(lock)
                .map(|holder| holder == id)
                .map_err(|e| cannot_read(&e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(cannot_read(&e)),
        }
    }

    /// The raw output of the current or last job of `kind`.
    pub fn log(&self, kind: JobKind) -> String {
        fs::read(self.path(kind.log()))
            .map_or_else(|_| String::new(), |bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Takes the one place a job runs in, or says which job has it.
    pub fn hold(&self) -> Result<Held, ActionError> {
        self.hold_for(LOCK_PATIENCE)
    }

    fn hold_for(&self, patience: Duration) -> Result<Held, ActionError> {
        let cannot = |e: io::Error| ActionError::io(format!("Cannot use {}: {e}", self.folder.display()));
        crowbar_fs::ensure_dir(&self.folder, 0o700).map_err(cannot)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path(LOCK))
            .map_err(cannot)?;
        let give_up_at = Instant::now() + patience;
        while lock.try_lock().is_err() {
            if Instant::now() >= give_up_at {
                return Err(ActionError::conflict(self.what_runs()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        lock.set_len(0).map_err(cannot)?;
        Ok(Held::new(self.clone(), lock))
    }

    fn what_runs(&self) -> String {
        let unfinished = |kind| {
            self.parsed::<serde_json::Value>(kind)
                .ok()
                .flatten()
                .filter(|job| job.result.is_none())
        };
        if unfinished(JobKind::Update).is_some() {
            return "Another update is running. Follow it with crowbar software progress.".into();
        }
        match unfinished(JobKind::App) {
            Some(job) => {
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

    /// Notes that the person has been shown the result of the job `id`.
    pub fn seen(&self, id: &str) -> Result<(), ActionError> {
        for kind in [JobKind::Update, JobKind::App] {
            self.amend(kind, id, |job: &mut Job<serde_json::Value>| job.seen = true)?;
        }
        Ok(())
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
                held.write(kind, &job)
            }
            None => Ok(()),
        }
    }

    /// Calls off the job `id` while it has changed nothing, and with it its
    /// ask. Refused once the person said yes.
    pub fn cancel(&self, id: &str) -> Result<(), ActionError> {
        let too_late = || ActionError::conflict("It cannot be stopped any more.");
        let find = || {
            [JobKind::Update, JobKind::App]
                .into_iter()
                .find_map(|kind| self.parsed::<serde_json::Value>(kind).ok()?.filter(|job| job.id == id))
        };
        let pid = find().and_then(|job| job.pid()).ok_or_else(too_late)?;
        let process = pidfd_open(pid, PidfdFlags::empty()).map_err(|_| too_late())?;
        if !self.lives(id)? || !find().is_some_and(|job| job.can_stop && job.result.is_none()) {
            return Err(too_late());
        }
        pidfd_send_signal(&process, Signal::TERM).map_err(|e| ActionError::io(format!("Cannot stop it: {e}")))?;
        self.hold_for(CANCEL_PATIENCE).map(drop)
    }
}

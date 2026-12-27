// SPDX-License-Identifier: MIT
//! Bringing the whole machine up to date: `software check`, `software
//! update-everything`, and `software progress`.
//!
//! An update looks at Void's packages and the vendors' releases, asks once,
//! and has the root helper take a snapshot, update Void's packages and install
//! what the apps need. The apps' own files go in place here, as the person.
//! Then the root helper removes what the update left behind, but for the
//! packages this side finds an app to use. It runs as a [`job`](crate::job), so
//! any program can follow it and closing the one that began it changes nothing.

mod ready;
mod run;
#[cfg(test)]
mod tests;
mod watch;

pub use ready::{ReadyUpdates, uptime};
pub use watch::{InstalledWatcher, UpdatesWatcher};

use super::PendingPackage;
use crate::error::{ActionError, ErrorKind};
use crate::job::{
    self, Job, JobKind, JobState, JobWatcher, Jobs, PastUpdate, Started, StepName, StepState, Tether, Tie, now,
};
use crate::root_helper;
use crate::snapshots::{self, SnapshotInventory, update_snapshot_time};
use crate::vendor_apps::catalog::Machine;
use crate::vendor_apps::{VendorAppCheckItem, VendorAppCheckStatus, VendorAppUpdateItem, VendorAppsPort};
pub use crowbar_ipc::root_helper::{CleanedUp, RestartReason};
use crowbar_ipc::root_helper::{OutputStream, UPDATE_SNAPSHOTS_KEPT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// The longest `software progress` waits, in seconds: less than Lever gives an
/// action.
pub const MAX_PROGRESS_WAIT: u64 = 150;
pub(crate) const HELD_BY_A_SNAPSHOT: &str = "Files a snapshot still holds free their space once that snapshot goes.";
const ANSWER_WITHIN: Duration = Duration::from_secs(150);
const LIST_AGAIN_FOR: Duration = Duration::from_secs(5);

/// Empty arguments object for `software check`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareCheckArgs {}

/// Arguments for `software update-everything`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareUpdateEverythingArgs {
    #[serde(default)]
    pub without_snapshot: bool,
    #[serde(default)]
    pub background: bool,
}

/// Arguments for `software progress`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareProgressArgs {
    #[serde(default)]
    pub wait: u64,
}

/// Where a look at updates did not reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSource {
    Void,
    Vendors,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateProblem {
    pub source: UpdateSource,
    pub message: String,
}

/// What `software check` found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatesFound {
    /// When the look began, in Unix seconds.
    pub checked_at: u64,
    /// The packages an update changes, or `None` when Void was not reached.
    pub packages: Option<Vec<PendingPackage>>,
    /// Every installed vendor app and what its vendor has.
    pub apps: Vec<VendorAppCheckItem>,
    pub problems: Vec<UpdateProblem>,
}

impl UpdatesFound {
    /// Why the look says too little to rest on: Void did not answer, or no
    /// vendor that was asked did.
    pub fn out_of_reach(&self) -> Option<String> {
        if let Some(problem) = self.problems.first() {
            return Some(problem.message.clone());
        }
        let unreachable = |app: &&VendorAppCheckItem| app.status == VendorAppCheckStatus::Unreachable;
        let missed = self.apps.iter().find(unreachable)?;
        (!reached_a_vendor(&self.apps)).then(|| missed.message.clone().unwrap_or_default())
    }
}

/// Where an update is and how it went, which `software update-everything`
/// and `software progress` answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateReport {
    pub state: JobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<Job<UpdateResult>>,
}

/// How an update ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOutcome {
    /// It ran to its end, though a part of it may have failed.
    Updated,
    NothingToDo,
    /// The person said no.
    Refused,
    /// No snapshot could be made, so nothing was changed.
    NoSnapshot,
    Failed,
}

/// Why no snapshot could be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoSnapshotReason {
    /// The system goes back to a snapshot at its next restart.
    RestorePending,
    LimitReached,
    /// This system keeps no snapshots.
    Unsupported,
    DiskAlmostFull,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoSnapshot {
    pub reason: NoSnapshotReason,
    /// The reason as the person reads it.
    pub message: String,
    /// The bytes that are free, and those an update needs, when the disk is
    /// almost full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needed: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdatedKind {
    App,
    Package,
}

/// An app or a package at its new version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Updated {
    pub kind: UpdatedKind,
    pub name: String,
    /// How an app is named to people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailedKind {
    App,
    /// An app that no update takes until the person installs it again or gives
    /// it a recipe that can be used.
    Held,
    /// Void's packages as a whole.
    System,
    /// Void's packages, whose updates could not be looked up.
    UncheckedVoid,
    /// The vendor apps, none of which could be looked up.
    UncheckedVendors,
}

/// A part of an update that failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotUpdated {
    pub kind: FailedKind,
    pub name: String,
    /// How an app is named to people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The version an app was left at, where that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub message: String,
}

impl Updated {
    /// What people read it as.
    pub fn shown(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }
}

impl NotUpdated {
    /// What people read it as.
    pub fn shown(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }
}

/// What an update did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub finished_at: u64,
    pub outcome: UpdateOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_snapshot: Option<NoSnapshot>,
    pub updated: Vec<Updated>,
    pub failed: Vec<NotUpdated>,
    /// The apps with a newer release that it
    /// [left out](VendorAppCheckItem::is_updated_alone).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alone: Vec<VendorAppCheckItem>,
    /// The apps that still run their old version, as they are named to people.
    pub reopen: Vec<String>,
    /// Why the machine should restart, or nothing when it need not.
    pub restart: Vec<RestartReason>,
    /// The old kernels, unused packages and downloads that went, when the
    /// update came as far as that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleaned: Option<CleanedUp>,
}

/// What people read of what a clean-up removed, such as "an old kernel, 6
/// packages nothing used and old downloads", or `None` when nothing went.
pub fn cleaned_words(cleaned: &CleanedUp) -> Option<String> {
    let kernels = match cleaned.kernels.len() {
        0 => None,
        1 => Some("an old kernel".to_string()),
        count => Some(format!("{count} old kernels")),
    };
    let packages = match cleaned.packages.len() {
        0 => None,
        1 => Some("a package nothing used".to_string()),
        count => Some(format!("{count} packages nothing used")),
    };
    let downloads = (cleaned.downloads > 0).then(|| "old downloads".to_string());
    let went = [&kernels, &packages, &downloads];
    let went: Vec<&str> = went.into_iter().filter_map(Option::as_deref).collect();
    (!went.is_empty()).then(|| listed(&went))
}

impl UpdateResult {
    /// How many apps and packages it updated, or `None` when it failed before
    /// its end, so that what it changed is not known.
    pub fn changed(&self) -> Option<usize> {
        (self.outcome != UpdateOutcome::Failed).then_some(self.updated.len())
    }

    fn waits_for_a_restore(&self) -> bool {
        let why = self.no_snapshot.as_ref();
        why.is_some_and(|why| why.reason == NoSnapshotReason::RestorePending)
    }
}

impl Job<UpdateResult> {
    /// Why a restart is still on offer, by this update or one before it:
    /// nothing once the person has moved on or the machine has restarted.
    pub fn restart_on_offer(&self) -> &[RestartReason] {
        if self.seen || self.is_of_an_earlier_boot() {
            return &[];
        }
        match (&self.result, &self.update) {
            (Some(result), _) => &result.restart,
            (None, Some(notes)) => &notes.restart,
            (None, None) => &[],
        }
    }

    /// Whether it had come to its clean-up when it was cut short, so that
    /// everything before it was done.
    pub fn ended_cleaning_up(&self) -> bool {
        let clean_up = self.step(StepName::CleanUp).map(|step| step.state);
        self.result.is_none() && !matches!(clean_up, None | Some(StepState::Waiting | StepState::Skipped))
    }
}

/// `parts` as a sentence says them: "one", "one and two", "one, two and
/// three".
pub fn listed(parts: &[&str]) -> String {
    match parts {
        [before @ .., one, last] => {
            let first: String = before.iter().map(|part| format!("{part}, ")).collect();
            format!("{first}{one} and {last}")
        }
        _ => parts.concat(),
    }
}

impl UpdateReport {
    /// The current or last update.
    pub fn read(jobs: &Jobs) -> Result<Self, ActionError> {
        Ok(Self::of(jobs.read(JobKind::Update)?))
    }

    /// The report of a job as [`Jobs::read`] gives it.
    pub fn of(read: Option<(Job<UpdateResult>, JobState)>) -> Self {
        match read {
            Some((job, state)) => Self { state, job: Some(job) },
            None => Self {
                state: JobState::None,
                job: None,
            },
        }
    }

    pub fn result(&self) -> Option<&UpdateResult> {
        self.job.as_ref()?.result.as_ref()
    }

    fn answer(self) -> Result<Self, ActionError> {
        let Some(result) = self.result() else {
            return match self.state {
                JobState::Cancelled => Err(ActionError::permission_denied("Cancelled. Nothing was updated.")),
                _ => Ok(self),
            };
        };
        let said = result.message.clone().unwrap_or_default();
        match result.outcome {
            UpdateOutcome::Updated | UpdateOutcome::NothingToDo => Ok(self),
            UpdateOutcome::Refused => Err(ActionError::permission_denied(said)),
            UpdateOutcome::Failed => Err(ActionError::unavailable(said)),
            UpdateOutcome::NoSnapshot if result.waits_for_a_restore() => {
                Err(ActionError::unavailable(format!("Nothing was updated. {said}")))
            }
            UpdateOutcome::NoSnapshot => Err(ActionError::unavailable(format!(
                "No snapshot could be made, so nothing was updated. {said} Try again, or go on without one with --without-snapshot."
            ))),
        }
    }
}

/// Looks up what an update would change, side by side at Void and at the
/// vendors, and keeps the answer for [`ReadyUpdates`]. Nothing is installed.
pub fn check(jobs: &Jobs, vendor_apps: &dyn VendorAppsPort) -> Result<UpdatesFound, ActionError> {
    check_with(jobs, vendor_apps, &super::pending_updates)
}

fn check_with(
    jobs: &Jobs,
    vendor_apps: &dyn VendorAppsPort,
    pending: &(dyn Fn() -> Result<Vec<PendingPackage>, ActionError> + Sync),
) -> Result<UpdatesFound, ActionError> {
    let checked_at = now();
    let (packages, apps) = side_by_side(pending, || vendor_apps.check(&[]).map(|found| found.results));
    let mut problems = Vec::new();
    let mut problem = |source, error: &ActionError| {
        problems.push(UpdateProblem {
            source,
            message: error.message.clone(),
        });
    };
    if let Err(error) = &packages {
        problem(UpdateSource::Void, error);
    }
    if let Err(error) = &apps {
        problem(UpdateSource::Vendors, error);
    }
    let apps = apps.unwrap_or_default();
    if let Err(error) = &packages
        && !reached_a_vendor(&apps)
    {
        return Err(ActionError::unavailable(error.message.clone()));
    }
    let found = UpdatesFound {
        checked_at,
        packages: packages.ok(),
        apps,
        problems,
    };
    ReadyUpdates::found(jobs, &found)?;
    Ok(found)
}

fn side_by_side<A: Send, B>(there: &(dyn Fn() -> A + Sync), here: impl FnOnce() -> B) -> (A, B) {
    std::thread::scope(|scope| {
        let there = scope.spawn(there);
        let here = here();
        let there = there.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (there, here)
    })
}

fn reached_a_vendor(apps: &[VendorAppCheckItem]) -> bool {
    apps.iter().any(|app| {
        matches!(
            app.status,
            VendorAppCheckStatus::Available | VendorAppCheckStatus::UpToDate
        )
    })
}

/// Brings the whole machine up to date. For a thread, or in the background,
/// the update runs in a process of its own and this answers early: at the
/// person's yes for a thread, whose ask goes when its call ends before that.
pub fn update_everything(
    args: SoftwareUpdateEverythingArgs,
    root_helper_socket: &Path,
    vendor_apps: &dyn VendorAppsPort,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<UpdateReport, ActionError> {
    let jobs = Jobs::for_user()?;
    let tether = Tether::of_this_process();
    if tether.is_none() {
        if root_helper::own_thread().is_some() {
            let tie = Tie::UntilYes(ANSWER_WITHIN);
            return start(&jobs, root_helper_socket, args.without_snapshot, tie);
        }
        if args.background {
            return start_in_background(&jobs, args.without_snapshot);
        }
    }
    let machine = run::Machine {
        jobs: &jobs,
        root_helper_socket,
        vendor_apps,
        pending: &super::pending_updates,
        installed: &super::installed_versions,
        unneeded: &super::unneeded_packages,
        free: &free_on_the_system,
    };
    machine
        .update(args.without_snapshot, tether.as_ref(), on_output)?
        .answer()
}

/// Starts an update that goes on by itself, its ask too, whatever becomes of
/// this program.
pub fn start_in_background(jobs: &Jobs, without_snapshot: bool) -> Result<UpdateReport, ActionError> {
    if crowbar_ipc::login::own_login_uid().is_some() {
        return Err(ActionError::invalid_input(
            "Off the desktop an update takes your password at this terminal. Run it without --background.",
        ));
    }
    start(jobs, &root_helper::default_socket_path(), without_snapshot, Tie::Free)
}

fn start(
    jobs: &Jobs,
    root_helper_socket: &Path,
    without_snapshot: bool,
    tie: Tie,
) -> Result<UpdateReport, ActionError> {
    let mut args = vec!["software", "update-everything", "--json"];
    if without_snapshot {
        args.push("--without-snapshot");
    }
    match job::start(&args, None, tie)? {
        Started::Alone(_) | Started::Over => UpdateReport::read(jobs)?.answer(),
        Started::TakenBack(id) => {
            Err(yes_not_noted(jobs, root_helper_socket, &id).unwrap_or_else(|| taken_back(jobs, &id)))
        }
    }
}

/// Calls off the update `id` as [`Jobs::cancel`] does. When the person's yes
/// came in the same moment, too late for the job to note it, the snapshot it
/// left tells of it: the update then reads as cut short, and this is refused.
pub fn cancel(jobs: &Jobs, root_helper_socket: &Path, id: &str) -> Result<(), ActionError> {
    jobs.cancel(id)?;
    yes_not_noted(jobs, root_helper_socket, id).map_or(Ok(()), Err)
}

fn yes_not_noted(jobs: &Jobs, root_helper_socket: &Path, id: &str) -> Option<ActionError> {
    let job = UpdateReport::read(jobs).ok()?.job?;
    if job.id != id || !job.can_stop || job.step(StepName::Ask)?.state != StepState::Running {
        return None;
    }
    let there = snapshots_there(root_helper_socket).ok()?.ok()?;
    let is_its_own = |label: &String| update_snapshot_time(label).is_some_and(|at| at >= job.started_at);
    let label = there
        .snapshots
        .into_iter()
        .map(|snapshot| snapshot.label)
        .find(is_its_own)?;
    let had_begun = job::had_begun(Some(&label));
    let noted = jobs.amend(JobKind::Update, id, |job: &mut Job<UpdateResult>| {
        job.can_stop = false;
        job.update.get_or_insert_default().snapshot = Some(label);
    });
    if let Err(e) = noted {
        eprintln!("crowbar: {e}");
    }
    Some(had_begun)
}

fn snapshots_there(root_helper_socket: &Path) -> root_helper::Answered<SnapshotInventory> {
    let give_up_at = Instant::now() + LIST_AGAIN_FOR;
    loop {
        match snapshots::list_answer_at(root_helper_socket) {
            Ok(Err(error)) if error.kind == ErrorKind::Conflict && Instant::now() < give_up_at => {
                std::thread::sleep(Duration::from_millis(100));
            }
            answered => return answered,
        }
    }
}

fn taken_back(jobs: &Jobs, id: &str) -> ActionError {
    let job = UpdateReport::read(jobs).ok().and_then(|report| report.job);
    let asked = job.filter(|job| job.id == id).is_some_and(|job| {
        job.step(StepName::Ask)
            .is_some_and(|ask| ask.state != StepState::Waiting)
    });
    ActionError::unavailable(if asked {
        "Nobody answered the ask in time, so it was taken back and nothing was updated. Ask the person, then try again."
    } else {
        "Looking for updates took too long, so it was stopped before anybody was asked, and nothing was updated. Try again."
    })
}

fn free_on_the_system() -> Option<u64> {
    let system = rustix::fs::statvfs("/").ok()?;
    Some(system.f_bavail.saturating_mul(system.f_frsize))
}

/// Where the current or last update is. With `wait`, answers once that
/// changes or so many seconds are over.
pub fn progress(jobs: &Jobs, args: SoftwareProgressArgs) -> Result<UpdateReport, ActionError> {
    if args.wait > MAX_PROGRESS_WAIT {
        return Err(ActionError::invalid_input(format!(
            "A wait is at most {MAX_PROGRESS_WAIT} seconds."
        )));
    }
    let report = UpdateReport::read(jobs)?;
    if args.wait == 0 || !report.state.is_under_way() {
        return Ok(report);
    }
    let until = Instant::now() + Duration::from_secs(args.wait);
    let mut watcher = JobWatcher::<UpdateResult>::new(jobs.clone(), JobKind::Update)?;
    loop {
        let current = UpdateReport::of(watcher.current().cloned());
        let left = until.saturating_duration_since(Instant::now());
        if current.state != report.state || left.is_zero() {
            return Ok(current);
        }
        watcher.wait(left)?;
    }
}

/// Notes that an app is up to date since, by an update of its own: it waits
/// no more, and the update `id`, when there was one, no longer names it among
/// those that failed or that it left out.
pub fn updated_since(jobs: &Jobs, id: Option<&str>, app: &VendorAppUpdateItem) -> Result<(), ActionError> {
    let updated_to = match app.status.as_str() {
        "updated" => Some(app.release.as_deref().unwrap_or_default()),
        "up_to_date" => None,
        _ => return Ok(()),
    };
    let settled = ReadyUpdates::settle(jobs, None, std::slice::from_ref(&app.name), now());
    settled.and(id.map_or(Ok(()), |id| no_longer_left(jobs, id, &app.name, updated_to)))
}

/// Invalidates the last update check when an install needs a newer system.
pub fn note_install_refusal(mut error: ActionError) -> ActionError {
    if root_helper::waits_for_an_update(&error.message)
        && let Err(why) = Jobs::for_user().and_then(|jobs| ReadyUpdates::note_behind(&jobs, now()))
    {
        error.message = format!(
            "{}\nSoftware couldn't be told to check for updates. {why}",
            error.message
        );
    }
    error
}

pub(crate) fn waits_no_more(jobs: &Jobs, app: &str, updated_to: Option<&str>) -> Result<(), ActionError> {
    ReadyUpdates::waits_no_more(jobs, app).and(leave_the_last_result(jobs, app, updated_to))
}

fn leave_the_last_result(jobs: &Jobs, app: &str, updated_to: Option<&str>) -> Result<(), ActionError> {
    let names_it = |result: &UpdateResult| {
        let failed = result.failed.iter().any(|failed| is_the_app(failed, app));
        failed || result.alone.iter().any(|alone| alone.name == app)
    };
    match jobs.read::<UpdateResult>(JobKind::Update)? {
        Some((job, _)) if job.result.as_ref().is_some_and(names_it) => no_longer_left(jobs, &job.id, app, updated_to),
        _ => Ok(()),
    }
}

fn is_the_app(failed: &NotUpdated, app: &str) -> bool {
    matches!(failed.kind, FailedKind::App | FailedKind::Held) && failed.name == app
}

fn no_longer_left(jobs: &Jobs, id: &str, app: &str, updated_to: Option<&str>) -> Result<(), ActionError> {
    let ready = ReadyUpdates::read(jobs);
    jobs.amend(JobKind::Update, id, |job: &mut Job<UpdateResult>| {
        let Some(result) = &mut job.result else {
            return;
        };
        let (label, from) = if let Some(at) = result.failed.iter().position(|failed| is_the_app(failed, app)) {
            let failed = result.failed.remove(at);
            (failed.label, failed.version)
        } else if let Some(at) = result.alone.iter().position(|alone| alone.name == app) {
            let alone = result.alone.remove(at);
            (Some(alone.label), alone.version)
        } else {
            return;
        };
        if let Some(release) = updated_to {
            if result.outcome == UpdateOutcome::NothingToDo {
                let others_wait = ready.wait_since(result.finished_at);
                if others_wait && result.failed.is_empty() && result.restart.is_empty() {
                    return;
                }
                result.outcome = UpdateOutcome::Updated;
                if !others_wait {
                    result.finished_at = now();
                }
            }
            result.updated.insert(
                0,
                Updated {
                    kind: UpdatedKind::App,
                    name: app.to_string(),
                    label,
                    from,
                    to: release.to_string(),
                },
            );
        }
    })
}

/// Takes out of [`ReadyUpdates`] what is no longer as the last look found it,
/// whichever program changed it: a package that `installed`, from
/// [`installed_versions`](super::installed_versions), has at another version,
/// and an app installed again or removed since, or whose own recipe the person
/// or a program of theirs has saved since. An app that no update takes stays
/// when its recipe is saved: only the next look tells whether one takes it.
pub fn leave_what_waits(
    jobs: &Jobs,
    installed: &HashMap<String, String>,
    machine: &Machine,
) -> Result<(), ActionError> {
    ReadyUpdates::leave_what_waits(jobs, installed, machine, now())
}

fn past_updates(jobs: &Jobs) -> Vec<PastUpdate> {
    let Ok(Some((last, _))) = jobs.read::<UpdateResult>(JobKind::Update) else {
        return Vec::new();
    };
    let changed = last.result.as_ref().and_then(UpdateResult::changed);
    let notes = last.update.unwrap_or_default();
    let mut past: Vec<PastUpdate> = notes
        .snapshot
        .map(|snapshot| PastUpdate {
            snapshot,
            at: last.started_at,
            changed,
        })
        .into_iter()
        .chain(notes.before)
        .collect();
    past.truncate(UPDATE_SNAPSHOTS_KEPT);
    past
}

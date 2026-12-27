// SPDX-License-Identifier: MIT

use super::super::PendingPackage;
use super::super::output::UpdateOutput;
use super::{
    FailedKind, HELD_BY_A_SNAPSHOT, NoSnapshot, NoSnapshotReason, NotUpdated, ReadyUpdates, UpdateOutcome,
    UpdateProblem, UpdateReport, UpdateResult, UpdateSource, Updated, UpdatedKind, UpdatesFound, past_updates,
    side_by_side, snapshots_there,
};
use crate::error::{ActionError, ErrorKind};
use crate::job::{
    Held, Job, JobKind, JobRequest, JobState, Jobs, NewJob, OnProgress, Progress, StepName, StepState, Tether,
    UpdateNotes, Writer, now,
};
use crate::root_helper;
use crate::vendor_apps::{
    PlannedApp, PlannedUpdates, PutInPlace, VendorAppCheckItem, VendorAppCheckStatus, VendorAppsPort,
};
use crowbar_ipc::package_use::PackageFiles;
use crowbar_ipc::root_helper::{
    AppPackages, CleanUpRequest, CleanedUp, MAX_KEPT_PACKAGES, MAX_SNAPSHOTS, MAX_UPDATE_APPS, OutputStream,
    RESTORE_WAITS, RestartReason, RootReply, UpdateAnswer, UpdatePart, UpdateRequest, UpdateStep, UpdateStepState,
    UpdateTurn,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const VOID_PACKAGES: &str = "Void packages";
const VENDOR_APPS: &str = "Vendor apps";
const ROOM_TO_SPARE: u64 = 512 * 1024 * 1024;
const PACKAGES_BEYOND_ONE_ASK: &str = "One ask does not hold this many apps that need Void packages. Update it again.";
const NOT_KNOWN: &str = "The root helper went away. What it changed is not known.";
const TOO_MANY_TO_KEEP: &str = "More packages would have to stay than one request can name, so nothing was cleaned up.";

type Fetched = (usize, Result<(), ActionError>);
type Look<'a, T> = &'a (dyn Fn() -> Result<T, ActionError> + Sync);

pub(super) struct Machine<'a> {
    pub(super) jobs: &'a Jobs,
    pub(super) root_helper_socket: &'a Path,
    pub(super) vendor_apps: &'a dyn VendorAppsPort,
    pub(super) pending: Look<'a, Vec<PendingPackage>>,
    pub(super) installed: Look<'a, HashMap<String, String>>,
    pub(super) unneeded: Look<'a, BTreeMap<String, PackageFiles>>,
    pub(super) free: &'a dyn Fn() -> Option<u64>,
}

struct Ended {
    outcome: UpdateOutcome,
    message: Option<String>,
    no_snapshot: Option<NoSnapshot>,
    updated: Vec<Updated>,
    failed: Vec<NotUpdated>,
    alone: Vec<VendorAppCheckItem>,
    reopen: Vec<String>,
    restart: Vec<RestartReason>,
    cleaned: Option<CleanedUp>,
}

impl Ended {
    fn with(outcome: UpdateOutcome, message: impl Into<Option<String>>) -> Self {
        Self {
            outcome,
            message: message.into(),
            no_snapshot: None,
            updated: Vec::new(),
            failed: Vec::new(),
            alone: Vec::new(),
            reopen: Vec::new(),
            restart: Vec::new(),
            cleaned: None,
        }
    }

    fn without_snapshot(why: NoSnapshot) -> Self {
        Self {
            message: Some(why.message.clone()),
            no_snapshot: Some(why),
            ..Self::with(UpdateOutcome::NoSnapshot, None)
        }
    }
}

impl Machine<'_> {
    pub(super) fn update(
        &self,
        without_snapshot: bool,
        tether: Option<&Tether>,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<UpdateReport, ActionError> {
        let begun = self.jobs.hold().and_then(|held| self.begin(held, without_snapshot));
        let writer = match begun {
            Ok(writer) => Arc::new(writer),
            Err(error) => {
                if let Some(tether) = tether {
                    tether.refused(&error);
                }
                return Err(error);
            }
        };
        if let Some(tether) = tether {
            tether.begun(&writer);
        }
        let unanswered = writer.job().update.unwrap_or_default().restart;
        let (said, heard) = channel();
        let ended = Update {
            machine: self,
            tell: Teller { writer: &writer, said },
            tether,
            heard: &heard,
        }
        .run(without_snapshot, on_output);
        let went = ended
            .cleaned
            .as_ref()
            .map_or_default(|cleaned| what_went(cleaned, &writer.job()));
        let log_is_whole = writer.keep(|job| {
            job.can_stop = false;
            job.update.get_or_insert_default().restart.clone_from(&unanswered);
            let restart = with_reasons(unanswered, &ended.restart);
            for step in &mut job.steps {
                step.state = match step.state {
                    StepState::Waiting => StepState::Skipped,
                    StepState::Running => StepState::Failed,
                    ended => ended,
                };
            }
            job.result = Some(UpdateResult {
                finished_at: now(),
                outcome: ended.outcome,
                message: ended.message,
                no_snapshot: ended.no_snapshot,
                updated: ended.updated,
                failed: ended.failed,
                alone: ended.alone,
                reopen: ended.reopen,
                restart,
                cleaned: ended.cleaned,
            });
        });
        if !log_is_whole {
            for (_, text) in &went {
                writer.log(text);
            }
        }
        Ok(UpdateReport {
            state: JobState::Finished,
            job: Some(writer.job()),
        })
    }

    fn restart_not_answered(&self) -> Vec<RestartReason> {
        let last = self.jobs.read::<UpdateResult>(JobKind::Update).ok().flatten();
        last.map_or_default(|(job, _)| job.restart_on_offer().to_vec())
    }

    pub(super) fn begin(&self, held: Held, without_snapshot: bool) -> Result<Writer<UpdateResult>, ActionError> {
        held.begin(
            JobKind::Update,
            NewJob {
                request: JobRequest::UpdateEverything { without_snapshot },
                title: "Update everything".into(),
                steps: vec![
                    StepName::Look,
                    StepName::Ask,
                    StepName::Snapshot,
                    StepName::Download,
                    StepName::System,
                    StepName::Apps,
                    StepName::CleanUp,
                ],
                update: Some(UpdateNotes {
                    snapshot: None,
                    before: past_updates(self.jobs),
                    restart: self.restart_not_answered(),
                }),
            },
        )
    }

    fn no_snapshot(&self, pending: &[PendingPackage], planned: &dyn PlannedUpdates) -> Option<NoSnapshot> {
        let because = |reason, message: String| NoSnapshot {
            reason,
            message,
            free: None,
            needed: None,
        };
        let there = match snapshots_there(self.root_helper_socket) {
            Ok(Ok(there)) => there,
            Ok(Err(error)) => {
                let reason = match error.kind {
                    ErrorKind::Unavailable => NoSnapshotReason::Unsupported,
                    _ => NoSnapshotReason::Failed,
                };
                return Some(because(reason, error.message));
            }
            Err(lost) => return Some(because(NoSnapshotReason::Failed, lost.message)),
        };
        if there.pending.is_some() {
            return Some(because(NoSnapshotReason::RestorePending, RESTORE_WAITS.into()));
        }
        if there.snapshots.len() >= MAX_SNAPSHOTS {
            return Some(because(
                NoSnapshotReason::LimitReached,
                format!("There are {MAX_SNAPSHOTS} snapshots, the most this system keeps."),
            ));
        }
        let packages = pending.iter().flat_map(|package| [package.download, package.size]);
        let apps = planned.apps().iter().filter_map(|app| app.download);
        let needed = packages
            .chain(apps.map(|download| download.saturating_mul(2)))
            .fold(ROOM_TO_SPARE, u64::saturating_add);
        let free = (self.free)().filter(|free| *free < needed)?;
        Some(NoSnapshot {
            free: Some(free),
            needed: Some(needed),
            ..because(
                NoSnapshotReason::DiskAlmostFull,
                "The disk is almost full, so nothing could be kept to go back to.".into(),
            )
        })
    }
}

struct Update<'a> {
    machine: &'a Machine<'a>,
    tell: Teller<'a>,
    tether: Option<&'a Tether>,
    heard: &'a Receiver<(OutputStream, String)>,
}

struct Teller<'a> {
    writer: &'a Writer<UpdateResult>,
    said: Sender<(OutputStream, String)>,
}

impl Teller<'_> {
    fn say(&self, stream: OutputStream, text: &str) {
        self.writer.log(text);
        let _ = self.said.send((stream, text.to_string()));
    }

    fn state_of(&self, name: StepName) -> Option<StepState> {
        self.writer.job().step(name).map(|step| step.state)
    }

    fn show_downloads(&self, downloads: &Downloads) {
        if self.state_of(StepName::Download) != Some(StepState::Running) {
            return;
        }
        let (done, total) = downloads.far();
        self.writer.progress(StepName::Download, done, total, downloads.now());
        if downloads.are_here() {
            self.writer.end_step(StepName::Download, StepState::Done);
        }
    }

    fn fetch(&self, planned: &dyn PlannedUpdates, app: usize, downloads: &Mutex<Downloads>) -> Result<(), ActionError> {
        let change = |change: &dyn Fn(&mut Fetch)| {
            let mut downloads = lock(downloads);
            if let Some(fetch) = downloads.apps.get_mut(&app) {
                change(fetch);
                self.show_downloads(&downloads);
            }
        };
        let got = planned.fetch(
            app,
            &|progress| match progress {
                Progress::Text(stream, text) => self.say(stream, text),
                Progress::Bytes { done, total } => change(&|fetch| {
                    fetch.done = done;
                    fetch.total = total.unwrap_or(fetch.total).max(done);
                }),
                Progress::Step(_) | Progress::Packages { .. } | Progress::Plan(_) | Progress::UpToDate { .. } => {}
            },
            &|| !lock(downloads).apps.contains_key(&app),
        );
        change(&|fetch| {
            fetch.done = fetch.total;
            fetch.is_over = true;
        });
        got
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Fetch {
    name: String,
    label: String,
    done: u64,
    total: u64,
    is_over: bool,
}

struct Downloads {
    void: UpdateOutput,
    apps: BTreeMap<usize, Fetch>,
}

impl Downloads {
    fn far(&self) -> (u64, u64) {
        let void = self.void.download();
        self.apps.values().fold((void.done, void.total), |(done, total), app| {
            (done.saturating_add(app.done), total.saturating_add(app.total))
        })
    }

    fn now(&self) -> Option<&str> {
        if self.void.has_downloaded() {
            self.apps
                .values()
                .find(|app| !app.is_over)
                .map(|app| app.label.as_str())
        } else {
            self.void.now()
        }
    }

    fn are_here(&self) -> bool {
        self.void.has_downloaded() && self.apps.values().all(|app| app.is_over)
    }

    fn give_up(&mut self, name: &str) {
        self.apps.retain(|_, app| app.name != name);
    }
}

#[derive(Default)]
pub(super) struct Told {
    pub(super) password: bool,
    snapshot_began: bool,
    snapshot_made: bool,
    pub(super) running: bool,
}

impl Told {
    pub(super) fn is_a_no(&self, error: &ActionError) -> bool {
        !self.running && (error.ask_refusal().is_some() || self.password && error.kind == ErrorKind::PermissionDenied)
    }
}

impl Update<'_> {
    fn hand_on(&self, on_output: &mut dyn FnMut(OutputStream, &str)) {
        for (stream, text) in self.heard.try_iter() {
            on_output(stream, &text);
        }
    }

    fn run(&self, without_snapshot: bool, on_output: &mut dyn FnMut(OutputStream, &str)) -> Ended {
        self.tell.writer.begin_step(StepName::Look);
        let said: Mutex<Vec<(OutputStream, String)>> = Mutex::default();
        let keep = |progress: Progress<'_>| {
            if let Progress::Text(stream, text) = progress {
                said.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((stream, text.to_string()));
            }
        };
        let (pending, planned) = side_by_side(self.machine.pending, || self.machine.vendor_apps.plan_updates(&keep));
        for (stream, text) in said.into_inner().unwrap_or_else(PoisonError::into_inner) {
            self.tell.say(stream, &text);
        }
        let waiting = ReadyUpdates::read(self.machine.jobs).apps;
        self.note_what_is_ready(&pending, planned.as_deref());
        let mut failed = Vec::new();
        if let Err(void) = &pending {
            failed.push(not_updated(FailedKind::UncheckedVoid, VOID_PACKAGES, &void.message));
        }
        let planned: Box<dyn PlannedUpdates> = match planned {
            Ok(planned) => planned,
            Err(apps) => {
                failed.push(not_updated(FailedKind::UncheckedVendors, VENDOR_APPS, &apps.message));
                Box::new(NoApps)
            }
        };
        failed.extend(planned.missed().iter().map(|missed| {
            let why = missed.message.as_deref().unwrap_or("Its update cannot be used.");
            let version = waiting
                .iter()
                .find(|app| app.name == missed.name)
                .and_then(|app| app.version.clone());
            NotUpdated {
                kind: match missed.status {
                    VendorAppCheckStatus::Held => FailedKind::Held,
                    _ => FailedKind::App,
                },
                ..app_not_updated(&missed.name, &missed.label, version, why)
            }
        }));
        for failed in &failed {
            self.tell
                .say(OutputStream::Stderr, &format!("{}: {}\n", failed.name, failed.message));
        }
        self.hand_on(on_output);
        let alone = planned.alone().to_vec();
        let pending = match pending {
            Ok(pending) => pending,
            Err(void) if planned.apps().is_empty() => {
                failed.retain(|failed| failed.kind != FailedKind::UncheckedVoid);
                return Ended {
                    failed,
                    alone,
                    ..Ended::with(UpdateOutcome::Failed, void.message)
                };
            }
            Err(_) => Vec::new(),
        };
        self.tell.writer.end_step(StepName::Look, StepState::Done);
        if pending.is_empty() && planned.apps().is_empty() {
            return Ended {
                failed,
                alone,
                ..Ended::with(UpdateOutcome::NothingToDo, None)
            };
        }
        let mut ended = self.carry_out(without_snapshot, &pending, planned.as_ref(), on_output);
        if ended.outcome == UpdateOutcome::Updated {
            failed.append(&mut ended.failed);
            ended.failed = failed;
            ended.alone = alone;
        }
        ended
    }

    fn note_what_is_ready(
        &self,
        pending: &Result<Vec<PendingPackage>, ActionError>,
        planned: Result<&dyn PlannedUpdates, &ActionError>,
    ) {
        if pending.is_err() && !planned.is_ok_and(PlannedUpdates::reached_a_vendor) {
            return;
        }
        let available = |app: &PlannedApp| VendorAppCheckItem {
            name: app.name.clone(),
            label: app.label.clone(),
            status: VendorAppCheckStatus::Available,
            release: Some(app.release.clone()),
            version: app.from.clone(),
            message: None,
            running: Vec::new(),
            download: app.download,
        };
        let as_known = |app: &VendorAppCheckItem| VendorAppCheckItem {
            status: match app.status {
                VendorAppCheckStatus::Held => VendorAppCheckStatus::Held,
                _ => VendorAppCheckStatus::Unreachable,
            },
            ..app.clone()
        };
        let apps = planned.map_or_default(|planned| {
            let missed = planned.missed().iter().map(as_known);
            let alone = planned.alone().iter().cloned();
            planned
                .apps()
                .iter()
                .map(available)
                .chain(alone)
                .chain(missed)
                .collect()
        });
        let missed = |source, error: &ActionError| UpdateProblem {
            source,
            message: error.message.clone(),
        };
        let void = pending.as_ref().err().map(|error| missed(UpdateSource::Void, error));
        let vendors = planned.err().map(|error| missed(UpdateSource::Vendors, error));
        let found = UpdatesFound {
            checked_at: self.tell.writer.job().started_at,
            packages: pending.as_ref().ok().cloned(),
            apps,
            problems: void.into_iter().chain(vendors).collect(),
        };
        self.note(ReadyUpdates::found(self.machine.jobs, &found));
    }

    fn note(&self, kept: Result<(), ActionError>) {
        if let Err(e) = kept {
            self.tell.say(OutputStream::Stderr, &format!("{e}\n"));
        }
    }

    fn carry_out(
        &self,
        without_snapshot: bool,
        pending: &[PendingPackage],
        planned: &dyn PlannedUpdates,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Ended {
        let mut request = UpdateRequest {
            snapshot: !without_snapshot,
            system: !pending.is_empty(),
            apps: Vec::new(),
            clean_up: None,
        };
        let mut turned_away: HashMap<usize, String> = HashMap::new();
        for (index, app) in planned.apps().iter().enumerate() {
            if app.packages.is_empty() {
                continue;
            }
            if request.apps.len() == MAX_UPDATE_APPS {
                turned_away.insert(index, PACKAGES_BEYOND_ONE_ASK.into());
                continue;
            }
            request.apps.push(AppPackages {
                name: app.name.clone(),
                packages: app.packages.clone(),
            });
        }
        let needs_root = request.system || !request.apps.is_empty();
        if planned.apps().is_empty() {
            self.tell.writer.end_step(StepName::Apps, StepState::Skipped);
        }
        if needs_root
            && request.snapshot
            && let Some(why) = self.machine.no_snapshot(pending, planned)
        {
            return Ended::without_snapshot(why);
        }
        let mut left = Vec::new();
        if request.system {
            match self.used_by_apps(planned, None) {
                Ok((keep, why)) => {
                    request.clean_up = Some(CleanUpRequest { keep });
                    left.extend(why);
                }
                Err(why) => left.push(why),
            }
        }
        if request.clean_up.is_none() {
            self.tell.writer.end_step(StepName::CleanUp, StepState::Skipped);
        }
        let before = (self.machine.installed)().ok();
        let downloads = Mutex::new(Downloads {
            void: UpdateOutput::of(pending),
            apps: planned
                .apps()
                .iter()
                .enumerate()
                .filter(|(index, _)| !turned_away.contains_key(index))
                .map(|(index, app)| {
                    let fetch = Fetch {
                        name: app.name.clone(),
                        label: app.label.clone(),
                        done: 0,
                        total: app.download.unwrap_or(0),
                        is_over: false,
                    };
                    (index, fetch)
                })
                .collect(),
        });
        let (go, may_fetch) = channel::<()>();
        let (fetched, fetches) = channel::<Fetched>();
        std::thread::scope(|scope| {
            let (tell, downloads) = (&self.tell, &downloads);
            scope.spawn(move || {
                if may_fetch.recv().is_err() {
                    return;
                }
                for index in 0..planned.apps().len() {
                    if !lock(downloads).apps.contains_key(&index) {
                        continue;
                    }
                    let got = tell.fetch(planned, index, downloads);
                    if fetched.send((index, got)).is_err() {
                        return;
                    }
                }
            });
            let mut apps = Apps {
                planned,
                turned_away,
                fetches,
                left,
                declined: None,
                restart: Vec::new(),
                ended: None,
            };
            let answer = if needs_root {
                self.as_root(&request, downloads, &go, &mut apps, on_output)
            } else {
                for step in [StepName::Ask, StepName::Snapshot, StepName::System] {
                    self.tell.writer.end_step(step, StepState::Skipped);
                }
                self.runs();
                self.tell.writer.begin_step(StepName::Download);
                let _ = go.send(());
                Ok(UpdateAnswer::default())
            };
            if needs_root && let Err(e) = planned.settle_packages() {
                self.tell.say(OutputStream::Stderr, &format!("{e}\n"));
            }
            let answer = match answer {
                Ok(answer) => answer,
                Err(lost) if apps.ended.is_some() => UpdateAnswer {
                    system: Some(UpdatePart {
                        ok: true,
                        message: None,
                    }),
                    clean_up: Some(CleanedUp {
                        problems: apps.declined.take().or(lost.message).into_iter().collect(),
                        ..CleanedUp::default()
                    }),
                    restart: std::mem::take(&mut apps.restart),
                    ..UpdateAnswer::default()
                },
                Err(ended) => {
                    lock(downloads).apps.clear();
                    drop(go);
                    return *ended;
                }
            };
            self.begin_downloads(&go);
            for app in answer.apps.iter().filter(|app| !app.ok) {
                lock(downloads).give_up(&app.name);
                apps.turn_away(&app.name, app.message.as_deref());
            }
            let (mut ended, put) = match apps.ended.take() {
                Some(ended) => ended,
                None => self.put_apps(&apps, on_output),
            };
            ended.cleaned = answer.clean_up;
            if !apps.left.is_empty() {
                let cleaned = ended.cleaned.get_or_insert_default();
                cleaned.problems.append(&mut apps.left);
            }
            for (stream, text) in ended
                .cleaned
                .as_ref()
                .map_or_default(|cleaned| what_went(cleaned, &self.tell.writer.job()))
            {
                self.tell.say(stream, &text);
            }
            if let Some(system) = answer.system.filter(|system| !system.ok) {
                let why = system.message.unwrap_or_default();
                ended
                    .failed
                    .insert(0, not_updated(FailedKind::System, VOID_PACKAGES, &why));
            }
            ended.restart = answer.restart;
            let after = (self.machine.installed)().ok();
            if let (Some(before), Some(after)) = (&before, &after) {
                ended.updated.extend(changed(before, after));
            }
            self.note(ReadyUpdates::settle(self.machine.jobs, after.as_ref(), &put, now()));
            self.hand_on(on_output);
            ended
        })
    }

    fn runs(&self) {
        self.tell.writer.keep(|job| {
            job.can_stop = false;
            for step in &mut job.steps {
                if step.step == StepName::Ask && step.state == StepState::Running {
                    step.state = StepState::Done;
                }
            }
        });
        if let Some(tether) = self.tether {
            tether.running();
        }
    }

    fn as_root(
        &self,
        request: &UpdateRequest,
        downloads: &Mutex<Downloads>,
        go: &Sender<()>,
        apps: &mut Apps<'_>,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<UpdateAnswer, Box<Ended>> {
        self.tell.writer.begin_step(StepName::Ask);
        if !request.snapshot {
            self.tell.writer.end_step(StepName::Snapshot, StepState::Skipped);
        }
        if !request.system {
            self.tell.writer.end_step(StepName::System, StepState::Skipped);
        }
        let mut told = Told::default();
        let answered = root_helper::run_update(self.machine.root_helper_socket, request, |reply| {
            if let RootReply::YourTurn { restart, packages } = reply {
                self.tell.writer.keep(|job| {
                    let notes = job.update.get_or_insert_default();
                    notes.restart = with_reasons(std::mem::take(&mut notes.restart), &restart);
                });
                apps.restart = restart;
                self.begin_downloads(go);
                apps.ended = Some(self.put_apps(apps, on_output));
                self.tell.writer.begin_step(StepName::CleanUp);
                return match self.used_by_apps(apps.planned, Some(&packages)) {
                    Ok((keep, why)) => {
                        apps.left.extend(why.filter(|why| !apps.left.contains(why)));
                        Some(UpdateTurn::GoOn { keep })
                    }
                    Err(why) => {
                        apps.declined = Some(why);
                        None
                    }
                };
            }
            if let RootReply::Step {
                step: UpdateStep::App,
                state: UpdateStepState::Begins,
                app: Some(name),
                ..
            } = &reply
                && let Some(index) = apps.planned.apps().iter().position(|app| app.name == *name)
                && let Err(e) = apps.planned.note_packages(index)
            {
                self.tell.say(OutputStream::Stderr, &format!("{e}\n"));
            }
            self.root_says(reply, &mut told, downloads, go, apps);
            self.hand_on(on_output);
            None
        });
        answered.map_err(|error| {
            Box::new(if told.is_a_no(&error) {
                Ended::with(UpdateOutcome::Refused, error.message)
            } else if error.message == RESTORE_WAITS {
                Ended::without_snapshot(NoSnapshot {
                    reason: NoSnapshotReason::RestorePending,
                    message: error.message,
                    free: None,
                    needed: None,
                })
            } else if told.snapshot_began && !told.snapshot_made && !root_helper::lost_the_answer(&error) {
                Ended::without_snapshot(NoSnapshot {
                    reason: NoSnapshotReason::Failed,
                    message: error.message,
                    free: None,
                    needed: None,
                })
            } else if told.running && root_helper::lost_the_answer(&error) {
                Ended::with(UpdateOutcome::Failed, NOT_KNOWN.to_string())
            } else {
                Ended::with(UpdateOutcome::Failed, error.message)
            })
        })
    }

    fn used_by_apps(
        &self,
        planned: &dyn PlannedUpdates,
        asked: Option<&[String]>,
    ) -> Result<(Vec<String>, Option<String>), String> {
        if asked.is_some_and(<[String]>::is_empty) {
            return Ok((Vec::new(), None));
        }
        let (keep, why) = match ((self.machine.unneeded)(), asked) {
            (Ok(mut unneeded), _) => {
                if let Some(asked) = asked {
                    let files_of = |name: &String| (name.clone(), unneeded.remove(name).unwrap_or_default());
                    unneeded = asked.iter().map(files_of).collect();
                }
                if unneeded.is_empty() {
                    return Ok((Vec::new(), None));
                }
                match planned.uses(&unneeded) {
                    Ok(used) => (used.into_iter().collect(), None),
                    Err(e) => {
                        let why = format!("What an app uses could not be told, so no package was removed: {e}");
                        (unneeded.into_keys().collect(), Some(why))
                    }
                }
            }
            (Err(e), Some(asked)) => {
                let why = format!("What no package needs could not be told, so no package was removed: {e}");
                (asked.to_vec(), Some(why))
            }
            (Err(e), None) => {
                return Err(format!(
                    "What no package needs could not be told, so nothing was cleaned up: {e}"
                ));
            }
        };
        if keep.len() > MAX_KEPT_PACKAGES {
            return Err(TOO_MANY_TO_KEEP.into());
        }
        Ok((keep, why))
    }

    fn root_says(
        &self,
        reply: RootReply,
        told: &mut Told,
        downloads: &Mutex<Downloads>,
        go: &Sender<()>,
        apps: &mut Apps<'_>,
    ) {
        match reply {
            RootReply::Running => {
                told.running = true;
                self.runs();
            }
            RootReply::Password { .. } => told.password = true,
            RootReply::Output { stream, text } => {
                self.tell.say(stream, &text);
                if apps.ended.is_none() {
                    let mut downloads = lock(downloads);
                    downloads.void.push(&text);
                    self.follow_system(&downloads);
                }
            }
            RootReply::Step {
                step,
                state,
                app,
                label,
                message,
            } => {
                if let Some(message) = &message {
                    self.tell.writer.log(&format!("{message}\n"));
                }
                match (step, state) {
                    (UpdateStep::Snapshot, UpdateStepState::Begins) => {
                        told.snapshot_began = true;
                        self.tell.writer.begin_step(StepName::Snapshot);
                    }
                    (UpdateStep::Snapshot, UpdateStepState::Done) => {
                        told.snapshot_made = true;
                        self.tell.writer.keep(|job| {
                            job.update.get_or_insert_default().snapshot = label;
                        });
                        self.tell.writer.end_step(StepName::Snapshot, StepState::Done);
                    }
                    (UpdateStep::Snapshot, UpdateStepState::Failed) => {
                        self.tell.writer.end_step(StepName::Snapshot, StepState::Failed);
                        return;
                    }
                    (UpdateStep::System, UpdateStepState::Done | UpdateStepState::Failed) => {
                        let mut downloads = lock(downloads);
                        downloads.void.downloaded();
                        self.tell.show_downloads(&downloads);
                        let ended = match state {
                            UpdateStepState::Failed => StepState::Failed,
                            _ => StepState::Done,
                        };
                        self.tell.writer.end_step(StepName::System, ended);
                    }
                    (UpdateStep::App, UpdateStepState::Failed) => {
                        let app = app.as_deref().unwrap_or_default();
                        apps.turn_away(app, message.as_deref());
                        let mut downloads = lock(downloads);
                        downloads.give_up(app);
                        self.tell.show_downloads(&downloads);
                    }
                    (UpdateStep::CleanUp, UpdateStepState::Done) => {
                        self.tell.writer.end_step(StepName::CleanUp, StepState::Done);
                    }
                    (UpdateStep::CleanUp, UpdateStepState::Failed) => {
                        self.tell.writer.end_step(StepName::CleanUp, StepState::Failed);
                    }
                    _ => {}
                }
                if step != UpdateStep::Snapshot || state == UpdateStepState::Done {
                    self.begin_downloads(go);
                }
            }
            _ => {}
        }
    }

    fn begin_downloads(&self, go: &Sender<()>) {
        if !self.has_begun(StepName::Download) {
            self.tell.writer.begin_step(StepName::Download);
            let _ = go.send(());
        }
    }

    fn has_begun(&self, name: StepName) -> bool {
        self.tell
            .state_of(name)
            .is_some_and(|state| state != StepState::Waiting)
    }

    fn follow_system(&self, downloads: &Downloads) {
        self.tell.show_downloads(downloads);
        let ready = downloads.void.packages();
        if ready.total == 0 || !downloads.void.has_downloaded() {
            return;
        }
        if !self.has_begun(StepName::System) {
            self.tell.writer.begin_step(StepName::System);
        }
        self.tell
            .writer
            .progress(StepName::System, ready.done, ready.total, downloads.void.now());
    }

    fn put_apps(&self, apps: &Apps<'_>, on_output: &mut dyn FnMut(OutputStream, &str)) -> (Ended, Vec<String>) {
        let Apps {
            planned,
            turned_away,
            fetches,
            ..
        } = apps;
        let mut ended = Ended::with(UpdateOutcome::Updated, None);
        let mut no_longer_ready = Vec::new();
        let mut got: HashMap<usize, Result<(), ActionError>> = HashMap::new();
        let count = planned.apps().len();
        if count == 0 {
            self.tell.writer.end_step(StepName::Download, StepState::Done);
            self.tell.writer.end_step(StepName::Apps, StepState::Skipped);
            return (ended, no_longer_ready);
        }
        for (index, app) in planned.apps().iter().enumerate() {
            let outcome = match turned_away.get(&index) {
                Some(why) => Err(why.clone()),
                None => {
                    while !got.contains_key(&index) {
                        self.hand_on(on_output);
                        match fetches.recv() {
                            Ok((index, outcome)) => got.insert(index, outcome),
                            Err(_) => got.insert(index, Err(ActionError::internal("It was not downloaded."))),
                        };
                    }
                    if !self.has_begun(StepName::Apps) {
                        self.tell.writer.begin_step(StepName::Apps);
                    }
                    self.tell
                        .writer
                        .progress(StepName::Apps, index as u64, count as u64, Some(&app.label));
                    let tell = &self.tell;
                    let on = |progress: Progress<'_>| {
                        if let Progress::Text(stream, text) = progress {
                            tell.say(stream, text);
                        }
                    };
                    got.remove(&index)
                        .unwrap_or(Ok(()))
                        .and_then(|()| planned.put(index, &on))
                        .map_err(|error| error.message)
                }
            };
            self.hand_on(on_output);
            match outcome {
                Ok(put) => {
                    no_longer_ready.push(app.name.clone());
                    if put.item.status == "updated" {
                        ended.updated.push(Updated {
                            kind: UpdatedKind::App,
                            name: app.name.clone(),
                            label: Some(app.label.clone()),
                            from: app.from.clone(),
                            to: app.release.clone(),
                        });
                        if !put.still_running.is_empty() {
                            ended.reopen.push(app.label.clone());
                        }
                    }
                }
                Err(why) => {
                    self.tell.say(OutputStream::Stderr, &format!("{}: {why}\n", app.name));
                    ended
                        .failed
                        .push(app_not_updated(&app.name, &app.label, app.from.clone(), &why));
                }
            }
        }
        self.tell.writer.end_step(StepName::Download, StepState::Done);
        self.tell
            .writer
            .progress(StepName::Apps, count as u64, count as u64, None);
        self.tell.writer.end_step(StepName::Apps, StepState::Done);
        (ended, no_longer_ready)
    }
}

struct Apps<'a> {
    planned: &'a dyn PlannedUpdates,
    turned_away: HashMap<usize, String>,
    fetches: Receiver<Fetched>,
    left: Vec<String>,
    declined: Option<String>,
    restart: Vec<RestartReason>,
    ended: Option<(Ended, Vec<String>)>,
}

impl Apps<'_> {
    fn turn_away(&mut self, name: &str, why: Option<&str>) {
        if let Some(index) = self.planned.apps().iter().position(|app| app.name == name) {
            let why = why.unwrap_or_default();
            self.turned_away
                .insert(index, format!("The Void packages it needs were not installed. {why}"));
        }
    }
}

struct NoApps;

impl PlannedUpdates for NoApps {
    fn apps(&self) -> &[PlannedApp] {
        &[]
    }

    fn reached_a_vendor(&self) -> bool {
        false
    }

    fn missed(&self) -> &[VendorAppCheckItem] {
        &[]
    }

    fn alone(&self) -> &[VendorAppCheckItem] {
        &[]
    }

    fn note_packages(&self, _: usize) -> Result<(), ActionError> {
        Ok(())
    }

    fn settle_packages(&self) -> Result<(), ActionError> {
        Ok(())
    }

    fn fetch(&self, _: usize, _: OnProgress<'_>, _: &(dyn Fn() -> bool + Sync)) -> Result<(), ActionError> {
        Ok(())
    }

    fn put(&self, _: usize, _: OnProgress<'_>) -> Result<PutInPlace, ActionError> {
        Err(ActionError::internal("There is no app to update."))
    }

    fn uses(&self, _: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError> {
        Err(ActionError::unavailable("The vendor apps could not be read."))
    }
}

fn with_reasons(mut before: Vec<RestartReason>, now: &[RestartReason]) -> Vec<RestartReason> {
    before.retain(|reason| !now.contains(reason));
    before.extend(now);
    before
}

fn what_went(cleaned: &CleanedUp, job: &Job<UpdateResult>) -> Vec<(OutputStream, String)> {
    let has_snapshot = job.update.as_ref().is_some_and(|notes| notes.snapshot.is_some());
    let named = [
        ("Removed old kernels", &cleaned.kernels),
        ("Removed packages nothing used", &cleaned.packages),
    ];
    let named = named.into_iter().filter(|(_, names)| !names.is_empty());
    let held = (has_snapshot && cleaned.bytes > 0).then(|| format!("{HELD_BY_A_SNAPSHOT}\n"));
    let went = named
        .map(|(what, names)| format!("{what}: {}\n", names.join(" ")))
        .chain(held)
        .map(|text| (OutputStream::Stdout, text));
    let problems = cleaned.problems.iter();
    went.chain(problems.map(|problem| (OutputStream::Stderr, format!("{problem}\n"))))
        .collect()
}

fn not_updated(kind: FailedKind, name: &str, message: &str) -> NotUpdated {
    NotUpdated {
        kind,
        name: name.to_string(),
        label: None,
        version: None,
        message: message.to_string(),
    }
}

fn app_not_updated(name: &str, label: &str, version: Option<String>, message: &str) -> NotUpdated {
    NotUpdated {
        label: Some(label.to_string()),
        version,
        ..not_updated(FailedKind::App, name, message)
    }
}

fn changed(before: &HashMap<String, String>, after: &HashMap<String, String>) -> Vec<Updated> {
    let mut changed: Vec<Updated> = after
        .iter()
        .filter(|(name, version)| before.get(*name) != Some(version))
        .map(|(name, version)| Updated {
            kind: UpdatedKind::Package,
            name: name.clone(),
            label: None,
            from: before.get(name).cloned(),
            to: version.clone(),
        })
        .collect();
    changed.sort_by(|a, b| a.name.cmp(&b.name));
    changed
}

// SPDX-License-Identifier: MIT
//! One app or package installed, updated or removed as a [`job`](crate::job),
//! so that it outlives the window that began it and any program can follow it
//! in `app.json`.

#[cfg(test)]
mod tests;

use super::output::UpdateOutput;
use super::updates::{ReadyUpdates, UpdateResult, updated_since, waits_no_more};
use super::{PendingPackage, installed_versions, plan_install, validate_packages};
use crate::error::ActionError;
use crate::job::{
    self, AppNotes, AppOutcome, AppResult, Job, JobKind, JobRequest, JobState, Jobs, NewJob, NextStep, Progress,
    Started, Step, StepName, StepState, Tether, Tie, Writer, now,
};
use crate::root_helper;
use crate::vendor_apps::recipe::AppKind;
use crate::vendor_apps::{
    ShownWebsite, VendorAppUpdateItem, VendorAppsInstallArgs, VendorAppsPort, VendorAppsRemoveArgs,
};
use crowbar_ipc::root_helper::{RootAct, RootReply};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

/// The words of the `crowbar` command that carries out the request on its
/// input for [`start`]. It is no action: nothing but [`start`] runs it.
pub const COMMAND: [&str; 2] = ["software", "job"];

/// Starts `request` in a process of its own, which goes on whatever becomes of
/// this program, and answers its job's ID once it has begun. Another job under
/// way is a conflict that names it.
pub fn start(request: &JobRequest) -> Result<String, ActionError> {
    steps_of(request, None)?;
    match job::start(&COMMAND, Some(request), Tie::Free)? {
        Started::Alone(id) => Ok(id),
        Started::Over | Started::TakenBack(_) => Err(ActionError::internal("It ended before it began.")),
    }
}

/// Calls off the job `id` as [`Jobs::cancel`] does. When the person's yes came
/// in the same moment this is refused, and names the Void packages that the
/// root helper still installs or removes. A package newly noted for the app
/// tells of a yes that the job had no time to note.
pub fn cancel(jobs: &Jobs, vendor_apps: &dyn VendorAppsPort, id: &str) -> Result<(), ActionError> {
    let read = || {
        let last = jobs.read::<AppResult>(JobKind::App).ok().flatten();
        last.filter(|(job, _)| job.id == id)
    };
    let was_under_way = read().is_some_and(|(_, state)| state.is_under_way());
    let called_off = jobs.cancel(id);
    let Some((job, state)) = read().filter(|_| was_under_way) else {
        return called_off;
    };
    match state {
        JobState::Interrupted => {}
        JobState::Cancelled if noted_a_package(&job, vendor_apps) => {
            if let Err(e) = jobs.amend(JobKind::App, id, |job: &mut Job<AppResult>| job.can_stop = false) {
                eprintln!("crowbar: {e}");
            }
        }
        _ => return called_off,
    }
    Err(had_begun(&job))
}

fn noted_a_package(job: &Job<AppResult>, vendor_apps: &dyn VendorAppsPort) -> bool {
    let (JobRequest::Install { name, .. } | JobRequest::Update { name }, Some(asked)) = (&job.request, &job.app) else {
        return false;
    };
    let is_new = |name: &String| asked.packages.contains(name) && !asked.noted.contains(name);
    vendor_apps.packages_added(name).iter().any(is_new)
}

fn had_begun(job: &Job<AppResult>) -> ActionError {
    if job
        .step(StepName::Ask)
        .is_none_or(|ask| ask.state == StepState::Skipped)
    {
        return ActionError::conflict("It had already begun, and was cut short.");
    }
    let packages = match &job.request {
        JobRequest::InstallPackages { packages } | JobRequest::RemovePackages { packages } => &packages[..],
        _ => job.app.as_ref().map_or(&[][..], |asked| &asked.packages),
    };
    let does = match &job.request {
        JobRequest::Remove { .. } | JobRequest::RemovePackages { .. } => "removes",
        _ => "installs",
    };
    let mut error = job::had_begun(None);
    if !packages.is_empty() {
        let step = format!(" That step {does} these Void packages: {}.", packages.join(", "));
        error.message.push_str(&step);
    }
    error
}

fn steps_of(request: &JobRequest, kind: Option<AppKind>) -> Result<&'static [StepName], ActionError> {
    use StepName::{Ask, Download, Install, Look, Remove, SetUp};
    match request {
        JobRequest::Install { .. } if kind == Some(AppKind::Void) => Ok(&[Look, Ask, Download, Install, SetUp]),
        JobRequest::Install { .. } | JobRequest::Update { .. } => Ok(&[Look, Download, Ask, Install]),
        JobRequest::InstallPackages { packages } => {
            validate_packages(packages, "software install").map(|()| &[Look, Ask, Download, Install][..])
        }
        JobRequest::RemovePackages { packages } => {
            validate_packages(packages, "software remove").map(|()| &[Ask, Remove][..])
        }
        JobRequest::Remove { .. } => Ok(&[Ask, Remove]),
        JobRequest::AddWebsite { .. } => Ok(&[Look, Install]),
        JobRequest::UpdateEverything { .. } => Err(not_for_one_app()),
    }
}

fn as_kept(request: &JobRequest) -> JobRequest {
    let mut kept = request.clone();
    if let JobRequest::AddWebsite { icon, .. } = &mut kept {
        *icon = None;
    }
    kept
}

fn last_that_can_stop(steps: &[Step]) -> Option<usize> {
    let at = |name| steps.iter().position(|step| step.step == name);
    at(StepName::Ask).or_else(|| at(StepName::Install)?.checked_sub(1))
}

fn not_for_one_app() -> ActionError {
    ActionError::invalid_input("This is not a job for one app or package.")
}

/// Carries out the request [`start`] hands this process, and keeps how it went
/// in the job's file.
pub fn carry_out(root_helper_socket: &Path, vendor_apps: &dyn VendorAppsPort) -> Result<(), ActionError> {
    let tether = Tether::of_this_process()
        .ok_or_else(|| ActionError::invalid_input("Only a program of CrowbarOS starts this, for a job."))?;
    let begun = tether.request().and_then(|request| {
        let machine = Machine {
            jobs: &Jobs::for_user()?,
            root_helper_socket,
            vendor_apps,
            tether: Some(&tether),
        };
        machine.carry_out(&request)
    });
    begun.inspect_err(|error| tether.refused(error))
}

struct Machine<'a> {
    jobs: &'a Jobs,
    root_helper_socket: &'a Path,
    vendor_apps: &'a dyn VendorAppsPort,
    tether: Option<&'a Tether>,
}

struct Teller<'a> {
    writer: Arc<Writer<AppResult>>,
    tether: Option<&'a Tether>,
    packages: Mutex<Option<UpdateOutput>>,
}

impl Machine<'_> {
    fn title(&self, request: &JobRequest) -> String {
        match request {
            JobRequest::Install { name, .. } | JobRequest::Update { name } | JobRequest::Remove { name, .. } => {
                self.vendor_apps.label(name)
            }
            JobRequest::InstallPackages { packages } | JobRequest::RemovePackages { packages } => packages.join(", "),
            JobRequest::AddWebsite { name, .. } => name.clone(),
            JobRequest::UpdateEverything { .. } => String::new(),
        }
    }

    fn carry_out(&self, request: &JobRequest) -> Result<(), ActionError> {
        let kind = match request {
            JobRequest::Install { name, .. } => self.vendor_apps.kind(name),
            _ => None,
        };
        let steps = steps_of(request, kind)?.to_vec();
        let writer = self.jobs.hold()?.begin(
            JobKind::App,
            NewJob {
                request: as_kept(request),
                title: self.title(request),
                steps,
                update: None,
            },
        )?;
        let tell = Teller {
            writer: Arc::new(writer),
            tether: self.tether,
            packages: Mutex::default(),
        };
        if let Some(tether) = self.tether {
            tether.begun(&tell.writer);
        }
        let went = self.run(request, &tell);
        if let Err(e) = self.settle_updates(request, went.as_ref().err()) {
            tell.writer.log(&format!("{e}\n"));
        }
        tell.finish(&went);
        drop(tell);
        let noted = match (request, went) {
            (_, Ok(Went::Updated(item))) => self.note_update(&item),
            (JobRequest::Remove { name, .. }, _) if !self.vendor_apps.is_installed(name) => {
                waits_no_more(self.jobs, name, None)
            }
            _ => Ok(()),
        };
        if let Err(e) = noted {
            eprintln!("crowbar: {e}");
        }
        Ok(())
    }

    fn settle_updates(&self, request: &JobRequest, failure: Option<&ActionError>) -> Result<(), ActionError> {
        if failure.is_some_and(|error| root_helper::waits_for_an_update(&error.message)) {
            return ReadyUpdates::note_behind(self.jobs, now());
        }
        let up_to_date = match request {
            JobRequest::Install { name, .. } if failure.is_none() => std::slice::from_ref(name),
            JobRequest::Remove { name, .. } if !self.vendor_apps.is_installed(name) => std::slice::from_ref(name),
            _ => &[],
        };
        ReadyUpdates::settle(self.jobs, installed_versions().ok().as_ref(), up_to_date, now())
    }

    fn note_update(&self, item: &VendorAppUpdateItem) -> Result<(), ActionError> {
        let last = self.jobs.read::<UpdateResult>(JobKind::Update)?;
        updated_since(self.jobs, last.as_ref().map(|(job, _)| job.id.as_str()), item)
    }

    fn run(&self, request: &JobRequest, tell: &Teller<'_>) -> Result<Went, ActionError> {
        let (socket, vendor_apps) = (self.root_helper_socket, self.vendor_apps);
        let on = |progress: Progress<'_>| tell.report(progress);
        match request {
            JobRequest::Install {
                name,
                revision,
                release,
            } => {
                let args = VendorAppsInstallArgs {
                    name: name.clone(),
                    revision: Some(revision.clone()),
                    release: release.clone(),
                };
                let installed = vendor_apps.install(socket, &args, &on)?;
                return Ok(Went::Installed(installed.next));
            }
            JobRequest::Update { name } => {
                let went = vendor_apps.update(socket, std::slice::from_ref(name), &on)?;
                let Some(item) = went.results.into_iter().next() else {
                    return Err(ActionError::internal("Nothing was said of its update."));
                };
                if item.status == "skipped" {
                    return Err(ActionError::conflict(item.message.unwrap_or_default()));
                }
                if item.status == "nothing_to_update"
                    && let Some(message) = &item.message
                {
                    tell.writer.log(&format!("{message}\n"));
                }
                return Ok(Went::Updated(item));
            }
            JobRequest::Remove { name, trash } => {
                let args = VendorAppsRemoveArgs {
                    name: name.clone(),
                    trash: *trash,
                };
                vendor_apps.remove(socket, &args, &on)?;
            }
            JobRequest::InstallPackages { packages } => {
                self.install_packages(packages, tell)?;
                self.settle_packages(packages, tell);
            }
            JobRequest::RemovePackages { packages } => {
                let went = self.as_root(&RootAct::software_remove(packages), StepName::Remove, tell, |_| {});
                self.settle_packages(&[], tell);
                went?;
            }
            JobRequest::AddWebsite { address, name, icon } => {
                let shown = ShownWebsite {
                    address,
                    name,
                    icon: icon.as_deref(),
                };
                vendor_apps.add_shown_website(&shown, &on)?;
            }
            JobRequest::UpdateEverything { .. } => return Err(not_for_one_app()),
        }
        Ok(Went::Done)
    }

    fn settle_packages(&self, chosen: &[String], tell: &Teller<'_>) {
        if let Err(e) = self.vendor_apps.settle_packages(chosen) {
            tell.writer.log(&format!("{e}\n"));
        }
    }

    fn install_packages(&self, packages: &[String], tell: &Teller<'_>) -> Result<(), ActionError> {
        tell.begin(StepName::Look);
        tell.follow(&plan_install(self.root_helper_socket, packages)?);
        self.as_root(
            &RootAct::software_install(packages, Some(true)),
            StepName::Download,
            tell,
            |text| {
                tell.follow_text(text);
            },
        )
    }

    fn as_root(
        &self,
        act: &RootAct,
        at_the_yes: StepName,
        tell: &Teller<'_>,
        mut said: impl FnMut(&str),
    ) -> Result<(), ActionError> {
        tell.begin(StepName::Ask);
        let act = std::slice::from_ref(act);
        root_helper::run_acts_told(self.root_helper_socket, act, |reply| match reply {
            RootReply::Running => tell.begin(at_the_yes),
            RootReply::Output { text, .. } => {
                tell.writer.log(&text);
                said(&text);
            }
            _ => {}
        })
        .map(|_| ())
    }
}

enum Went {
    Done,
    Installed(Option<NextStep>),
    Updated(VendorAppUpdateItem),
}

impl Teller<'_> {
    fn report(&self, progress: Progress<'_>) {
        match progress {
            Progress::Text(_, text) => {
                self.writer.log(text);
                self.follow_text(text);
            }
            Progress::Step(step) => self.begin(step),
            Progress::Bytes { done, total } => {
                if let Some(total) = total {
                    self.writer.progress(StepName::Download, done, total, None);
                }
            }
            Progress::Packages { packages, noted } => {
                let asked = AppNotes {
                    packages: packages.to_vec(),
                    noted: noted.to_vec(),
                };
                self.writer.keep(|job| job.app = Some(asked));
            }
            Progress::Plan(pending) => self.follow(pending),
            Progress::UpToDate { .. } => {}
        }
    }

    fn follow(&self, pending: &[PendingPackage]) {
        let output = UpdateOutput::of(pending);
        *self.packages.lock().unwrap_or_else(PoisonError::into_inner) = Some(output);
    }

    fn follow_text(&self, text: &str) {
        let mut following = self.packages.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(output) = following.as_mut() else {
            return;
        };
        if self.is_waiting(StepName::Ask) || self.is_running(StepName::Ask) || self.is_running(StepName::SetUp) {
            return;
        }
        output.push(text);
        if self.is_waiting(StepName::Install) {
            let far = output.download();
            self.writer
                .progress(StepName::Download, far.done, far.total, output.now());
            if !output.has_downloaded() {
                return;
            }
            self.begin(StepName::Install);
        }
        let far = output.packages();
        self.writer
            .progress(StepName::Install, far.done, far.total, output.now());
        if far.done == far.total && self.is_waiting(StepName::SetUp) {
            self.begin(StepName::SetUp);
        }
    }

    fn is_waiting(&self, name: StepName) -> bool {
        self.writer.job().step(name).map(|step| step.state) == Some(StepState::Waiting)
    }

    fn is_running(&self, name: StepName) -> bool {
        self.writer.job().step(name).map(|step| step.state) == Some(StepState::Running)
    }

    fn begin(&self, name: StepName) {
        let steps = self.writer.job().steps;
        let reached = steps.iter().position(|step| step.step == name);
        let Some((reached, last)) = reached.zip(last_that_can_stop(&steps)) else {
            return;
        };
        let reach = |job: &mut Job<AppResult>| {
            job.can_stop &= reached <= last;
            for step in &mut job.steps[..reached] {
                end(step, StepState::Done);
            }
            job.steps[reached].state = StepState::Running;
            job.steps[reached].at = Some(now());
        };
        if reached <= last {
            self.writer.change(reach);
            return;
        }
        self.writer.keep(reach);
        if let Some(tether) = self.tether {
            tether.running();
        }
    }

    fn finish(&self, went: &Result<Went, ActionError>) {
        let error = went.as_ref().err();
        self.writer.keep(|job| {
            job.can_stop = false;
            let ended = error.map_or(StepState::Done, |_| StepState::Failed);
            for step in &mut job.steps {
                end(step, ended);
            }
            job.result = Some(AppResult {
                finished_at: now(),
                outcome: match error {
                    None => AppOutcome::Done,
                    Some(error) if error.ask_refusal().is_some() => AppOutcome::Refused,
                    Some(_) => AppOutcome::Failed,
                },
                error: error.cloned(),
                next: match went {
                    Ok(Went::Installed(next)) => next.clone(),
                    _ => None,
                },
            });
        });
    }
}

fn end(step: &mut Step, state: StepState) {
    step.now = None;
    step.state = match step.state {
        StepState::Running => state,
        StepState::Waiting => StepState::Skipped,
        ended => ended,
    };
}

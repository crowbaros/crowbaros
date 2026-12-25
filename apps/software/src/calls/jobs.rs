// SPDX-License-Identifier: MIT

use super::{Said, Tell, in_words};
use crate::model::job::{self, Underway};
use crate::model::shelf::{Part, Reading};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{AppResult, JobKind, JobRequest, JobState, JobWatcher, Jobs};
use crowbar_actions::software::app_job;
use crowbar_actions::software::updates::{ReadyUpdates, UpdateReport, UpdateResult};
use crowbar_actions::watch::{FileWatcher, WatchHandle};
use crowbar_vendor_apps::Engine;

fn cannot_begin(error: ActionError) -> String {
    in_words(&error, "It couldn't be started. Try again.")
}

fn cannot_change(error: ActionError) -> String {
    in_words(&error, "What is under way can't be reached right now.")
}

pub(super) fn ready() -> ReadyUpdates {
    Jobs::for_user().map_or_default(|jobs| ReadyUpdates::read(&jobs))
}

pub(super) fn read() -> Reading {
    let Ok(jobs) = Jobs::for_user() else {
        return Reading::Job {
            app: None,
            updating: None,
        };
    };
    let last = jobs.read::<AppResult>(JobKind::App).ok().flatten();
    let app = last.and_then(|(job, state)| {
        let log = if state.is_under_way() {
            String::new()
        } else {
            jobs.log(JobKind::App)
        };
        let shown = job::view(&job, state, &log)?;
        let has_no_room = state == JobState::Interrupted && jobs.have_no_room();
        Some(if has_no_room { shown.for_want_of_room() } else { shown })
    });
    let update = UpdateReport::read(&jobs)
        .ok()
        .filter(|report| report.state.is_under_way());
    let updating = update.map(|report| Underway::of(report.job.as_ref().map_or(&[], |job| &job.steps)));
    Reading::Job { app, updating }
}

pub(super) fn watch(tell: &Tell) -> Result<[WatchHandle; 3], ActionError> {
    let jobs = Jobs::for_user()?;
    let (of_app, of_update, of_ready) = (tell.clone(), tell.clone(), tell.clone());
    let app: JobWatcher<AppResult> = JobWatcher::new(jobs.clone(), JobKind::App)?;
    let update: JobWatcher<UpdateResult> = JobWatcher::new(jobs.clone(), JobKind::Update)?;
    Ok([
        app.spawn(move |_| of_app(Part::Job))?,
        update.spawn(move |_| of_update(Part::Job))?,
        FileWatcher::spawn(ReadyUpdates::file(&jobs), move || of_ready(Part::Updates))?,
    ])
}

pub(super) fn start(request: &JobRequest) -> Said<String> {
    app_job::start(request).map_err(cannot_begin)
}

pub(super) fn cancel(job: &str) -> Said<()> {
    let jobs = Jobs::for_user().map_err(cannot_change)?;
    app_job::cancel(&jobs, &Engine, job).map_err(cannot_change)
}

pub(super) fn seen(job: &str) -> Said<()> {
    let jobs = Jobs::for_user().map_err(cannot_change)?;
    jobs.seen(job).map_err(cannot_change)
}

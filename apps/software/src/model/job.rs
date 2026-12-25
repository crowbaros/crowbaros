// SPDX-License-Identifier: MIT

use super::item::ItemId;
use crowbar_actions::error::{ActionError, ErrorKind};
use crowbar_actions::job::{AppOutcome, AppResult, Job, JobRequest, JobState, Step, StepName, StepState};
use crowbar_actions::vendor_apps::{
    LOST_A_PACKAGE, OWN_STILL_RUN, ROOT_PART_IS_DONE, RUNS_ITS_OLD_VERSION, WHOSE_IS_UNKNOWN,
};

/// The job for one app or package, as a page and the sidebar show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobView {
    /// The job's own ID, for a cancel.
    pub job: String,
    /// What it is for. Its page shows it.
    pub item: ItemId,
    pub name: String,
    pub doing: Doing,
    /// The part under way: `Downloading`.
    pub stage: &'static str,
    /// How far that part is, where that is known.
    pub percent: Option<u8>,
    pub can_stop: bool,
    pub ended: Option<Ended>,
}

impl JobView {
    /// What it does, as a screen reader names it: `Installing Spotify`.
    pub fn title(&self) -> String {
        format!("{} {}", self.doing.words(), self.name)
    }
}

/// How far an update of everything is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Underway {
    /// The part under way: `Downloading`.
    pub stage: &'static str,
    pub percent: Option<u8>,
}

impl Underway {
    pub fn of(steps: &[Step]) -> Self {
        let running = steps.iter().find(|step| step.state == StepState::Running);
        let percent = running
            .and_then(|step| step.done.zip(step.total))
            .filter(|(_, total)| *total > 0)
            .map(|(done, total)| (done.min(total) as f64 / total as f64 * 100.) as u8);
        Self {
            stage: running.map_or("Starting", |step| stage(step.step)),
            percent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Install,
    Update,
    Remove,
}

impl Doing {
    pub const fn words(self) -> &'static str {
        match self {
            Self::Install => "Installing",
            Self::Update => "Updating",
            Self::Remove => "Removing",
        }
    }
}

const NOT_DONE: &str = "It could not be done.";
const OUT_OF_REACH: &str = "The download could not be reached. Try again in a while.";
const NOT_TO_THE_TRASH: &str = "Its settings and data can't go to the Trash. It isn't known whether another app uses them too. Remove it without moving them.";
const PARTLY_GONE: &str = "Some of what it needs is gone already.";
pub const OPEN_IT_AGAIN: &str = "Close it and open it again to use the new one.";

/// How a job ended, until the person has moved on from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    pub how: How,
    /// What went wrong, in words for the person. `None` for a job that is done
    /// and for one the person called off.
    pub why: Option<String>,
    /// What the person should know besides, such as another app that lacks a
    /// package now.
    pub notes: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Done,
    /// The person said no, or called it off.
    CalledOff,
    Failed,
    CutShort,
}

/// The view of the last job for one app, or `None` when there is nothing to
/// show of it. `log` is what it printed.
pub fn view(job: &Job<AppResult>, state: JobState, log: &str) -> Option<JobView> {
    if job.seen || state == JobState::None {
        return None;
    }
    let (item, doing) = subject(&job.request)?;
    let Underway { stage, percent } = Underway::of(&job.steps);
    let ended = match (state, &job.result) {
        (JobState::Looking | JobState::Asking | JobState::Running, _) => None,
        (JobState::Interrupted, _) => Some(How::CutShort),
        (_, Some(result)) => Some(match result.outcome {
            AppOutcome::Done => How::Done,
            AppOutcome::Refused => How::CalledOff,
            AppOutcome::Failed => How::Failed,
        }),
        (_, None) => Some(How::CalledOff),
    };
    let notes = notes(item.name(), &job.title, log);
    Some(JobView {
        job: job.id.clone(),
        item,
        name: job.title.clone(),
        doing,
        stage,
        percent,
        can_stop: job.can_stop,
        ended: ended.map(|how| Ended {
            how,
            why: why(how, job.result.as_ref()),
            notes,
        }),
    })
}

fn why(how: How, result: Option<&AppResult>) -> Option<String> {
    let error = result.and_then(|result| result.error.as_ref());
    match how {
        How::Done => None,
        How::CalledOff => error.map(|_| "The answer was no, so nothing was changed.".into()),
        How::Failed => Some(error.map_or_else(|| NOT_DONE.into(), what_failed)),
        How::CutShort => Some("It was cut short before it was done. Try it again.".into()),
    }
}

fn what_failed(error: &ActionError) -> String {
    let (message, is_partly_gone) = match error.message.strip_suffix(ROOT_PART_IS_DONE) {
        Some(message) => (message, true),
        None => (error.message.as_str(), false),
    };
    let is_out_of_reach = error.kind == ErrorKind::Unavailable && message.contains("://");
    let why = if message.contains(WHOSE_IS_UNKNOWN) {
        NOT_TO_THE_TRASH.into()
    } else {
        said(message, if is_out_of_reach { OUT_OF_REACH } else { NOT_DONE })
    };
    if is_partly_gone {
        format!("{PARTLY_GONE} {why}")
    } else {
        why
    }
}

fn subject(request: &JobRequest) -> Option<(ItemId, Doing)> {
    let package = |packages: &[String]| packages.first().cloned().map(ItemId::Package);
    Some(match request {
        JobRequest::Install { name, .. } => (ItemId::App(name.clone()), Doing::Install),
        JobRequest::Update { name } => (ItemId::App(name.clone()), Doing::Update),
        JobRequest::Remove { name, .. } => (ItemId::App(name.clone()), Doing::Remove),
        JobRequest::InstallPackages { packages } => (package(packages)?, Doing::Install),
        JobRequest::RemovePackages { packages } => (package(packages)?, Doing::Remove),
        JobRequest::UpdateEverything { .. } | JobRequest::AddWebsite { .. } => return None,
    })
}

/// What a step does while it runs.
pub const fn stage(step: StepName) -> &'static str {
    match step {
        StepName::Look => "Looking it up",
        StepName::Ask => "Waiting for your yes",
        StepName::Snapshot => "Taking a snapshot",
        StepName::Download => "Downloading",
        StepName::Install => "Installing",
        StepName::SetUp => "Setting up",
        StepName::Remove => "Removing",
        StepName::System => "Updating the system",
        StepName::Apps => "Updating apps",
        StepName::CleanUp => "Cleaning up",
    }
}

fn notes(name: &str, title: &str, log: &str) -> Vec<String> {
    let is_of_it = |line: &str, what: &str| line.strip_suffix(what) == Some(name);
    let note = |line: &str| {
        if is_of_it(line, OWN_STILL_RUN) {
            return Some(format!("{title} keeps running until you close it or restart."));
        }
        if is_of_it(line, RUNS_ITS_OLD_VERSION) {
            return Some(format!("{title} is still running its old version. {OPEN_IT_AGAIN}"));
        }
        let line = line.strip_prefix("crowbar vendor-apps: ")?;
        if line.contains(LOST_A_PACKAGE) {
            Some(line.to_owned())
        } else {
            line.contains(WHOSE_IS_UNKNOWN).then(|| why_it_stays(line).to_owned())
        }
    };
    log.lines().filter_map(note).collect()
}

/// Why what an app keeps stays, whatever the person would like.
pub(super) fn why_it_stays(error: &str) -> &'static str {
    if error.contains(WHOSE_IS_UNKNOWN) {
        "Its settings and data stay in your home folder. It isn't known whether another app uses them too."
    } else {
        "Its settings and data stay in your home folder. They can't be moved to the Trash right now."
    }
}

/// The first line of a program's words, or `fallback` for none and for one
/// that holds an address.
pub fn said(words: &str, fallback: &str) -> String {
    words
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.contains("://"))
        .unwrap_or(fallback)
        .to_owned()
}

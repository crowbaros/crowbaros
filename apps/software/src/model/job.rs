// SPDX-License-Identifier: MIT

use super::address::{host, label};
use super::failure::{DISK_IS_FULL, of_an_install, of_the_system, printed, said};
use super::item::{AppItem, ItemId};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::{AppOutcome, AppResult, Job, JobRequest, JobState, NextStep, Step, StepName, StepState};
use crowbar_actions::root_helper::without_its_batch;
use crowbar_actions::vendor_apps::{
    A_PART_IS_OLD, LOST_A_PACKAGE, OWN_STILL_RUN, ROOT_PART_IS_DONE, RUNS_ITS_OLD_VERSION, SETUP_IS_LEFT,
    WHOSE_IS_UNKNOWN,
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
    /// The step that the app it installed leaves to the person.
    pub next: Option<NextStep>,
}

impl JobView {
    /// The removal of `item` before its job is there, which nothing can stop
    /// yet.
    pub fn of_a_removal(item: &AppItem) -> Self {
        Self::before_it_is_there(item.id.clone(), item.label(), Doing::Remove)
    }

    /// The website at `address` before the job that adds it is there.
    pub fn of_a_website(address: &str, name: &str) -> Self {
        let item = ItemId::Website(address.to_owned());
        Self::before_it_is_there(item, label(name, address), Doing::Add)
    }

    fn before_it_is_there(item: ItemId, name: String, doing: Doing) -> Self {
        let Underway { stage, percent } = Underway::of(&[]);
        Self {
            job: String::new(),
            item,
            name,
            doing,
            stage,
            percent,
            can_stop: false,
            ended: None,
            next: None,
        }
    }

    /// What it does, as a screen reader names it: `Installing Spotify`.
    pub fn title(&self) -> String {
        format!("{} {}", self.doing.words(), self.name)
    }

    /// The name of the website it adds, and apart from it the host, which no
    /// name can pass for.
    pub fn website(&self) -> Option<(&str, String)> {
        let ItemId::Website(address) = &self.item else {
            return None;
        };
        let host = host(address);
        let name = self.name.strip_suffix(&format!(" ({host})")).unwrap_or(&self.name);
        Some((name, host))
    }

    /// The same job where it was cut short on a disk that is full, which keeps
    /// it from writing how it ended.
    pub fn for_want_of_room(mut self) -> Self {
        if let Some(ended) = &mut self.ended {
            ended.why = Some(DISK_IS_FULL.into());
        }
        self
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
    /// The install of a website by its address.
    Add,
    Install,
    Update,
    Remove,
}

impl Doing {
    pub const fn words(self) -> &'static str {
        match self {
            Self::Add => "Adding",
            Self::Install => "Installing",
            Self::Update => "Updating",
            Self::Remove => "Removing",
        }
    }
}

const NOT_DONE: &str = "It couldn't be done.";
const SEE_DETAILS: &str = "It couldn't be done. What went wrong is under Details.";
const NEVER_ARRIVED: [&str; 4] = ["cannot fetch ", "cannot read ", " broke off: ", " answered with "];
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
    /// What the job printed and the error it ended with, for a job that failed.
    pub printed: Option<String>,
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
/// show of it: once the machine has restarted, only that it was cut short.
/// `log` is what it printed.
pub fn view(job: &Job<AppResult>, state: JobState, log: &str) -> Option<JobView> {
    let ended_before_a_restart = job.result.is_some() && job.is_of_an_earlier_boot();
    if job.seen || state == JobState::None || ended_before_a_restart {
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
        name: match &item {
            ItemId::Website(address) => label(&job.title, address),
            ItemId::App(_) | ItemId::Package(_) => job.title.clone(),
        },
        item,
        doing,
        stage,
        percent,
        can_stop: job.can_stop,
        ended: ended.map(|how| Ended {
            how,
            why: why(doing, how, job.result.as_ref()),
            notes,
            printed: printed_by(how, job.result.as_ref(), log),
        }),
        next: job.result.as_ref().and_then(|result| result.next.clone()),
    })
}

fn why(doing: Doing, how: How, result: Option<&AppResult>) -> Option<String> {
    let error = result.and_then(|result| result.error.as_ref());
    match how {
        How::Done => None,
        How::CalledOff => error.map(|_| "The answer was no, so nothing was changed.".into()),
        How::Failed => Some(error.map_or_else(|| NOT_DONE.into(), |error| what_failed(doing, error))),
        How::CutShort => Some("It was cut short before it was done. Try it again.".into()),
    }
}

fn what_failed(doing: Doing, error: &ActionError) -> String {
    let of_xbps = |message: &str| match doing {
        Doing::Install | Doing::Update => of_an_install(message),
        Doing::Add | Doing::Remove => of_the_system(message).map(str::to_owned),
    };
    let (message, is_partly_gone) = match error.message.strip_suffix(ROOT_PART_IS_DONE) {
        Some(message) => (message, true),
        None => (error.message.as_str(), false),
    };
    let message = without_its_batch(message.strip_suffix(SETUP_IS_LEFT).unwrap_or(message).trim_end());
    let why = if message.contains(WHOSE_IS_UNKNOWN) {
        NOT_TO_THE_TRASH.into()
    } else if let Some(why) = of_xbps(message) {
        why
    } else if message.trim().is_empty() {
        NOT_DONE.into()
    } else if message.contains("://") && NEVER_ARRIVED.iter().any(|sign| message.contains(sign)) {
        OUT_OF_REACH.into()
    } else {
        said(message, SEE_DETAILS)
    };
    if is_partly_gone {
        format!("{PARTLY_GONE} {why}")
    } else {
        why
    }
}

fn printed_by(how: How, result: Option<&AppResult>, log: &str) -> Option<String> {
    if matches!(how, How::Done | How::CalledOff) {
        return None;
    }
    let error = result.and_then(|result| result.error.as_ref());
    let error = error.map_or("", |error| error.message.trim());
    let without_its_program = error.split_once("): ").map_or(error, |(_, said)| said);
    let is_there = log.contains(without_its_program);
    let all: Vec<&str> = [log.trim(), if is_there { "" } else { error }]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    Some(printed(&all.join("\n"))).filter(|all| !all.is_empty())
}

fn subject(request: &JobRequest) -> Option<(ItemId, Doing)> {
    let package = |packages: &[String]| packages.first().cloned().map(ItemId::Package);
    Some(match request {
        JobRequest::Install { name, .. } => (ItemId::App(name.clone()), Doing::Install),
        JobRequest::Update { name } => (ItemId::App(name.clone()), Doing::Update),
        JobRequest::Remove { name, .. } => (ItemId::App(name.clone()), Doing::Remove),
        JobRequest::InstallPackages { packages } => (package(packages)?, Doing::Install),
        JobRequest::RemovePackages { packages } => (package(packages)?, Doing::Remove),
        JobRequest::AddWebsite { address, .. } => (ItemId::Website(address.clone()), Doing::Add),
        JobRequest::UpdateEverything { .. } => return None,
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
        if is_of_it(line, A_PART_IS_OLD) {
            return Some(format!("{title}{A_PART_IS_OLD}"));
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

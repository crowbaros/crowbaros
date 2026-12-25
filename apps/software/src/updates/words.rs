// SPDX-License-Identifier: MIT

use crate::diagnostic;
use chrono::{DateTime, Local};
use crowbar_actions::job::{Step, StepName, StepState};
use crowbar_actions::software::updates::{
    CleanedUp, FailedKind, NoSnapshot, NoSnapshotReason, NotUpdated, RestartReason, UpdateOutcome, UpdateResult,
    UpdateSource, UpdatesFound, cleaned_words, listed,
};
use crowbar_actions::time_format::clock;
use crowbar_actions::vendor_apps::VendorAppCheckStatus;
use crowbar_ui::file_size;
use std::time::{Duration, UNIX_EPOCH};

const LOG_SHOWN: usize = 16_384;
pub(super) const SNAPSHOT_FIRST: &str =
    "A snapshot of your system is taken first, so you can go back if something breaks. The last 3 are kept.";
pub(super) const APPS_ALONE: &str = "These apps are in your home folder, which no snapshot holds. One is taken first only when an app needs a system package.";

fn local(at: u64) -> DateTime<Local> {
    (UNIX_EPOCH + Duration::from_secs(at)).into()
}

pub(super) fn time(at: u64, cx: &gpui::App) -> String {
    clock(crowbar_ui::time_format::current(cx), &local(at))
}

pub(super) fn day_and_time(at: u64, cx: &gpui::App) -> String {
    let (then, today) = (local(at), Local::now());
    let time = time(at, cx);
    if then.date_naive() == today.date_naive() {
        format!("today at {time}")
    } else {
        format!("{} at {time}", then.format("%b %-d"))
    }
}

fn updates(count: usize) -> String {
    if count == 1 {
        "1 update".into()
    } else {
        format!("{count} updates")
    }
}

pub(super) fn result_words(result: &UpdateResult, cx: &gpui::App) -> String {
    let (done, failed) = (result.updated.len(), result.failed.len());
    let at = time(result.finished_at, cx);
    match (done, failed) {
        (0, 0) if result.outcome == UpdateOutcome::NothingToDo => format!("Everything was up to date at {at}"),
        (0, 0) => format!("The update ended at {at} and brought nothing new"),
        (0, _) => format!("Tried at {at}"),
        (_, 0) => format!("{} at {at}", updates(done)),
        _ => format!("{done} of {} done at {at}", done + failed),
    }
}

pub(super) fn snapshot_words(changed: Option<Option<usize>>) -> String {
    match changed {
        Some(None) => "Before an update that stopped partway".into(),
        Some(Some(0)) => "Before an update that brought nothing new".into(),
        Some(Some(changed)) => format!("Before {}", updates(changed)),
        None => "Before an update".into(),
    }
}

pub(super) fn restart_words(reasons: &[RestartReason]) -> String {
    let what: Vec<_> = reasons
        .iter()
        .map(|reason| match reason {
            RestartReason::Kernel => "Linux kernel",
            RestartReason::GraphicsDriver => "graphics driver",
            RestartReason::CoreLibrary => "system library",
        })
        .collect();
    format!(
        "The new {} {} with the next restart. Save your work first.",
        listed(&what),
        if what.len() == 1 { "starts" } else { "start" }
    )
}

pub(super) fn from_to(from: Option<&str>, to: Option<&str>) -> String {
    match (from, to) {
        (Some(from), Some(to)) => format!("{from} → {to}"),
        (None, Some(to)) => format!("{to}, new"),
        (_, None) => "No longer needed".into(),
    }
}

pub(super) fn step_words(step: StepName, state: StepState) -> &'static str {
    let done = state == StepState::Done;
    match step {
        StepName::Snapshot if done => "Took a snapshot",
        StepName::Snapshot => "Taking a snapshot",
        StepName::Download if done => "Downloaded",
        StepName::Download => "Downloading",
        StepName::System if done => "Updated the system",
        StepName::System => "Updating the system",
        StepName::Apps if done => "Updated apps",
        StepName::Apps => "Updating apps",
        StepName::CleanUp if done => "Cleaned up",
        StepName::CleanUp => "Cleaning up",
        StepName::Look => "Looking for updates",
        StepName::Ask => "Waiting for your yes",
        StepName::Install => "Installing",
        StepName::SetUp => "Setting up",
        StepName::Remove => "Removing",
    }
}

pub(super) fn how_far(step: &Step, cx: &gpui::App) -> String {
    let amount = |done: u64, total: u64| match (step.step, step.state) {
        (StepName::Download, StepState::Done) => file_size(total),
        (StepName::Download, _) => format!("{} of {}", file_size(done), file_size(total)),
        (_, StepState::Done) => format!("{total}"),
        _ => format!("{done} of {total}"),
    };
    match (step.state, step.done.zip(step.total)) {
        (StepState::Waiting, _) => String::new(),
        (StepState::Skipped, _) => "Not needed".into(),
        (StepState::Failed, _) => "Failed".into(),
        (_, Some((done, total))) if total > 0 => amount(done, total),
        (StepState::Done, _) if step.step == StepName::Snapshot => step.at.map_or_default(|at| time(at, cx)),
        _ => String::new(),
    }
}

pub(super) fn no_snapshot_words(why: &NoSnapshot) -> (&'static str, String) {
    let title = match why.reason {
        NoSnapshotReason::RestorePending => "A restart is waiting",
        NoSnapshotReason::LimitReached => "There are too many snapshots",
        NoSnapshotReason::Unsupported => "This system keeps no snapshots",
        NoSnapshotReason::DiskAlmostFull => "The disk is almost full",
        NoSnapshotReason::Failed => "The snapshot failed",
    };
    let reason = match (why.free, why.needed) {
        (Some(free), Some(needed)) => format!(
            "{} is free. The update needs about {}, including the snapshot.",
            file_size(free),
            file_size(needed)
        ),
        _ if why.message.starts_with('/') => "What the system said is under Details.".into(),
        _ => sentence(&diagnostic(&why.message, "The system gave no reason.")),
    };
    let words = match why.reason {
        NoSnapshotReason::RestorePending => reason,
        _ => format!("{reason} Without one, you can't go back if an update breaks something."),
    };
    (title, words)
}

fn sentence(words: &str) -> String {
    let end = if words.ends_with(['.', '!', '?']) { "" } else { "." };
    format!("{words}{end}")
}

pub(super) fn not_updated_words(failed: &NotUpdated) -> (String, String, String) {
    let name = failed.shown();
    let raw = failed.message.starts_with('/');
    let said = |fallback| diagnostic(&failed.message, fallback);
    let out_of_reach = "It could not be reached. The version you have still works.";
    let (title, again, why) = match failed.kind {
        FailedKind::App => (
            format!("{name} wasn't updated"),
            format!("Try {name} again"),
            said(out_of_reach),
        ),
        FailedKind::System => (
            "Not every system package was updated".into(),
            "Try the system again".into(),
            if raw {
                "Some are still at their old version. What XBPS said is under Details.".into()
            } else {
                said(out_of_reach)
            },
        ),
        FailedKind::UncheckedVoid => (
            "The system's packages were not checked".into(),
            "Try the system again".into(),
            if raw {
                "XBPS could not look for updates, so none was installed. What it said is under Details.".into()
            } else {
                said("Void could not be reached, so none was updated.")
            },
        ),
        FailedKind::UncheckedVendors => (
            "Vendor apps were not checked".into(),
            "Try vendor apps again".into(),
            said("Their updates could not be looked up, so none was updated."),
        ),
    };
    (title, again, why)
}

pub(super) fn cleaned_up_words(cleaned: &CleanedUp) -> Option<(String, String)> {
    let left = "What could not be removed is under Details.";
    match cleaned_words(cleaned) {
        Some(what) => {
            let title = format!("Cleaned up {}", file_size(cleaned.bytes));
            let what = capitalized(&what);
            let what = if cleaned.problems.is_empty() {
                what
            } else {
                format!("{what}. {left}")
            };
            Some((title, what))
        }
        None => (!cleaned.problems.is_empty()).then(|| ("Not everything was cleaned up".into(), left.into())),
    }
}

pub(super) fn capitalized(words: &str) -> String {
    let mut letters = words.chars();
    letters
        .next()
        .map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

pub(super) fn not_looked_up(found: &UpdatesFound) -> Vec<String> {
    let sides = found.problems.iter().map(|problem| match problem.source {
        UpdateSource::Void => "Void packages".to_string(),
        UpdateSource::Vendors => "vendor apps".to_string(),
    });
    let apps = found
        .apps
        .iter()
        .filter(|app| {
            matches!(
                app.status,
                VendorAppCheckStatus::Unreachable | VendorAppCheckStatus::Failed
            )
        })
        .map(|app| app.label.clone());
    sides.chain(apps).collect()
}

pub(super) fn shown_log(log: &str) -> String {
    let plain: String = log
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect();
    let mut from = plain.len().saturating_sub(LOG_SHOWN);
    while !plain.is_char_boundary(from) {
        from += 1;
    }
    plain[from..].to_string()
}

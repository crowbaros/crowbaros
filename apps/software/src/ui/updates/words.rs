// SPDX-License-Identifier: MIT

use chrono::{DateTime, Local};
use crowbar_actions::job::{Step, StepName, StepState};
use crowbar_actions::software::PendingPackage;
use crowbar_actions::software::updates::{
    CleanedUp, FailedKind, NoSnapshot, NoSnapshotReason, NotUpdated, RestartReason, UpdateOutcome, UpdateResult,
    UpdateSource, UpdatesFound, cleaned_words, listed,
};
use crowbar_actions::text::size as file_size;
use crowbar_actions::time_format::clock;
use crowbar_actions::vendor_apps::{VendorAppCheckItem, VendorAppCheckStatus};
use crowbar_ui::Icon;
use crowbaros_software::model::failure::{of_the_system, why as diagnostic};
use crowbaros_software::model::job::stage;
use crowbaros_software::model::page::LOOK_OVER;
use crowbaros_software::model::version::version_in;
use std::time::{Duration, UNIX_EPOCH};

const NAMED_ALONE: usize = 3;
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
        (0, 0) if result.outcome == UpdateOutcome::NothingToDo => {
            let everything = if result.alone.is_empty() {
                "Everything"
            } else {
                "Everything else"
            };
            format!("{everything} was up to date at {at}")
        }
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
        (Some(from), Some(to)) if from == to => format!("New files for {to}"),
        (Some(from), Some(to)) => format!("{from} → {to}"),
        (None, Some(to)) => format!("{to}, new"),
        (_, None) => "No longer needed".into(),
    }
}

fn versions(app: &VendorAppCheckItem) -> String {
    from_to(
        app.version.as_deref().map(version_in),
        app.release.as_deref().map(version_in),
    )
}

pub(super) fn alone_words(app: &VendorAppCheckItem) -> String {
    let why = app.message.as_deref().unwrap_or_default();
    format!("{}. {why}", versions(app))
}

pub(super) fn app_words(app: &VendorAppCheckItem) -> String {
    if app.running.is_empty() {
        versions(app)
    } else {
        "Running now. Reopen it afterwards.".into()
    }
}

pub(super) fn held_words(app: &VendorAppCheckItem) -> String {
    let why = app.message.as_deref().unwrap_or_default();
    diagnostic(why, "No update takes it until you install it again.")
}

pub(super) fn up_to_date_words(last: Option<u64>, cx: &gpui::App) -> String {
    let more = "An icon in the bar tells you when there is more.";
    match last {
        Some(at) => format!("Last updated {}. {more}", day_and_time(at, cx)),
        None => more.into(),
    }
}

pub(super) enum SystemPart<'a> {
    Package {
        icon: Icon,
        title: Option<&'static str>,
        under: String,
        package: &'a PendingPackage,
    },
    Rest {
        title: String,
        under: String,
        packages: Vec<&'a PendingPackage>,
    },
}

fn needs_a_restart(package: &PendingPackage) -> Option<(&'static str, Icon)> {
    let is_version = |rest: &str| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.');
    let name = package.name.as_str();
    if name.strip_prefix("linux").is_some_and(is_version) {
        Some(("Linux kernel", Icon::Settings))
    } else if name == "nvidia" || name.strip_prefix("nvidia").is_some_and(is_version) {
        Some(("NVIDIA graphics driver", Icon::Display))
    } else {
        None
    }
}

fn without_revisions(package: &PendingPackage) -> String {
    let plain = |version: &Option<String>| {
        let version = version.as_deref()?;
        Some(
            version
                .rsplit_once('_')
                .map_or(version, |(version, _)| version)
                .to_owned(),
        )
    };
    let (from, to) = (plain(&package.from), plain(&package.to));
    if from == to {
        from_to(package.from.as_deref(), package.to.as_deref())
    } else {
        from_to(from.as_deref(), to.as_deref())
    }
}

pub(super) fn system_parts(packages: &[PendingPackage]) -> Vec<SystemPart<'_>> {
    let mut parts = Vec::new();
    let mut rest = Vec::new();
    for package in packages {
        match needs_a_restart(package).filter(|_| package.to.is_some()) {
            Some((title, icon)) => parts.push(SystemPart::Package {
                icon,
                title: Some(title),
                under: format!("{} · Needs a restart", without_revisions(package)),
                package,
            }),
            None => rest.push(package),
        }
    }
    if rest.len() <= NAMED_ALONE {
        parts.extend(rest.into_iter().map(|package| SystemPart::Package {
            icon: Icon::Package,
            title: None,
            under: from_to(package.from.as_deref(), package.to.as_deref()),
            package,
        }));
        return parts;
    }
    let more = if parts.is_empty() { "" } else { "more " };
    let names: Vec<&str> = rest
        .iter()
        .take(NAMED_ALONE)
        .map(|package| package.name.as_str())
        .collect();
    let others = match rest.len() - NAMED_ALONE {
        1 => "1 other".to_owned(),
        others => format!("{others} others"),
    };
    parts.push(SystemPart::Rest {
        title: format!("{} {more}system packages", rest.len()),
        under: format!("{} and {others}", names.join(", ")),
        packages: rest,
    });
    parts
}

pub(super) fn step_words(step: StepName, state: StepState) -> &'static str {
    let done = state == StepState::Done;
    match step {
        StepName::Snapshot if done => "Took a snapshot",
        StepName::Download if done => "Downloaded",
        StepName::System if done => "Updated the system",
        StepName::Apps if done => "Updated apps",
        StepName::CleanUp if done => "Cleaned up",
        _ => stage(step),
    }
}

fn size_of_size(done: u64, total: u64) -> String {
    let (done, total) = (file_size(done), file_size(total));
    match (done.split_once(' '), total.split_once(' ')) {
        (Some((so_far, unit)), Some((_, whole))) if unit == whole => format!("{so_far} of {total}"),
        _ => format!("{done} of {total}"),
    }
}

pub(super) fn how_far(step: &Step, cx: &gpui::App) -> String {
    let amount = |done: u64, total: u64| match (step.step, step.state) {
        (StepName::Download, StepState::Done) => file_size(total),
        (StepName::Download, _) => size_of_size(done, total),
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
    let of_the_system = of_the_system(&failed.message);
    let said = |fallback| diagnostic(&failed.message, fallback);
    let out_of_reach = "It could not be reached. The version you have still works.";
    let (title, again, why) = match failed.kind {
        FailedKind::App => (
            format!("{name} wasn't updated"),
            format!("Try {name} again"),
            said(out_of_reach),
        ),
        FailedKind::Held => (
            format!("{name} wasn't updated"),
            format!("{LOOK_OVER} {name}"),
            said(out_of_reach),
        ),
        FailedKind::System => (
            "Not every system package was updated".into(),
            "Try the system again".into(),
            of_the_system.map_or_else(
                || said(out_of_reach),
                |why| format!("Some are still at their old version. {why}"),
            ),
        ),
        FailedKind::UncheckedVoid => (
            "The system's packages were not checked".into(),
            "Try the system again".into(),
            of_the_system.map_or_else(
                || said("Void could not be reached, so none was updated."),
                |why| format!("None was updated. {why}"),
            ),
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

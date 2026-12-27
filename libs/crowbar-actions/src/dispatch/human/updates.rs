// SPDX-License-Identifier: MIT

use crate::describe::ActionId;
use crate::job::{JobState, Step, StepName, StepState};
use crate::software::updates::{
    CleanedUp, FailedKind, HELD_BY_A_SNAPSHOT, UpdateOutcome, UpdateReport, UpdateResult, Updated, UpdatedKind,
    UpdatesFound, cleaned_words, listed,
};
use crate::text::size;
use crate::vendor_apps::{VendorAppCheckItem, VendorAppCheckStatus};
use crowbar_ipc::root_helper::RestartReason;
use serde_json::Value;

pub(super) fn format(id: ActionId, output: &Value) -> Option<String> {
    match id {
        ActionId::SoftwareCheck => serde_json::from_value(output.clone()).ok().map(|found| check(&found)),
        _ => serde_json::from_value(output.clone())
            .ok()
            .map(|answer| report(&answer)),
    }
}

fn from_to(name: &str, from: Option<&str>, to: Option<&str>) -> String {
    match (from, to) {
        (Some(from), Some(to)) if from == to => format!("  {name}  new files for {to}"),
        (Some(from), Some(to)) => format!("  {name}  {from} -> {to}"),
        (None, Some(to)) => format!("  {name}  {to}, new"),
        (_, None) => format!("  {name}  goes"),
    }
}

fn left_alone(app: &VendorAppCheckItem) -> String {
    let why = app.message.as_deref().unwrap_or_default();
    format!(
        "Not in an update of everything: {}: {why} Run: crowbar vendor-apps update {}",
        app.label, app.name
    )
}

fn check(found: &UpdatesFound) -> String {
    let mut lines = Vec::new();
    let apps: Vec<_> = found
        .apps
        .iter()
        .filter(|app| app.status == VendorAppCheckStatus::Available)
        .collect();
    let packages = found.packages.as_deref().unwrap_or_default();
    if !apps.is_empty() {
        lines.push("Apps:".to_string());
        lines.extend(
            apps.iter()
                .map(|app| from_to(&app.label, app.version.as_deref(), app.release.as_deref())),
        );
    }
    if !packages.is_empty() {
        lines.push("Void packages:".to_string());
        lines.extend(
            packages
                .iter()
                .map(|package| from_to(&package.name, package.from.as_deref(), package.to.as_deref())),
        );
    }
    lines.extend(found.apps.iter().filter(|app| app.is_updated_alone()).map(left_alone));
    if lines.is_empty() && found.problems.is_empty() {
        lines.push("Everything is up to date.".to_string());
    }
    lines.extend(
        found
            .problems
            .iter()
            .map(|problem| format!("Not checked: {}", problem.message)),
    );
    lines.extend(
        found
            .apps
            .iter()
            .filter(|app| {
                matches!(
                    app.status,
                    VendorAppCheckStatus::Unreachable | VendorAppCheckStatus::Failed | VendorAppCheckStatus::Held
                )
            })
            .map(|app| {
                format!(
                    "Not checked: {}: {}",
                    app.label,
                    app.message.as_deref().unwrap_or("no reason")
                )
            }),
    );
    lines.join("\n")
}

fn step_words(step: StepName) -> &'static str {
    match step {
        StepName::Look => "Looking for updates",
        StepName::Ask => "Waiting for the person's yes",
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

fn report(report: &UpdateReport) -> String {
    let Some(job) = &report.job else {
        return "There was no update of everything yet.".to_string();
    };
    if let Some(result) = &job.result {
        return finished(result, job.update.as_ref().and_then(|notes| notes.snapshot.as_deref()));
    }
    let back = job
        .update
        .as_ref()
        .and_then(|notes| notes.snapshot.as_ref())
        .map_or_default(|label| format!(" Go back to before it with: crowbar snapshots restore {label}"));
    let over = match report.state {
        JobState::Cancelled => "The last update was cancelled. Nothing was updated.".to_string(),
        JobState::Interrupted if job.ended_cleaning_up() => format!(
            "The last update stopped while it cleaned up. What could be updated is updated. The next update of Void packages cleans up the rest.{back}"
        ),
        JobState::Interrupted => format!("The last update stopped partway. Run it again to finish it.{back}"),
        _ => return under_way(report.state, &job.steps),
    };
    let restart = restart(job.restart_on_offer()).map_or_default(|words| format!("\n{words}"));
    over + &restart
}

fn under_way(state: JobState, steps: &[Step]) -> String {
    let running: Vec<_> = steps
        .iter()
        .filter(|step| step.state == StepState::Running)
        .map(|step| match step.done.zip(step.total).filter(|(_, total)| *total > 0) {
            Some((done, total)) => format!("{}, {} %", step_words(step.step), done.saturating_mul(100) / total),
            None => step_words(step.step).to_string(),
        })
        .collect();
    let now = match state {
        JobState::Looking => step_words(StepName::Look).to_string(),
        _ if running.is_empty() => "Updating".to_string(),
        _ => running.join(". "),
    };
    format!("{now}.\nFollow it with: crowbar software progress")
}

fn counted(updated: &[Updated], kind: UpdatedKind, one: &str, more: &str) -> Option<String> {
    match updated.iter().filter(|updated| updated.kind == kind).count() {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {more}")),
    }
}

fn restart(reasons: &[RestartReason]) -> Option<String> {
    let what: Vec<_> = reasons
        .iter()
        .map(|reason| match reason {
            RestartReason::Kernel => "the new kernel",
            RestartReason::GraphicsDriver => "the new graphics driver",
            RestartReason::CoreLibrary => "the new C library",
        })
        .collect();
    (!what.is_empty()).then(|| format!("Restart to use {}: crowbar power restart", listed(&what)))
}

fn cleaned_up(cleaned: &CleanedUp, has_snapshot: bool) -> impl Iterator<Item = String> {
    let went = cleaned_words(cleaned).map(|what| {
        let went = format!("Cleaned up {}: {what}.", size(cleaned.bytes));
        if has_snapshot {
            format!("{went} {HELD_BY_A_SNAPSHOT}")
        } else {
            went
        }
    });
    went.into_iter().chain(
        cleaned
            .problems
            .iter()
            .map(|problem| format!("Not cleaned up: {problem}")),
    )
}

fn finished(result: &UpdateResult, snapshot: Option<&str>) -> String {
    let mut lines = Vec::new();
    match result.outcome {
        UpdateOutcome::NothingToDo if result.failed.is_empty() => {
            let everything = if result.alone.is_empty() {
                "Everything"
            } else {
                "Everything else"
            };
            lines.push(format!("{everything} is up to date."));
        }
        UpdateOutcome::NothingToDo => lines.push("There was nothing to update.".to_string()),
        UpdateOutcome::Updated => {
            let counts: Vec<_> = [
                counted(&result.updated, UpdatedKind::App, "app", "apps"),
                counted(&result.updated, UpdatedKind::Package, "Void package", "Void packages"),
            ]
            .into_iter()
            .flatten()
            .collect();
            lines.push(if counts.is_empty() {
                "Nothing was updated.".to_string()
            } else {
                format!("Updated {}.", counts.join(" and "))
            });
            lines.extend(
                result
                    .updated
                    .iter()
                    .map(|updated| from_to(updated.shown(), updated.from.as_deref(), Some(&updated.to))),
            );
        }
        outcome => {
            let what = match outcome {
                UpdateOutcome::Failed => "The update failed.",
                _ => "Nothing was updated.",
            };
            lines.push(format!("{what} {}", result.message.as_deref().unwrap_or_default()));
        }
    }
    lines.extend(result.failed.iter().map(|failed| {
        let what = match failed.kind {
            FailedKind::App | FailedKind::Held | FailedKind::System => "Not updated",
            FailedKind::UncheckedVoid | FailedKind::UncheckedVendors => "Not checked",
        };
        format!("{what}: {}: {}", failed.shown(), failed.message)
    }));
    lines.extend(result.alone.iter().map(left_alone));
    lines.extend(
        result
            .reopen
            .iter()
            .map(|app| format!("Close and open {app} again to use its new version.")),
    );
    lines.extend(
        result
            .cleaned
            .iter()
            .flat_map(|cleaned| cleaned_up(cleaned, snapshot.is_some())),
    );
    lines.extend(restart(&result.restart));
    if let Some(label) = snapshot {
        lines.push(format!(
            "Go back to before this update with: crowbar snapshots restore {label}"
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::from_to;

    #[test]
    fn an_update_that_keeps_the_version_names_it_once() {
        for (from, to, told) in [
            ("8.1", "8.2", "  App  8.1 -> 8.2"),
            ("8.1", "8.1", "  App  new files for 8.1"),
        ] {
            assert_eq!(from_to("App", Some(from), Some(to)), told);
        }
    }
}

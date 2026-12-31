// SPDX-License-Identifier: MIT

use super::printable;
use crate::system_copy::{
    AppliedChanges, AppliedFileState, AppliedState, SystemCopyChangeKind, SystemCopyChanges, SystemCopyCreated,
    SystemCopyEnding, SystemCopyList, SystemCopyRan, SystemCopyRecords,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fmt::Write;

fn show<T: DeserializeOwned>(output: &Value, text: impl FnOnce(T) -> String) -> String {
    serde_json::from_value(output.clone())
        .map_or_else(|_| serde_json::to_string_pretty(output).unwrap_or_default(), text)
}

pub(super) fn created(output: &Value) -> String {
    show(output, |made: SystemCopyCreated| {
        let out = made.left_out;
        format!(
            "Made system copy {0} with {1} files, folders and links.\n\
             Left out {2} this account cannot read, {3} mounted, {4} special and {5} that cannot be shared.\n\
             Run a command in it with: crowbar system-copy run {0} -- <program>",
            made.id, made.holds, out.unreadable, out.mounted, out.special, out.not_shared
        )
    })
}

pub(super) fn list(output: &Value) -> String {
    show(output, |list: SystemCopyList| {
        if list.copies.is_empty() && list.unfinished.is_empty() {
            return "There are no system copies.".into();
        }
        let mut lines: Vec<_> = list
            .copies
            .iter()
            .map(|copy| {
                let whose = copy
                    .thread
                    .as_deref()
                    .map_or_else(|| "yours".to_owned(), |thread| format!("thread {}", printable(thread)));
                let created = copy.created.as_deref().unwrap_or("time unknown");
                let in_use = if copy.in_use { "  in use" } else { "" };
                let delegated = if copy.delegated { "  delegated experiment" } else { "" };
                format!("{}  {created}  {whose}{delegated}{in_use}", copy.id)
            })
            .collect();
        lines.extend(list.unfinished.iter().map(|id| {
            format!("{id}  not whole. Remove it, or see why it stays, with: crowbar system-copy discard {id}")
        }));
        lines.join("\n")
    })
}

pub(super) fn ran(output: &Value) -> String {
    show(output, |ran: SystemCopyRan| match (ran.ending, ran.exit_status) {
        (SystemCopyEnding::Exited, Some(status)) => format!("The command ended with exit status {status}."),
        (SystemCopyEnding::Exited, None) => "The command ended.".into(),
        (SystemCopyEnding::TimedOut, _) => "The command took too long and was ended.".into(),
    })
}

pub(super) fn changes(output: &Value) -> String {
    show(output, |found: SystemCopyChanges| {
        if found.can_be_applied + found.cannot_be_applied == 0 {
            return "Nothing changed in the system copy.".into();
        }
        let mut text = format!(
            "{} could be applied and {} could not. Nothing is applied.",
            found.can_be_applied, found.cannot_be_applied
        );
        for change in &found.changes {
            let what = match change.change {
                SystemCopyChangeKind::Added => "added",
                SystemCopyChangeKind::Changed => "changed",
                SystemCopyChangeKind::Removed => "removed",
            };
            let _ = write!(text, "\n{what:<8} {}", printable(&change.path));
            if let Some(holds) = change.holds {
                let _ = write!(text, " and {holds} in it");
            }
            if let Some(reason) = &change.reason {
                let _ = write!(text, "\n         {reason}");
            }
        }
        if let Some(next) = found.next {
            let _ = write!(text, "\nThere are more. Go on with --from {next}.");
        }
        let _ = write!(text, "\nDigest {}\nUse --json to read both sides.", found.digest);
        text
    })
}

fn files(paths: &[String]) -> String {
    let lines: Vec<_> = paths.iter().map(|path| format!("\n  {}", printable(path))).collect();
    lines.concat()
}

pub(super) fn applied(output: &Value) -> String {
    show(output, |changed: AppliedChanges| {
        format!(
            "Changed on the real system:{}\nTake it back with: crowbar system-copy undo {}",
            files(&changed.changed),
            changed.record
        )
    })
}

pub(super) fn undone(output: &Value) -> String {
    show(output, |changed: AppliedChanges| {
        let left = if changed.left.is_empty() {
            String::new()
        } else {
            format!(
                "\nLeft alone, since something else changed them:{}",
                files(&changed.left)
            )
        };
        format!(
            "Back as they were:{}{left}\nTake this back with: crowbar system-copy undo {}",
            files(&changed.changed),
            changed.record
        )
    })
}

pub(super) fn records(output: &Value) -> String {
    show(output, |kept: SystemCopyRecords| {
        if kept.records.is_empty() {
            return "Nothing was applied from a system copy.".into();
        }
        let mut lines = Vec::new();
        for record in &kept.records {
            let state = match record.state {
                AppliedState::Applying => "being applied",
                AppliedState::Applied => "applied",
                AppliedState::Partial => "applied in part",
                AppliedState::NotApplied => "not applied",
                AppliedState::Undone => "undone",
            };
            let whose = record
                .thread
                .as_deref()
                .map_or_else(|| "yours".to_owned(), |thread| format!("thread {}", printable(thread)));
            let undoes = record
                .undoes
                .as_deref()
                .map_or_else(String::new, |undone| format!("  undo of {undone}"));
            lines.push(format!(
                "{}  {}  {whose}  {state}{undoes}",
                record.record, record.created
            ));
            for file in &record.files {
                let state = match file.state {
                    AppliedFileState::Waiting => "waiting",
                    AppliedFileState::Applied => "applied",
                    AppliedFileState::NotApplied => "not applied",
                    AppliedFileState::Undone => "undone",
                    AppliedFileState::ChangedSince => "changed since",
                };
                lines.push(format!("  {state:<13} {}", printable(&file.path)));
            }
        }
        lines.join("\n")
    })
}

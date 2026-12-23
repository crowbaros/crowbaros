// SPDX-License-Identifier: MIT

use super::printable;
use crate::system_copy::{
    SystemCopyChangeKind, SystemCopyChanges, SystemCopyCreated, SystemCopyEnding, SystemCopyList, SystemCopyRan,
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
                format!("{}  {created}  {whose}{in_use}", copy.id)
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

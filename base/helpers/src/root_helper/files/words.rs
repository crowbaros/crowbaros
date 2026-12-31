//! What the ask shows of an act that changes files: first every file and what
//! happens to it, then every line that goes or comes, worked out from the
//! bytes that will be written.
//!
//! Fulcrum takes [`MAX_ROWS`] rows in one act of a list. All the files fit in
//! one, and a file with more lines goes on in another.

use super::edits::Edit;
use super::lines::{self, ChangedLine};
use crate::root_helper::quote::quote_in_order;
use crowbar_ipc::root_helper::{ActRow, ActWords, AskAct, BatchWords, MAX_APPLIED_FILES};

/// Most rows Fulcrum takes in one act of a list.
pub(super) const MAX_ROWS: usize = 16;
const _: () = assert!(MAX_APPLIED_FILES <= MAX_ROWS);

const APPLIED: &str = "The files change now. Programs may use them at once or when they next start. An undo gives back the files, not what a running program did with them.";
const UNDONE: &str = "The files go back now. Programs may use them at once or when they next start. What a running program did with them stays done.";
const LEFT: &str = "Something else changed these since, so they stay as they are.";

fn line_row(line: &ChangedLine) -> ActRow {
    let act = if line.added { "Adds" } else { "Removes" };
    let end = if line.ended { "" } else { ", no line break" };
    ActRow::machine(&format!("{act} line {}{end}", line.number), line.shown())
}

fn every_file(edits: &[Edit], sentence: &str) -> ActWords {
    let row = |edit: &Edit| {
        let act = match (&edit.before, &edit.after) {
            (None, _) => "Adds",
            (_, None) => "Removes",
            _ => "Changes",
        };
        ActRow::machine(act, quote_in_order(&edit.path))
    };
    ActWords {
        title: "What changes".to_owned(),
        sentence: Some(sentence.to_owned()),
        rows: edits.iter().map(row).collect(),
    }
}

fn sections(edit: &Edit) -> Vec<ActWords> {
    let mode = |held: &super::edits::Held| format!("{:04o}", held.mode);
    let (title, permissions) = match (&edit.before, &edit.after) {
        (None, Some(after)) => ("Add a file", Some(mode(after))),
        (Some(_), None) => ("Remove a file", None),
        (Some(before), Some(after)) if before.mode != after.mode => (
            "Change a file",
            Some(format!("{} becomes {}", mode(before), mode(after))),
        ),
        _ => ("Change a file", None),
    };
    let lines = lines::changed(edit.text_before(), edit.text_after(), usize::MAX).unwrap_or_default();
    let text = lines.is_empty().then(|| {
        let what = if edit.before.is_some() && edit.after.is_some() {
            "Stays the same"
        } else {
            "None. The file is empty."
        };
        ActRow::words("Text", what)
    });
    let mut rows = permissions
        .map(|permissions| ActRow::machine("Permissions", permissions))
        .into_iter()
        .chain(text)
        .chain(lines.iter().map(line_row))
        .peekable();
    let file = ActRow::machine("File", quote_in_order(&edit.path));
    let mut sections = Vec::new();
    while rows.peek().is_some() {
        let title = if sections.is_empty() {
            title.to_owned()
        } else {
            format!("{title}, continued")
        };
        let room = MAX_ROWS - 1;
        sections.push(ActWords {
            title,
            sentence: None,
            rows: std::iter::once(file.clone()).chain(rows.by_ref().take(room)).collect(),
        });
    }
    sections
}

/// The whole of an act on `edits`. `left` are the files an undo leaves alone.
pub(super) fn ask(edits: &[Edit], undo: bool, left: &[String], delegated_copy: Option<&str>) -> AskAct {
    let files = match edits.len() {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let (title, sentence) = if undo {
        (format!("Undo changes to {files} under /etc"), UNDONE)
    } else {
        (format!("Change {files} under /etc"), APPLIED)
    };
    let source = delegated_copy.map(|id| format!("From system copy {id}. {sentence}"));
    let mut acts = vec![every_file(edits, source.as_deref().unwrap_or(sentence))];
    if !left.is_empty() {
        acts.push(ActWords {
            title: "Leave these files".to_owned(),
            sentence: Some(LEFT.to_owned()),
            rows: left
                .iter()
                .map(|path| ActRow::machine("File", quote_in_order(path)))
                .collect(),
        });
    }
    acts.extend(edits.iter().flat_map(sections));
    AskAct::Batch(BatchWords {
        title,
        acts,
        require_person: delegated_copy.is_some(),
    })
}

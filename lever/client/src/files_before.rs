use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    ChangeKind, ClientRequest, PreviewRecoveryPoint, RecoveredFiles, RecoveryConflict, RecoveryFile, RecoveryOutcome,
    RecoveryPreview, RecoveryScope, Reply, RestoreRecoveryPoint,
};
use std::fmt::Write;
use std::io::Result;

fn why(conflict: Option<RecoveryConflict>) -> &'static str {
    match conflict {
        Some(RecoveryConflict::Unattributed) => {
            "Lever can’t tell who changed it: a command, you or another program could have"
        }
        Some(RecoveryConflict::Shared) => "another thread changed it during this turn",
        Some(RecoveryConflict::Interrupted) => "the turn never finished, so later edits can’t be told apart",
        Some(RecoveryConflict::ChangedSince) => "it changed in the same place since",
        Some(RecoveryConflict::NotKept) => "its earlier contents were not kept",
        Some(RecoveryConflict::Unavailable) => "it is ignored now, or can’t be read or replaced safely",
        None => "it conflicts",
    }
}

fn line(file: &RecoveryFile) -> String {
    let what = match (file.outcome, file.kind) {
        (RecoveryOutcome::Restores, ChangeKind::Added) => "remove".to_owned(),
        (RecoveryOutcome::Restores, ChangeKind::Deleted) => "bring back".to_owned(),
        (RecoveryOutcome::Restores, ChangeKind::Modified) => "put back".to_owned(),
        (RecoveryOutcome::KeepsLaterEdits, _) => "put back, keeping later edits".to_owned(),
        (RecoveryOutcome::Unchanged, _) => "nothing left to undo".to_owned(),
        (RecoveryOutcome::Conflict, _) => format!("stays: {}", why(file.conflict)),
    };
    let mut line = format!("  {}  {what}", plain(&file.path));
    if !file.threads.is_empty() {
        let _ = write!(line, " (also edited by {})", plain(&file.threads.join(", ")));
    }
    line
}

fn argument(value: &str) -> String {
    let value = plain(value);
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b)) {
        return value.into_owned();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn choice(thread: &str, turn: u64, scope: &RecoveryScope) -> String {
    let selection = match scope {
        RecoveryScope::Turn => turn.to_string(),
        RecoveryScope::Change { path, line } => {
            let line = line.map_or_default(|number| format!(" --line {number}"));
            format!("{turn} --file {}{line}", argument(path))
        }
        RecoveryScope::Group { group } => format!("--group {}", argument(group)),
        RecoveryScope::Task { task } => format!("--task {}", argument(task)),
        RecoveryScope::Thread => "--all-turns".to_owned(),
    };
    format!("crowbar-agent files-before {} {selection}", argument(thread))
}

fn label(scope: &RecoveryScope, turn: u64) -> String {
    match scope {
        RecoveryScope::Turn => format!("Turn {turn}"),
        RecoveryScope::Change { path, line } => {
            let line = line.map_or_default(|number| format!(" · line {number}"));
            format!("Turn {turn} · {}{line}", plain(path))
        }
        RecoveryScope::Task { task } => format!("Task {}", plain(task)),
        RecoveryScope::Group { group } => format!("Group {}", plain(group)),
        RecoveryScope::Thread => "Whole thread".to_owned(),
    }
}

fn describe(preview: &RecoveryPreview) -> String {
    let mut text = String::new();
    if preview.stale {
        text.push_str("The files changed since that preview. Nothing was changed. This is how it is now.\n");
    }
    let command = choice(&preview.thread, preview.turn, &preview.scope);
    let title = label(&preview.scope, preview.turn);
    let _ = write!(text, "{title} · {}", plain(&preview.thread));
    if !preview.scope.needs_turn() && preview.restore.is_none() {
        let unit = if preview.turns == 1 { "turn" } else { "turns" };
        let _ = write!(text, " · {} {unit} reviewed", preview.turns);
    }
    if let Some(restore) = &preview.restore {
        let _ = write!(text, " · take back restore {}", plain(restore));
    }
    let _ = writeln!(text, "\nFiles in {}", plain(&preview.folders.join(", ")));
    if preview.folders.len() > 1 {
        let _ = writeln!(text, "Paths start in {}", plain(&preview.base));
    }
    if preview.files.is_empty() {
        text.push_str("  No changed files to put back.\n");
    }
    for file in &preview.files {
        text.push_str(&line(file));
        text.push('\n');
        if !file.lines.is_empty() && matches!(preview.scope, RecoveryScope::Change { line: None, .. }) {
            let lines = file.lines.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
            let _ = writeln!(text, "  To review one change, add --line followed by one of {lines}");
        }
    }
    if preview.more > 0 {
        let _ = writeln!(text, "  and {} more outside this preview", preview.more);
    }
    if preview.incomplete {
        text.push_str("Some files could not be checked, so other changes may be missing here.\n");
    }
    if preview.not_covered_count > 0 {
        let _ = write!(text, "Not covered: {}", plain(&preview.not_covered.join(", ")));
        let more = preview.not_covered_count as usize - preview.not_covered.len();
        if more > 0 {
            let _ = write!(text, " and {more} more");
        }
        text.push('\n');
    }
    text.push_str(
        "Only the listed changes can go back. Other files, messages already sent and external effects stay.\n",
    );
    text.push_str("Ignored, generated and sensitive files, links and Git history are never covered.\n");
    if matches!(preview.scope, RecoveryScope::Turn) && preview.restore.is_none() && !preview.files.is_empty() {
        text.push_str("To review just one file, add --file PATH to the preview command.\n");
    }
    if preview.other_acts == 1 {
        text.push_str("The Agent ran 1 command or tool. File recovery cannot reverse its outside effects.\n");
    } else if preview.other_acts > 1 {
        let _ = writeln!(
            text,
            "The Agent ran {} commands or other tools. File recovery cannot reverse their outside effects.",
            preview.other_acts
        );
    }
    for effect in &preview.effects {
        let _ = writeln!(
            text,
            "  {} · turn {} · {}",
            plain(&effect.thread),
            effect.turn,
            plain(&effect.title)
        );
    }
    if preview.other_acts > preview.effects.len() as u32 && !preview.effects.is_empty() {
        let _ = writeln!(text, "  and {} more", preview.other_acts - preview.effects.len() as u32);
    }
    for restore in &preview.restores {
        let state = if restore.interrupted { ", stopped partway" } else { "" };
        let _ = writeln!(
            text,
            "Earlier restore {}  files: {}{state}",
            plain(&restore.id),
            restore.files
        );
        if restore.files > 0 {
            let _ = writeln!(text, "  Review with {command} --undo {}", argument(&restore.id));
        }
    }
    let undo = preview
        .restore
        .as_ref()
        .map_or_default(|restore| format!(" --undo {}", argument(restore)));
    let start = format!("{command}{undo}");
    let can_include = matches!(preview.scope, RecoveryScope::Turn)
        && preview
            .files
            .iter()
            .any(|file| file.conflict.is_some_and(RecoveryConflict::can_be_included));
    if preview.can_restore() {
        let _ = writeln!(
            text,
            "Put these back with {start} --restore {}",
            argument(&preview.digest)
        );
    }
    if can_include {
        text.push_str("To put back a file that stays because of who may have changed it, add --include FILE");
        if !preview.can_restore() {
            let _ = write!(text, " to: {start} --restore {}", argument(&preview.digest));
        }
        text.push('\n');
    }
    text
}

fn finished(done: &RecoveredFiles) -> String {
    let mut text = String::new();
    if done.restored.is_empty() {
        text.push_str("No files were put back.\n");
    }
    for path in &done.restored {
        let _ = writeln!(text, "Put back  {}", plain(path));
    }
    for path in &done.left {
        let _ = writeln!(
            text,
            "Left as it is, since it changed or could not be replaced  {}",
            plain(path)
        );
    }
    if let Some(restore) = &done.restore {
        let command = choice(&done.thread, done.turn, &done.scope);
        let _ = writeln!(
            text,
            "Review how to take this back with {command} --undo {}",
            argument(restore)
        );
    }
    text
}

fn show(reply: &Reply) -> Ended {
    match reply {
        Reply::RecoveryPreview(preview) => {
            print!("{}", describe(preview));
            if preview.stale { Ended::Failed } else { Ended::Done }
        }
        Reply::RecoveredFiles(done) => {
            print!("{}", finished(done));
            if done.left.is_empty() {
                Ended::Done
            } else {
                Ended::Failed
            }
        }
        reply => {
            refused(reply);
            Ended::Failed
        }
    }
}

pub(crate) fn preview(lever: &mut Connection, request: &PreviewRecoveryPoint) -> Result<Ended> {
    Ok(show(
        &lever.request(&ClientRequest::PreviewRecoveryPoint(request.clone()))?,
    ))
}

pub(crate) fn restore(lever: &mut Connection, request: &RestoreRecoveryPoint) -> Result<Ended> {
    Ok(show(
        &lever.request(&ClientRequest::RestoreRecoveryPoint(request.clone()))?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn preview(files: serde_json::Value) -> RecoveryPreview {
        serde_json::from_value(json!({
            "thread":"t-1","turn":3,"at":1,"folders":["/work/Book"],"base":"/work/Book","digest":"ab12","files":files
        }))
        .unwrap()
    }

    #[test]
    fn selective_undo_shows_the_same_selection_in_the_confirmation_and_the_receipt() {
        let mut seen = preview(json!([
            {"path":"chapter","kind":"modified","outcome":"keeps-later-edits"},
            {"path":"notes","kind":"added","outcome":"conflict","conflict":"unattributed"}
        ]));
        seen.turn = 0;
        seen.scope = RecoveryScope::Group { group: "g".into() };
        seen.turns = 2;
        seen.other_acts = 1;
        seen.effects = serde_json::from_value(json!([{"thread":"child","turn":1,"title":"Submit proof"}])).unwrap();
        let review = describe(&seen);
        for expected in [
            "Group g · t-1 · 2 turns",
            "files-before t-1 --group g --restore ab12",
            "keeping later edits",
            "notes  stays",
            "messages already sent",
            "The Agent ran 1 command or tool.",
            "child · turn 1 · Submit proof",
        ] {
            assert!(review.contains(expected), "{review}");
        }
        assert!(!review.contains("--include"), "{review}");
        let done: RecoveredFiles = serde_json::from_value(json!({
            "thread":"t-1","scope":seen.scope,"restore":"r","restored":["chapter"]
        }))
        .unwrap();
        assert!(finished(&done).contains("files-before t-1 --group g --undo r"));
        seen.scope = RecoveryScope::Change {
            path: "a '$(bad)".into(),
            line: Some(4),
        };
        seen.turn = 3;
        let line = describe(&seen);
        assert!(
            line.contains(r"files-before t-1 3 --file 'a '\''$(bad)' --line 4 --restore ab12"),
            "{line}"
        );
    }

    #[test]
    fn a_preview_says_what_goes_what_stays_and_offers_only_what_can_be_done() {
        let ready = json!({"path":"new.txt","kind":"added","outcome":"restores"});
        let unsure = json!({"path":"notes","kind":"modified","outcome":"conflict","conflict":"unattributed"});
        let changed =
            json!({"path":"plan","kind":"modified","outcome":"conflict","conflict":"changed-since","threads":["t-2"]});
        let text = describe(&preview(json!([ready, unsure, changed])));
        assert!(text.contains("  new.txt  remove\n"), "{text}");
        assert!(
            text.contains("  notes  stays: Lever can’t tell who changed it"),
            "{text}"
        );
        assert!(
            text.contains("  plan  stays: it changed in the same place since (also edited by t-2)\n"),
            "{text}"
        );
        assert!(
            text.contains("crowbar-agent files-before t-1 3 --restore ab12\n"),
            "{text}"
        );
        assert!(text.contains("--include FILE\n"), "{text}");
        let only_unsure = describe(&preview(json!([unsure])));
        assert!(only_unsure.contains("--include FILE to: crowbar-agent files-before t-1 3 --restore ab12"));
        let only_changed = describe(&preview(json!([changed])));
        assert!(!only_changed.contains("--restore"), "{only_changed}");
        let mut later = preview(json!([ready]));
        (later.stale, later.other_acts, later.incomplete) = (true, 2, true);
        (later.not_covered, later.not_covered_count) = (vec!["photo.raw".into()], 3);
        let text = describe(&later);
        assert!(
            text.starts_with("The files changed since that preview. Nothing was changed."),
            "{text}"
        );
        assert!(text.contains("Not covered: photo.raw and 2 more\n"), "{text}");
        assert!(text.contains("ran 2 commands or other tools"), "{text}");
        assert!(text.contains("other changes may be missing"), "{text}");
    }
}

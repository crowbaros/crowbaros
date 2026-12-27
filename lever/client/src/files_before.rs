use crate::connection::{Connection, plain};
use crate::ended::Ended;
use crate::render::refused;
use crowbar_protocol::lever::{
    ChangeKind, ClientRequest, PreviewRecoveryPoint, RecoveredFiles, RecoveryConflict, RecoveryFile, RecoveryOutcome,
    RecoveryPreview, Reply, RestoreRecoveryPoint,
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
        (RecoveryOutcome::Unchanged, _) => "already as it was".to_owned(),
        (RecoveryOutcome::Conflict, _) => format!("stays: {}", why(file.conflict)),
    };
    let mut line = format!("  {}  {what}", plain(&file.path));
    if !file.threads.is_empty() {
        let _ = write!(line, " (also edited by {})", plain(&file.threads.join(", ")));
    }
    line
}

fn describe(preview: &RecoveryPreview) -> String {
    let mut text = String::new();
    if preview.stale {
        text.push_str("The files changed since that preview. Nothing was changed. This is how it is now.\n");
    }
    let _ = writeln!(text, "Files in {}", plain(&preview.folders.join(", ")));
    if preview.files.is_empty() {
        text.push_str("  No changed files to put back.\n");
    }
    for file in &preview.files {
        text.push_str(&line(file));
        text.push('\n');
    }
    if preview.more > 0 {
        let _ = writeln!(
            text,
            "  and {} more, which another preview shows after this one",
            preview.more
        );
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
    text.push_str("Ignored, generated and sensitive files, links and Git history are never covered.\n");
    if preview.other_acts > 0 {
        let _ = writeln!(
            text,
            "This turn also ran {} commands or other tools. What they did outside these files stays, such as anything sent.",
            preview.other_acts
        );
    }
    for restore in &preview.restores {
        let state = if restore.interrupted { ", stopped partway" } else { "" };
        let _ = writeln!(
            text,
            "Earlier restore {}  files: {}{state}",
            plain(&restore.id),
            restore.files
        );
    }
    let undo = preview
        .restore
        .as_ref()
        .map_or_default(|restore| format!(" --undo {}", plain(restore)));
    let start = format!(
        "crowbar-agent files-before {} {}{undo}",
        plain(&preview.thread),
        preview.turn
    );
    let ready = |file: &RecoveryFile| {
        matches!(
            file.outcome,
            RecoveryOutcome::Restores | RecoveryOutcome::KeepsLaterEdits
        )
    };
    let choice = |file: &RecoveryFile| file.conflict.is_some_and(RecoveryConflict::can_be_included);
    if preview.files.iter().any(ready) {
        let _ = writeln!(text, "To put these back: {start} --restore {}", plain(&preview.digest));
    }
    if preview.files.iter().any(choice) {
        text.push_str("To put back a file that stays because of who may have changed it, add --include FILE");
        if !preview.files.iter().any(ready) {
            let _ = write!(text, " to: {start} --restore {}", plain(&preview.digest));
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
        let _ = writeln!(
            text,
            "To take this back: crowbar-agent files-before {} {} --undo {}",
            plain(&done.thread),
            done.turn,
            plain(restore)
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

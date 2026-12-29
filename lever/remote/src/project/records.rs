// SPDX-License-Identifier: MIT

use super::{local, wire};
use local::{NoteSource, ProjectScriptStatus as Status};

const OUTPUT: usize = 8 * 1024;

pub(crate) fn projects(list: &[local::ProjectSummary], archived: &[local::ProjectSummary]) -> Vec<wire::Project> {
    let row = |p: &local::ProjectSummary, archived| wire::Project {
        id: p.id.clone(),
        name: p.name.clone(),
        details: Some(wire::ProjectDetails {
            icon: p.icon.as_str().to_owned(),
            pinned: p.pinned,
            archived,
        }),
    };
    let open = list.iter().map(|p| row(p, false));
    open.chain(archived.iter().map(|p| row(p, true))).collect()
}

pub(crate) fn copy(copy: &local::ProjectCopy, unavailable: Option<String>) -> wire::ProjectCopy {
    wire::ProjectCopy {
        id: copy.id.clone(),
        branch: copy.git.as_ref().map(|git| git.branch.clone()),
        unavailable,
    }
}

pub(crate) fn action(script: local::ProjectScript, primary: &str) -> wire::Action {
    let here = script.folder.is_none_or(|folder| folder == primary);
    wire::Action {
        id: script.id,
        name: script.name,
        command: script.command,
        copy_setup: script.run_on_copy_create && here,
    }
}

pub(crate) fn note(note: &local::ProjectNote) -> wire::Note {
    let source = note.source.as_deref().map(|source| match NoteSource::parse(source) {
        Some(NoteSource::Passage(..) | NoteSource::Web(_)) => source,
        _ if source.starts_with('/') => source.rsplit('/').next().unwrap_or_default(),
        _ => source,
    });
    wire::Note {
        id: note.id.clone(),
        kind: note.kind.as_str().to_owned(),
        text: note.text.clone(),
        source: source.map(str::to_owned),
        source_unavailable: note.source_unavailable,
        from_agent: note.from_agent,
        updated: wire::SortKey(note.updated),
    }
}

pub(crate) fn count(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

pub(crate) fn archive_scope(preview: local::ProjectArchivePreview) -> wire::ArchiveScope {
    wire::ArchiveScope {
        threads: count(preview.threads),
        attached: count(preview.attached),
        working: count(preview.working),
        requests: count(preview.requests),
        queued: count(preview.queued),
        waits: count(preview.waits),
        schedules: count(preview.schedules),
        session_jobs: count(preview.session_jobs),
        actions: count(preview.actions),
        reports: count(preview.reports),
        windows: count(preview.windows),
        working_titles: preview.working_titles,
        attached_titles: preview.attached_titles,
    }
}

fn end(text: &str) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(OUTPUT))..]
}

pub(crate) fn run(run: &local::ProjectScriptRun, copy: Option<String>, diagnostic: Option<String>) -> wire::Run {
    let finished = run.status.finished();
    let output = |text: &str| if finished { end(text).to_owned() } else { String::new() };
    wire::Run {
        id: run.run_id.clone(),
        project: run.project.clone(),
        action: run.script_id.clone(),
        copy,
        status: match run.status {
            Status::Starting => wire::RunStatus::Starting,
            Status::Running => wire::RunStatus::Running,
            Status::Succeeded => wire::RunStatus::Succeeded,
            Status::Failed => wire::RunStatus::Failed,
            Status::Stopped => wire::RunStatus::Stopped,
            Status::TimedOut => wire::RunStatus::TimedOut,
        },
        elapsed_ms: u32::try_from(run.elapsed_ms).unwrap_or(u32::MAX),
        exit_code: run.exit_code,
        diagnostic,
        stdout: output(&run.stdout),
        stderr: output(&run.stderr),
        cut: finished
            && (run.stdout_truncated || run.stderr_truncated || run.stdout.len() > OUTPUT || run.stderr.len() > OUTPUT),
    }
}

#[cfg(test)]
mod tests;

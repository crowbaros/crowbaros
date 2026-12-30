use super::*;
use crowbar_protocol::lever::ProjectArchivePreview;

fn thread_item(thread: &ThreadSummary, proj: &ProjectFormState) -> ProjectItem {
    let place = if thread.moved_away {
        "Moved to a paired machine · Read only".to_owned()
    } else {
        display_folder_path(&thread.cwd, proj.browse_home.as_deref())
    };
    action(
        "reply",
        &rows::row_title_or_untitled(&thread.title),
        &place,
        ThreadAction::ArchivedThread(thread.thread.clone()),
    )
}

fn restore(proj: &ProjectFormState, id: &str) -> Option<ProjectItem> {
    let project = proj.archived(id)?;
    Some(action(
        "refresh",
        "Restore project",
        "Show its threads again. Leave work stopped and waits on hold.",
        ThreadAction::RestoreProject {
            project: id.into(),
            archive: project.archive.clone()?,
        },
    ))
}

pub(super) fn items(proj: &ProjectFormState, threads: &[ThreadSummary]) -> Vec<ProjectItem> {
    match &proj.panel {
        ProjectPanel::ReviewArchive { project, preview, .. } => {
            let mut items = vec![action(
                "reply",
                "Cancel",
                "Leave the project as it is",
                ThreadAction::CancelMakeProject,
            )];
            if let Some(review) = preview {
                items.push(action(
                    "folder",
                    "Archive project",
                    "Put the project and its threads in Archived",
                    ThreadAction::ConfirmProjectArchive {
                        project: project.clone(),
                        revision: review.revision.clone(),
                    },
                ));
            } else if proj.error.is_some() && proj.get(project).is_some() {
                items.push(action(
                    "refresh",
                    "Review again",
                    "Check the work in this project",
                    ThreadAction::PreviewProjectArchive(project.clone()),
                ));
            }
            items
        }
        ProjectPanel::Archived => proj
            .hidden
            .iter()
            .filter(|p| p.archive.is_some())
            .map(|p| {
                action(
                    crate::catalog::project_icon(&p.icon).name(),
                    &p.name,
                    &display_folder_path(&p.primary, proj.browse_home.as_deref()),
                    ThreadAction::ArchivedProject(p.id.clone()),
                )
            })
            .chain(
                threads
                    .iter()
                    .filter(|t| t.archived && !proj.thread_in_archive(t))
                    .map(|t| thread_item(t, proj)),
            )
            .collect(),
        ProjectPanel::ArchivedProject(id) => restore(proj, id)
            .into_iter()
            .chain(
                threads
                    .iter()
                    .filter(|t| t.archived && t.project.as_ref() == Some(id))
                    .map(|t| thread_item(t, proj)),
            )
            .collect(),
        ProjectPanel::ArchivedThread { thread, .. }
            if threads.iter().any(|row| row.thread == *thread && row.moved_away) =>
        {
            vec![action(
                "link",
                "Paired threads",
                "This archive is read only. Check the move on the original machine.",
                ThreadAction::PairedThreads,
            )]
        }
        ProjectPanel::ArchivedThread { project: Some(id), .. } => restore(proj, id).into_iter().collect(),
        ProjectPanel::ArchivedThread { thread, .. }
            if threads
                .iter()
                .any(|t| t.archived && t.thread == *thread && !proj.thread_in_archive(t)) =>
        {
            vec![action(
                "refresh",
                "Restore thread",
                "Show the thread without restarting work",
                ThreadAction::RestoreThread(thread.clone()),
            )]
        }
        _ => Vec::new(),
    }
}

fn count(n: usize, what: &str, names: &[String]) -> String {
    let total = format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    if names.is_empty() {
        return total;
    }
    let including = if names.len() < n { "including " } else { "" };
    format!("{total} ({including}{})", names.join(", "))
}

fn pair(a: (usize, &str, &[String]), b: (usize, &str, &[String])) -> Option<String> {
    let mut parts = [a, b]
        .into_iter()
        .filter(|(n, ..)| *n != 0)
        .map(|(n, what, names)| count(n, what, names));
    let first = parts.next()?;
    Some(match parts.next() {
        Some(second) => format!("{first} and {second}"),
        None => first,
    })
}

fn review_lines(review: &ProjectArchivePreview, home: Option<&str>) -> Vec<String> {
    let mut lines = vec![format!(
        "{} · {}",
        review.name,
        display_folder_path(&review.primary, home)
    )];
    lines.push(format!("Archive {}.", count(review.threads, "thread", &[])));
    if review.windows != 0 {
        lines.push(format!(
            "Ask {} to close first. If one stays open, nothing is archived.",
            count(review.windows, "open window", &review.window_names)
        ));
    }
    if review.attached != 0 {
        lines.push(format!(
            "Stop also applies to {} outside this project.",
            count(review.attached, "attached thread", &review.attached_titles)
        ));
    }
    if let Some(work) = pair(
        (review.working, "working thread", &review.working_titles),
        (review.actions, "running action", &[]),
    ) {
        lines.push(format!("Stop {work}."));
    }
    if review.session_jobs != 0 {
        lines.push(format!("End {}.", count(review.session_jobs, "Claude Code job", &[])));
    }
    if review.requests != 0 {
        lines.push(format!(
            "Withdraw {}.",
            count(review.requests, "request", &review.request_titles)
        ));
    }
    if let Some(dropped) = pair(
        (review.queued, "queued message", &[]),
        (review.reports, "pending report", &[]),
    ) {
        lines.push(format!("Drop {dropped}."));
    }
    if let Some(held) = pair(
        (review.waits, "wait", &review.wait_names),
        (review.schedules, "schedule", &review.schedule_names),
    ) {
        lines.push(format!("Hold {held} until you send another message in their thread."));
    }
    lines.push("Keep messages, drafts, notes, settings, files and copies. Shares and allowances end.".into());
    lines.push("Restore and Undo only show the project again. They can’t restart work, restore access or recall anything already sent.".into());
    lines
}

/// The archived thread on show and its messages, without the title that the
/// panel already shows.
pub(super) fn transcript(proj: &ProjectFormState) -> Option<(&str, &str)> {
    let ProjectPanel::ArchivedThread {
        thread,
        transcript: Some(text),
        ..
    } = &proj.panel
    else {
        return None;
    };
    let body = match text.split_once('\n') {
        Some((title, body)) if title.starts_with("# ") => body.trim_start(),
        _ => text,
    };
    Some((thread, body))
}

pub(super) fn summary(proj: &ProjectFormState, room: Pixels, p: Palette) -> Option<Stateful<Div>> {
    let lines = match &proj.panel {
        ProjectPanel::ReviewArchive {
            preview: Some(review), ..
        } => review_lines(review, proj.browse_home.as_deref()),
        ProjectPanel::ReviewArchive { preview: None, .. } if proj.error.is_none() => {
            vec!["Checking work in this project…".into()]
        }
        ProjectPanel::ArchivedProject(id) => {
            let project = proj.archived(id)?;
            vec![
                display_folder_path(&project.primary, proj.browse_home.as_deref()),
                "Threads archived separately stay in Archived. Restore doesn’t renew access or restart work.".into(),
            ]
        }
        ProjectPanel::ArchivedThread {
            transcript, project, ..
        } => {
            let mut lines = Vec::new();
            if let Some(p) = project.as_deref().and_then(|id| proj.archived(id)) {
                lines.push(format!(
                    "Restoring {} leaves separately archived threads in Archived.",
                    p.name
                ));
            }
            if transcript.is_none() && proj.error.is_none() {
                lines.push("Reading saved messages…".into());
            }
            lines
        }
        _ => return None,
    };
    if lines.is_empty() && transcript(proj).is_none() {
        return None;
    }
    let read = transcript(proj).map(|(_, text)| {
        let shown = lines.iter().map(String::as_str).chain([text]);
        shown.collect::<Vec<_>>().join("\n")
    });
    Some(
        summary_card("project-archive-summary", lines, room, p).when_some(read, StatefulInteractiveElement::aria_label),
    )
}

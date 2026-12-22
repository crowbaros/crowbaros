use super::*;
use crowbar_protocol::lever::ProjectArchivePreview;

fn thread_item(thread: &ThreadSummary, proj: &ProjectFormState) -> ProjectItem {
    action(
        "reply",
        &rows::row_title_or_untitled(&thread.title),
        &display_folder_path(&thread.cwd, proj.browse_home.as_deref()),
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

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn pair(a: usize, first: &str, b: usize, second: &str) -> Option<String> {
    match (a, b) {
        (0, 0) => None,
        (0, _) => Some(count(b, second)),
        (_, 0) => Some(count(a, first)),
        _ => Some(format!("{} and {}", count(a, first), count(b, second))),
    }
}

fn review_lines(review: &ProjectArchivePreview, home: Option<&str>) -> Vec<String> {
    let mut lines = vec![format!(
        "{} · {}",
        review.name,
        display_folder_path(&review.primary, home)
    )];
    lines.push(format!("Archive {}.", count(review.threads, "thread")));
    if review.attached != 0 {
        lines.push(format!(
            "Stop {} outside this project.",
            count(review.attached, "attached thread")
        ));
    }
    if let Some(work) = pair(review.working, "working thread", review.actions, "running action") {
        lines.push(format!("Stop {work}."));
    }
    if review.requests != 0 {
        lines.push(format!("Withdraw {}.", count(review.requests, "request")));
    }
    if let Some(dropped) = pair(review.queued, "queued message", review.reports, "pending report") {
        lines.push(format!("Drop {dropped}."));
    }
    if let Some(held) = pair(review.waits, "wait", review.schedules, "schedule") {
        lines.push(format!("Hold {held} until you send another message in their thread."));
    }
    lines.push("Keep messages, drafts, notes, settings, files and copies. Shares and allowances end.".into());
    lines.push("Restore and Undo only show the project again. They can’t restart work, restore access or recall anything already sent.".into());
    lines
}

pub(super) fn summary(proj: &ProjectFormState, p: Palette) -> Option<Stateful<Div>> {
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
            if let Some(text) = transcript {
                lines.push(text.to_string());
            } else if proj.error.is_none() {
                lines.push("Reading saved messages…".into());
            }
            lines
        }
        _ => return None,
    };
    Some(summary_card("project-archive-summary", lines, p))
}

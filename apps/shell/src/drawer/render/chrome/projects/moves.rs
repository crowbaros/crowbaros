use super::*;
use crowbar_protocol::lever::{FolderRecovery, ThreadLocation};

fn action(glyph: &'static str, name: &str, detail: &str, action: ThreadAction) -> ProjectItem {
    ProjectItem {
        glyph,
        name: name.into(),
        detail: detail.into(),
        folder_key: None,
        pick: Pick::Action(action),
    }
}

fn location(proj: &ProjectFormState, place: &ThreadLocation) -> String {
    let name = place
        .project
        .as_deref()
        .and_then(|id| proj.recoverable(id))
        .map_or_else(|| "No project".into(), |p| rows::project_name(p, &proj.saved));
    format!(
        "{name} · {}",
        display_folder_path(&place.cwd, proj.browse_home.as_deref())
    )
}

pub(super) fn items(proj: &ProjectFormState) -> Vec<ProjectItem> {
    match &proj.panel {
        ProjectPanel::ReviewMove { request, excerpt } => {
            let visibility = match (&request.from.project, &request.to.project) {
                (before, after) if before == after => "History stays available under the same rules.",
                (_, None) => "Other threads lose access to this history.",
                (None, Some(_)) => "Agents in the destination project can find and read this history.",
                _ => "Agents in the old project lose access. Agents in the new project can find and read this history.",
            };
            let fresh = if excerpt.is_some() {
                "Leave this thread here. Open a new draft with just the excerpt. Review it before sending."
            } else {
                "Leave this thread here. Select text before opening Move or paste an excerpt below."
            };
            vec![
                action(
                    "folder",
                    "Move conversation",
                    &format!("Keep this thread and its history. {visibility} Waits pause until your next message."),
                    ThreadAction::MoveConversation,
                ),
                action("plus", "Start fresh there", fresh, ThreadAction::StartFresh),
                ProjectItem {
                    glyph: "copy",
                    name: "Paste excerpt".into(),
                    detail: "Use only the text currently on the clipboard.".into(),
                    folder_key: None,
                    pick: Pick::Source("paste-excerpt"),
                },
            ]
        }
        ProjectPanel::Moved(request) => vec![
            action(
                "reply",
                "Undo move",
                &format!("Return to {}", location(proj, &request.from)),
                ThreadAction::UndoMove,
            ),
            action(
                "check",
                "Done",
                "Continue in the new location.",
                ThreadAction::CancelMakeProject,
            ),
        ],
        ProjectPanel::Recover { request, .. } => match &request.action {
            FolderRecovery::TryAgain => vec![
                action(
                    "search",
                    if proj.get(&request.project).is_none() {
                        "Restore project"
                    } else {
                        "Try again"
                    },
                    "Check the original folder without creating anything.",
                    ThreadAction::ConfirmRecovery,
                ),
                action(
                    "folder",
                    "Locate folder",
                    "Find the same folder after a move or rename.",
                    ThreadAction::BrowseRecovery { locate: true },
                ),
                action(
                    "folder-plus",
                    "Change folder",
                    "Choose a different existing folder and review the change.",
                    ThreadAction::BrowseRecovery { locate: false },
                ),
            ],
            FolderRecovery::Locate { .. } => vec![action(
                "check",
                "Use this location",
                "Keep this project and its history.",
                ThreadAction::ConfirmRecovery,
            )],
            FolderRecovery::Change { .. } => vec![action(
                "check",
                "Change folder",
                "Keep this project and use the selected folder for future work.",
                ThreadAction::ConfirmRecovery,
            )],
        },
        _ => Vec::new(),
    }
}

pub(super) fn title(panel: &ProjectPanel) -> Option<&'static str> {
    match panel {
        ProjectPanel::Move { .. } => Some("Move or start fresh in…"),
        ProjectPanel::ReviewMove { .. } => Some("Review destination"),
        ProjectPanel::Moved(_) => Some("Conversation moved"),
        ProjectPanel::Recover { request, .. } => Some(match request.action {
            FolderRecovery::TryAgain => "Recover project folder",
            FolderRecovery::Locate { .. } => "Review folder location",
            FolderRecovery::Change { .. } => "Review folder change",
        }),
        _ => None,
    }
}

pub(super) fn summary(proj: &ProjectFormState, p: Palette) -> Option<Stateful<Div>> {
    let path = |folder: &str| display_folder_path(folder, proj.browse_home.as_deref());
    let mut lines = Vec::new();
    match &proj.panel {
        ProjectPanel::ReviewMove { request, excerpt } => {
            lines.push(format!("From  {}", location(proj, &request.from)));
            lines.push(format!("To  {}", location(proj, &request.to)));
            lines.push("The next turn uses the destination folder, its instructions and access limits. Files stay in place. Shares and root access don’t transfer.".into());
            lines.push("Undo can’t recall history already read.".into());
            if let Some(text) = excerpt {
                lines.push(format!("Excerpt for a fresh thread\n{text}"));
            }
        }
        ProjectPanel::Moved(request) => {
            lines.push(location(proj, &request.to));
            lines.push("Undo restores the previous destination. It can’t recall history already read, restore allowances or replay work.".into());
        }
        ProjectPanel::Recover { request, .. } => {
            let owners: Vec<_> = std::iter::once(&request.project)
                .chain(&request.shared)
                .filter_map(|id| proj.recoverable(id))
                .cloned()
                .collect();
            let names = owners
                .iter()
                .map(|p| rows::project_name(p, &owners))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("{} · {}", names, path(&request.path)));
            match &request.action {
                FolderRecovery::TryAgain => lines.push("You can still read the saved conversations.".into()),
                FolderRecovery::Locate { path: next } | FolderRecovery::Change { path: next, .. } => {
                    if next == &request.path
                        && matches!(&request.action,FolderRecovery::Change{identity,..} if *identity!=request.identity)
                    {
                        lines.push("A different folder has replaced the original at this path.".into());
                    } else {
                        lines.push(format!("New location  {}", path(next)));
                    }
                    lines.push("Idle conversations in this folder keep their history and relative subfolders. The next turn uses the new location’s instructions and limits. Files stay in place. Waits pause, shares and root access end.".into());
                }
            }
        }
        _ => return None,
    }
    Some(
        div()
            .id("project-move-summary")
            .role(Role::Group)
            .aria_label(lines.join("\n"))
            .w_full()
            .max_h(px(226.))
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(lines.into_iter().enumerate().map(|(i, line)| {
                div()
                    .w_full()
                    .flex_none()
                    .text_size(p.interface.px(style::UI))
                    .line_height(p.interface.line(19.))
                    .text_color(rgb(if i < 2 { p.text } else { p.muted }))
                    .child(line)
            })),
    )
}

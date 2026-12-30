use super::*;
use agent::controller::{UndoAction, UndoView};
use crowbar_protocol::lever::{RecoveryConflict, RecoveryFile, RecoveryOutcome, RecoveryPreview, RecoveryScope};
use std::fmt::Write;

fn scope_name(state: &agent::AgentState, scope: &RecoveryScope, turn: u64) -> String {
    match scope {
        RecoveryScope::Turn => format!("Turn {turn}"),
        RecoveryScope::Thread => "Whole thread".to_owned(),
        RecoveryScope::Task { task } => state.tasks().find(|row| row.id == *task).map_or_else(
            || format!("Task {task}"),
            |row| format!("Turn {} · {}", row.turn, tasks::task_title(row)),
        ),
        RecoveryScope::Group { group } => state
            .tasks()
            .find(|row| row.group == *group)
            .and_then(|row| row.group_purpose.as_deref())
            .map_or_else(|| format!("Group {group}"), |title| format!("Group · {title}")),
        RecoveryScope::Change { path, line } => match line {
            Some(line) => format!("{path} · line {line}"),
            None => path.clone(),
        },
    }
}

fn result(file: &RecoveryFile, single_change: bool) -> &'static str {
    match file.outcome {
        RecoveryOutcome::Restores if single_change => "Undo only this change",
        RecoveryOutcome::Restores => match file.kind {
            ChangeKind::Added => "Remove the added file",
            ChangeKind::Deleted => "Bring back the deleted file",
            ChangeKind::Modified => "Put back the earlier contents",
        },
        RecoveryOutcome::KeepsLaterEdits => "Undo these changes and keep later edits",
        RecoveryOutcome::Unchanged => "Already as it was",
        RecoveryOutcome::Conflict => match file.conflict {
            Some(RecoveryConflict::ChangedSince) => "Stays · the edits overlap",
            Some(RecoveryConflict::Shared) => "Stays · another thread changed it at the same time",
            Some(RecoveryConflict::Interrupted) => "Stays · the turn stopped before the comparison",
            Some(RecoveryConflict::Unattributed) => "Stays · Lever can’t tell who changed it",
            Some(RecoveryConflict::Unavailable) => "Stays · ignored or unavailable",
            Some(RecoveryConflict::NotKept) => "Stays · earlier contents unavailable",
            None => "Stays · the edits can’t be separated",
        },
    }
}

fn note(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .min_w_0()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
        .child(text.into())
}

fn actions() -> Div {
    div().w_full().flex().flex_wrap().items_center().gap(px(8.))
}

impl AgentSurface {
    pub(super) fn undo_button(
        &self,
        action: UndoAction,
        label: impl Into<SharedString>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let action = ThreadAction::UndoFiles(action);
        let id = SharedString::from(controls::control_id(&action));
        let button = self.button(id, label, action, true, p, cx).max_w_full();
        self.reveal_thread_button(button, window, cx)
    }

    pub(in crate::drawer::render) fn undo_heading(
        &self,
        stage: &UndoView,
        column: f32,
        p: Palette,
        entering: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (heading, back) = match stage {
            UndoView::Choosing => ("What to undo", Some("Cancel")),
            UndoView::Waiting { applying: true, .. } => ("Putting files back…", None),
            UndoView::Waiting { .. } => ("Checking files…", Some("Cancel")),
            UndoView::Failed { .. } => ("Check the files", Some("Close")),
            UndoView::Done(_) => ("Undo result", Some("Done")),
            UndoView::Preview(preview) if preview.restore.is_some() => ("Take back an undo", Some("Cancel")),
            UndoView::Preview(_) => ("Preview undo", Some("Cancel")),
        };
        let cancel = window
            .use_keyed_state("undo-back", cx, |_, cx| cx.focus_handle().tab_stop(true))
            .read(cx)
            .clone();
        if entering && back.is_some() {
            window.focus(&cancel, cx);
        }
        div()
            .flex_none()
            .w(px(column))
            .mx_auto()
            .px(px(style::GUTTER))
            .pt(px(16.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(rgb(style::mix(p.canvas, p.line, 0.40)))
                    .child(
                        div()
                            .id("undo-heading")
                            .role(Role::Heading)
                            .aria_label(heading)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(p.interface.px(style::TITLE))
                            .text_color(rgb(p.text))
                            .child(heading),
                    )
                    .when_some(back, |row, label| {
                        row.child(
                            self.button(
                                "undo-cancel",
                                label,
                                ThreadAction::UndoFiles(UndoAction::Cancel),
                                true,
                                p,
                                cx,
                            )
                            .track_focus(&cancel)
                            .aria_keyshortcuts("Escape"),
                        )
                    }),
            )
    }

    pub(super) fn undo_page(
        &self,
        state: &agent::AgentState,
        view: &OpenChanges,
        stage: &UndoView,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut page = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(20.))
            .text_color(rgb(p.text));
        match stage {
            UndoView::Choosing => {
                page = page
                    .child(note("Choose the work to review. Nothing changes until you confirm.", p))
                    .child(
                        actions()
                            .child(self.undo_button(
                                UndoAction::Select(RecoveryScope::Turn),
                                format!("Turn {}", view.turn),
                                p,
                                window,
                                cx,
                            ))
                            .child(self.undo_button(
                                UndoAction::Select(RecoveryScope::Thread),
                                "Whole thread",
                                p,
                                window,
                                cx,
                            )),
                    );
                let mut groups = std::collections::HashSet::new();
                for task in state
                    .tasks()
                    .filter(|task| task.child.is_some() && !task.state.is_active())
                {
                    if groups.insert(&task.group) {
                        let mut group = state.tasks().filter(|row| row.group == task.group);
                        let count = group.clone().filter(|task| task.child.is_some()).count();
                        if count > 1 && group.all(|row| !row.state.is_active()) {
                            let scope = RecoveryScope::Group {
                                group: task.group.clone(),
                            };
                            let title = task.group_purpose.as_deref().unwrap_or(&task.group);
                            page = page.child(note(format!("Group · {title}"), p)).child(actions().child(
                                self.undo_button(
                                    UndoAction::Select(scope),
                                    format!("All {count} tasks"),
                                    p,
                                    window,
                                    cx,
                                ),
                            ));
                        }
                    }
                    let scope = RecoveryScope::Task { task: task.id.clone() };
                    let title = tasks::task_title(task);
                    page = page
                        .child(note(format!("Turn {} · {title}", task.turn), p))
                        .child(actions().child(self.undo_button(
                            UndoAction::Select(scope),
                            format!("Task {}", task.position + 1),
                            p,
                            window,
                            cx,
                        )));
                }
                if let ChangeRead::Ready(files) = &view.files
                    && !files.is_empty()
                {
                    page = page.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("One file from turn {}", view.turn)),
                    );
                    for file in files.iter() {
                        let scope = RecoveryScope::Change {
                            path: file.path.clone(),
                            line: None,
                        };
                        page = page.child(actions().child(self.undo_button(
                            UndoAction::Select(scope),
                            file.path.clone(),
                            p,
                            window,
                            cx,
                        )));
                    }
                }
            }
            UndoView::Waiting { target, .. } => page = page.child(scope_name(state, &target.scope, target.turn)),
            UndoView::Failed { message, .. } => {
                page = page
                    .child(div().text_color(rgb(p.warning())).child(message.clone()))
                    .child(actions().child(self.undo_button(UndoAction::Retry, "Review again", p, window, cx)));
            }
            UndoView::Done(done) => {
                page = page.child(scope_name(state, &done.scope, done.turn));
                if done.restored.is_empty() {
                    page = page.child("No files were put back.");
                }
                for path in &done.restored {
                    page = page.child(file_name(path, p).child(note(" · Put back", p)));
                }
                for path in &done.left {
                    page = page
                        .child(file_name(path, p))
                        .child(note("Stayed in place · changed or unavailable", p));
                }
                if let Some(id) = &done.restore {
                    page = page.child(actions().child(self.undo_button(
                        UndoAction::TakeBack(id.clone()),
                        "Review how to take this back",
                        p,
                        window,
                        cx,
                    )));
                }
            }
            UndoView::Preview(preview) => return self.undo_preview(state, page, preview, p, window, cx),
        }
        page
    }

    fn undo_preview(
        &self,
        state: &agent::AgentState,
        mut page: Div,
        preview: &RecoveryPreview,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut title = scope_name(state, &preview.scope, preview.turn);
        if !preview.scope.needs_turn() && preview.restore.is_none() {
            let _ = write!(
                title,
                " · {} {}",
                preview.turns,
                if preview.turns == 1 { "turn" } else { "turns" }
            );
        }
        if preview.stale {
            let stale = "The preview changed. Nothing was put back. Check the files again.";
            page = page.child(
                div()
                    .id("undo-stale")
                    .relative()
                    .role(Role::Status)
                    .aria_label(stale)
                    .text_color(rgb(p.warning()))
                    .child(stale)
                    .child(self.thread_control("undo-stale".into())),
            );
        }
        page = page
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(note(format!("Files in {}", preview.folders.join(", ")), p));
        if preview.files.is_empty() {
            page = page.child("No changed files to put back.");
        }
        for (index, file) in preview.files.iter().enumerate() {
            let conflict = file.outcome == RecoveryOutcome::Conflict;
            let status = result(
                file,
                preview.restore.is_none() && matches!(preview.scope, RecoveryScope::Change { line: Some(_), .. }),
            );
            let id = format!("undo-{}:{index}", if conflict { "conflict" } else { "file" });
            page = page.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(self.thread_control(id))
                    .child(file_name(&file.path, p))
                    .child(note(status, p).when(conflict, |line| line.text_color(rgb(p.warning()))))
                    .when(!file.threads.is_empty(), |row| {
                        row.child(note(format!("Also edited by {}", file.threads.join(", ")), p))
                    }),
            );
            if let RecoveryScope::Change { path, line: None } = &preview.scope
                && preview.restore.is_none()
                && !file.lines.is_empty()
            {
                let mut choices = actions();
                for line in &file.lines {
                    let choice = RecoveryScope::Change {
                        path: path.clone(),
                        line: Some(*line),
                    };
                    choices = choices.child(self.undo_button(
                        UndoAction::Select(choice),
                        format!("Line {line}"),
                        p,
                        window,
                        cx,
                    ));
                }
                page = page
                    .child(note("Or review one change by its first line in the saved result.", p))
                    .child(choices);
            }
        }
        if preview.more > 0 {
            page = page.child(note(
                format!(
                    "{} more files stay in place. Review again to see the next files.",
                    preview.more
                ),
                p,
            ));
        }
        if preview.incomplete {
            page = page.child(note(
                "Some history or files were unavailable. Only the listed changes can go back.",
                p,
            ));
        }
        if preview.not_covered_count > 0 {
            page = page.child(note(
                format!(
                    "Left out ({}) · {}",
                    preview.not_covered_count,
                    preview.not_covered.join(", ")
                ),
                p,
            ));
        }
        page = page.child(note(
            "Other files stay in place. Undo can’t recall messages or reverse what tools did elsewhere.",
            p,
        ));
        for effect in &preview.effects {
            let source = state
                .tasks()
                .find(|task| task.child.as_ref().is_some_and(|child| child.thread == effect.thread))
                .map_or_else(|| format!("Turn {}", effect.turn), tasks::task_title);
            page = page.child(note(format!("{source} · {}", effect.title), p));
        }
        if preview.other_acts as usize > preview.effects.len() {
            let more = preview.other_acts as usize - preview.effects.len();
            let label = if more == 1 {
                "other command or tool"
            } else {
                "other commands or tools"
            };
            page = page.child(note(format!("{more} {label}"), p));
        }
        let mut buttons = actions();
        let count = preview.restore_count();
        if count > 0 {
            let action = ThreadAction::UndoFiles(UndoAction::Apply(preview.digest.clone()));
            let label = if preview.restore.is_some() {
                "Take back undo".to_owned()
            } else if count == 1 {
                "Undo edits in 1 file".to_owned()
            } else {
                format!("Undo edits in {count} files")
            };
            let button = self.primary_button("undo-apply", label, action, true, p, cx);
            buttons = buttons.child(self.reveal_thread_button(button, window, cx));
        }
        page = page.child(
            buttons
                .child(self.undo_button(UndoAction::Choose, "Choose again", p, window, cx))
                .child(self.undo_button(UndoAction::Retry, "Refresh", p, window, cx)),
        );
        for record in &preview.restores {
            let name = if record.interrupted {
                "Interrupted undo"
            } else {
                "Earlier undo"
            };
            let unit = if record.files == 1 { "file" } else { "files" };
            page = page.child(note(format!("{name} · {} · {} {unit}", record.id, record.files), p));
            if record.files > 0 {
                page = page.child(actions().child(self.undo_button(
                    UndoAction::TakeBack(record.id.clone()),
                    "Review how to take this back",
                    p,
                    window,
                    cx,
                )));
            }
        }
        page
    }
}

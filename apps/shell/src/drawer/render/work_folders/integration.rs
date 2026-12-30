use super::*;
use crate::agent::controller::IntegrationChoice as Choice;
use crowbar_protocol::lever::{
    GOAL_INTEGRATION_LIMITS, INTEGRATION_LIMITS, IntegrationGoal, IntegrationPreview, IntegrationReceipt,
    IntegrationResult as View, IntegrationSource, IntegrationState,
};

fn column() -> Div {
    div().w_full().min_w_0().flex().flex_col().gap(px(5.))
}

fn heading(text: String, p: Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .text_color(rgb(p.text))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn detail(text: &str, p: Palette) -> Div {
    let mut start = 0;
    let spans = text.split_inclusive('\n').filter_map(|line| {
        let range = start..start + line.len();
        start = range.end;
        let color = match line.as_bytes().first()? {
            b'+' => p.success(),
            b'-' => p.danger(),
            b'@' => p.muted,
            _ => return None,
        };
        let ink = crowbar_theme::ensure_contrast(color, style::block_fill(p), 4.5);
        Some((range, HighlightStyle::color(rgb(ink).into())))
    });
    div()
        .w_full()
        .min_w_0()
        .whitespace_normal()
        .px(px(8.))
        .py(px(6.))
        .rounded(px(style::RADIUS_S))
        .font(literal_font(p.mono))
        .text_size(p.mono.px(style::SMALL))
        .line_height(p.mono.line(18.))
        .bg(rgb(style::block_fill(p)))
        .text_color(rgb(p.text))
        .child(StyledText::new(text.to_owned()).with_highlights(spans))
}

fn source(from: &IntegrationSource, p: Palette) -> Div {
    let mut words = vec![format!("Copy {}", from.copy)];
    if let Some(thread) = &from.thread {
        words.push(format!("Thread {thread}"));
    }
    if let Some(task) = &from.task {
        words.push(format!("Task {task}"));
    }
    column()
        .child(heading(words.join(" · "), p))
        .children(from.version.as_ref().map(|version| version.label()))
        .child(from.folder.path.clone())
        .children(from.basis.clone())
        .when(from.version.is_none(), |body| {
            body.child(format!("Version {}", from.revision.get(..12).unwrap_or(&from.revision)))
        })
}

fn limits(other: u32) -> Div {
    column().child(INTEGRATION_LIMITS).when(other > 0, |body| {
        body.child(format!(
            "The source threads also used {other} commands or other tools. Effects outside these files stay."
        ))
    })
}

fn instructions(goal: &IntegrationGoal, p: Palette) -> Div {
    column()
        .child(heading(goal.label(), p))
        .child(goal.text.clone())
        .children(goal.done_when.as_ref().map(|done| format!("Done when · {done}")))
        .children(goal.stop_when.as_ref().map(|stop| format!("Stop when · {stop}")))
        .child(GOAL_INTEGRATION_LIMITS)
}

fn proposed(goal: &IntegrationGoal, p: Palette) -> Div {
    column()
        .child(heading("Proposed in copies · the project is unchanged.".into(), p))
        .child(instructions(goal, p))
}

fn receipt(saved: &IntegrationReceipt, label: &str, p: Palette) -> Div {
    let mut body = column()
        .child(
            div()
                .id(SharedString::from(format!("outcome:{}", saved.point)))
                .role(Role::Status)
                .aria_label(label.to_owned())
                .child(heading(label.to_owned(), p)),
        )
        .child(format!("Recovery point {}", saved.point))
        .child(format!("Destination {}", saved.destination.path))
        .children(saved.goal.as_deref().map(|goal| instructions(goal, p)))
        .child(format!(
            "Selected version {}",
            saved
                .destination_revision
                .get(..12)
                .unwrap_or(&saved.destination_revision)
        ))
        .children(saved.sources.iter().map(|from| source(from, p)))
        .children(saved.parent.as_ref().map(|parent| format!("Parent thread {parent}")));
    if let Some(check) = &saved.check {
        body = body.child(format!("{} · {} · {}", check.name, check.run, check.status.label()));
        if let Some(revision) = check.goal_revision {
            body = body.child(format!("Checked for goal revision {revision}"));
        }
    }
    for earlier in &saved.earlier_checks {
        body = body.child(format!(
            "Earlier check · {} · {} · {}",
            earlier.name,
            earlier.run,
            earlier.status.label()
        ));
    }
    if saved.written.is_empty() && saved.state == IntegrationState::Interrupted {
        body = body.child("Review this result to see which files changed.");
    } else if !saved.written.is_empty() {
        body = body.child(format!("Written · {}", saved.written.join(", ")));
    }
    if !saved.restored.is_empty() {
        body = body.child(format!("Restored · {}", saved.restored.join(", ")));
    }
    if !saved.left.is_empty() {
        body = body.child(format!("Left for review · {}", saved.left.join(", ")));
    }
    body.children(saved.kept_notice())
}

fn preview(preview: &IntegrationPreview, p: Palette) -> Div {
    let mut body = column().child(heading(format!("Destination {}", preview.destination.path), p));
    for file in &preview.files {
        body = body.child(heading(file.path.clone(), p));
        body = if let Some(conflict) = &file.conflict {
            body.child(div().text_color(rgb(p.danger())).child(conflict.clone()))
        } else if file.unchanged {
            body.child("Already in place.")
        } else {
            body.child(detail(&file.detail, p))
        };
    }
    if preview.digest.is_none() {
        body = body.child(if preview.files.iter().any(|file| file.conflict.is_some()) {
            "Resolve the conflicts and review again. Nothing will change."
        } else {
            "No files to change."
        });
    }
    body
}

impl AgentSurface {
    pub(super) fn integration_button(
        &self,
        label: &'static str,
        choice: Choice,
        enabled: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let action = ThreadAction::WorkFolder(FolderAction::Integrate(choice));
        let id = SharedString::from(controls::control_id(&action));
        let button = self.button(id, label, action, enabled, p, cx);
        let (button, focus) = track_picker_focus_with(button, None, window, cx);
        button.when(focus.reveal, |b| {
            b.child(reveal_picker_row(&[self.project_review_scroll()]))
        })
    }

    pub(super) fn integration_primary(
        &self,
        picker: &FolderPicker,
        connected: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if picker.busy() {
            return None;
        }
        let selection = &picker.integration;
        let (label, choice) = match selection.view.as_deref() {
            None if picker.versions.is_some() => {
                let review = picker.versions.as_ref()?.chosen()?;
                ("Compare changes".into(), Choice::Chosen(review.review.clone()))
            }
            None if !selection.copies.is_empty()
                && picker
                    .review
                    .as_ref()
                    .is_some_and(|review| matches!(review.target, ReviewCopies::Project { .. })) =>
            {
                (format!("Compare ({})", selection.copies.len()), Choice::Compare)
            }
            Some(View::Compared(_)) if !selection.selected.is_empty() => {
                (format!("Preview ({})", selection.selected.len()), Choice::Preview)
            }
            Some(View::Preview(shown)) => ("Apply selection".into(), Choice::Apply(shown.digest.clone()?)),
            Some(View::Receipt(saved)) if !saved.state.resolved() => {
                ("Review result".into(), Choice::Review(saved.point.clone()))
            }
            Some(View::Review { receipt, .. }) if selection.needs_review => {
                ("Review again".into(), Choice::Review(receipt.point.clone()))
            }
            Some(View::Review { receipt, recovery, .. }) => (
                "Recover files".into(),
                Choice::Recover {
                    point: receipt.point.clone(),
                    preview: recovery.digest.clone()?,
                },
            ),
            _ => return None,
        };
        let action = ThreadAction::WorkFolder(FolderAction::Integrate(choice));
        let id = SharedString::from(controls::control_id(&action));
        Some(self.primary_button(id, label, action, connected, p, cx))
    }

    pub(super) fn integration_view(
        &self,
        picker: &FolderPicker,
        view: &View,
        connected: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = column().gap(px(12.)).px(px(8.));
        let check_result = |saved: &IntegrationReceipt, label: &str| {
            receipt(saved, label, p).children(picker.integration.check.as_ref().map(|run| {
                column()
                    .child(heading(format!("{} · {}", run.name, run.status.label()), p))
                    .children(run.diagnostic.clone())
            }))
        };
        let mut button =
            |label, action, enabled| self.integration_button(label, action, connected && enabled, p, window, cx);
        match view {
            View::Compared(comparison) => {
                list = list
                    .children(comparison.goal.as_deref().map(|goal| proposed(goal, p)))
                    .child(heading(format!("Bring changes to {}", comparison.destination.path), p))
                    .child("Select the edits to keep. Nothing changes until you review and apply them.");
                if comparison.incomplete {
                    list = list.child("Some files couldn’t be compared. They stay in the copies.");
                }
                for from in &comparison.sources {
                    let mut group = source(from, p);
                    let mut count = 0;
                    for edit in comparison.changes.iter().filter(|edit| edit.copy == from.copy) {
                        count += 1;
                        let selected = &picker.integration.selected;
                        let chosen = selected.contains(&edit.id);
                        let label = if chosen { "Unselect" } else { "Keep" };
                        let mut item = column()
                            .pt(px(6.))
                            .child(heading(edit.heading(), p))
                            .child(detail(&edit.detail, p));
                        if let Some(reason) = &edit.blocked {
                            item = item.child(reason.clone());
                        } else {
                            let take = button(label, Choice::Keep(edit.id.clone()), chosen || selected.len() < 64)
                                .aria_label(format!("{label} change · {} · {}", edit.heading(), edit.copy))
                                .when(chosen, |b| b.child(icon("check", p.text, 14.)));
                            item = item.children(edit.needs_person.clone()).child(div().flex().child(take));
                        }
                        group = group.child(item);
                    }
                    if count == 0 {
                        group = group.child("No changes to choose.");
                    }
                    list = list.child(group);
                }
                list = list.child(limits(comparison.other_acts));
            }
            View::Preview(shown) => {
                list = list
                    .children(shown.goal.as_deref().map(|goal| proposed(goal, p)))
                    .child("Lever saves the files as they are just before applying this selection.")
                    .children(shown.sources.iter().map(|from| source(from, p)))
                    .child(limits(shown.other_acts))
                    .child(preview(shown, p))
                    .child(div().flex().child(button("Change selection", Choice::Reselect, true)));
            }
            View::History { receipts, before } => {
                let mut rows = receipts
                    .iter()
                    .filter(|row| {
                        picker
                            .goal
                            .as_ref()
                            .is_none_or(|scope| row.goal.as_ref().is_some_and(|goal| goal.goal == scope.work.goal))
                    })
                    .peekable();
                if rows.peek().is_none() {
                    list = list.child(if picker.goal.is_some() {
                        "No results for this goal on this page."
                    } else {
                        "This project has no saved results."
                    });
                }
                for row in rows {
                    let review = button("Review result", Choice::Review(row.point.clone()), true)
                        .aria_label(format!("Review result {}", row.point));
                    let label = if row.goal.is_some() {
                        format!("Recorded · {}", row.outcome())
                    } else {
                        row.outcome().to_owned()
                    };
                    list = list.child(receipt(row, &label, p).child(div().flex().child(review)));
                }
                if let Some(before) = before {
                    list = list.child(div().flex().child(button(
                        "Earlier results",
                        Choice::History(Some(before.clone())),
                        true,
                    )));
                }
            }
            View::Receipt(saved) => {
                list = list
                    .child(receipt(saved, saved.outcome(), p))
                    .child(limits(saved.other_acts));
            }
            View::Inspection {
                receipt: saved,
                current,
                check_current,
                ..
            } => {
                list = list.child(receipt(saved, saved.destination_outcome(*current, *check_current), p));
            }
            View::Review { receipt: saved, .. } if picker.integration.needs_review => {
                list = list.child(check_result(
                    saved,
                    "Review again to check the current goal and project files.",
                ));
            }
            View::Review {
                receipt: saved,
                current,
                check_current,
                recovery,
                checks,
                revision,
                ..
            } => {
                list = list.child(check_result(saved, saved.destination_outcome(*current, *check_current)));
                if !current && saved.state == IntegrationState::Applied {
                    list = list.child("The files changed. Earlier checks describe only the saved result.");
                } else if *current && saved.check.is_some() && !check_current {
                    list = list.child("The last check can’t confirm the current project files and action.");
                }
                if !checks.is_empty() {
                    let mut actions = section("Check the result", p)
                        .child("Each check runs a saved shell command. It can change files outside this project.");
                    for script in checks {
                        let action = Choice::Check {
                            point: saved.point.clone(),
                            script: script.id.clone(),
                            revision: revision.clone(),
                        };
                        let run = button("Run check", action, true).aria_label(format!("Run check · {}", script.name));
                        actions = actions.child(
                            column()
                                .child(heading(script.name.clone(), p))
                                .child(detail(&script.command, p))
                                .child(div().flex().child(run)),
                        );
                    }
                    list = list.child(actions);
                }
                if !saved.state.resolved() {
                    list = list.child(section("Recovery preview", p).child(preview(recovery, p)));
                }
                if saved.verified(*current, *check_current) {
                    list = list
                        .child("Verification covers the files as they were at the last review.")
                        .child(
                            div()
                                .flex()
                                .child(button("Review again", Choice::Review(saved.point.clone()), true)),
                        );
                }
                list = list.child(limits(saved.other_acts));
            }
        }
        if let View::Receipt(saved) | View::Review { receipt: saved, .. } = view {
            let mut choices = section("Selected changes", p);
            for edit in &saved.selected {
                choices = choices
                    .child(heading(format!("{} · {}", edit.heading(), edit.copy), p))
                    .child(detail(&edit.detail, p));
            }
            list = list.child(choices);
        }
        let mut navigation = div().flex().flex_wrap().gap(px(6.));
        if !matches!(view, View::History { before: None, .. }) {
            navigation = navigation.child(self.integration_button(
                "Saved results",
                Choice::History(None),
                connected,
                p,
                window,
                cx,
            ));
        }
        let back = self.button(
            "manage-copies",
            "Project copies",
            ThreadAction::WorkFolder(FolderAction::Manage),
            connected,
            p,
            cx,
        );
        let (back, focus) = track_picker_focus_with(back, None, window, cx);
        list.child(navigation.child(back.when(focus.reveal, |b| {
            b.child(reveal_picker_row(&[self.project_review_scroll()]))
        })))
    }
}

use super::*;
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::{ProjectVersion, VersionReview};

fn details(review: &VersionReview, row: &ProjectVersion, picked: bool, active: bool) -> Vec<String> {
    let mut lines = vec![format!("{} · assignment {}", row.name, row.assigned)];
    if review.goal.is_some() {
        lines.push(format!("Copy {}", row.copy.copy_id));
        if let (Some(turn), Some(revision)) = (&row.latest, &row.revision) {
            lines.push(format!(
                "Turn {} · Version {}",
                turn.turn,
                revision.get(..12).unwrap_or(revision)
            ));
        }
    }
    if let Some(choice) = &row.alternative.chosen {
        if !review.can_choose() {
            lines.push(match choice.goal_revision {
                Some(revision) => format!("Recorded choice · turn {} · goal revision {revision}", choice.turn),
                None => format!("Recorded choice · turn {}", choice.turn),
            });
        } else if active {
            lines.push(format!("Saved choice · turn {}", choice.turn));
        } else if let Some(revision) = choice.goal_revision {
            lines.push(format!(
                "Earlier choice · turn {} · version {} · goal revision {revision}",
                choice.turn,
                choice.revision.get(..12).unwrap_or(&choice.revision)
            ));
        } else if review.current(row) {
            lines.push(format!("Earlier choice · turn {} · review the whole set", choice.turn));
        } else {
            lines.push(format!(
                "Chosen at turn {}. This version changed or is unavailable. Review it before choosing again.",
                choice.turn
            ));
        }
    }
    if review.can_choose() && row.can_choose() && picked != active {
        lines.push(
            if picked {
                "Selected · save to keep this choice"
            } else {
                "Unselected · save to update your choice"
            }
            .into(),
        );
    }
    if let Some(branch) = &row.copy.copy_branch {
        lines.push(format!("Branch {}", style::middle_ellipsis(branch, 44)));
    }
    lines.extend(row.error.clone());
    lines.extend(row.excerpt.clone());
    if let Some(changes) = row.earlier_changes() {
        lines.extend(changes.changed());
        lines.extend(changes.doubted());
    }
    if let Some(turn) = &row.latest {
        if !row.same_turn() {
            lines.push(format!("Latest revision · turn {} · {}", turn.turn, turn.outcome));
            lines.extend(turn.excerpt.clone());
        }
        if turn.comparison != "complete" {
            lines.push(format!("File comparison {}", turn.comparison));
        }
        let total = turn.reported.len() + turn.unattributed.len() + turn.omitted;
        for (label, path) in row.latest_files().take(3) {
            lines.push(format!("{label} · {}", style::middle_ellipsis(path, 48)));
        }
        if total > 3 {
            lines.push(format!("{} more files in the thread", total - 3));
        }
    }
    lines.extend(row.blocked.clone());
    lines
}

impl AgentSurface {
    pub(super) fn version_choices(
        &self,
        picker: &FolderPicker,
        connected: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = div().w_full().min_w_0().flex().flex_col().gap(px(12.)).px(px(8.));
        let Some(versions) = &picker.versions else { return list };
        let refresh = self.button(
            "check-versions",
            "Check again",
            ThreadAction::WorkFolder(FolderAction::RefreshVersions),
            connected,
            p,
            cx,
        );
        let refresh = reveal_on_focus(refresh, &[self.project_review_scroll()], window, cx);
        let Some(review) = &versions.review else {
            return list.child(div().flex().child(refresh));
        };
        if let Some(goal) = &review.goal {
            let instructions = format!(
                "Goal · Revision {} · {}\n{}",
                goal.current_revision,
                goal.state.label(),
                goal.text
            );
            list = list
                .child(
                    div()
                        .id("version-goal")
                        .role(Role::Group)
                        .aria_label(instructions.clone())
                        .whitespace_normal()
                        .text_color(rgb(p.text))
                        .child(instructions),
                )
                .children(goal.done_when.as_ref().map(|done| format!("Done when · {done}")))
                .children(goal.stop_when.as_ref().map(|stop| format!("Stop when · {stop}")));
            if goal.revision != goal.current_revision && review.can_choose() {
                list = list.child(format!(
                    "Assigned at revision {}. Check the current instructions before choosing.",
                    goal.revision
                ));
            }
        }
        let message = if !review.can_choose() {
            "Only an open goal can take a new choice. Every copy was kept."
        } else if versions.saved && versions.selected.is_empty() {
            "Choice cleared. Every copy was kept."
        } else if versions.saved {
            "Choice saved. The project and all copies are unchanged."
        } else if review
            .versions
            .iter()
            .any(|row| row.alternative.chosen.is_some() && !review.current(row))
        {
            if review.goal.is_some() {
                "The goal or a chosen version changed. Choose again or clear the choice. Every copy was kept."
            } else {
                "A chosen version changed or is unavailable. Choose again or clear the choice. Every copy was kept."
            }
        } else if versions.chosen().is_some() {
            "Compare changes from your saved choice or update the choice. The project stays unchanged until you apply."
        } else {
            "Choose one or more versions for later. Saving keeps every copy and leaves the project unchanged."
        };
        list = list.child(
            div()
                .id("version-choice-status")
                .role(Role::Status)
                .aria_label(message)
                .text_color(rgb(p.text))
                .whitespace_normal()
                .child(message),
        );
        if let Some(first) = review.versions.first() {
            let basis = first.alternative.basis.chars().take(12).collect::<String>();
            list = list.child(format!("Same starting files · {basis}"));
        }
        list = list.child("Open a thread to inspect its changes or ask for a revision.");
        let current = review.chosen_copies().is_some();
        for row in &review.versions {
            let picked = versions.selected.contains(&row.task);
            let lines = details(review, row, picked, current && row.alternative.chosen.is_some());
            let mut item = div()
                .id(SharedString::from(format!("version:{}", row.task)))
                .role(Role::Group)
                .aria_label(lines.join("\n"))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(lines.into_iter().enumerate().map(|(i, text)| {
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .when(i == 0, |line| {
                            line.text_color(rgb(p.text))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(p.interface.px(style::UI))
                                .line_height(p.interface.line(20.))
                        })
                        .child(text)
                }));
            let mut actions = Vec::new();
            if review.can_choose() && row.can_choose() {
                let label = if picked { "Deselect" } else { "Select" };
                let action = FolderAction::ToggleVersion {
                    review: review.review.clone(),
                    task: row.task.clone(),
                };
                actions.push((label, action));
            }
            if row.latest.is_some() {
                let open = FolderAction::OpenVersion {
                    review: review.review.clone(),
                    task: row.task.clone(),
                };
                actions.push(("Open thread", open));
                if picker.goal.is_none() {
                    actions.push((
                        "Review removal",
                        FolderAction::Review(ReviewCopies::Task { task: row.task.clone() }),
                    ));
                }
            }
            if !actions.is_empty() {
                let name = if review
                    .versions
                    .iter()
                    .any(|other| other.task != row.task && other.name == row.name)
                {
                    format!("{} · Copy {}", row.name, row.copy.copy_id)
                } else {
                    row.name.clone()
                };
                let buttons = actions.into_iter().map(|(label, action)| {
                    let action = ThreadAction::WorkFolder(action);
                    let id = SharedString::from(controls::control_id(&action));
                    let button = self
                        .button(id, label, action, connected, p, cx)
                        .aria_label(format!("{label} · {name}"));
                    reveal_on_focus(button, &[self.project_review_scroll()], window, cx)
                });
                item = item.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .children(buttons),
                );
            }
            list = list.child(item);
        }
        list.child(div().flex().child(refresh))
    }
}

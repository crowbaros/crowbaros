use super::*;
use crate::drawer::focus::reveal_on_focus;
use crowbar_protocol::lever::ProjectVersion;

fn details(row: &ProjectVersion, picked: bool) -> Vec<String> {
    let mut lines = vec![format!("{} · assignment {}", row.name, row.assigned)];
    if let Some(choice) = &row.alternative.chosen {
        if row.chosen_and_current() {
            lines.push(format!("Saved choice · turn {}", choice.turn));
        } else {
            lines.push(format!(
                "Chosen at turn {}. This version changed or is unavailable. Review it before choosing again.",
                choice.turn
            ));
        }
    }
    if row.can_choose() && picked != row.chosen_and_current() {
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
    lines.extend(row.excerpt.clone());
    if let Some(changes) = &row.changes {
        lines.extend(changes.changed());
        lines.extend(changes.doubted());
    }
    if let Some(turn) = &row.latest {
        if row.child.as_ref().is_some_and(|child| child.turn != turn.turn) {
            lines.push(format!("Latest revision · turn {} · {}", turn.turn, turn.outcome));
            lines.extend(turn.excerpt.clone());
        }
        if turn.comparison != "complete" {
            lines.push(format!("File comparison {}", turn.comparison));
        }
        let files = turn
            .reported
            .iter()
            .map(|s| ("Reported", s))
            .chain(turn.unattributed.iter().map(|s| ("Also changed", s)));
        let total = turn.reported.len() + turn.unattributed.len() + turn.omitted;
        for (label, path) in files.take(3) {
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
        let check = FolderAction::Compare {
            thread: versions.thread.clone(),
            group: versions.group.clone(),
        };
        let refresh = self.button(
            "check-versions",
            "Check again",
            ThreadAction::WorkFolder(check),
            connected,
            p,
            cx,
        );
        let refresh = reveal_on_focus(refresh, &[self.project_review_scroll()], window, cx);
        let Some(review) = &versions.review else {
            return list.child(div().flex().child(refresh));
        };
        let message = if versions.saved && versions.selected.is_empty() {
            "Choice cleared. Every copy was kept."
        } else if versions.saved {
            "Choice saved. The project and all copies are unchanged."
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
        for row in &review.versions {
            let picked = versions.selected.contains(&row.task);
            let lines = details(row, picked);
            let mut item = div()
                .id(SharedString::from(format!("version:{}", row.task)))
                .role(Role::Group)
                .aria_label(lines.join("\n"))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .border_t_1()
                .border_color(rgb(p.line))
                .pt(px(10.))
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
            if row.can_choose() {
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
                actions.push((
                    "Review removal",
                    FolderAction::Review(ReviewCopies::Task { task: row.task.clone() }),
                ));
            }
            if !actions.is_empty() {
                let buttons = actions.into_iter().map(|(label, action)| {
                    let action = ThreadAction::WorkFolder(action);
                    let id = SharedString::from(controls::control_id(&action));
                    let button = self
                        .button(id, label, action, connected, p, cx)
                        .aria_label(format!("{label} · {}", row.name));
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

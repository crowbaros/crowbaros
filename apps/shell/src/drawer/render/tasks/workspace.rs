// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::workspace::{Action, Assignment, Choice};

struct Button {
    choice: Choice,
    id: String,
    name: String,
    text: String,
}

impl AgentSurface {
    pub(super) fn task_workspace(
        &self,
        rows: TaskRows<'_>,
        task: &TaskSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let assignment = Assignment::current(&rows.controller.state, rows.parent.thread()?, task)?;
        let snapshot = self.desktop(cx);
        let entries = assignment.windows(snapshot)?;
        let home = snapshot.workspace;
        let visiting = snapshot.visiting.clone();
        let here = visiting.as_ref() == Some(&assignment.child);

        let choice = |action| Choice {
            assignment: assignment.clone(),
            action,
            home,
            visiting: visiting.clone(),
        };
        let title = task_title(task);
        let p = rows.palette;
        let hint = self.workspace_return_hint(home);
        let button = Button {
            id: format!("task-workspace:{}", task.id),
            choice: choice(if here {
                Action::Return
            } else {
                Action::Visit(entries.first()?.window.clone())
            }),
            name: if here {
                format!("Return to workspace {home} from {title}")
            } else if let Some(hint) = &hint {
                format!("Visit workspace for {title}. {hint}")
            } else {
                format!("Visit workspace for {title}")
            },
            text: if here {
                format!("Back to {home}")
            } else {
                "Visit".into()
            },
        };
        let mut visit = Some(self.workspace_action(button, p, window, cx));
        let mut actions = div().w_full().min_w_0().pl(px(24.)).flex().flex_col().gap(px(4.));
        for entry in &entries {
            let label = if entry.label.is_empty() {
                entry.window.clone()
            } else if entries
                .iter()
                .any(|other| other.window != entry.window && other.label == entry.label)
            {
                format!("{} · {}", entry.window, entry.label)
            } else {
                entry.label.clone()
            };
            let label = match crate::agent_workspaces::entry_subtitle(entry) {
                Some(status) => format!("{status} · {label}"),
                None => label,
            };
            let text = entry.action.label();
            let bring = Button {
                id: format!("task-bring:{}:{}", task.id, entry.window),
                choice: choice(Action::Bring(entry.window.clone())),
                name: format!("{text} {label} · {title}"),
                text: text.into(),
            };
            let tip = if label == entry.label {
                format!("{label} · {}", entry.window)
            } else {
                label.clone()
            };
            let line = div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .children(visit.take())
                .child(
                    div()
                        .id(("task-app", gpui::hash(&entry.window)))
                        .min_w_0()
                        .flex_1()
                        .text_ellipsis()
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .child(label)
                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new(tip.clone(), p)).into()),
                )
                .child(self.workspace_action(bring, p, window, cx));
            actions = actions.child(line);
        }
        Some(actions.children(visit).when_some(hint, |actions, hint| {
            actions.child(
                div()
                    .id(("task-return-hint", gpui::hash(&task.id)))
                    .role(Role::Label)
                    .aria_label(hint.clone())
                    .text_size(p.interface.px(style::SMALL))
                    .line_height(p.interface.line(18.))
                    .text_color(rgb(p.muted))
                    .child(hint),
            )
        }))
    }

    fn workspace_action(
        &self,
        button: Button,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Button { choice, id, name, text } = button;
        let focus = window
            .use_keyed_state(("task-workspace-focus", gpui::hash(&id)), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let ink = evidence::link_ink(p);
        let glyph = match choice.action {
            Action::Visit(_) => Some("display"),
            Action::Return => Some("chevron-left"),
            Action::Bring(_) => None,
        };
        let control = div()
            .id(("task-window", gpui::hash(&choice)))
            .relative()
            .role(Role::Button)
            .aria_label(name.clone())
            .tab_index(0)
            .track_focus(&focus)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(4.))
            .h(p.grow(24.))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(ink))
            .font_weight(FontWeight::SEMIBOLD)
            .border_1()
            .border_color(transparent_black())
            .rounded(px(style::RADIUS_S))
            .cursor_pointer()
            .focus(style::button_focus(p))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .active(move |s| s.bg(rgb(p.surface)))
            .children(glyph.map(|name| icon(name, ink, 14.)))
            .child(text)
            .child(self.workspace_control(id, focus))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(name.clone(), p)).into())
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            });
        activate_once(control, move |this, _, cx| this.use_task_workspace(&choice, cx), cx)
    }
}

// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::{
    workspace::{Action, Assignment, Choice},
    workspace_preview::{Preview, Target},
};

struct Button {
    choice: Choice,
    id: String,
    name: String,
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
        };
        let mut actions = div().w_full().min_w_0().pl(px(24.)).flex().flex_col().gap(px(4.));
        let mut visit = Some(self.workspace_action(button, p, window, cx));
        if let Some(first) = entries
            .first()
            .filter(|entry| !entry.minimized && !rows.controller.state.hands_stopped())
        {
            let preview = self.workspace_previews().active().iter().find(|preview| {
                preview.target.assignment == assignment
                    && entries
                        .iter()
                        .any(|entry| entry.window == preview.target.window && !entry.minimized)
            });
            let target = preview.map_or_else(
                || Target {
                    assignment: assignment.clone(),
                    window: first.window.clone(),
                },
                |preview| preview.target.clone(),
            );
            let failed = self.workspace_previews().failed(&target);
            let (text, name) = if preview.is_some() {
                ("Hide preview", format!("Hide workspace preview for {title}"))
            } else if failed {
                ("Retry preview", format!("Retry workspace preview for {title}"))
            } else {
                ("Preview", format!("Preview workspace for {title}"))
            };
            let toggle = self
                .task_workspace_button(
                    format!("task-preview:{}", task.id),
                    name,
                    gpui::hash(&target),
                    p,
                    window,
                    cx,
                )
                .aria_expanded(preview.is_some())
                .child(disclosure_icon(preview.is_some(), evidence::link_ink(p)))
                .child(text);
            let toggle = activate_once(
                toggle,
                move |this, window, cx| {
                    this.toggle_workspace_preview(&target, window, cx);
                },
                cx,
            );
            actions = actions.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .children(visit.take())
                    .child(toggle)
                    .when(failed, |line| {
                        line.child(
                            div()
                                .id(("preview-unavailable", gpui::hash(&task.id)))
                                .role(Role::Status)
                                .aria_label("Preview unavailable")
                                .text_size(p.interface.px(style::SMALL))
                                .text_color(rgb(p.muted))
                                .child("Preview unavailable"),
                        )
                    }),
            );
            if let Some(preview) = preview {
                let button = Button {
                    choice: choice(if here {
                        Action::Return
                    } else {
                        Action::Visit(preview.target.window.clone())
                    }),
                    id: format!("task-preview-visit:{}", task.id),
                    name: if here {
                        format!("Return to workspace {home} from the preview of {title}")
                    } else {
                        format!("Visit workspace from the preview of {title}")
                    },
                };
                actions = actions.child(self.workspace_tile(preview, button, p, window, cx));
            }
        }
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
        let Button { choice, id, name } = button;
        let (glyph, text) = match choice.action {
            Action::Visit(_) => (Some("display"), "Visit".into()),
            Action::Return => (Some("chevron-left"), format!("Back to {}", choice.home)),
            Action::Bring(_) => (None, crate::agent_workspaces::WindowAction::BringHere.label().into()),
        };
        let control = self
            .task_workspace_button(id, name, gpui::hash(&choice), p, window, cx)
            .children(glyph.map(|name| icon(name, evidence::link_ink(p), 14.)))
            .child(text);
        activate_once(control, move |this, _, cx| this.use_task_workspace(&choice, cx), cx)
    }

    fn workspace_tile(
        &self,
        preview: &Preview,
        button: Button,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let number = preview.number();
        let tile = div()
            .relative()
            .w(px(160.))
            .max_w_full()
            .h(px(100.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(p.surface))
            .rounded(px(style::RADIUS_S));
        let tracker = self.track_workspace_preview(number);
        let Some(image) = &preview.image else {
            return tile
                .border_1()
                .border_color(rgb(p.line))
                .child(tracker)
                .text_size(p.interface.px(style::SMALL))
                .text_color(rgb(p.muted))
                .child("Loading preview…");
        };
        let control = self
            .task_workspace_button(
                button.id,
                button.name,
                gpui::hash(&(number, &button.choice)),
                p,
                window,
                cx,
            )
            .size_full()
            .px_0()
            .overflow_hidden()
            .border_color(rgb(p.line))
            .child(tracker)
            .child(img(image.clone()).size_full().object_fit(ObjectFit::Contain));
        tile.child(activate_once(
            control,
            move |this, _, cx| {
                if this
                    .workspace_previews()
                    .active()
                    .iter()
                    .any(|p| p.number() == number && p.image.is_some())
                {
                    this.use_task_workspace(&button.choice, cx);
                }
            },
            cx,
        ))
    }

    fn task_workspace_button(
        &self,
        id: String,
        name: String,
        identity: u64,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = window
            .use_keyed_state(("task-workspace-focus", gpui::hash(&id)), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let ink = evidence::link_ink(p);
        let tip = style::Tip::new(name.clone(), p).live(("task-workspace-tip", gpui::hash(&id)), window, cx);
        div()
            .id(("task-window", gpui::hash(&(&id, identity))))
            .relative()
            .role(Role::Button)
            .aria_label(name)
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
            .child(self.workspace_control(id, focus))
            .tooltip(move |_, _| tip.clone().into())
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
    }
}

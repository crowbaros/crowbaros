use super::*;
use crate::drawer::focus::activate_once;

impl Control {
    fn id(&self) -> String {
        match self {
            Self::Open(id) => format!("activity-thread:{id}"),
            Self::Preview(id) => format!("activity-preview:{id}"),
            Self::Refresh => "activity-refresh".into(),
            Self::Close => "activity-close".into(),
            Self::Back => "activity-back".into(),
            Self::Stop(_) => "activity-stop".into(),
        }
    }
}

fn detail(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .w_full()
        .text_size(p.interface.px(style::SMALL))
        .text_color(rgb(p.muted))
        .whitespace_normal()
        .child(text.into())
}

fn line(text: &str, p: Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .text_size(p.interface.px(style::UI))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_normal()
        .child(text.to_owned())
}

impl Machine {
    fn button(&self, target: Control, label: &str, p: Palette, cx: &mut Context<AgentSurface>) -> Stateful<Div> {
        let selected = target == self.selected;
        let button = div()
            .id(SharedString::from(target.id()))
            .role(Role::Button)
            .aria_label(label.to_owned())
            .when(selected, |b| b.track_focus(&self.focus))
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .when(selected, |b| {
                b.border_color(rgb(p.focus)).bg(rgb(style::popover_row_focus(p)))
            })
            .focus(style::button_focus(p))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))).text_color(rgb(p.text)));
        activate_once(button, move |this, w, cx| this.machine_control(&target, w, cx), cx)
    }

    fn snapshot_label(&self) -> String {
        if let Some(message) = &self.notice {
            return message.clone();
        }
        match &self.pending {
            Some((_, ActivityAction::Read)) if self.threads.is_empty() => "Checking Activity…".into(),
            Some((_, ActivityAction::Preview { .. })) => "Checking what Stop will affect…".into(),
            Some((_, ActivityAction::Stop { .. })) => "Stopping work…".into(),
            _ if self.threads.is_empty() && self.projects.is_empty() => {
                "No threads yet. Send a message to start one.".into()
            }
            _ => activity_summary(&self.threads),
        }
    }
}

impl AgentSurface {
    fn activity_project(&self, project: Option<&str>, fallback: &str, cx: &App) -> String {
        let projects = self.model.read(cx).agent.project();
        project.and_then(|id| projects.recoverable(id)).map_or_else(
            || fallback.to_owned(),
            |entry| rows::project_name(entry, &projects.saved),
        )
    }

    fn activity_control(
        &self,
        machine: &Machine,
        target: Control,
        label: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = target.id();
        let confirm = matches!(target, Control::Stop(_));
        machine
            .button(target, label, p, cx)
            .h(p.grow(32.))
            .px(px(8.))
            .text_size(p.interface.px(style::UI))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(if confirm { p.text } else { p.muted }))
            .when(confirm, |b| b.bg(rgb(style::stop_fill(p))))
            .child(label.to_owned())
            .child(tracked(&self.frame, id, false))
    }

    fn activity_owner(&self, machine: &Machine, row: &ActivityThread, p: Palette, cx: &mut Context<Self>) -> Div {
        let target = Control::Open(row.thread.clone());
        let id = target.id();
        let title = if row.title.is_empty() { &row.thread } else { &row.title };
        let project = self.activity_project(row.project.as_deref(), row.project_label(), cx);
        let status = format!("{} · {project}", row.status());
        let mut details = vec![format!("{status} · {}", row.thread)];
        if let Some(parent) = &row.parent {
            details.push(format!("Attached to {parent}"));
        }
        if row.attached_work {
            details.push("Attached work is still active".into());
        }
        if !row.requests.is_empty() {
            details.push(format!("Requests waiting · {}", row.requests.len()));
        }
        if row.assignments > 0 {
            details.push(format!("Waiting assignments · {}", row.assignments));
        }
        for pending in &row.pending {
            details.push(pending.description());
        }
        for task in &row.paired {
            details.push(task.description());
        }
        for waiting in &row.waiting_deadlines {
            details.push(waiting.description());
        }
        if row.waits > 0 {
            details.push(format!("Waits · {}", row.waits));
        }
        if row.queued {
            details.push("Message queued".into());
        }
        if let Some(time) = &row.timing {
            details.push(time.description());
            if time.deadline.is_some() && !time.ended {
                details.push(crowbar_protocol::lever::DELIVERY_DEADLINE.into());
            }
        }
        if let Some(resume) = row.resumption() {
            details.push(resume.into());
        }
        details.push(row.usage.description());
        for helper in &row.helpers {
            details.push(format!(
                "Subagent {} · {} · Turn {}",
                helper.id, helper.title, helper.turn
            ));
        }
        for action in &row.actions {
            details.push(format!("Project action · {}", action.description()));
        }
        for process in &row.processes {
            details.push(process.in_thread(row));
            details.push(process.resources());
        }
        for project in &machine.projects {
            let owner = if row.project.as_ref() == Some(&project.project) {
                "Project"
            } else if row
                .processes
                .iter()
                .any(|p| p.project.as_ref() == Some(&project.project))
            {
                &project.project
            } else {
                continue;
            };
            details.push(format!("{owner} · {}", project.cpu()));
            details.push(format!("{owner} · {}", project.memory()));
        }
        let mut content = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(line(title, p));
        for text in &details {
            content = content.child(detail(text.clone(), p));
        }
        div().w_full().flex_none().child(
            machine
                .button(target, &format!("Open {title}"), p, cx)
                .aria_description(details.join("\n"))
                .w_full()
                .px(px(9.))
                .py(px(7.))
                .child(content)
                .child(tracked(&self.frame, id, false)),
        )
    }

    pub(in crate::drawer) fn machine_layer(&self, p: Palette, w: &Window, cx: &mut Context<Self>) -> Option<Deferred> {
        let machine = self.navigation().machine.as_ref()?;
        let viewport = w.viewport_size();
        let reviewing = machine.review.is_some();
        let title = if reviewing { "What will stop" } else { "Activity" };
        let mut header = div().flex_none().flex().items_center().pl(px(8.)).child(
            div()
                .flex_1()
                .text_size(p.interface.px(style::HEADING))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        );
        let mut list = div()
            .id("activity-owners")
            .role(Role::List)
            .aria_label(title)
            .track_scroll(&machine.scroll)
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.));
        let mut footer = None;
        if let Some((token, targets)) = &machine.review {
            for target in targets {
                list = list.child(
                    div()
                        .flex_none()
                        .px(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(line(&target.title, p))
                        .child(detail(format!("{} · {}", target.thread, target.effects()), p)),
                );
            }
            list = list.child(
                div()
                    .flex_none()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(p.interface.px(style::UI))
                    .whitespace_normal()
                    .child(STOP_ACTIVITY_EFFECTS),
            );
            footer = Some(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(self.activity_control(machine, Control::Back, "Cancel", p, cx))
                    .child(self.activity_control(machine, Control::Stop(token.clone()), "Stop work", p, cx)),
            );
        } else {
            header = header
                .child(self.activity_control(machine, Control::Refresh, "Refresh", p, cx))
                .child(self.activity_control(machine, Control::Close, "Close", p, cx));
            for row in &machine.threads {
                list = list.child(self.activity_owner(machine, row, p, cx));
                if row.can_stop() {
                    let title = if row.title.is_empty() { &row.thread } else { &row.title };
                    list = list.child(
                        div().flex_none().flex().items_center().justify_end().child(
                            self.activity_control(machine, Control::Preview(row.thread.clone()), "Preview Stop", p, cx)
                                .aria_label(format!("Preview Stop for {title}")),
                        ),
                    );
                }
            }
            for project in machine
                .projects
                .iter()
                .filter(|p| !p.actions.is_empty() || !p.setups.is_empty())
            {
                let title = self.activity_project(
                    Some(&project.project),
                    project.name.as_deref().unwrap_or(&project.project),
                    cx,
                );
                let mut group = div()
                    .flex_none()
                    .px(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(line(&title, p))
                    .child(detail(project.cpu(), p))
                    .child(detail(project.memory(), p));
                for setup in &project.setups {
                    group = group.child(detail(setup.description(), p));
                    for process in &setup.processes {
                        group = group
                            .child(detail(process.description(), p))
                            .child(detail(process.resources(), p));
                    }
                }
                for action in &project.actions {
                    group = group
                        .child(detail(action.description(), p))
                        .child(detail(action.resources(), p));
                }
                list = list.child(group);
            }
        }
        let panel = div()
            .id("machine-activity")
            .role(Role::Dialog)
            .aria_label(title)
            .w((viewport.width - px(24.)).min(px(style::CARD_MAX)))
            .max_h(viewport.height - px(36.))
            .p(px(10.))
            .rounded(px(style::RADIUS_L))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_lg()
            .bg(rgb(p.elevated()))
            .text_color(rgb(p.text))
            .flex()
            .flex_col()
            .gap(px(8.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
            .child(header)
            .when(!reviewing, |panel| {
                let label = machine.snapshot_label();
                panel.child(
                    detail(label.clone(), p)
                        .flex_none()
                        .px(px(8.))
                        .id("activity-summary")
                        .role(Role::Status)
                        .aria_label(label),
                )
            })
            .child(list)
            .children(footer);
        Some(
            deferred(
                div()
                    .id("activity-backdrop")
                    .absolute()
                    .inset_0()
                    .size_full()
                    .occlude()
                    .bg(rgba(0x00000033))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            w.prevent_default();
                            this.close_machine(w, cx);
                        }),
                    )
                    .child(takes_presses(&self.frame))
                    .child(panel),
            )
            .with_priority(3),
        )
    }
}

use super::*;
use crate::agent::controller::{PairedForm, PairedGoalAction as Pick, PairedStep};
use crate::drawer::focus::reveal_group;
use crowbar_protocol::lever::{FleetTaskState, FleetWork, GoalTask, LinkedProject, LinkedTarget, PairedGoalTask};

const RETRY_WARNING: &str = "Retry contact may start the saved assignment if it never arrived.";

fn action(pick: Pick) -> ThreadAction {
    ThreadAction::Goal(GoalAction::Paired(pick))
}

fn heading(paired: &PairedGoalTask) -> String {
    let state = paired.view.status().map_or("Status unavailable", FleetTaskState::label);
    if paired.independent() {
        format!("{} · Independent · {state}", paired.view.location())
    } else {
        format!("{} · {state}", paired.view.location())
    }
}

pub(super) fn address_action(form: &PairedForm) -> (&'static str, &'static [&'static str]) {
    let check = &["Enter check", "Esc back"];
    let PairedStep::Reconnect { paired, .. } = &form.step else {
        return ("Check destination", check);
    };
    match paired.view.status() {
        _ if paired.check_only(form.goal.revision) => ("Check assignment", check),
        Some(FleetTaskState::Stopping) => ("Send Stop and check", &["Enter send Stop", "Esc back"]),
        Some(FleetTaskState::Unsent) => ("Send saved task", &["Enter send", "Esc back"]),
        _ => ("Check assignment", check),
    }
}

pub(super) fn details(
    surface: &AgentSurface,
    goal: &GoalRevision,
    task: &GoalTask,
    paired: &PairedGoalTask,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Div {
    let title = heading(paired);
    let id = format!("goal-receipt:{}", task.id);
    let mut body = div()
        .w_full()
        .min_w_0()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            line(title.clone(), p.text, p)
                .id(SharedString::from(id.clone()))
                .role(Role::Status)
                .aria_label(title)
                .aria_description(paired.next(goal.revision))
                .font_weight(FontWeight::SEMIBOLD)
                .relative()
                .child(surface.visible_control(id)),
        );
    if let Some(reason) = &task.waiting {
        body = body.child(
            line(reason.clone(), p.text, p)
                .id(SharedString::from(format!("goal-receipt-wait:{}", task.id)))
                .role(Role::Status)
                .aria_label(reason.clone()),
        );
    }
    for detail in paired.details(goal.revision) {
        body = body.child(line(detail, p.text, p));
    }
    body = body
        .child(line(format!("Task {} · Group {}", task.id, task.group), p.muted, p))
        .child(line(format!("From {} · Turn {}", task.thread, task.turn), p.muted, p));
    if paired.offer_group_stop(goal.revision) {
        body = body.child(line(
            format!("crowbar-agent stop-group {} {}", task.thread, task.group),
            p.muted,
            p,
        ));
    }
    if paired.can_contact(goal.revision) {
        let label = match paired.view.status() {
            _ if paired.independent() => "Check result",
            Some(FleetTaskState::Unsent) => "Send saved task",
            Some(FleetTaskState::Stopping) => "Follow up Stop",
            _ => "Reconnect",
        };
        let button = surface
            .button(
                SharedString::from(format!("goal-reconnect:{}", task.id)),
                label,
                action(Pick::Reconnect(goal.into(), task.id.clone())),
                true,
                p,
                cx,
            )
            .aria_description(format!("{} · {}", paired.view.machine().name, task.id));
        body = body.child(
            div()
                .flex()
                .child(reveal_on_focus(button, &[surface.project_review_scroll()], window, cx)),
        );
    }
    body
}

fn destination(link: &LinkedProject, target: Option<&LinkedTarget>, p: Palette) -> Div {
    let pair = &link.destination.pair;
    let place = target.map_or_else(|| link.place.folder.clone(), |t| t.place.location(t.copy.as_ref()));
    div()
        .w_full()
        .min_w_0()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(line(format!("Goal on {}", pair.local.name), p.muted, p))
        .child(line(format!("{} on {}", link.name, pair.peer.name), p.text, p).font_weight(FontWeight::SEMIBOLD))
        .child(line(pair.peer.id.0.clone(), p.muted, p))
        .child(line(place, p.text, p))
        .child(line(format!("Project {}", link.place.project), p.muted, p))
}

fn choice(work: &FleetWork) -> String {
    format!(
        "{} · {} · {} · {}",
        work.instance,
        work.model,
        work.effort,
        work.access.description()
    )
}

pub(super) fn form(
    surface: &AgentSurface,
    goals: &GoalsPanel,
    form: &PairedForm,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Vec<AnyElement> {
    let busy = form.pending.is_some();
    let mut body = div()
        .id("goal-machines")
        .w_full()
        .min_w_0()
        .px(px(14.))
        .py(px(8.))
        .flex()
        .flex_col()
        .gap(px(10.));
    let mut footer = controls();
    if let Some(row) = goals.rows.iter().find(|r| form.goal.matches(r)) {
        body = body.child(line(format!("{} · Revision {}", row.text, row.revision), p.text, p).line_clamp(3));
    } else {
        body = body.child(line(
            "This goal changed. Check its current instructions before sending.",
            p.danger(),
            p,
        ));
    }
    match &form.step {
        PairedStep::Machines(links) => {
            if links.is_empty() && !busy {
                body = body.child(line(
                    "No paired project is available. Link a folder in Paired machines, then return to this goal.",
                    p.muted,
                    p,
                ));
            }
            for link in links {
                let pair = &link.destination.pair;
                let button = surface.button(
                    SharedString::from(format!("goal-machine:{}", pair.pairing)),
                    format!("Choose {}", pair.peer.name),
                    action(Pick::Machine(pair.pairing.clone())),
                    !busy,
                    p,
                    cx,
                );
                body = body
                    .child(destination(link, None, p))
                    .child(
                        div()
                            .flex()
                            .child(reveal_on_focus(button, &[surface.project_review_scroll()], window, cx)),
                    );
            }
        }
        PairedStep::Address(_) | PairedStep::Reconnect { .. } => {
            let retry = form.can_retry_contact(goals);
            let (label, _) = address_action(form);
            match &form.step {
                PairedStep::Address(link) => {
                    body = body.child(destination(link, None, p)).child(line(
                        "Check the offered thread and read-only limits. This starts no work.",
                        p.muted,
                        p,
                    ));
                }
                PairedStep::Reconnect { task, paired, .. } => {
                    body = body
                        .child(line(heading(paired), p.text, p))
                        .child(line(format!("Task {task}"), p.muted, p));
                }
                _ => unreachable!(),
            };
            if retry {
                body = body
                    .child(line("Check assignment only asks for a receipt.", p.text, p))
                    .child(line(RETRY_WARNING, p.text, p));
            }
            let guidance = "Use the address shown by fleet accept on that machine.";
            body = body.child(surface.field_group(
                &surface.project_search,
                ("Assignment address", "goal-address"),
                FieldNote::new(line(guidance, p.muted, p), guidance),
                p,
                window,
                cx,
            ));
            if let PairedStep::Reconnect { paired, .. } = &form.step {
                for detail in paired.details(form.goal.revision) {
                    body = body.child(line(detail, p.muted, p));
                }
            }
            let ready = !busy && !form.address.trim().is_empty();
            footer =
                footer.child(surface.primary_button("goal-check-machine", label, action(Pick::Check), ready, p, cx));
            if retry {
                footer = footer.child(
                    surface
                        .button(
                            "goal-retry-contact",
                            "Retry contact",
                            action(Pick::RetryContact),
                            ready,
                            p,
                            cx,
                        )
                        .aria_description(RETRY_WARNING),
                );
            }
        }
        PairedStep::Review {
            link,
            thread,
            target,
            capacity,
            choices,
            selected,
        } => {
            body = body
                .child(destination(link, Some(target), p))
                .child(line(format!("Thread {thread}"), p.muted, p));
            if let Some(capacity) = capacity {
                body = body.child(line(
                    format!(
                        "Destination · {} of {} places in use · {} available",
                        capacity.active, capacity.limit, capacity.available
                    ),
                    p.muted,
                    p,
                ));
                if let Some(depth) = capacity.depth {
                    body = body.child(line(
                        format!("Delegation level {} of {}", depth.level, depth.levels),
                        p.muted,
                        p,
                    ));
                }
                if let Some(branch) = capacity.branch {
                    body = body.child(line(
                        format!("Branch · {} of {} places in use", branch.active, branch.limit),
                        p.muted,
                        p,
                    ));
                }
                if let Some(project) = capacity.project {
                    body = body.child(line(
                        format!(
                            "Project · {} of {} places in use · {} queued",
                            project.active, project.limit, project.queued
                        ),
                        p.muted,
                        p,
                    ));
                }
            }
            if choices.is_empty() || !capacity.is_some_and(|c| c.available > 0) {
                body = body.child(line(
                    "No read-only placement is available. Check the thread and delegation limits on that machine.",
                    p.text,
                    p,
                ));
            } else if let Some(work) = selected.and_then(|n| choices.get(n)) {
                body = body
                    .child(line(choice(work), p.text, p))
                    .child(div().flex().child(surface.button(
                        "goal-change-harness",
                        "Change harness",
                        action(Pick::Change),
                        !busy,
                        p,
                        cx,
                    )))
                    .child(line(
                        "Write a brief for this assignment. The goal text, conversation and files stay here.",
                        p.muted,
                        p,
                    ));
                let field = &surface.goal_form().brief;
                let focused = field.focus_handle(cx).is_focused(window);
                if busy {
                    body = body.child(line(form.brief.clone(), p.text, p));
                } else {
                    let input = field_box(focused, p)
                        .id("goal-brief")
                        .min_h(p.grow(76.))
                        .py(px(6.))
                        .flex()
                        .child(field.clone())
                        .child(surface.visible_control("goal-brief".into()));
                    body = body.child(reveal_group(
                        input,
                        focused,
                        "Assignment brief",
                        surface.project_review_scroll(),
                        window,
                        cx,
                    ));
                }
                if field.read(cx).pasting_comment() {
                    body = body.child(line("Pasting text…", p.muted, p));
                } else if let Some(error) = form.paste_error {
                    let message = match error {
                        crate::agent::controller::PasteFailure::Incomplete => {
                            "Paste failed. Try again or edit the brief."
                        }
                        crate::agent::controller::PasteFailure::TooLong => {
                            "The brief would exceed 24 KiB. Paste less or edit the brief."
                        }
                    };
                    body = body.child(line(message, p.danger(), p));
                }
                let enabled = surface.goal_form().can_send_brief(form, cx)
                    && goals
                        .rows
                        .iter()
                        .any(|r| form.goal.matches(r) && r.state == GoalState::Open);
                footer = footer.child(
                    surface
                        .primary_button("goal-send", "Send assignment", action(Pick::Send), enabled, p, cx)
                        .aria_keyshortcuts("Control+Enter"),
                );
            } else {
                body = body.child(line("Choose a harness, Model, effort and read-only access.", p.text, p));
                for (index, work) in choices.iter().enumerate() {
                    let label = choice(work);
                    let button = surface
                        .button(
                            SharedString::from(format!("goal-harness:{index}")),
                            "Choose",
                            action(Pick::Choose(index)),
                            !busy,
                            p,
                            cx,
                        )
                        .aria_description(label.clone());
                    body = body
                        .child(line(label, p.text, p))
                        .child(div().flex().child(reveal_on_focus(
                            button,
                            &[surface.project_review_scroll()],
                            window,
                            cx,
                        )));
                }
            }
        }
    }
    if busy {
        body = body.child(
            status("goal-contact", "Waiting for Lever…", p)
                .relative()
                .child(surface.control("goal-contact".into(), false)),
        );
    }
    footer = footer.child(surface.button(
        "goal-back",
        "Back to goals",
        ThreadAction::Goal(GoalAction::Back),
        true,
        p,
        cx,
    ));
    vec![
        surface.scrolling_form(body, p).into_any_element(),
        footer.into_any_element(),
    ]
}

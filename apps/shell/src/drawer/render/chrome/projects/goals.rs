mod capacity;
mod details;
mod paired;

use super::*;
use crate::agent::controller::{GoalAction, GoalCopies, GoalEdit, GoalTarget, GoalsPanel};
use crate::drawer::focus::{reveal_chosen_row, reveal_on_focus};
use crate::drawer::render::forks::relation;
use crate::drawer::render::notes::{field_box, line};
use crowbar_protocol::lever::{GoalDestination, GoalLink, GoalRevision, GoalState, unmatched_helper_notice};

const SESSION_JOBS: &str = "Scheduled jobs continue. Stop thread ends them.";

pub(super) fn title(goals: &GoalsPanel, project: &ProjectFormState) -> String {
    if let Some(form) = &goals.paired {
        return if matches!(form.step, crate::agent::controller::PairedStep::Reconnect { .. }) {
            paired::address_action(form).0
        } else {
            "Send to a linked project"
        }
        .into();
    }
    if goals.ready
        && let Some(edit) = &goals.edit
    {
        return if edit.correct {
            "Correct goal"
        } else if edit.target.is_some() {
            "Edit goal"
        } else {
            "New goal"
        }
        .into();
    }
    if goals.history.is_some() {
        return "Goal history".into();
    }
    project
        .get(&goals.project)
        .map_or_else(|| "Goals".into(), |p| format!("Goals for {}", p.name))
}

pub(super) fn shortcuts(goals: &GoalsPanel) -> &'static [&'static str] {
    if goals.saving() || !goals.ready {
        &["Esc close"]
    } else if let Some(form) = &goals.paired {
        if form.writing() {
            &["Ctrl+Enter send", "Esc back"]
        } else if form.addressing() {
            paired::address_action(form).1
        } else {
            &["Tab next", "PgUp/Dn read", "Esc back"]
        }
    } else if goals.retry {
        &["PgUp/Dn read", "Enter retry", "Esc close"]
    } else if goals.conflict().is_some() {
        &["Tab next", "Alt+C cancel draft", "Esc back"]
    } else if goals.edit.is_some() {
        &["Tab next", "Ctrl+Enter save", "Alt+C cancel draft", "Esc back"]
    } else if goals.history.is_some() {
        &["↑↓ revision", "I source", "PgUp/Dn read", "Esc back"]
    } else if goals.latest.is_none() {
        &["Esc close"]
    } else if goals.current().is_some_and(|row| {
        row.state == GoalState::Open
            && goals
                .status
                .get(&row.goal)
                .is_some_and(|status| status.single_version_group().is_some())
    }) {
        &["↑↓ move", "A versions", "Tab links", "H history", "Esc close"]
    } else if goals.current().is_some_and(|row| goals.status.contains_key(&row.goal)) {
        &["↑↓ move", "O open", "I source", "Tab links", "H history", "Esc close"]
    } else {
        match goals.current().map(|row| &row.state) {
            None => &["N new", "Esc close"],
            Some(GoalState::Finished) if goals.idle => &["↑↓ move", "N new", "H history", "R reopen", "Esc close"],
            Some(GoalState::Stopped) => &["↑↓ move", "N new", "H history", "R resume", "Esc close"],
            Some(GoalState::Open) if goals.idle && goals.current().is_some_and(|goal| goal.scope.is_none()) => &[
                "↑↓ move",
                "N new",
                "M message",
                "C correct",
                "H history",
                "S stop",
                "F finish",
                "Esc close",
            ],
            Some(GoalState::Open) => &[
                "↑↓ move",
                "N new",
                "M message",
                "C correct",
                "H history",
                "S stop",
                "Esc close",
            ],
            Some(_) => &["↑↓ move", "N new", "H history", "Esc close"],
        }
    }
}

fn controls() -> Div {
    div()
        .w_full()
        .flex_none()
        .px(px(12.))
        .py(px(8.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
}

fn status(id: &'static str, text: impl Into<String>, p: Palette) -> Stateful<Div> {
    let text = text.into();
    line(text.clone(), p.muted, p)
        .id(id)
        .role(Role::Status)
        .aria_label(text)
        .px(px(14.))
        .py(px(6.))
}

fn revision_actions(
    surface: &AgentSurface,
    goals: &GoalsPanel,
    drafts: bool,
    p: Palette,
    cx: &mut Context<AgentSurface>,
) -> Div {
    let ready = goals.can_change();
    let mut actions = controls();
    if let Some(source) = &goals.latest {
        let add = ThreadAction::Goal(GoalAction::Add(source.turn));
        actions = actions.child(
            surface
                .primary_button("goal-add", "New goal", add, ready, p, cx)
                .aria_keyshortcuts("N")
                .aria_description(format!("From your message in turn {}", source.turn)),
        );
    }
    if drafts {
        actions = actions.child(
            surface
                .button(
                    "goal-resume",
                    "Resume draft",
                    ThreadAction::Goal(GoalAction::Resume),
                    ready,
                    p,
                    cx,
                )
                .aria_keyshortcuts("D")
                .aria_description("Return to an unfinished goal in this conversation"),
        );
    }
    if let Some(row) = goals.current() {
        let target = GoalTarget::from(row);
        let mut control = |id: &'static str, name: &'static str, shortcut: &'static str, action, enabled| {
            let available = if matches!(action, GoalAction::Stop(_)) {
                goals.can_stop()
            } else {
                ready
            };
            surface
                .button(id, name, ThreadAction::Goal(action), available && enabled, p, cx)
                .aria_keyshortcuts(shortcut)
                .aria_description(format!("{} · Revision {}", row.text, row.revision))
        };
        if row.state == GoalState::Open {
            actions = actions
                .child(control(
                    "goal-message",
                    "Message",
                    "M",
                    GoalAction::Message(target.clone()),
                    true,
                ))
                .child(
                    control(
                        "goal-correct",
                        "Correct",
                        "C",
                        GoalAction::Correct(target.clone()),
                        true,
                    )
                    .aria_description("Replace instructions and stop earlier work on this goal. Nothing restarts."),
                )
                .child(
                    control("goal-edit", "Edit", "Enter", GoalAction::Edit(target.clone()), true)
                        .aria_description("Edit wording and keep work running."),
                );
        }
        actions = actions.child(control(
            "goal-history",
            "History",
            "H",
            GoalAction::History(target.clone()),
            true,
        ));
        if let Some(saved) = goals
            .status
            .get(&row.goal)
            .and_then(|status| status.integration.as_ref())
        {
            actions = actions.child(
                control(
                    "goal-review-result",
                    "Review result",
                    "V",
                    GoalAction::Copies(target.clone(), GoalCopies::Result(saved.point.clone())),
                    true,
                )
                .aria_description("Inspect the destination, its last project check and recovery choices."),
            );
        }
        if row.state == GoalState::Open {
            actions = actions.child(control(
                "goal-machine",
                "Send to machine",
                "L",
                GoalAction::Paired(crate::agent::controller::PairedGoalAction::SendTo(target.clone())),
                true,
            ));
            actions = actions.child(
                control(
                    "goal-copies",
                    "Compare copies",
                    "P",
                    GoalAction::Copies(target.clone(), GoalCopies::Project),
                    true,
                )
                .aria_description("Choose changes for this goal. The project stays unchanged until you apply them."),
            );
        }
        actions = match row.state {
            GoalState::Open => actions
                .child(control(
                    "goal-finish",
                    "Finish",
                    "F",
                    GoalAction::Finish(target.clone()),
                    goals.idle && row.scope.is_none(),
                ))
                .child(
                    control("goal-stop", "Stop goal", "S", GoalAction::Stop(target), true).aria_description(format!(
                        "{} · {}. {}{} Actions may already have taken effect.",
                        row.text,
                        row.stop_scope(),
                        if goals.session_jobs {
                            SESSION_JOBS
                        } else {
                            "Other work continues."
                        },
                        unmatched_helper_notice(goals.unmatched_helpers).map_or_default(|notice| format!(" {notice}"))
                    )),
                ),
            GoalState::Stopped => actions.child(
                control(
                    "goal-resume-work",
                    "Resume goal",
                    "R",
                    GoalAction::ResumeWork(target),
                    true,
                )
                .aria_description("Allow new work. Nothing restarts."),
            ),
            GoalState::Finished => actions.child(control(
                "goal-reopen",
                "Reopen",
                "R",
                GoalAction::Reopen(target),
                goals.idle,
            )),
            _ => actions,
        };
    }
    actions
}

fn row(
    details: details::Details<'_>,
    index: usize,
    on: bool,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let details::Details {
        surface,
        goals,
        goal,
        p,
        ..
    } = details;
    let select = GoalAction::Select(GoalTarget::from(goal));
    let id = select.control();
    let scroll = surface.project_review_scroll();
    let long = goal.text.contains('\n') || goal.text.chars().nth(88).is_some();
    let activity = goals.status.get(&goal.goal);
    let state = activity.map_or_else(|| goal.state.label(), |s| s.kind.label());
    let count = activity.map_or(0, crowbar_protocol::lever::GoalStatus::request_count);
    let mut label = if count > 1 {
        format!("{state} · Revision {} · {count} requests", goal.revision)
    } else {
        format!("{state} · Revision {}", goal.revision)
    };
    if !goal.pending_stops.is_empty() {
        label.push_str(" · Stop pending");
    }
    if !on && let Some(summary) = capacity::counts(goals, &goal.goal) {
        label.push_str(" · ");
        label.push_str(&summary);
    }
    let mut item = div()
        .id(SharedString::from(id.clone()))
        .role(Role::ListItem)
        .aria_label(format!("{}\n{}\nSource message {}", label, goal.text, goal.turn))
        .when(on, StatefulInteractiveElement::aria_active_descendant)
        .relative()
        .w_full()
        .min_w_0()
        .flex_none()
        .px(px(10.))
        .py(px(9.))
        .rounded(px(style::RADIUS_M))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(surface.visible_control(id))
        .child(line(label, p.muted, p))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex_none()
                .text_size(p.interface.px(style::BODY))
                .line_height(p.interface.line(20.))
                .text_color(rgb(p.text))
                .when(!on || long, |row| row.line_clamp(2))
                .child(goal.text.clone()),
        );
    if let Some(activity) = activity {
        let next = line(activity.next.clone(), p.muted, p).when(!on, |line| line.line_clamp(2));
        item = item.child(
            next.id(SharedString::from(format!("goal-next:{}", goal.goal)))
                .role(Role::Label)
                .aria_label(activity.next.clone()),
        );
    }
    if !on {
        return item
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::mix(p.elevated(), p.text, 0.04))))
            .on_click(cx.listener(move |this, _, w, cx| this.action(ThreadAction::Goal(select.clone()), w, cx)));
    }
    item = item.child(details.source(window, cx));
    if let Some(activity) = activity {
        item = item.child(details.work(activity, window, cx));
    }
    if long {
        item = item.child(line(goal.text.clone(), p.text, p));
    }
    if goals.history.is_none() {
        if let Some(queue) = &goals.capacity {
            for task in queue.for_goal(Some(&goal.goal)) {
                if !activity.is_some_and(|s| s.tasks.iter().any(|detail| detail.id == task.task)) {
                    item = item.child(capacity::assignment(surface, task, p));
                }
            }
        }
        for thread in &goal.pending_stops {
            let notice = crowbar_protocol::lever::paired_stop_notice(thread);
            item = item.child(
                line(notice.clone(), p.text, p)
                    .id(SharedString::from(format!("goal-stop-pending-{thread}")))
                    .role(Role::Status)
                    .aria_label(notice),
            );
        }
        let description = match goal.state {
            GoalState::Open => Some(format!(
                "Stop scope · {}\nOther work continues. Actions may already have taken effect.",
                goal.stop_scope()
            )),
            GoalState::Stopped => Some(
                "Resume allows new work. Nothing restarts. Earlier waits and reports stay held. Check what already took effect.".into()
            ),
            _ => None,
        };
        if let Some(description) = description {
            item = item.child(
                line(description.clone(), p.muted, p)
                    .id("goal-scope")
                    .role(Role::Status)
                    .aria_label(description),
            );
        }
    }
    for (name, text) in [("Done when", &goal.done_when), ("Stop when", &goal.stop_when)] {
        if let Some(text) = text {
            item = item.child(line(format!("{name}  {text}"), p.text, p));
        }
    }
    if goals.history.is_none() && !goal.has_activity(activity) && goal.state == GoalState::Open {
        item = item.child(line("No message or assignment sent for this goal.", p.muted, p));
    }
    for work in &goal.continuations {
        let key = work.wait.as_ref().or(work.task.as_ref()).map_or("Work", String::as_str);
        let turn = work.return_turn.unwrap_or(work.source_turn);
        let id = format!("goal-return:{}:{}:{key}:{turn}", goal.goal, goal.revision);
        let text = work.label();
        let label = if work.return_turn.is_some() {
            format!("Open return · Turn {turn}")
        } else {
            format!("Open request · Turn {turn}")
        };
        item = item
            .child(
                line(text.clone(), p.text, p)
                    .id(SharedString::from(format!("{id}-details")))
                    .role(Role::Status)
                    .aria_label(text),
            )
            .child(details.link(
                GoalLink {
                    thread: work.thread.clone(),
                    turn,
                    target: GoalDestination::Continuation {
                        id: key.to_owned(),
                        wait: work.wait.is_some(),
                        history: goals.history.is_some(),
                    },
                },
                label,
                window,
                cx,
            ));
    }
    if goal.earlier_continuations {
        item = item.child(line("Check Waiting and Tasks for more work on this goal.", p.muted, p));
    }
    for (at, route) in goal.routes.iter().enumerate() {
        let text = format!("Revision {} · {}", route.revision, route.label());
        let id = format!("goal-route:{}:{}:{at}", goal.goal, goal.revision);
        item = item.child(
            line(text.clone(), p.text, p)
                .id(SharedString::from(format!("{id}-details")))
                .role(Role::Label)
                .aria_label(text),
        );
        if let Some(child) = &route.destination
            && !route.independent
            && !route.unavailable
        {
            let label = if route.task.is_some() {
                format!("Open assignment {} · Turn {}", at + 1, child.turn)
            } else {
                format!("Open message · Turn {}", child.turn)
            };
            item = item.child(details.link(
                GoalLink {
                    thread: child.thread.clone(),
                    turn: child.turn,
                    target: GoalDestination::Route {
                        index: at,
                        history: goals.history.is_some(),
                    },
                },
                label,
                window,
                cx,
            ));
        }
    }
    if goal.earlier_routes {
        item = item.child(line(
            "Check assignments in the conversation for earlier work.",
            p.muted,
            p,
        ));
    }
    if let Some(turn) = goal.changed_turn.filter(|n| *n != goal.turn) {
        item = item.child(details.link(
            GoalLink {
                thread: goals.thread.clone(),
                turn,
                target: GoalDestination::Instruction,
            },
            format!("Requested in turn {turn}"),
            window,
            cx,
        ));
    }
    item.bg(rgb(style::popover_row_focus(p)))
        .child(line(format!("Original message · Turn {}", goal.turn), p.muted, p))
        .child(line(goal.source.clone(), p.text, p))
        .child(line(attribution(goal), p.muted, p))
        .child(line(goal.goal.clone(), p.muted, p))
        .child(reveal_chosen_row(scroll, index, surface.goal_form().placed.clone()))
}

fn attribution(goal: &GoalRevision) -> String {
    let ago = style::ago(agent::unix_now(), goal.changed);
    let when = if ago == "now" {
        "just now".to_owned()
    } else {
        format!("{ago} ago")
    };
    format!("{} · {} · {when}", goal.change.label(), goal.actor.label())
}

fn editor(
    surface: &AgentSurface,
    goals: &GoalsPanel,
    edit: &GoalEdit,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Vec<AnyElement> {
    let form = surface.goal_form();
    let mut body = div()
        .w_full()
        .min_w_0()
        .px(px(12.))
        .py(px(6.))
        .flex()
        .flex_col()
        .gap(px(10.));
    let mut source = format!("From message {} · {}", edit.source.turn, edit.source.message);
    if edit.source.shortened {
        source.push('…');
    }
    body = body.child(line(source, p.muted, p).line_clamp(3));
    if edit.correct {
        body = body.child(status("goal-correction-warning",
            "Correcting this goal stops earlier work on it. Check what already took effect before sending another message.", p));
    } else if edit.target.is_some() {
        body = body.child(line(
            "Editing wording keeps work running. Use Correct to replace earlier instructions.",
            p.muted,
            p,
        ));
    }
    if edit.source.shortened {
        body = body.child(line(
            "This message is long. Write the result you want below.",
            p.text,
            p,
        ));
    }
    for (index, (name, id)) in [
        ("Goal", "goal-text"),
        ("Done when · optional", "goal-done"),
        ("Stop when · optional", "goal-stop"),
    ]
    .into_iter()
    .enumerate()
    {
        let field = &form.fields[index];
        let focused = field.focus_handle(cx).is_focused(window);
        body = body.child(
            div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(line(name, p.muted, p).font_weight(FontWeight::SEMIBOLD))
                .child(
                    field_box(focused, p)
                        .min_h(p.grow(if index == 0 { 64. } else { 42. }))
                        .py(px(6.))
                        .flex()
                        .child(field.clone())
                        .child(surface.control(id.into(), false)),
                ),
        );
    }
    body = body.child(line("Saving a goal sends no message.", p.muted, p));
    let mut parts = Vec::new();
    if let Some((message, pending)) = form.paste_status(cx) {
        parts.push(
            status("goal-paste", message, p)
                .when(!pending, |notice| notice.role(Role::Alert))
                .into_any_element(),
        );
    }
    if let Some(changed) = goals.conflict() {
        let notice = format!(
            "Revision {} was saved elsewhere. Go back to edit it. Your draft stays here.",
            changed.revision
        );
        parts.push(
            status("goal-conflict", notice, p)
                .role(Role::Alert)
                .relative()
                .child(surface.control("goal-conflict".into(), false))
                .into_any_element(),
        );
        body = body.child(line(format!("Current wording  {}", changed.text), p.text, p));
    }
    let words = form.words(cx);
    let enabled =
        goals.can_change() && form.can_save(cx) && goals.conflict().is_none() && !words.text.trim().is_empty();
    let save = ThreadAction::Goal(GoalAction::Save(words));
    let label = if edit.correct {
        "Correct goal"
    } else if edit.target.is_some() {
        "Save changes"
    } else {
        "Save goal"
    };
    parts.push(
        surface
            .scrolling_form(div().id("goal-editor").child(body), p)
            .into_any_element(),
    );
    parts.push(
        controls()
            .child(
                surface
                    .primary_button("goal-save", label, save, enabled, p, cx)
                    .aria_keyshortcuts("Control+Enter"),
            )
            .child(
                surface
                    .button(
                        "goal-cancel",
                        "Cancel draft",
                        ThreadAction::Goal(GoalAction::Cancel),
                        true,
                        p,
                        cx,
                    )
                    .aria_keyshortcuts("Alt+C"),
            )
            .into_any_element(),
    );
    parts
}

fn retry_wording(goals: &GoalsPanel, p: Palette) -> Option<Stateful<Div>> {
    let mut body = div()
        .id("goal-pending")
        .w_full()
        .min_w_0()
        .px(px(14.))
        .flex()
        .flex_col()
        .gap(px(8.));
    let label = |id: &'static str, wording: String| {
        line(wording.clone(), p.text, p)
            .id(id)
            .role(Role::Label)
            .aria_label(wording)
    };
    if let Some(edit) = &goals.edit {
        if edit.correct {
            body = body.child(label("goal-pending-action", "Correct goal · Stop earlier work".into()));
        }
        for (id, name, value) in [
            ("goal-pending-text", "Goal", &edit.words.text),
            ("goal-pending-done", "Done when", &edit.words.done_when),
            ("goal-pending-stop", "Stop when", &edit.words.stop_when),
        ] {
            if !value.is_empty() {
                body = body.child(label(id, format!("{name}  {value}")));
            }
        }
    } else {
        let (action, revision, goal) = goals.retry_transition()?;
        body = body
            .child(label(
                "goal-pending-action",
                format!("{action} · {} · Revision {revision}", goal.goal),
            ))
            .child(label("goal-pending-text", format!("Current wording  {}", goal.text)));
    }
    Some(body)
}

fn another_page(
    surface: &AgentSurface,
    goals: &GoalsPanel,
    index: usize,
    previous: bool,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let (id, label) = if previous {
        ("goals-previous", format!("Show earlier · {} above", index + 1))
    } else {
        ("goals-next", format!("Show more · {} below", goals.rows.len() - index))
    };
    let button = relation(id, label, true, p).child(surface.visible_control(id.into()));
    let target = GoalTarget::from(&goals.rows[index]);
    activate_button(
        reveal_on_focus(button, &[surface.project_review_scroll()], window, cx),
        move |surface, w, cx| surface.action(ThreadAction::Goal(GoalAction::Select(target.clone())), w, cx),
        cx,
    )
}

pub(super) fn panel(
    surface: &AgentSurface,
    controller: &AgentRenderSnapshot,
    goals: &GoalsPanel,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    if let Some(error) = &goals.error {
        parts.push(
            status("goal-error", error.clone(), p)
                .role(Role::Alert)
                .into_any_element(),
        );
    }
    if goals.saving() {
        parts.push(status("goal-saving", "Saving goal…", p).into_any_element());
    } else if !goals.ready && !goals.reading() {
        if controller.state.connected() {
            parts.push(
                controls()
                    .child(surface.button(
                        "goal-reload",
                        "Read again",
                        ThreadAction::Goal(GoalAction::Reload),
                        true,
                        p,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
    } else if !goals.ready {
        parts.push(status("goal-loading", "Reading goals…", p).into_any_element());
    } else if goals.retry {
        parts.push(
            status(
                "goal-unconfirmed",
                "The save is unconfirmed. Retry the same change to check it.",
                p,
            )
            .into_any_element(),
        );
        if let Some(body) = retry_wording(goals, p) {
            parts.push(surface.scrolling_form(body, p).into_any_element());
        }
        parts.push(
            controls()
                .child(surface.primary_button(
                    "goal-retry",
                    "Retry save",
                    ThreadAction::Goal(GoalAction::Retry),
                    true,
                    p,
                    cx,
                ))
                .into_any_element(),
        );
    } else if let Some(form) = &goals.paired {
        parts.extend(paired::form(surface, goals, form, p, window, cx));
    } else if let Some(edit) = &goals.edit {
        parts.extend(editor(surface, goals, edit, p, window, cx));
    } else {
        let history = goals.history.is_some();
        let mut list = div()
            .id("goals")
            .role(Role::List)
            .aria_label(if history { "Goal revisions" } else { "Project goals" })
            .px(px(6.))
            .flex()
            .flex_col()
            .gap(px(3.));
        if !history {
            if let Some(queue) = &goals.capacity {
                let summary = capacity::summary(surface, queue, p);
                if window.viewport_size().height >= p.grow(520.) {
                    parts.push(summary.into_any_element());
                } else {
                    list = list.child(summary);
                }
            }
            if let Some(source) = &goals.latest {
                let label = format!("Latest turn you started · {}\n{}", source.turn, source.message);
                list = list.child(
                    line(label.clone(), p.muted, p)
                        .id("goal-latest")
                        .role(Role::Label)
                        .aria_label(label)
                        .line_clamp(3)
                        .px(px(10.))
                        .py(px(6.)),
                );
            }
            if !goals.idle {
                list = list.child(status(
                    "goals-busy",
                    "Wait for the conversation to be idle to finish or reopen a goal.",
                    p,
                ));
            }
        }
        if goals.rows.is_empty() {
            let hint = if goals.latest.is_some() {
                "No goals yet. Choose New goal to record a result from this turn."
            } else {
                "Send a message in this project conversation before recording a goal."
            };
            list = list.child(status("goals-empty", hint, p));
        }
        let selected = goals.selected();
        const PAGE: usize = 20;
        let start = selected.unwrap_or_default() / PAGE * PAGE;
        let end = (start + PAGE).min(goals.rows.len());
        if start > 0 {
            list = list.child(another_page(surface, goals, start - 1, true, p, window, cx));
        }
        let restore = goals.restored.as_ref().and_then(|(session, place)| {
            let first = surface.goal_form().restored.replace(Some(*session)) != Some(*session);
            first.then_some((*session, place.as_ref()))
        });
        for index in start..end {
            let details = details::Details {
                surface,
                goals,
                goal: &goals.rows[index],
                controller,
                p,
                restore,
            };
            list = list.child(row(details, index, selected == Some(index), window, cx));
        }
        if end < goals.rows.len() {
            list = list.child(another_page(surface, goals, end, false, p, window, cx));
        }
        if !history && let Some(queue) = &goals.capacity {
            list = capacity::other_work(surface, list, queue, p);
        }
        parts.push(surface.scrolling_form(list, p).into_any_element());
        if !history {
            if let Some(notice) = unmatched_helper_notice(goals.unmatched_helpers) {
                parts.push(status("goal-unmatched-helpers", notice, p).into_any_element());
            }
            if goals.session_jobs {
                parts.push(status("goal-session-jobs", SESSION_JOBS, p).into_any_element());
            }
            parts
                .push(revision_actions(surface, goals, controller.project.has_goal_drafts(), p, cx).into_any_element());
        }
    }
    parts
}

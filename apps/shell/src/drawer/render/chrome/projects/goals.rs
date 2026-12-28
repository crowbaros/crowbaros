use super::*;
use crate::agent::controller::{GoalAction, GoalEdit, GoalTarget, GoalsPanel};
use crate::drawer::focus::{reveal_chosen_row, reveal_on_focus};
use crate::drawer::render::forks::relation;
use crate::drawer::render::notes::{field_box, line};
use crowbar_protocol::lever::{ForkMessage, ForkPoint, GoalRevision, GoalState, unmatched_helper_notice};

const SESSION_JOBS: &str = "Scheduled jobs continue. Stop thread ends them.";

pub(super) fn title(goals: &GoalsPanel, project: &ProjectFormState) -> String {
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
    } else if goals.retry {
        &["PgUp/Dn read", "Enter retry", "Esc close"]
    } else if goals.conflict().is_some() {
        &["Tab next", "Alt+C cancel draft", "Esc back"]
    } else if goals.edit.is_some() {
        &["Tab next", "Ctrl+Enter save", "Alt+C cancel draft", "Esc back"]
    } else if goals.history.is_some() {
        &["↑↓ revision", "PgUp/Dn read", "Esc back"]
    } else if goals.latest.is_none() {
        &["Esc close"]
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
            surface
                .button(id, name, ThreadAction::Goal(action), ready && enabled, p, cx)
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
    surface: &AgentSurface,
    goals: &GoalsPanel,
    index: usize,
    on: bool,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Stateful<Div> {
    let goal = &goals.rows[index];
    let select = GoalAction::Select(GoalTarget::from(goal));
    let id = select.control();
    let scroll = surface.project_review_scroll();
    let mut label = format!("{} · Revision {}", goal.state.label(), goal.revision);
    if !goal.pending_stops.is_empty() {
        label.push_str(" · Stop pending");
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
                .when(!on, |row| row.line_clamp(2))
                .child(goal.text.clone()),
        );
    if !on {
        return item
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(style::mix(p.elevated(), p.text, 0.04))))
            .on_click(cx.listener(move |this, _, w, cx| this.action(ThreadAction::Goal(select.clone()), w, cx)));
    }
    if goals.history.is_none() {
        for thread in &goal.pending_stops {
            let notice = format!(
                "Stop is pending on another machine. Run crowbar-agent tasks {thread} and use fleet sync for each task marked “Stop requested”."
            );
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
    let mut link = |id: String, label: String, thread: String, turn: u64| {
        let target = GoalTarget::from(goal);
        let owner = goals.thread.clone();
        let enabled = surface.thread_link_enabled(&thread, true, cx);
        let label = if enabled.is_none() {
            format!("{label} · Unavailable")
        } else {
            label
        };
        let button = relation(&id, label, enabled == Some(true), p).child(surface.visible_control(id));
        let container = div().min_w_0().w_full().ml(px(-6.));
        if enabled != Some(true) {
            return container.child(button);
        }
        let button = activate_button(
            reveal_on_focus(button, &[scroll], window, cx),
            move |this, w, cx| {
                if this.thread_link_enabled(&thread, true, cx) == Some(true)
                    && this.goals_panel(cx).is_some_and(|panel| {
                        panel.thread == owner && panel.ready && panel.current().is_some_and(|row| target.matches(row))
                    })
                {
                    let point = ForkPoint {
                        turn,
                        message: ForkMessage::Message,
                    };
                    this.action(ThreadAction::CancelMakeProject, w, cx);
                    this.open_thread_link(thread.clone(), Some(point), w, cx);
                }
            },
            cx,
        );
        container.child(button)
    };
    if goals.history.is_none() && goal.routes.is_empty() && goal.scope.is_none() && goal.state == GoalState::Open {
        item = item.child(line("No message or assignment sent for this goal.", p.muted, p));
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
        if let Some(child) = &route.destination {
            let label = if route.task.is_some() {
                format!("Open assignment {} · Turn {}", at + 1, child.turn)
            } else {
                format!("Open message · Turn {}", child.turn)
            };
            item = item.child(link(id, label, child.thread.clone(), child.turn));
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
        item = item.child(link(
            format!("goal-request:{}:{}", goal.goal, goal.revision),
            format!("Requested in turn {turn}"),
            goals.thread.clone(),
            turn,
        ));
    }
    let source = link(
        format!("goal-source:{}:{}", goal.goal, goal.revision),
        format!("Source · Message {}", goal.turn),
        goals.thread.clone(),
        goal.turn,
    );
    item.bg(rgb(style::popover_row_focus(p)))
        .child(source)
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
        for index in 0..goals.rows.len() {
            list = list.child(row(surface, goals, index, selected == Some(index), p, window, cx));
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

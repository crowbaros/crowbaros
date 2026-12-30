use super::*;
use crate::agent::controller::GoalPlace;
use crate::drawer::focus::{reveal_picker_row, track_picker_focus_with};
use crate::drawer::workspace::{Action, Choice};
use crowbar_protocol::lever::{GoalStatus, GoalTask};

pub(super) struct Details<'a> {
    pub(super) surface: &'a AgentSurface,
    pub(super) goals: &'a GoalsPanel,
    pub(super) goal: &'a GoalRevision,
    pub(super) controller: &'a AgentRenderSnapshot,
    pub(super) p: Palette,
    pub(super) restore: Option<(u64, &'a GoalPlace)>,
}

impl Details<'_> {
    pub(super) fn link(
        &self,
        link: GoalLink,
        label: String,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) -> Stateful<Div> {
        let place = GoalPlace {
            target: self.goal.into(),
            history: self.goals.history.is_some(),
            link,
            version_group: None,
            offset: 0,
            selection: None,
        };
        let id = place.control();
        let focus_id = match &place.link.target {
            GoalDestination::Continuation { id: key, wait, .. }
                if !wait
                    || self
                        .goal
                        .continuations
                        .iter()
                        .filter(|c| c.wait.as_ref() == Some(key))
                        .count()
                        == 1 =>
            {
                format!("goal-dependency:{}:{}:{key}", self.goal.goal, self.goal.revision)
            }
            _ => id.clone(),
        };
        let button = relation(&focus_id, label, true, self.p)
            .aria_description(format!("{} · Turn {}", place.link.thread, place.link.turn))
            .child(self.surface.visible_control(id));
        let button = self.focus_link(button, &focus_id, |saved| saved.link == place.link, window, cx);
        activate_button(
            button,
            move |surface, w, cx| {
                let mut place = place.clone();
                place.offset = f32::from(surface.project_review_scroll().offset().y).round() as i32;
                surface.action(ThreadAction::Goal(GoalAction::Follow(Box::new(place))), w, cx);
            },
            cx,
        )
    }

    fn focus_link(
        &self,
        button: Stateful<Div>,
        focus_id: &str,
        matches: impl FnOnce(&GoalPlace) -> bool,
        window: &mut Window,
        cx: &mut Context<AgentSurface>,
    ) -> Stateful<Div> {
        let handle = window
            .use_keyed_state(("goal-link", gpui::hash(&focus_id)), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let (button, focus) = track_picker_focus_with(button, Some(&handle), window, cx);
        if let Some((session, saved)) = self.restore
            && saved.target.id == self.goal.goal
            && matches(saved)
        {
            let offset = px(saved.offset as f32);
            let previous = window.focused(cx);
            cx.defer_in(window, move |surface, w, cx| {
                if previous.as_ref().is_some_and(|focus| !focus.is_focused(w))
                    || !handle.is_rendered(w)
                    || surface
                        .goals_panel(cx)
                        .and_then(|panel| panel.restored.as_ref())
                        .is_none_or(|(key, _)| *key != session)
                {
                    return;
                }
                let scroll = surface.project_review_scroll();
                scroll.set_offset(point(px(0.), offset.clamp(-scroll.max_offset().y, px(0.))));
                w.focus(&handle, cx);
                cx.notify();
            });
        }
        button.when(focus.reveal, |button| {
            button.child(reveal_picker_row(&[self.surface.project_review_scroll()]))
        })
    }

    pub(super) fn source(&self, window: &mut Window, cx: &mut Context<AgentSurface>) -> Stateful<Div> {
        self.link(
            GoalLink {
                thread: self.goals.thread.clone(),
                turn: self.goal.turn,
                target: GoalDestination::Source,
            },
            format!("Source · Message {}", self.goal.turn),
            window,
            cx,
        )
        .aria_keyshortcuts("I")
    }

    pub(super) fn work(&self, status: &GoalStatus, window: &mut Window, cx: &mut Context<AgentSurface>) -> Div {
        let p = self.p;
        let muted = |text: String| line(text, p.muted, p);
        let mut body = div().w_full().min_w_0().flex_none().flex().flex_col().gap(px(4.));
        if let Some(turn) = status.instruction_turn {
            let link = GoalLink {
                thread: self.goals.thread.clone(),
                turn,
                target: GoalDestination::Message,
            };
            body = body.child(self.link(link, format!("Your latest message · Turn {turn}"), window, cx));
        }
        for (index, link) in status.requests.iter().enumerate() {
            let kind = if link.share { "Share request" } else { "Request" };
            let label = format!("{kind} {} · Turn {}", index + 1, link.turn);
            body = body
                .child(self.link(GoalLink::for_request(link), label, window, cx))
                .child(muted(format!("{} · {}", link.thread, link.request)));
        }
        for ask in &status.desktop_asks {
            let label = format!("Desktop ask · Turn {}", ask.turn);
            body = body
                .child(self.link(GoalLink::for_desktop_ask(ask), label, window, cx))
                .child(muted(format!("{} · {}", ask.thread, ask.id)));
        }
        if let Some(saved) = &status.integration {
            body = body.child(muted(format!(
                "Recovery point {} · Selected for revision {}",
                saved.point, saved.revision
            )));
            if let Some(destination) = &self.goals.destination {
                body = body.child(
                    line(destination.clone(), p.text, p)
                        .id("goal-destination")
                        .role(Role::Status)
                        .aria_label(destination.clone()),
                );
                body = body.child(muted(
                    "Review the result again after editing files outside Lever.".into(),
                ));
            }
            body = body.child(muted(crowbar_protocol::lever::GOAL_INTEGRATION_LIMITS.into()));
        } else {
            for copy in status.proposed_copies() {
                let label = format!("Proposed in copy {copy}");
                body = body.child(
                    muted(label.clone())
                        .id(format!("goal-proposal-{copy}"))
                        .role(Role::Status)
                        .aria_label(label),
                );
            }
        }
        for decision in &status.decisions {
            let link = GoalLink {
                thread: decision.thread.clone(),
                turn: decision.turn,
                target: GoalDestination::Decision {
                    id: decision.request.clone(),
                },
            };
            body = body
                .child(self.link(link, format!("Answered request · Turn {}", decision.turn), window, cx))
                .child(muted(format!("{} · {}", decision.thread, decision.request)));
        }
        if let Some(result) = &status.result {
            let link = GoalLink {
                thread: result.thread.clone(),
                turn: result.turn,
                target: GoalDestination::Result {
                    reply: result.has_answer(),
                },
            };
            let label = format!("Result · Turn {} · Revision {}", result.turn, result.revision);
            body = body
                .child(self.link(link, label, window, cx))
                .child(line(result.summary().to_owned(), p.text, p))
                .child(muted(format!("{} · {}", result.thread, result.state.as_str())));
            if let Some(task) = &result.task {
                body = body.child(muted(format!("From task {task}")));
            }
        } else if status.integration.is_none()
            && !status
                .tasks
                .iter()
                .any(|t| t.paired.as_ref().is_some_and(|p| p.excerpt.is_some()))
        {
            body = body.child(muted("No result saved.".into()));
        }
        for (index, entry) in status.evidence.iter().enumerate() {
            let link = GoalLink {
                thread: entry.thread.clone(),
                turn: entry.turn,
                target: GoalDestination::Evidence { index },
            };
            let label = entry.label();
            body = body
                .child(self.link(
                    link,
                    format!("Evidence · Turn {} · Revision {}", entry.turn, entry.revision),
                    window,
                    cx,
                ))
                .child(
                    line(label.clone(), p.text, p)
                        .id(SharedString::from(format!(
                            "goal-observation:{}:{index}",
                            self.goal.goal
                        )))
                        .role(Role::Status)
                        .aria_label(label),
                );
        }
        if status.earlier_evidence {
            body = body.child(muted("Earlier evidence in the project conversation.".into()));
        }
        if let Some(changes) = &status.changes {
            let link = GoalLink {
                thread: changes.thread.clone(),
                turn: changes.turn,
                target: GoalDestination::Changes,
            };
            body = body
                .child(self.link(link, changes.label(), window, cx))
                .child(muted(format!("{} · Turn {}", changes.thread, changes.turn)));
        }
        if let Some(check) = &status.check {
            let link = GoalLink {
                thread: check.thread.clone(),
                turn: check.turn,
                target: GoalDestination::Check { id: check.id.clone() },
            };
            body = body
                .child(self.link(link, check.label().into(), window, cx))
                .child(muted(format!("{} · Turn {} · {}", check.thread, check.turn, check.id)));
        }
        if let Some(wait) = &status.wait {
            let link = GoalLink {
                thread: wait.thread.clone(),
                turn: wait.turn,
                target: GoalDestination::Wait { id: wait.id.clone() },
            };
            let label = if wait.held { "Wait on hold" } else { "Active wait" };
            body = body
                .child(self.link(link, format!("{label} · {}", wait.what), window, cx))
                .child(muted(format!("{} · Turn {} · {}", wait.thread, wait.turn, wait.id)));
        }
        if let Some(scope) = self.goal.scope.as_ref() {
            for turn in [scope.turn, scope.waiting_turn].into_iter().flatten() {
                let link = GoalLink {
                    thread: self.goals.thread.clone(),
                    turn,
                    target: GoalDestination::Work,
                };
                body = body.child(self.link(link, format!("Work · Turn {turn}"), window, cx));
            }
        }
        if self.goal.state == GoalState::Open && self.goals.history.is_none() {
            let single = status.single_version_group().is_some();
            for (index, group) in status.version_groups.iter().enumerate() {
                let action = GoalAction::Copies(GoalTarget::from(self.goal), GoalCopies::versions(group));
                let id = action.control();
                let title = if single {
                    "Compare versions".into()
                } else {
                    format!(
                        "Group {} · Compare versions · Turn {} · {}",
                        index + 1,
                        group.turn,
                        group.group
                    )
                };
                let control = relation(&id, title, self.goals.can_change(), p)
                    .child(self.surface.visible_control(id.clone()))
                    .when(single, |button| button.aria_keyshortcuts("A"))
                    .aria_description("Choose which versions to compare. Saving a choice keeps every copy.");
                let button = self.focus_link(
                    control,
                    &id,
                    |saved| {
                        saved.version_group.as_ref() == Some(&group.group)
                            && !saved.link.available(&self.goals.thread, self.goal, Some(status))
                    },
                    window,
                    cx,
                );
                body = body.child(activate_button(
                    button,
                    move |surface, w, cx| {
                        surface.action(ThreadAction::Goal(action.clone()), w, cx);
                    },
                    cx,
                ));
            }
            if status.more_version_groups {
                body = body.child(
                    muted(GoalStatus::MORE_VERSION_GROUPS.into())
                        .id("goal-more-versions")
                        .role(Role::Status)
                        .aria_label(GoalStatus::MORE_VERSION_GROUPS),
                );
            }
        }
        for task in &status.tasks {
            body = body.child(self.task(task, window, cx));
        }
        if status.more_tasks {
            body = body.child(
                muted(GoalStatus::MORE_TASKS.into())
                    .id("goal-more-tasks")
                    .role(Role::Status)
                    .aria_label(GoalStatus::MORE_TASKS),
            );
        }
        body
    }

    fn task(&self, task: &GoalTask, window: &mut Window, cx: &mut Context<AgentSurface>) -> Div {
        let p = self.p;
        let assigned = self
            .goals
            .capacity
            .as_ref()
            .and_then(|q| q.for_goal(Some(&self.goal.goal)).find(|a| a.task == task.id));
        let label = || {
            format!(
                "{} · {}",
                task.state.as_str(),
                task.purpose.as_deref().unwrap_or("Task")
            )
        };
        let mut body = div().w_full().min_w_0().flex_none().flex().flex_col().gap(px(3.));
        if let Some(paired) = &task.paired {
            return paired::details(self.surface, self.goal, task, paired, p, window, cx);
        }
        if let Some(child) = &task.child {
            let link = GoalLink {
                thread: child.thread.clone(),
                turn: child.turn,
                target: GoalDestination::Task { id: task.id.clone() },
            };
            let title = assigned.map_or_else(label, |row| row.purpose.clone().unwrap_or_else(|| row.task.clone()));
            body = body.child(self.link(link, title, window, cx));
            if let Some(row) = assigned {
                body = body.child(capacity::detail(self.surface, row, p));
            }
            body = body.child(line(format!("{} · Turn {}", child.thread, child.turn), p.muted, p));
        } else if let Some(row) = assigned {
            body = body.child(capacity::assignment(self.surface, row, p));
        } else {
            body = body.child(line(label(), p.text, p));
        }
        body = body
            .child(line(format!("Task {} · Group {}", task.id, task.group), p.muted, p))
            .child(line(format!("From {} · Turn {}", task.thread, task.turn), p.muted, p));
        if let Some(copy) = &task.copy {
            body = body.child(line(format!("Copy {copy}"), p.muted, p));
        }
        if let Some(version) = &task.version {
            let label = version.label(self.goal);
            body = body.child(
                line(label.clone(), p.text, p)
                    .id(SharedString::from(format!("goal-choice:{}", task.id)))
                    .role(Role::Status)
                    .aria_label(label),
            );
        }
        if assigned.is_none()
            && let Some(reason) = &task.waiting
        {
            body = body.child(line(reason.clone(), p.text, p));
        }
        if let Some(choice) = Choice::for_goal(&self.controller.state, task, self.surface.desktop(cx)) {
            let hint = self.surface.workspace_return_hint(choice.home);
            let label = if matches!(choice.action, Action::Return) {
                format!("Back to workspace {}", choice.home)
            } else {
                "Visit workspace".into()
            };
            let id = format!("goal-workspace:{}", task.id);
            let control = relation(&id, label, true, p)
                .child(self.surface.visible_control(id))
                .when_some(hint.clone(), StatefulInteractiveElement::aria_description);
            let button = reveal_on_focus(control, &[self.surface.project_review_scroll()], window, cx);
            let goal = GoalTarget::from(self.goal);
            let task = task.clone();
            body = body.child(activate_button(
                button,
                move |surface, _, cx| {
                    if surface.goals_panel(cx).is_some_and(|panel| {
                        panel.current().is_some_and(|row| goal.matches(row))
                            && panel.status.get(&goal.id).is_some_and(|s| s.tasks.contains(&task))
                    }) {
                        surface.use_task_workspace(&choice, cx);
                    }
                },
                cx,
            ));
            if let Some(hint) = hint {
                body = body.child(line(hint, p.muted, p));
            }
        }
        body
    }
}

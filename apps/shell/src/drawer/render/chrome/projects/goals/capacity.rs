use super::*;
use crowbar_protocol::lever::{ProjectAssignment, ProjectQueue};

pub(super) fn summary(surface: &AgentSurface, queue: &ProjectQueue, p: Palette) -> Stateful<Div> {
    status("goal-capacity", queue.summary(), p)
        .relative()
        .child(surface.visible_control("goal-capacity".into()))
}

pub(super) fn counts(goals: &GoalsPanel, goal: &str) -> Option<String> {
    let queue = goals.capacity.as_ref()?;
    if queue.omitted() != 0 {
        return None;
    }
    let total = queue.for_goal(Some(goal)).count();
    let waiting = queue
        .for_goal(Some(goal))
        .filter(|task| task.waiting_for.is_some())
        .count();
    (total > 0).then(|| format!("{} running · {waiting} waiting", total - waiting))
}

pub(super) fn assignment(surface: &AgentSurface, task: &ProjectAssignment, p: Palette) -> Stateful<Div> {
    task_status(surface, task, task.label(), p)
}

pub(super) fn detail(surface: &AgentSurface, task: &ProjectAssignment, p: Palette) -> Stateful<Div> {
    task_status(surface, task, task.detail(), p)
}

fn task_status(surface: &AgentSurface, task: &ProjectAssignment, text: String, p: Palette) -> Stateful<Div> {
    let id = format!("goal-capacity-task:{}", task.task);
    line(text.clone(), p.text, p)
        .id(SharedString::from(id.clone()))
        .role(Role::Status)
        .aria_label(text)
        .relative()
        .child(surface.visible_control(id))
}

pub(super) fn other_work(
    surface: &AgentSurface,
    mut list: Stateful<Div>,
    queue: &ProjectQueue,
    p: Palette,
) -> Stateful<Div> {
    if queue.for_goal(None).next().is_some() {
        list = list.child(status("goal-other-work", "Other work in this project", p));
        for task in queue.for_goal(None) {
            list = list.child(assignment(surface, task, p).px(px(10.)));
        }
    }
    if queue.omitted() > 0 {
        list = list.child(status(
            "goal-more-work",
            format!(
                "{} more in the project. Check tasks in their parent threads.",
                queue.omitted()
            ),
            p,
        ));
    }
    list
}

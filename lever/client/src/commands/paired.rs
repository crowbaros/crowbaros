use crate::connection::{Connection, plain};
use crate::render::goal_delivery_advice;
use crowbar_protocol::lever::{
    ClientRequest, FleetGoal, FleetTaskState, FleetTaskView, GOAL_VERSION, GoalState, ProjectGoals, Reply, TaskSummary,
};
use std::collections::BTreeMap;
use std::io::Result;

#[derive(Default)]
pub(super) struct Actions {
    current: BTreeMap<(String, String), BTreeMap<String, FleetTaskView>>,
}

fn current(lever: &mut Connection, thread: &str, goal: &FleetGoal) -> Result<BTreeMap<String, FleetTaskView>> {
    let query = ProjectGoals {
        version: GOAL_VERSION,
        project: goal.project.clone(),
        thread: thread.into(),
        goal: Some(goal.goal.clone()),
        source_turn: None,
        after: None,
        request: None,
    };
    let mut tasks = BTreeMap::new();
    if let Reply::ProjectGoals(mut page) = lever.request(&ClientRequest::ProjectGoals(query))?
        && page.version == GOAL_VERSION
        && page.project == goal.project
        && page.thread == thread
        && page.goal.as_ref() == Some(&goal.goal)
        && let Some(row) = page
            .goals
            .first()
            .filter(|row| row.goal == goal.goal && row.state == GoalState::Open)
        && let Some(status) = page.status.remove(&goal.goal)
    {
        for task in status.tasks {
            if task.thread == thread
                && let Some(paired) = task.paired
                && paired.revision == row.revision
                && !paired.unlinked
                && !paired.independent()
            {
                tasks.insert(task.id, paired.view);
            }
        }
    }
    Ok(tasks)
}

impl Actions {
    pub(super) fn show(&mut self, lever: &mut Connection, thread: &str, task: &TaskSummary) -> Result<()> {
        use FleetTaskState::*;
        let Some(
            view @ FleetTaskView::Outgoing {
                goal,
                child,
                independent,
                unconfirmed,
                ..
            },
        ) = task.fleet.as_deref()
        else {
            return Ok(());
        };
        let Some(state) = view.status().filter(|state| !state.ended()) else {
            return Ok(());
        };
        let parent = plain(thread);
        let id = plain(&task.id);
        let attached = !*independent && !task.independent && !task.group_stopped;
        let command = match (goal, state) {
            (_, Stopping) => Some("sync"),
            (None, Question) => Some("decide"),
            (None, _) => Some("sync"),
            (Some(goal), Unsent | Question | Unconfirmed) if attached && (state == Question || child.is_none()) => {
                let key = (goal.project.clone(), goal.goal.clone());
                let current = match self.current.entry(key) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => entry.insert(current(lever, thread, goal)?),
                };
                match (current.get(&task.id) == Some(view), state) {
                    (true, Unconfirmed) => {
                        for line in goal_delivery_advice(thread, &task.id).lines() {
                            println!("  {line}");
                        }
                        None
                    }
                    (true, Question) => Some("decide"),
                    (true, Unsent) => Some("sync"),
                    (false, Unsent) => None,
                    _ => Some("receipt"),
                }
            }
            (Some(_), Unsent) => None,
            (Some(_), _) => Some("receipt"),
        };
        if let Some(command) = command {
            println!("    crowbar-agent fleet {command} {parent} {id} IP:PORT");
        }
        if attached && state != Stopping {
            println!("    crowbar-agent fleet stop {parent} {id} IP:PORT");
        }
        if *unconfirmed {
            println!("    To end only the local wait, use this command. Work may still be running there.");
            println!("    crowbar-agent fleet close {parent} {id}");
        }
        Ok(())
    }
}

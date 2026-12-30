use crate::connection::{Connection, plain};
use crate::render::goal_delivery_advice;
use crowbar_protocol::lever::{
    ClientRequest, FleetTaskState, FleetTaskView, GOAL_VERSION, GoalState, ProjectGoals, Reply, TaskSummary,
};
use std::collections::{BTreeMap, btree_map::Entry};
use std::io::Result;

#[derive(Default)]
pub(super) struct Actions {
    current: BTreeMap<String, BTreeMap<String, FleetTaskView>>,
}

fn open_assignments(lever: &mut Connection, thread: &str, project: &str) -> Result<BTreeMap<String, FleetTaskView>> {
    let mut query = ProjectGoals {
        version: GOAL_VERSION,
        project: project.into(),
        thread: thread.into(),
        goal: None,
        source_turn: None,
        after: None,
        request: None,
    };
    let mut tasks = BTreeMap::new();
    loop {
        let Reply::ProjectGoals(mut page) = lever.request(&ClientRequest::ProjectGoals(query.clone()))? else {
            return Ok(BTreeMap::new());
        };
        if page.version != GOAL_VERSION
            || page.project != project
            || page.thread != thread
            || page.goal.is_some()
            || page.next.is_some_and(|next| next <= query.after.unwrap_or_default())
        {
            return Ok(BTreeMap::new());
        }
        for row in page.goals.iter().filter(|row| row.state == GoalState::Open) {
            let Some(status) = page.status.remove(&row.goal) else {
                continue;
            };
            for task in status.tasks {
                if task.thread == thread
                    && let Some(paired) = task.paired
                    && paired.revision == row.revision
                    && !paired.unlinked
                    && !paired.independent()
                    && paired.can_contact(row.revision)
                {
                    tasks.insert(task.id, paired.view);
                }
            }
        }
        query.after = page.next;
        if query.after.is_none() {
            return Ok(tasks);
        }
    }
}

impl Actions {
    pub(super) fn show(&mut self, lever: &mut Connection, thread: &str, task: &TaskSummary) -> Result<()> {
        use FleetTaskState::*;
        let Some(
            view @ FleetTaskView::Outgoing {
                goal,
                handoff,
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
        if *handoff {
            match state {
                Stopping => println!("    Keep handoffs open or use fleet sync to check Stop."),
                Unconfirmed if child.is_none() => {
                    println!("    Check the owner first. If the brief never arrived, fleet sync can send it.");
                }
                _ => (),
            }
        }
        let command = match (goal, state) {
            (_, Stopping) => Some("sync"),
            (None, Question) => Some("decide"),
            (None, _) => Some("sync"),
            (Some(goal), Unsent | Question | Unconfirmed) if attached && (state == Question || child.is_none()) => {
                let current = match self.current.entry(goal.project.clone()) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(open_assignments(lever, thread, &goal.project)?),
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

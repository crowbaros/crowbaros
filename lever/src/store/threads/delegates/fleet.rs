use crate::store::{FleetGroup, Store, fleet_digest, fleet_slot};
use crowbar_protocol::lever::{
    FleetCall, FleetTaskCall, FleetTaskId, FleetTaskState, FleetTaskView, fleet_message_fits,
};
use rusqlite::params;

fn saved(value: &impl serde::Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

impl Store {
    pub(super) fn bind_fleet_task(
        &self,
        fleet: &FleetGroup,
        parent: &str,
        turn: u64,
        group: &str,
        task: &str,
        position: usize,
    ) -> Result<(), String> {
        let failed = |e| format!("could not save the paired assignment: {e}");
        match fleet {
            FleetGroup::Outgoing(_) | FleetGroup::Handoff { .. } => {
                let choice = match fleet {
                    FleetGroup::Outgoing(choices) => choices.get(position),
                    FleetGroup::Handoff { assignment, .. } if position == 0 => Some(assignment.as_ref()),
                    _ => None,
                }
                .ok_or("Missing task destination.")?;
                let pair = &choice.pair;
                let id = FleetTaskId {
                    goal: choice.goal.clone(),
                    origin: pair.local.id.clone(),
                    destination: pair.peer.id.clone(),
                    pairing: pair.pairing.clone(),
                    parent: parent.into(),
                    turn,
                    group: group.into(),
                    task: task.into(),
                    position: position as u8,
                    thread: choice.thread.clone(),
                };
                if !id.goes_to(pair) || !choice.work.access.limited() {
                    return Err("Check the destination and access for this assignment.".into());
                }
                let operation = FleetCall::Task(Box::new(FleetTaskCall::Start {
                    id: id.clone(),
                    work: choice.work.clone(),
                }));
                if !fleet_message_fits(&operation) {
                    return Err("The complete assignment exceeds 40 KiB. Shorten the brief before sending.".into());
                }
                let summary = FleetTaskView::Outgoing {
                    goal: id.goal.clone(),
                    check: None,
                    machine: pair.peer.clone(),
                    thread: choice.thread.clone(),
                    handoff: matches!(fleet, FleetGroup::Handoff { .. }),
                    state: FleetTaskState::Unsent,
                    child: None,
                    limits: None,
                    notice: None,
                    unconfirmed: false,
                    independent: false,
                };
                self.conn
                    .execute(
                        "INSERT INTO fleet_outbox(task,pair,binding,work,summary) VALUES (?1,?2,?3,?4,?5)",
                        params![task, saved(pair)?, saved(&id)?, saved(&choice.work)?, saved(&summary)?],
                    )
                    .map_err(failed)?;
            }
            FleetGroup::Incoming { pair, id, work } => {
                if !id.goes_to(&pair.reversed()) || id.thread != parent || !work.access.limited() || position != 0 {
                    return Err("The incoming assignment no longer matches this route.".into());
                }
                let summary = FleetTaskView::Incoming {
                    goal: id.goal.clone(),
                    machine: pair.peer.clone(),
                    parent: id.parent.clone(),
                    turn: id.turn,
                    group: id.group.clone(),
                    task: id.task.clone(),
                    position: id.position,
                };
                self.conn
                    .execute(
                        "INSERT INTO fleet_inbox(pairing,member_hash,slot_hash,binding,work_hash,outcome,task,summary)
                     VALUES (?1,?2,?3,?4,?5,'accepted',?6,?7)",
                        params![
                            id.pairing,
                            fleet_digest(&id.task)?,
                            fleet_slot(id)?,
                            fleet_digest(id)?,
                            fleet_digest(work)?,
                            task,
                            saved(&summary)?
                        ],
                    )
                    .map_err(failed)?;
                self.conn
                    .execute("UPDATE task_groups SET delivery='manual' WHERE id=?1", [group])
                    .map_err(failed)?;
            }
        }
        Ok(())
    }
}

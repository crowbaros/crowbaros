use super::{ClientRequest, INIT_DEADLINE, Instant, LOOK_DEADLINE, OFFLINE, ProjectActions, Reply, exchange};
use crate::agent::types::PairedGoalAnswer;
use crowbar_protocol::lever::{
    FleetReply, FleetReport, FleetTaskCall, FleetTaskReport, FleetTaskState, LinkedGoalTask, LinkedProjectReply,
    LinkedProjectRequest as Request,
};
use std::net::SocketAddr;

const CHANGED: &str = "The assignment changed. Check this goal and the original machine.";

impl ProjectActions {
    fn goal_contact(&self, operation: &LinkedGoalTask) -> Result<Box<FleetReply>, String> {
        let request = ClientRequest::LinkedProject(Box::new(Request::GoalTask {
            operation: Box::new(operation.clone()),
        }));
        let mut stream = self.connect(Instant::now() + INIT_DEADLINE).ok_or(OFFLINE)?;
        match exchange(&mut stream, &request, Instant::now() + LOOK_DEADLINE) {
            Some(Reply::Fleet(reply)) => Ok(reply),
            Some(Reply::Error { message, .. }) => Err(message),
            _ => Err("Lever did not confirm this request. Check the saved assignment before sending more work.".into()),
        }
    }

    fn check_member(&self, operation: &LinkedGoalTask) -> Result<(), String> {
        let (LinkedGoalTask::Status { thread, task, address } | LinkedGoalTask::Sync { thread, task, address }) =
            operation
        else {
            return Err(CHANGED.into());
        };
        let reply = self.goal_contact(operation)?;
        let (receipt, pair) = match reply.as_ref() {
            FleetReply::Received {
                destination,
                response: FleetReport::Task(report),
            } if destination.address == *address => {
                let FleetTaskReport::Receipt(receipt) = report.as_ref() else {
                    return Err(CHANGED.into());
                };
                (receipt, &destination.pair)
            }
            FleetReply::StoppedBeforeSending { pair, receipt } => (receipt, pair),
            _ => return Err(CHANGED.into()),
        };
        if &receipt.id.parent != thread
            || &receipt.id.task != task
            || receipt.id.goal.is_none()
            || !receipt.matches(&receipt.id, pair)
        {
            return Err(CHANGED.into());
        }
        if receipt.state == FleetTaskState::Unconfirmed {
            return Err("The assigned machine has no receipt. Delivery remains unconfirmed.".into());
        }
        Ok(())
    }

    pub(in crate::agent::transport) fn paired_goal(
        &self,
        request: Request,
        send_to: Option<SocketAddr>,
    ) -> Result<PairedGoalAnswer, String> {
        let operation = match request {
            Request::Links { local: Some(local) } => {
                let answer = self.linked(Box::new(Request::Links {
                    local: Some(local.clone()),
                }))?;
                let LinkedProjectReply::Links { mut links, pairs } = *answer else {
                    return Err(CHANGED.into());
                };
                links.retain(|link| {
                    link.local == local
                        && link.place.owner == link.destination.pair.peer.id
                        && pairs.contains(&link.destination.pair)
                });
                return Ok(PairedGoalAnswer::Links(links));
            }
            Request::GoalTask { operation } => operation,
            _ => return Err(CHANGED.into()),
        };
        match operation.as_ref() {
            LinkedGoalTask::Targets { link, address } => {
                let reply = self.goal_contact(&operation)?;
                let FleetReply::Received {
                    destination,
                    response: FleetReport::Task(report),
                } = *reply
                else {
                    return Err(CHANGED.into());
                };
                let call = FleetTaskCall::LinkedTargets {
                    place: link.place.clone(),
                };
                if destination.address != *address
                    || destination.pair != link.destination.pair
                    || !call.accepts(&destination.pair, &report)
                {
                    return Err(CHANGED.into());
                }
                Ok(PairedGoalAnswer::Targets(report))
            }
            LinkedGoalTask::Assign { thread, turn, key, .. } => {
                let address = send_to.ok_or(CHANGED)?;
                let reply = self.goal_contact(&operation)?;
                let FleetReply::Assigned {
                    thread: parent,
                    turn: number,
                    key: saved,
                    mut tasks,
                    ..
                } = *reply
                else {
                    return Err(CHANGED.into());
                };
                if &parent != thread || number != *turn || &saved != key || tasks.len() != 1 {
                    return Err(CHANGED.into());
                }
                let task = tasks.remove(0);
                Ok(PairedGoalAnswer::Saved {
                    contact: self.check_member(&LinkedGoalTask::Sync {
                        thread: thread.clone(),
                        task: task.clone(),
                        address,
                    }),
                    task,
                })
            }
            LinkedGoalTask::Status { task, .. } | LinkedGoalTask::Sync { task, .. } => Ok(PairedGoalAnswer::Saved {
                task: task.clone(),
                contact: self.check_member(&operation),
            }),
        }
    }
}

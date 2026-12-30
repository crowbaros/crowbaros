#[cfg(test)]
mod tests;

use super::{FolderRules, ProjectCheck, ProjectResult, Service, TaskCheck, wire};
use crate::fleet::{IncomingTask, Route};
use crate::log::Log;
use crate::service::delegation::TargetsQuery;
use crate::store::{DelegateGroup, FleetGroup, IncomingAssignment, IncomingResult, TaskEvidence, fleet_digest};
use crowbar_protocol::lever::{
    DelegateCapacity, DelegateStatus, DelegateTarget, ErrorCode, FleetChild, FleetLimits, FleetReport,
    FleetResultNotice, FleetTarget, FleetTaskCall, FleetTaskReceipt, FleetTaskReport, FleetTaskState, Reply, TaskState,
    TaskSummary,
};

#[derive(Default)]
struct Offers {
    capacity: Option<DelegateCapacity>,
    targets: Vec<DelegateTarget>,
}

fn offered(target: &DelegateTarget) -> Option<FleetTarget> {
    let offer = target
        .read_only
        .as_ref()
        .filter(|offer| offer.status == DelegateStatus::Available)?;
    let access: Vec<_> = offer.access.iter().copied().filter(|access| access.limited()).collect();
    let models: Vec<_> = offer
        .models
        .iter()
        .filter(|model| model.efforts.as_ref().is_some_and(|levels| !levels.is_empty()))
        .cloned()
        .collect();
    (!access.is_empty() && !models.is_empty()).then(|| FleetTarget {
        instance: target.instance.clone(),
        access,
        models,
    })
}

impl Offers {
    fn status(&self, task: &TaskSummary) -> DelegateStatus {
        use DelegateStatus::*;
        let Some(target) = self.targets.iter().find(|target| target.instance == task.instance) else {
            return Unverified;
        };
        let Some(offer) = offered(target) else {
            return match target.read_only.as_ref().map_or(target.status, |read| read.status) {
                Available => IncompatibleAccess,
                other => other,
            };
        };
        if !offer.access.contains(&task.access) {
            return IncompatibleAccess;
        }
        if !offer.models.iter().any(|model| {
            model.id == task.model
                && model
                    .efforts
                    .as_ref()
                    .zip(task.effort.as_ref())
                    .is_some_and(|(levels, level)| levels.contains(level))
        }) {
            return NoModels;
        }
        if self.capacity.is_none() {
            return Unverified;
        }
        Available
    }
}

impl Service {
    pub(in crate::service) fn fleet_serving(&self, peer: u64, incoming: &IncomingTask) -> bool {
        self.peers.fleet.serving(peer, &incoming.route.pair)
            && incoming
                .call
                .id()
                .is_none_or(|id| id.thread == incoming.route.thread && id.goes_to(&incoming.route.pair.reversed()))
    }

    pub(in crate::service::dispatch::fleet) fn receive_fleet_task(
        &mut self,
        peer: u64,
        incoming: IncomingTask,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) {
        if !self.fleet_serving(peer, &incoming) || !self.can_route(&incoming.route.thread) {
            let _ = incoming.reply.send(FleetReport::Stale {});
            return;
        }
        match incoming.call.as_ref() {
            FleetTaskCall::Start { id, work } => match self.recorded().incoming_task(id, Some(work)) {
                Ok(IncomingAssignment::Unknown) => {
                    let key = fleet_digest(id);
                    let turn = self
                        .recorded()
                        .meta(&id.thread)
                        .ok()
                        .flatten()
                        .and_then(|m| m.latest_turn);
                    if let (Ok(key), Some(turn)) = (key, turn)
                        && work.access.limited()
                        && self.can_send_to_peer(work)
                    {
                        let group = DelegateGroup::for_fleet(
                            id.thread.clone(),
                            turn,
                            format!("fleet-{key}"),
                            None,
                            FleetGroup::Incoming {
                                pair: Box::new(incoming.route.pair.clone()),
                                id: Box::new(id.clone()),
                                work: Box::new(work.clone()),
                            },
                        );
                        let mut outcome = self.check_fleet_assignment(peer, group, Some(Box::new(incoming.clone())));
                        self.finish_fleet_assignment(peer, incoming, &mut outcome);
                        effects.push_outcome(None, outcome);
                        return;
                    }
                    if self.record().close_incoming(id, Some(work)).is_err() {
                        let _ = incoming.reply.send(FleetReport::Invalid {});
                        return;
                    }
                }
                Err(_) => {
                    let _ = incoming.reply.send(FleetReport::Invalid {});
                    return;
                }
                _ => (),
            },
            FleetTaskCall::Stop { id } => match self.recorded().incoming_task(id, None) {
                Ok(IncomingAssignment::Unknown) => {
                    if self.record().close_incoming(id, None).is_err() {
                        let _ = incoming.reply.send(FleetReport::Invalid {});
                        return;
                    }
                }
                Ok(IncomingAssignment::Accepted(task)) if task.ended.is_none() && !task.independent => {
                    if let Ok(Some(stop)) = self.recorded().group_to_stop(&id.thread, &task.group, false) {
                        effects.push_outcome(None, self.stop_group(stop, log));
                    }
                }
                _ => (),
            },
            _ => (),
        }
        self.inspect_fleet_member(peer, incoming);
    }

    pub(in crate::service) fn finish_fleet_assignment(
        &mut self,
        peer: u64,
        incoming: IncomingTask,
        outcome: &mut wire::RequestOutcome,
    ) {
        let Some(reply) = outcome.reply.take() else { return };
        if reply.refusal_code() == Some(&ErrorCode::Working) {
            let _ = incoming
                .reply
                .send(FleetReport::Task(Box::new(FleetTaskReport::Busy {})));
            return;
        }
        if !matches!(reply.as_reply(), Some(Reply::Delegated(_)))
            && let FleetTaskCall::Start { id, work } = incoming.call.as_ref()
            && self.record().close_incoming(id, Some(work)).is_err()
        {
            let _ = incoming.reply.send(FleetReport::Invalid {});
            return;
        }
        self.inspect_fleet_member(peer, incoming);
    }

    fn inspect_fleet_member(&mut self, peer: u64, incoming: IncomingTask) {
        let thread = incoming.route.thread.clone();
        let Ok(Some(parent)) = self.recorded().meta(&thread) else {
            let _ = incoming.reply.send(FleetReport::Stale {});
            return;
        };
        let reply = incoming.reply.clone();
        let outcome = self.check_project_folders(
            peer,
            ProjectCheck::Fleet {
                thread,
                folders: self.folder_rules(parent.cwd),
                check: Box::new(TaskCheck::Inspect(incoming)),
            },
        );
        if let Some(refusal) = outcome.reply {
            let report = match refusal.refusal_code() {
                Some(ErrorCode::Working) => FleetReport::Task(Box::new(FleetTaskReport::Busy {})),
                _ => FleetReport::Invalid {},
            };
            let _ = reply.send(report);
        }
    }

    fn fleet_offers(&self, thread: &str, folders: &FolderRules, result: &ProjectResult) -> Offers {
        if !self.project_settings_current(folders.revision) || !self.allows_paired_work(thread) {
            return Offers::default();
        }
        let query = TargetsQuery {
            thread: Some(thread),
            project: None,
            cwd: Some(&folders.cwd),
            parent_instance: None,
            parent_mode: None,
            instance: None,
        };
        let outcome = self.checked_targets(&query, &folders.cwd, &folders.rules, result);
        match outcome.reply.as_ref().and_then(wire::ReplyFrame::as_reply) {
            Some(Reply::DelegateTargets { capacity, targets, .. }) => Offers {
                capacity: capacity.filter(|_| targets.iter().any(|target| offered(target).is_some())),
                targets: targets.clone(),
            },
            _ => Offers::default(),
        }
    }

    pub(in crate::service) fn checked_fleet_inspect(
        &mut self,
        peer: u64,
        incoming: IncomingTask,
        folders: &FolderRules,
        result: &ProjectResult,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) {
        if !self.fleet_serving(peer, &incoming) || !self.can_route(&incoming.route.thread) {
            let _ = incoming.reply.send(FleetReport::Stale {});
            return;
        }
        let offers = self.fleet_offers(&incoming.route.thread, folders, result);
        let mut assigned = None;
        let report = match incoming.call.id() {
            None => {
                let linked = if let FleetTaskCall::LinkedTargets { place } = incoming.call.as_ref() {
                    let Ok(copy) = self.linked_task_copy(&incoming.route.thread, place, result) else {
                        let _ = incoming.reply.send(FleetReport::Stale {});
                        return;
                    };
                    if place.owner != incoming.route.pair.local.id {
                        let _ = incoming.reply.send(FleetReport::Invalid {});
                        return;
                    }
                    let Ok(id) = crate::fleet::linked_target_id(
                        &incoming.route.pair,
                        &incoming.route.thread,
                        place,
                        copy.as_ref(),
                    ) else {
                        let _ = incoming.reply.send(FleetReport::Invalid {});
                        return;
                    };
                    Some(Box::new(crowbar_protocol::lever::LinkedTarget {
                        id,
                        place: place.clone(),
                        copy,
                    }))
                } else {
                    None
                };
                FleetTaskReport::Targets {
                    linked,
                    thread: incoming.route.thread.clone(),
                    capacity: offers.capacity,
                    targets: offers.targets.iter().filter_map(offered).collect(),
                }
            }
            Some(id) => {
                let work = match incoming.call.as_ref() {
                    FleetTaskCall::Start { work, .. } => Some(work),
                    _ => None,
                };
                let Ok(assignment) = self.recorded().incoming_task(id, work) else {
                    let _ = incoming.reply.send(FleetReport::Invalid {});
                    return;
                };
                let mut receipt = FleetTaskReceipt {
                    check: None,
                    id: id.clone(),
                    state: FleetTaskState::Unconfirmed,
                    child: None,
                    limits: FleetLimits {
                        status: DelegateStatus::Unverified,
                        capacity: offers.capacity,
                    },
                    independent: false,
                    result: None,
                    notice: None,
                    decision: None,
                    answered: None,
                };
                match assignment {
                    IncomingAssignment::Unknown => (),
                    IncomingAssignment::Closed(state) => receipt.state = state,
                    IncomingAssignment::Accepted(task) => {
                        let selected = id.goal.as_ref().is_none_or(|goal| {
                            self.linked_task_copy(&id.thread, &goal.place, result)
                                .is_ok_and(|copy| copy == goal.copy)
                        });
                        receipt.limits.status = if selected
                            && result.folder().is_some_and(|folder| {
                                self.recorded()
                                    .task_folder_matches(&id.thread, folder, TaskEvidence::Result(&task.id))
                                    .unwrap_or(false)
                            }) {
                            offers.status(&task)
                        } else {
                            DelegateStatus::ProjectUnavailable
                        };
                        self.fill_fleet_receipt(&incoming, &task, &mut receipt, log, effects);
                        if receipt.state.ended() {
                            let Ok(result) = self.recorded().fleet_result(&task.id) else {
                                let _ = incoming.reply.send(FleetReport::Invalid {});
                                return;
                            };
                            match result {
                                IncomingResult::Answer(answer, check) => {
                                    if id.goal.is_some() {
                                        receipt.check = check;
                                    }
                                    receipt.result = answer;
                                    assigned = Some(task.id);
                                }
                                IncomingResult::Withheld => receipt.notice = Some(FleetResultNotice::Withheld),
                                IncomingResult::Deleted { child, independent } => {
                                    receipt.child = Some(child);
                                    receipt.independent = independent;
                                    receipt.notice = Some(FleetResultNotice::Deleted);
                                }
                            }
                            if let Some(notice) = receipt.notice {
                                receipt.result = Some(notice.text().into());
                            }
                        }
                    }
                }
                FleetTaskReport::Receipt(Box::new(receipt))
            }
        };
        let mut response = FleetReport::Task(Box::new(report));
        if !self.can_send_to_peer(&response) {
            if let Some(task) = assigned
                && let FleetReport::Task(report) = &mut response
                && let FleetTaskReport::Receipt(receipt) = report.as_mut()
                && receipt.result.is_some()
                && self.record().withhold_fleet_result(&task).is_ok()
            {
                let notice = FleetResultNotice::Withheld;
                receipt.notice = Some(notice);
                receipt.check = None;
                receipt.result = Some(notice.text().into());
            }
            if !self.can_send_to_peer(&response) {
                response = FleetReport::Invalid {};
            }
        }
        let _ = incoming.reply.send(response);
    }

    fn fill_fleet_receipt(
        &mut self,
        incoming: &IncomingTask,
        task: &TaskSummary,
        receipt: &mut FleetTaskReceipt,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) {
        use FleetTaskState as State;
        receipt.child = task.child.as_ref().map(|child| FleetChild {
            thread: child.thread.clone(),
            turn: child.turn,
        });
        receipt.independent = task.independent;
        receipt.state = match task.state {
            TaskState::Done => State::Done,
            TaskState::Stopped => State::Stopped,
            TaskState::Failed => State::Failed,
            TaskState::Interrupted => State::Interrupted,
            TaskState::Working | TaskState::Starting => State::Working,
            _ => State::Unconfirmed,
        };
        let Some(child) = &task.child else { return };
        if task.independent || receipt.state != State::Working {
            return;
        }
        if task.group_stopped || self.recorded().stop_caught(&child.thread, child.turn) {
            receipt.state = State::Stopping;
            return;
        }
        let route = Route {
            thread: child.thread.clone(),
            ..incoming.route.clone()
        };
        if let FleetTaskCall::Answer {
            ticket, answer, limits, ..
        } = incoming.call.as_ref()
            && *limits == receipt.limits
            && limits.status == DelegateStatus::Available
            && ticket.thread == child.thread
            && ticket.turn == child.turn
            && let FleetReport::Answered { ticket } =
                self.answer_from_peer(&route, ticket.clone(), answer.clone(), log, effects)
        {
            receipt.answered = Some(ticket);
        }
        match self.pending_for_peer(&route) {
            FleetReport::Question(question) if question.ticket.turn == child.turn => {
                receipt.state = State::Question;
                receipt.decision = Some(question);
            }
            FleetReport::LocalOnly {} => receipt.state = State::LocalDecision,
            _ => (),
        }
    }
}

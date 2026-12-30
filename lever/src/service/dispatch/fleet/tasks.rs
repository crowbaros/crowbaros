mod handoffs;
mod owner;

use super::{Failure, Service, reply, wire};
use crate::fleet::TaskCheck;
use crate::service::instances::{FolderRules, ProjectCheck, ProjectResult};
use crate::store::{DelegateGroup, FleetGroup, OutgoingTask};
use crowbar_protocol::lever::{
    DelegateStatus, ErrorCode, FleetCall, FleetDestination, FleetLimits, FleetReply, FleetReport, FleetRequest,
    FleetTaskCall, FleetTaskReceipt, FleetTaskReport, FleetTaskState, FleetTaskView, Reply,
};
pub(in crate::service::dispatch) use handoffs::Handoffs;
use std::net::SocketAddr;

pub(in crate::service::dispatch) enum TaskContact {
    Offer {
        parent: String,
        thread: String,
    },
    Assign(Box<DelegateGroup>),
    Member {
        task: String,
        contact: i64,
        offer: Option<String>,
        agent: Option<wire::ReplyFrame>,
    },
    Observe {
        task: String,
        contact: i64,
    },
}

fn refused(reason: &str) -> wire::RequestOutcome {
    wire::error_outcome(ErrorCode::Refused, reason)
}

fn request(destination: FleetDestination, call: FleetTaskCall) -> FleetRequest {
    FleetRequest::Contact {
        destination,
        operation: FleetCall::Task(Box::new(call)),
    }
}

impl Service {
    pub(super) fn handle_fleet_task(&mut self, peer: u64, action: FleetRequest) -> wire::RequestOutcome {
        match action {
            FleetRequest::Handoffs {
                parent,
                destination,
                thread,
            } => self.offer_handoffs(peer, parent, destination, thread),
            FleetRequest::TaskTargets { destination } => {
                self.submit_fleet(peer, request(destination, FleetTaskCall::Targets {}))
            }
            FleetRequest::Assign {
                thread,
                turn,
                key,
                purpose,
                assignments,
            } => {
                if assignments.iter().any(|member| !member.work.access.limited()) {
                    return refused("Choose read-only access offered by the destination.");
                }
                if assignments.iter().any(|member| !self.can_send_to_peer(member)) {
                    return refused("Keep private or oversized assignments on this machine.");
                }
                let group = DelegateGroup::for_fleet(thread, turn, key, purpose, FleetGroup::Outgoing(assignments));
                if let Err(outcome) = crate::service::decode::validate_group(&group) {
                    return outcome;
                }
                let outcome = self.submit_fleet(peer, FleetRequest::List {});
                if outcome.reply.is_none() {
                    self.peers
                        .task_contacts
                        .insert(peer, TaskContact::Assign(Box::new(group)));
                }
                outcome
            }
            FleetRequest::TaskQuestion { thread, task, address } => {
                let saved = match self.saved_member(&thread, &task) {
                    Ok(saved) => saved,
                    Err(outcome) => return outcome,
                };
                if saved.contact == 0 {
                    return refused("This assignment was never sent. There is no question to answer.");
                }
                if saved.ended
                    || saved.stopped
                    || matches!(saved.summary, FleetTaskView::Outgoing { independent: true, .. })
                {
                    return refused("Only an open, attached assignment can have a question here.");
                }
                let id = saved.id.clone();
                self.contact_member(peer, saved, address, FleetTaskCall::Status { id })
            }
            FleetRequest::SyncTask {
                thread,
                task,
                address,
                stop,
            } => {
                let saved = match self.saved_member(&thread, &task) {
                    Ok(saved) => saved,
                    Err(outcome) => return outcome,
                };
                if saved.summary.status() == Some(FleetTaskState::OutcomeUnknown) {
                    return refused("The local wait ended. Check the outcome on the assigned machine.");
                }
                if saved.contact == 0 && (stop || saved.stopped || saved.ended) {
                    return self.end_fleet_wait(saved, FleetTaskState::Stopped);
                }
                let id = saved.id.clone();
                if saved.ended || matches!(saved.summary, FleetTaskView::Outgoing { independent: true, .. }) {
                    return self.contact_member(peer, saved, address, FleetTaskCall::Status { id });
                }
                if stop || saved.stopped {
                    return self.contact_member(peer, saved, address, FleetTaskCall::Stop { id });
                }
                if matches!(saved.summary, FleetTaskView::Outgoing { child: Some(_), .. }) {
                    return self.contact_member(peer, saved, address, FleetTaskCall::Status { id });
                }
                let work = saved.work.clone();
                self.check_member_access(peer, saved, address, FleetTaskCall::Start { id, work })
            }
            FleetRequest::CloseTask { thread, task } => {
                let saved = match self.saved_member(&thread, &task) {
                    Ok(saved) => saved,
                    Err(outcome) => return outcome,
                };
                if self
                    .peers
                    .task_contacts
                    .values()
                    .any(|pending| matches!(pending, TaskContact::Member { task: active, .. } if active == &task))
                {
                    return refused("Wait for the current contact to finish before closing this assignment.");
                }
                if saved.contact == 0 {
                    return refused("This assignment never left this machine. Use Stop to cancel it.");
                }
                if saved.summary.status() != Some(FleetTaskState::OutcomeUnknown)
                    && (saved.ended || !matches!(saved.summary, FleetTaskView::Outgoing { unconfirmed: true, .. }))
                {
                    return refused("Only an unconfirmed assignment can be closed here. Check it with fleet sync.");
                }
                self.end_fleet_wait(saved, FleetTaskState::OutcomeUnknown)
            }
            FleetRequest::AnswerTask {
                thread,
                task,
                address,
                ticket,
                answer,
                limits,
            } => {
                let saved = match self.saved_member(&thread, &task) {
                    Ok(saved) => saved,
                    Err(outcome) => return outcome,
                };
                if saved.stopped
                    || saved.ended
                    || !self.allows_paired_work(&thread)
                    || !ticket.comes_from(&saved.pair)
                    || !matches!(&saved.summary, FleetTaskView::Outgoing {
                        state:FleetTaskState::Question, child:Some(child), unconfirmed:false, independent:false, limits:Some(known), ..
                    } if &limits == known && ticket.thread == child.thread && ticket.turn == child.turn)
                {
                    return refused("Check the assignment and its current limits before answering.");
                }
                let id = saved.id.clone();
                self.check_member_access(
                    peer,
                    saved,
                    address,
                    FleetTaskCall::Answer {
                        id,
                        ticket: *ticket,
                        answer,
                        limits,
                    },
                )
            }
            _ => refused("Choose an assignment on a paired machine."),
        }
    }

    fn end_fleet_wait(&mut self, saved: OutgoingTask, state: FleetTaskState) -> wire::RequestOutcome {
        let mut outcome = wire::RequestOutcome::default();
        if !saved.ended {
            let Ok(event) = self.record().end_fleet_wait(&saved, state) else {
                return wire::error_outcome(
                    ErrorCode::StorageError,
                    "Lever could not save this assignment’s outcome.",
                );
            };
            outcome.broadcasts.push(event);
        }
        let result = if state == FleetTaskState::Stopped {
            FleetReply::StoppedBeforeSending {
                pair: saved.pair,
                receipt: Box::new(FleetTaskReceipt {
                    id: saved.id,
                    state,
                    child: None,
                    limits: FleetLimits {
                        status: DelegateStatus::Unverified,
                        capacity: None,
                    },
                    independent: false,
                    result: None,
                    notice: None,
                    decision: None,
                    answered: None,
                }),
            }
        } else {
            FleetReply::ClosedTask {
                thread: saved.id.parent,
                task: saved.id.task,
            }
        };
        outcome.reply = Some(Reply::Fleet(Box::new(result)).into());
        outcome
    }

    fn check_member_access(
        &mut self,
        peer: u64,
        saved: OutgoingTask,
        address: SocketAddr,
        call: FleetTaskCall,
    ) -> wire::RequestOutcome {
        self.check_project_folders(
            peer,
            ProjectCheck::Fleet {
                thread: saved.id.parent,
                folders: self.folder_rules(saved.folder.cwd),
                check: Box::new(TaskCheck::Send {
                    contact: saved.contact,
                    call: Box::new(call),
                    address,
                }),
            },
        )
    }

    fn saved_member(&self, thread: &str, task: &str) -> Result<OutgoingTask, wire::RequestOutcome> {
        self.recorded()
            .outgoing_task(thread, task)
            .map_err(|_| wire::error_outcome(ErrorCode::StorageError, "Lever could not read this assignment."))?
            .ok_or_else(|| refused("Choose a paired assignment in this parent thread."))
    }

    pub(in crate::service) fn checked_fleet_send(
        &mut self,
        peer: u64,
        contact: i64,
        call: FleetTaskCall,
        address: SocketAddr,
        folders: &FolderRules,
        result: &ProjectResult,
    ) -> wire::RequestOutcome {
        let Some(id) = call.id() else {
            return refused("Choose a paired assignment.");
        };
        let saved = match self.saved_member(&id.parent, &id.task) {
            Ok(saved) => saved,
            Err(outcome) => return outcome,
        };
        if saved.contact != contact || &saved.id != id {
            return refused("The assignment changed. Check the task before sending.");
        }
        if let Err(outcome) = self.check_outgoing_access(&saved, folders, result) {
            if contact > 0 && matches!(call, FleetTaskCall::Start { .. }) {
                return self.contact_member(peer, saved, address, FleetTaskCall::Status { id: id.clone() });
            }
            return outcome;
        }
        self.contact_member(peer, saved, address, call)
    }

    fn contact_member(
        &mut self,
        peer: u64,
        saved: OutgoingTask,
        address: SocketAddr,
        call: FleetTaskCall,
    ) -> wire::RequestOutcome {
        let stop = matches!(call, FleetTaskCall::Stop { .. });
        if !self.can_send_to_peer(&call) {
            return refused("Keep private or oversized assignments and answers on this machine.");
        }
        let Ok((contact, event)) = self.record().fleet_contact(&saved, stop) else {
            return wire::error_outcome(ErrorCode::StorageError, "Lever could not save the assignment’s status.");
        };
        let destination = FleetDestination {
            pair: saved.pair,
            address,
        };
        let offer = self.peers.handoffs.contact_offer(&saved.id, &destination);
        let mut outcome = self.submit_fleet(peer, request(destination, call));
        if outcome.reply.is_none() {
            self.peers.task_contacts.insert(
                peer,
                TaskContact::Member {
                    task: saved.id.task,
                    contact,
                    offer,
                    agent: None,
                },
            );
        }
        outcome.broadcasts.extend(event);
        outcome
    }

    fn match_member_receipt(
        &mut self,
        task: &str,
        contact: i64,
        answer: &FleetReply,
    ) -> Result<Option<wire::Broadcast>, wire::RequestOutcome> {
        let invalid = || refused("Lever could not match this receipt. Check the assignment again.");
        let FleetReply::Received {
            response: FleetReport::Task(report),
            destination,
        } = answer
        else {
            return Err(invalid());
        };
        let FleetTaskReport::Receipt(receipt) = report.as_ref() else {
            return Err(invalid());
        };
        if receipt.id.task != task {
            return Err(invalid());
        }
        let event = self.record().reconcile_fleet(contact, receipt).map_err(|_| invalid())?;
        self.peers.handoffs.received(destination, receipt);
        Ok(event)
    }

    pub(super) fn complete_fleet_contact(
        &mut self,
        peer: u64,
        result: Result<FleetReply, Failure>,
        suggestions: Vec<String>,
        effects: &mut wire::Effects,
    ) {
        match (self.peers.task_contacts.remove(&peer), &result) {
            (Some(TaskContact::Observe { task, contact }), _) => {
                self.observed_handoff(peer, &task, contact, result, effects);
                return;
            }
            (
                Some(TaskContact::Member {
                    contact,
                    task,
                    offer,
                    agent,
                }),
                response,
            ) => {
                if let Ok(answer) = response {
                    match self.match_member_receipt(&task, contact, answer) {
                        Ok(event) => effects.broadcasts.extend(event),
                        Err(outcome) if agent.is_none() => {
                            effects.push_outcome(Some(peer), outcome);
                            return;
                        }
                        Err(_) => (),
                    }
                } else if let (Some(offer), Err(reason)) = (offer, response) {
                    self.failed_handoff_contact(&offer, &task, contact, *reason, effects);
                }
                if let Some(saved) = agent {
                    effects.push_outcome(Some(peer), self.handoff_receipt(peer, saved));
                    return;
                }
            }
            (Some(TaskContact::Offer { parent, thread }), Ok(answer)) => {
                if !self.offered_handoffs(peer, parent, &thread, answer) {
                    effects.push_outcome(Some(peer), refused(
                        "Check the destination thread and close any other handoff route for this parent and destination.",
                    ));
                    return;
                }
            }
            (
                Some(TaskContact::Assign(request)),
                Ok(FleetReply::List {
                    local: Some(local),
                    pairs,
                }),
            ) => {
                if !matches!(&request.fleet, Some(FleetGroup::Outgoing(choices))
                    if choices.iter().all(|choice| choice.pair.local == *local && pairs.contains(&choice.pair)))
                {
                    effects.replies.push(reply(peer, Err(Failure::Unpaired)));
                    return;
                }
                let outcome = self.check_fleet_assignment(peer, *request, None);
                effects.push_outcome(Some(peer), outcome);
                return;
            }
            (None, Ok(FleetReply::Revoked { pair })) => match self.record().fleet_revoked(pair) {
                Ok(changes) => effects.broadcasts.extend(changes),
                Err(_) => {
                    effects.push_outcome(Some(peer),wire::error_outcome(ErrorCode::StorageError,
                        "Pairing removed. Lever could not update the saved threads and assignments. Check their status on the destination."));
                    return;
                }
            },
            (Some(_), Ok(_)) => {
                effects.replies.push(reply(peer, Err(Failure::Unpaired)));
                return;
            }
            _ => (),
        }
        effects
            .replies
            .push(self.finish_project_request(peer, result, suggestions));
    }
}

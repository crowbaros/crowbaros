mod home;
mod projects;
mod tasks;
mod threads;

pub(super) use projects::Projects;
pub(super) use tasks::{Handoffs, TaskContact};
#[cfg(test)]
mod tests;

use super::super::requests::{public_fields, resolve_question_display_value};
use super::super::turns::{RequestTarget, Waiting};
use super::{RequestSender, Service, wire};
use crate::fleet::{Failure, Route, Update};
use crate::log::Log;
use crowbar_protocol::lever::{
    ErrorCode, FleetAnswer, FleetCall, FleetChoice, FleetDecision, FleetHomeCall, FleetQuestion, FleetReply,
    FleetReport, FleetRequest, FleetTicket, Reply, RequestState, fleet_message_fits,
};
use std::collections::{BTreeMap, HashSet};

fn reply(peer_id: u64, result: Result<FleetReply, Failure>) -> wire::PeerReply {
    let message = match result {
        Ok(answer) => Reply::Fleet(Box::new(answer)).into(),
        Err(reason) => {
            let (code, text) = reason.explanation();
            wire::error_reply(code, &text)
        }
    };
    wire::PeerReply {
        peer_id,
        message,
        subscribe: None,
    }
}

fn decision(route: &Route, waiting: &Waiting) -> Option<FleetDecision> {
    let record = &waiting.record;
    if waiting.thread_id != route.thread
        || !matches!(waiting.target, RequestTarget::Harness(_))
        || record.state != RequestState::Waiting
        || record.kind != "question"
        || record.act.is_some()
        || record.path.is_some()
        || record.secret.is_some()
        || record.choice.is_some()
        || record.note.is_some()
        || record.answer.is_some()
        || record.questions.len() > 32
    {
        return None;
    }
    let mut ids = HashSet::new();
    let mut prompts = HashSet::new();
    let mut questions = Vec::new();
    for q in &record.questions {
        if q.id.is_empty()
            || !ids.insert(&q.id)
            || !prompts.insert(q.prompt.trim())
            || q.answer.is_some()
            || q.options.iter().any(|option| {
                option.preview.is_some() || resolve_question_display_value(q, &option.label) != option.label
            })
        {
            return None;
        }
        let choices = q
            .options
            .iter()
            .map(|option| FleetChoice {
                label: option.label.clone(),
                description: option.description.clone(),
            })
            .collect();
        questions.push(FleetQuestion {
            prompt: q.prompt.clone(),
            header: q.header.clone(),
            multi_select: q.multi_select,
            choices,
        });
    }
    let question = FleetDecision {
        ticket: FleetTicket {
            origin: route.pair.local.id.clone(),
            destination: route.pair.peer.id.clone(),
            pairing: route.pair.pairing.clone(),
            route: route.id.clone(),
            thread: route.thread.clone(),
            turn: waiting.turn,
            request: record.id.clone(),
            subagent: record.subagent.clone(),
        },
        title: record.title.clone(),
        questions,
        can_decline: record.answers.iter().any(|(key, _)| key == "no"),
    };
    question.is_for(&route.pair.reversed()).then_some(question)
}

impl Service {
    pub(super) fn handle_fleet(&mut self, peer: u64, request: FleetRequest) -> wire::RequestOutcome {
        if !matches!(self.peers.request_sender(), Some(RequestSender::Person)) {
            return wire::error_outcome(
                ErrorCode::Unauthorized,
                "Only the person can pair machines or route requests.",
            );
        }
        if let Some(outcome) = self.handle_handoff_route(peer, &request) {
            return outcome;
        }
        if let FleetRequest::Revoke { pair, abandon_moves } = &request {
            match self.recorded().pending_thread_moves(pair) {
                Ok(pending) if pending == *abandon_moves => (),
                Ok(_) => {
                    return wire::error_outcome(
                        ErrorCode::Refused,
                        "The pending moves changed. Review them before removing this pairing.",
                    );
                }
                Err(error) => return wire::error_outcome(error.code(), error.message()),
            }
        }
        if let FleetRequest::Route { thread, .. } | FleetRequest::AcceptTasks { thread, .. } = &request
            && !self.can_route(thread)
        {
            return wire::error_outcome(ErrorCode::Refused, "Choose an available thread on this machine.");
        }
        match &request {
            FleetRequest::ShareHome { selection, .. } if !selection.valid() => {
                return wire::error_outcome(
                    ErrorCode::InvalidRequest,
                    "Choose up to 16 distinct definitions at one revision.",
                );
            }
            FleetRequest::ReviewHome(request) if self.home_target(request).is_none() => {
                return wire::error_outcome(ErrorCode::Refused, home::UNLINKED);
            }
            FleetRequest::Contact {
                operation: FleetCall::Home(FleetHomeCall::Read { .. }),
                ..
            } => {
                return wire::error_outcome(ErrorCode::Refused, "Review one of the offered definitions first.");
            }
            FleetRequest::Contact {
                operation: FleetCall::Threads(_),
                ..
            } => {
                return wire::error_outcome(
                    ErrorCode::Unauthorized,
                    "Use the paired thread list to read or move a thread.",
                );
            }
            FleetRequest::Contact {
                operation: FleetCall::Task(_),
                ..
            } => {
                return wire::error_outcome(ErrorCode::Refused, "Choose a saved assignment in its parent thread.");
            }
            FleetRequest::Assign { .. }
            | FleetRequest::Handoffs { .. }
            | FleetRequest::TaskTargets { .. }
            | FleetRequest::TaskQuestion { .. }
            | FleetRequest::SyncTask { .. }
            | FleetRequest::CloseTask { .. }
            | FleetRequest::AnswerTask { .. } => {
                return self.handle_fleet_task(peer, request);
            }
            _ => (),
        }
        self.submit_fleet(peer, request)
    }

    fn submit_fleet(&mut self, peer: u64, request: FleetRequest) -> wire::RequestOutcome {
        let job = match &request {
            FleetRequest::ShareProject { project, .. } => match self.project_route(project) {
                Ok(job) => job,
                Err(outcome) => return outcome,
            },
            FleetRequest::Contact {
                operation: FleetCall::Project(_),
                ..
            } => {
                return wire::error_outcome(
                    ErrorCode::Unauthorized,
                    "Use the saved project link for this destination.",
                );
            }
            _ => crate::fleet::ProjectJob::None,
        };
        if let FleetRequest::Contact { operation, .. } = &request
            && let Err(reason) = self.check_peer_message(operation)
        {
            return wire::error_outcome(ErrorCode::Refused, reason);
        }
        let Some(state) = self.store_dir() else {
            return wire::error_outcome(ErrorCode::StorageError, "Lever could not open the fleet record.");
        };
        let home = match &request {
            FleetRequest::ShareHome { .. } | FleetRequest::ReviewHome(_) => self.pending_actions.person_home(),
            _ => None,
        };
        let revoked = match &request {
            FleetRequest::Revoke { pair, .. } => Some(pair.clone()),
            _ => None,
        };
        match self.peers.fleet.submit(peer, state, request, job, home) {
            Ok(stopped) => {
                if let Some(pair) = revoked {
                    self.revoke_handoffs(&pair);
                }
                for (peer, reason) in stopped {
                    self.withdraw_project_route(peer);
                    self.peers.paired_threads.remove(&peer);
                    match self.peers.task_contacts.remove(&peer) {
                        Some(TaskContact::Observe { .. }) => (),
                        Some(TaskContact::Member { agent: Some(saved), .. }) => {
                            if let Some(message) = self.handoff_receipt(peer, saved).reply {
                                self.peers.keep_reply(wire::PeerReply {
                                    peer_id: peer,
                                    message,
                                    subscribe: None,
                                });
                            }
                        }
                        _ => self.peers.keep_reply(reply(peer, Err(reason))),
                    }
                }
                wire::RequestOutcome::default()
            }
            Err(reason) => {
                let (code, text) = reason.explanation();
                wire::error_outcome(code, &text)
            }
        }
    }

    fn withdraw_project_route(&mut self, peer: u64) {
        if self.peers.linked.remove(peer) {
            self.forget_project_check(peer);
            self.withdraw_linked_launch(peer);
            self.cancel_peer_work(peer, "Project sharing ended.");
        }
    }

    pub(in super::super) fn fleet_updates(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects::default();
        for update in self.peers.fleet.collect() {
            match update {
                Update::Reply {
                    peer,
                    result,
                    suggestions,
                } => {
                    if let Some(request) = self.peers.paired_threads.remove(&peer) {
                        let outcome = self.paired_answer(request, result, log);
                        effects.push_outcome(Some(peer), outcome);
                    } else {
                        self.complete_fleet_contact(peer, result, suggestions, &mut effects);
                    }
                }
                Update::Transfer { peer, transfer } => self.transfer_thread(peer, *transfer, log, &mut effects),
                Update::CheckHome { offer, file, reply } => {
                    let result = if self.can_send_to_peer(&offer) {
                        Ok(file
                            .as_ref()
                            .is_none_or(|(path, text)| self.secret_files().public_definition(path, text)))
                    } else {
                        Err(Failure::HomePrivate)
                    };
                    let _ = reply.send(result);
                }
                Update::ApplyHome { peer, review } => {
                    effects.push_outcome(Some(peer), self.apply_home(peer, *review));
                }
                Update::Project { peer, contact } => self.project_contact(peer, *contact, log, &mut effects),
                Update::Incoming {
                    peer,
                    route,
                    call,
                    reply,
                } => {
                    let response = match call {
                        FleetCall::Task(call) => {
                            let task = crate::fleet::IncomingTask { route, call, reply };
                            self.receive_fleet_task(peer, task, log, &mut effects);
                            continue;
                        }
                        FleetCall::Threads(call) => self.share_threads(peer, &route.pair, *call),
                        FleetCall::Project(_) | FleetCall::Home(_) => FleetReport::VerificationOnly {},
                        FleetCall::Pending {} => self.pending_for_peer(&route),
                        FleetCall::Answer { ticket, answer } => {
                            self.answer_from_peer(&route, ticket, answer, log, &mut effects)
                        }
                        FleetCall::Verify {} => FleetReport::Verified {},
                    };
                    let _ = reply.send(response);
                }
            }
        }
        self.follow_handoffs(&mut effects);
        effects
    }

    fn can_route(&self, thread: &str) -> bool {
        let record = self.recorded();
        !record.being_deleted(thread)
            && record
                .meta(thread)
                .is_ok_and(|meta| meta.is_some_and(|m| !m.has_pending_move()))
            && record
                .side_origin(thread)
                .is_ok_and(|side| side.is_none_or(|s| s.independent))
    }

    fn can_send_to_peer(&mut self, value: &impl serde::Serialize) -> bool {
        self.check_peer_message(value).is_ok()
    }

    fn check_peer_message(&mut self, value: &impl serde::Serialize) -> Result<(), &'static str> {
        let fields =
            serde_json::to_value(value).map_err(|_| "Could not prepare this message for the assigned machine.")?;
        if !fleet_message_fits(&fields) {
            return Err("The complete message exceeds 40 KiB. Shorten it before sending.");
        }
        let secrets = self.secret_files();
        if !public_fields(&fields, &|text| !secrets.private_on_this_machine(text)) {
            return Err("Keep private information on this machine.");
        }
        Ok(())
    }

    fn live_decision(&mut self, route: &Route, id: &str) -> Option<FleetDecision> {
        if !self.can_route(&route.thread) {
            return None;
        }
        let record = self.recorded();
        let waiting = record.waiting_request(id)?;
        if record.stop_caught(&route.thread, waiting.turn) || record.assignment_paused(&route.thread) != Ok(false) {
            return None;
        }
        if let Some(subagent) = &waiting.record.subagent {
            let working = record.working_subagent(subagent)?;
            if working.turn != waiting.turn || working.thread_id != route.thread || working.is_stopping() {
                return None;
            }
        } else {
            record.working_mode(&route.thread, waiting.turn)?;
        }
        let projected = decision(route, waiting)?;
        self.can_send_to_peer(&projected).then_some(projected)
    }

    fn pending_for_peer(&mut self, route: &Route) -> FleetReport {
        let pending = self.recorded().pending_requests(&route.thread);
        if pending.is_empty() && !self.has_root_ask(&route.thread) {
            return FleetReport::Idle {};
        }
        for request in pending {
            if !request.link.share
                && let Some(decision) = self.live_decision(route, &request.link.request)
            {
                return FleetReport::Question(Box::new(decision));
            }
        }
        FleetReport::LocalOnly {}
    }

    fn answer_from_peer(
        &mut self,
        route: &Route,
        ticket: FleetTicket,
        answer: FleetAnswer,
        log: &mut Log,
        effects: &mut wire::Effects,
    ) -> FleetReport {
        let Some(current) = self
            .live_decision(route, &ticket.request)
            .filter(|item| item.ticket == ticket)
        else {
            return FleetReport::Stale {};
        };
        let (choice, responses) = match answer {
            FleetAnswer::Decline {} if current.can_decline => ("no", None),
            FleetAnswer::Reply { answers } if answers.len() == current.questions.len() => {
                if answers.iter().any(|a| a.trim().is_empty() || a.len() > 8192) || !self.can_send_to_peer(&answers) {
                    return FleetReport::Invalid {};
                }
                let Some(waiting) = self.recorded().waiting_request(&ticket.request) else {
                    return FleetReport::Stale {};
                };
                let mut mapped = BTreeMap::new();
                for (question, value) in waiting.record.questions.iter().zip(answers) {
                    if resolve_question_display_value(question, &value) != value {
                        return FleetReport::Invalid {};
                    }
                    mapped.insert(question.id.clone(), value);
                }
                ("reply", Some(mapped))
            }
            _ => return FleetReport::Invalid {},
        };
        let outcome = self.handle_answer(&ticket.thread, &ticket.request, choice, responses, log);
        effects.broadcasts.extend(outcome.broadcasts);
        if matches!(
            outcome.reply.as_ref().and_then(wire::ReplyFrame::as_reply),
            Some(Reply::Ok)
        ) {
            FleetReport::Answered { ticket }
        } else {
            FleetReport::Stale {}
        }
    }
}

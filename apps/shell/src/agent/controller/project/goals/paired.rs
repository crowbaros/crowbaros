use super::{AgentCommand, AgentEffect, GoalState, GoalTarget, GoalsPanel, next_history_request, show};
use crate::agent::controller::{PairedGoalAction, PasteFailure};
use crate::agent::types::PairedGoalAnswer;
use crowbar_protocol::lever::{
    DelegateAccess, DelegateCapacity, FleetAssignment, FleetGoal, FleetTaskReport, FleetTaskState, FleetWork,
    LinkedGoalTask, LinkedProject, LinkedProjectRequest as Request, LinkedTarget, MAX_PAIRED_BRIEF_BYTES,
    PairedGoalTask,
};
use std::net::SocketAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PairedForm {
    pub(crate) goal: GoalTarget,
    pub(crate) turn: u64,
    pub(crate) step: PairedStep,
    pub(crate) address: String,
    pub(crate) brief: String,
    pub(crate) paste_error: Option<PasteFailure>,
    pub(crate) pending: Option<u64>,
    key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairedStep {
    Machines(Vec<LinkedProject>),
    Address(Box<LinkedProject>),
    Review {
        link: Box<LinkedProject>,
        thread: String,
        target: Box<LinkedTarget>,
        capacity: Option<DelegateCapacity>,
        choices: Vec<FleetWork>,
        selected: Option<usize>,
    },
    Reconnect {
        task: String,
        parent: String,
        paired: Box<PairedGoalTask>,
    },
}

impl PairedForm {
    pub(crate) fn addressing(&self) -> bool {
        matches!(self.step, PairedStep::Address(_) | PairedStep::Reconnect { .. })
    }

    pub(crate) fn writing(&self) -> bool {
        matches!(&self.step, PairedStep::Review { selected: Some(_), .. }) && self.pending.is_none()
    }

    pub(crate) fn brief_ready(&self) -> bool {
        self.paste_error.is_none() && !self.brief.trim().is_empty() && self.brief.len() <= MAX_PAIRED_BRIEF_BYTES
    }

    fn request(&mut self, request: Request, send_to: Option<SocketAddr>, effects: &mut Vec<AgentEffect>) {
        let serial = next_history_request();
        self.pending = Some(serial);
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::PairedGoal {
            serial,
            request: Box::new(request),
            send_to,
        }));
    }

    pub(crate) fn can_retry_contact(&self, goals: &GoalsPanel) -> bool {
        let PairedStep::Reconnect { task, parent, paired } = &self.step else {
            return false;
        };
        let retryable = |p: &PairedGoalTask| {
            p.view.status() == Some(FleetTaskState::Unconfirmed) && !p.check_only(self.goal.revision)
        };
        retryable(paired)
            && goals
                .rows
                .iter()
                .any(|row| self.goal.matches(row) && row.state == GoalState::Open)
            && goals.status.get(&self.goal.id).is_some_and(|status| {
                status
                    .tasks
                    .iter()
                    .any(|t| t.id == *task && t.thread == *parent && t.paired.as_deref().is_some_and(retryable))
            })
    }

    fn inspect(&self, address: SocketAddr, retry: bool) -> Option<LinkedGoalTask> {
        match &self.step {
            PairedStep::Address(link) => Some(LinkedGoalTask::Targets {
                link: link.clone(),
                address,
            }),
            PairedStep::Reconnect { task, parent, paired }
                if paired.check_only(self.goal.revision)
                    || !retry && paired.view.status() == Some(FleetTaskState::Unconfirmed) =>
            {
                Some(LinkedGoalTask::Status {
                    thread: parent.clone(),
                    task: task.clone(),
                    address,
                })
            }
            PairedStep::Reconnect { task, parent, .. } => Some(LinkedGoalTask::Sync {
                thread: parent.clone(),
                task: task.clone(),
                address,
            }),
            _ => None,
        }
    }

    fn assign(&mut self, thread: &str, key: impl FnOnce() -> Option<String>) -> Option<LinkedGoalTask> {
        let PairedStep::Review {
            link,
            thread: owner,
            target,
            choices,
            selected: Some(index),
            capacity,
            ..
        } = &self.step
        else {
            return None;
        };
        if !capacity.is_some_and(|c| c.available > 0) || !self.brief_ready() || target.place != link.place {
            return None;
        }
        let mut work = choices.get(*index)?.clone();
        work.brief.clone_from(&self.brief);
        let goal = FleetGoal {
            project: link.local.clone(),
            goal: self.goal.id.clone(),
            revision: self.goal.revision,
            place: target.place.clone(),
            copy: target.copy.clone(),
        };
        let assignment = FleetAssignment {
            goal: Some(Box::new(goal)),
            thread: owner.clone(),
            pair: link.destination.pair.clone(),
            work,
        };
        let key = self.key.clone().or_else(key)?;
        self.key = Some(key.clone());
        Some(LinkedGoalTask::Assign {
            thread: thread.into(),
            turn: self.turn,
            key,
            assignment: Box::new(assignment),
        })
    }

    fn review(&mut self, report: FleetTaskReport) -> bool {
        let PairedStep::Address(link) = &self.step else {
            return false;
        };
        let FleetTaskReport::Targets {
            linked: Some(target),
            thread,
            capacity,
            targets,
        } = report
        else {
            return false;
        };
        if target.place != link.place {
            return false;
        }
        let mut choices = Vec::new();
        for harness in targets {
            for model in harness.models {
                for effort in model.efforts.into_iter().flatten() {
                    for access in DelegateAccess::LIMITS
                        .into_iter()
                        .filter(|a| harness.access.contains(a))
                    {
                        choices.push(FleetWork {
                            instance: harness.instance.clone(),
                            model: model.id.clone(),
                            effort: effort.clone(),
                            access,
                            brief: String::new(),
                            purpose: None,
                            done_when: None,
                            stop_when: None,
                        });
                    }
                }
            }
        }
        self.step = PairedStep::Review {
            link: link.clone(),
            thread,
            target,
            capacity,
            choices,
            selected: None,
        };
        true
    }
}

impl GoalsPanel {
    pub(super) fn open_paired(
        &mut self,
        goal: GoalTarget,
        turn: u64,
        id: Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let step = if let Some(id) = id {
            let Some(task) = self
                .status
                .get(&goal.id)
                .and_then(|status| status.tasks.iter().find(|t| t.id == id))
            else {
                return false;
            };
            let Some(paired) = task.paired.clone().filter(|p| p.can_contact(goal.revision)) else {
                return false;
            };
            PairedStep::Reconnect {
                task: id,
                parent: task.thread.clone(),
                paired,
            }
        } else {
            PairedStep::Machines(Vec::new())
        };
        let mut form = PairedForm {
            goal,
            turn,
            step,
            address: String::new(),
            brief: String::new(),
            paste_error: None,
            pending: None,
            key: None,
        };
        if matches!(form.step, PairedStep::Machines(_)) {
            form.request(
                Request::Links {
                    local: Some(self.project.clone()),
                },
                None,
                effects,
            );
        }
        self.error = None;
        self.paired = Some(Box::new(form));
        show(effects);
        true
    }

    pub(super) fn paired_action(
        &mut self,
        pick: PairedGoalAction,
        key: impl FnOnce() -> Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        use PairedGoalAction::*;
        if matches!(pick, RetryContact) && !self.paired.as_ref().is_some_and(|form| form.can_retry_contact(self)) {
            return false;
        }
        let Some(form) = self.paired.as_mut().filter(|_| self.ready) else {
            return false;
        };
        if form.pending.is_some() && !matches!(pick, Address(_)) {
            return false;
        }
        self.error = None;
        match pick {
            Machine(id) => {
                let PairedStep::Machines(links) = &form.step else {
                    return false;
                };
                let Some(link) = links.iter().find(|l| l.destination.pair.pairing == id) else {
                    return false;
                };
                form.step = PairedStep::Address(Box::new(link.clone()));
                show(effects);
            }
            Address(input) if form.addressing() => {
                if input != form.address && matches!(form.step, PairedStep::Address(_)) {
                    form.pending = None;
                }
                form.address = input;
            }
            Check | RetryContact if form.addressing() => {
                let Ok(address) = form.address.trim().parse::<SocketAddr>() else {
                    self.error =
                        Some("Use the IP address and port shown by fleet accept on the assigned machine.".into());
                    return true;
                };
                let Some(operation) = form.inspect(address, matches!(pick, RetryContact)) else {
                    return false;
                };
                form.request(
                    Request::GoalTask {
                        operation: Box::new(operation),
                    },
                    None,
                    effects,
                );
            }
            Change => {
                let PairedStep::Review { selected, .. } = &mut form.step else {
                    return false;
                };
                *selected = None;
                show(effects);
            }
            Choose(index) => {
                let PairedStep::Review {
                    choices,
                    selected,
                    capacity,
                    ..
                } = &mut form.step
                else {
                    return false;
                };
                if index >= choices.len() || !capacity.is_some_and(|c| c.available > 0) {
                    return false;
                }
                *selected = Some(index);
                show(effects);
            }
            Brief(text, error) if form.writing() => {
                form.brief = text;
                form.paste_error = error;
            }
            Send if form.writing() => {
                if !self
                    .rows
                    .iter()
                    .any(|row| form.goal.matches(row) && row.state == GoalState::Open && form.turn == row.turn)
                {
                    self.error = Some("This goal changed. Check its current instructions before sending.".into());
                    return true;
                }
                let Ok(address) = form.address.trim().parse::<SocketAddr>() else {
                    return false;
                };
                let Some(operation) = form.assign(&self.thread, key) else {
                    self.error = Some("Choose an available harness and write a brief before sending.".into());
                    return true;
                };
                form.request(
                    Request::GoalTask {
                        operation: Box::new(operation),
                    },
                    Some(address),
                    effects,
                );
            }
            _ => return false,
        }
        true
    }

    pub(super) fn paired_answer(
        &mut self,
        serial: u64,
        result: Result<PairedGoalAnswer, String>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some(form) = self.paired.as_mut().filter(|f| f.pending == Some(serial)) else {
            return false;
        };
        form.pending = None;
        match result {
            Ok(PairedGoalAnswer::Links(links)) if matches!(form.step, PairedStep::Machines(_)) => {
                form.step = PairedStep::Machines(links);
            }
            Ok(PairedGoalAnswer::Targets(report)) => {
                if form.review(*report) {
                    show(effects);
                } else {
                    self.error = Some("The destination changed. Check the saved link.".into());
                }
            }
            Ok(PairedGoalAnswer::Saved { task, contact }) => {
                self.paired = None;
                self.error = contact
                    .err()
                    .map(|message| format!("Task {task} is saved here. {message} Check its status on this goal."));
                return true;
            }
            Err(message) => {
                self.error = Some(message);
                if matches!(form.step, PairedStep::Machines(_)) {
                    self.paired = None;
                    show(effects);
                }
            }
            _ => self.error = Some("Check the saved link and try again.".into()),
        }
        false
    }
}

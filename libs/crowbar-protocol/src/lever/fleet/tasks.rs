use super::super::{DelegateAccess, DelegateCapacity, DelegateModel, DelegateStatus};
use super::{FleetAnswer, FleetDecision, FleetMachine, FleetPair, FleetTicket, MachineId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetWork {
    pub instance: String,
    pub model: String,
    pub effort: String,
    pub access: DelegateAccess,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_when: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetAssignment {
    pub pair: FleetPair,
    pub thread: String,
    pub work: FleetWork,
}

/// Immutable origin and destination of one member. Addresses and open routes can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetTaskId {
    pub origin: MachineId,
    pub destination: MachineId,
    pub pairing: String,
    pub parent: String,
    pub turn: u64,
    pub group: String,
    pub task: String,
    pub position: u8,
    pub thread: String,
}

impl FleetTaskId {
    pub fn goes_to(&self, pair: &FleetPair) -> bool {
        let valid = |s: &str| !s.trim().is_empty() && s.len() <= 128 && !s.contains(char::is_control);
        self.origin == pair.local.id
            && self.destination == pair.peer.id
            && self.pairing == pair.pairing
            && self.origin != self.destination
            && self.turn > 0
            && self.turn <= i64::MAX as u64
            && self.position < 3
            && valid(&self.parent)
            && valid(&self.group)
            && valid(&self.task)
            && valid(&self.thread)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetTarget {
    pub instance: String,
    pub access: Vec<DelegateAccess>,
    pub models: Vec<DelegateModel>,
}

impl FleetTarget {
    pub fn offers(&self, work: &FleetWork) -> bool {
        self.instance == work.instance
            && work.access.limited()
            && self.access.contains(&work.access)
            && self.models.iter().any(|model| {
                model.id == work.model
                    && model
                        .efforts
                        .as_ref()
                        .is_some_and(|levels| levels.contains(&work.effort))
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetLimits {
    pub status: DelegateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<DelegateCapacity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetChild {
    pub thread: String,
    pub turn: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FleetTaskState {
    Unsent,
    Unconfirmed,
    Working,
    Question,
    LocalDecision,
    Stopping,
    Stopped,
    Done,
    Failed,
    Interrupted,
    Refused,
}

impl FleetTaskState {
    pub fn ended(self) -> bool {
        matches!(
            self,
            Self::Stopped | Self::Done | Self::Failed | Self::Interrupted | Self::Refused
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unsent => "Ready to send",
            Self::Unconfirmed => "Awaiting confirmation",
            Self::Working => "Working",
            Self::Question => "Waiting for you",
            Self::LocalDecision => "Answer on that machine",
            Self::Stopping => "Stop requested",
            Self::Stopped => "Stopped",
            Self::Done => "Done",
            Self::Failed => "Failed",
            Self::Interrupted => "Interrupted",
            Self::Refused => "Not started",
        }
    }
}

/// Public attribution in the task list. A child here is never a local thread link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetTaskView {
    Incoming {
        machine: FleetMachine,
        parent: String,
        turn: u64,
        group: String,
        task: String,
        position: u8,
    },
    Outgoing {
        machine: FleetMachine,
        thread: String,
        state: FleetTaskState,
        #[serde(default)]
        unconfirmed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        child: Option<FleetChild>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<FleetLimits>,
        #[serde(default)]
        independent: bool,
    },
}

impl FleetTaskView {
    pub fn machine(&self) -> &FleetMachine {
        match self {
            Self::Incoming { machine, .. } | Self::Outgoing { machine, .. } => machine,
        }
    }

    pub fn location(&self) -> String {
        let machine = self.machine();
        let short: String = machine.id.0.chars().take(8).collect();
        match self {
            Self::Incoming { .. } => format!("From {} · {short}", machine.name),
            Self::Outgoing { .. } => format!("On {} · {short}", machine.name),
        }
    }

    pub fn details(&self) -> String {
        use std::fmt::Write;
        let mut text = format!("{} · {}", self.machine().name, self.machine().id.0);
        match self {
            Self::Incoming {
                parent,
                turn,
                group,
                task,
                ..
            } => {
                let _ = write!(text, " · from {parent} turn {turn} · {group} · {task}");
            }
            Self::Outgoing {
                thread,
                child,
                limits,
                independent,
                ..
            } => {
                let _ = write!(text, " · destination {thread}");
                if let Some(child) = child {
                    let _ = write!(text, " · child {} turn {}", child.thread, child.turn);
                }
                if *independent {
                    text.push_str(" · independent");
                }
                if let Some(limits) = limits {
                    let _ = write!(text, " · last check · {}", limits.status.label());
                    if let Some(capacity) = limits.capacity {
                        let _ = write!(text, " · {} of {} places in use", capacity.active, capacity.limit);
                    }
                }
            }
        }
        text
    }

    pub fn status(&self) -> Option<FleetTaskState> {
        match self {
            Self::Outgoing {
                unconfirmed: true,
                state,
                ..
            } if *state != FleetTaskState::Stopping => Some(FleetTaskState::Unconfirmed),
            Self::Outgoing { state, .. } => Some(*state),
            Self::Incoming { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetTaskReceipt {
    pub id: FleetTaskId,
    pub state: FleetTaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<FleetChild>,
    pub limits: FleetLimits,
    #[serde(default)]
    pub independent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Box<FleetDecision>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<FleetTicket>,
}

impl FleetTaskReceipt {
    pub fn matches(&self, id: &FleetTaskId, pair: &FleetPair) -> bool {
        use FleetTaskState as State;
        &self.id == id
            && id.goes_to(pair)
            && self.state != State::Unsent
            && self.child.as_ref().is_none_or(|child| {
                child.turn > 0
                    && child.turn <= i64::MAX as u64
                    && !child.thread.trim().is_empty()
                    && child.thread.len() <= 128
                    && !child.thread.contains(char::is_control)
            })
            && (self.child.is_some() || matches!(self.state, State::Refused | State::Stopped | State::Unconfirmed))
            && (self.child.is_some() || (!self.independent && self.result.is_none()))
            && (self.state != State::Refused || self.child.is_none())
            && (self.result.is_none()
                || matches!(
                    self.state,
                    State::Done | State::Failed | State::Interrupted | State::Stopped
                ))
            && (self.state == State::Question) == self.decision.is_some()
            && self.answered.as_ref().is_none_or(|ticket| {
                !self.independent
                    && ticket.comes_from(pair)
                    && self
                        .child
                        .as_ref()
                        .is_some_and(|c| ticket.thread == c.thread && ticket.turn == c.turn)
            })
            && self.decision.as_ref().is_none_or(|decision| {
                !self.independent
                    && decision.is_for(pair)
                    && self
                        .child
                        .as_ref()
                        .is_some_and(|c| decision.ticket.thread == c.thread && decision.ticket.turn == c.turn)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetTaskCall {
    Targets {},
    Start {
        id: FleetTaskId,
        work: FleetWork,
    },
    Status {
        id: FleetTaskId,
    },
    Stop {
        id: FleetTaskId,
    },
    Answer {
        id: FleetTaskId,
        ticket: FleetTicket,
        answer: FleetAnswer,
        limits: FleetLimits,
    },
}

impl FleetTaskCall {
    pub fn id(&self) -> Option<&FleetTaskId> {
        match self {
            Self::Targets {} => None,
            Self::Start { id, .. } | Self::Status { id } | Self::Stop { id } | Self::Answer { id, .. } => Some(id),
        }
    }

    pub fn accepts(&self, pair: &FleetPair, report: &FleetTaskReport) -> bool {
        match (self, report) {
            (Self::Targets {}, FleetTaskReport::Targets { thread, targets, .. }) => {
                !thread.trim().is_empty()
                    && !thread.contains(char::is_control)
                    && thread.len() <= 128
                    && targets.iter().enumerate().all(|(index, target)| {
                        !target.instance.trim().is_empty()
                            && !targets[..index].iter().any(|other| other.instance == target.instance)
                            && !target.access.is_empty()
                            && target.access.iter().all(|a| a.limited())
                            && !target.models.is_empty()
                            && target.models.iter().all(|model| {
                                !model.id.trim().is_empty()
                                    && model.efforts.as_ref().is_some_and(|levels| {
                                        !levels.is_empty() && levels.iter().all(|level| !level.trim().is_empty())
                                    })
                            })
                    })
            }
            (_, FleetTaskReport::Receipt(receipt)) => {
                self.id().is_some_and(|id| receipt.matches(id, pair))
                    && match (self, &receipt.answered) {
                        (Self::Answer { ticket, limits, .. }, Some(got)) => {
                            ticket == got && *limits == receipt.limits && limits.status == DelegateStatus::Available
                        }
                        (_, None) => true,
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetTaskReport {
    Targets {
        thread: String,
        capacity: Option<DelegateCapacity>,
        targets: Vec<FleetTarget>,
    },
    Receipt(Box<FleetTaskReceipt>),
}

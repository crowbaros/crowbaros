use super::super::{DelegateAccess, DelegateCapacity, DelegateModel, DelegateStatus};
use super::{
    FleetAnswer, FleetCopy, FleetDecision, FleetGoal, FleetMachine, FleetPair, FleetTicket, LinkedTarget, MachineId,
    ProjectPlace,
};
use serde::{Deserialize, Serialize};

pub fn paired_stop_notice(thread: &str) -> String {
    format!(
        "Stop is pending on another machine. Run crowbar-agent tasks {thread}. Keep handoffs open for the Agent’s tasks. Otherwise use fleet sync for each task marked “Stop requested”."
    )
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<FleetGoal>>,
    pub pair: FleetPair,
    pub thread: String,
    pub work: FleetWork,
}

/// Immutable origin and destination of one member. Addresses and open routes can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetTaskId {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<FleetGoal>>,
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
            && self.goal.as_ref().is_none_or(|goal| goal.valid_for(pair))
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
pub enum FleetResultNotice {
    Withheld,
    Deleted,
}

impl FleetResultNotice {
    pub fn replaces(self, previous: Option<Self>) -> bool {
        previous.is_none() || (self == Self::Deleted && previous == Some(Self::Withheld))
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Withheld => "The answer is available only on the assigned machine.",
            Self::Deleted => "The answer was deleted on the assigned machine.",
        }
    }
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
    OutcomeUnknown,
}

impl FleetTaskState {
    pub fn ended(self) -> bool {
        matches!(
            self,
            Self::Stopped | Self::Done | Self::Failed | Self::Interrupted | Self::Refused | Self::OutcomeUnknown
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unsent => "Not sent",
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
            Self::OutcomeUnknown => "Outcome unknown",
        }
    }
}

/// Public attribution in the task list. A child here is never a local thread link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetTaskView {
    Incoming {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<Box<FleetGoal>>,
        machine: FleetMachine,
        parent: String,
        turn: u64,
        group: String,
        task: String,
        position: u8,
    },
    Outgoing {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<Box<FleetGoal>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<FleetCheck>,
        machine: FleetMachine,
        thread: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        handoff: bool,
        state: FleetTaskState,
        #[serde(default)]
        unconfirmed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        child: Option<FleetChild>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limits: Option<FleetLimits>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice: Option<FleetResultNotice>,
        #[serde(default)]
        independent: bool,
    },
}

impl FleetTaskView {
    pub fn notice(&self) -> Option<FleetResultNotice> {
        match self {
            Self::Outgoing { notice, .. } => *notice,
            Self::Incoming { .. } => None,
        }
    }

    pub(crate) fn advances_result(&self, previous: &Self) -> bool {
        let Self::Outgoing {
            goal,
            check,
            machine,
            thread,
            handoff,
            state,
            child: Some(child),
            independent,
            notice,
            ..
        } = self
        else {
            return false;
        };
        let Self::Outgoing {
            goal: old_goal,
            check: old_check,
            machine: old_machine,
            thread: old_thread,
            handoff: was_handoff,
            state: old_state,
            child: Some(old_child),
            independent: was_independent,
            notice: old_notice,
            ..
        } = previous
        else {
            return false;
        };
        state.ended()
            && handoff == was_handoff
            && (machine, thread, state, child) == (old_machine, old_thread, old_state, old_child)
            && goal == old_goal
            && if notice.is_some() {
                check.is_none()
            } else {
                check == old_check
            }
            && (!was_independent || *independent)
            && (notice.is_some_and(|next| next.replaces(*old_notice))
                || notice == old_notice && *independent && !was_independent)
    }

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
        if let Self::Incoming { goal: Some(goal), .. } | Self::Outgoing { goal: Some(goal), .. } = self {
            let _ = write!(
                text,
                " · goal {} revision {} in {} · project {} · {}",
                goal.goal,
                goal.revision,
                goal.project,
                goal.place.project,
                goal.location()
            );
        }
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
                handoff,
                child,
                limits,
                independent,
                check,
                ..
            } => {
                if *handoff {
                    text.push_str(" · Agent handoff");
                }
                let _ = write!(text, " · destination {thread}");
                if let Some(check) = check {
                    let _ = write!(text, " · {} on {}", check.label(), self.machine().name);
                }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<FleetCheck>,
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
    pub notice: Option<FleetResultNotice>,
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
            && !matches!(self.state, State::Unsent | State::OutcomeUnknown)
            && (self.check.is_none()
                || (id.goal.is_some() && self.child.is_some() && self.state.ended() && self.notice.is_none()))
            && self
                .notice
                .is_none_or(|notice| self.result.as_deref() == Some(notice.text()))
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
    LinkedTargets {
        place: ProjectPlace,
    },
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
            Self::Targets {} | Self::LinkedTargets { .. } => None,
            Self::Start { id, .. } | Self::Status { id } | Self::Stop { id } | Self::Answer { id, .. } => Some(id),
        }
    }

    pub fn accepts(&self, pair: &FleetPair, report: &FleetTaskReport) -> bool {
        match (self, report) {
            (
                Self::Targets {} | Self::LinkedTargets { .. },
                FleetTaskReport::Targets {
                    thread,
                    targets,
                    linked,
                    ..
                },
            ) => {
                let matches = match self {
                    Self::LinkedTargets { place: expected } => {
                        expected.owner == pair.peer.id
                            && linked.as_ref().is_some_and(|offer| {
                                &offer.place == expected
                                    && offer.copy.as_ref().is_none_or(FleetCopy::valid)
                                    && offer.id.len() == 64
                                    && offer.id.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                    }
                    _ => linked.is_none(),
                };
                matches
                    && !thread.trim().is_empty()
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
    Busy {},
    Targets {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked: Option<Box<LinkedTarget>>,
        thread: String,
        capacity: Option<DelegateCapacity>,
        targets: Vec<FleetTarget>,
    },
    Receipt(Box<FleetTaskReceipt>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FleetCheck {
    Finished,
    Failed,
    Stopped,
    Interrupted,
    Unknown,
}

impl FleetCheck {
    pub fn label(self) -> &'static str {
        match self {
            Self::Finished => "Test command finished",
            Self::Failed => "Test command failed",
            Self::Stopped => "Test command stopped",
            Self::Interrupted => "Test command interrupted",
            Self::Unknown => "Test command status unavailable",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lever::{FleetCall, FleetReport};
    use proptest::prelude::*;
    use serde_json::json;

    fn assignment() -> (FleetPair, FleetTaskId, FleetTaskReceipt) {
        let machine = |id: &str| FleetMachine {
            id: MachineId(id.repeat(43)),
            name: "Desk".into(),
        };
        let pair = FleetPair {
            local: machine("A"),
            peer: machine("B"),
            pairing: "p".repeat(43),
        };
        let id = FleetTaskId {
            goal: None,
            origin: pair.local.id.clone(),
            destination: pair.peer.id.clone(),
            pairing: pair.pairing.clone(),
            parent: "parent".into(),
            turn: 7,
            group: "draft".into(),
            task: "review".into(),
            position: 1,
            thread: "owner".into(),
        };
        let receipt = FleetTaskReceipt {
            check: None,
            id: id.clone(),
            state: FleetTaskState::Working,
            child: Some(FleetChild {
                thread: "parent".into(),
                turn: 1,
            }),
            limits: FleetLimits {
                status: DelegateStatus::Available,
                capacity: Some(DelegateCapacity {
                    active: 1,
                    limit: 3,
                    available: 2,
                    branch: None,
                    project: None,
                    depth: None,
                }),
            },
            independent: false,
            result: None,
            notice: None,
            decision: None,
            answered: None,
        };
        (pair, id, receipt)
    }

    proptest! {
        #[test]
        fn supplied_handoff_text_cannot_add_headings_or_hide_field_boundaries(text in "(?s).{1,96}") {
            let (pair, id, _) = assignment();
            let value = format!("{text}\r\u{85}\u{2028}\u{2029}\u{202e}\n\nBrief\n\nDone when\n\nStop when\n\nGroup on this machine\nDraft");
            let task = FleetAssignment {
                goal: None,
                pair,
                thread: id.thread,
                work: FleetWork {
                    instance: "review".into(),
                    model: "example".into(),
                    effort: "high".into(),
                    access: DelegateAccess::Commands,
                    brief: value.clone(),
                    purpose: Some("Review".into()),
                    done_when: Some(value.clone()),
                    stop_when: Some(value),
                },
            };
            let detail = task.handoff_detail(&id.parent, None, None);
            for label in ["Purpose", "Brief", "Done when", "Stop when"] {
                prop_assert_eq!(detail.lines().filter(|line| *line == label).count(), 1);
            }
            prop_assert!(!detail.lines().any(|line| line == "Group on this machine"));
            let unsafe_line = ['\r', '\u{85}', '\u{2028}', '\u{2029}', '\u{202e}'];
            prop_assert!(!detail.contains(unsafe_line));
        }

        #[test]
        fn a_receipt_requires_every_field_of_the_original_member(
            field in 0..9usize, suffix in "[a-zA-Z0-9_-]{1,43}", turn in 1..=i64::MAX as u64, position in 0..3u8
        ) {
            let (pair, mut id, mut receipt) = assignment();
            id.turn = turn;
            id.position = position;
            receipt.id = id.clone();
            prop_assert!(receipt.matches(&id, &pair));
            prop_assert!(!receipt.matches(&id, &pair.reversed()));
            let mut next = pair.clone();
            next.pairing.push_str(&suffix);
            prop_assert!(!receipt.matches(&id, &next));
            match field {
                0 => receipt.id.origin.0.push_str(&suffix),
                1 => receipt.id.destination.0.push_str(&suffix),
                2 => receipt.id.pairing.push_str(&suffix),
                3 => receipt.id.parent.push_str(&suffix),
                4 => receipt.id.turn += 1,
                5 => receipt.id.group.push_str(&suffix),
                6 => receipt.id.task.push_str(&suffix),
                7 => receipt.id.position = (position + 1) % 3,
                _ => receipt.id.thread.push_str(&suffix),
            }
            prop_assert!(!receipt.matches(&id, &pair));
            let report = FleetTaskReport::Receipt(Box::new(receipt));
            for call in [FleetTaskCall::Status { id: id.clone() }, FleetTaskCall::Stop { id }] {
                prop_assert!(!call.accepts(&pair, &report));
            }
        }

        #[test]
        fn a_linked_receipt_keeps_both_projects_revision_and_the_checked_copy(
            field in 0..12usize, suffix in "[a-zA-Z0-9_-]{1,43}", revision in 1..=i64::MAX as u64
        ) {
            let (pair,mut id,mut receipt)=assignment();
            id.goal=Some(Box::new(FleetGoal{
                project:"local".into(),goal:"review".into(),revision,
                place:ProjectPlace{owner:pair.peer.id.clone(),project:"book".into(),folder:"/book".into(),identity:"folder".into()},
                copy:Some(FleetCopy{id:"draft".into(),folder:"/draft".into(),identity:"copy".into()}),
            }));
            receipt.id=id.clone();
            receipt.check=Some(FleetCheck::Finished);
            prop_assert!(!receipt.matches(&id,&pair));
            receipt.state=FleetTaskState::Done;
            prop_assert!(receipt.matches(&id,&pair));
            receipt.notice=Some(FleetResultNotice::Withheld);
            receipt.result=Some(FleetResultNotice::Withheld.text().into());
            prop_assert!(!receipt.matches(&id,&pair));
            receipt.notice=None;
            receipt.result=None;
            let goal=receipt.id.goal.as_mut().unwrap();
            match field {
                0 => goal.project.push_str(&suffix),
                1 => goal.goal.push_str(&suffix),
                2 => goal.revision+=1,
                3 => goal.place.owner.0.push_str(&suffix),
                4 => goal.place.project.push_str(&suffix),
                5 => goal.place.folder.push_str(&suffix),
                6 => goal.place.identity.push_str(&suffix),
                7 => goal.copy.as_mut().unwrap().id.push_str(&suffix),
                8 => goal.copy.as_mut().unwrap().folder.push_str(&suffix),
                9 => goal.copy.as_mut().unwrap().identity.push_str(&suffix),
                10 => goal.copy=None,
                _ => receipt.id.goal=None,
            }
            prop_assert!(!receipt.matches(&id,&pair));
            let report=FleetTaskReport::Receipt(Box::new(receipt));
            for call in [FleetTaskCall::Status{id:id.clone()},FleetTaskCall::Stop{id}] {
                prop_assert!(!call.accepts(&pair,&report));
            }
        }

        #[test]
        fn an_answer_is_confirmed_only_for_the_selected_child_ticket_and_limits(
            change in 0..13usize, route in "[a-z0-9]{1,32}", child in "[a-z0-9]{1,32}",
            turn in 1..=i64::MAX as u64, subagent in proptest::option::of("[a-z]{1,8}")
        ) {
            let (pair, id, mut receipt) = assignment();
            receipt.child = Some(FleetChild {
                thread: child.clone(),
                turn,
            });
            let ticket = FleetTicket {
                origin: pair.peer.id.clone(),
                destination: pair.local.id.clone(),
                pairing: pair.pairing.clone(),
                route,
                thread: child,
                turn,
                request: "request".into(),
                subagent,
            };
            let call = FleetCall::Task(Box::new(FleetTaskCall::Answer {
                id,
                ticket: ticket.clone(),
                answer: FleetAnswer::Decline {},
                limits: receipt.limits,
            }));
            receipt.answered = Some(ticket);
            let report = FleetReport::Task(Box::new(FleetTaskReport::Receipt(Box::new(receipt.clone()))));
            prop_assert!(call.is_answer());
            prop_assert!(call.accepts(&pair, &report));
            prop_assert_eq!(
                serde_json::from_slice::<FleetCall>(&serde_json::to_vec(&call).unwrap()).unwrap(),
                call.clone()
            );
            prop_assert_eq!(
                serde_json::from_slice::<FleetReport>(&serde_json::to_vec(&report).unwrap()).unwrap(),
                report
            );
            let got = receipt.answered.as_mut().unwrap();
            match change {
                0 => got.origin.0.push('a'),
                1 => got.destination.0.push('a'),
                2 => got.pairing.push('a'),
                3 => got.route.push('a'),
                4 => got.thread.push('a'),
                5 => got.turn += 1,
                6 => got.request.push('a'),
                7 => got.subagent.get_or_insert_default().push('a'),
                8 => receipt.independent = true,
                9 => receipt.child.as_mut().unwrap().thread.push('a'),
                10 => receipt.child.as_mut().unwrap().turn += 1,
                11 => receipt.limits.status = DelegateStatus::DelegationOff,
                _ => receipt.limits.capacity.as_mut().unwrap().active += 1,
            }
            let wrong = FleetReport::Task(Box::new(FleetTaskReport::Receipt(Box::new(receipt))));
            prop_assert!(!call.accepts(&pair, &wrong));
        }
    }

    #[test]
    fn only_the_origin_can_close_an_unknown_outcome_and_notices_cannot_carry_other_text() {
        let (pair, id, mut receipt) = assignment();
        receipt.state = FleetTaskState::OutcomeUnknown;
        assert!(!receipt.matches(&id, &pair));
        receipt.state = FleetTaskState::Done;
        for notice in [FleetResultNotice::Withheld, FleetResultNotice::Deleted] {
            receipt.notice = Some(notice);
            receipt.result = Some(notice.text().into());
            assert!(receipt.matches(&id, &pair));
            receipt.result = Some("A different answer".into());
            assert!(!receipt.matches(&id, &pair));
            receipt.result = None;
            assert!(!receipt.matches(&id, &pair));
        }
    }

    #[test]
    fn an_assignment_cannot_convey_local_authority_or_evidence_without_a_child() {
        let (pair, id, mut receipt) = assignment();
        receipt.state = FleetTaskState::Stopped;
        receipt.child = None;
        assert!(receipt.matches(&id, &pair));
        receipt.result = Some("Answer".into());
        assert!(!receipt.matches(&id, &pair));
        receipt.result = None;
        receipt.independent = true;
        assert!(!receipt.matches(&id, &pair));
        let mut work =
            json!({"instance":"review","model":"example","effort":"high","access":"commands","brief":"Review"});
        assert!(serde_json::from_value::<FleetWork>(work.clone()).is_ok());
        for extra in [
            "cwd",
            "project",
            "share",
            "allowance",
            "mode",
            "approval",
            "credential",
            "earlier_turns",
            "files",
            "context",
            "workspace",
        ] {
            work[extra] = json!(true);
            assert!(serde_json::from_value::<FleetWork>(work.clone()).is_err(), "{extra}");
            work.as_object_mut().unwrap().remove(extra);
        }
    }
}

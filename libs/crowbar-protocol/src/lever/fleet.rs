mod home;
mod places;
mod projects;
pub use places::*;
mod tasks;
mod threads;
pub use tasks::*;
pub use threads::*;

use super::harness::SecretValue;
pub use home::*;
pub use projects::*;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

pub const MAX_PAIRED_BRIEF_BYTES: usize = 24 * 1024;

pub fn fleet_message_fits(value: &impl Serialize) -> bool {
    serde_json::to_vec(value).is_ok_and(|body| body.len() <= 40 * 1024)
}

/// The public key of one Lever. A name or a network address can change owners.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MachineId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetMachine {
    pub id: MachineId,
    pub name: String,
}

/// Both identities and the particular pairing the person confirmed here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetPair {
    pub local: FleetMachine,
    pub peer: FleetMachine,
    pub pairing: String,
}

impl FleetPair {
    /// Returns the same pairing from the other Lever's point of view.
    pub fn reversed(&self) -> Self {
        Self {
            local: self.peer.clone(),
            peer: self.local.clone(),
            pairing: self.pairing.clone(),
        }
    }
}

/// A selected peer and where to reach it for this operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetDestination {
    pub pair: FleetPair,
    pub address: SocketAddr,
}

/// A request stays on the machine and turn that raised it. Each open route
/// has its own tickets. Closing that route or replacing the pairing ends them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetTicket {
    pub origin: MachineId,
    pub destination: MachineId,
    pub pairing: String,
    pub route: String,
    pub thread: String,
    pub turn: u64,
    pub request: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
}

impl FleetTicket {
    /// Checks both identities and the pairing. Only the origin can check liveness.
    pub fn comes_from(&self, pair: &FleetPair) -> bool {
        self.origin == pair.peer.id && self.destination == pair.local.id && self.pairing == pair.pairing
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetChoice {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetQuestion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub prompt: String,
    pub multi_select: bool,
    pub choices: Vec<FleetChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetDecision {
    pub ticket: FleetTicket,
    pub title: String,
    pub questions: Vec<FleetQuestion>,
    pub can_decline: bool,
}

impl FleetDecision {
    /// Checks the selected origin and that there is a complete question to show.
    pub fn is_for(&self, pair: &FleetPair) -> bool {
        self.ticket.comes_from(pair)
            && !self.ticket.route.is_empty()
            && !self.ticket.thread.trim().is_empty()
            && self.ticket.turn > 0
            && !self.ticket.request.trim().is_empty()
            && self.ticket.subagent.as_ref().is_none_or(|id| !id.trim().is_empty())
            && (1..=32).contains(&self.questions.len())
            && self
                .questions
                .iter()
                .all(|q| !q.prompt.trim().is_empty() && q.choices.iter().all(|choice| !choice.label.trim().is_empty()))
    }
}

/// Only the owner maps these answers, in order, to its live harness questions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "choice", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetAnswer {
    Reply { answers: Vec<String> },
    Decline {},
}

/// The complete set of operations accepted over a paired connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetCall {
    Home(FleetHomeCall),
    Threads(Box<FleetThreadCall>),
    Project(Box<FleetProjectCall>),
    Task(Box<FleetTaskCall>),
    Verify {},
    Pending {},
    Answer { ticket: FleetTicket, answer: FleetAnswer },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "report", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetReport {
    Home(Box<FleetHomeReport>),
    Threads(Box<FleetThreadReport>),
    Project(Box<FleetProjectReport>),
    Task(Box<FleetTaskReport>),
    Verified {},
    Question(Box<FleetDecision>),
    VerificationOnly {},
    Idle {},
    LocalOnly {},
    Answered { ticket: FleetTicket },
    Stale {},
    Invalid {},
}

impl FleetCall {
    pub fn is_answer(&self) -> bool {
        matches!(self, Self::Answer { .. })
            || matches!(self, Self::Task(call) if matches!(call.as_ref(), FleetTaskCall::Answer { .. }))
    }

    /// Matches a report to this operation on an authenticated connection.
    pub fn accepts(&self, pair: &FleetPair, report: &FleetReport) -> bool {
        match (self, report) {
            (Self::Home(call), FleetReport::Home(report)) => call.accepts(pair, report),
            (Self::Home(_), FleetReport::VerificationOnly {} | FleetReport::Stale {}) => true,
            (Self::Threads(call), FleetReport::Threads(answer)) => call.accepts(pair, answer),
            (Self::Project(call), FleetReport::Project(answer)) => call.accepts(pair, answer),
            (Self::Project(_), FleetReport::VerificationOnly {} | FleetReport::Stale {}) => true,
            (Self::Task(call), FleetReport::Task(report)) => call.accepts(pair, report),
            (Self::Verify {}, FleetReport::Verified {})
            | (Self::Pending {}, FleetReport::Idle {} | FleetReport::LocalOnly {} | FleetReport::VerificationOnly {}) => {
                true
            }
            (Self::Pending {}, FleetReport::Question(decision)) => decision.is_for(pair),
            (Self::Answer { ticket, .. }, FleetReport::Stale {} | FleetReport::Invalid {}) => ticket.comes_from(pair),
            (Self::Answer { ticket, .. }, FleetReport::Answered { ticket: receipt }) => {
                ticket == receipt && ticket.comes_from(pair)
            }
            _ => false,
        }
    }
}

/// Person socket only. Wait, Confirm and Cancel belong to the connection
/// that began the offer, pairing or route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetRequest {
    List {},
    Offer {
        name: String,
        listen: SocketAddr,
    },
    Join {
        name: String,
        address: SocketAddr,
        code: SecretValue,
    },
    Wait {},
    Confirm {
        pair: FleetPair,
    },
    Cancel {},
    Revoke {
        pair: FleetPair,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        abandon_moves: Vec<String>,
    },
    Listen {
        pair: FleetPair,
        listen: SocketAddr,
    },
    Route {
        pair: FleetPair,
        thread: String,
        listen: SocketAddr,
    },
    ShareHome {
        pair: FleetPair,
        listen: SocketAddr,
        selection: HomeSelection,
    },
    ReviewHome(Box<ReviewHome>),
    ApplyHome {
        confirmation: String,
    },
    ShareThreads {
        pair: FleetPair,
        listen: SocketAddr,
        accept_moves: bool,
    },
    ShareProject {
        pair: FleetPair,
        project: String,
        listen: SocketAddr,
    },
    AcceptTasks {
        pair: FleetPair,
        thread: String,
        listen: SocketAddr,
    },
    TaskTargets {
        destination: FleetDestination,
    },
    Handoffs {
        parent: String,
        destination: FleetDestination,
        thread: String,
    },
    Assign {
        thread: String,
        turn: u64,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
        assignments: Vec<FleetAssignment>,
    },
    TaskQuestion {
        thread: String,
        task: String,
        address: SocketAddr,
    },
    SyncTask {
        thread: String,
        task: String,
        address: SocketAddr,
        #[serde(default)]
        stop: bool,
    },
    CloseTask {
        thread: String,
        task: String,
    },
    AnswerTask {
        thread: String,
        task: String,
        address: SocketAddr,
        ticket: Box<FleetTicket>,
        answer: FleetAnswer,
        limits: FleetLimits,
    },
    Contact {
        destination: FleetDestination,
        operation: FleetCall,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetReply {
    List {
        local: Option<FleetMachine>,
        pairs: Vec<FleetPair>,
    },
    Offered {
        local: FleetMachine,
        address: SocketAddr,
        code: SecretValue,
        seconds: u64,
    },
    Review {
        pair: FleetPair,
    },
    Paired {
        pair: FleetPair,
    },
    Cancelled {},
    Revoked {
        pair: FleetPair,
    },
    Listening {
        pair: FleetPair,
        address: SocketAddr,
    },
    Routing {
        pair: FleetPair,
        thread: String,
        address: SocketAddr,
    },
    SharingHome {
        offer: Box<HomeOffer>,
        address: SocketAddr,
    },
    HomeReview(Box<HomeReview>),
    SharingThreads {
        pair: FleetPair,
        address: SocketAddr,
        accept_moves: bool,
    },
    SharingProject {
        pair: FleetPair,
        project: String,
        address: SocketAddr,
    },
    AcceptingTasks {
        pair: FleetPair,
        thread: String,
        address: SocketAddr,
    },
    Assigned {
        thread: String,
        turn: u64,
        key: String,
        group: String,
        tasks: Vec<String>,
    },
    ClosedTask {
        thread: String,
        task: String,
    },
    StoppedBeforeSending {
        pair: FleetPair,
        receipt: Box<FleetTaskReceipt>,
    },
    Received {
        destination: FleetDestination,
        response: FleetReport,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    proptest! {
        #[test]
        fn a_receipt_is_oriented_and_never_survives_a_new_pairing(
            local in "[a-zA-Z0-9_-]{43}", peer in "[a-zA-Z0-9_-]{43}",
            pairing in "[a-zA-Z0-9_-]{43}", next in "[a-zA-Z0-9_-]{43}",
            thread in ".{1,40}", turn in any::<u64>(), request in ".{1,40}",
            subagent in proptest::option::of(".{1,40}"),
        ) {
            prop_assume!(local != peer && pairing != next);
            let machine = |id| FleetMachine { id: MachineId(id), name: "Same name".into() };
            let pair = FleetPair { local: machine(local), peer: machine(peer), pairing };
            let ticket = FleetTicket {
                origin: pair.peer.id.clone(), destination: pair.local.id.clone(), pairing: pair.pairing.clone(),
                route: "route".into(), thread, turn, request, subagent,
            };
            prop_assert_eq!(pair.reversed().reversed(), pair.clone());
            prop_assert!(ticket.comes_from(&pair));
            prop_assert!(!ticket.comes_from(&pair.reversed()));
            let other_origin = FleetTicket { origin: pair.local.id.clone(), ..ticket.clone() };
            let other_recipient = FleetTicket { destination: pair.peer.id.clone(), ..ticket.clone() };
            prop_assert!(!other_origin.comes_from(&pair));
            prop_assert!(!other_recipient.comes_from(&pair));
            let call = FleetCall::Answer { ticket: ticket.clone(), answer: FleetAnswer::Decline {} };
            let correct = FleetReport::Answered { ticket: ticket.clone() };
            prop_assert!(call.accepts(&pair, &correct));
            let mut changed = ticket.clone();
            changed.turn ^= 1;
            let incorrect = FleetReport::Answered { ticket: changed };
            prop_assert!(!call.accepts(&pair, &incorrect));
            let renewed = FleetPair { pairing: next, ..pair };
            prop_assert!(!call.accepts(&renewed, &correct));
            prop_assert!(!ticket.comes_from(&renewed));
            let receipt = FleetReport::Answered { ticket };
            let body = serde_json::to_vec(&receipt).unwrap();
            prop_assert_eq!(serde_json::from_slice::<FleetReport>(&body).unwrap(), receipt);
        }
    }

    #[test]
    fn a_network_call_cannot_name_a_local_operation_or_carry_extra_authority() {
        for value in [
            json!({"op":"send","thread":"t-1","text":"Start"}),
            json!({"call":"pending","thread":"t-1"}),
            json!({"call":"verify","op":"launch-thread"}),
            json!({"call":"stop","thread":"t-1"}),
            json!({"call":"answer-secret","values":{}}),
            json!({"call":"answer-share","share":"s-1"}),
        ] {
            assert!(serde_json::from_value::<FleetCall>(value).is_err());
        }
        for value in [
            json!({"choice":"once"}),
            json!({"choice":"always"}),
            json!({"choice":"reply","answers":["text"],"root":true}),
            json!({"choice":"decline","values":{}}),
        ] {
            assert!(serde_json::from_value::<FleetAnswer>(value).is_err());
        }
    }

    #[test]
    fn only_the_private_frames_contain_the_one_time_code() {
        let value = "synthetic-code-for-redaction";
        let code = SecretValue::from(value);
        let address = "127.0.0.1:1234".parse().unwrap();
        let local = FleetMachine {
            id: MachineId("local".into()),
            name: "Here".into(),
        };
        let offered = FleetReply::Offered {
            local,
            address,
            code: code.clone(),
            seconds: 300,
        };
        let join = FleetRequest::Join {
            name: "There".into(),
            address,
            code,
        };
        assert!(!format!("{offered:?} {join:?}").contains(value));
        assert!(serde_json::to_string(&offered).unwrap().contains(value));
        assert!(serde_json::to_string(&join).unwrap().contains(value));
    }
}

use super::harness::SecretValue;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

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

/// A request stays on the machine and turn that raised it. A fresh route or
/// a new pairing between the same machines invalidates its old tickets.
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
    Verify {},
    Pending {},
    Answer { ticket: FleetTicket, answer: FleetAnswer },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "report", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetReport {
    Verified {},
    Question(FleetDecision),
    Idle {},
    LocalOnly {},
    Answered { ticket: FleetTicket },
    Stale {},
    Invalid {},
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
    },
    Route {
        pair: FleetPair,
        thread: String,
        listen: SocketAddr,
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
    Routing {
        pair: FleetPair,
        thread: String,
        address: SocketAddr,
    },
    Received {
        destination: FleetDestination,
        response: FleetReport,
    },
}

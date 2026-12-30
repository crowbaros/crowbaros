mod listing;
#[cfg(test)]
mod tests;
pub use listing::ThreadListing;

use super::{FleetDestination, FleetMachine, FleetPair, LinkedTurn, MachineId};
use crate::lever::ThreadState;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

pub const FLEET_THREAD_PAGE: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedOwner {
    pub pair: FleetPair,
    pub address: Option<SocketAddr>,
}

impl PairedOwner {
    pub fn destination(&self) -> Option<FleetDestination> {
        Some(FleetDestination {
            pair: self.pair.clone(),
            address: self.address?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedThread {
    pub thread: String,
    pub title: String,
    pub project: Option<String>,
    pub state: ThreadState,
    pub updated: i64,
    pub waiting: bool,
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedThreadPage {
    pub threads: Vec<PairedThread>,
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedThreadRead {
    pub row: PairedThread,
    pub turns: Vec<LinkedTurn>,
    pub before: Option<u64>,
    pub withheld: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadTransfer {
    pub source: MachineId,
    pub destination: MachineId,
    pub pairing: String,
    pub thread: String,
    pub instance: String,
    pub revision: String,
}

impl ThreadTransfer {
    pub fn goes_to(&self, pair: &FleetPair) -> bool {
        self.source == pair.local.id
            && self.destination == pair.peer.id
            && self.pairing == pair.pairing
            && valid_id(&self.thread)
            && valid_instance(&self.instance)
            && self.revision.len() == 64
            && self.revision.bytes().all(|c| c.is_ascii_hexdigit())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewThreadMove {
    pub destination: FleetDestination,
    pub transfer: ThreadTransfer,
    pub source_revision: String,
    pub title: String,
    pub project: Option<String>,
    pub turns: usize,
    pub withheld: usize,
}

impl ReviewThreadMove {
    pub const UNDO_WARNING: &'static str = "After the move, you can’t use Undo on this thread’s past file changes.";

    pub fn counts(&self) -> String {
        let suffix = |n| if n == 1 { "" } else { "s" };
        format!(
            "Move {} ordinary turn{}. Keep {} private turn{} here.",
            self.turns,
            suffix(self.turns),
            self.withheld,
            suffix(self.withheld),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDeparture {
    pub review: ReviewThreadMove,
    pub received: Option<String>,
    #[serde(default)]
    pub abandoned: bool,
}

impl ThreadDeparture {
    pub fn pending(&self) -> bool {
        !self.abandoned && self.received.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PairedThreadsRequest {
    Owners {},
    List {
        owner: Option<FleetPair>,
        after: Option<String>,
    },
    Refresh {
        destination: FleetDestination,
        after: Option<String>,
    },
    Open {
        destination: FleetDestination,
        thread: String,
        before: Option<u64>,
    },
    Review {
        destination: FleetDestination,
        thread: String,
    },
    Move {
        review: Box<ReviewThreadMove>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PairedThreadsReply {
    Owners {
        local: Option<FleetMachine>,
        peers: Vec<PairedOwner>,
    },
    Listed {
        owner: Option<FleetPair>,
        page: PairedThreadPage,
        departures: Vec<ThreadDeparture>,
    },
    Refreshed {
        destination: FleetDestination,
        page: PairedThreadPage,
    },
    Opened {
        destination: FleetDestination,
        record: Box<PairedThreadRead>,
    },
    Review {
        review: Box<ReviewThreadMove>,
        retry: bool,
    },
    Moved {
        transfer: ThreadTransfer,
        thread: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "visit", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetThreadCall {
    List { after: Option<String> },
    Open { thread: String, before: Option<u64> },
    Offer {},
    Take { transfer: ThreadTransfer },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetThreadReport {
    List { page: PairedThreadPage },
    Opened { record: Box<PairedThreadRead> },
    Offered { instance: String },
    Ready { transfer: ThreadTransfer },
    Received { transfer: ThreadTransfer, thread: String },
    Refused { reason: String },
}

fn valid_instance(instance: &str) -> bool {
    !instance.trim().is_empty() && instance.len() <= 256 && label(instance)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn thread_label_char(c: char) -> bool {
    !c.is_control()
        && !matches!(c,'\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn label(text: &str) -> bool {
    text.len() <= 512 && text.chars().all(thread_label_char)
}

impl PairedThread {
    fn valid(&self) -> bool {
        valid_id(&self.thread) && label(&self.title) && self.project.as_deref().is_none_or(label)
    }
}

impl PairedThreadPage {
    pub fn follows(&self, after: Option<&str>) -> bool {
        self.threads.len() <= FLEET_THREAD_PAGE
            && self.threads.iter().all(PairedThread::valid)
            && self.threads.windows(2).all(|w| w[0].thread < w[1].thread)
            && self
                .threads
                .first()
                .is_none_or(|row| after.is_none_or(|id| row.thread.as_str() > id))
            && self
                .next
                .as_ref()
                .is_none_or(|next| self.threads.last().is_some_and(|row| row.thread == *next))
    }
}

impl FleetThreadCall {
    pub fn valid_for(&self, pair: &FleetPair) -> bool {
        match self {
            Self::List { after } => after.as_deref().is_none_or(valid_id),
            Self::Open { thread, before } => {
                valid_id(thread) && before.is_none_or(|n| (1..=i64::MAX as u64).contains(&n))
            }
            Self::Offer {} => true,
            Self::Take { transfer } => transfer.goes_to(pair),
        }
    }

    pub fn accepts(&self, pair: &FleetPair, report: &FleetThreadReport) -> bool {
        use FleetThreadReport as Report;
        self.valid_for(pair)
            && match (self, report) {
                (_, Report::Refused { reason }) => !reason.trim().is_empty() && label(reason),
                (Self::List { after }, Report::List { page }) => page.follows(after.as_deref()),
                (Self::Open { thread, before }, Report::Opened { record }) => {
                    record.row.valid()
                        && record.row.thread == *thread
                        && record.turns.len() <= 8
                        && record
                            .turns
                            .iter()
                            .all(|t| t.turn > 0 && before.is_none_or(|n| t.turn < n))
                        && record.turns.windows(2).all(|w| w[0].turn < w[1].turn)
                        && record.before.is_none_or(|n| {
                            n > 0
                                && before.is_none_or(|limit| n < limit)
                                && record.turns.first().is_none_or(|t| n <= t.turn)
                        })
                }
                (Self::Offer {}, Report::Offered { instance }) => valid_instance(instance),
                (
                    Self::Take { transfer },
                    Report::Received {
                        transfer: received,
                        thread,
                    },
                ) => transfer == received && valid_id(thread),
                _ => false,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovedTurn {
    pub message: String,
    pub answer: String,
    pub state: crate::lever::TurnState,
    pub started: i64,
    pub ended: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovedHistory {
    pub title: String,
    pub turns: Vec<MovedTurn>,
}

impl MovedHistory {
    pub const MAX_BYTES: usize = 8 * 1024 * 1024;
    pub const MAX_TURNS: usize = 16_384;

    pub fn valid(&self) -> bool {
        use crate::lever::TurnState;
        label(&self.title)
            && !self.turns.is_empty()
            && self.turns.len() <= Self::MAX_TURNS
            && self.turns.iter().all(|t| {
                matches!(
                    t.state,
                    TurnState::Done | TurnState::Failed | TurnState::Stopped | TurnState::Interrupted
                )
            })
    }
}

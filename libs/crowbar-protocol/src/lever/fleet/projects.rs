#[cfg(test)]
mod tests;

use super::{FleetAssignment, FleetDestination, FleetPair, LinkedProject, ProjectPlace};
use crate::lever::{ProjectStart, ThreadState, TurnState};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectOffer {
    pub place: ProjectPlace,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub start: ProjectStart,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnedThread {
    pub place: ProjectPlace,
    pub thread: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedThread {
    pub target: OwnedThread,
    pub title: String,
    pub state: ThreadState,
    pub start: ProjectStart,
    pub turn: Option<u64>,
    pub waiting: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedTurn {
    pub turn: u64,
    pub message: String,
    pub answer: String,
    pub state: TurnState,
    pub partial: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "visit", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ProjectVisit {
    Threads {
        #[serde(default)]
        query: String,
        #[serde(default)]
        offset: u32,
    },
    Open {
        target: OwnedThread,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<u64>,
    },
    Launch {
        key: String,
        text: String,
        expected: ProjectStart,
        #[serde(default)]
        require_images: bool,
    },
    Reply {
        key: String,
        target: OwnedThread,
        text: String,
        expected: ProjectStart,
    },
    Resolve {
        key: String,
    },
    Stop {
        target: OwnedThread,
        turn: u64,
    },
}

impl ProjectVisit {
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Launch { key, .. } | Self::Reply { key, .. } | Self::Resolve { key } => Some(key),
            _ => None,
        }
    }

    pub fn target(&self) -> Option<&OwnedThread> {
        match self {
            Self::Open { target, .. } | Self::Reply { target, .. } | Self::Stop { target, .. } => Some(target),
            _ => None,
        }
    }

    pub fn valid_at(&self, place: &ProjectPlace) -> bool {
        self.key().is_none_or(|key| {
            (1..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        }) && self.target().is_none_or(|target| {
            target.place == *place && !target.thread.trim().is_empty() && target.thread.len() <= 128
        }) && match self {
            Self::Launch { text, .. } | Self::Reply { text, .. } => !text.trim().is_empty() && text.len() <= 16 * 1024,
            Self::Threads { query, offset } => query.len() <= 512 && *offset <= 1_000_000,
            Self::Open { before, .. } => before.is_none_or(|n| (1..=i64::MAX as u64).contains(&n)),
            Self::Stop { turn, .. } => *turn > 0,
            Self::Resolve { .. } => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ProjectReport {
    Threads {
        start: ProjectStart,
        threads: Vec<LinkedThread>,
        next: Option<u32>,
    },
    Opened {
        thread: Box<LinkedThread>,
        turns: Vec<LinkedTurn>,
        before: Option<u64>,
    },
    Accepted {
        key: String,
        target: OwnedThread,
        turn: u64,
        start: ProjectStart,
        state: TurnState,
    },
    Retired {
        key: String,
    },
    Unknown {
        key: String,
    },
    Stopping {
        target: OwnedThread,
        turn: u64,
    },
    Unavailable {
        reason: String,
    },
}

impl ProjectVisit {
    pub fn accepts(&self, place: &ProjectPlace, report: &ProjectReport) -> bool {
        let here = |target: &OwnedThread| target.place == *place && !target.thread.trim().is_empty();
        self.valid_at(place)
            && match (self, report) {
                (_, ProjectReport::Unavailable { reason }) => !reason.trim().is_empty(),
                (Self::Threads { offset, .. }, ProjectReport::Threads { threads, next, .. }) => {
                    next.is_none_or(|more| more > *offset) && threads.iter().all(|t| here(&t.target))
                }
                (Self::Open { target, before }, ProjectReport::Opened { thread, turns, .. }) => {
                    target == &thread.target && turns.iter().all(|t| t.turn > 0 && before.is_none_or(|n| t.turn < n))
                }
                (
                    Self::Launch { key, .. } | Self::Reply { key, .. } | Self::Resolve { key },
                    ProjectReport::Accepted {
                        key: received,
                        target,
                        turn,
                        ..
                    },
                ) => {
                    key == received
                        && here(target)
                        && *turn > 0
                        && self.target().is_none_or(|asked| asked == target)
                        && (!matches!(self, Self::Launch { .. }) || *turn == 1)
                }
                (Self::Resolve { key }, ProjectReport::Unknown { key: received }) => key == received,
                (_, ProjectReport::Retired { key }) => self.key() == Some(key),
                (
                    Self::Stop { target, turn },
                    ProjectReport::Stopping {
                        target: received,
                        turn: accepted,
                    },
                ) => target == received && turn == accepted,
                _ => false,
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "project_call", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetProjectCall {
    Inspect {},
    Visit {
        place: ProjectPlace,
        operation: Box<ProjectVisit>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "project_report", rename_all = "kebab-case", deny_unknown_fields)]
pub enum FleetProjectReport {
    Offered(ProjectOffer),
    Visited {
        place: ProjectPlace,
        response: Box<ProjectReport>,
    },
}

impl FleetProjectCall {
    pub fn accepts(&self, pair: &FleetPair, report: &FleetProjectReport) -> bool {
        match (self, report) {
            (Self::Inspect {}, FleetProjectReport::Offered(offer)) => {
                offer.place.owner == pair.peer.id
                    && !offer.place.project.is_empty()
                    && !offer.place.folder.is_empty()
                    && !offer.place.identity.is_empty()
                    && !offer.name.trim().is_empty()
            }
            (
                Self::Visit { place, operation },
                FleetProjectReport::Visited {
                    place: received,
                    response,
                },
            ) => place.owner == pair.peer.id && place == received && operation.accepts(place, response),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LinkedProjectRequest {
    GoalTask {
        operation: Box<LinkedGoalTask>,
    },
    Links {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        local: Option<String>,
    },
    Inspect {
        destination: FleetDestination,
    },
    Link {
        local: String,
        destination: FleetDestination,
        place: ProjectPlace,
    },
    Unlink {
        link: LinkedProject,
    },
    Visit {
        link: LinkedProject,
        operation: Box<ProjectVisit>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LinkedProjectReply {
    Links {
        links: Vec<LinkedProject>,
        pairs: Vec<FleetPair>,
    },
    Inspected {
        offer: ProjectOffer,
        suggestions: Vec<String>,
    },
    Linked {
        link: LinkedProject,
    },
    Unlinked {
        link: LinkedProject,
    },
    Visited {
        link: LinkedProject,
        response: Box<ProjectReport>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LinkedGoalTask {
    Targets {
        link: Box<LinkedProject>,
        address: SocketAddr,
    },
    Assign {
        thread: String,
        turn: u64,
        key: String,
        assignment: Box<FleetAssignment>,
    },
    Status {
        thread: String,
        task: String,
        address: SocketAddr,
    },
    Sync {
        thread: String,
        task: String,
        address: SocketAddr,
    },
}

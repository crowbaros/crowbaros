use super::words::{GoalActor, GoalChangeKind, GoalState};
use serde::{Deserialize, Serialize};

/// Version of the project goal operations on the two client sockets.
pub const GOAL_VERSION: u8 = 1;
/// Maximum UTF-8 bytes of wording or either condition.
pub const MAX_GOAL_BYTES: usize = 4096;

/// Read current goals in creation order, or one goal's revisions in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectGoals {
    pub version: u8,
    pub project: String,
    pub thread: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalSource {
    pub turn: u64,
    pub message: String,
    pub shortened: bool,
}

/// A goal as the person left it at one revision, including its original source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalRevision {
    pub goal: String,
    pub turn: u64,
    pub source: String,
    pub revision: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_when: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_when: Option<String>,
    pub state: GoalState,
    pub actor: GoalActor,
    pub change: GoalChangeKind,
    pub changed: i64,
}

impl GoalState {
    pub fn label(&self) -> &str {
        match self {
            Self::Open => "Open",
            Self::Finished => "Finished",
            Self::Stopped => "Stopped",
            Self::AwaitingReview => "Awaiting review",
            Self::Other(_) => "Unknown state",
        }
    }
}

impl GoalActor {
    pub fn label(&self) -> &str {
        match self {
            Self::Drawer => "You in the drawer",
            Self::Terminal => "You in the terminal",
            Self::Other(_) => "Unknown author",
        }
    }
}

impl GoalChangeKind {
    pub fn label(&self) -> &str {
        match self {
            Self::Add => "Added",
            Self::Edit => "Edited",
            Self::Finish => "Finished",
            Self::Reopen => "Reopened",
            Self::Other(_) => "Changed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalPage {
    pub version: u8,
    pub project: String,
    pub thread: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<GoalSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<GoalSource>,
    pub idle: bool,
    pub goals: Vec<GoalRevision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

/// One deliberate change. An omitted condition on edit stays as it was.
/// An empty string clears it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum GoalChange {
    Add {
        turn: u64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done_when: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_when: Option<String>,
    },
    Edit {
        goal: String,
        expected_revision: u64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done_when: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_when: Option<String>,
    },
    Finish {
        goal: String,
        expected_revision: u64,
    },
    Reopen {
        goal: String,
        expected_revision: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeGoal {
    pub version: u8,
    pub project: String,
    pub thread: String,
    pub key: String,
    pub change: GoalChange,
}

/// A receipt always names the revision the request committed, including on replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalChanged {
    pub version: u8,
    pub project: String,
    pub thread: String,
    pub key: String,
    pub goal: GoalRevision,
    pub replayed: bool,
}

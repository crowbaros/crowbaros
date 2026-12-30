mod capacity;
mod continuations;
mod links;
mod paired;
pub use paired::*;
mod status;
pub use capacity::*;
pub use links::*;
pub use status::*;

use super::delegate::DelegateAccess;
use super::harness::full_mode_name;
use super::serde_helpers::{is_false, is_zero};
use super::thread::TaskChild;
use super::words::{GoalActor, GoalChangeKind, GoalState, TaskState};
pub use continuations::GoalContinuation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Version of the project goal operations on the two client sockets.
pub const GOAL_VERSION: u8 = 1;
/// Maximum UTF-8 bytes of wording or either condition.
pub const MAX_GOAL_BYTES: usize = 4096;

/// The one goal the person chose for a message in its project conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalWork {
    pub goal: String,
    pub expected_revision: u64,
}

/// Work still under this goal's control when the person read it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_turn: Option<u64>,
    pub queued: u64,
    pub groups: u64,
    pub working: u64,
    pub starting: u64,
    pub waits: u64,
    pub reports: u64,
    pub background: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub project_actions: u32,
}

impl GoalScope {
    pub fn describe(&self) -> String {
        let mut items = Vec::new();
        if let Some(turn) = self.turn {
            items.push(format!("Turn {turn}"));
        }
        if let Some(turn) = self.waiting_turn {
            items.push(format!("Turn {turn} waiting"));
        }
        for (count, one, many) in [
            (self.queued, "queued message", "queued messages"),
            (self.groups, "task group", "task groups"),
            (self.working, "attached task", "attached tasks"),
            (self.starting, "waiting to start", "waiting to start"),
            (self.waits, "wait", "waits"),
            (self.background, "background job", "background jobs"),
            (u64::from(self.project_actions), "project action", "project actions"),
            (self.reports, "pending report", "pending reports"),
        ] {
            if count > 0 {
                items.push(format!("{count} {}", if count == 1 { one } else { many }));
            }
        }
        if items.is_empty() {
            "No work attached".into()
        } else {
            items.join(" · ")
        }
    }
}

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

/// A message or assignment, with the actual destination once known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalRoute {
    pub revision: u64,
    pub source_turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<TaskChild>,
    pub instance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<DelegateAccess>,
    pub state: TaskState,
    pub sent: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub uncertain: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub independent: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unavailable: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub review: bool,
}

impl GoalRoute {
    pub fn link(&self) -> Option<String> {
        if self.unavailable {
            return None;
        }
        let target = self.destination.as_ref()?;
        super::message_link(
            &target.thread,
            super::ForkPoint {
                turn: target.turn,
                message: super::ForkMessage::Message,
            },
        )
    }

    pub fn label(&self) -> String {
        let delivery = if self.state == TaskState::Refused {
            "Refused · Nothing queued"
        } else if self.sent {
            "Sent"
        } else if self.uncertain {
            "May have been sent"
        } else if self.state.is_active() {
            "Waiting to start"
        } else {
            "Not started"
        };
        let mut line = format!("{delivery} · {}", self.instance);
        if self.destination.is_some() || self.copy.is_some() {
            line.push_str(" · ");
            if let Some(copy) = &self.copy {
                line.push_str("Copy ");
                line.push_str(copy);
            } else {
                line.push_str("Project folder");
            }
            if let Some(limit) = self.limit {
                line.push_str(" · ");
                line.push_str(limit.label());
            } else if !self.mode.is_empty() {
                line.push_str(" · ");
                line.push_str(&full_mode_name(&self.mode));
            }
        }
        if self.independent {
            line.push_str(" · Independent");
        }
        if self.unavailable {
            line.push_str(" · Unavailable");
        }
        if self.review {
            line.push_str(" · Review before relying on this work");
        }
        line
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<GoalRoute>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub earlier_routes: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub continuations: Vec<GoalContinuation>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub earlier_continuations: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Box<GoalScope>>,
    /// Local threads with an unconfirmed paired Stop, only in a current listing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_stops: Vec<String>,
}

impl GoalRevision {
    pub fn has_activity(&self, status: Option<&GoalStatus>) -> bool {
        self.scope.is_some()
            || !self.routes.is_empty()
            || !self.continuations.is_empty()
            || status.is_some_and(|row| row.integration.is_some() || !row.tasks.is_empty())
    }

    /// Work an open goal controls in a current goal listing.
    pub fn stop_scope(&self) -> String {
        self.scope
            .as_deref()
            .map_or_else(|| "No work attached".into(), GoalScope::describe)
    }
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
            Self::Agent => "Agent",
            Self::Other(_) => "Unknown author",
        }
    }
}

impl GoalChangeKind {
    pub fn label(&self) -> &str {
        match self {
            Self::Add => "Added",
            Self::Edit => "Edited",
            Self::Correct => "Corrected",
            Self::Finish => "Finished",
            Self::Reopen => "Reopened",
            Self::Stop => "Stopped",
            Self::Resume => "Resumed",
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
    #[serde(default, skip_serializing_if = "is_false")]
    pub session_jobs: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unmatched_helpers: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<Box<ProjectQueue>>,
    pub goals: Vec<GoalRevision>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub status: BTreeMap<String, GoalStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

/// What a scoped Stop cannot reach while a native launch is unresolved.
pub fn unmatched_helper_notice(count: u32) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 helper has no confirmed goal. Stop thread includes it.".into()),
        _ => Some(format!(
            "{count} helpers have no confirmed goal. Stop thread includes them."
        )),
    }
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
    Correct {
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
    Stop {
        goal: String,
        expected_revision: u64,
    },
    Resume {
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
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unmatched_helpers: u32,
    /// Current paired Stops, separate from the original revision on replay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_stops: Vec<String>,
}

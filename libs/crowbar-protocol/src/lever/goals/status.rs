mod evidence;
pub use evidence::*;

use super::{GoalRevision, GoalState};
use crate::lever::{ActState, ChosenVersion, RequestLink, TaskChild, TaskState, TurnState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Display order for the current project. This never changes the goal's saved state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GoalAttention {
    Decision,
    Review,
    Underway,
    Waiting,
    Finished,
    Stopped,
    #[serde(other)]
    Unknown,
}

impl GoalAttention {
    pub fn label(self) -> &'static str {
        match self {
            Self::Decision => "Waiting for you",
            Self::Review => "Ready to review",
            Self::Underway => "Underway",
            Self::Waiting => "Waiting",
            Self::Finished => "Finished",
            Self::Stopped => "Stopped",
            Self::Unknown => "Status unavailable",
        }
    }
}

/// Facts for one current revision, read together with its Stop scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalStatus {
    pub kind: GoalAttention,
    pub next: String,
    #[serde(default)]
    pub requests: Vec<RequestLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<RequestLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction_turn: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desktop_asks: Vec<GoalDesktopAsk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<GoalResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<GoalChanges>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<GoalCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration: Option<GoalApplication>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<GoalWait>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<GoalEvidence>,
    #[serde(default, skip_serializing_if = "super::super::serde_helpers::is_false")]
    pub earlier_evidence: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<GoalTask>,
    #[serde(default, skip_serializing_if = "super::super::serde_helpers::is_false")]
    pub more_tasks: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub version_groups: Vec<GoalVersionGroup>,
    #[serde(default, skip_serializing_if = "super::super::serde_helpers::is_false")]
    pub more_version_groups: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalVersionGroup {
    pub group: String,
    pub thread: String,
    pub turn: u64,
}

/// The newest recovery point for this goal. Inspect the destination before relying on its checks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalApplication {
    pub point: String,
    pub revision: u64,
}

impl GoalStatus {
    pub fn single_version_group(&self) -> Option<&GoalVersionGroup> {
        match self.version_groups.as_slice() {
            [group] if !self.more_version_groups => Some(group),
            _ => None,
        }
    }

    pub const MORE_VERSION_GROUPS: &str =
        "Open an earlier assignment in the project conversation to compare its versions.";
    pub const MORE_TASKS: &str = "More tasks in the project conversation. Check earlier copies for other changes.";

    pub fn request_count(&self) -> usize {
        self.requests.len() + self.desktop_asks.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalDesktopAsk {
    pub thread: String,
    pub turn: u64,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalResult {
    pub thread: String,
    pub turn: u64,
    pub revision: u64,
    pub state: TurnState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "super::super::serde_helpers::is_false")]
    pub answered: bool,
}

impl GoalResult {
    pub fn has_answer(&self) -> bool {
        self.answered || self.excerpt.is_some()
    }

    pub fn summary(&self) -> &str {
        self.excerpt.as_deref().unwrap_or(match self.state {
            TurnState::Done if self.answered => "Answer saved",
            TurnState::Stopped => "Turn stopped",
            TurnState::Failed => "Turn failed",
            TurnState::Interrupted => "Turn interrupted",
            _ => "No answer saved",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalVersion {
    pub assigned_revision: u64,
    pub decision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ChosenVersion>,
}

impl GoalVersion {
    pub fn label(&self, goal: &GoalRevision) -> String {
        let Some(choice) = &self.chosen else {
            return format!("Alternative · assigned at revision {}", self.assigned_revision);
        };
        let Some(saved) = choice.goal_revision else {
            return format!("Recorded choice · turn {} · goal revision unavailable", choice.turn);
        };
        let status = if goal.state != GoalState::Open {
            "Recorded choice"
        } else if saved == goal.revision {
            "Saved choice"
        } else {
            "Earlier choice · review again"
        };
        format!("{status} · turn {} · goal revision {saved}", choice.turn)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalTask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<Box<super::PairedGoalTask>>,
    pub id: String,
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Box<GoalVersion>>,
    pub thread: String,
    pub turn: u64,
    pub state: TaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<TaskChild>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalChanges {
    pub thread: String,
    pub turn: u64,
    pub files: u32,
    pub incomplete: bool,
}

impl GoalChanges {
    pub fn label(&self) -> String {
        let noun = if self.files == 1 { "file" } else { "files" };
        let detail = if self.incomplete { " · Partial comparison" } else { "" };
        format!("{} {noun} changed{detail}", self.files)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalCheck {
    pub thread: String,
    pub turn: u64,
    pub id: String,
    pub state: ActState,
}

impl GoalCheck {
    pub fn label(&self) -> &'static str {
        match self.state {
            ActState::Done => "Test command finished",
            ActState::Failed => "Test command failed",
            ActState::Stopped => "Test command stopped",
            ActState::Pending => "Test command pending",
            ActState::Working | ActState::Background => "Test command running",
            ActState::Other(_) => "Test command status unavailable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalWait {
    pub thread: String,
    pub turn: u64,
    pub id: String,
    pub what: String,
    pub held: bool,
}

/// Sort the complete listing stably. History and earlier clients keep their original order.
pub fn order_goals(goals: &mut [GoalRevision], status: &BTreeMap<String, GoalStatus>) {
    goals.sort_by_key(|goal| status.get(&goal.goal).map_or(GoalAttention::Unknown, |row| row.kind));
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    proptest! {
        #[test]
        fn goal_order_keeps_every_row_and_breaks_ties_in_creation_order(kinds in prop::collection::vec(0usize..8, 0..128)) {
            let names = ["decision", "review", "underway", "waiting", "finished", "stopped", "unrecognized"];
            let mut status = BTreeMap::new();
            let mut goals = Vec::new();
            for (index, &kind) in kinds.iter().enumerate() {
                let id = format!("g-{index}");
                if let Some(name) = names.get(kind) {
                    let facts = serde_json::from_value(json!({"kind":name,"next":"Read"})).unwrap();
                    status.insert(id.clone(), facts);
                }
                let row = json!({"goal":id, "turn":1, "source":"Read the map", "revision":1, "text":"Read",
                    "actor":"drawer", "change":"add", "state":"open", "changed":1});
                goals.push(serde_json::from_value::<GoalRevision>(row).unwrap());
            }
            let mut expected = Vec::new();
            for priority in 0..names.len() {
                for (goal, kind) in goals.iter().zip(&kinds) {
                    if (*kind).min(names.len() - 1) == priority {
                        expected.push(goal.clone());
                    }
                }
            }
            order_goals(&mut goals, &status);
            prop_assert_eq!(&goals, &expected);
            order_goals(&mut goals, &status);
            prop_assert_eq!(goals, expected);
        }
    }
}

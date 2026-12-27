use super::copies::{Alternative, ThreadCopy};
use super::thread::{TaskChanges, TaskChild};
use super::words::{TaskState, TurnState};
use serde::{Deserialize, Serialize};

/// Omit both review and selected to inspect. Give both to replace the selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionsRequest {
    pub thread: String,
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionReview {
    pub thread: String,
    pub group: String,
    pub review: String,
    pub versions: Vec<ProjectVersion>,
}

/// The original assignment and the latest work done in its copy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectVersion {
    pub task: String,
    pub name: String,
    pub copy: ThreadCopy,
    pub alternative: Alternative,
    pub assigned: TaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<TaskChild>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Box<TaskChanges>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<VersionTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionTurn {
    pub turn: u64,
    pub outcome: TurnState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    pub reported: Vec<String>,
    pub unattributed: Vec<String>,
    pub comparison: String,
    pub omitted: usize,
}

impl ProjectVersion {
    pub fn can_choose(&self) -> bool {
        self.blocked.is_none()
            && !self.copy.copy_removed
            && self.revision.is_some()
            && self.latest.as_ref().is_some_and(|turn| turn.outcome == TurnState::Done)
    }

    pub fn chosen_and_current(&self) -> bool {
        self.can_choose()
            && self.alternative.chosen.as_ref().is_some_and(|choice| {
                self.revision.as_ref() == Some(&choice.revision)
                    && self
                        .latest
                        .as_ref()
                        .is_some_and(|turn| turn.turn == choice.turn && turn.outcome == choice.outcome)
            })
    }
}

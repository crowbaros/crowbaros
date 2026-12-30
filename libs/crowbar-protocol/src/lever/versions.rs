use super::copies::{Alternative, ThreadCopy};
use super::delegate::MAX_ACTIVE_DELEGATES;
use super::thread::{TaskChanges, TaskChild};
use super::words::{TaskState, TurnState};
use super::{ChosenVersion, GoalState, IntegrationGoal};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<IntegrationGoal>>,
    pub review: String,
    pub versions: Vec<ProjectVersion>,
}

impl VersionReview {
    pub fn can_choose(&self) -> bool {
        self.goal.as_ref().is_none_or(|goal| goal.state == GoalState::Open)
    }

    pub fn current(&self, row: &ProjectVersion) -> bool {
        self.can_choose()
            && row.chosen_and_current()
            && row.alternative.chosen.as_ref().and_then(|choice| choice.goal_revision)
                == self.goal.as_ref().map(|goal| goal.current_revision)
    }

    pub fn chosen_copies(&self) -> Option<Vec<String>> {
        let mut copies = Vec::new();
        for row in &self.versions {
            if row.alternative.chosen.is_some() {
                if !self.current(row) {
                    return None;
                }
                copies.push(row.copy.copy_id.clone());
            }
        }
        (!copies.is_empty()).then_some(copies)
    }

    pub fn answers(&self, request: &VersionsRequest) -> bool {
        if self.thread != request.thread
            || self.group != request.group
            || self.review.is_empty()
            || self.goal.as_ref().is_some_and(|goal| {
                goal.goal.is_empty()
                    || goal.thread.is_empty()
                    || goal.revision == 0
                    || goal.current_revision < goal.revision
            })
            || !(2..=MAX_ACTIVE_DELEGATES).contains(&self.versions.len())
        {
            return false;
        }
        let first = &self.versions[0].alternative;
        for (i, row) in self.versions.iter().enumerate() {
            let version = &row.alternative;
            if row.task.is_empty()
                || version.basis != first.basis
                || version.decision != first.decision
                || version.project != first.project
                || version.source_identity != first.source_identity
                || self.versions[..i].iter().any(|other| {
                    other.task == row.task
                        || other.copy.copy_id == row.copy.copy_id
                        || other.alternative.working_identity == version.working_identity
                })
            {
                return false;
            }
        }
        match (&request.review, &request.selected) {
            (None, None) => true,
            (Some(previous), Some(tasks)) => {
                self.can_choose()
                    && self.review != *previous
                    && first.decision > 0
                    && tasks.len()
                        == self
                            .versions
                            .iter()
                            .filter(|row| row.alternative.chosen.is_some())
                            .count()
                    && self.versions.iter().all(|row| {
                        if tasks.contains(&row.task) {
                            self.current(row)
                        } else {
                            row.alternative.chosen.is_none()
                        }
                    })
            }
            _ => false,
        }
    }

    pub fn updates_choice(&self, previous: &Self) -> bool {
        self.thread == previous.thread
            && self.group == previous.group
            && self.goal == previous.goal
            && self.versions.len() == previous.versions.len()
            && self.versions.iter().zip(&previous.versions).all(|(row, before)| {
                let mut expected = before.clone();
                let Some(next) = before.alternative.decision.checked_add(1) else {
                    return false;
                };
                expected.alternative.decision = next;
                expected.alternative.chosen.clone_from(&row.alternative.chosen);
                row == &expected
            })
    }
}

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalVersion {
    pub assigned_revision: u64,
    pub decision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<ChosenVersion>,
}

impl GoalVersion {
    pub fn label(&self, current_revision: u64) -> String {
        let Some(choice) = &self.chosen else {
            return format!("Alternative · assigned at revision {}", self.assigned_revision);
        };
        let saved = choice.goal_revision.unwrap_or(self.assigned_revision);
        let status = if choice.goal_revision == Some(current_revision) {
            "Saved choice"
        } else {
            "Earlier choice · review again"
        };
        format!("{status} · turn {} · goal revision {saved}", choice.turn)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedVersion {
    pub group: String,
    pub task: String,
    pub basis: String,
    pub decision: u64,
    pub chosen: ChosenVersion,
}

impl SelectedVersion {
    pub fn label(&self) -> String {
        format!(
            "Choice {} · turn {} · {} · {}",
            self.decision, self.chosen.turn, self.group, self.task
        )
    }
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
    pub error: Option<String>,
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
    pub fn same_turn(&self) -> bool {
        self.child
            .as_ref()
            .zip(self.latest.as_ref())
            .is_some_and(|(child, latest)| child.turn == latest.turn)
    }

    pub fn earlier_changes(&self) -> Option<&TaskChanges> {
        self.changes.as_deref().filter(|_| !self.same_turn())
    }

    pub fn latest_files(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let alone = self.same_turn() && self.changes.as_ref().is_some_and(|changes| changes.alone);
        let observed = if alone {
            "Changed"
        } else {
            "Changed by an unknown author"
        };
        self.latest.iter().flat_map(move |turn| {
            turn.reported
                .iter()
                .map(|s| ("Reported", s.as_str()))
                .chain(turn.unattributed.iter().map(move |s| (observed, s.as_str())))
        })
    }

    pub fn successful(&self) -> bool {
        self.child
            .as_ref()
            .zip(self.latest.as_ref())
            .is_some_and(|(child, latest)| {
                latest.outcome == TurnState::Done
                    && match self.assigned {
                        TaskState::Done => latest.turn >= child.turn,
                        TaskState::Failed | TaskState::Stopped | TaskState::Interrupted => latest.turn > child.turn,
                        _ => false,
                    }
            })
    }

    pub fn can_choose(&self) -> bool {
        self.blocked.is_none()
            && !self.copy.copy_removed
            && self.revision.as_ref().is_some_and(|revision| !revision.is_empty())
            && self.successful()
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

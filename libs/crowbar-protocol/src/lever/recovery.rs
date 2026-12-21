use super::{RecoveryState, TaskKind, TaskState, TaskSummary};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverTasks {
    pub thread: String,
    pub group: String,
    pub revision: u64,
    pub action: RecoveryAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RecoveryAction {
    Resume { task: String },
    ResumeRemaining {},
    SendAgain { task: String },
    ReturnResults {},
}

impl RecoveryAction {
    pub fn task(&self) -> Option<&str> {
        match self {
            Self::Resume { task } | Self::SendAgain { task } => Some(task),
            Self::ResumeRemaining {} | Self::ReturnResults {} => None,
        }
    }

    pub fn request(&self, thread: &str, tasks: &[TaskSummary]) -> Option<RecoverTasks> {
        let first = tasks.first()?;
        let revision = first.recovery?.revision;
        if revision == 0
            || tasks.iter().any(|t| {
                t.group != first.group
                    || t.turn != first.turn
                    || t.kind != first.kind
                    || matches!(t.kind, TaskKind::Other(_))
                    || matches!(t.state, TaskState::Other(_))
                    || !t.recovery.is_some_and(|r| r.revision == revision && r.state.held())
            })
        {
            return None;
        }
        let allowed = match self {
            Self::ReturnResults {} => tasks.iter().all(|t| t.ended.is_some() && !t.state.is_active()),
            _ => tasks.iter().any(|t| self.selects(t)),
        };
        allowed.then(|| RecoverTasks {
            thread: thread.into(),
            group: first.group.clone(),
            revision,
            action: self.clone(),
        })
    }

    pub fn selects(&self, task: &TaskSummary) -> bool {
        if task.state != TaskState::Interrupted || task.ended.is_none() || task.independent || task.child.is_none() {
            return false;
        }
        match (self, task.recovery.map(|r| r.state)) {
            (Self::ResumeRemaining {}, Some(RecoveryState::Unsent)) => true,
            (Self::Resume { task: id }, Some(RecoveryState::Unsent))
            | (Self::SendAgain { task: id }, Some(RecoveryState::Uncertain)) => id == &task.id,
            _ => false,
        }
    }
}

pub const REPEAT_WARNING: &str = "The Model may already have received this assignment. Check the child’s work first. Sending it again could repeat an action or charge.";

use super::{GoalHold, RecoveryState, TaskState, TaskSummary};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverTasks {
    pub thread: String,
    pub group: String,
    pub revision: u64,
    pub action: RecoveryAction,
}

impl RecoverTasks {
    pub fn invalidated_by(&self, thread: &str, task: &TaskSummary) -> bool {
        self.thread == thread
            && self.group == task.group
            && (task.group_stopped
                || task.group_paused()
                || task.recovery.is_none_or(|r| {
                    r.revision > self.revision
                        || r.revision == self.revision
                            && (self.action.task() == Some(&task.id) && !self.action.selects(task)
                                || matches!(self.action, RecoveryAction::ReturnResults {}) && r.return_hold.is_some())
                }))
    }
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
    pub fn for_task(task: &TaskSummary) -> Option<Self> {
        let action = match task.recovery?.state {
            RecoveryState::Unsent => Self::Resume { task: task.id.clone() },
            RecoveryState::Uncertain => Self::SendAgain { task: task.id.clone() },
            _ => return None,
        };
        action.selects(task).then_some(action)
    }

    pub fn task(&self) -> Option<&str> {
        match self {
            Self::Resume { task } | Self::SendAgain { task } => Some(task),
            Self::ResumeRemaining {} | Self::ReturnResults {} => None,
        }
    }

    pub fn request(&self, thread: &str, tasks: &[TaskSummary]) -> Option<RecoverTasks> {
        self.checked_request(thread, tasks, false)
    }

    pub fn return_rechecking_folder(thread: &str, tasks: &[TaskSummary]) -> Option<RecoverTasks> {
        Self::ReturnResults {}.checked_request(thread, tasks, true)
    }

    fn checked_request(&self, thread: &str, tasks: &[TaskSummary], recheck_folder: bool) -> Option<RecoverTasks> {
        let first = tasks.first()?;
        let revision = first.recovery?.revision;
        if revision == 0
            || !tasks.iter().any(|t| t.recovery.is_some_and(|r| r.state.held()))
            || tasks.iter().any(|t| {
                t.group_stopped
                    || t.group_paused()
                    || t.group != first.group
                    || t.turn != first.turn
                    || matches!(t.state, TaskState::Other(_))
                    || t.recovery.is_none_or(|r| r.revision != revision)
            })
        {
            return None;
        }
        let allowed = match self {
            Self::ReturnResults {} => tasks.iter().all(|t| {
                let hold = t.recovery.and_then(|r| r.return_hold);
                (hold.is_none() || recheck_folder && matches!(hold, Some(GoalHold::Folder | GoalHold::Access)))
                    && (t.waits_to_start() || t.ended.is_some() && !t.state.is_active())
            }),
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
        if task.group_stopped
            || task.group_paused()
            || task.return_pending
            || task.state != TaskState::Interrupted
            || task.ended.is_none()
            || task.independent
            || task.child.is_none()
            || task.system_copy.as_ref().is_some_and(|copy| {
                matches!(self, Self::SendAgain { .. })
                    || task.child.as_ref().is_none_or(|child| !copy.can_prepare(&child.thread))
            })
        {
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

#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::lever::{DelegateAccess, TaskChild, TaskRecovery, TaskReport};

    /// A batch can select only an unsent interruption. Uncertain work requires
    /// Send again for that task. Stopped groups, pending returns, independent,
    /// missing and unfinished children are ineligible. Covers all task and
    /// recovery states, absent recovery, every flag and matching or different
    /// single-byte IDs. Other metadata is fixed. No assumptions or stubs.
    #[kani::proof]
    fn each_recovery_choice_only_selects_its_own_interrupted_work() {
        let state = match kani::any::<u8>() {
            0 => TaskState::Starting,
            1 => TaskState::Working,
            2 => TaskState::Done,
            3 => TaskState::Failed,
            4 => TaskState::Stopped,
            5 => TaskState::Interrupted,
            6 => TaskState::Refused,
            _ => TaskState::Other(String::new()),
        };
        let recovery = match kani::any::<u8>() {
            0 => Some(RecoveryState::Unsent),
            1 => Some(RecoveryState::Uncertain),
            2 => Some(RecoveryState::Held),
            3 => Some(RecoveryState::Resumed),
            4 => Some(RecoveryState::Returning),
            5 => Some(RecoveryState::Claimed { turn: 3 }),
            6 => Some(RecoveryState::ReturnInterrupted { turn: 3 }),
            7 => Some(RecoveryState::Suppressed),
            8 => Some(RecoveryState::Read { turn: 3 }),
            _ => None,
        };
        let attached: bool = kani::any();
        let ended: bool = kani::any();
        let independent: bool = kani::any();
        let same: bool = kani::any();
        let group_stopped: bool = kani::any();
        let paused: bool = kani::any();
        let return_pending: bool = kani::any();
        let eligible = attached
            && ended
            && !independent
            && !group_stopped
            && !paused
            && !return_pending
            && matches!(state, TaskState::Interrupted);
        let task = TaskSummary {
            role: None,
            system_copy: None,
            fleet: None,
            access: DelegateAccess::Commands,
            mode: String::new(),
            why: None,
            copy: None,
            changes: None,
            discussion: None,
            group_stopped,
            group_work_pending: false,
            stopping: false,
            pause: paused.then_some(crate::lever::TaskPause {
                revision: 1,
                state: crate::lever::PauseState::Paused,
                inherited: false,
            }),
            return_pending,
            report: TaskReport::Group,
            recovery: recovery.map(|state| TaskRecovery {
                return_hold: None,
                revision: 1,
                state,
            }),
            retry: None,
            waiting: false,
            delegates: None,
            independent,
            id: "a".into(),
            group: String::new(),
            group_purpose: None,
            purpose: None,
            turn: 1,
            position: 0,
            state,
            instance: String::new(),
            model: String::new(),
            effort: None,
            child: attached.then(|| TaskChild {
                thread: String::new(),
                turn: 1,
            }),
            started: 1,
            ended: ended.then_some(2),
            error: None,
            activity: None,
            progress_turn: None,
            prompt_may_have_been_sent: None,
            excerpt: None,
            at: None,
            seq: None,
            overlaps: Vec::new(),
            after: Vec::new(),
            project_limit: None,
            needs: None,
        };
        let id = if same { "a" } else { "b" };
        let unsent = eligible && matches!(recovery, Some(RecoveryState::Unsent));
        let uncertain = eligible && matches!(recovery, Some(RecoveryState::Uncertain));
        assert!(RecoveryAction::ResumeRemaining {}.selects(&task) == unsent);
        assert!(RecoveryAction::Resume { task: id.into() }.selects(&task) == (same && unsent));
        assert!(RecoveryAction::SendAgain { task: id.into() }.selects(&task) == (same && uncertain));
        assert!(!RecoveryAction::ReturnResults {}.selects(&task));
    }
}

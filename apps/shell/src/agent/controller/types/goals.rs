use super::PasteFailure;
use crowbar_protocol::lever::{GoalRevision, GoalWork};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StagedGoal {
    pub(crate) project: String,
    pub(crate) work: GoalWork,
    pub(crate) title: String,
}

pub(crate) type GoalPasteErrors = [Option<PasteFailure>; 3];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GoalWords {
    pub(crate) text: String,
    pub(crate) done_when: String,
    pub(crate) stop_when: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoalTarget {
    pub(crate) id: String,
    pub(crate) revision: u64,
}

impl GoalTarget {
    pub(crate) fn matches(&self, row: &GoalRevision) -> bool {
        self.id == row.goal && self.revision == row.revision
    }
}

impl From<&GoalRevision> for GoalTarget {
    fn from(goal: &GoalRevision) -> Self {
        Self {
            id: goal.goal.clone(),
            revision: goal.revision,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoalAction {
    Open,
    View(String),
    Record { thread: String, turn: u64 },
    Add(u64),
    Select(GoalTarget),
    Step { up: bool },
    Edit(GoalTarget),
    Correct(GoalTarget),
    Message(GoalTarget),
    History(GoalTarget),
    Typed(GoalWords, GoalPasteErrors),
    Save(GoalWords),
    Resume,
    Cancel,
    Finish(GoalTarget),
    Reopen(GoalTarget),
    Stop(GoalTarget),
    ResumeWork(GoalTarget),
    Back,
    Reload,
    Retry,
}

impl GoalAction {
    pub(crate) fn opens(&self) -> bool {
        matches!(self, Self::Open | Self::View(_) | Self::Record { .. })
    }

    pub(crate) fn control(&self) -> String {
        match self {
            Self::Open => "project-goals".into(),
            Self::View(_) => "staged-goal".into(),
            Self::Record { turn, .. } => format!("record-goal:{turn}"),
            Self::Add(_) => "goal-add".into(),
            Self::Select(target) => format!("goal:{}:{}", target.id, target.revision),
            Self::Edit(_) => "goal-edit".into(),
            Self::Correct(_) => "goal-correct".into(),
            Self::Message(_) => "goal-message".into(),
            Self::History(_) => "goal-history".into(),
            Self::Typed(..) => "goal-fields".into(),
            Self::Save(_) => "goal-save".into(),
            Self::Resume => "goal-resume".into(),
            Self::Cancel => "goal-cancel".into(),
            Self::Finish(_) => "goal-finish".into(),
            Self::Reopen(_) => "goal-reopen".into(),
            Self::Stop(_) => "goal-stop".into(),
            Self::ResumeWork(_) => "goal-resume-work".into(),
            Self::Back => "goal-back".into(),
            Self::Reload => "goal-reload".into(),
            Self::Retry => "goal-retry".into(),
            Self::Step { .. } => "goal-step".into(),
        }
    }
}

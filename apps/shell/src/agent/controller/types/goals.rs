use super::PasteFailure;
use crowbar_protocol::lever::{GoalDestination, GoalLink, GoalRevision, GoalWork};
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
pub(crate) struct GoalPlace {
    pub(crate) target: GoalTarget,
    pub(crate) history: bool,
    pub(crate) link: GoalLink,
    pub(crate) version_group: Option<String>,
    pub(crate) offset: i32,
    pub(crate) selection: Option<(u64, (usize, usize))>,
}

impl GoalPlace {
    pub(crate) fn control(&self) -> String {
        let GoalLink { thread, turn, target } = &self.link;
        match target {
            GoalDestination::Source => format!("goal-source:{}:{}", self.target.id, self.target.revision),
            GoalDestination::Instruction => format!("goal-request:{}:{}", self.target.id, self.target.revision),
            GoalDestination::Route { index, .. } => {
                format!("goal-route:{}:{}:{index}", self.target.id, self.target.revision)
            }
            GoalDestination::Continuation { id, .. } => {
                format!("goal-return:{}:{}:{id}:{turn}", self.target.id, self.target.revision)
            }
            GoalDestination::Work => format!("goal-work:{thread}:{turn}"),
            GoalDestination::Evidence { index } => format!("goal-evidence:{thread}:{turn}:{index}"),
            GoalDestination::Decision { id } => format!("goal-decision:{thread}:{turn}:{id}"),
            GoalDestination::Message => format!("goal-message:{thread}:{turn}"),
            GoalDestination::Result { .. } => format!("goal-result:{thread}:{turn}"),
            GoalDestination::Task { id } => format!("goal-task:{id}"),
            GoalDestination::DesktopAsk { id } => format!("goal-desktop-ask:{id}"),
            GoalDestination::Request { id, share } => {
                let kind = if *share { "share" } else { "request" };
                format!("goal-{kind}:{thread}:{turn}:{id}")
            }
            GoalDestination::Changes => format!("goal-changes:{thread}:{turn}"),
            GoalDestination::Check { id } => format!("goal-check:{id}"),
            GoalDestination::Wait { id } => format!("goal-wait:{id}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PairedGoalAction {
    SendTo(GoalTarget),
    Reconnect(GoalTarget, String),
    Machine(String),
    Address(String),
    Check,
    RetryContact,
    Choose(usize),
    Change,
    Brief(String, Option<PasteFailure>),
    Send,
}

impl PairedGoalAction {
    fn control(&self) -> String {
        match self {
            Self::SendTo(_) => "goal-machine".into(),
            Self::Reconnect(_, id) => format!("goal-reconnect:{id}"),
            Self::Machine(id) => format!("goal-machine:{id}"),
            Self::Address(_) => "goal-address".into(),
            Self::Check => "goal-check-machine".into(),
            Self::RetryContact => "goal-retry-contact".into(),
            Self::Change => "goal-change-harness".into(),
            Self::Choose(index) => format!("goal-harness:{index}"),
            Self::Brief(..) => "goal-brief".into(),
            Self::Send => "goal-send".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoalCopies {
    Project,
    Result(String),
    Versions { thread: String, group: String },
}

impl GoalCopies {
    pub(crate) fn versions(group: &crowbar_protocol::lever::GoalVersionGroup) -> Self {
        Self::Versions {
            thread: group.thread.clone(),
            group: group.group.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GoalAction {
    Paired(PairedGoalAction),
    Open,
    View(String),
    Record { thread: String, turn: u64 },
    Add(u64),
    Select(GoalTarget),
    Step { up: bool },
    Follow(Box<GoalPlace>),
    Edit(GoalTarget),
    Correct(GoalTarget),
    Message(GoalTarget),
    Copies(GoalTarget, GoalCopies),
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
            Self::Paired(action) => action.control(),
            Self::View(_) => "staged-goal".into(),
            Self::Record { turn, .. } => format!("record-goal:{turn}"),
            Self::Add(_) => "goal-add".into(),
            Self::Select(target) => format!("goal:{}:{}", target.id, target.revision),
            Self::Edit(_) => "goal-edit".into(),
            Self::Correct(_) => "goal-correct".into(),
            Self::Message(_) => "goal-message".into(),
            Self::Copies(_, GoalCopies::Project) => "goal-copies".into(),
            Self::Copies(_, GoalCopies::Result(_)) => "goal-review-result".into(),
            Self::Copies(_, GoalCopies::Versions { group, .. }) => format!("goal-versions:{group}"),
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
            Self::Follow(place) => place.control(),
        }
    }
}

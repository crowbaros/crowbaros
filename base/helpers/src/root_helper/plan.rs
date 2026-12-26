use super::acts::ResolvedAct;
use super::files::FilesAct;
use super::update::UpdatePlan;
use crowbar_ipc::root_helper::AskAct;

/// One validated act or ordered list of acts placed behind a single Fulcrum ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ResolvedPlan {
    Single(ResolvedAct),
    Batch(Vec<ResolvedAct>),
    /// Files changed from a system copy, or an undo of that. It is one act,
    /// asked for by itself.
    Files(FilesAct),
    Update(UpdatePlan),
}

impl ResolvedPlan {
    /// The act or acts as their ask shows them: one act's words, or a
    /// batch titled by its count with each act's words in order.
    pub(super) fn ask_act(&self) -> AskAct {
        match self {
            Self::Single(act) => act.ask(),
            Self::Batch(acts) => AskAct::batch(acts.len(), acts.iter().flat_map(ResolvedAct::sections).collect()),
            Self::Files(act) => act.words(),
            Self::Update(plan) => plan.words(),
        }
    }

    pub(super) fn changes_software(&self) -> bool {
        match self {
            Self::Single(act) => act.changes_software(),
            Self::Batch(acts) => acts.iter().any(ResolvedAct::changes_software),
            Self::Files(_) => false,
            Self::Update(_) => true,
        }
    }

    pub(super) fn audit_op(&self) -> String {
        match self {
            Self::Single(act) => act.audit_label().to_string(),
            Self::Batch(acts) => format!("batch:{}", acts.len()),
            Self::Files(act) => act.audit_label().to_string(),
            Self::Update(_) => "act:software.update-everything".to_string(),
        }
    }

    /// Whether the person's own program on the desktop makes this change with
    /// no ask: the machine's time zone alone, which only ever becomes another
    /// zone the system ships and is changed back the same way.
    pub(super) fn is_the_persons_to_make(&self) -> bool {
        matches!(self, Self::Single(ResolvedAct::TimeZone(_)))
    }
}

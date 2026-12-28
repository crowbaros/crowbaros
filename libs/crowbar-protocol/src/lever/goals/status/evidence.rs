use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GoalEvidenceKind {
    File,
    Note,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GoalEvidenceState {
    Unchanged,
    Stale,
    #[serde(other)]
    Unavailable,
}

/// A visible goal turn and the current state of an observation or note it used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalEvidence {
    pub kind: GoalEvidenceKind,
    pub state: GoalEvidenceState,
    pub thread: String,
    pub turn: u64,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_revision: Option<u64>,
}

impl GoalEvidence {
    pub fn label(&self) -> String {
        let origin = match self.kind {
            GoalEvidenceKind::File => self.path.as_ref().map_or_else(
                || "File observed by Lever".to_owned(),
                |path| format!("Lever observed {path}"),
            ),
            GoalEvidenceKind::Note => match (&self.note, self.note_revision) {
                (Some(id), Some(revision)) => format!("Agent read note {id} · Revision {revision}"),
                _ => "Agent read a project note".into(),
            },
            GoalEvidenceKind::Unknown => "Evidence".into(),
        };
        let state = match self.state {
            GoalEvidenceState::Unchanged => "Unchanged",
            GoalEvidenceState::Stale => "Stale",
            GoalEvidenceState::Unavailable => "Unavailable",
        };
        format!("{origin} · {state}")
    }
}

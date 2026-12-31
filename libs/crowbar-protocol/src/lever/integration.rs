mod goal;
pub use goal::*;

use super::{ChangeKind, ChosenVersion, CopyFolder, GoalWork, ProjectScript, ProjectScriptStatus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const INTEGRATION_LIMITS: &str = "Only the selected files change. Copies, commits and the Git index stay in place. Recovery can’t recall messages, published work or other effects of commands.";
pub const INTEGRATION_STALE: &str =
    "The files, copy or destination changed. Compare them again before applying anything.";

pub fn integration_effects(acts: u32) -> Option<String> {
    let tools = match acts {
        0 => return None,
        1 => "command or tool",
        _ => "commands or other tools",
    };
    Some(format!(
        "The source threads also used {acts} {tools}. Effects outside these files stay."
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationNotice {
    Run(String),
    Review(String),
}

impl IntegrationNotice {
    pub fn from_ids(run: Option<String>, review: Option<String>) -> Option<Self> {
        match (run, review) {
            (Some(id), None) if !id.is_empty() => Some(Self::Run(id)),
            (None, Some(id)) if !id.is_empty() => Some(Self::Review(id)),
            _ => None,
        }
    }

    pub fn ids(notice: Option<Self>) -> (Option<String>, Option<String>) {
        match notice {
            Some(Self::Run(id)) => (Some(id), None),
            Some(Self::Review(id)) => (None, Some(id)),
            None => (None, None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IntegrateCopies {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalWork>,
    pub action: IntegrationAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum IntegrationAction {
    Compare {
        copies: Vec<String>,
    },
    Preview {
        copies: Vec<String>,
        selected: Vec<String>,
    },
    Apply {
        copies: Vec<String>,
        selected: Vec<String>,
        preview: String,
    },
    History {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    Inspect {
        point: String,
    },
    Review {
        point: String,
    },
    Recover {
        point: String,
        preview: String,
    },
    Check {
        point: String,
        script: String,
        revision: String,
    },
}

impl IntegrationAction {
    pub fn copies(&self) -> &[String] {
        match self {
            Self::Compare { copies } | Self::Preview { copies, .. } | Self::Apply { copies, .. } => copies,
            _ => &[],
        }
    }

    pub fn changes_files(&self) -> bool {
        matches!(self, Self::Apply { .. } | Self::Recover { .. } | Self::Check { .. })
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
        let revision = &self.chosen.revision;
        format!(
            "Choice {} · turn {} · Version {} · {} · {}",
            self.decision,
            self.chosen.turn,
            revision.get(..12).unwrap_or(revision),
            self.group,
            self.task
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationSource {
    pub copy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<Box<SelectedVersion>>,
    pub folder: CopyFolder,
    pub thread: Option<String>,
    pub task: Option<String>,
    pub start: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
    pub revision: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyChange {
    pub id: String,
    pub copy: String,
    pub path: String,
    pub kind: ChangeKind,
    pub line: Option<u32>,
    pub detail: String,
    pub needs_person: Option<String>,
    pub blocked: Option<String>,
}

impl CopyChange {
    pub fn heading(&self) -> String {
        let action = match self.kind {
            ChangeKind::Added => "Add",
            ChangeKind::Modified => "Edit",
            ChangeKind::Deleted => "Delete",
        };
        let line = self.line.map_or_else(String::new, |line| format!(" · line {line}"));
        format!("{action} {}{line}", self.path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyComparison {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<IntegrationGoal>>,
    pub destination: CopyFolder,
    pub sources: Vec<IntegrationSource>,
    pub changes: Vec<CopyChange>,
    pub incomplete: bool,
    pub other_acts: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationFile {
    pub path: String,
    pub changes: Vec<String>,
    pub detail: String,
    pub conflict: Option<String>,
    pub unchanged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationPreview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<IntegrationGoal>>,
    pub destination: CopyFolder,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<IntegrationSource>,
    #[serde(default)]
    pub other_acts: u32,
    pub files: Vec<IntegrationFile>,
    pub digest: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IntegrationState {
    Applied,
    Interrupted,
    Recovered,
    Unchanged,
}

impl IntegrationState {
    pub fn resolved(self) -> bool {
        matches!(self, Self::Recovered | Self::Unchanged)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_revision: Option<u64>,
    pub run: String,
    pub name: String,
    pub script: String,
    pub revision: String,
    pub status: ProjectScriptStatus,
    pub exit_code: Option<i32>,
    pub at: i64,
    pub changed: bool,
    #[serde(default)]
    pub files: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Box<IntegrationGoal>>,
    pub point: String,
    pub project: String,
    pub destination: CopyFolder,
    pub destination_revision: String,
    pub at: i64,
    pub sources: Vec<IntegrationSource>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub other_applications: BTreeMap<String, IntegrationState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub other_application_tasks: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fully_selected_tasks: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "super::serde_helpers::is_false")]
    pub more_applications: bool,
    pub selected: Vec<CopyChange>,
    pub parent: Option<String>,
    pub state: IntegrationState,
    pub written: Vec<String>,
    pub left: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restored: Vec<String>,
    pub other_acts: u32,
    pub check: Option<IntegrationCheck>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_checks: Vec<IntegrationCheck>,
}

impl IntegrationReceipt {
    pub fn kept_notice(&self) -> Option<&'static str> {
        self.left
            .iter()
            .any(|path| path.rsplit('/').next().is_some_and(|name| name.starts_with(".crowbar-restore-")))
            .then_some("Lever kept the hidden .crowbar-restore- files for review. They may contain other edits. Check them before deleting them.")
    }

    pub fn outcome(&self) -> &'static str {
        match self.state {
            IntegrationState::Interrupted => "Interrupted · review recovery",
            IntegrationState::Recovered => "Recovered",
            IntegrationState::Unchanged if self.kept_notice().is_some() => "No changes applied · review kept files",
            IntegrationState::Unchanged => "No files changed",
            IntegrationState::Applied => match &self.check {
                None => "Applied · no project check",
                Some(check) if check.changed => "Applied · files changed during the check",
                Some(check) if check.files.is_none() && check.status == ProjectScriptStatus::Succeeded => {
                    "Applied · check passed with incomplete file coverage"
                }
                Some(check) => match check.status {
                    ProjectScriptStatus::Succeeded => "Applied · project check passed",
                    ProjectScriptStatus::Failed => "Applied · project check failed",
                    ProjectScriptStatus::Stopped => "Applied · project check stopped",
                    ProjectScriptStatus::TimedOut => "Applied · project check timed out",
                    ProjectScriptStatus::Running | ProjectScriptStatus::Starting => "Applied · check unfinished",
                },
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum IntegrationResult {
    Compared(CopyComparison),
    Preview(IntegrationPreview),
    Receipt(IntegrationReceipt),
    History {
        receipts: Vec<IntegrationReceipt>,
        before: Option<String>,
    },
    Inspection {
        receipt: IntegrationReceipt,
        current: bool,
        check_current: bool,
        verified: bool,
    },
    Review {
        receipt: IntegrationReceipt,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_id: Option<Box<str>>,
        recovery: IntegrationPreview,
        current: bool,
        #[serde(default)]
        check_current: bool,
        #[serde(default)]
        verified: bool,
        revision: String,
        checks: Vec<ProjectScript>,
    },
}

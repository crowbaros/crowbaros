use super::starts::ProjectStart;
use super::words::ProjectIcon;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ListProjects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
    pub pinned_only: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
}

/// The most actions one project can save.
pub const MAX_PROJECT_ACTIONS: usize = 16;
/// The most bytes the JSON of a project's actions can take in all.
pub const MAX_PROJECT_ACTIONS_BYTES: usize = 12 * 1024;
/// The most bytes an action's name can take.
pub const MAX_PROJECT_ACTION_NAME_BYTES: usize = 128;
/// The most bytes an action's command or folder can take.
pub const MAX_PROJECT_ACTION_COMMAND_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectScript {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default)]
    pub run_on_copy_create: bool,
}

impl ProjectScript {
    /// Whether one project can save all of `actions`, by their number and
    /// their size together.
    pub fn fit(actions: &[Self]) -> bool {
        actions.len() <= MAX_PROJECT_ACTIONS
            && serde_json::to_vec(actions).is_ok_and(|json| json.len() <= MAX_PROJECT_ACTIONS_BYTES)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSetupTrust {
    pub script_id: String,
    pub command: String,
    pub copy_path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateProject {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<ProjectStart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scripts: Option<Vec<ProjectScript>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_setup: Option<Vec<ProjectSetupTrust>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<ProjectIcon>,
}

impl UpdateProject {
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty() && name.len() <= 128 && name.trim() == name && !name.chars().any(Self::unsafe_character)
    }

    /// Whether a character can hide or reorder text shown to the person:
    /// a control character or a bidirectional mark, embedding or isolate.
    pub fn unsafe_character(ch: char) -> bool {
        ch.is_control()
            || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCopyLocation {
    pub id: String,
    pub path: String,
    pub folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectInfo {
    pub id: String,
    pub revision: String,
    pub name: String,
    pub path: String,
    pub folders: Vec<String>,
    pub pinned: bool,
    pub defaults: ProjectStart,
    pub default_workspace: String,
    pub scripts: Vec<ProjectScript>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_setup: Option<Vec<ProjectSetupTrust>>,
    pub thread_count: usize,
    pub exists_on_disk: bool,
    pub is_git_repo: bool,
    pub copies: Vec<ProjectCopyLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copies_before: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPage {
    pub projects: Vec<ProjectInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunProjectScript {
    pub project: String,
    pub script_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_path: Option<String>,
    #[serde(default)]
    pub setup: bool,
    /// A new ID the client chooses for this run. The run's events and its
    /// reply carry it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelProjectScript {
    pub run_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectScriptStatus {
    Starting,
    Running,
    Succeeded,
    Failed,
    Stopped,
    TimedOut,
}

impl ProjectScriptStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::Stopped => "Stopped",
            Self::TimedOut => "Timed out",
        }
    }

    pub fn finished(self) -> bool {
        !matches!(self, Self::Starting | Self::Running)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectScriptRun {
    pub run_id: String,
    /// The `request_id` of the request that started the run, when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub project: String,
    pub script_id: String,
    pub name: String,
    pub command: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub setup: bool,
    pub status: ProjectScriptStatus,
    pub elapsed_ms: u64,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    /// The bytes the command wrote to standard output that `stdout` leaves
    /// out between its start and its end.
    pub stdout_omitted_bytes: u64,
    /// As `stdout_omitted_bytes`, for standard error.
    pub stderr_omitted_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

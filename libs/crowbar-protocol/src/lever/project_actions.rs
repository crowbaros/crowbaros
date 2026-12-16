use super::starts::ProjectStart;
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSetupTrust {
    pub script_id: String,
    pub command: String,
    pub copy_path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

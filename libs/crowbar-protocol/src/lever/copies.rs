use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateProjectCopy {
    pub project: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default)]
    pub start: CopyStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyStart {
    #[default]
    Current,
    Revision(String),
    Branch(String),
    RemoteDefault,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChooseForkCopy {
    pub thread: String,
    pub project: String,
    pub copy: String,
    #[serde(default)]
    pub original: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCopies {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CancelProjectCopy {
    pub project: String,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCopy {
    pub id: String,
    pub project: String,
    pub key: String,
    pub source: CopyFolder,
    pub working: CopyFolder,
    pub start: CopyStart,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<CopyGit>,
    pub created_at: i64,
    pub files: u64,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requested_exclusions: Vec<String>,
    pub exclusions: Vec<CopyExclusions>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyFolder {
    pub path: String,
    pub identity: String,
}

impl CopyFolder {
    /// Whether this is the folder with `identity` at `path`.
    pub fn is(&self, path: &str, identity: &str) -> bool {
        self.path == path && super::same_folder(&self.identity, identity)
    }

    /// Whether both name one folder at the same path.
    pub fn same_folder(&self, other: &Self) -> bool {
        self.is(&other.path, &other.identity)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyGit {
    pub branch: String,
    pub source_branch: Option<String>,
    pub source_revision: Option<String>,
    pub base_revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyExclusions {
    pub reason: CopyExclusion,
    pub count: u64,
    pub examples: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CopyExclusion {
    Sensitive,
    Generated,
    Requested,
    GitMetadata,
    Ignored,
    Link,
    Special,
    Submodule,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCopyStatus {
    pub copy: ProjectCopy,
    pub source_available: bool,
    pub working_available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadCopy {
    pub copy_id: String,
    pub copy_path: String,
    pub copy_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_branch: Option<String>,
}

impl From<&ProjectCopy> for ThreadCopy {
    fn from(copy: &ProjectCopy) -> Self {
        Self {
            copy_id: copy.id.clone(),
            copy_path: copy.working.path.clone(),
            copy_source: copy.source.path.clone(),
            copy_branch: copy.git.as_ref().map(|git| git.branch.clone()),
        }
    }
}

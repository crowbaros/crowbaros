use super::DelegateAccess;
use crate::lever::LaunchWorkspace;
use crate::lever::serde_helpers::condition;
use serde::{Deserialize, Serialize};

/// The work one delegate is given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub instance: String,
    pub model: String,
    pub effort: String,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub brief: String,
    /// Less access than the parent, or `parent` when nothing less will do.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub access: Option<DelegateAccess>,
    /// The local task this assignment retries or replaces. Omit for new work.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub replaces_task: Option<String>,
    /// An earlier child of this parent that takes the work.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub continue_child: Option<String>,
    /// Text chosen to go with the brief.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The files or folders the delegate is expected to change, relative to
    /// the thread's folder. They grant and restrict nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub done_when: Option<String>,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub stop_when: Option<String>,
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    /// Assignments of this request that must succeed first, counted from 1 in
    /// the order given. Each is listed before this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
    /// Where the delegate works, or none to let Lever choose.
    #[serde(default, deserialize_with = "condition", skip_serializing_if = "Option::is_none")]
    pub workspace: Option<LaunchWorkspace>,
}

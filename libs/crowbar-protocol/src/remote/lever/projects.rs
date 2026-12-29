// SPDX-License-Identifier: MIT

use super::SortKey;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectDetails {
    pub icon: String,
    pub pinned: bool,
    /// Listed only for a session with the `projects` feature.
    pub archived: bool,
}

/// Where a new thread in a project works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    Folder {},
    /// A copy from `prepare_copy` or `project_copies`. The key is 32
    /// hexadecimal digits. The same message with the same key starts one thread.
    Copy {
        id: String,
        key: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CopyStart {
    /// The folder as it is, with work that is not committed.
    Current {},
    Branch {
        name: String,
    },
    /// The default branch of `origin` as it was last fetched.
    RemoteDefault {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branches {
    /// None when the folder is on a commit.
    pub current: Option<String>,
    /// Whether there is a commit to start from.
    pub committed: bool,
    pub names: Vec<String>,
    pub remote_default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCopy {
    pub id: String,
    pub branch: Option<String>,
    /// Why a thread cannot start in this copy.
    pub unavailable: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub name: String,
    pub command: String,
    /// The desktop offers to run it in each new copy of the project's folder.
    pub copy_setup: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Starting,
    Running,
    Succeeded,
    Failed,
    Stopped,
    TimedOut,
}

impl RunStatus {
    pub fn finished(self) -> bool {
        !matches!(self, Self::Starting | Self::Running)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub id: String,
    pub project: String,
    pub action: String,
    /// The copy it works in, or none for the project's own folder.
    pub copy: Option<String>,
    pub status: RunStatus,
    pub elapsed_ms: u32,
    pub exit_code: Option<i32>,
    pub diagnostic: Option<String>,
    /// The end of standard output, once the run has finished.
    pub stdout: String,
    /// The end of standard error, once the run has finished.
    pub stderr: String,
    /// The run printed more than `stdout` and `stderr` hold.
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub id: String,
    pub kind: String,
    pub text: String,
    /// A web address, a message link or a file. A file outside the project is
    /// named without its folder.
    pub source: Option<String>,
    pub source_unavailable: bool,
    pub from_agent: bool,
    pub updated: SortKey,
}

/// What archiving a project ends, by number, and some of it by title.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveScope {
    pub threads: u32,
    pub attached: u32,
    pub working: u32,
    pub requests: u32,
    pub queued: u32,
    pub waits: u32,
    pub schedules: u32,
    pub session_jobs: u32,
    pub actions: u32,
    pub reports: u32,
    /// Windows on the desktop that have to close first.
    pub windows: u32,
    pub working_titles: Vec<String>,
    pub attached_titles: Vec<String>,
}

// SPDX-License-Identifier: MIT

use super::{SortKey, TurnId};
use crate::remote::{Record, records};
use serde::{Deserialize, Deserializer, Serialize};

/// The group to page back from in a thread's tasks. It is not a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TaskPage(#[serde(with = "crate::remote::decimal")] pub u64);

/// The thread and turn that gave this thread its work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadParent {
    pub thread: String,
    pub turn: TurnId,
    pub task: String,
    /// The thread was promoted, so stopping the parent no longer stops it.
    pub independent: bool,
}

/// Something that will start a turn in its thread later.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wait {
    pub id: String,
    pub thread: String,
    pub on: String,
    pub what: String,
    pub note: Option<String>,
    pub repeat: bool,
    pub held: Option<String>,
    pub next: Option<SortKey>,
    /// Ending this wait ends every Claude Code job in its thread.
    pub ends_session_jobs: bool,
}

/// Work that a thread gave to a delegate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub group: String,
    pub turn: TurnId,
    pub position: u32,
    pub purpose: Option<String>,
    pub state: TaskState,
    /// Why the task has not started, or that Lever tries again after a failed start, in words.
    pub start_status: Option<String>,
    pub instance: String,
    pub model: String,
    pub effort: Option<String>,
    #[serde(deserialize_with = "crate::remote::optional_record")]
    pub child: Option<TaskChild>,
    #[serde(deserialize_with = "crate::remote::optional_record")]
    pub paired: Option<Paired>,
    /// The child, or a delegate under it, waits for the person.
    pub waiting: bool,
    pub independent: bool,
    pub activity: Option<String>,
    pub excerpt: Option<String>,
    pub error: Option<String>,
    pub started: SortKey,
    pub ended: Option<SortKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Starting,
    Working,
    Done,
    Failed,
    Stopped,
    Interrupted,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskChild {
    pub thread: String,
    pub turn: TurnId,
}

/// The paired machine at the other end of a task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paired {
    pub machine: String,
    /// What that machine last said of the task. None when it gave the work to this one.
    pub state: Option<String>,
}

/// How many delegates a thread can still have at work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Places {
    pub limit: u32,
    pub active: u32,
    pub available: u32,
}

/// A harness that a thread could give work to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegateTarget {
    pub instance: String,
    pub name: String,
    pub available: bool,
    pub reason: String,
    pub allows: Option<String>,
    #[serde(deserialize_with = "records")]
    pub models: Vec<TargetModel>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetModel {
    pub id: String,
    pub efforts: Vec<String>,
}

/// Whether what a delegate read has changed since its answers began.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub task: String,
    pub checked: Option<SortKey>,
    #[serde(deserialize_with = "crate::remote::object")]
    pub assigned: EvidenceTurn,
    /// The delegate's last answer, when it answered again after its assignment.
    #[serde(deserialize_with = "crate::remote::optional_record")]
    pub latest: Option<EvidenceTurn>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceTurn {
    pub turn: TurnId,
    pub folder_changed: Option<bool>,
    pub settings_changed: Option<bool>,
}

pub(super) fn optional_waits<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<Wait>>, D::Error> {
    let waits = Option::<Vec<Record<Wait>>>::deserialize(deserializer)?;
    Ok(waits.map(|waits| waits.into_iter().map(|wait| wait.0).collect()))
}

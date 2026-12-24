// SPDX-License-Identifier: MIT
//! The starts of an assignment whose first one failed before its prompt left
//! Lever.

use super::words::{RetryState, StartFailure, TaskState};
use serde::{Deserialize, Serialize};

/// Kept with a task once a start of it failed, also after a later one worked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRetry {
    /// The start under way, the next one while Lever waits, or the last one.
    pub attempt: u32,
    pub limit: u32,
    /// Why the newest failed start failed.
    pub reason: StartFailure,
    pub state: RetryState,
}

impl TaskRetry {
    /// Why a start failed, in one sentence for the person.
    pub fn reason(&self) -> &'static str {
        match self.reason {
            StartFailure::Exited => "The harness stopped before it was ready.",
            StartFailure::Resources => "The system had no room to start the harness.",
            StartFailure::Unreachable => "The harness could not reach its provider.",
            StartFailure::FolderCheck => "Lever could not check the folder in time.",
            StartFailure::Other(_) => "The harness could not start.",
        }
    }

    /// Why no start worked and what to do about it.
    pub fn advice(&self) -> String {
        let next = match self.reason {
            StartFailure::Exited => "Open the child thread to check what happened.",
            StartFailure::Resources => "Close other work, then give the task again.",
            StartFailure::Unreachable => "Check your connection.",
            StartFailure::FolderCheck => "Give the task again shortly.",
            StartFailure::Other(_) => "Open the child thread to check what happened.",
        };
        format!("{} {next}", self.reason())
    }

    /// Whether Lever waits to start the assignment again, while it is active.
    pub(super) fn waits(&self, task: &TaskState) -> bool {
        task.is_active() && self.state == RetryState::Waiting
    }

    /// What the person should know about the starts of an assignment that is
    /// at `task`.
    pub(super) fn status(&self, task: &TaskState) -> String {
        let Self { attempt, limit, .. } = self;
        if self.waits(task) {
            return format!("Trying again, attempt {attempt} of {limit}");
        }
        if task.is_active() {
            return format!("Attempt {attempt} of {limit}");
        }
        if *task == TaskState::Done {
            return format!("Finished on attempt {attempt}");
        }
        let tried = match attempt {
            0 | 1 => "Tried once.".to_owned(),
            2 => "Tried twice.".to_owned(),
            n => format!("Tried {n} times."),
        };
        match self.state {
            RetryState::Unsent => format!("{tried} No prompt was sent."),
            _ => tried,
        }
    }

    /// Whether `next` tells of an earlier start than `last`. A task without a
    /// failed start is on its first.
    pub(super) fn goes_back(last: Option<&Self>, next: Option<&Self>) -> bool {
        let progress = |retry: Option<&Self>| retry.map_or((1, true), |r| (r.attempt, r.state != RetryState::Waiting));
        last.is_some() && progress(next) < progress(last)
    }
}

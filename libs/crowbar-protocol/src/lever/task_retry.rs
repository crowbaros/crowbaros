// SPDX-License-Identifier: MIT
//! The starts of an assignment whose first one failed before its prompt left
//! Lever.

use super::{RetryState, StartFailure, TaskState, TaskSummary};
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

    fn progress(&self) -> (u32, bool) {
        (self.attempt, self.state != RetryState::Waiting)
    }
}

impl TaskSummary {
    /// Whether Lever waits to start this assignment again.
    pub fn waits_to_retry(&self) -> bool {
        self.state.is_active() && self.retry.as_ref().is_some_and(|r| r.state == RetryState::Waiting)
    }

    /// Why Lever waits to start this assignment again, and that its prompt is
    /// still in Lever. None once its group is stopped.
    pub fn retry_reason(&self) -> Option<String> {
        let waits = self.waits_to_retry() && !self.group_stopped;
        let retry = self.retry.as_ref().filter(|_| waits)?;
        Some(format!("{} No prompt was sent.", retry.reason()))
    }

    /// What the person should know about an assignment that did not start at
    /// once.
    pub fn retry_status(&self) -> Option<String> {
        let retry = self.retry.as_ref()?;
        let TaskRetry { attempt, limit, .. } = retry;
        Some(if self.waits_to_retry() {
            format!("Trying again, attempt {attempt} of {limit}")
        } else if self.state.is_active() {
            format!("Attempt {attempt} of {limit}")
        } else if self.state == TaskState::Done {
            format!("Finished on attempt {attempt}")
        } else {
            let tried = match attempt {
                0 | 1 => "Tried once.".to_owned(),
                2 => "Tried twice.".to_owned(),
                n => format!("Tried {n} times."),
            };
            match retry.state {
                RetryState::Unsent => format!("{tried} No prompt was sent."),
                _ => tried,
            }
        })
    }

    pub(super) fn starts_behind(&self, previous: &Self) -> bool {
        let progress = |task: &Self| task.retry.as_ref().map_or((1, true), TaskRetry::progress);
        previous.retry.is_some() && progress(self) < progress(previous)
    }
}

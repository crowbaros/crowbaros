// SPDX-License-Identifier: MIT
use super::AgentState;
use crate::agent::types::{Mark, WaitWire};

impl AgentState {
    pub(crate) fn working_threads(&self) -> &[String] {
        &self.working_threads
    }

    pub(crate) fn waiting_threads(&self) -> &[String] {
        &self.waiting_threads
    }

    pub(crate) fn waits(&self) -> &[WaitWire] {
        &self.waits
    }

    pub(crate) fn watching(&self) -> bool {
        self.watching
    }

    pub(crate) fn set_thread_mark_for_test(&mut self, mark: Mark) {
        self.thread_mark = mark;
    }
}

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

    pub(crate) fn lever_version(&self) -> Option<&str> {
        self.lever_version.as_deref()
    }

    pub(crate) fn thread_instance(&self) -> Option<&str> {
        self.thread_instance.as_deref()
    }

    pub(crate) fn pending_instance(&self) -> Option<&str> {
        self.pending_instance.as_deref()
    }

    pub(crate) fn set_connected_for_test(&mut self, connected: bool) {
        self.connected = connected;
    }

    pub(crate) fn set_harnesses_for_test(&mut self, harnesses: Vec<String>) {
        self.harnesses = harnesses;
    }

    pub(crate) fn set_thread_instance_for_test(&mut self, instance: Option<String>) {
        self.thread_instance = instance;
    }

    pub(crate) fn clear_instance_offers_for_test(&mut self) {
        self.instance_offers.clear();
    }

    pub(crate) fn set_instance_enabled_for_test(&mut self, index: usize, enabled: bool) {
        self.instances[index].config.enabled = enabled;
    }

    pub(crate) fn set_thread_mark_for_test(&mut self, mark: Mark) {
        self.thread_mark = mark;
    }
}

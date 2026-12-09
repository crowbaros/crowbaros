// SPDX-License-Identifier: MIT
use super::AgentState;
use crate::agent::types::{CommandInfo, EffortInfo, Mark, ModeInfo, ModelInfo, ThreadSummary, Turn, WaitWire};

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

    pub(crate) fn models_chosen(&self) -> bool {
        self.models_chosen
    }

    pub(crate) fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub(crate) fn mode(&self) -> Option<&str> {
        self.mode.as_deref()
    }

    pub(crate) fn effort(&self) -> Option<&str> {
        self.effort.as_deref()
    }

    pub(crate) fn pending_model(&self) -> Option<&str> {
        self.pending_model.as_deref()
    }

    pub(crate) fn pending_effort(&self) -> Option<&str> {
        self.pending_effort.as_deref()
    }

    pub(crate) fn offer_unsupported(&self) -> bool {
        self.offer_unsupported
    }

    pub(crate) fn efforts_is_empty(&self) -> bool {
        self.efforts.is_empty()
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

    pub(crate) fn set_free_hosted_models_for_test(&mut self, enabled: bool) {
        self.free_hosted_models = enabled;
    }

    pub(crate) fn set_models_chosen_for_test(&mut self, chosen: bool) {
        self.models_chosen = chosen;
    }

    pub(crate) fn set_no_harness_for_test(&mut self, no_harness: bool) {
        self.no_harness = no_harness;
    }

    pub(crate) fn set_model_for_test(&mut self, model: Option<String>) {
        self.model = model;
    }

    pub(crate) fn set_missing_model_for_test(&mut self, missing: Option<String>) {
        self.missing_model = missing;
    }

    pub(crate) fn set_mode_for_test(&mut self, mode: Option<String>) {
        self.mode = mode;
    }

    pub(crate) fn set_pending_mode_for_test(&mut self, mode: Option<String>) {
        self.pending_mode = mode;
    }

    pub(crate) fn set_default_mode_for_test(&mut self, mode: Option<String>) {
        self.default_mode = mode;
    }

    pub(crate) fn set_modes_for_test(&mut self, modes: Vec<ModeInfo>) {
        self.modes = modes;
    }

    pub(crate) fn push_mode_for_test(&mut self, mode: ModeInfo) {
        self.modes.push(mode);
    }

    pub(crate) fn set_modes_error_for_test(&mut self, error: Option<String>) {
        self.modes_error = error;
    }

    pub(crate) fn set_pending_effort_for_test(&mut self, effort: Option<String>) {
        self.pending_effort = effort;
    }

    pub(crate) fn set_last_model_for_test(&mut self, model: Option<String>) {
        self.last_model = model;
    }

    pub(crate) fn set_models_for_test(&mut self, models: Vec<ModelInfo>) {
        self.models = models;
    }

    pub(crate) fn push_model_for_test(&mut self, model: ModelInfo) {
        self.models.push(model);
    }

    pub(crate) fn set_default_model_for_test(&mut self, model: Option<String>) {
        self.default_model = model;
    }

    pub(crate) fn set_offer_known_for_test(&mut self, known: bool) {
        self.offer_known = known;
    }

    pub(crate) fn set_efforts_for_test(&mut self, model: String, efforts: Vec<EffortInfo>) {
        self.efforts.insert(model, efforts);
    }

    pub(crate) fn set_commands_for_test(&mut self, commands: Vec<CommandInfo>) {
        self.commands = commands;
    }

    pub(crate) fn set_thread_commands_for_test(&mut self, commands: Option<Vec<CommandInfo>>) {
        self.thread_commands = commands;
    }

    pub(crate) fn set_list_view_for_test(&mut self, list_view: bool) {
        self.list_view = list_view;
    }

    pub(crate) fn set_sending_for_test(&mut self, sending: bool) {
        self.sending = sending;
    }

    pub(crate) fn set_thread_for_test(&mut self, thread: Option<String>) {
        self.thread = thread;
    }

    pub(crate) fn set_active_turn_for_test(&mut self, turn: Option<u64>) {
        self.active_turn = turn;
    }

    pub(crate) fn push_thread_for_test(&mut self, summary: ThreadSummary) {
        self.threads.push(summary);
    }

    pub(crate) fn push_turn_for_test(&mut self, turn: Turn) {
        self.turns.push(turn);
    }
}

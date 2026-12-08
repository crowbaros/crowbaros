// SPDX-License-Identifier: MIT
use std::collections::HashSet;

use super::project::ProjectFormState;
use super::types::AgentEffect;
use crate::agent::slash::{Menu, MenuKind, Wants};
use crate::agent::state::AgentState;
use crate::agent::types::AgentCommand;

#[derive(Debug)]
pub(super) struct CatalogFetches {
    seen_catalog_epoch: u64,
    asked_offer: bool,
    asked_instances: bool,
    asked_instance_offers: HashSet<String>,
    /// The picker of Model, effort, and mode is up.
    picker_open: bool,
    asked_efforts: HashSet<String>,
    asked_commands: Option<Option<String>>,
    /// Lever was asked where the person's home is, on this connection.
    asked_home: bool,
}

impl CatalogFetches {
    pub(super) fn new(seen_catalog_epoch: u64) -> Self {
        Self {
            seen_catalog_epoch,
            asked_offer: false,
            asked_instances: false,
            asked_instance_offers: HashSet::new(),
            picker_open: false,
            asked_efforts: HashSet::new(),
            asked_commands: None,
            asked_home: false,
        }
    }

    pub(super) fn drawer_reset(&mut self, state: &AgentState) {
        self.seen_catalog_epoch = state.catalog_epoch;
        self.asked_offer = false;
        self.asked_instances = false;
        self.asked_instance_offers.clear();
        self.asked_efforts.clear();
        self.asked_commands = None;
        self.picker_open = false;
    }

    pub(super) fn picker_opened(&mut self) {
        self.picker_open = true;
    }

    pub(super) fn picker_closed(&mut self, state: &AgentState) {
        self.picker_open = false;
        if state.modes_error.is_some() || state.models.is_empty() || state.modes.is_empty() {
            self.asked_offer = false;
        }
        if state.instances.is_empty() {
            self.asked_instances = false;
        }
        self.asked_instance_offers
            .retain(|id| state.instance_offers.contains_key(id));
        self.asked_efforts.retain(|m| state.efforts.contains_key(m));
    }

    pub(super) fn picker_put_away(&mut self) {
        self.picker_open = false;
    }

    /// Asks Lever for what the open picker lists and does not have yet:
    /// what the harness offers, and the effort levels of the thread's
    /// Model. Each is asked for once.
    pub(super) fn ask_for_picker(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        if !(state.configured && state.connected && !state.no_harness) {
            return;
        }
        if !self.asked_instances && state.instances.is_empty() {
            self.asked_instances = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchInstances));
        }
        if !self.asked_offer && !state.offer_known {
            self.asked_offer = true;
            if state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    instance: state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }
        let active = state.active_instance().map(str::to_string);
        let extra_instances: Vec<String> = state
            .enabled_instances()
            .into_iter()
            .map(|i| i.config.id.clone())
            .filter(|id| {
                Some(id.as_str()) != active.as_deref()
                    && !state.instance_offers.contains_key(id)
                    && !self.asked_instance_offers.contains(id)
            })
            .collect();
        for inst_id in extra_instances {
            self.asked_instance_offers.insert(inst_id.clone());
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                instance: Some(inst_id),
                refresh: false,
            }));
        }
        if let Some(model) = state.shown_model()
            && !state.efforts.contains_key(&model)
            && self.asked_efforts.insert(model.clone())
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                instance: state.active_instance().map(str::to_string),
                model,
            }));
        }
    }

    pub(super) fn catalog_changed(&mut self, state: &AgentState) {
        if self.seen_catalog_epoch != state.catalog_epoch {
            self.seen_catalog_epoch = state.catalog_epoch;
            self.asked_offer = false;
            self.asked_instance_offers.clear();
            if state.instances.is_empty() {
                self.asked_instances = false;
            }
            self.asked_efforts.clear();
            self.asked_commands = None;
            self.asked_home = false;
        }
    }

    pub(super) fn ask_where_home_is(
        &mut self,
        state: &AgentState,
        project: &ProjectFormState,
        effects: &mut Vec<AgentEffect>,
    ) {
        // Fetch one `ListDirs` per connection so Lever reports `home` for `~` path formatting.
        if state.configured && state.connected && !self.asked_home && project.browse_home.is_none() {
            self.asked_home = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs { path: None }));
        }
    }

    pub(super) fn menu_closed(&mut self, closed: Option<MenuKind>, state: &AgentState) {
        if should_reset_offer_on_menu_close(closed, state) {
            self.asked_offer = false;
        }
        if closed == Some(MenuKind::Efforts) {
            self.asked_efforts.retain(|m| state.efforts.contains_key(m));
        }
        if closed == Some(MenuKind::Commands) && state.harness_commands().is_empty() {
            self.asked_commands = None;
        }
    }

    pub(super) fn prefetch_offer(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        // Prefetch models only when a harness is already running so human model names load without cold-starting it.
        if state.configured && !self.asked_offer && state.connected && state.harness_started && !state.offer_known {
            self.asked_offer = true;
            if state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    instance: state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }
    }

    pub(super) fn ask_for_open_picker(&mut self, state: &mut AgentState, effects: &mut Vec<AgentEffect>) {
        // Re-check picker fetches while open as offers and models arrive asynchronously.
        if self.picker_open {
            self.ask_for_picker(state, effects);
        }
    }

    pub(super) fn ask_for_menu(&mut self, state: &mut AgentState, menu: &Option<Menu>, effects: &mut Vec<AgentEffect>) {
        if let Some(menu) = menu
            && state.configured
        {
            match &menu.wants {
                Some(Wants::Offer) if !self.asked_offer => {
                    self.asked_offer = true;
                    if state.ask_offer() {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                            instance: state.active_instance().map(str::to_string),
                            refresh: false,
                        }));
                    }
                }
                Some(Wants::Efforts(model)) if self.asked_efforts.insert(model.clone()) => {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                        instance: state.active_instance().map(str::to_string),
                        model: model.clone(),
                    }));
                }
                _ => {}
            }
            if menu.kind == MenuKind::Commands
                && state.connected
                && !state.no_harness
                && self.asked_commands.as_ref() != Some(&state.thread)
            {
                self.asked_commands = Some(state.thread.clone());
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchCommands {
                    thread: state.thread.clone(),
                    instance: state
                        .thread
                        .is_none()
                        .then(|| state.active_instance().map(str::to_string))
                        .flatten(),
                }));
            }
        }
    }

    pub(super) fn ask_efforts_once(&mut self, model: String) -> bool {
        self.asked_efforts.insert(model)
    }

    pub(super) fn forget_commands(&mut self) {
        self.asked_commands = None;
    }
}

/// Whether closing `closed` should reset `asked_offer`.
pub(crate) fn should_reset_offer_on_menu_close(closed: Option<MenuKind>, state: &AgentState) -> bool {
    if closed == Some(MenuKind::Models) {
        return true;
    }
    matches!(
        closed,
        Some(MenuKind::Modes | MenuKind::DefaultModes | MenuKind::Efforts)
    ) && (state.modes_error.is_some() || state.models.is_empty() || state.modes.is_empty())
}

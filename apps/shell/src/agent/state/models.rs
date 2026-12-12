// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{HarnessInstanceStatus, InstanceState, STARTING_MODES};

use super::super::types::{
    CommandInfo, EffortInfo, LastPick, Mark, ModeInfo, ModelInfo, NewThreadStart, Offer, TurnState,
};
use super::{AgentState, ModePick, SettingPick};

impl AgentState {
    pub(crate) fn configured_access(&self, instance: Option<&str>) -> bool {
        self.instances
            .iter()
            .any(|i| instance == Some(i.config.id.as_str()) && i.config.kind.configured_access())
    }

    pub(crate) fn permits_mode(&self, mode: &str) -> bool {
        let active = self.active_instance();
        self.instances
            .iter()
            .find(|i| active == Some(i.config.id.as_str()))
            .is_none_or(|i| i.config.kind.permits_mode(mode))
    }

    pub(crate) fn picker_modes(&self) -> Vec<&str> {
        if self.modes.is_empty() && !self.configured_access(self.active_instance()) {
            STARTING_MODES.into_iter().filter(|id| self.permits_mode(id)).collect()
        } else {
            self.modes
                .iter()
                .map(|m| m.id.as_str())
                .filter(|id| self.permits_mode(id))
                .collect()
        }
    }

    pub(crate) fn pending_mode(&self) -> Option<&str> {
        self.pending_mode.as_deref().filter(|mode| self.permits_mode(mode))
    }

    pub(crate) fn shown_mode(&self) -> Option<String> {
        if self.thread.is_some() {
            self.mode.clone()
        } else if self.configured_access(self.active_instance()) {
            let instance = self.active_instance()?;
            if !self.offer_known || self.offer_instance.as_deref() != Some(instance) {
                return None;
            }
            self.pending_mode
                .as_deref()
                .or_else(|| self.new_thread.access_for(instance))
                .map_or_else(|| self.modes.first(), |id| self.modes.iter().find(|m| m.id == id))
                .map(|m| m.id.clone())
        } else {
            self.pending_mode().map(str::to_string).or_else(|| {
                self.default_mode
                    .as_deref()
                    .filter(|id| STARTING_MODES.contains(id))
                    .map(|mode| if self.permits_mode(mode) { mode } else { "ask-first" }.to_string())
            })
        }
    }

    /// The Model the drawer shows.
    pub(crate) fn shown_model(&self) -> Option<String> {
        if self.thread.is_some() {
            return self.model.clone().or_else(|| self.default_model.clone());
        }
        self.new_thread_model().or_else(|| self.default_model.clone())
    }

    /// The Model a new thread's first message asks for, if any.
    pub(crate) fn new_thread_model(&self) -> Option<String> {
        self.pending_model.clone().or_else(|| {
            self.last_model
                .clone()
                .filter(|model| self.models.is_empty() || self.models.iter().any(|m| &m.id == model))
        })
    }

    /// The effort the drawer shows.
    pub(crate) fn shown_effort(&self) -> Option<String> {
        if self.thread.is_some() {
            return self.effort.clone();
        }
        self.new_thread_effort()
    }

    /// The effort a new thread's first message asks for, if any.
    pub(crate) fn new_thread_effort(&self) -> Option<String> {
        self.pending_effort.clone().or_else(|| {
            let model = self.new_thread_model()?;
            (self.last_model.as_deref() == Some(model.as_str()))
                .then(|| self.last_effort.clone())
                .flatten()
        })
    }

    /// The name of a Model: the one Lever gave in `instance`'s cached offer,
    /// the drawer's active offer, or the last any offer gave, else what its ID
    /// has after its provider.
    pub(crate) fn model_label_for(&self, instance: Option<&str>, id: &str) -> String {
        let named = |models: &[ModelInfo]| models.iter().find(|m| m.id == id).map(|m| m.label().to_string());
        instance
            .and_then(|inst| self.instance_offers.get(inst))
            .and_then(|offer| named(&offer.models))
            .or_else(|| named(&self.models))
            .or_else(|| self.model_names.get(id).cloned())
            .unwrap_or_else(|| id.split_once('/').map_or(id, |(_, rest)| rest).to_string())
    }

    /// The name of a Model: the one Lever gave in the drawer's offer, its
    /// harness's, or the last any offer gave, else what its ID has after its
    /// provider.
    pub(crate) fn model_label(&self, id: &str) -> String {
        self.model_label_for(self.active_instance(), id)
    }

    pub(super) fn remember_model_names(&mut self, offer: &Offer) {
        for model in &offer.models {
            if !model.name.trim().is_empty() {
                self.model_names.insert(model.id.clone(), model.name.clone());
            }
        }
    }

    /// The name of an effort level of a Model.
    pub(crate) fn effort_label(&self, model: Option<&str>, id: &str) -> String {
        if let Some(level) = model
            .and_then(|m| self.efforts_for(m))
            .and_then(|levels| levels.iter().find(|l| l.id == id))
            .filter(|level| !level.name.trim().is_empty())
        {
            return level.name.clone();
        }
        let mut chars = id.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        }
    }

    pub(crate) fn modes(&self) -> &[ModeInfo] {
        &self.modes
    }

    pub(crate) fn modes_loading(&self) -> bool {
        self.modes_loading
    }

    pub(crate) fn last_model(&self) -> Option<&str> {
        self.last_model.as_deref()
    }

    pub(crate) fn last_effort(&self) -> Option<&str> {
        self.last_effort.as_deref()
    }

    pub(crate) fn steering(&self) -> bool {
        self.steering
    }

    /// Whether the harness's Model/mode offer failed or is still empty.
    pub(crate) fn offer_incomplete(&self) -> bool {
        self.modes_error.is_some() || self.models.is_empty() || self.modes.is_empty()
    }

    /// Whether Lever has reported the effort levels for `(instance, model)`.
    pub(crate) fn has_efforts_for_instance(&self, instance: Option<&str>, model: &str) -> bool {
        self.efforts_for_instance(instance, model).is_some()
    }

    /// The effort levels Lever reported for `(instance, model)`, if known.
    pub(crate) fn efforts_for_instance(&self, instance: Option<&str>, model: &str) -> Option<&[EffortInfo]> {
        if let Some(inst) = instance
            && let Some(levels) = self.efforts.get(&(Some(inst.to_string()), model.to_string()))
        {
            return Some(levels.as_slice());
        }
        self.efforts.get(&(None, model.to_string())).map(Vec::as_slice)
    }

    /// Whether Lever has reported the effort levels for `model` on the active instance.
    pub(crate) fn has_efforts_for(&self, model: &str) -> bool {
        self.has_efforts_for_instance(self.active_instance(), model)
    }

    /// The effort levels Lever reported for `model` on the active instance, if known.
    pub(crate) fn efforts_for(&self, model: &str) -> Option<&[EffortInfo]> {
        self.efforts_for_instance(self.active_instance(), model)
    }

    /// The harness's commands for the drawer's thread.
    pub(crate) fn harness_commands(&self) -> &[CommandInfo] {
        self.thread_commands.as_deref().unwrap_or(&self.commands)
    }

    /// Restores a saved unsent new-thread draft's harness instance and Model selection.
    pub(crate) fn restore_new_thread_pick(&mut self, instance: Option<&str>, model: Option<&str>) {
        if self.thread.is_some() {
            return;
        }
        match (instance, model) {
            (Some(inst), Some(m)) => {
                let _ = self.pick_instance_model(inst, m);
            }
            (None, Some(m)) => {
                let _ = self.pick_model(m);
            }
            (Some(inst), None) => {
                let switched = self.active_instance() != Some(inst);
                if switched {
                    self.pending_mode = None;
                }
                self.pending_instance = Some(inst.to_string());
                if let Some(offer) = self.instance_offers.get(inst).cloned() {
                    self.offer_instance = Some(inst.to_string());
                    self.models = offer.models;
                    self.modes = offer.modes;
                    self.default_model = offer.default_model;
                    self.steering = offer.steering;
                    self.offer_known = true;
                    self.offer_unsupported = !offer.supported;
                } else if switched {
                    self.modes.clear();
                    self.offer_known = false;
                }
                if switched {
                    self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
                }
            }
            (None, None) => {}
        }
    }

    /// The person picked a Model from a specific enabled harness instance.
    pub(crate) fn pick_instance_model(&mut self, instance: &str, model: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if let Some(thread) = &self.thread {
            return SettingPick::SetThread {
                thread: thread.clone(),
                instance: Some(instance.to_string()),
                value: model.to_string(),
            };
        }
        let switched = self.active_instance() != Some(instance);
        if switched {
            self.pending_mode = None;
        }
        self.pending_instance = Some(instance.to_string());
        if let Some(offer) = self.instance_offers.get(instance).cloned() {
            self.offer_instance = Some(instance.to_string());
            self.models = offer.models;
            self.modes = offer.modes;
            if !self.modes.is_empty()
                && self
                    .pending_mode
                    .as_deref()
                    .is_some_and(|m| !self.modes.iter().any(|o| o.id == m))
            {
                self.pending_mode = None;
            }
            self.default_model = offer.default_model;
            self.steering = offer.steering;
            self.offer_known = true;
            self.offer_unsupported = !offer.supported;
        } else if switched {
            self.modes.clear();
            self.offer_known = false;
        }
        if switched {
            self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
        }
        if switched || self.last_model.as_deref() != Some(model) {
            self.last_effort = None;
            self.pending_effort = None;
        }
        self.last_model = Some(model.to_string());
        self.pending_model = Some(model.to_string());
        SettingPick::Pending
    }

    /// The person picked a Model for the thread.
    pub(crate) fn pick_model(&mut self, model: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if self.last_model.as_deref() != Some(model) {
            self.last_effort = None;
        }
        self.last_model = Some(model.to_string());
        match &self.thread {
            Some(thread) => SettingPick::SetThread {
                thread: thread.clone(),
                instance: None,
                value: model.to_string(),
            },
            None => {
                if self.pending_model.as_deref() != Some(model) {
                    self.pending_effort = None;
                }
                self.pending_model = Some(model.to_string());
                SettingPick::Pending
            }
        }
    }

    /// The person picked an effort for the thread, one of its Model's.
    pub(crate) fn pick_effort(&mut self, effort: &str) -> SettingPick {
        if self.mode_locked() {
            return SettingPick::Refused;
        }
        if let Some(model) = self.shown_model() {
            if self.last_model.as_deref() != Some(model.as_str()) {
                self.last_model = Some(model);
            }
            self.last_effort = Some(effort.to_string());
        }
        match &self.thread {
            Some(thread) => SettingPick::SetThread {
                thread: thread.clone(),
                instance: None,
                value: effort.to_string(),
            },
            None => {
                self.pending_effort = Some(effort.to_string());
                SettingPick::Pending
            }
        }
    }

    /// The thread's mode, Model, and effort cannot change now.
    pub(crate) fn mode_locked(&self) -> bool {
        let turn_works = match self.turns.last() {
            Some(turn) => matches!(turn.state, TurnState::Working),
            None => self.thread_mark == Mark::Working,
        };
        !self.connected || self.no_harness || self.sending || self.loading || turn_works
    }

    /// A list needs what the harness offers: ask Lever for its Models and modes.
    pub(crate) fn ask_offer(&mut self) -> bool {
        if !self.connected || self.no_harness {
            return false;
        }
        self.modes_loading = true;
        self.modes_error = None;
        true
    }

    /// The person picked a mode for the thread.
    pub(crate) fn pick_mode(&mut self, mode: &str) -> ModePick {
        if self.mode_locked() || !self.permits_mode(mode) {
            return ModePick::Refused;
        }
        match &self.thread {
            Some(thread) => ModePick::SetThread {
                thread: thread.clone(),
                mode: mode.to_string(),
            },
            None => {
                self.pending_mode = Some(mode.to_string());
                ModePick::Pending
            }
        }
    }

    /// The person answered a request.
    pub(crate) fn active_instance(&self) -> Option<&str> {
        if self.thread.is_some() {
            self.thread_instance.as_deref()
        } else {
            self.pending_instance.as_deref().or(self.default_instance.as_deref())
        }
    }

    /// The harness instance to save with a new-thread pick: the active
    /// instance, or the one that supplied the current offer.
    pub(crate) fn last_pick_instance(&self) -> Option<&str> {
        self.active_instance().or(self.offer_instance.as_deref())
    }

    /// Whether Lever's Model/mode offer for `instance` is cached.
    pub(crate) fn has_instance_offer(&self, instance: &str) -> bool {
        self.instance_offers.contains_key(instance)
    }

    /// Whether `target_instance`'s cached offer is known and does not support `mode`.
    pub(super) fn instance_offer_lacks_mode(&self, target_instance: &str, mode: &str) -> bool {
        if let Some(offer) = self.instance_offers.get(target_instance) {
            return !offer.modes.iter().any(|m| m.id == mode);
        }
        if self.offer_known && self.offer_instance.as_deref() == Some(target_instance) {
            return !self.modes.iter().any(|m| m.id == mode);
        }
        false
    }

    /// The label of `model` when `instance`'s cached offer or the drawer's
    /// current offer lists it.
    pub(crate) fn offered_model_label(&self, instance: Option<&str>, model: &str) -> Option<String> {
        instance
            .and_then(|instance| self.instance_offers.get(instance))
            .and_then(|offer| offer.models.iter().find(|m| m.id == model))
            .map(|m| m.label().to_string())
            .or_else(|| {
                self.models
                    .iter()
                    .any(|m| m.id == model)
                    .then(|| self.model_label(model))
            })
    }

    /// The harnesses on the Model picker's rail: each that is on, and the
    /// thread's own though it is off.
    pub(crate) fn picker_instances(&self) -> Vec<&HarnessInstanceStatus> {
        let own = self.thread.as_ref().and(self.thread_instance.as_deref());
        self.instances
            .iter()
            .filter(|inst| inst.config.enabled || own == Some(inst.config.id.as_str()))
            .collect()
    }

    /// Whether the picker lists `instance`'s Models for the person to pick
    /// from. Idle threads can browse and move to any enabled instance; working
    /// threads stay locked to their own instance.
    pub(crate) fn picker_offers(&self, instance: &str) -> bool {
        if self.thread.is_none() {
            return true;
        }
        if self.mode_locked() {
            return self.thread_instance.as_deref() == Some(instance);
        }
        self.instances
            .iter()
            .find(|inst| inst.config.id == instance)
            .map_or(self.thread_instance.as_deref() == Some(instance), |inst| {
                inst.config.enabled && inst.state != InstanceState::Off
            })
    }

    /// The harness whose providers and Models the picker lists: the one
    /// the person turned to on the rail, else the thread's when enabled, else
    /// the first runnable enabled instance, else the first on the rail.
    pub(crate) fn picker_instance(&self, turned_to: Option<&str>) -> Option<&HarnessInstanceStatus> {
        let rail: Vec<_> = self
            .picker_instances()
            .into_iter()
            .filter(|inst| self.picker_offers(&inst.config.id))
            .collect();
        let by_id = |id: &str| rail.iter().copied().find(|inst| inst.config.id == id);
        turned_to
            .and_then(by_id)
            .or_else(|| self.active_instance().and_then(by_id))
            .or_else(|| {
                rail.iter()
                    .copied()
                    .find(|inst| matches!(inst.state, InstanceState::SignedIn | InstanceState::Ready))
            })
            .or_else(|| rail.first().copied())
    }

    /// What `instance` offers, once Lever has said: its own offer, or the
    /// drawer's where that is the instance the drawer is on.
    pub(crate) fn offer_models(&self, instance: &str) -> Option<&[ModelInfo]> {
        if let Some(offer) = self.instance_offers.get(instance) {
            return Some(offer.models.as_slice());
        }
        let shown = self.offer_instance.as_deref().or(self.active_instance());
        ((self.offer_known || !self.models.is_empty()) && shown == Some(instance)).then_some(self.models.as_slice())
    }

    pub(super) fn recompute_default_instance(&mut self) {
        let is_enabled =
            |id: &str| self.enabled_instance_ids.is_empty() || self.enabled_instance_ids.iter().any(|e| e == id);
        self.default_instance = self
            .new_thread
            .instance
            .as_deref()
            .filter(|id| is_enabled(id))
            .map(str::to_string)
            .or_else(|| {
                self.server_last_pick
                    .instance
                    .as_deref()
                    .filter(|id| is_enabled(id))
                    .map(str::to_string)
            })
            .or_else(|| self.enabled_instance_ids.first().cloned());
    }

    pub(super) fn reset_catalog_for_instance_switch(&mut self, prev_active: Option<String>) {
        let next_active = self.active_instance().map(str::to_string);
        let offer_mismatched =
            self.offer_instance.is_some() && next_active.is_some() && self.offer_instance != next_active;
        let active_switched = prev_active.is_some() && next_active.is_some() && prev_active != next_active;
        if !(offer_mismatched || active_switched) {
            return;
        }
        if active_switched {
            self.pending_mode = None;
        }
        self.commands.clear();
        self.thread_commands = None;
        self.modes_loading = false;
        self.modes_error = None;
        if let Some(ref next_id) = next_active
            && let Some(offer) = self.instance_offers.get(next_id).cloned()
        {
            self.offer_instance = Some(next_id.clone());
            self.models = offer.models;
            self.modes = offer.modes;
            self.default_model = offer.default_model;
            self.steering = offer.steering;
            self.offer_known = true;
            self.offer_unsupported = !offer.supported;
        } else {
            self.offer_known = false;
            self.offer_unsupported = false;
            self.offer_instance = None;
            self.models.clear();
            self.modes.clear();
            self.default_model = None;
        }
        self.catalog_epoch = self.catalog_epoch.wrapping_add(1);
    }

    pub(super) fn apply_new_thread_defaults(&mut self, new_thread: &NewThreadStart, last_pick: &LastPick) -> bool {
        let prev_mode = self.new_thread.mode.clone();
        let prev_server_model = self
            .new_thread
            .model
            .clone()
            .or_else(|| self.server_last_pick.model.clone());
        let defaults_changed = self.new_thread != *new_thread || self.server_last_pick != *last_pick;
        let mut changed = defaults_changed;
        self.new_thread = new_thread.clone();
        self.server_last_pick = last_pick.clone();
        if !defaults_changed {
            return false;
        }
        if let Some(ref mode) = new_thread.mode {
            if self.default_mode.as_deref() != Some(mode.as_str()) {
                self.default_mode = Some(mode.clone());
                changed = true;
            }
        } else if prev_mode.is_some() && self.default_mode.as_deref() != Some("ask-first") {
            self.default_mode = Some("ask-first".to_string());
            changed = true;
        }
        // Explicit `new_thread` overrides `last_pick`; `last_pick` only applies to the same pinned harness.
        let last_pick_matches_start = new_thread.instance.is_none() || new_thread.instance == last_pick.instance;
        if let Some(ref model) = new_thread.model {
            if self.last_model.as_deref() != Some(model.as_str()) || self.last_effort != new_thread.effort {
                changed = true;
            }
            self.last_model = Some(model.clone());
            self.last_effort.clone_from(&new_thread.effort);
        } else if last_pick_matches_start && let Some(ref model) = last_pick.model {
            if self.last_model.as_deref() != Some(model.as_str()) || self.last_effort != last_pick.effort {
                changed = true;
            }
            self.last_model = Some(model.clone());
            self.last_effort.clone_from(&last_pick.effort);
        } else if (prev_server_model.is_some() || !last_pick_matches_start)
            && (self.last_model.is_some() || self.last_effort.is_some())
        {
            self.last_model = None;
            self.last_effort = None;
            changed = true;
        }
        changed
    }

    /// Mirrors Lever's `models_chosen()` rule on `Event::Instances` until `Status`/`Offer` arrives.
    pub(super) fn compute_models_chosen_from_instances(&self) -> bool {
        for inst in self.instances.iter().filter(|i| i.config.enabled) {
            if let Some(offer) = self.instance_offers.get(&inst.config.id) {
                if !offer.supported || !offer.models.is_empty() || !inst.config.models.added.is_empty() {
                    return true;
                }
                continue;
            }
            if inst.config.kind.supports_free_hosted_models() && inst.config.free_hosted_models {
                return true;
            }
            if !inst.config.models.added.is_empty()
                && !matches!(
                    inst.state,
                    InstanceState::NotInstalled
                        | InstanceState::Locked
                        | InstanceState::UnsupportedVersion
                        | InstanceState::Off
                )
            {
                return true;
            }
            if matches!(inst.state, InstanceState::Ready | InstanceState::SignedIn) {
                return true;
            }
        }
        false
    }
}

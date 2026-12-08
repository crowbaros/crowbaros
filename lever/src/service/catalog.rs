//! Per-instance cached harness catalog state (Models, Modes, Efforts, Commands,
//! steering capability) and the peer requests that query or mutate them.

use super::turns::TurnDispatch;
use super::wire::{
    ACTIVITY, Broadcast, Effects, NO_MODEL_MESSAGE, PeerReply, RequestOutcome, ThreadChange, commands_wire,
    default_cwd, efforts_reply, error_outcome, error_reply, models_event, models_reply, store_failed, thread_updated,
    unix_now,
};
use super::{HarnessKey, Service};
use crate::harness::{self, EffortOption, EffortSelector, HarnessCommand, ModelCatalog};
use crate::log::Log;
use crowbar_protocol::lever::{Event as WireEvent, HarnessKind, InstanceState, Reply as WireReply, STARTING_MODES};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// A mode the person set between turns, sent to the thread's live session:
/// it is the thread's once the session takes it, so a turn the harness begins
/// meanwhile runs, and is recorded, in the mode the session is in.
pub(super) struct PendingSetMode {
    /// Peer waiting for the reply, or `None` if it went away.
    pub(super) peer_id: Option<u64>,
    pub(super) thread_id: String,
    pub(super) mode: String,
    /// The mode the thread had, which the session goes back to if the
    /// record cannot take the new one.
    pub(super) previous: String,
    /// The session is going back to `mode`, the thread's still, after the
    /// record did not take another.
    pub(super) reverting: bool,
}

pub(super) struct PendingSetModel {
    /// Peer waiting for the reply, or `None` if that peer disconnected while
    /// `session/set_config_option` was already in flight on the harness.
    pub(super) peer_id: Option<u64>,
    pub(super) instance_id: String,
    pub(super) thread_id: String,
    pub(super) model: String,
    /// True when `session/set_config_option` is already in flight on an active
    /// session; false when waiting on the harness's Model catalogue probe.
    pub(super) in_flight_on_session: bool,
}

/// Cached catalog state for one harness instance.
#[derive(Default)]
pub(super) struct InstanceCatalog {
    pub(super) model_catalog: Option<ModelCatalog>,
    /// True when `models` with `refresh: true` arrived while this instance's
    /// probe harness was busy, so Lever restarts and re-probes Models as soon
    /// as active work finishes.
    pub(super) models_refresh_pending: bool,
    /// Peers waiting for a `models` reply on this instance: `(peer_id, include_hidden)`.
    pub(super) pending_models: Vec<(u64, bool)>,
    /// The harness last started for this instance says it can take a message
    /// into a turn under way.
    pub(super) steering: bool,
    /// The effort levels of each Model, as this instance's harness said them.
    /// A Model with none has an empty list.
    pub(super) efforts: HashMap<String, Vec<EffortOption>>,
    /// Peers that wait for a Model's effort levels on this instance.
    pub(super) pending_efforts: Vec<(u64, String)>,
    /// The commands this instance's probe session last reported.
    pub(super) commands: Option<Vec<HarnessCommand>>,
    /// Whether this instance's probe harness has already completed a probe for
    /// what it offers.
    pub(super) commands_probed: bool,
    /// What this instance offers is to be read once its probe harness is initialized.
    pub(super) probe_wanted: bool,
}

#[derive(Default)]
pub(super) struct CatalogState {
    pub(super) by_instance: HashMap<String, InstanceCatalog>,
    /// Commands each thread's own session last reported.
    pub(super) thread_commands: HashMap<String, Vec<HarnessCommand>>,
    pub(super) pending_set_models: Vec<PendingSetModel>,
    pub(super) pending_set_modes: Vec<PendingSetMode>,
    /// Threads whose effort was saved via `set-effort` while idle and has not
    /// yet been applied to the harness session on the next turn.
    pub(super) pending_effort_threads: HashSet<String>,
    /// Threads whose session the harness is setting to a mode or effort with
    /// no turn waiting on it.
    pub(super) modes_in_flight: Vec<(String, Instant)>,
}

impl CatalogState {
    pub(super) fn instance(&self, instance_id: &str) -> Option<&InstanceCatalog> {
        self.by_instance.get(instance_id)
    }

    pub(super) fn instance_mut(&mut self, instance_id: &str) -> &mut InstanceCatalog {
        self.by_instance.entry(instance_id.to_string()).or_default()
    }

    pub(super) fn clear_instance_catalog(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.model_catalog = None;
            cat.efforts.clear();
            cat.commands = None;
            cat.commands_probed = false;
            cat.probe_wanted = false;
            cat.models_refresh_pending = false;
        }
    }

    pub(super) fn remove_instance(&mut self, instance_id: &str) {
        self.by_instance.remove(instance_id);
    }

    pub(super) fn has_active_work_for(&self, key: &HarnessKey) -> bool {
        match key {
            HarnessKey::Thread(tid) => {
                self.pending_set_models
                    .iter()
                    .any(|p| p.in_flight_on_session && p.thread_id == *tid)
                    || self.pending_set_modes.iter().any(|p| p.thread_id == *tid)
                    || self.has_mode_in_flight(tid)
            }
            HarnessKey::Probe(instance_id) => {
                self.by_instance.get(instance_id).is_some_and(|cat| {
                    !cat.pending_models.is_empty() || !cat.pending_efforts.is_empty() || cat.probe_wanted
                }) || self
                    .pending_set_models
                    .iter()
                    .any(|p| !p.in_flight_on_session && p.instance_id == *instance_id)
            }
            HarnessKey::Title(_) => false,
        }
    }

    pub(super) fn clear_on_all_harnesses_stopped_for(&mut self, instance_id: &str) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            cat.model_catalog = None;
            cat.efforts.clear();
            cat.commands = None;
            cat.commands_probed = false;
            cat.probe_wanted = false;
            cat.models_refresh_pending = false;
        }
    }

    pub(super) fn clear_thread_ephemeral_on_all_stopped(&mut self) {
        self.thread_commands.clear();
        self.pending_effort_threads.clear();
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        for pending in &mut self.pending_set_modes {
            if pending.peer_id == Some(peer_id) {
                pending.peer_id = None;
            }
        }
        for cat in self.by_instance.values_mut() {
            cat.pending_models.retain(|(id, _)| *id != peer_id);
            cat.pending_efforts.retain(|(id, _)| *id != peer_id);
        }
        self.pending_set_models.retain_mut(|p| {
            if p.peer_id == Some(peer_id) {
                if p.in_flight_on_session {
                    p.peer_id = None;
                    true
                } else {
                    false
                }
            } else {
                true
            }
        });
    }

    pub(super) fn fail_pending_probe(&mut self, instance_id: &str, message: &str, replies: &mut Vec<PeerReply>) {
        if let Some(cat) = self.by_instance.get_mut(instance_id) {
            for (peer_id, _) in cat.pending_models.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply("harness-error", message),
                    subscribe: None,
                });
            }
            for (peer_id, _) in cat.pending_efforts.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply("harness-error", message),
                    subscribe: None,
                });
            }
        }
        let mut remaining_set_models = Vec::new();
        for item in self.pending_set_models.drain(..) {
            if item.in_flight_on_session || item.instance_id != instance_id {
                remaining_set_models.push(item);
            } else if let Some(peer_id) = item.peer_id {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply("harness-error", message),
                    subscribe: None,
                });
            }
        }
        self.pending_set_models = remaining_set_models;
    }

    pub(super) fn fail_pending_for_thread(&mut self, thread_id: &str, message: &str, replies: &mut Vec<PeerReply>) {
        let mut remaining_set_models = Vec::new();
        for item in self.pending_set_models.drain(..) {
            if item.in_flight_on_session && item.thread_id == thread_id {
                if let Some(peer_id) = item.peer_id {
                    replies.push(PeerReply {
                        peer_id,
                        message: error_reply("harness-error", message),
                        subscribe: None,
                    });
                }
            } else {
                remaining_set_models.push(item);
            }
        }
        self.pending_set_models = remaining_set_models;

        let mut remaining_set_modes = Vec::new();
        for item in self.pending_set_modes.drain(..) {
            if item.thread_id == thread_id {
                if let Some(peer_id) = item.peer_id {
                    replies.push(PeerReply {
                        peer_id,
                        message: error_reply("harness-error", message),
                        subscribe: None,
                    });
                }
            } else {
                remaining_set_modes.push(item);
            }
        }
        self.pending_set_modes = remaining_set_modes;
    }

    pub(super) fn min_mode_wait(&self, stop_timeout: Duration) -> Option<Duration> {
        self.modes_in_flight
            .iter()
            .map(|(_, asked)| stop_timeout.saturating_sub(asked.elapsed()))
            .min()
    }

    pub(super) fn overdue_mode_threads(&self, stop_timeout: Duration) -> Vec<String> {
        let mut threads: Vec<String> = self
            .modes_in_flight
            .iter()
            .filter(|(_, asked)| asked.elapsed() >= stop_timeout)
            .map(|(tid, _)| tid.clone())
            .collect();
        threads.sort();
        threads.dedup();
        threads
    }

    pub(super) fn has_pending_set_model(&self, thread_id: &str) -> bool {
        self.pending_set_models.iter().any(|p| p.thread_id == thread_id)
    }

    pub(super) fn has_mode_in_flight(&self, thread_id: &str) -> bool {
        self.modes_in_flight.iter().any(|(t, _)| t == thread_id)
    }
}

impl Service {
    pub(super) fn default_mode(&self) -> String {
        self.new_thread_start()
            .mode
            .as_deref()
            .unwrap_or(crate::harness::STARTING_MODE)
            .to_string()
    }

    pub(super) fn free_hosted_models_for(&self, instance_id: &str) -> bool {
        self.instance_config(instance_id)
            .is_some_and(|i| i.kind == HarnessKind::OpenCode && i.free_hosted_models)
    }

    /// Free hosted Models flag for the default/primary OpenCode instance (for
    /// `status` and backwards compatibility).
    pub(super) fn free_hosted_models(&self) -> bool {
        self.default_opencode_instance_id()
            .is_some_and(|id| self.free_hosted_models_for(&id))
    }

    pub(super) fn instance_provider_models_seen(&self, instance_id: &str) -> bool {
        self.store.instance_provider_models_seen(instance_id).unwrap_or(false)
    }

    /// Whether the person has at least one enabled harness instance ready with
    /// a Model source (free hosted Models enabled, signed in, an ACP command,
    /// or a harness known to offer Models), without starting an idle harness.
    pub(super) fn models_chosen(&self) -> bool {
        let settings = self.instances.settings.settings();
        for inst in settings.enabled_instances() {
            if let Some(cat) = self.catalog.instance(&inst.id).and_then(|c| c.model_catalog.as_ref()) {
                if !cat.supported || !cat.models.is_empty() || !inst.models.added.is_empty() {
                    return true;
                }
                continue;
            }
            if inst.kind == HarnessKind::OpenCode && inst.free_hosted_models {
                return true;
            }
            let st = self.instance_status(inst);
            match st.state {
                InstanceState::Ready | InstanceState::SignedIn => return true,
                InstanceState::NotSignedIn if self.instance_provider_models_seen(&inst.id) => return true,
                _ => {}
            }
        }
        false
    }

    pub(super) fn note_provider_models_seen(&mut self, instance_id: &str, seen: bool, log: &mut Log) {
        if self.free_hosted_models_for(instance_id) || self.instance_provider_models_seen(instance_id) == seen {
            return;
        }
        if let Err(err) = self.store.set_instance_provider_models_seen(instance_id, seen) {
            store_failed(log, &err);
        }
    }

    pub(super) fn record_catalog_choice(&mut self, instance_id: &str, catalog: &ModelCatalog, log: &mut Log) {
        if !catalog.supported {
            return;
        }
        self.note_provider_models_seen(instance_id, !catalog.models.is_empty(), log);
    }

    fn update_model_catalog(&mut self, instance_id: &str, mut cat: ModelCatalog, update_default: bool) -> bool {
        if self.any_free_models_stale_for(instance_id) {
            return false;
        }
        let supports_modes = self
            .harnesses
            .values()
            .any(|s| s.instance_id == instance_id && s.harness.capabilities().supports_modes);
        let slot = self.catalog.instance_mut(instance_id);
        if !update_default
            && let Some(existing) = &slot.model_catalog
            && existing.default_model.is_some()
        {
            cat.default_model = existing.default_model.clone();
        }
        if cat.modes.is_empty()
            && supports_modes
            && let Some(existing) = &slot.model_catalog
        {
            cat.modes = existing.modes.clone();
        }
        let changed = slot.model_catalog.as_ref() != Some(&cat);
        slot.model_catalog = Some(cat);
        changed
    }

    pub(super) fn apply_model_catalog(
        &mut self,
        instance_id: &str,
        cat: ModelCatalog,
        update_default: bool,
        log: &mut Log,
        effects: &mut Effects,
    ) {
        self.record_catalog_choice(instance_id, &cat, log);
        if self.update_model_catalog(instance_id, cat, update_default)
            && let Some(current) = self.catalog.instance(instance_id).and_then(|c| c.model_catalog.clone())
        {
            let models = self.customized_models_for(instance_id, &current, false);
            let free = self.free_hosted_models_for(instance_id);
            let steering = self.catalog.instance(instance_id).is_some_and(|c| c.steering);
            effects.broadcasts.push(Broadcast {
                thread_id: ACTIVITY.to_string(),
                message: models_event(Some(instance_id), &current, models, free, steering),
            });
        }
    }

    pub(super) fn handle_models(&mut self, peer_id: u64, value: &Value, log: &mut Log) -> RequestOutcome {
        let refresh = match value.get("refresh") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            _ => return error_outcome("invalid-request", "Expected refresh to be a boolean."),
        };
        let include_hidden = match value.get("include_hidden") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            _ => return error_outcome("invalid-request", "Expected include_hidden to be a boolean."),
        };
        let requested_instance = match value.get("instance") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected instance to be a non-empty string or null."),
        };
        let inst = match self.resolve_query_instance(requested_instance) {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };
        let instance_id = inst.id.clone();

        if self.any_free_models_stale_for(&instance_id) {
            return error_outcome(
                "working",
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        let probe_key = HarnessKey::Probe(instance_id.clone());
        let empty_cached = self
            .catalog
            .instance(&instance_id)
            .and_then(|c| c.model_catalog.as_ref())
            .is_some_and(|c| c.supported && c.models.is_empty());
        if (refresh || empty_cached) && !self.slot_has_active_work(&probe_key) {
            if self.harnesses.contains_key(&probe_key) {
                self.stop_harness_slot(&probe_key, "to refresh Models", log);
            }
            if let Some(cat) = self.catalog.by_instance.get_mut(&instance_id) {
                cat.model_catalog = None;
                cat.efforts.clear();
            }
        } else if refresh && self.harnesses.contains_key(&probe_key) {
            self.catalog.instance_mut(&instance_id).models_refresh_pending = true;
        }
        if !refresh
            && !empty_cached
            && let Some(catalog) = self
                .catalog
                .instance(&instance_id)
                .and_then(|c| c.model_catalog.clone())
        {
            let models = self.customized_models_for(&instance_id, &catalog, include_hidden);
            let free = self.free_hosted_models_for(&instance_id);
            let steering = self.catalog.instance(&instance_id).is_some_and(|c| c.steering);
            return RequestOutcome {
                reply: Some(models_reply(Some(&instance_id), &catalog, models, free, steering)),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome("harness-error", &err);
        }
        self.clear_idle_since(&probe_key);
        self.catalog
            .instance_mut(&instance_id)
            .pending_models
            .push((peer_id, include_hidden));
        if let Some(harness) = self.probe_harness_mut(&instance_id)
            && harness.is_initialized()
        {
            harness.probe_models(&default_cwd());
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Has the harness for `instance_id` say what it offers, starting its
    /// probe process if need be: its Models, its modes, and the commands that
    /// follow.
    pub(super) fn read_what_the_harness_offers(&mut self, instance_id: &str, log: &mut Log) {
        let probe_key = HarnessKey::Probe(instance_id.to_string());
        if self.ensure_harness(probe_key.clone(), instance_id, log).is_err() {
            return;
        }
        self.clear_idle_since(&probe_key);
        match self.probe_harness_mut(instance_id) {
            Some(harness) if harness.is_initialized() => harness.probe_models(&default_cwd()),
            _ => self.catalog.instance_mut(instance_id).probe_wanted = true,
        }
    }

    pub(super) fn handle_commands(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let thread_id = match value.get("thread") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected thread to be a string or null."),
        };
        let requested_instance = match value.get("instance") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected instance to be a non-empty string or null."),
        };
        let instance_id = if let Some(tid) = thread_id {
            match self.store.thread_meta(tid) {
                Ok(Some(meta)) => {
                    let Some(id) = self.resolve_thread_instance(&meta) else {
                        return error_outcome("no-harness", "No harness is available.");
                    };
                    if let Err(outcome) = self.resolve_runnable_instance(&id, true, meta.harness_name.as_deref()) {
                        return outcome;
                    }
                    id
                }
                Ok(None) => return error_outcome("no-thread", &format!("There is no thread {tid}.")),
                Err(err) => return error_outcome("storage-error", &err),
            }
        } else {
            match self.resolve_query_instance(requested_instance) {
                Ok(inst) => inst.id,
                Err(outcome) => return outcome,
            }
        };

        let known = thread_id
            .and_then(|tid| self.catalog.thread_commands.get(tid))
            .or_else(|| self.catalog.instance(&instance_id).and_then(|c| c.commands.as_ref()));
        let reply = WireReply::Commands {
            thread: thread_id.map(str::to_string),
            instance: Some(instance_id.clone()),
            commands: commands_wire(known.map(Vec::as_slice).unwrap_or(&[])),
            known: known.is_some(),
        }
        .into();
        let commands_probed = self.catalog.instance(&instance_id).is_some_and(|c| c.commands_probed);
        let probing = self.catalog.instance(&instance_id).is_some_and(|c| c.probe_wanted)
            || self
                .probe_harness(&instance_id)
                .is_some_and(crate::harness::Harness::probing_models);
        if known.is_none() && !commands_probed && !probing && !self.any_free_models_stale_for(&instance_id) {
            self.read_what_the_harness_offers(&instance_id, log);
        }
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn handle_efforts(&mut self, peer_id: u64, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(model) = value
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return error_outcome("invalid-request", "Expected a non-empty string model field.");
        };
        let requested_instance = match value.get("instance") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected instance to be a non-empty string or null."),
        };
        let inst = match self.resolve_query_instance(requested_instance) {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };
        let instance_id = inst.id.clone();

        if self.any_free_models_stale_for(&instance_id) {
            return error_outcome(
                "working",
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }
        if let Some(levels) = self.catalog.instance(&instance_id).and_then(|c| c.efforts.get(model)) {
            return RequestOutcome {
                reply: Some(efforts_reply(Some(&instance_id), model, levels)),
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        if let Some(catalog) = self
            .catalog
            .instance(&instance_id)
            .and_then(|c| c.model_catalog.as_ref())
            && catalog.supported
            && !catalog.models.is_empty()
            && !catalog.models.iter().any(|m| m.id == model)
            && !inst.models.added.iter().any(|m| m.id == model)
        {
            return error_outcome("invalid-model", &format!("The harness does not offer Model {model}."));
        }
        let probe_key = HarnessKey::Probe(instance_id.clone());
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome("harness-error", &err);
        }
        self.clear_idle_since(&probe_key);
        self.catalog
            .instance_mut(&instance_id)
            .pending_efforts
            .push((peer_id, model.to_string()));
        if let Some(harness) = self.probe_harness_mut(&instance_id)
            && harness.is_initialized()
        {
            harness.probe_efforts(&default_cwd(), model);
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Whether `effort` is one a thread on `instance_id` + `model` can take.
    pub(super) fn check_effort(
        &self,
        instance_id: Option<&str>,
        model: Option<&str>,
        effort: &str,
    ) -> Result<(), RequestOutcome> {
        let Some(cat) = instance_id.and_then(|id| self.catalog.instance(id)) else {
            return Ok(());
        };
        let model = model.or_else(|| cat.model_catalog.as_ref().and_then(|c| c.default_model.as_deref()));
        if let Some(levels) = model.and_then(|m| cat.efforts.get(m))
            && !levels.iter().any(|level| level.id == effort)
        {
            return Err(error_outcome(
                "invalid-effort",
                &format!("This thread's Model does not offer the effort {effort}."),
            ));
        }
        Ok(())
    }

    pub(super) fn handle_set_effort(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(thread_id) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string thread field.");
        };
        let effort = match value.get("effort") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected effort to be a non-empty string or null."),
        };
        self.save_endings();
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => {
                if meta.working_turn.is_some() || self.thread_busy(thread_id) {
                    return error_outcome("working", "This thread is already working on a turn.");
                }
                meta
            }
            Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome("storage-error", &err),
        };
        let instance_id = self.resolve_thread_instance(&meta);
        if let Some(effort) = effort
            && let Err(outcome) = self.check_effort(instance_id.as_deref(), meta.model.as_deref(), effort)
        {
            return outcome;
        }
        if let Err(err) = self.store.set_thread_effort(thread_id, effort, unix_now()) {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        self.catalog.pending_effort_threads.insert(thread_id.to_string());
        self.update_last_pick(instance_id.as_deref(), meta.model.as_deref(), Some(effort), log);
        RequestOutcome {
            reply: Some(
                WireReply::EffortSet {
                    thread: thread_id.to_string(),
                    effort: effort.map(str::to_string),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: vec![thread_updated(
                thread_id,
                ThreadChange {
                    effort: Some(effort.map(str::to_string)),
                    ..ThreadChange::default()
                },
            )],
        }
    }

    /// The event that tells who watches a thread its Model, when the record
    /// has another. Asked before the Model is saved.
    pub(super) fn model_changes(&self, thread_id: &str, model: &str) -> Option<Broadcast> {
        match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) if meta.model.as_deref() != Some(model) => Some(thread_updated(
                thread_id,
                ThreadChange {
                    model: Some(model.to_string()),
                    ..ThreadChange::default()
                },
            )),
            _ => None,
        }
    }

    /// Saves a thread's effort where the record has another, and tells who
    /// watches the thread.
    pub(super) fn save_effort(&mut self, thread_id: &str, effort: Option<&str>, log: &mut Log) -> Vec<Broadcast> {
        match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) if meta.effort.as_deref() != effort => {}
            _ => return Vec::new(),
        }
        if let Err(err) = self.store.set_thread_effort(thread_id, effort, unix_now()) {
            self.could_not_save(thread_id, &err, log);
            return Vec::new();
        }
        vec![thread_updated(
            thread_id,
            ThreadChange {
                effort: Some(effort.map(str::to_string)),
                ..ThreadChange::default()
            },
        )]
    }

    /// Keeps the effort levels a thread's session offers for its Model, and
    /// returns the session's effort selector.
    pub(super) fn note_session_efforts(&mut self, thread_id: &str) -> Option<Option<EffortSelector>> {
        let key = HarnessKey::Thread(thread_id.to_string());
        let slot = self.harnesses.get(&key)?;
        let instance_id = slot.instance_id.clone();
        let session_id = slot.harness.session_for_thread(thread_id)?;
        let selector = slot.harness.session_effort(session_id).cloned();
        let model = slot.harness.session_current_model(session_id).map(str::to_string);
        if let Some(model) = model {
            self.catalog
                .instance_mut(&instance_id)
                .efforts
                .insert(model, selector.as_ref().map(|s| s.options.clone()).unwrap_or_default());
        }
        Some(selector)
    }

    /// Keeps what the harness says of a thread's session: the effort levels
    /// of its Model, and the effort it is at.
    pub(super) fn mirror_effort(&mut self, thread_id: &str, log: &mut Log) -> Vec<Broadcast> {
        let Some(selector) = self.note_session_efforts(thread_id) else {
            return Vec::new();
        };
        let wanted = self
            .turns
            .working_turns
            .get(thread_id)
            .filter(|active| !matches!(active.dispatch, TurnDispatch::PromptInFlight { .. }))
            .and_then(|active| active.desired_effort.clone());
        let effort = match (&selector, wanted) {
            (Some(selector), Some(wanted)) if selector.offers(&wanted) => Some(wanted),
            (Some(selector), _) if !selector.current.is_empty() => Some(selector.current.clone()),
            _ => None,
        };
        self.save_effort(thread_id, effort.as_deref(), log)
    }

    pub(super) fn handle_set_free_models(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(enabled) = value.get("enabled").and_then(Value::as_bool) else {
            return error_outcome("invalid-request", "Expected a boolean enabled field.");
        };
        let requested_instance = match value.get("instance") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected instance to be a non-empty string or null."),
        };
        let target_id = match requested_instance {
            Some(id) => match self.instance_config(id) {
                Some(inst) if inst.kind == HarnessKind::OpenCode => id.to_string(),
                Some(inst) => {
                    return error_outcome(
                        "unsupported",
                        &format!("Harness '{}' does not have OpenCode free hosted Models.", inst.name),
                    );
                }
                None => return error_outcome("no-instance", &format!("There is no harness instance '{id}'.")),
            },
            None => {
                let Some(id) = self.default_opencode_instance_id() else {
                    // Fall back to the SQLite flag when no OpenCode instance exists for legacy single-stub tests.
                    if let Err(err) = self.store.set_free_hosted_models(enabled) {
                        store_failed(log, &err);
                        return error_outcome("storage-error", &err);
                    }
                    let models_chosen = self.models_chosen();
                    return RequestOutcome {
                        reply: Some(
                            WireReply::FreeModels {
                                instance: None,
                                enabled,
                                models_chosen: Some(models_chosen),
                            }
                            .into(),
                        ),
                        subscribe: None,
                        broadcasts: Vec::new(),
                    };
                };
                id
            }
        };

        let prev = self.instances.settings.settings().clone();
        let was_enabled = prev.instance(&target_id).is_some_and(|i| i.free_hosted_models);
        if target_id == crate::settings::OPENCODE_INSTANCE_ID
            && let Err(err) = self.store.set_free_hosted_models(enabled)
        {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        let mut broadcasts = Vec::new();
        if enabled != was_enabled {
            let mut next = prev.clone();
            if let Some(inst) = next.instance_mut(&target_id) {
                inst.free_hosted_models = enabled;
            }
            if let Err(err) = self.instances.settings.save(next) {
                return error_outcome("storage-error", &err);
            }
            self.catalog.clear_instance_catalog(&target_id);
            let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
            for key in keys {
                let matches_inst = self
                    .harnesses
                    .get(&key)
                    .is_some_and(|slot| slot.instance_id == target_id);
                if !matches_inst {
                    continue;
                }
                if !self.slot_has_active_work(&key) {
                    self.stop_harness_slot(&key, "after free hosted Models setting changed", log);
                } else if let Some(slot) = self.harnesses.get_mut(&key) {
                    slot.env_stale = true;
                    slot.free_models_stale = true;
                }
            }
            let models_chosen = self.models_chosen();
            broadcasts.push(Broadcast {
                thread_id: ACTIVITY.to_string(),
                message: WireEvent::FreeModels {
                    instance: Some(target_id.clone()),
                    enabled,
                    models_chosen: Some(models_chosen),
                }
                .into(),
            });
            broadcasts.push(self.instances_broadcast());
        }
        let models_chosen = self.models_chosen();
        RequestOutcome {
            reply: Some(
                WireReply::FreeModels {
                    instance: Some(target_id),
                    enabled,
                    models_chosen: Some(models_chosen),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn handle_set_model(&mut self, peer_id: u64, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(thread_id) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string thread field.");
        };
        let Some(model) = value
            .get("model")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            return error_outcome("invalid-request", "Expected a non-empty string model field.");
        };
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => {
                if meta.working_turn.is_some() || self.thread_busy(thread_id) {
                    return error_outcome("working", "This thread is already working on a turn.");
                }
                meta
            }
            Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome("storage-error", &err),
        };
        let Some(instance_id) = self.resolve_thread_instance(&meta) else {
            return error_outcome("no-harness", "No harness is available.");
        };
        let inst = match self.resolve_runnable_instance(&instance_id, true, meta.harness_name.as_deref()) {
            Ok(inst) => inst,
            Err(outcome) => return outcome,
        };
        if self.any_free_models_stale_for(&instance_id) {
            return error_outcome(
                "working",
                "Lever is restarting the harness after its settings changed; try again when active turns finish.",
            );
        }

        if !self.turns.pending_session_resets.contains_key(thread_id)
            && self
                .thread_harness(thread_id)
                .is_some_and(crate::harness::Harness::is_initialized)
            && let Some(session_id) = self
                .thread_harness(thread_id)
                .and_then(|h| h.session_for_thread(thread_id))
                .map(str::to_string)
        {
            if let Some(catalog) = self
                .catalog
                .instance(&instance_id)
                .and_then(|c| c.model_catalog.as_ref())
            {
                if !catalog.supported {
                    return error_outcome("unsupported", "This harness does not offer Model selection.");
                }
                if catalog.models.is_empty() && inst.models.added.is_empty() {
                    return error_outcome("no-model", NO_MODEL_MESSAGE);
                }
                if !catalog.models.iter().any(|m| m.id == model) && !inst.models.added.iter().any(|m| m.id == model) {
                    return error_outcome("invalid-model", &format!("The harness does not offer Model {model}."));
                }
            }
            let key = HarnessKey::Thread(thread_id.to_string());
            self.clear_idle_since(&key);
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.set_session_model(thread_id, None, &session_id, model);
            }
            self.catalog.pending_set_models.push(PendingSetModel {
                peer_id: Some(peer_id),
                instance_id,
                thread_id: thread_id.to_string(),
                model: model.to_string(),
                in_flight_on_session: true,
            });
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }

        if let Some(catalog) = self
            .catalog
            .instance(&instance_id)
            .and_then(|c| c.model_catalog.clone())
            && !(catalog.supported && catalog.models.is_empty() && inst.models.added.is_empty())
        {
            return self.finish_set_model_with_catalog(&instance_id, thread_id, model, &catalog, log);
        }

        let probe_key = HarnessKey::Probe(instance_id.clone());
        if let Err(err) = self.ensure_harness(probe_key.clone(), &instance_id, log) {
            return error_outcome("harness-error", &err);
        }
        self.clear_idle_since(&probe_key);
        self.catalog.pending_set_models.push(PendingSetModel {
            peer_id: Some(peer_id),
            instance_id: instance_id.clone(),
            thread_id: thread_id.to_string(),
            model: model.to_string(),
            in_flight_on_session: false,
        });
        if let Some(harness) = self.probe_harness_mut(&instance_id)
            && harness.is_initialized()
        {
            harness.probe_models(&default_cwd());
        }
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(super) fn finish_set_model_with_catalog(
        &mut self,
        instance_id: &str,
        thread_id: &str,
        model: &str,
        catalog: &ModelCatalog,
        log: &mut Log,
    ) -> RequestOutcome {
        if !catalog.supported {
            return error_outcome("unsupported", "This harness does not offer Model selection.");
        }
        let has_added = self
            .instance_config(instance_id)
            .is_some_and(|i| i.models.added.iter().any(|m| m.id == model));
        if catalog.models.is_empty() && !has_added {
            return error_outcome("no-model", NO_MODEL_MESSAGE);
        }
        if !catalog.models.iter().any(|m| m.id == model) && !has_added {
            return error_outcome("invalid-model", &format!("The harness does not offer Model {model}."));
        }
        let mut broadcasts: Vec<Broadcast> = self.model_changes(thread_id, model).into_iter().collect();
        if let Err(err) = self.store.set_thread_model(thread_id, model, unix_now()) {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        self.flush_pending_session_reset(thread_id);
        if !broadcasts.is_empty() {
            self.catalog.pending_effort_threads.remove(thread_id);
            broadcasts.extend(self.save_effort(thread_id, None, log));
        }
        self.update_last_pick(Some(instance_id), Some(model), Some(None), log);
        RequestOutcome {
            reply: Some(
                WireReply::ModelSet {
                    thread: thread_id.to_string(),
                    model: model.to_string(),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts,
        }
    }

    /// Whether `mode` is one Lever offers for `instance_id`.
    pub(super) fn check_mode(&self, instance_id: Option<&str>, mode: &str) -> Result<(), RequestOutcome> {
        if !harness::is_mode(mode) {
            return Err(error_outcome("invalid-mode", &format!("There is no mode {mode}.")));
        }
        if let Some(catalog) = instance_id
            .and_then(|id| self.catalog.instance(id))
            .and_then(|c| c.model_catalog.as_ref())
            && !catalog.modes.is_empty()
            && !catalog.modes.iter().any(|m| m == mode)
        {
            return Err(error_outcome(
                "invalid-mode",
                &format!("The harness does not offer the mode {mode}."),
            ));
        }
        Ok(())
    }

    pub(super) fn handle_set_mode(&mut self, peer_id: u64, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(thread_id) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string thread field.");
        };
        let Some(mode) = value.get("mode").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a string mode field.");
        };
        self.save_endings();
        let meta = match self.store.thread_meta(thread_id) {
            Ok(Some(meta)) => {
                if meta.working_turn.is_some() || self.thread_busy(thread_id) {
                    return error_outcome("working", "This thread is already working on a turn.");
                }
                meta
            }
            Ok(None) => return error_outcome("no-thread", &format!("There is no thread {thread_id}.")),
            Err(err) => return error_outcome("storage-error", &err),
        };
        let instance_id = self.resolve_thread_instance(&meta);
        if let Err(outcome) = self.check_mode(instance_id.as_deref(), mode) {
            return outcome;
        }
        let previous = meta.mode;
        self.flush_pending_session_reset(thread_id);
        if let Some(harness) = self.thread_harness_mut(thread_id)
            && harness.capabilities().supports_modes
            && let Some(session_id) = harness.session_for_thread(thread_id).map(str::to_string)
            && harness.session_current_mode(&session_id) != Some(mode)
        {
            harness.set_session_mode(thread_id, None, &session_id, mode);
            self.catalog
                .modes_in_flight
                .push((thread_id.to_string(), Instant::now()));
            self.catalog.pending_set_modes.push(PendingSetMode {
                peer_id: Some(peer_id),
                thread_id: thread_id.to_string(),
                mode: mode.to_string(),
                previous,
                reverting: false,
            });
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        self.save_mode(thread_id, mode, log)
    }

    pub(super) fn finish_set_mode(&mut self, thread_id: &str, failed: Option<&str>, log: &mut Log) -> Effects {
        let Some(pos) = self
            .catalog
            .pending_set_modes
            .iter()
            .position(|p| p.thread_id == thread_id)
        else {
            return Effects::default();
        };
        let item = self.catalog.pending_set_modes.remove(pos);
        if item.reverting {
            return match failed {
                Some(_) => self.kill_harness_slot(
                    &HarnessKey::Thread(thread_id.to_string()),
                    "it did not take back a mode Lever could not save",
                    log,
                ),
                None => Effects::default(),
            };
        }
        let outcome = match failed {
            Some(message) => error_outcome("harness-error", message),
            None => self.save_mode(thread_id, &item.mode, log),
        };
        let unsaved = outcome
            .reply
            .as_ref()
            .is_some_and(|reply| reply.refusal_code() == Some("storage-error"));
        if unsaved
            && let Some(harness) = self.thread_harness_mut(thread_id)
            && let Some(session_id) = harness.session_for_thread(thread_id).map(str::to_string)
        {
            harness.set_session_mode(thread_id, None, &session_id, &item.previous);
            self.catalog
                .modes_in_flight
                .push((thread_id.to_string(), Instant::now()));
            self.catalog.pending_set_modes.push(PendingSetMode {
                peer_id: None,
                thread_id: thread_id.to_string(),
                mode: item.previous.clone(),
                previous: item.previous.clone(),
                reverting: true,
            });
        }
        Effects {
            broadcasts: outcome.broadcasts,
            replies: item
                .peer_id
                .zip(outcome.reply)
                .map(|(peer_id, message)| PeerReply {
                    peer_id,
                    message,
                    subscribe: None,
                })
                .into_iter()
                .collect(),
        }
    }

    fn save_mode(&mut self, thread_id: &str, mode: &str, log: &mut Log) -> RequestOutcome {
        if let Err(err) = self.store.set_thread_mode(thread_id, mode, unix_now()) {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        RequestOutcome {
            reply: Some(
                WireReply::ModeSet {
                    thread: thread_id.to_string(),
                    mode: mode.to_string(),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts: vec![thread_updated(
                thread_id,
                ThreadChange {
                    mode: Some(mode.to_string()),
                    ..ThreadChange::default()
                },
            )],
        }
    }

    pub(super) fn handle_set_default_mode(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(mode) = value.get("mode").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a string mode field.");
        };
        if !STARTING_MODES.contains(&mode) {
            return error_outcome("invalid-mode", "New threads start in ask-first or full-access.");
        }
        let default_inst = self.default_instance_id();
        if let Err(outcome) = self.check_mode(default_inst.as_deref(), mode) {
            return outcome;
        }
        let mut next = self.instances.settings.settings().clone();
        next.new_thread.mode = Some(mode.to_string());
        if let Err(err) = self.instances.settings.save(next) {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        if let Err(err) = self.store.set_default_mode(mode) {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        RequestOutcome {
            reply: Some(WireReply::DefaultMode { mode: mode.to_string() }.into()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }
}

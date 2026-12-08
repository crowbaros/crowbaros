//! Peer wire handlers for instance CRUD, secrets, new-thread defaults, and last pick.

use super::super::Service;
use super::super::wire::{RequestOutcome, error_outcome, store_failed, to_wire};
use super::sanitize_snapshot_for_surface;
use crate::keyring::{KeyringError, KeyringStatus};
use crate::log::{Event, Log};
use crate::probe::ProbeRunner;
use crate::settings;
use crowbar_protocol::lever::{
    HarnessInstanceConfig, HarnessKind, InstanceState, LastPick, NewThreadStart, Reply as WireReply, SecretValue,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn keyring_error_outcome(err: KeyringError) -> RequestOutcome {
    match err {
        KeyringError::Locked(msg) => error_outcome("locked", &msg),
        KeyringError::Failed(msg) => error_outcome("keyring-error", &msg),
    }
}

impl Service {
    pub(in super::super) fn handle_instances(&mut self, peer_id: u64, is_person: bool) -> RequestOutcome {
        // Defer reply while a probe is in flight so callers see settled versions.
        if self.instances.probe_runner.as_ref().is_some_and(ProbeRunner::in_flight)
            && self.instances.completed_gen < self.instances.requested_gen
        {
            self.instances
                .pending_checks
                .push((peer_id, is_person, self.instances.requested_gen));
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        let snapshot = if is_person {
            self.instances_snapshot()
        } else {
            sanitize_snapshot_for_surface(self.instances_snapshot())
        };
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instances(snapshot))),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in super::super) fn handle_check_instances(
        &mut self,
        peer_id: u64,
        is_person: bool,
        value: &Value,
    ) -> RequestOutcome {
        let target_id = match value.get("id") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            _ => return error_outcome("invalid-request", "Expected id to be a non-empty string or null."),
        };
        let to_probe: Vec<HarnessInstanceConfig> = match target_id {
            Some(id) => match self.instance_config(id) {
                Some(inst) => vec![inst.clone()],
                None => return error_outcome("no-instance", &format!("There is no harness instance '{id}'.")),
            },
            None => self.instances.settings.settings().instances.clone(),
        };
        if let Some(runner) = self.instances.probe_runner.as_mut() {
            let generation = runner.request_probe(to_probe);
            self.instances.requested_gen = generation;
            self.instances.pending_checks.push((peer_id, is_person, generation));
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts: Vec::new(),
            };
        }
        let snapshot = if is_person {
            self.instances_snapshot()
        } else {
            sanitize_snapshot_for_surface(self.instances_snapshot())
        };
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instances(snapshot))),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    /// Immediately reflects a successful keyring write or deletion in cached
    /// probe state so callers and broadcasts stay accurate while the
    /// background probe catches up.
    pub(in super::super) fn apply_unlocked_secret_probe(&mut self, id: &str, added: &[String], removed: Option<&str>) {
        let Some(inst) = self.instance_config(id).cloned() else {
            return;
        };
        let Some(probe) = self.instances.probed.get_mut(id) else {
            return;
        };
        let was_locked = probe.keyring_locked;
        probe.keyring_locked = false;
        probe.keyring_probed = true;
        if let Some(removed_key) = removed {
            probe.sensitive_env_set.retain(|k| k != removed_key);
        }
        for k in added {
            if !probe.sensitive_env_set.contains(k) {
                probe.sensitive_env_set.push(k.clone());
            }
        }
        if probe.state == InstanceState::Locked && inst.enabled {
            probe.state = match inst.kind {
                HarnessKind::Acp => InstanceState::Ready,
                HarnessKind::OpenCode | HarnessKind::ClaudeCode => {
                    if probe.signed_in_as.is_some()
                        || crate::probe::sensitive_env_implies_signin(inst.kind, &probe.sensitive_env_set)
                    {
                        InstanceState::SignedIn
                    } else {
                        InstanceState::NotSignedIn
                    }
                }
            };
            probe.state_detail = None;
        }
        if was_locked {
            self.resume_deferred_discovery_for(id);
        }
    }

    pub(in super::super) fn handle_add_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(raw) = value.get("instance") else {
            return error_outcome("invalid-request", "Expected an instance object.");
        };
        let mut inst: HarnessInstanceConfig = match serde_json::from_value(raw.clone()) {
            Ok(i) => settings::normalize_instance(i),
            Err(e) => return error_outcome("invalid-request", &format!("Invalid harness instance: {e}")),
        };
        let secrets: BTreeMap<String, SecretValue> = match value.get("secrets") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(raw_secrets) => match serde_json::from_value(raw_secrets.clone()) {
                Ok(map) => map,
                Err(_) => return error_outcome("invalid-request", "Expected secrets to be an object of strings."),
            },
        };
        for (k, v) in &secrets {
            if !settings::is_valid_env_name(k) {
                return error_outcome(
                    "invalid-request",
                    &format!("Invalid sensitive environment variable name {k:?}."),
                );
            }
            if v.as_str().is_empty() || v.as_str().contains('\0') {
                return error_outcome(
                    "invalid-request",
                    &format!("Invalid sensitive environment variable value for '{k}'."),
                );
            }
            inst.env.remove(k);
            if !inst.sensitive_env.contains(k) {
                inst.sensitive_env.push(k.clone());
            }
        }
        if let Err(err) = settings::validate_instance(&inst) {
            return error_outcome("invalid-request", &err);
        }
        let prev = self.instances.settings.settings().clone();
        if prev.instance(&inst.id).is_some() {
            return error_outcome(
                "already-exists",
                &format!("A harness instance with ID '{}' already exists.", inst.id),
            );
        }
        let id = inst.id.clone();
        let mut stored_keys: Vec<String> = Vec::new();
        for (k, v) in &secrets {
            if let Err(err) = self.instances.keyring.set(&id, k, v) {
                for done in &stored_keys {
                    let _ = self.instances.keyring.remove(&id, done);
                }
                return keyring_error_outcome(err);
            }
            stored_keys.push(k.clone());
        }
        let mut next = prev.clone();
        next.instances.push(inst);
        if let Err(err) = self.instances.settings.save(next) {
            for done in &stored_keys {
                let _ = self.instances.keyring.remove(&id, done);
            }
            return error_outcome("storage-error", &err);
        }
        let _ = log.write(Event::Harness, &format!("added harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, false, log);
        if !stored_keys.is_empty() {
            self.apply_unlocked_secret_probe(&id, &stored_keys, None);
        }
        self.pending_peer_replies.extend(effects.replies);
        let Some(cfg) = self.instance_config(&id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_update_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(raw) = value.get("instance") else {
            return error_outcome("invalid-request", "Expected an instance object.");
        };
        let mut inst: HarnessInstanceConfig = match serde_json::from_value(raw.clone()) {
            Ok(i) => settings::normalize_instance(i),
            Err(e) => return error_outcome("invalid-request", &format!("Invalid harness instance: {e}")),
        };
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == inst.id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{}'.", inst.id));
        };
        if settings::is_builtin(&inst.id) && prev.instances[pos].kind != inst.kind {
            return error_outcome(
                "invalid-request",
                &format!("Cannot change the kind of built-in harness instance '{}'.", inst.id),
            );
        }
        // Preserve saved sensitive_env across edits so stale snapshots or clients cannot accidentally drop keyring keys.
        inst.sensitive_env = prev.instances[pos].sensitive_env.clone();
        if let Err(err) = settings::validate_instance(&inst) {
            return error_outcome("invalid-request", &err);
        }
        let id = inst.id.clone();
        let mut next = prev.clone();
        next.instances[pos] = inst;
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome("storage-error", &err);
        }
        let _ = log.write(Event::Harness, &format!("updated harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, false, log);
        self.pending_peer_replies.extend(effects.replies);
        let Some(cfg) = self.instance_config(&id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_remove_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(id) = value.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string id field.");
        };
        if settings::is_builtin(id) {
            return error_outcome(
                "refused",
                "Built-in harness instances cannot be removed. Switch it off or reset it instead.",
            );
        }
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{id}'."));
        };
        let has_sensitive = !prev.instances[pos].sensitive_env.is_empty();
        if has_sensitive
            && let KeyringStatus::Locked(msg) = self.instances.keyring.status(id, &prev.instances[pos].sensitive_env)
        {
            return error_outcome("locked", &msg);
        }
        let mut next = prev.clone();
        next.instances.remove(pos);
        if next.new_thread.instance.as_deref() == Some(id) {
            next.new_thread.instance = None;
            next.new_thread.model = None;
            next.new_thread.effort = None;
        }
        if next.titles.instance.as_deref() == Some(id) {
            next.titles = Default::default();
        }
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome("storage-error", &err);
        }
        if has_sensitive && let Err(err) = self.instances.keyring.remove_instance(id) {
            let _ = self.instances.settings.save(prev);
            return keyring_error_outcome(err);
        }
        let _ = log.write(Event::Harness, &format!("removed harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, false, log);
        self.pending_peer_replies.extend(effects.replies);
        RequestOutcome {
            reply: Some(json!({ "reply": "ok" })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_reset_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(id) = value.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string id field.");
        };
        let Some(default_cfg) = settings::builtin_default(id) else {
            return error_outcome(
                "invalid-request",
                &format!("Only built-in harness instances can be reset ('{id}' is not built in)."),
            );
        };
        let prev = self.instances.settings.settings().clone();
        let prev_sensitive = prev.instance(id).map(|i| i.sensitive_env.clone()).unwrap_or_default();
        if !prev_sensitive.is_empty()
            && let KeyringStatus::Locked(msg) = self.instances.keyring.status(id, &prev_sensitive)
        {
            return error_outcome("locked", &msg);
        }
        let mut next = prev.clone();
        if let Some(pos) = next.instances.iter().position(|i| i.id == id) {
            next.instances[pos] = default_cfg;
        } else {
            next.instances.push(default_cfg);
        }
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome("storage-error", &err);
        }
        if !prev_sensitive.is_empty()
            && let Err(err) = self.instances.keyring.remove_instance(id)
        {
            let _ = self.instances.settings.save(prev);
            return keyring_error_outcome(err);
        }
        let _ = log.write(Event::Harness, &format!("reset built-in harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, false, log);
        self.pending_peer_replies.extend(effects.replies);
        let Some(cfg) = self.instance_config(id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_set_instance_secret(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(instance_id) = value.get("instance").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string instance field.");
        };
        let Some(name) = value.get("name").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a string name field.");
        };
        if !settings::is_valid_env_name(name) {
            return error_outcome(
                "invalid-request",
                &format!("Invalid sensitive environment variable name {name:?}."),
            );
        }
        let Some(raw_val) = value.get("value").and_then(Value::as_str) else {
            return error_outcome("invalid-request", "Expected a string value field.");
        };
        if raw_val.is_empty() || raw_val.contains('\0') {
            return error_outcome(
                "invalid-request",
                &format!("Enter a non-empty value for sensitive variable '{name}'."),
            );
        }
        let secret = SecretValue::new(raw_val);
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == instance_id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{instance_id}'."));
        };
        let was_declared = prev.instances[pos].sensitive_env.iter().any(|k| k == name);
        if let Err(err) = self.instances.keyring.set(instance_id, name, &secret) {
            return keyring_error_outcome(err);
        }
        drop(secret);

        let mut next = prev.clone();
        next.instances[pos].env.remove(name);
        if !next.instances[pos].sensitive_env.iter().any(|k| k == name) {
            next.instances[pos].sensitive_env.push(name.to_string());
        }
        if let Err(err) = self.instances.settings.save(next) {
            if !was_declared {
                let _ = self.instances.keyring.remove(instance_id, name);
            }
            return error_outcome("storage-error", &err);
        }
        let _ = log.write(
            Event::Harness,
            &format!("saved sensitive environment variable '{name}' for harness instance '{instance_id}'"),
        );

        let mut effects = self.apply_settings_diff(&prev, false, log);
        // Mark slots stale even on secret rotation (when apply_settings_diff sees no config diff) so new processes read it.
        self.mark_instance_slots_stale(instance_id, log);
        self.catalog.clear_instance_catalog(instance_id);
        self.apply_unlocked_secret_probe(instance_id, &[name.to_string()], None);
        self.pending_peer_replies.extend(effects.replies);
        effects.broadcasts = vec![self.instances_broadcast()];
        let Some(cfg) = self.instance_config(instance_id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{instance_id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_remove_instance_secret(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(instance_id) = value.get("instance").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string instance field.");
        };
        let Some(name) = value.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty string name field.");
        };
        if !settings::is_valid_env_name(name) {
            return error_outcome(
                "invalid-request",
                &format!("Invalid sensitive environment variable name {name:?}."),
            );
        }
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == instance_id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{instance_id}'."));
        };
        if let KeyringStatus::Locked(msg) = self.instances.keyring.status(instance_id, &[name.to_string()]) {
            return error_outcome("locked", &msg);
        }
        let mut next = prev.clone();
        next.instances[pos].sensitive_env.retain(|k| k != name);
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome("storage-error", &err);
        }
        if let Err(err) = self.instances.keyring.remove(instance_id, name) {
            let _ = self.instances.settings.save(prev);
            return keyring_error_outcome(err);
        }
        let _ = log.write(
            Event::Harness,
            &format!("removed sensitive environment variable '{name}' from harness instance '{instance_id}'"),
        );

        let effects = self.apply_settings_diff(&prev, false, log);
        self.mark_instance_slots_stale(instance_id, log);
        self.catalog.clear_instance_catalog(instance_id);
        self.apply_unlocked_secret_probe(instance_id, &[], Some(name));
        self.pending_peer_replies.extend(effects.replies);
        let Some(cfg) = self.instance_config(instance_id) else {
            return error_outcome("no-instance", &format!("There is no harness instance '{instance_id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_set_new_thread(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error() {
            return outcome;
        }
        let Some(raw) = value.get("new_thread") else {
            return error_outcome("invalid-request", "Expected a new_thread object.");
        };
        let mut nt: NewThreadStart = match serde_json::from_value(raw.clone()) {
            Ok(v) => v,
            Err(e) => return error_outcome("invalid-request", &format!("Invalid new_thread settings: {e}")),
        };
        nt.instance = nt.instance.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        nt.model = nt.model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        nt.effort = nt.effort.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        nt.mode = nt.mode.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Err(err) = settings::validate_new_thread(&nt) {
            return error_outcome("invalid-request", &err);
        }
        let prev = self.instances.settings.settings().clone();
        if let Some(ref inst_id) = nt.instance
            && prev.instance(inst_id).is_none()
        {
            return error_outcome("no-instance", &format!("There is no harness instance '{inst_id}'."));
        }
        let mut next = prev.clone();
        next.new_thread = nt.clone();
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome("storage-error", &err);
        }
        let effective_mode = nt.mode.as_deref().unwrap_or(crate::harness::STARTING_MODE);
        if let Err(err) = self.store.set_default_mode(effective_mode) {
            store_failed(log, &err);
        }
        let _ = log.write(Event::Harness, "updated new-thread start settings");
        RequestOutcome {
            reply: Some(to_wire(&WireReply::NewThread { new_thread: nt })),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_set_last_pick(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(raw) = value.get("last_pick") else {
            return error_outcome("invalid-request", "Expected a last_pick object.");
        };
        let mut pick: LastPick = match serde_json::from_value(raw.clone()) {
            Ok(v) => v,
            Err(e) => return error_outcome("invalid-request", &format!("Invalid last_pick: {e}")),
        };
        pick.instance = pick.instance.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        pick.model = pick.model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        pick.effort = pick.effort.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(ref inst_id) = pick.instance
            && !settings::is_valid_instance_id(inst_id)
        {
            return error_outcome("invalid-request", &format!("Invalid harness instance ID '{inst_id}'."));
        }
        if pick.model.as_deref().is_some_and(|m| m.chars().any(char::is_control)) {
            return error_outcome("invalid-request", "Invalid Model ID.");
        }
        if pick.effort.as_deref().is_some_and(|e| e.chars().any(char::is_control)) {
            return error_outcome("invalid-request", "Invalid effort.");
        }
        if pick.model.is_none() {
            pick.effort = None;
        } else if pick.instance.is_none() {
            pick.instance = self.default_instance_id();
        }
        if let Err(err) = self.store.set_last_pick(&pick) {
            store_failed(log, &err);
            return error_outcome("storage-error", &err);
        }
        self.instances.last_pick = pick.clone();
        RequestOutcome {
            reply: Some(to_wire(&WireReply::LastPick { last_pick: pick })),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }
}

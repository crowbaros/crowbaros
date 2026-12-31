//! Peer wire handlers for instance CRUD, secrets, new-thread defaults, and last pick.

use super::super::Service;
use super::super::wire::{RequestOutcome, error_outcome, ok_reply, store_failed};
use super::{SettingsChange, sanitize_snapshot_for_surface};
use crate::factory;
use crate::keyring::{KeyringError, KeyringStatus};
use crate::log::{Event, Log};
use crate::settings;
use crowbar_protocol::lever::{
    DelegationSettings, ErrorCode, HarnessInstanceConfig, InstanceState, LastPick, NewThreadStart, ProjectDelegation,
    Reply as WireReply, SecretValue,
};
use std::collections::BTreeMap;

fn settings_changed() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "Harness settings changed. Check the current settings before trying again.",
    )
}

fn keyring_error_outcome(err: KeyringError) -> RequestOutcome {
    match err {
        KeyringError::Locked(msg) => error_outcome(ErrorCode::Locked, &msg),
        KeyringError::Failed(msg) => error_outcome(ErrorCode::KeyringError, &msg),
    }
}

impl Service {
    pub(in super::super) fn handle_instances(&mut self, peer_id: u64, is_person: bool) -> RequestOutcome {
        // Defer reply while a probe is in flight so callers see settled versions.
        if self.instances.checking() {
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
            reply: Some(WireReply::Instances(snapshot).into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in super::super) fn handle_check_instances(
        &mut self,
        peer_id: u64,
        is_person: bool,
        target_id: Option<&str>,
    ) -> RequestOutcome {
        let to_probe = match self.instances_for_query(target_id) {
            Ok(instances) => instances.to_vec(),
            Err(outcome) => return outcome,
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
            reply: Some(WireReply::Instances(snapshot).into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in super::super) fn note_launch_unlock(&mut self, id: &str, log: &mut Log) {
        if self.instances.probe_of(id).is_some_and(|probe| probe.keyring_locked) {
            self.apply_unlocked_secret_probe(id, &[], None, log);
            self.request_keyring_probe();
        }
    }

    /// Immediately reflects a successful keyring write or deletion in cached
    /// probe state so callers and broadcasts stay accurate while the
    /// background probe catches up.
    fn apply_unlocked_secret_probe(&mut self, id: &str, added: &[String], removed: Option<&str>, log: &mut Log) {
        let Some(inst) = self.instance_config(id).cloned() else {
            return;
        };
        let Some(probe) = self.instances.probed.get_mut(id) else {
            return;
        };
        let was_locked = probe.keyring_locked;
        probe.keyring_locked = false;
        if let Some(removed_key) = removed {
            probe.sensitive_env_set.retain(|k| k != removed_key);
        }
        for k in added {
            if !probe.sensitive_env_set.contains(k) {
                probe.sensitive_env_set.push(k.clone());
            }
        }
        if probe.state == InstanceState::Locked && inst.enabled {
            probe.state = if !factory::describe(inst.kind).tracks_signin {
                InstanceState::Ready
            } else if probe.signed_in_as.is_some()
                || !super::checks_sign_in(&inst)
                    && crate::probe::sensitive_env_implies_signin(inst.kind, &probe.sensitive_env_set)
            {
                InstanceState::SignedIn
            } else {
                InstanceState::NotSignedIn
            };
            probe.state_detail = None;
        }
        if was_locked {
            let settings_probe_queued = !added.is_empty() || removed.is_some();
            if self.instances.mark_sign_in_check(&inst)
                && !settings_probe_queued
                && let Some(runner) = self.instances.probe_runner.as_mut()
            {
                self.instances.requested_gen = runner.request_probe(vec![inst]);
            }
            self.resume_deferred_discovery_for(id);
            self.rearm_threads_for_runnable_instances(log);
        }
    }

    pub(in super::super) fn handle_add_instance(
        &mut self,
        instance: HarnessInstanceConfig,
        secrets: BTreeMap<String, SecretValue>,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut inst = settings::normalize_instance(instance);
        for (k, v) in &secrets {
            if !settings::is_valid_env_name(k) {
                return error_outcome(
                    ErrorCode::InvalidRequest,
                    &format!("Invalid sensitive environment variable name {k:?}."),
                );
            }
            if v.as_str().is_empty() || v.as_str().contains('\0') {
                return error_outcome(
                    ErrorCode::InvalidRequest,
                    &format!("Invalid sensitive environment variable value for '{k}'."),
                );
            }
            inst.env.remove(k);
            if !inst.sensitive_env.contains(k) {
                inst.sensitive_env.push(k.clone());
            }
        }
        if let Err(err) = settings::validate_instance(&inst) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let prev = self.instances.settings.settings().clone();
        if prev.instance(&inst.id).is_some() {
            return error_outcome(
                ErrorCode::AlreadyExists,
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
            return error_outcome(ErrorCode::StorageError, &err);
        }
        let _ = log.write(Event::Harness, &format!("added harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, SettingsChange::Edit, log);
        if !stored_keys.is_empty() {
            self.apply_unlocked_secret_probe(&id, &stored_keys, None, log);
        }
        self.reply_later_all(effects.replies);
        let Some(cfg) = self.instance_config(&id) else {
            return error_outcome(ErrorCode::NoInstance, &format!("There is no harness instance '{id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(WireReply::Instance { instance: status }.into()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_instance_revision(&mut self, instance: &HarnessInstanceConfig) -> RequestOutcome {
        if let Some(outcome) = self.refuse_if_settings_error(true) {
            return outcome;
        }
        let Some(revision) = self.instances.settings.instance_revision(instance) else {
            return settings_changed();
        };
        RequestOutcome {
            reply: Some(WireReply::InstanceRevision { revision }.into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }

    pub(in super::super) fn handle_update_instance(
        &mut self,
        instance: HarnessInstanceConfig,
        revision: Option<&str>,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut inst = settings::normalize_instance(instance);
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == inst.id) else {
            return error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{}'.", inst.id),
            );
        };
        if revision.is_some_and(|rev| !self.instances.settings.matches_revision(&inst.id, rev)) {
            return settings_changed();
        }
        if settings::is_builtin(&prev.instances[pos]) && prev.instances[pos].kind != inst.kind {
            return error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Cannot change the kind of built-in harness instance '{}'.", inst.id),
            );
        }
        // Preserve saved sensitive_env across edits so stale snapshots or clients cannot accidentally drop keyring keys.
        inst.sensitive_env.clone_from(&prev.instances[pos].sensitive_env);
        if let Err(err) = settings::validate_instance(&inst) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let id = inst.id.clone();
        let mut next = prev.clone();
        next.instances[pos] = inst;
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        let _ = log.write(Event::Harness, &format!("updated harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, SettingsChange::Edit, log);
        self.reply_later_all(effects.replies);
        let Some(cfg) = self.instance_config(&id) else {
            return error_outcome(ErrorCode::NoInstance, &format!("There is no harness instance '{id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(WireReply::Instance { instance: status }.into()),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_remove_instance(&mut self, id: &str, log: &mut Log) -> RequestOutcome {
        if self.instance_config(id).is_some_and(settings::is_builtin) {
            return error_outcome(
                ErrorCode::Refused,
                "Built-in harness instances cannot be removed. Switch it off or reset it instead.",
            );
        }
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == id) else {
            return error_outcome(ErrorCode::NoInstance, &format!("There is no harness instance '{id}'."));
        };
        let has_sensitive = !prev.instances[pos].sensitive_env.is_empty();
        if has_sensitive
            && let KeyringStatus::Locked(msg) = self.instances.keyring.status(id, &prev.instances[pos].sensitive_env)
        {
            return error_outcome(ErrorCode::Locked, &msg);
        }
        let mut next = prev.clone();
        next.instances.remove(pos);
        for project in &mut next.project_delegation {
            project.allowed.remove(id);
        }
        next.new_thread.remembered_modes.remove(id);
        if next.new_thread.instance.as_deref() == Some(id) {
            if next.new_thread.access_for(id).is_some() {
                next.new_thread.mode = None;
            }
            next.new_thread.instance = None;
            next.new_thread.model = None;
            next.new_thread.effort = None;
            next.new_thread.switches.clear();
        }
        if next.titles.instance.as_deref() == Some(id) {
            next.titles = Default::default();
        }
        next.turn_off_missing_targets();
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        if has_sensitive && let Err(err) = self.instances.keyring.remove_instance(id) {
            let _ = self.instances.settings.save(prev);
            return keyring_error_outcome(err);
        }
        let _ = log.write(Event::Harness, &format!("removed harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, SettingsChange::Edit, log);
        self.reply_later_all(effects.replies);
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_reset_instance(&mut self, id: &str, log: &mut Log) -> RequestOutcome {
        let Some(default_cfg) = self.instance_config(id).and_then(settings::builtin_default) else {
            return error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Only built-in harness instances can be reset ('{id}' is not built in)."),
            );
        };
        let prev = self.instances.settings.settings().clone();
        let prev_sensitive = prev.instance(id).map_or_default(|i| i.sensitive_env.clone());
        if !prev_sensitive.is_empty()
            && let KeyringStatus::Locked(msg) = self.instances.keyring.status(id, &prev_sensitive)
        {
            return error_outcome(ErrorCode::Locked, &msg);
        }
        let mut next = prev.clone();
        if let Some(pos) = next.instances.iter().position(|i| i.id == id) {
            next.new_thread.remembered_modes.remove(id);
            next.instances[pos] = default_cfg;
        } else {
            next.instances.push(default_cfg);
        }
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        if !prev_sensitive.is_empty()
            && let Err(err) = self.instances.keyring.remove_instance(id)
        {
            let _ = self.instances.settings.save(prev);
            return keyring_error_outcome(err);
        }
        let _ = log.write(Event::Harness, &format!("reset built-in harness instance '{id}'"));
        let effects = self.apply_settings_diff(&prev, SettingsChange::Edit, log);
        self.reply_later_all(effects.replies);
        let Some(cfg) = self.instance_config(id) else {
            return error_outcome(ErrorCode::NoInstance, &format!("There is no harness instance '{id}'."));
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(WireReply::Instance { instance: status }.into()),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_set_instance_secret(
        &mut self,
        instance_id: &str,
        name: &str,
        secret: SecretValue,
        log: &mut Log,
    ) -> RequestOutcome {
        if secret.as_str().is_empty() || secret.as_str().contains('\0') {
            return error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Enter a non-empty value for sensitive variable '{name}'."),
            );
        }
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == instance_id) else {
            return error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{instance_id}'."),
            );
        };
        let was_declared = prev.instances[pos].sensitive_env.iter().any(|k| k == name);
        if let Err(err) = self.instances.keyring.set(instance_id, name, &secret) {
            return keyring_error_outcome(err);
        }
        drop(secret);

        if !was_declared {
            let mut next = prev.clone();
            next.instances[pos].env.remove(name);
            next.instances[pos].sensitive_env.push(name.to_string());
            if let Err(err) = self.instances.settings.save(next) {
                let _ = self.instances.keyring.remove(instance_id, name);
                return error_outcome(ErrorCode::StorageError, &err);
            }
        }
        let _ = log.write(
            Event::Harness,
            &format!("saved sensitive environment variable '{name}' for harness instance '{instance_id}'"),
        );

        let mut effects = self.apply_settings_diff(&prev, SettingsChange::Secret(instance_id), log);
        self.apply_unlocked_secret_probe(instance_id, &[name.to_string()], None, log);
        self.reply_later_all(effects.replies);
        effects.broadcasts = vec![self.instances_broadcast()];
        let Some(cfg) = self.instance_config(instance_id) else {
            return error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{instance_id}'."),
            );
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(WireReply::Instance { instance: status }.into()),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(in super::super) fn handle_remove_instance_secret(
        &mut self,
        instance_id: &str,
        name: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        if !settings::is_valid_env_name(name) {
            return error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Invalid sensitive environment variable name {name:?}."),
            );
        }
        let prev = self.instances.settings.settings().clone();
        let Some(pos) = prev.instances.iter().position(|i| i.id == instance_id) else {
            return error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{instance_id}'."),
            );
        };
        if let KeyringStatus::Locked(msg) = self.instances.keyring.status(instance_id, &[name.to_string()]) {
            return error_outcome(ErrorCode::Locked, &msg);
        }
        let mut next = prev.clone();
        next.instances[pos].sensitive_env.retain(|k| k != name);
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        if let Err(err) = self.instances.keyring.remove(instance_id, name) {
            let _ = self.instances.settings.save(prev);
            return keyring_error_outcome(err);
        }
        let _ = log.write(
            Event::Harness,
            &format!("removed sensitive environment variable '{name}' from harness instance '{instance_id}'"),
        );

        let effects = self.apply_settings_diff(&prev, SettingsChange::Edit, log);
        self.apply_unlocked_secret_probe(instance_id, &[], Some(name), log);
        self.reply_later_all(effects.replies);
        let Some(cfg) = self.instance_config(instance_id) else {
            return error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{instance_id}'."),
            );
        };
        let status = self.instance_status(cfg);
        RequestOutcome {
            reply: Some(WireReply::Instance { instance: status }.into()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_set_project_delegation(
        &mut self,
        peer_id: u64,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(err) = settings::validate_projects(&projects) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let revision = self.instances.settings.project_revision();
        if projects
            .iter()
            .any(|rule| !expected.iter().any(|old| old.folder == rule.folder))
        {
            if let Err(outcome) = self.check_project_change(&expected, &projects) {
                return outcome;
            }
            return self.check_project_folders(
                peer_id,
                super::ProjectCheck::Save {
                    revision,
                    expected,
                    projects,
                },
            );
        }
        self.save_project_delegation(revision, expected, projects, true, log)
    }

    fn check_project_change(
        &self,
        expected: &[ProjectDelegation],
        projects: &[ProjectDelegation],
    ) -> Result<(), RequestOutcome> {
        if let Some(error) = self.refuse_if_settings_error(true) {
            return Err(error);
        }
        let settings = &self.instances.settings;
        let current = settings.settings();
        if current.project_delegation != expected || !settings.backing_file_unchanged() {
            return Err(settings_changed());
        }
        if projects
            .iter()
            .any(|rule| rule.allowed.iter().any(|id| current.instance(id).is_none()))
        {
            return Err(error_outcome(
                ErrorCode::NoInstance,
                "Choose a configured harness instance.",
            ));
        }
        Ok(())
    }

    pub(in super::super) fn save_project_delegation(
        &mut self,
        revision: u64,
        expected: Vec<ProjectDelegation>,
        projects: Vec<ProjectDelegation>,
        folders_available: bool,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(outcome) = self.check_project_change(&expected, &projects) {
            return outcome;
        }
        if self.instances.settings.project_revision() != revision {
            return settings_changed();
        }
        if !folders_available {
            return error_outcome(
                ErrorCode::ProjectError,
                "Lever could not verify the folder. Check that it exists and try again.",
            );
        }
        let settings = &mut self.instances.settings;
        let current = settings.settings();
        let mut next = current.clone();
        next.project_delegation = projects;
        if let Err(err) = settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        let _ = log.write(Event::Harness, "updated project delegation settings");
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_set_copy_retention(
        &mut self,
        request: crowbar_protocol::lever::SetCopyRetention,
    ) -> RequestOutcome {
        if let Some(error) = self.refuse_if_settings_error(true) {
            return error;
        }
        if self.instances.settings().copy_retention != request.expected || !self.settings_file_unchanged() {
            return error_outcome(ErrorCode::Refused, "Copy settings changed. Refresh and choose again.");
        }
        if request.expected == request.retention {
            return RequestOutcome {
                reply: Some(ok_reply()),
                ..Default::default()
            };
        }
        let mut next = self.instances.settings().clone();
        next.copy_retention = request.retention;
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            broadcasts: vec![self.instances_broadcast()],
            ..Default::default()
        }
    }

    pub(in super::super) fn handle_set_delegation(
        &mut self,
        expected: DelegationSettings,
        delegation: DelegationSettings,
        log: &mut Log,
    ) -> RequestOutcome {
        let settings = &mut self.instances.settings;
        if settings.settings().delegation != expected || !settings.backing_file_unchanged() {
            return settings_changed();
        }
        if let Err(err) = settings::validate_delegation(&delegation) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let mut next = settings.settings().clone();
        if delegation
            .disabled
            .symmetric_difference(&expected.disabled)
            .any(|id| next.instance(id).is_none())
        {
            return error_outcome(ErrorCode::NoInstance, "Choose a configured harness instance.");
        }
        next.delegation = delegation;
        if let Err(err) = settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.apply_project_budgets();
        let _ = log.write(Event::Harness, "updated delegation settings");
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(in super::super) fn handle_set_new_thread(&mut self, mut nt: NewThreadStart, log: &mut Log) -> RequestOutcome {
        nt.instance = nt.instance.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        nt.model = nt.model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        nt.effort = nt.effort.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        nt.mode = nt.mode.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Err(err) = settings::validate_new_thread(&nt) {
            return error_outcome(ErrorCode::InvalidRequest, &err);
        }
        let prev = self.instances.settings.settings().clone();
        if let Some(ref inst_id) = nt.instance
            && prev.instance(inst_id).is_none()
        {
            return error_outcome(
                ErrorCode::NoInstance,
                &format!("There is no harness instance '{inst_id}'."),
            );
        }
        let mut next = prev.clone();
        if let Some(instance) = nt.instance.as_deref().and_then(|id| next.instance(id))
            && nt
                .mode
                .as_deref()
                .is_some_and(|mode| !instance.kind.permits_mode(instance.kind.starting_mode(mode)))
        {
            return error_outcome(
                ErrorCode::InvalidMode,
                "Choose a starting mode available on the harness.",
            );
        }
        for (id, mode) in &nt.remembered_modes {
            let Some(instance) = next.instance(id) else {
                return error_outcome(ErrorCode::NoInstance, "Choose a harness in Lever Settings.");
            };
            if crowbar_protocol::lever::is_auto_mode(mode)
                || !crowbar_protocol::lever::is_known_mode(mode)
                || !instance.kind.permits_mode(mode)
                || instance.kind.configured_access() != crowbar_protocol::lever::AccessMode::parse(mode).is_some()
            {
                return error_outcome(
                    ErrorCode::InvalidMode,
                    "Choose access offered by this harness instance.",
                );
            }
        }
        next.new_thread = nt.clone();
        if let Err(err) = self.instances.settings.save(next) {
            return error_outcome(ErrorCode::StorageError, &err);
        }
        if let Err(err) = self.store.set_default_mode(nt.mode.as_deref()) {
            store_failed(log, &err);
        }
        let _ = log.write(Event::Harness, "updated new-thread start settings");
        RequestOutcome {
            reply: Some(WireReply::NewThread { new_thread: nt }.into()),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    /// Persists the person's last pick (instance, model, effort) to SQLite.
    pub(in super::super) fn update_last_pick(
        &mut self,
        instance: Option<&str>,
        model: Option<&str>,
        effort: Option<Option<&str>>,
        log: &mut Log,
    ) {
        let mut next = self.instances.last_pick.clone();
        if let Some(inst) = instance
            && next.instance.as_deref() != Some(inst)
        {
            next.instance = Some(inst.to_string());
            next.model = None;
            next.effort = None;
        }
        if let Some(m) = model
            && next.model.as_deref() != Some(m)
        {
            next.model = Some(m.to_string());
            next.effort = None;
        }
        if let Some(e) = effort {
            next.effort = e.map(str::to_string);
        }
        if next != self.instances.last_pick {
            self.instances.last_pick = next.clone();
            if let Err(err) = self.store.set_last_pick(&next) {
                store_failed(log, &err);
            }
        }
    }

    pub(in super::super) fn handle_set_last_pick(&mut self, mut pick: LastPick, log: &mut Log) -> RequestOutcome {
        pick.instance = pick.instance.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        pick.model = pick.model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        pick.effort = pick.effort.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(ref inst_id) = pick.instance
            && !settings::is_valid_instance_id(inst_id)
        {
            return error_outcome(
                ErrorCode::InvalidRequest,
                &format!("Invalid harness instance ID '{inst_id}'."),
            );
        }
        if pick.model.as_deref().is_some_and(|m| m.chars().any(char::is_control)) {
            return error_outcome(ErrorCode::InvalidRequest, "Invalid Model ID.");
        }
        if pick.effort.as_deref().is_some_and(|e| e.chars().any(char::is_control)) {
            return error_outcome(ErrorCode::InvalidRequest, "Invalid effort.");
        }
        if pick.model.is_none() {
            pick.effort = None;
        } else if pick.instance.is_none() {
            pick.instance = self.default_instance_id();
        }
        if let Err(err) = self.store.set_last_pick(&pick) {
            store_failed(log, &err);
            return error_outcome(ErrorCode::StorageError, &err);
        }
        self.instances.last_pick = pick.clone();
        RequestOutcome {
            reply: Some(WireReply::LastPick { last_pick: pick }.into()),
            subscribe: None,
            broadcasts: Vec::new(),
        }
    }
}

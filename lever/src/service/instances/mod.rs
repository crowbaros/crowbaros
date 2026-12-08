//! Harness instance management: settings file loading/watching, instance
//! probing, per-instance resolution and refusals, last-pick persistence, and
//! Lever's instance-management wire operations (ADR 0062).

mod ops;
mod resolve;

use super::wire::{ACTIVITY, Broadcast, Effects, PeerReply, ReplyFrame, error_reply, store_failed, to_wire};
use super::{HarnessKey, Service};
use crate::keyring::{KEYRING_LOCKED_DETAIL, Keyring, KeyringSignal};
use crate::log::{Event, Log};
use crate::probe::{InstanceProber, KeyringProbe, ProbeBatchResults, ProbeResult, ProbeRunner};
use crate::settings::{self, LeverSettings, ReloadOutcome, SettingsManager};
use crowbar_protocol::lever::{
    HarnessInstanceConfig, HarnessKind, InstanceState, InstancesSnapshot, LastPick, Reply as WireReply,
};
use serde_json::Value;
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::sync::Arc;

/// Static prober used by `Service::new` in-process tests where fake harnesses
/// do not correspond to real executable files on disk.
pub(super) struct StaticReadyProber {
    keyring: Arc<dyn Keyring>,
}

impl StaticReadyProber {
    pub(super) fn new(keyring: Arc<dyn Keyring>) -> Self {
        Self { keyring }
    }
}

impl InstanceProber for StaticReadyProber {
    fn probe(&self, instance: &HarnessInstanceConfig) -> ProbeResult {
        let KeyringProbe {
            sensitive_env_set,
            keyring_locked,
            locked_detail,
            keyring_probed,
            local_signin: _,
        } = crate::probe::probe_keyring(instance, self.keyring.as_ref(), true);
        if !instance.enabled {
            return ProbeResult {
                installed: true,
                state: InstanceState::Off,
                version: None,
                signed_in_as: None,
                state_detail: None,
                sensitive_env_set,
                keyring_locked,
                keyring_probed,
            };
        }
        if !instance.sensitive_env.is_empty() && keyring_locked {
            return ProbeResult {
                installed: true,
                state: InstanceState::Locked,
                version: Some("2.4.1".to_string()),
                signed_in_as: None,
                state_detail: locked_detail.or_else(|| Some(KEYRING_LOCKED_DETAIL.to_string())),
                sensitive_env_set: Vec::new(),
                keyring_locked: true,
                keyring_probed,
            };
        }
        let state = match instance.kind {
            HarnessKind::Acp => InstanceState::Ready,
            HarnessKind::OpenCode | HarnessKind::ClaudeCode => InstanceState::SignedIn,
        };
        ProbeResult {
            installed: true,
            state,
            version: Some("2.4.1".to_string()),
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set,
            keyring_locked: false,
            keyring_probed,
        }
    }

    fn probe_keyring_only(&self, instance: &HarnessInstanceConfig) -> KeyringProbe {
        let mut kr = crate::probe::probe_keyring(instance, self.keyring.as_ref(), true);
        if !kr.keyring_locked
            && instance.enabled
            && matches!(instance.kind, HarnessKind::OpenCode | HarnessKind::ClaudeCode)
        {
            kr.local_signin = Some(None);
        }
        kr
    }
}

/// Coordinates Lever's harness instance settings, background version/sign-in
/// probing, keyring access, and persisted `last_pick`.
pub(super) struct InstanceCoordinator {
    pub(super) settings: SettingsManager,
    pub(super) keyring: Arc<dyn Keyring>,
    pub(super) keyring_signal: Option<KeyringSignal>,
    pub(super) last_desktop_locked: bool,
    pub(super) probe_runner: Option<ProbeRunner>,
    pub(super) probed: HashMap<String, ProbeResult>,
    /// Peers waiting for an `instances` or `check-instances` reply once the
    /// probe generation `>= target_gen` finishes: `(peer_id, is_person, target_gen)`.
    pub(super) pending_checks: Vec<(u64, bool, u64)>,
    /// Most recent probe generation completed.
    pub(super) completed_gen: u64,
    /// Latest probe generation requested.
    pub(super) requested_gen: u64,
    /// Probe generation queued for the latest settings change; older in-flight
    /// probe batches must not overwrite newer `probed` entries.
    pub(super) settings_probe_gen: u64,
    /// Last harness instance, Model, and effort picked by the person.
    pub(super) last_pick: LastPick,
    /// Whether this service builds per-instance discoverers dynamically from
    /// settings (true in production and settings-file runs; false when a test
    /// injects a single fake discoverer via `Service::new`).
    pub(super) dynamic_discovery: bool,
}

impl InstanceCoordinator {
    pub(super) fn new(
        settings: SettingsManager,
        prober: Box<dyn InstanceProber>,
        keyring: Arc<dyn Keyring>,
        last_pick: LastPick,
        dynamic_discovery: bool,
        run_initial_probe: bool,
    ) -> Self {
        let mut probed = HashMap::new();
        for inst in &settings.settings().instances {
            probed.insert(inst.id.clone(), prober.quick_probe(inst));
        }
        let mut probe_runner = ProbeRunner::new(prober).ok();
        let mut requested_gen = 0;
        let mut settings_probe_gen = 0;
        if run_initial_probe
            && let Some(runner) = probe_runner.as_mut()
            && !settings.settings().instances.is_empty()
        {
            let sensitive: Vec<HarnessInstanceConfig> = settings
                .settings()
                .instances
                .iter()
                .filter(|i| !i.sensitive_env.is_empty())
                .cloned()
                .collect();
            if !sensitive.is_empty() {
                settings_probe_gen = runner.request_keyring_probe(sensitive);
            }
            requested_gen = runner.request_probe(settings.settings().instances.clone());
            if settings_probe_gen == 0 {
                settings_probe_gen = requested_gen;
            }
        }
        Self {
            settings,
            keyring,
            keyring_signal: None,
            last_desktop_locked: false,
            probe_runner,
            probed,
            pending_checks: Vec::new(),
            completed_gen: 0,
            requested_gen,
            settings_probe_gen,
            last_pick,
            dynamic_discovery,
        }
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        self.pending_checks.retain(|(p, _, _)| *p != peer_id);
    }
}

/// Generic surface-safe settings error message (never discloses the person's
/// home path on the surface socket).
pub(super) const SURFACE_SETTINGS_ERROR: &str =
    "Lever's harness settings file could not be read; keeping last good settings.";

/// Strips person-private fields (`program`, `config_dir`, `args`, `env`,
/// `sensitive_env`, `watch_paths`, `signed_in_as`, `state_detail`,
/// `settings_path`, and path details in `settings_error`) from an
/// `InstancesSnapshot` before sending it over the surface (`crowbar-shell`)
/// socket (ADR 0032 / ADR 0062).
pub(crate) fn sanitize_snapshot_for_surface(mut snapshot: InstancesSnapshot) -> InstancesSnapshot {
    snapshot.settings_path = None;
    if snapshot.settings_error.is_some() {
        snapshot.settings_error = Some(SURFACE_SETTINGS_ERROR.to_string());
    }
    for inst in &mut snapshot.instances {
        inst.config.program.clear();
        inst.config.config_dir = None;
        inst.config.args.clear();
        inst.config.env.clear();
        inst.config.sensitive_env.clear();
        inst.config.watch_paths.clear();
        inst.signed_in_as = None;
        inst.state_detail = None;
        inst.sensitive_env_set.clear();
        inst.keyring_locked = false;
    }
    snapshot
}

/// Sanitizes an `Event::Instances` JSON frame for surface (`!is_person`) peers,
/// failing closed to an empty snapshot if deserialization fails.
pub fn sanitize_instances_event_for_surface(msg: &Value) -> Value {
    let snapshot = match serde_json::from_value(msg.clone()) {
        Ok(crowbar_protocol::lever::Event::Instances(s)) => sanitize_snapshot_for_surface(s),
        _ => InstancesSnapshot::default(),
    };
    to_wire(&crowbar_protocol::lever::Event::Instances(snapshot))
}

impl Service {
    /// Pollable `inotify` descriptor watching `~/.config/crowbaros/lever.json`.
    pub fn settings_watcher_fd(&self) -> Option<RawFd> {
        self.instances.settings.watcher_fd()
    }

    /// Pollable self-pipe descriptor woken when a background instance probe finishes.
    pub fn probe_fd(&self) -> Option<RawFd> {
        self.instances.probe_runner.as_ref().map(ProbeRunner::fd)
    }

    /// Installs the pollable wake signal that fires when the person's keyring
    /// unlocks, locks, or changes.
    pub fn set_keyring_signal(&mut self, signal: KeyringSignal) {
        self.instances.keyring_signal = Some(signal);
    }

    /// Pollable self-pipe descriptor woken when the person's keyring changes.
    pub fn keyring_fd(&self) -> Option<RawFd> {
        self.instances.keyring_signal.as_ref().map(KeyringSignal::fd)
    }

    /// Handles a wake from the keyring watcher: re-probes any instance that
    /// declares `sensitive_env` so locked instances recover automatically at
    /// unlock.
    pub(super) fn keyring_changed(&mut self, log: &mut Log) -> Effects {
        if let Some(sig) = self.instances.keyring_signal.as_ref() {
            sig.drain();
        }
        self.refresh_keyring_instances(log)
    }

    /// Queues a keyring-only background probe (never starting harness
    /// programs) for every instance that declares `sensitive_env`.
    pub(super) fn request_keyring_probe(&mut self) {
        let affected: Vec<HarnessInstanceConfig> = self
            .instances
            .settings
            .settings()
            .instances
            .iter()
            .filter(|inst| !inst.sensitive_env.is_empty())
            .cloned()
            .collect();
        if !affected.is_empty()
            && let Some(runner) = self.instances.probe_runner.as_mut()
        {
            let generation = runner.request_keyring_probe(affected);
            self.instances.requested_gen = generation;
        }
    }

    /// Triggers a keyring status refresh for all instances declaring
    /// `sensitive_env`. Used on Secret Service signals and when Fulcrum
    /// reports the desktop unlocked.
    pub(super) fn refresh_keyring_instances(&mut self, log: &mut Log) -> Effects {
        if self.instances.dynamic_discovery {
            self.request_keyring_probe();
            return Effects::default();
        }
        let affected: Vec<HarnessInstanceConfig> = self
            .instances
            .settings
            .settings()
            .instances
            .iter()
            .filter(|inst| !inst.sensitive_env.is_empty())
            .cloned()
            .collect();
        if affected.is_empty() {
            return Effects::default();
        }
        // Without dynamic_discovery (in-process tests), update synchronously via quick_probe.
        let mut changed = false;
        for inst in &affected {
            if let Some(runner) = self.instances.probe_runner.as_ref() {
                let next = runner.quick_probe(inst);
                if self.instances.probed.get(&inst.id) != Some(&next) {
                    changed = true;
                }
                self.instances.probed.insert(inst.id.clone(), next);
            }
        }
        if changed {
            let _ = log.write(Event::Harness, "updated harness instance states after keyring change");
            Effects {
                broadcasts: vec![self.instances_broadcast()],
                replies: Vec::new(),
            }
        } else {
            Effects::default()
        }
    }

    /// Re-reads Lever's settings file when `inotify` reports a change and
    /// applies any changes without stopping active turns.
    pub(super) fn settings_changed(&mut self, log: &mut Log) -> Effects {
        let prev = self.instances.settings.settings().clone();
        match self.instances.settings.on_watcher_readable() {
            ReloadOutcome::Unchanged => Effects::default(),
            ReloadOutcome::Updated => {
                let _ = log.write(Event::Harness, "reloaded harness settings from file");
                self.apply_settings_diff(&prev, true, log)
            }
            ReloadOutcome::Error(err) => {
                let _ = log.write(Event::Error, &format!("settings reload failed: {err}"));
                Effects {
                    broadcasts: vec![self.instances_broadcast()],
                    replies: Vec::new(),
                }
            }
        }
    }

    /// Collects completed background probe results, updates instance states,
    /// answers any waiting `instances` / `check-instances` peers, and
    /// broadcasts the updated snapshot.
    pub(super) fn probe_ready(&mut self, log: &mut Log) -> Effects {
        let Some(batch) = self.instances.probe_runner.as_mut().and_then(ProbeRunner::take_result) else {
            return Effects::default();
        };
        let mut changed = false;
        let mut unlocked_ids = Vec::new();
        if batch.generation >= self.instances.settings_probe_gen {
            match batch.results {
                ProbeBatchResults::Full(results) => {
                    let current_ids: Vec<String> = self
                        .instances
                        .settings
                        .settings()
                        .instances
                        .iter()
                        .map(|i| i.id.clone())
                        .collect();
                    for (id, res) in results {
                        if current_ids.iter().any(|cur| cur == &id) {
                            let was_locked = self.instances.probed.get(&id).is_some_and(|p| p.keyring_locked);
                            if self.instances.probed.get(&id) != Some(&res) {
                                changed = true;
                            }
                            if was_locked && !res.keyring_locked {
                                unlocked_ids.push(id.clone());
                            }
                            self.instances.probed.insert(id, res);
                        }
                    }
                }
                ProbeBatchResults::KeyringOnly(results) => {
                    for (id, kr) in results {
                        let Some(inst) = self.instance_config(&id).cloned() else {
                            continue;
                        };
                        let was_locked = self.instances.probed.get(&id).is_some_and(|p| p.keyring_locked);
                        if let Some(existing) = self.instances.probed.get_mut(&id) {
                            let prev_entry = existing.clone();
                            existing.keyring_locked = kr.keyring_locked;
                            existing.keyring_probed = kr.keyring_probed;
                            existing.sensitive_env_set = kr.sensitive_env_set;
                            if inst.enabled {
                                if kr.keyring_locked
                                    && !inst.sensitive_env.is_empty()
                                    && !matches!(
                                        existing.state,
                                        InstanceState::NotInstalled
                                            | InstanceState::UnsupportedVersion
                                            | InstanceState::Off
                                    )
                                {
                                    existing.state = InstanceState::Locked;
                                    existing.state_detail =
                                        kr.locked_detail.or_else(|| Some(KEYRING_LOCKED_DETAIL.to_string()));
                                } else if !kr.keyring_locked && existing.state == InstanceState::Locked {
                                    existing.state = match inst.kind {
                                        HarnessKind::Acp => InstanceState::Ready,
                                        HarnessKind::OpenCode | HarnessKind::ClaudeCode => {
                                            if let Some(who) = kr.local_signin.clone() {
                                                if existing.signed_in_as.is_none() {
                                                    existing.signed_in_as = who;
                                                }
                                                InstanceState::SignedIn
                                            } else if existing.signed_in_as.is_some()
                                                || crate::probe::sensitive_env_implies_signin(
                                                    inst.kind,
                                                    &existing.sensitive_env_set,
                                                )
                                            {
                                                InstanceState::SignedIn
                                            } else {
                                                InstanceState::NotSignedIn
                                            }
                                        }
                                    };
                                    existing.state_detail = None;
                                } else if !kr.keyring_locked && existing.state == InstanceState::NotSignedIn {
                                    if let Some(who) = kr.local_signin.clone() {
                                        if existing.signed_in_as.is_none() {
                                            existing.signed_in_as = who;
                                        }
                                        existing.state = InstanceState::SignedIn;
                                    } else if crate::probe::sensitive_env_implies_signin(
                                        inst.kind,
                                        &existing.sensitive_env_set,
                                    ) {
                                        existing.state = InstanceState::SignedIn;
                                    }
                                }
                            }
                            if *existing != prev_entry {
                                changed = true;
                            }
                        }
                        if was_locked && !kr.keyring_locked {
                            unlocked_ids.push(id);
                        }
                    }
                }
            }
        }
        for id in unlocked_ids {
            self.resume_deferred_discovery_for(&id);
        }
        self.instances.completed_gen = self.instances.completed_gen.max(batch.generation);
        let mut replies = Vec::new();
        let mut remaining = Vec::new();
        let snapshot = self.instances_snapshot();
        let person_reply: ReplyFrame = WireReply::Instances(snapshot.clone()).into();
        let surface_reply: ReplyFrame = WireReply::Instances(sanitize_snapshot_for_surface(snapshot.clone())).into();
        for (peer_id, is_person, target_gen) in std::mem::take(&mut self.instances.pending_checks) {
            if self.instances.completed_gen >= target_gen {
                replies.push(PeerReply {
                    peer_id,
                    message: if is_person {
                        person_reply.clone()
                    } else {
                        surface_reply.clone()
                    },
                    subscribe: None,
                });
            } else {
                remaining.push((peer_id, is_person, target_gen));
            }
        }
        self.instances.pending_checks = remaining;
        let broadcasts = if changed {
            let _ = log.write(Event::Harness, "updated harness instance states");
            vec![Broadcast {
                thread_id: ACTIVITY.to_string(),
                message: crowbar_protocol::lever::Event::Instances(snapshot).into(),
            }]
        } else {
            Vec::new()
        };
        Effects { broadcasts, replies }
    }

    /// Applies differences between `prev` and the newly active settings:
    /// idle harnesses with changed launch settings (or removed/disabled
    /// instances) stop right away, active turns keep running and mark their
    /// slot `env_stale`, discovery reconciles, and a fresh state probe starts.
    ///
    /// `clean_removed_secrets` is `true` for hand-edited file reloads and
    /// `false` for wire operations that already removed the keyring entries.
    pub(super) fn apply_settings_diff(
        &mut self,
        prev: &LeverSettings,
        clean_removed_secrets: bool,
        log: &mut Log,
    ) -> Effects {
        let next = self.instances.settings.settings().clone();
        let mut stale_ids: Vec<String> = Vec::new();
        let mut replies: Vec<PeerReply> = Vec::new();

        for old in &prev.instances {
            match next.instance(&old.id) {
                None => {
                    if clean_removed_secrets && !old.sensitive_env.is_empty() {
                        let _ = self.instances.keyring.remove_instance(&old.id);
                    }
                    stale_ids.push(old.id.clone());
                    self.drain_instance_catalog_waiters(
                        &old.id,
                        "instance-removed",
                        &format!("Harness instance '{}' was removed.", old.name),
                        &mut replies,
                    );
                    self.instances.probed.remove(&old.id);
                    self.catalog.remove_instance(&old.id);
                }
                Some(new_inst) => {
                    if clean_removed_secrets {
                        for removed_key in old.sensitive_env.iter().filter(|k| !new_inst.sensitive_env.contains(k)) {
                            let _ = self.instances.keyring.remove(&old.id, removed_key);
                        }
                    }
                    if !new_inst.enabled {
                        self.drain_instance_catalog_waiters(
                            &old.id,
                            "instance-off",
                            &format!("Harness instance '{}' is switched off.", new_inst.name),
                            &mut replies,
                        );
                    }
                    if !settings::launch_settings_equal(old, new_inst)
                        && old.kind == HarnessKind::OpenCode
                        && let Err(err) = self.store.set_instance_provider_models_seen(&old.id, false)
                    {
                        store_failed(log, &err);
                    }
                    if !new_inst.enabled || !settings::launch_settings_equal(old, new_inst) {
                        stale_ids.push(old.id.clone());
                        self.catalog.clear_instance_catalog(&old.id);
                    }
                }
            }
        }

        let mut new_probed = HashMap::new();
        for inst in &next.instances {
            let old = prev.instance(&inst.id);
            let prev_same =
                old.is_some_and(|old| old.enabled == inst.enabled && settings::launch_settings_equal(old, inst));
            if prev_same && let Some(existing) = self.instances.probed.get(&inst.id) {
                new_probed.insert(inst.id.clone(), existing.clone());
            } else if let Some(runner) = self.instances.probe_runner.as_ref() {
                let mut quick = runner.quick_probe(inst);
                let existing = self.instances.probed.get(&inst.id);
                let same_binary_and_config = old.is_some_and(|o| {
                    o.enabled == inst.enabled
                        && o.program == inst.program
                        && o.config_dir == inst.config_dir
                        && o.args == inst.args
                });
                if same_binary_and_config && let Some(existing) = existing {
                    if quick.version.is_none() {
                        quick.version = existing.version.clone();
                    }
                    if quick.signed_in_as.is_none() {
                        quick.signed_in_as = existing.signed_in_as.clone();
                    }
                }
                // Preserve an already-probed unlocked keyring across quick_probe (which skips D-Bus) until background probe finishes.
                if quick.keyring_locked
                    && !inst.sensitive_env.is_empty()
                    && old.is_some_and(|o| !o.sensitive_env.is_empty())
                    && let Some(existing) = existing
                    && !existing.keyring_locked
                {
                    quick.keyring_locked = false;
                    quick.keyring_probed = existing.keyring_probed;
                    quick.sensitive_env_set = existing
                        .sensitive_env_set
                        .iter()
                        .filter(|k| inst.sensitive_env.contains(k))
                        .cloned()
                        .collect();
                    if quick.state == InstanceState::Locked {
                        quick.state = if !inst.enabled {
                            InstanceState::Off
                        } else if !matches!(existing.state, InstanceState::Off | InstanceState::Locked) {
                            existing.state
                        } else {
                            match inst.kind {
                                HarnessKind::Acp => InstanceState::Ready,
                                HarnessKind::OpenCode | HarnessKind::ClaudeCode => InstanceState::NotSignedIn,
                            }
                        };
                        quick.state_detail = None;
                    }
                }
                new_probed.insert(inst.id.clone(), quick);
            }
        }
        self.instances.probed = new_probed;
        if let Some(runner) = self.instances.probe_runner.as_mut() {
            let generation = runner.request_probe(next.instances.clone());
            self.instances.requested_gen = generation;
            self.instances.settings_probe_gen = generation;
        }

        // Mark changed slots stale (stopping idle ones) so in-flight turns are never interrupted (ADR 0062).
        for id in &stale_ids {
            self.mark_instance_slots_stale(id, log);
        }

        if self.instances.dynamic_discovery {
            self.reconcile_discovery();
        }

        Effects {
            broadcasts: vec![self.instances_broadcast()],
            replies,
        }
    }

    /// Stops any idle harness slots for `instance_id` and marks active ones
    /// `env_stale` so the next harness process reads updated settings/secrets
    /// without interrupting an active turn.
    pub(super) fn mark_instance_slots_stale(&mut self, instance_id: &str, log: &mut Log) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let affects = self
                .harnesses
                .get(&key)
                .is_some_and(|slot| slot.instance_id == instance_id);
            if !affects {
                continue;
            }
            if !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else if let Some(slot) = self.harnesses.get_mut(&key) {
                slot.env_stale = true;
            }
        }
    }

    fn drain_instance_catalog_waiters(
        &mut self,
        instance_id: &str,
        code: &str,
        message: &str,
        replies: &mut Vec<PeerReply>,
    ) {
        if let Some(cat) = self.catalog.by_instance.get_mut(instance_id) {
            for (peer_id, _) in cat.pending_models.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code, message),
                    subscribe: None,
                });
            }
            for (peer_id, _) in cat.pending_efforts.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code, message),
                    subscribe: None,
                });
            }
        }
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.catalog.pending_set_models) {
            if item.in_flight_on_session || item.instance_id != instance_id {
                remaining.push(item);
            } else if let Some(peer_id) = item.peer_id {
                replies.push(PeerReply {
                    peer_id,
                    message: error_reply(code, message),
                    subscribe: None,
                });
            }
        }
        self.catalog.pending_set_models = remaining;
    }
}

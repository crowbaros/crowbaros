//! Harness instance management: settings file loading/watching, instance
//! probing, per-instance resolution and refusals, last-pick persistence, and
//! Lever's instance-management wire operations (ADR 0062).

use super::wire::{
    ACTIVITY, Broadcast, Effects, PeerReply, RequestOutcome, error_json, error_outcome, store_failed, to_wire,
};
use super::{HarnessKey, Service};
use crate::harness::{HarnessConfig, ModelCatalog};
use crate::keyring::{KEYRING_LOCKED_DETAIL, Keyring, KeyringError, KeyringSignal, KeyringStatus};
use crate::log::{Event, Log};
use crate::probe::{InstanceProber, KeyringProbe, ProbeBatchResults, ProbeResult, ProbeRunner};
use crate::settings::{self, LeverSettings, ReloadOutcome, SettingsManager};
use crate::store::ThreadMeta;
use crowbar_ipc::protocol::{
    HarnessInfo, HarnessInstanceConfig, HarnessInstanceStatus, HarnessKind, InstanceState, InstancesSnapshot, LastPick,
    ModelInfo, NewThreadStart, Reply as WireReply, SecretValue,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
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

fn keyring_error_outcome(err: KeyringError) -> RequestOutcome {
    match err {
        KeyringError::Locked(msg) => error_outcome("locked", &msg),
        KeyringError::Failed(msg) => error_outcome("keyring-error", &msg),
    }
}

/// Strips person-private fields (`program`, `config_dir`, `args`, `env`,
/// `sensitive_env`, `watch_paths`, `signed_in_as`, `state_detail`,
/// `settings_path`, and path details in `settings_error`) from an
/// `InstancesSnapshot` before sending it over the surface (`crowbar-shell`)
/// socket (ADR 0032 / ADR 0062).
pub fn sanitize_snapshot_for_surface(mut snapshot: InstancesSnapshot) -> InstancesSnapshot {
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
        Ok(crowbar_ipc::protocol::Event::Instances(s)) => sanitize_snapshot_for_surface(s),
        _ => InstancesSnapshot::default(),
    };
    to_wire(&crowbar_ipc::protocol::Event::Instances(snapshot))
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
    pub fn on_keyring_changed(&mut self, log: &mut Log) -> Effects {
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
        // In-process tests without a background D-Bus daemon update
        // synchronously via `quick_probe` and broadcast immediately on change.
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
    pub fn on_settings_changed(&mut self, log: &mut Log) -> Effects {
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
    pub fn on_probe_ready(&mut self, log: &mut Log) -> Effects {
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
        let person_reply = to_wire(&WireReply::Instances(snapshot.clone()));
        let surface_reply = to_wire(&WireReply::Instances(sanitize_snapshot_for_surface(snapshot.clone())));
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
                message: to_wire(&crowbar_ipc::protocol::Event::Instances(snapshot)),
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

        // Refresh quick probe state for every current instance and kick off a
        // full background probe.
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
                // `SystemInstanceProber::quick_probe` skips D-Bus on the event
                // loop and defaults to `keyring_locked = true` whenever
                // `sensitive_env` is non-empty. If this instance already had a
                // probed unlocked keyring, keep that unlocked state and the
                // surviving `sensitive_env_set` entries until the background
                // probe finishes instead of transiently flashing `Locked`.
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

        // Stop idle slots for affected instances; mark active ones stale so
        // no turn in flight is interrupted (ADR 0062).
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
                    message: error_json(code, message),
                    subscribe: None,
                });
            }
            for (peer_id, _) in cat.pending_efforts.drain(..) {
                replies.push(PeerReply {
                    peer_id,
                    message: error_json(code, message),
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
                    message: error_json(code, message),
                    subscribe: None,
                });
            }
        }
        self.catalog.pending_set_models = remaining;
    }

    pub(super) fn refuse_if_settings_error(&self) -> Option<RequestOutcome> {
        self.instances.settings.error().map(|err| {
            error_outcome(
                "settings-error",
                &format!("Fix Lever's settings file before changing settings: {err}"),
            )
        })
    }

    pub(super) fn instances_broadcast(&self) -> Broadcast {
        Broadcast {
            thread_id: ACTIVITY.to_string(),
            message: to_wire(&crowbar_ipc::protocol::Event::Instances(self.instances_snapshot())),
        }
    }

    /// Builds the wire status of one instance from its config + latest probe.
    pub(super) fn instance_status(&self, inst: &HarnessInstanceConfig) -> HarnessInstanceStatus {
        let probe = self
            .instances
            .probed
            .get(&inst.id)
            .cloned()
            .unwrap_or(if !inst.enabled {
                ProbeResult {
                    installed: false,
                    state: InstanceState::Off,
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: Vec::new(),
                    keyring_locked: !inst.sensitive_env.is_empty(),
                    keyring_probed: inst.sensitive_env.is_empty(),
                }
            } else {
                ProbeResult {
                    installed: true,
                    state: match inst.kind {
                        HarnessKind::Acp => InstanceState::Ready,
                        HarnessKind::OpenCode | HarnessKind::ClaudeCode => InstanceState::NotSignedIn,
                    },
                    version: None,
                    signed_in_as: None,
                    state_detail: None,
                    sensitive_env_set: Vec::new(),
                    keyring_locked: !inst.sensitive_env.is_empty(),
                    keyring_probed: inst.sensitive_env.is_empty(),
                }
            });
        let mut state = probe.state;
        let mut state_detail = probe.state_detail;
        let keyring_locked = !inst.sensitive_env.is_empty() && probe.keyring_locked;
        if inst.enabled
            && keyring_locked
            && !matches!(
                state,
                InstanceState::NotInstalled | InstanceState::UnsupportedVersion | InstanceState::Off
            )
        {
            state = InstanceState::Locked;
            if state_detail.is_none() {
                state_detail = Some(KEYRING_LOCKED_DETAIL.to_string());
            }
        }
        // If we have already seen non-empty Models from a live OpenCode session
        // (with free hosted Models off), reflect it as signed in even if the
        // DB/config check didn't see credentials yet.
        if inst.kind == HarnessKind::OpenCode
            && state == InstanceState::NotSignedIn
            && self.instance_provider_models_seen(&inst.id)
        {
            state = InstanceState::SignedIn;
        }
        let sensitive_env_set = if keyring_locked {
            Vec::new()
        } else {
            probe
                .sensitive_env_set
                .into_iter()
                .filter(|k| inst.sensitive_env.contains(k))
                .collect()
        };
        HarnessInstanceStatus {
            config: inst.clone(),
            builtin: settings::is_builtin(&inst.id),
            installed: probe.installed,
            state,
            version: probe.version,
            signed_in_as: probe.signed_in_as,
            state_detail,
            sensitive_env_set,
            keyring_locked,
        }
    }

    /// Full snapshot returned by `instances`, `check-instances`, and `Event::Instances`.
    pub(super) fn instances_snapshot(&self) -> InstancesSnapshot {
        let settings = self.instances.settings.settings();
        let instances = settings
            .instances
            .iter()
            .map(|inst| self.instance_status(inst))
            .collect();
        InstancesSnapshot {
            instances,
            new_thread: settings.new_thread.clone(),
            last_pick: self.instances.last_pick.clone(),
            titles: settings.titles.clone(),
            settings_path: self.instances.settings.path_string(),
            settings_error: self.instances.settings.error().map(str::to_string),
        }
    }

    /// Enabled instances formatted as `HarnessInfo` entries for `status`.
    pub(super) fn enabled_harness_infos(&self) -> Vec<HarnessInfo> {
        self.instances
            .settings
            .settings()
            .enabled_instances()
            .map(|inst| {
                let st = self.instance_status(inst);
                HarnessInfo {
                    id: inst.id.clone(),
                    name: inst.name.clone(),
                    kind: Some(inst.kind),
                    accent: (!inst.accent.is_empty()).then(|| inst.accent.clone()),
                    state: Some(st.state),
                }
            })
            .collect()
    }

    pub(super) fn instance_config(&self, id: &str) -> Option<&HarnessInstanceConfig> {
        self.instances.settings.settings().instance(id)
    }

    /// Resolves a launch-ready [`HarnessConfig`] for `id`, reading any
    /// `sensitive_env` values from the keyring right before spawning.
    pub(super) fn resolve_harness_config(&self, id: &str) -> Result<HarnessConfig, KeyringError> {
        let Some(inst) = self.instance_config(id) else {
            return Err(KeyringError::Failed(format!(
                "Harness instance '{id}' is not configured."
            )));
        };
        if inst.sensitive_env.is_empty() {
            return Ok(settings::to_harness_config(inst));
        }
        let secrets = self.instances.keyring.read_env(&inst.id, &inst.sensitive_env)?;
        Ok(settings::to_harness_config_with_secrets(inst, &secrets))
    }

    /// Returns the ID of the default instance when a client omits `instance`.
    /// Preference order:
    /// 1. Configured `new_thread.instance` (if present and enabled).
    /// 2. `last_pick.instance` (if still present and enabled).
    /// 3. First enabled instance in settings.
    pub(super) fn default_instance_id(&self) -> Option<String> {
        let settings = self.instances.settings.settings();
        if let Some(id) = settings.new_thread.instance.as_deref()
            && settings.instance(id).is_some_and(|i| i.enabled)
        {
            return Some(id.to_string());
        }
        if let Some(id) = self.instances.last_pick.instance.as_deref()
            && settings.instance(id).is_some_and(|i| i.enabled)
        {
            return Some(id.to_string());
        }
        settings.enabled_instances().next().map(|i| i.id.clone())
    }

    /// Resolves the target OpenCode instance for `set-free-models` when no
    /// `instance` is specified: prefers the active default instance if it is an
    /// enabled OpenCode, else built-in `opencode` if enabled, else any enabled
    /// OpenCode, else built-in `opencode`, else any OpenCode.
    pub(super) fn default_opencode_instance_id(&self) -> Option<String> {
        let settings = self.instances.settings.settings();
        if let Some(id) = self.default_instance_id()
            && settings
                .instance(&id)
                .is_some_and(|i| i.enabled && i.kind == HarnessKind::OpenCode)
        {
            return Some(id);
        }
        if settings
            .instance(settings::OPENCODE_INSTANCE_ID)
            .is_some_and(|i| i.enabled && i.kind == HarnessKind::OpenCode)
        {
            return Some(settings::OPENCODE_INSTANCE_ID.to_string());
        }
        settings
            .instances
            .iter()
            .find(|i| i.kind == HarnessKind::OpenCode && i.enabled)
            .or_else(|| {
                settings
                    .instance(settings::OPENCODE_INSTANCE_ID)
                    .filter(|i| i.kind == HarnessKind::OpenCode)
            })
            .or_else(|| settings.instances.iter().find(|i| i.kind == HarnessKind::OpenCode))
            .map(|i| i.id.clone())
    }

    /// Resolves an instance ID that is ready to run a harness process using
    /// cached probe state (never blocking Lever's `poll(2)` loop on D-Bus), or
    /// returns a clear refusal explaining why it cannot run.
    pub(super) fn resolve_runnable_instance(
        &self,
        id: &str,
        for_existing_thread: bool,
        recorded_name: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_runnable_instance_inner(id, for_existing_thread, recorded_name, false)
    }

    /// Like [`Self::resolve_runnable_instance`], but for `send`, which reads
    /// the keyring right before creating the thread/turn when launching a
    /// harness. Allows proceeding if the cached `Locked` state came only from
    /// an unprobed `quick_probe` at startup so `send` does not falsely fail
    /// while the initial probe finishes.
    pub(super) fn resolve_send_instance(
        &self,
        id: &str,
        for_existing_thread: bool,
        recorded_name: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        self.resolve_runnable_instance_inner(id, for_existing_thread, recorded_name, true)
    }

    fn resolve_runnable_instance_inner(
        &self,
        id: &str,
        for_existing_thread: bool,
        recorded_name: Option<&str>,
        allow_unprobed_keyring: bool,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        let Some(inst) = self.instance_config(id) else {
            if for_existing_thread {
                let label = recorded_name.unwrap_or(id);
                return Err(error_outcome(
                    "instance-removed",
                    &format!("This thread's harness '{label}' was removed."),
                ));
            }
            return Err(error_outcome(
                "no-instance",
                &format!("There is no harness instance '{id}'."),
            ));
        };
        if !inst.enabled {
            let msg = if for_existing_thread {
                format!("This thread's harness '{}' is switched off.", inst.name)
            } else {
                format!("Harness instance '{}' is switched off.", inst.name)
            };
            return Err(error_outcome("instance-off", &msg));
        }
        let st = self.instance_status(inst);
        let keyring_probed = self
            .instances
            .probed
            .get(&inst.id)
            .map_or_else(|| inst.sensitive_env.is_empty(), |p| p.keyring_probed);
        match st.state {
            InstanceState::NotInstalled => {
                return Err(error_outcome(
                    "not-installed",
                    &format!("Harness instance '{}' is not installed ({}).", inst.name, inst.program),
                ));
            }
            InstanceState::UnsupportedVersion => {
                let detail = st
                    .state_detail
                    .unwrap_or_else(|| format!("Harness instance '{}' is an unsupported version.", inst.name));
                return Err(error_outcome("unsupported-version", &detail));
            }
            InstanceState::Locked => {
                if !allow_unprobed_keyring || keyring_probed {
                    return Err(error_outcome(
                        "locked",
                        &format!(
                            "Harness instance '{}' is locked until the keyring is unlocked.",
                            inst.name
                        ),
                    ));
                }
            }
            InstanceState::Off => {
                return Err(error_outcome(
                    "instance-off",
                    &format!("Harness instance '{}' is switched off.", inst.name),
                ));
            }
            InstanceState::NotSignedIn | InstanceState::SignedIn | InstanceState::Ready => {}
        }
        Ok(inst.clone())
    }

    /// Updates cached sign-in status for `instance_id` when a live harness
    /// session reports who is signed in (ADR 0064).
    pub(super) fn note_harness_signed_in_as(&mut self, instance_id: &str, who: Option<&str>) -> Vec<Broadcast> {
        let Some(who) = who.map(str::trim).filter(|s| !s.is_empty()) else {
            return Vec::new();
        };
        let Some(probe) = self.instances.probed.get_mut(instance_id) else {
            return Vec::new();
        };
        if matches!(
            probe.state,
            InstanceState::NotInstalled
                | InstanceState::UnsupportedVersion
                | InstanceState::Off
                | InstanceState::Locked
        ) {
            return Vec::new();
        }
        let next_who = Some(who.to_string());
        if probe.state == InstanceState::SignedIn && probe.signed_in_as == next_who {
            return Vec::new();
        }
        probe.state = InstanceState::SignedIn;
        probe.signed_in_as = next_who;
        vec![self.instances_broadcast()]
    }

    /// Resolves which harness instance ID owns an existing thread, including
    /// legacy threads recorded before `harness_instance` existed.
    pub(super) fn resolve_thread_instance(&self, meta: &ThreadMeta) -> Option<String> {
        if let Some(id) = meta.harness_instance.as_deref().filter(|s| !s.is_empty()) {
            return Some(id.to_string());
        }
        let settings = self.instances.settings.settings();
        if let Some(name) = meta.harness_name.as_deref()
            && let Some(found) = settings.instances.iter().find(|i| i.name.eq_ignore_ascii_case(name))
        {
            return Some(found.id.clone());
        }
        if settings.instance(settings::OPENCODE_INSTANCE_ID).is_some() {
            return Some(settings::OPENCODE_INSTANCE_ID.to_string());
        }
        self.default_instance_id()
    }

    /// Resolves the display name of a thread's harness instance (preferring
    /// the current instance's name if present, else the recorded name).
    pub(super) fn resolve_thread_harness_name(
        &self,
        instance_id: Option<&str>,
        stored_name: Option<&str>,
    ) -> Option<String> {
        if let Some(id) = instance_id
            && let Some(inst) = self.instance_config(id)
        {
            return Some(inst.name.clone());
        }
        stored_name
            .map(str::to_string)
            .or_else(|| instance_id.map(str::to_string))
    }

    /// Resolves which instance a query op (`models`, `efforts`, `commands`)
    /// targets: explicit `instance` field, else default instance.
    pub(super) fn resolve_query_instance(
        &self,
        requested: Option<&str>,
    ) -> Result<HarnessInstanceConfig, RequestOutcome> {
        if let Some(id) = requested {
            return self.resolve_runnable_instance(id, false, None);
        }
        let Some(id) = self.default_instance_id() else {
            return Err(error_outcome("no-harness", "No harness is available."));
        };
        self.resolve_runnable_instance(&id, false, None)
    }

    /// Persists the person's last pick (instance, model, effort) to SQLite.
    pub(super) fn update_last_pick(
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

    pub(super) fn last_pick(&self) -> &LastPick {
        &self.instances.last_pick
    }

    pub(super) fn new_thread_start(&self) -> &NewThreadStart {
        &self.instances.settings.settings().new_thread
    }

    /// Applies an instance's Model customizations (added Models, hidden
    /// filter, starred flag, and custom ordering) to a raw harness catalog.
    pub(super) fn customized_models_for(
        &self,
        instance_id: &str,
        catalog: &ModelCatalog,
        include_hidden: bool,
    ) -> Vec<ModelInfo> {
        let cfg = self.instance_config(instance_id).map(|i| &i.models);
        let mut models: Vec<ModelInfo> = catalog
            .models
            .iter()
            .map(|m| ModelInfo {
                id: m.id.clone(),
                name: m.name.clone(),
                provider: m.provider.as_ref().map(|(id, _)| id.clone()),
                provider_name: m.provider.as_ref().map(|(_, name)| name.clone()),
                starred: false,
                added: false,
            })
            .collect();
        let Some(cfg) = cfg else {
            return models;
        };
        for added in &cfg.added {
            if !models.iter().any(|m| m.id == added.id) {
                models.push(ModelInfo {
                    id: added.id.clone(),
                    name: added.name.clone(),
                    provider: added.provider.clone(),
                    provider_name: added.provider_name.clone(),
                    starred: false,
                    added: true,
                });
            }
        }
        if !include_hidden && !cfg.hidden.is_empty() {
            models.retain(|m| !cfg.hidden.iter().any(|h| h == &m.id));
        }
        for m in &mut models {
            if cfg.starred.iter().any(|s| s == &m.id) {
                m.starred = true;
            }
        }
        if !cfg.order.is_empty() {
            let mut ordered = Vec::with_capacity(models.len());
            for id in &cfg.order {
                if let Some(pos) = models.iter().position(|m| &m.id == id) {
                    ordered.push(models.remove(pos));
                }
            }
            ordered.extend(models);
            models = ordered;
        }
        models
    }

    // ---- Wire operations ----

    pub(super) fn handle_instances(&mut self, peer_id: u64, is_person: bool) -> RequestOutcome {
        // If an initial or reload probe is currently in flight, defer the
        // reply until it lands so callers immediately see accurate versions.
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

    pub(super) fn handle_check_instances(&mut self, peer_id: u64, is_person: bool, value: &Value) -> RequestOutcome {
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
    pub(super) fn apply_unlocked_secret_probe(&mut self, id: &str, added: &[String], removed: Option<&str>) {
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

    pub(super) fn handle_add_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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
                    &format!("Invalid sensitive environment variable name {:?}.", k),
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
        let status = self
            .instance_config(&id)
            .map(|c| self.instance_status(c))
            .expect("newly added instance exists");
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(super) fn handle_update_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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
        // Sensitive variable names are managed exclusively via
        // `set-instance-secret` / `remove-instance-secret` (or hand-editing
        // `lever.json`), so a stale snapshot or client omitting `sensitive_env`
        // can never accidentally delete saved keyring values.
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
        let status = self
            .instance_config(&id)
            .map(|c| self.instance_status(c))
            .expect("updated instance exists");
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(super) fn handle_remove_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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

    pub(super) fn handle_reset_instance(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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
        let status = self
            .instance_config(id)
            .map(|c| self.instance_status(c))
            .expect("reset built-in instance exists");
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(super) fn handle_set_instance_secret(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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
                &format!("Invalid sensitive environment variable name {:?}.", name),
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
        // Even if `name` was already listed in `sensitive_env` (value rotated),
        // stop idle slots and mark active slots stale so the next process reads
        // the new secret.
        self.mark_instance_slots_stale(instance_id, log);
        self.catalog.clear_instance_catalog(instance_id);
        self.apply_unlocked_secret_probe(instance_id, &[name.to_string()], None);
        self.pending_peer_replies.extend(effects.replies);
        effects.broadcasts = vec![self.instances_broadcast()];
        let status = self
            .instance_config(instance_id)
            .map(|c| self.instance_status(c))
            .expect("instance exists after secret save");
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: effects.broadcasts,
        }
    }

    pub(super) fn handle_remove_instance_secret(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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
                &format!("Invalid sensitive environment variable name {:?}.", name),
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
        let status = self
            .instance_config(instance_id)
            .map(|c| self.instance_status(c))
            .expect("instance exists after secret removal");
        RequestOutcome {
            reply: Some(to_wire(&WireReply::Instance { instance: status })),
            subscribe: None,
            broadcasts: vec![self.instances_broadcast()],
        }
    }

    pub(super) fn handle_set_new_thread(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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

    pub(super) fn handle_set_last_pick(&mut self, value: &Value, log: &mut Log) -> RequestOutcome {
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

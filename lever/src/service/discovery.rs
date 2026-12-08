//! Per-instance external harness session discovery coordination, store
//! settling, retry backoff, and on-demand history import for unopened
//! discovered threads.

use super::wire::{Broadcast, Effects, PeerReply, error_json, initial_title, store_failed, unix_now};
use super::{HarnessKey, Service};
use crate::acp;
use crate::discovery::{self, DiscoveryRunner, DiscoverySchedule, KnownSessions, PassEnd, SessionDiscoverer};
use crate::harness::{ExternalSession, ModelCatalog, SessionHistory};
use crate::log::{Event, Log};
use crate::settings;
use crate::sys;
use crate::watcher::StoreWatcher;
use crowbar_ipc::protocol::HarnessInstanceConfig;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

const DISCOVERY_READ_RETRY: Duration = Duration::from_secs(1);
const DISCOVERY_READ_RETRY_MAX: Duration = Duration::from_secs(60);
const STORE_SETTLE_QUIET: Duration = Duration::from_secs(1);
const STORE_SETTLE_MAX: Duration = Duration::from_secs(3);
const DEFAULT_LIVE_LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// Default debounce after a harness's session store changes on disk before
/// Lever lists its sessions to pick up any started outside Lever.
pub const DEFAULT_DISCOVERY_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy)]
enum StoreSeen {
    Absent,
    Settling { appeared: Instant, written: Instant },
    Ready,
}

pub(super) struct PendingSend {
    pub(super) peer_id: u64,
    pub(super) is_person: bool,
    pub(super) thread_id: String,
    pub(super) value: Value,
    pub(super) stopped: bool,
    pub(super) from_thread: bool,
}

#[derive(Default)]
struct Applied {
    effects: Effects,
    settled: bool,
    write_failed: bool,
    read_failed: bool,
}

/// Discovery state for one harness instance.
struct InstanceDiscovery {
    config: Option<HarnessInstanceConfig>,
    watcher: Option<StoreWatcher>,
    runner: Option<DiscoveryRunner>,
    schedule: DiscoverySchedule,
    debounce: Duration,
    store_seen: StoreSeen,
    live_list_owner: Option<HarnessKey>,
    live_list_asked: Option<Instant>,
    live_list_rescan_wanted: bool,
    read_retry: Duration,
    listing_retry: Duration,
    export_retry_pending: bool,
    write_retry_pending: bool,
    deferred_until_unlock: bool,
}

impl InstanceDiscovery {
    fn new(
        config: Option<HarnessInstanceConfig>,
        discoverer: Option<Box<dyn SessionDiscoverer>>,
        debounce: Duration,
    ) -> Self {
        let runner = discoverer.and_then(|d| DiscoveryRunner::new(d).ok());
        let watcher = runner
            .as_ref()
            .and_then(|d| StoreWatcher::new(d.watch_specs()).ok().flatten());
        let mut schedule = DiscoverySchedule::new(debounce, discovery::DISCOVERY_MAX_WAIT);
        let store_seen = if runner.as_ref().is_some_and(DiscoveryRunner::has_store_data) {
            schedule.request(Instant::now());
            StoreSeen::Ready
        } else {
            StoreSeen::Absent
        };
        Self {
            config,
            watcher,
            runner,
            schedule,
            debounce,
            store_seen,
            live_list_owner: None,
            live_list_asked: None,
            live_list_rescan_wanted: false,
            read_retry: DISCOVERY_READ_RETRY,
            listing_retry: DISCOVERY_READ_RETRY,
            export_retry_pending: false,
            write_retry_pending: false,
            deferred_until_unlock: false,
        }
    }

    fn busy(&self) -> bool {
        self.live_list_owner.is_some() || self.runner.as_ref().is_some_and(DiscoveryRunner::in_flight)
    }

    fn next_wait(&self, now: Instant, live_list_timeout: Duration) -> Option<Duration> {
        self.schedule
            .wait(now)
            .into_iter()
            .chain(
                self.live_list_asked
                    .map(|asked| live_list_timeout.saturating_sub(asked.elapsed())),
            )
            .min()
    }
}

pub(super) struct DiscoveryCoordinator {
    by_instance: BTreeMap<String, InstanceDiscovery>,
    debounce: Duration,
    live_list_timeout: Duration,
    /// Discovered threads whose history load is queued or in flight:
    /// `thread_id -> (harness_session_id, cwd)`.
    pub(super) loading_history: HashMap<String, (String, String)>,
    dispatched_history: HashSet<String>,
    pub(super) pending_resumes: Vec<(u64, String)>,
    pub(super) pending_sends: Vec<PendingSend>,
}

impl DiscoveryCoordinator {
    pub(super) fn new_empty(debounce: Duration) -> Self {
        Self {
            by_instance: BTreeMap::new(),
            debounce,
            live_list_timeout: DEFAULT_LIVE_LIST_TIMEOUT,
            loading_history: HashMap::new(),
            dispatched_history: HashSet::new(),
            pending_resumes: Vec::new(),
            pending_sends: Vec::new(),
        }
    }

    pub(super) fn new_single(
        instance_id: Option<String>,
        discoverer: Option<Box<dyn SessionDiscoverer>>,
        debounce: Duration,
    ) -> Self {
        let mut coord = Self::new_empty(debounce);
        if let (Some(id), Some(disc)) = (instance_id, discoverer) {
            coord
                .by_instance
                .insert(id, InstanceDiscovery::new(None, Some(disc), debounce));
        }
        coord
    }

    pub(super) fn has_active_work_for(&self, key: &HarnessKey) -> bool {
        if self
            .by_instance
            .values()
            .any(|d| d.live_list_owner.as_ref() == Some(key))
        {
            return true;
        }
        match key {
            HarnessKey::Thread(tid) => {
                self.is_loading_history(tid)
                    || self.pending_resumes.iter().any(|(_, t)| t == tid)
                    || self.has_pending_send(tid)
            }
            HarnessKey::Probe(_) | HarnessKey::Title(_) => false,
        }
    }

    pub(super) fn has_pending_send(&self, thread_id: &str) -> bool {
        self.pending_sends.iter().any(|p| p.thread_id == thread_id)
    }

    pub(super) fn is_loading_history(&self, thread_id: &str) -> bool {
        self.loading_history.contains_key(thread_id)
    }

    pub(super) fn mark_pending_sends_stopped(&mut self, thread_id: &str) {
        for pending in &mut self.pending_sends {
            if pending.thread_id == thread_id {
                pending.stopped = true;
            }
        }
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        self.pending_resumes.retain(|(id, _)| *id != peer_id);
    }

    pub(super) fn next_wait(&self, now: Instant) -> Option<Duration> {
        self.by_instance
            .values()
            .filter_map(|d| d.next_wait(now, self.live_list_timeout))
            .min()
    }

    pub(super) fn clear_history_load_for(&mut self, thread_id: &str) {
        self.loading_history.remove(thread_id);
        self.dispatched_history.remove(thread_id);
    }

    pub(super) fn fail_pending_for_thread(&mut self, thread_id: &str, message: &str, replies: &mut Vec<PeerReply>) {
        self.clear_history_load_for(thread_id);
        let mut remaining_resumes = Vec::new();
        for (peer_id, tid) in self.pending_resumes.drain(..) {
            if tid == thread_id {
                replies.push(PeerReply {
                    peer_id,
                    message: error_json("harness-error", message),
                    subscribe: None,
                });
            } else {
                remaining_resumes.push((peer_id, tid));
            }
        }
        self.pending_resumes = remaining_resumes;
        let mut remaining_sends = Vec::new();
        for item in self.pending_sends.drain(..) {
            if item.thread_id == thread_id {
                replies.push(PeerReply {
                    peer_id: item.peer_id,
                    message: error_json("harness-error", message),
                    subscribe: None,
                });
            } else {
                remaining_sends.push(item);
            }
        }
        self.pending_sends = remaining_sends;
    }

    pub(super) fn take_due_instances(&mut self, now: Instant) -> Vec<String> {
        let mut due = Vec::new();
        for (id, inst) in &mut self.by_instance {
            if inst.schedule.take_due(now) {
                due.push(id.clone());
            }
        }
        due
    }

    pub(super) fn live_list_owner_instance(&self, key: &HarnessKey) -> Option<String> {
        self.by_instance
            .iter()
            .find(|(_, d)| d.live_list_owner.as_ref() == Some(key))
            .map(|(id, _)| id.clone())
    }
}

impl Service {
    /// Reconciles per-instance discovery watchers/runners against the current
    /// settings file.
    pub(super) fn reconcile_discovery(&mut self) {
        let instances: Vec<HarnessInstanceConfig> = self
            .instances
            .settings
            .settings()
            .instances
            .iter()
            .filter(|i| i.enabled)
            .cloned()
            .collect();
        let active_ids: HashSet<String> = instances.iter().map(|i| i.id.clone()).collect();
        self.discovery.by_instance.retain(|id, _| active_ids.contains(id));

        for inst in instances {
            let keep_existing = self.discovery.by_instance.get(&inst.id).is_some_and(|existing| {
                existing
                    .config
                    .as_ref()
                    .is_some_and(|old| settings::discovery_settings_equal(old, &inst))
            });
            if keep_existing {
                continue;
            }
            let hcfg = settings::to_harness_config(&inst);
            let disc = acp::discoverer_for_harness_with_keyring(
                &hcfg,
                std::sync::Arc::clone(&self.instances.keyring),
                inst.sensitive_env.clone(),
            );
            if disc.is_some() {
                self.discovery.by_instance.insert(
                    inst.id.clone(),
                    InstanceDiscovery::new(Some(inst), disc, self.discovery.debounce),
                );
            } else {
                self.discovery.by_instance.remove(&inst.id);
            }
        }
    }

    /// Sets how long a running harness has to answer a `session/list`.
    pub fn set_live_list_timeout(&mut self, timeout: Duration) {
        self.discovery.live_list_timeout = timeout;
    }

    /// Pollable store-watcher descriptors, paired with their instance IDs.
    pub fn watcher_fds(&self) -> Vec<(String, RawFd)> {
        self.discovery
            .by_instance
            .iter()
            .filter_map(|(id, d)| d.watcher.as_ref().map(|w| (id.clone(), w.fd())))
            .collect()
    }

    /// Pollable discovery-runner wake descriptors, paired with their instance IDs.
    pub fn discovery_fds(&self) -> Vec<(String, RawFd)> {
        self.discovery
            .by_instance
            .iter()
            .filter_map(|(id, d)| d.runner.as_ref().map(|r| (id.clone(), r.fd())))
            .collect()
    }

    /// Single-instance convenience accessor kept for in-process tests.
    pub fn watcher_fd(&self) -> Option<RawFd> {
        self.watcher_fds().into_iter().next().map(|(_, fd)| fd)
    }

    /// Single-instance convenience accessor kept for in-process tests.
    pub fn discovery_fd(&self) -> Option<RawFd> {
        self.discovery_fds().into_iter().next().map(|(_, fd)| fd)
    }

    /// Drains `inotify` events from `instance_id`'s watched store.
    pub fn on_store_changed_for(&mut self, instance_id: &str) {
        let Some(disc) = self.discovery.by_instance.get_mut(instance_id) else {
            return;
        };
        if disc.watcher.as_mut().is_some_and(StoreWatcher::drain_changed) && disc.runner.is_some() {
            let now = Instant::now();
            if let StoreSeen::Settling { written, .. } = &mut disc.store_seen {
                *written = now;
            }
            let busy = disc.busy();
            disc.schedule.store_changed(now, busy);
        }
    }

    /// Drains `inotify` events across all watched stores (convenience for tests).
    pub fn on_store_changed(&mut self) {
        let ids: Vec<String> = self.discovery.by_instance.keys().cloned().collect();
        for id in ids {
            self.on_store_changed_for(&id);
        }
    }

    fn store_settled(&mut self, instance_id: &str) -> bool {
        let Some(disc) = self.discovery.by_instance.get_mut(instance_id) else {
            return false;
        };
        let now = Instant::now();
        let has_data = disc.runner.as_ref().is_some_and(DiscoveryRunner::has_store_data);
        disc.store_seen = match disc.store_seen {
            _ if !has_data => StoreSeen::Absent,
            StoreSeen::Absent => StoreSeen::Settling {
                appeared: now,
                written: now,
            },
            seen => seen,
        };
        let StoreSeen::Settling { appeared, written } = disc.store_seen else {
            return matches!(disc.store_seen, StoreSeen::Ready);
        };
        let due = (written + STORE_SETTLE_QUIET).min(appeared + STORE_SETTLE_MAX);
        if now >= due {
            disc.store_seen = StoreSeen::Ready;
            return true;
        }
        disc.schedule.request(due);
        false
    }

    pub(super) fn give_up_unanswered_live_list(&mut self, log: &mut Log) {
        let timeout = self.discovery.live_list_timeout;
        let overdue: Vec<String> = self
            .discovery
            .by_instance
            .iter()
            .filter(|(_, d)| d.live_list_asked.is_some_and(|asked| asked.elapsed() >= timeout))
            .map(|(id, _)| id.clone())
            .collect();
        for id in overdue {
            let owner = self
                .discovery
                .by_instance
                .get_mut(&id)
                .and_then(|d| d.live_list_owner.take());
            if let Some(owner) = owner
                && let Some(slot) = self.harnesses.get_mut(&owner)
            {
                slot.harness.abandon_list_sessions();
                slot.live_list_unanswered = true;
            }
            let _ = log.write(Event::Error, "the harness did not answer a session listing");
            if let Some(d) = self.discovery.by_instance.get_mut(&id) {
                d.live_list_asked = None;
                d.live_list_rescan_wanted = false;
            }
            self.discovery_pass_finished(&id, true, PassEnd::Failed);
        }
    }

    pub(super) fn lose_live_list_for(&mut self, key: &HarnessKey) {
        let Some(id) = self.discovery.live_list_owner_instance(key) else {
            return;
        };
        let Some(d) = self.discovery.by_instance.get_mut(&id) else {
            return;
        };
        d.live_list_asked = None;
        let lost = d.live_list_owner.take().is_some();
        let rescan = std::mem::take(&mut d.live_list_rescan_wanted);
        if lost || rescan {
            self.discovery_pass_finished(&id, true, PassEnd::Failed);
        }
    }

    fn discovery_pass_finished(&mut self, instance_id: &str, rescan: bool, end: PassEnd) {
        let Some(d) = self.discovery.by_instance.get_mut(instance_id) else {
            return;
        };
        let now = Instant::now();
        d.schedule.pass_finished(now, end);
        if rescan {
            d.schedule.request(now + d.debounce);
        }
    }

    /// Collects completed background discovery for `instance_id`.
    pub fn on_discovery_ready_for(&mut self, instance_id: &str, log: &mut Log) -> Effects {
        self.on_store_changed_for(instance_id);
        let Some((outcome, rescan)) = self
            .discovery
            .by_instance
            .get_mut(instance_id)
            .and_then(|d| d.runner.as_mut())
            .and_then(DiscoveryRunner::take_result)
        else {
            return Effects::default();
        };
        let (found, fingerprint) = match outcome {
            Ok(done) => done,
            Err(_) => {
                self.listing_failed(instance_id, rescan, log);
                return Effects::default();
            }
        };
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            d.export_retry_pending = found.retry_at.is_some();
            if let Some(retry) = found.retry_at {
                d.schedule.request_followup(retry);
            }
        }
        let mut quiet_failed = false;
        for (sid, stamp) in &found.quiet {
            if let Err(err) = self.store.remember_quiet_session(instance_id, sid, stamp) {
                store_failed(log, &err);
                quiet_failed = true;
            }
        }
        let applied = self.apply_discovered_sessions(instance_id, found.sessions, log);
        let write_failed = applied.write_failed || quiet_failed;
        if !applied.read_failed {
            self.discovery_writes_done(instance_id, write_failed);
        }
        let settled = !applied.read_failed && (applied.settled || (!found.quiet.is_empty() && !quiet_failed));
        let more = found.more && !write_failed && !applied.read_failed;
        self.discovery_pass_finished(
            instance_id,
            rescan || more,
            PassEnd::Listed {
                fingerprint,
                changed_after: found.changed_after,
                progressed: settled || more,
            },
        );
        applied.effects
    }

    /// Collects completed background discovery across all instances (convenience for tests).
    pub fn on_discovery_ready(&mut self, log: &mut Log) -> Effects {
        let ids: Vec<String> = self.discovery.by_instance.keys().cloned().collect();
        let mut effects = Effects::default();
        for id in ids {
            effects.extend(self.on_discovery_ready_for(&id, log));
        }
        effects
    }

    fn discovery_writes_done(&mut self, instance_id: &str, failed: bool) {
        if failed {
            self.discovery_write_failed(instance_id);
        } else if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            d.write_retry_pending = false;
            d.listing_retry = DISCOVERY_READ_RETRY;
        }
    }

    fn discovery_write_failed(&mut self, instance_id: &str) {
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            d.write_retry_pending = true;
            d.schedule.request_followup(Instant::now() + d.listing_retry);
            d.listing_retry = (d.listing_retry * 2).min(DISCOVERY_READ_RETRY_MAX);
        }
    }

    /// Resumes any discovery scan that was skipped while `instance_id`'s
    /// keyring secrets were locked.
    pub(super) fn resume_deferred_discovery_for(&mut self, instance_id: &str) {
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id)
            && d.deferred_until_unlock
        {
            d.deferred_until_unlock = false;
            d.schedule.request_followup(Instant::now());
        }
    }

    pub(super) fn trigger_discovery_for(&mut self, instance_id: &str, log: &mut Log) {
        if self
            .instance_config(instance_id)
            .is_some_and(|inst| !inst.sensitive_env.is_empty() && self.instance_status(inst).keyring_locked)
        {
            if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
                d.deferred_until_unlock = true;
            }
            return;
        }
        let Some(d) = self.discovery.by_instance.get_mut(instance_id) else {
            return;
        };
        d.deferred_until_unlock = false;
        match d.runner.as_mut() {
            None => return,
            Some(runner) if runner.in_flight() => {
                runner.want_rescan();
                return;
            }
            Some(_) => {}
        }
        if d.live_list_owner.is_some() {
            d.live_list_rescan_wanted = true;
            return;
        }
        let probe_key = HarnessKey::Probe(instance_id.to_string());
        let candidate = self
            .harnesses
            .iter()
            .find(|(k, s)| {
                **k == probe_key
                    && !s.env_stale
                    && s.harness.capabilities().supports_list_sessions
                    && !s.live_list_unanswered
            })
            .or_else(|| {
                self.harnesses.iter().find(|(_, s)| {
                    s.instance_id == instance_id
                        && !s.env_stale
                        && s.harness.capabilities().supports_list_sessions
                        && !s.live_list_unanswered
                })
            })
            .map(|(k, _)| k.clone());
        if let Some(key) = candidate
            && let Some(slot) = self.harnesses.get_mut(&key)
        {
            if slot.harness.is_listing_sessions() {
                if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
                    d.live_list_rescan_wanted = true;
                }
            } else {
                if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
                    d.live_list_rescan_wanted = false;
                }
                if slot.harness.list_sessions()
                    && let Some(d) = self.discovery.by_instance.get_mut(instance_id)
                {
                    d.live_list_owner = Some(key);
                    d.live_list_asked = Some(Instant::now());
                }
            }
            return;
        }
        if !self.store_settled(instance_id) {
            return;
        }
        let Some(known) = self.known_sessions_for_discovery(instance_id, log) else {
            return;
        };
        debug_assert!(
            !self
                .instance_config(instance_id)
                .is_some_and(|inst| !inst.sensitive_env.is_empty() && self.instance_status(inst).keyring_locked),
            "must never start discovery for a keyring-locked instance (ADR 0062)"
        );
        if let Some(runner) = self
            .discovery
            .by_instance
            .get_mut(instance_id)
            .and_then(|d| d.runner.as_mut())
        {
            runner.request_scan(known);
        }
    }

    pub(super) fn on_sessions_listed(
        &mut self,
        key: &HarnessKey,
        result: Result<Vec<ExternalSession>, String>,
        log: &mut Log,
    ) -> Effects {
        let Some(instance_id) = self.discovery.live_list_owner_instance(key) else {
            return Effects::default();
        };
        self.on_store_changed_for(&instance_id);
        let rescan = if let Some(d) = self.discovery.by_instance.get_mut(&instance_id) {
            d.live_list_owner = None;
            d.live_list_asked = None;
            std::mem::take(&mut d.live_list_rescan_wanted)
        } else {
            false
        };
        let sessions = match result {
            Ok(sessions) => sessions,
            Err(_) => {
                self.listing_failed(&instance_id, rescan, log);
                return Effects::default();
            }
        };
        let needs_classify = self
            .discovery
            .by_instance
            .get(&instance_id)
            .and_then(|d| d.runner.as_ref())
            .is_some_and(DiscoveryRunner::needs_classification);
        if needs_classify {
            let Some(known) = self.known_sessions_for_discovery(&instance_id, log) else {
                self.discovery_pass_finished(&instance_id, rescan, PassEnd::Failed);
                return Effects::default();
            };
            let has_unseen = sessions.iter().any(|s| known.unseen(s));
            if has_unseen
                && let Some(runner) = self
                    .discovery
                    .by_instance
                    .get_mut(&instance_id)
                    .and_then(|d| d.runner.as_mut())
            {
                runner.request_classify(sessions, known);
                if rescan {
                    runner.want_rescan();
                }
                return Effects::default();
            }
        }
        let fingerprint = discovery::listing_fingerprint(&sessions);
        if let Some(d) = self.discovery.by_instance.get_mut(&instance_id) {
            d.export_retry_pending = false;
        }
        let applied = self.apply_discovered_sessions(&instance_id, sessions, log);
        if !applied.read_failed {
            self.discovery_writes_done(&instance_id, applied.write_failed);
        }
        self.discovery_pass_finished(
            &instance_id,
            rescan,
            PassEnd::Listed {
                fingerprint,
                changed_after: true,
                progressed: applied.settled,
            },
        );
        applied.effects
    }

    fn known_sessions_for_discovery(&mut self, instance_id: &str, log: &mut Log) -> Option<KnownSessions> {
        let read = self
            .store
            .known_harness_sessions(instance_id)
            .and_then(|known| Ok((known, self.store.quiet_sessions(instance_id)?)));
        let ((mut owned, mut ignored), quiet) = match read {
            Ok(read) => read,
            Err(err) => {
                self.discovery_read_failed(instance_id, &err, log);
                return None;
            }
        };
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            d.read_retry = DISCOVERY_READ_RETRY;
        }
        for slot in self.harnesses.values().filter(|s| s.instance_id == instance_id) {
            for sid in slot.harness.own_session_ids() {
                owned.insert(sid);
            }
        }
        for cid in self.harness_children_for_instance(instance_id) {
            ignored.insert(cid);
        }
        Some(KnownSessions { owned, ignored, quiet })
    }

    fn listing_failed(&mut self, instance_id: &str, rescan: bool, log: &mut Log) {
        self.discovery_pass_finished(instance_id, rescan, PassEnd::Failed);
        let _ = log.write(Event::Error, "could not list external harness sessions");
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id)
            && (d.export_retry_pending || d.write_retry_pending)
        {
            d.schedule.request_followup(Instant::now() + d.listing_retry);
            d.listing_retry = (d.listing_retry * 2).min(DISCOVERY_READ_RETRY_MAX);
        }
    }

    fn discovery_read_failed(&mut self, instance_id: &str, err: &str, log: &mut Log) {
        store_failed(log, err);
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            d.schedule.request(Instant::now() + d.read_retry);
            d.read_retry = (d.read_retry * 2).min(DISCOVERY_READ_RETRY_MAX);
        }
    }

    fn apply_discovered_sessions(
        &mut self,
        instance_id: &str,
        sessions: Vec<ExternalSession>,
        log: &mut Log,
    ) -> Applied {
        let read = self
            .store
            .known_harness_sessions(instance_id)
            .and_then(|known| Ok((known, self.store.quiet_sessions(instance_id)?)));
        let ((known_owned, known_ignored), quiet) = match read {
            Ok(read) => {
                if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
                    d.read_retry = DISCOVERY_READ_RETRY;
                }
                read
            }
            Err(err) => {
                self.discovery_read_failed(instance_id, &err, log);
                return Applied {
                    read_failed: true,
                    ..Applied::default()
                };
            }
        };
        let live_own: HashSet<String> = self
            .harnesses
            .values()
            .filter(|s| s.instance_id == instance_id)
            .flat_map(|s| s.harness.own_session_ids())
            .collect();
        let harness_name = self.instance_config(instance_id).map(|c| c.name.clone());
        let default_mode = self.default_mode();
        let now = unix_now();
        let mut broadcasts = Vec::new();
        let mut create_failed = false;
        let mut settled = false;

        for session in sessions {
            if session.stamp.is_some() && quiet.get(&session.harness_session_id) == session.stamp.as_ref() {
                continue;
            }
            let sid = session.harness_session_id;
            if sid.is_empty() {
                continue;
            }
            if session.is_subagent {
                match self.store.remember_ignored_session(instance_id, &sid, "subagent", now) {
                    Ok(()) => settled |= !known_ignored.contains(&sid),
                    Err(err) => {
                        store_failed(log, &err);
                        create_failed = true;
                    }
                }
                continue;
            }
            if known_ignored.contains(&sid) || self.instance_has_harness_child(instance_id, &sid) {
                continue;
            }
            if live_own.contains(&sid) && !known_owned.contains(&sid) {
                continue;
            }
            match self.store.thread_by_harness_session(instance_id, &sid) {
                Ok(Some((tid, cur_title, _cur_updated, needs_history))) => {
                    if needs_history {
                        let updated = session.updated.unwrap_or(now);
                        match self
                            .store
                            .update_discovered_thread(&tid, session.title.as_deref(), updated)
                        {
                            Ok(true) => {
                                let title = session.title.as_deref().unwrap_or(&cur_title);
                                broadcasts.push(Broadcast {
                                    thread_id: tid.clone(),
                                    message: json!({
                                        "event": "thread-updated",
                                        "thread": tid,
                                        "title": title,
                                    }),
                                });
                            }
                            Ok(false) => {}
                            Err(err) => store_failed(log, &err),
                        }
                    }
                }
                Ok(None) => {
                    let tid = format!("t-{}", sys::random_hex(6));
                    let title = session
                        .title
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Thread");
                    let updated = session.updated.unwrap_or(now);
                    let created = session.created.unwrap_or(updated);
                    match self.store.create_discovered_thread(
                        &tid,
                        title,
                        &session.cwd,
                        Some(instance_id),
                        harness_name.as_deref(),
                        &sid,
                        &default_mode,
                        created,
                        updated,
                    ) {
                        Ok(()) => {
                            settled = true;
                            broadcasts.push(Broadcast {
                                thread_id: tid.clone(),
                                message: json!({
                                    "event": "thread-updated",
                                    "thread": tid,
                                    "title": title,
                                    "instance": instance_id,
                                }),
                            });
                        }
                        Err(err) => {
                            store_failed(log, &err);
                            create_failed = true;
                        }
                    }
                }
                Err(err) => {
                    store_failed(log, &err);
                    create_failed = true;
                }
            }
        }
        Applied {
            effects: Effects {
                broadcasts,
                replies: Vec::new(),
            },
            settled,
            write_failed: create_failed,
            read_failed: false,
        }
    }

    pub(super) fn ensure_history_load(
        &mut self,
        thread_id: &str,
        session_id: &str,
        cwd: &str,
        log: &mut Log,
    ) -> Result<(), (String, String)> {
        let meta = self
            .store
            .thread_meta(thread_id)
            .map_err(|e| ("storage-error".to_string(), e))?
            .ok_or_else(|| ("no-thread".to_string(), format!("There is no thread {thread_id}.")))?;
        let Some(instance_id) = self.resolve_thread_instance(&meta) else {
            return Err(("no-harness".to_string(), "No harness is available.".to_string()));
        };
        if let Err(outcome) = self.resolve_runnable_instance(&instance_id, true, meta.harness_name.as_deref()) {
            let code = outcome
                .reply
                .as_ref()
                .and_then(|r| r["code"].as_str())
                .unwrap_or("no-harness")
                .to_string();
            let msg = outcome
                .reply
                .as_ref()
                .and_then(|r| r["message"].as_str())
                .unwrap_or("The thread's harness is not available.")
                .to_string();
            return Err((code, msg));
        }
        if self.turns.deleting(thread_id) {
            return Err(("working".to_string(), "This thread is being deleted.".to_string()));
        }
        if self.any_free_models_stale_for(&instance_id) {
            return Err((
                "working".to_string(),
                "Lever is restarting the harness after its settings changed; try again when active turns finish."
                    .to_string(),
            ));
        }
        let key = HarnessKey::Thread(thread_id.to_string());
        if let Err(err) = self.ensure_harness(key.clone(), &instance_id, log) {
            return Err(("harness-error".to_string(), err));
        }
        self.clear_idle_since(&key);
        self.discovery
            .loading_history
            .entry(thread_id.to_string())
            .or_insert_with(|| (session_id.to_string(), cwd.to_string()));
        if self.thread_harness(thread_id).is_some_and(|h| h.is_initialized())
            && !self.discovery.dispatched_history.contains(thread_id)
        {
            if self.session_owned_or_loading_elsewhere(&instance_id, thread_id, session_id) {
                self.discovery.loading_history.remove(thread_id);
                return Err((
                    "harness-error".to_string(),
                    "The harness does not support loading session history.".to_string(),
                ));
            }
            let mcp_servers = self.mcp_servers_for_thread(thread_id);
            let loaded = self
                .thread_harness_mut(thread_id)
                .is_some_and(|h| h.load_session_history(thread_id, session_id, cwd, &mcp_servers));
            if !loaded {
                self.discovery.loading_history.remove(thread_id);
                return Err((
                    "harness-error".to_string(),
                    "The harness does not support loading session history.".to_string(),
                ));
            }
            self.discovery.dispatched_history.insert(thread_id.to_string());
        }
        Ok(())
    }

    pub(super) fn dispatch_history_load_for(&mut self, thread_id: &str) -> Effects {
        if self.discovery.dispatched_history.contains(thread_id) {
            return Effects::default();
        }
        let Some((session_id, cwd)) = self.discovery.loading_history.get(thread_id).cloned() else {
            return Effects::default();
        };
        let instance_id = self
            .slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
            .unwrap_or_else(|| crate::settings::OPENCODE_INSTANCE_ID.to_string());
        if self.session_owned_or_loading_elsewhere(&instance_id, thread_id, &session_id) {
            return self.fail_history_load(thread_id, "The harness does not support loading session history.");
        }
        let mcp_servers = self.mcp_servers_for_thread(thread_id);
        let loaded = self
            .thread_harness_mut(thread_id)
            .is_some_and(|h| h.load_session_history(thread_id, &session_id, &cwd, &mcp_servers));
        if loaded {
            self.discovery.dispatched_history.insert(thread_id.to_string());
            Effects::default()
        } else {
            self.fail_history_load(thread_id, "The harness does not support loading session history.")
        }
    }

    pub(super) fn finish_history_loaded(
        &mut self,
        thread_id: &str,
        history: SessionHistory,
        catalog: Option<ModelCatalog>,
        log: &mut Log,
    ) -> Effects {
        self.discovery.loading_history.remove(thread_id);
        self.discovery.dispatched_history.remove(thread_id);
        let mut effects = Effects::default();
        if let Some(cat) = catalog
            && let Some(instance_id) = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string()))
        {
            self.apply_model_catalog(&instance_id, cat, false, log, &mut effects);
        }
        let fallback_title = history
            .turns
            .first()
            .map(|t| initial_title(&t.message))
            .filter(|s| !s.is_empty());
        let chosen_effort = self
            .store
            .thread_meta(thread_id)
            .ok()
            .flatten()
            .and_then(|meta| meta.effort);
        if let Err(err) = self
            .store
            .import_thread_history(thread_id, &history, fallback_title.as_deref(), unix_now())
        {
            store_failed(log, &err);
            if let Some(h) = self.thread_harness_mut(thread_id) {
                h.forget_session(thread_id);
            }
            effects.extend(self.fail_history_waiters(thread_id, "storage-error", &err));
            return effects;
        }
        if chosen_effort.is_none() {
            effects.broadcasts.extend(self.mirror_effort(thread_id, log));
        } else {
            self.note_session_efforts(thread_id);
        }

        let resumed_outcome = self.resume_from_store(thread_id);
        let resumed_reply = resumed_outcome
            .reply
            .unwrap_or_else(|| error_json("storage-error", "Could not read imported thread."));
        let is_resumed = resumed_reply.get("reply").and_then(Value::as_str) == Some("resumed");

        if is_resumed {
            let mut upd = json!({
                "event": "thread-updated",
                "thread": thread_id,
                "title": resumed_reply["title"],
            });
            if let Some(model) = resumed_reply.get("model").and_then(Value::as_str) {
                upd["model"] = json!(model);
            }
            effects.broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: upd,
            });
        }

        let mut remaining_resumes = Vec::new();
        for (peer_id, tid) in std::mem::take(&mut self.discovery.pending_resumes) {
            if tid == thread_id {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: resumed_reply.clone(),
                    subscribe: is_resumed.then(|| thread_id.to_string()),
                });
            } else {
                remaining_resumes.push((peer_id, tid));
            }
        }
        self.discovery.pending_resumes = remaining_resumes;

        let mut remaining_sends = Vec::new();
        let mut ready_sends = Vec::new();
        for item in std::mem::take(&mut self.discovery.pending_sends) {
            if item.thread_id == thread_id {
                ready_sends.push(item);
            } else {
                remaining_sends.push(item);
            }
        }
        self.discovery.pending_sends = remaining_sends;
        for item in ready_sends {
            if item.stopped {
                effects.replies.push(PeerReply {
                    peer_id: item.peer_id,
                    message: error_json(
                        "working",
                        "The thread was stopped before this message was sent. Send it again.",
                    ),
                    subscribe: None,
                });
                continue;
            }
            let mut outcome = self.send_message(item.peer_id, item.is_person, &item.value, false, log);
            if !item.from_thread {
                outcome = self.lift_holds_on_message(outcome, log);
            }
            effects.broadcasts.extend(outcome.broadcasts);
            if let Some(reply) = outcome.reply {
                effects.replies.push(PeerReply {
                    peer_id: item.peer_id,
                    message: reply,
                    subscribe: outcome.subscribe,
                });
            }
        }

        effects
    }

    pub(super) fn fail_history_load(&mut self, thread_id: &str, message: &str) -> Effects {
        self.discovery.loading_history.remove(thread_id);
        self.discovery.dispatched_history.remove(thread_id);
        self.fail_history_waiters(thread_id, "harness-error", message)
    }

    fn fail_history_waiters(&mut self, thread_id: &str, code: &str, message: &str) -> Effects {
        let mut replies = Vec::new();
        let mut remaining_resumes = Vec::new();
        for (peer_id, tid) in std::mem::take(&mut self.discovery.pending_resumes) {
            if tid == thread_id {
                replies.push(PeerReply {
                    peer_id,
                    message: error_json(code, message),
                    subscribe: None,
                });
            } else {
                remaining_resumes.push((peer_id, tid));
            }
        }
        self.discovery.pending_resumes = remaining_resumes;
        let mut remaining_sends = Vec::new();
        for item in std::mem::take(&mut self.discovery.pending_sends) {
            if item.thread_id == thread_id {
                replies.push(PeerReply {
                    peer_id: item.peer_id,
                    message: error_json(code, message),
                    subscribe: None,
                });
            } else {
                remaining_sends.push(item);
            }
        }
        self.discovery.pending_sends = remaining_sends;
        Effects {
            broadcasts: Vec::new(),
            replies,
        }
    }
}

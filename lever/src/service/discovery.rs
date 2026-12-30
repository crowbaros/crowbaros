//! Per-instance external harness session discovery coordination, store
//! settling, retry backoff, and on-demand history import for unopened
//! discovered threads.

use super::decode::SendRequest;
use super::instances::InstanceCoordinator;
use super::wire::{Effects, PeerReply, ReplyFrame, ThreadChange, error_reply, store_failed, thread_updated, unix_now};
use super::{HarnessKey, Service};
use crate::discovery::{
    self, DiscoveryRunner, DiscoverySchedule, DiscoveryWaits, KnownSessions, PassEnd, SessionDiscoverer, StoreWrites,
};
use crate::factory;
use crate::harness::ExternalSession;
use crate::log::{Event, Log};
use crate::project::FolderFingerprint;
use crate::settings;
use crate::store::{NewDiscoveredThread, ThreadMeta};
use crate::sys;
use crate::watcher::StoreWatcher;
use crowbar_protocol::lever::{ErrorCode, HarnessInstanceConfig, SendDelegate};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

const DISCOVERY_READ_RETRY: Duration = Duration::from_secs(1);
const DISCOVERY_READ_RETRY_MAX: Duration = Duration::from_secs(60);
const STORE_SETTLE_QUIET: Duration = Duration::from_secs(1);
const STORE_SETTLE_MAX: Duration = Duration::from_secs(3);
const RETARGET_ATTEMPTS: usize = 4;
const DEFAULT_LIVE_LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// Default debounce after a harness's session store changes on disk before
/// Lever lists its sessions to pick up any started outside Lever.
pub const DEFAULT_DISCOVERY_DEBOUNCE: Duration = DiscoveryWaits::DEFAULT.debounce;

#[derive(Debug, Clone, Copy)]
enum StoreSeen {
    Absent,
    Settling { appeared: Instant, written: Instant },
    Ready,
}

pub(super) struct PendingSend {
    pub(super) client: super::SendClient,
    pub(super) thread_id: String,
    pub(super) request: SendRequest,
    pub(super) stopped: bool,
}

pub(super) struct PendingHistorySetModel {
    pub(super) client: super::SendClient,
    pub(super) thread_id: String,
    pub(super) instance: Option<String>,
    pub(super) model: String,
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
    live_list_asked: Option<(Instant, StoreWrites)>,
    live_list_rescan_wanted: bool,
    read_retry: Duration,
    listing_retry: Duration,
    export_retry_pending: bool,
    unverified: HashMap<String, ExternalSession>,
    write_retry_pending: bool,
    read_retry_pending: bool,
    deferred_until_unlock: bool,
}

impl InstanceDiscovery {
    fn new(
        config: Option<HarnessInstanceConfig>,
        discoverer: Option<Box<dyn SessionDiscoverer>>,
        waits: DiscoveryWaits,
    ) -> Self {
        let runner = discoverer.and_then(|mut d| {
            d.set_waits(waits);
            DiscoveryRunner::new(d).ok()
        });
        let watcher = runner.as_ref().and_then(|runner| {
            StoreWatcher::watch(runner.watch_specs(), runner.needs_classification())
                .ok()
                .flatten()
        });
        let mut schedule = DiscoverySchedule::new(waits.debounce, discovery::DISCOVERY_MAX_WAIT);
        schedule.recheck_after = waits.recheck;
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
            debounce: waits.debounce,
            store_seen,
            live_list_owner: None,
            live_list_asked: None,
            live_list_rescan_wanted: false,
            read_retry: DISCOVERY_READ_RETRY,
            listing_retry: DISCOVERY_READ_RETRY,
            export_retry_pending: false,
            unverified: HashMap::new(),
            write_retry_pending: false,
            read_retry_pending: false,
            deferred_until_unlock: false,
        }
    }

    fn busy(&self) -> bool {
        self.live_list_owner.is_some() || self.runner.as_ref().is_some_and(DiscoveryRunner::in_flight)
    }

    fn next_wait(&self, now: Instant, live_list_timeout: Duration) -> Option<Duration> {
        self.schedule
            .wait(now)
            .filter(|_| !self.busy())
            .into_iter()
            .chain(
                self.live_list_asked
                    .map(|(asked, _)| live_list_timeout.saturating_sub(asked.elapsed())),
            )
            .min()
    }
}

pub(super) struct DiscoveryCoordinator {
    by_instance: BTreeMap<String, InstanceDiscovery>,
    waits: DiscoveryWaits,
    live_list_timeout: Duration,
    /// Discovered threads whose history load is queued or in flight:
    /// `thread_id -> (harness_session_id, cwd)`.
    loading_history: HashMap<String, (String, String)>,
    dispatched_history: HashSet<String>,
    pending_resumes: Vec<(u64, String)>,
    pending_sends: Vec<PendingSend>,
    pending_set_models: Vec<PendingHistorySetModel>,
}

impl DiscoveryCoordinator {
    pub(super) fn new_empty(waits: impl Into<DiscoveryWaits>) -> Self {
        Self {
            by_instance: BTreeMap::new(),
            waits: waits.into(),
            live_list_timeout: DEFAULT_LIVE_LIST_TIMEOUT,
            loading_history: HashMap::new(),
            dispatched_history: HashSet::new(),
            pending_resumes: Vec::new(),
            pending_sends: Vec::new(),
            pending_set_models: Vec::new(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn new_single(
        instance_id: Option<String>,
        discoverer: Option<Box<dyn SessionDiscoverer>>,
        debounce: Duration,
    ) -> Self {
        let mut coord = Self::new_empty(debounce);
        if let (Some(id), Some(disc)) = (instance_id, discoverer) {
            coord
                .by_instance
                .insert(id, InstanceDiscovery::new(None, Some(disc), debounce.into()));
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
                    || self.pending_set_models.iter().any(|p| p.thread_id == *tid)
            }
            HarnessKey::Probe(_) | HarnessKey::Title(_) | HarnessKey::ImageGen(_) => false,
        }
    }

    pub(super) fn has_pending_send(&self, thread_id: &str) -> bool {
        self.pending_sends.iter().any(|p| p.thread_id == thread_id)
    }

    pub(super) fn is_loading_history(&self, thread_id: &str) -> bool {
        self.loading_history.contains_key(thread_id)
    }

    pub(super) fn has_dispatched_history_load(&self, thread_id: &str) -> bool {
        self.dispatched_history.contains(thread_id)
    }

    pub(super) fn has_undispatched_history_load(&self, thread_id: &str) -> bool {
        self.loading_history.contains_key(thread_id) && !self.dispatched_history.contains(thread_id)
    }

    pub(super) fn mark_pending_sends_stopped(&mut self, thread_id: &str) {
        for pending in &mut self.pending_sends {
            if pending.thread_id == thread_id {
                pending.request.secrets.clear();
                pending.stopped = true;
            }
        }
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        self.pending_resumes.retain(|(id, _)| *id != peer_id);
        self.pending_set_models.retain(|item| item.client.peer_id != peer_id);
    }

    pub(super) fn hold_set_model(
        &mut self,
        client: super::SendClient,
        thread_id: &str,
        instance: Option<&str>,
        model: &str,
    ) {
        self.pending_set_models.push(PendingHistorySetModel {
            client,
            thread_id: thread_id.to_string(),
            instance: instance.map(str::to_string),
            model: model.to_string(),
        });
    }

    pub(super) fn take_set_models_waiting_on(&mut self, thread_id: &str) -> Vec<PendingHistorySetModel> {
        let mut waiting = Vec::new();
        let mut remaining = Vec::new();
        for item in std::mem::take(&mut self.pending_set_models) {
            if item.thread_id == thread_id {
                waiting.push(item);
            } else {
                remaining.push(item);
            }
        }
        self.pending_set_models = remaining;
        waiting
    }

    /// The thread of each message kept until its thread's history is read.
    pub(super) fn pending_send_thread_ids(&self) -> impl Iterator<Item = String> + '_ {
        self.pending_sends.iter().map(|s| s.thread_id.clone())
    }

    /// Keeps a peer's resume of a thread until the thread's history is read.
    pub(super) fn hold_resume(&mut self, peer_id: u64, thread_id: &str) {
        self.pending_resumes.push((peer_id, thread_id.to_string()));
    }

    /// Takes the peers whose resume of a thread waited for its history, in
    /// the order they asked.
    pub(super) fn take_resumes_waiting_on(&mut self, thread_id: &str) -> Vec<u64> {
        let mut waiting = Vec::new();
        let mut remaining_resumes = Vec::new();
        for (peer_id, tid) in std::mem::take(&mut self.pending_resumes) {
            if tid == thread_id {
                waiting.push(peer_id);
            } else {
                remaining_resumes.push((peer_id, tid));
            }
        }
        self.pending_resumes = remaining_resumes;
        waiting
    }

    /// Keeps a message until its thread's history is read.
    pub(super) fn hold_send(&mut self, client: super::SendClient, thread_id: &str, request: SendRequest) {
        self.pending_sends.push(PendingSend {
            client,
            thread_id: thread_id.to_string(),
            request,
            stopped: false,
        });
    }

    /// Takes the messages that waited for a thread's history, in the order
    /// they were sent.
    pub(super) fn take_sends_waiting_on(&mut self, thread_id: &str) -> Vec<PendingSend> {
        let mut remaining_sends = Vec::new();
        let mut ready_sends = Vec::new();
        for item in std::mem::take(&mut self.pending_sends) {
            if item.thread_id == thread_id {
                ready_sends.push(item);
            } else {
                remaining_sends.push(item);
            }
        }
        self.pending_sends = remaining_sends;
        ready_sends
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
                    message: error_reply(ErrorCode::HarnessError, message),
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
                    peer_id: item.client.peer_id,
                    message: error_reply(ErrorCode::HarnessError, message),
                    subscribe: None,
                });
            } else {
                remaining_sends.push(item);
            }
        }
        self.pending_sends = remaining_sends;
        let mut remaining_set_models = Vec::new();
        for item in self.pending_set_models.drain(..) {
            if item.thread_id == thread_id {
                replies.push(PeerReply {
                    peer_id: item.client.peer_id,
                    message: error_reply(ErrorCode::HarnessError, message),
                    subscribe: None,
                });
            } else {
                remaining_set_models.push(item);
            }
        }
        self.pending_set_models = remaining_set_models;
    }

    pub(super) fn take_due_instances(&mut self, now: Instant) -> Vec<String> {
        let mut due = Vec::new();
        for (id, inst) in &mut self.by_instance {
            if !inst.busy() && inst.schedule.take_due(now) {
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

impl DiscoveryCoordinator {
    /// A harness that was asked for its sessions is gone: the pass that
    /// waited on it ends failed, and the scan is asked for again.
    pub(super) fn lose_live_list_for(&mut self, key: &HarnessKey) {
        let Some(id) = self.live_list_owner_instance(key) else {
            return;
        };
        let Some(d) = self.by_instance.get_mut(&id) else {
            return;
        };
        d.live_list_asked = None;
        let lost = d.live_list_owner.take().is_some();
        let rescan = std::mem::take(&mut d.live_list_rescan_wanted);
        if lost || rescan {
            self.pass_finished(&id, true, PassEnd::Failed);
        }
    }

    /// Ends a discovery pass of an instance, and asks for another when
    /// `rescan`.
    pub(super) fn pass_finished(&mut self, instance_id: &str, rescan: bool, end: PassEnd) {
        let Some(d) = self.by_instance.get_mut(instance_id) else {
            return;
        };
        let now = Instant::now();
        d.schedule.pass_finished(now, end);
        if rescan {
            d.schedule.request(now + d.debounce);
        }
    }

    /// Reconciles per-instance discovery watchers/runners against the current
    /// settings file.
    pub(super) fn reconcile(&mut self, instances: &InstanceCoordinator) {
        let enabled: Vec<HarnessInstanceConfig> = instances
            .settings()
            .instances
            .iter()
            .filter(|i| i.enabled)
            .cloned()
            .collect();
        let active_ids: HashSet<String> = enabled.iter().map(|i| i.id.clone()).collect();
        self.by_instance.retain(|id, _| active_ids.contains(id));

        for inst in enabled {
            let keep_existing = self.by_instance.get(&inst.id).is_some_and(|existing| {
                existing
                    .config
                    .as_ref()
                    .is_some_and(|old| settings::discovery_settings_equal(old, &inst))
            });
            if keep_existing {
                continue;
            }
            let source = &inst;
            #[cfg(any(test, feature = "test-support"))]
            let source = &instances.discovery_instance_for_test(source);
            let hcfg = settings::to_harness_config(source);
            let disc =
                factory::discoverer_for_harness_with_keyring(&hcfg, instances.keyring(), inst.sensitive_env.clone());
            if disc.is_some() {
                self.by_instance
                    .insert(inst.id.clone(), InstanceDiscovery::new(Some(inst), disc, self.waits));
            } else {
                self.by_instance.remove(&inst.id);
            }
        }
    }

    /// Resumes any discovery scan that was skipped while `instance_id`'s
    /// keyring secrets were locked.
    pub(super) fn resume_deferred_for(&mut self, instance_id: &str) {
        if let Some(d) = self.by_instance.get_mut(instance_id)
            && d.deferred_until_unlock
        {
            d.deferred_until_unlock = false;
            d.schedule.request_followup(Instant::now());
        }
    }
}

impl Service {
    pub(super) fn pending_discovery_send(&self, thread: &str) -> bool {
        self.discovery.has_pending_send(thread)
    }

    pub(super) fn pending_send_delegates(&self) -> impl Iterator<Item = &SendDelegate> {
        self.discovery
            .pending_sends
            .iter()
            .filter(|send| !send.stopped)
            .filter_map(|send| send.request.delegate.as_deref())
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
    #[cfg(any(test, feature = "test-support"))]
    pub fn watcher_fd(&self) -> Option<RawFd> {
        self.watcher_fds().into_iter().next().map(|(_, fd)| fd)
    }

    /// Drains `inotify` events from `instance_id`'s watched store.
    pub fn on_store_changed_for(&mut self, instance_id: &str) {
        let Some(disc) = self.discovery.by_instance.get_mut(instance_id) else {
            return;
        };
        if let Some(writes) = disc.watcher.as_mut().and_then(StoreWatcher::drain_write_bound)
            && let Some(runner) = disc.runner.as_ref()
        {
            let now = Instant::now();
            for _ in 0..RETARGET_ATTEMPTS {
                let targets = runner.watch_specs();
                if disc.watcher.as_ref().is_none_or(|w| w.targets() == targets.as_slice()) {
                    break;
                }
                let Ok(Some(moved)) = StoreWatcher::watch(targets, runner.needs_classification()) else {
                    break;
                };
                disc.watcher = Some(moved);
                disc.schedule.request(now + disc.debounce);
            }
            if let StoreSeen::Settling { written, .. } = &mut disc.store_seen {
                *written = now;
            }
            disc.schedule.store_events(now, disc.busy(), writes);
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
            .filter(|(_, d)| d.live_list_asked.is_some_and(|(asked, _)| asked.elapsed() >= timeout))
            .map(|(id, _)| id.clone())
            .collect();
        for id in overdue {
            let owner = self
                .discovery
                .by_instance
                .get_mut(&id)
                .and_then(|d| d.live_list_owner.take());
            if let Some(owner) = owner {
                self.harnesses.abandon_list_sessions(&owner);
            }
            let _ = log.write(Event::Error, "the harness did not answer a session listing");
            if let Some(d) = self.discovery.by_instance.get_mut(&id) {
                d.live_list_asked = None;
                d.live_list_rescan_wanted = false;
            }
            self.discovery.pass_finished(&id, true, PassEnd::Failed);
        }
    }

    /// Collects completed background discovery for `instance_id`.
    pub(super) fn discovery_ready_for(&mut self, instance_id: &str, log: &mut Log) -> Effects {
        self.on_store_changed_for(instance_id);
        let Some(d) = self.discovery.by_instance.get_mut(instance_id) else {
            return Effects::default();
        };
        let Some(runner) = d.runner.as_mut() else {
            return Effects::default();
        };
        let result = runner.take_result();
        let deferred_ready = runner.take_deferred_rescan();
        if deferred_ready {
            d.schedule.request_followup(Instant::now());
            d.export_retry_pending = true;
        }
        let Some((outcome, rescan)) = result else {
            return Effects::default();
        };
        let Ok((mut found, fingerprint)) = outcome else {
            self.listing_failed(instance_id, rescan, log);
            return Effects::default();
        };
        d.schedule.observe_handoff(&mut found);
        if found.unreadable > 0 {
            let _ = log.write(
                Event::Error,
                &format!("skipped unreadable external session files: {}", found.unreadable),
            );
        }
        if let Some(check) = &found.verification {
            let changed = check.needs_listing(d.schedule.writes);
            let repeated_write = check.relisted && check.listing_writes.is_some();
            for session in found
                .sessions
                .extract_if(check.first.., |s| changed || repeated_write && s.stamp.is_some())
            {
                d.unverified.insert(session.harness_session_id.clone(), session);
            }
            if changed && check.relisted {
                found.more = false;
                found.changed_after = true;
                d.schedule.request_followup(Instant::now() + d.debounce);
            } else if !d.unverified.is_empty() {
                d.schedule.request_followup(Instant::now());
            }
        }
        d.schedule.classification_pending = found.pending;
        d.schedule.rechecking = found.rechecking;
        d.export_retry_pending =
            deferred_ready || found.pending || found.more || found.retry_at.is_some() || !d.unverified.is_empty();
        if let Some(retry) = found.retry_at {
            d.schedule.request_followup(retry);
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
        if !write_failed
            && !applied.read_failed
            && let Some(d) = self.discovery.by_instance.get_mut(instance_id)
        {
            d.schedule
                .follow_export(found.export_write_since, found.listing_write_since);
            if found.more {
                let next = if settled
                    && (found.repeated_confirmation || found.verification.is_some_and(|check| check.relisted))
                {
                    Instant::now()
                } else {
                    Instant::now() + d.debounce
                };
                d.schedule.continue_classification(next, fingerprint, settled);
                return applied.effects;
            }
        }
        self.discovery.pass_finished(
            instance_id,
            rescan,
            PassEnd::Listed {
                fingerprint,
                changed_after: found.changed_after,
                progressed: settled && !found.repeated_confirmation,
            },
        );
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            if settled && found.repeated_confirmation {
                d.schedule.request_followup(Instant::now() + d.debounce);
            }
            if let Some(write) = found.reconcile {
                d.schedule.reconcile_write(Instant::now(), write);
            }
        }
        applied.effects
    }

    /// Collects completed background discovery across all instances (convenience for tests).
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn discovery_ready(&mut self, log: &mut Log) -> Effects {
        let ids: Vec<String> = self.discovery.by_instance.keys().cloned().collect();
        let mut effects = Effects::default();
        for id in ids {
            effects.extend(self.discovery_ready_for(&id, log));
        }
        effects
    }

    fn discovery_writes_done(&mut self, instance_id: &str, failed: bool) {
        let Some(d) = self.discovery.by_instance.get_mut(instance_id) else {
            return;
        };
        d.read_retry_pending = false;
        if failed {
            d.write_retry_pending = true;
            d.schedule.request_followup(Instant::now() + d.listing_retry);
            d.listing_retry = (d.listing_retry * 2).min(DISCOVERY_READ_RETRY_MAX);
        } else if !d.write_retry_pending || !d.export_retry_pending {
            d.write_retry_pending = false;
            d.listing_retry = DISCOVERY_READ_RETRY;
        }
    }

    /// Starts the discovery of each instance whose next pass is due.
    pub(super) fn trigger_due_discovery(&mut self, log: &mut Log) {
        for inst_id in self.discovery.take_due_instances(Instant::now()) {
            self.trigger_discovery_for(&inst_id, log);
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
        if let Some(key) = self.harnesses.live_list_candidate(instance_id)
            && let Some(harness) = self.harnesses.harness_mut(&key)
        {
            if harness.is_listing_sessions() {
                if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
                    d.live_list_rescan_wanted = true;
                }
            } else {
                if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
                    d.live_list_rescan_wanted = false;
                }
                let asked = Instant::now();
                if harness.list_sessions()
                    && let Some(d) = self.discovery.by_instance.get_mut(instance_id)
                {
                    d.live_list_owner = Some(key);
                    d.live_list_asked = Some((asked, d.schedule.writes));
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
            "must never start discovery for a keyring-locked instance"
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
        let Some(d) = self.discovery.by_instance.get_mut(&instance_id) else {
            return Effects::default();
        };
        d.live_list_owner = None;
        let asked = d.live_list_asked.take();
        let rescan = std::mem::take(&mut d.live_list_rescan_wanted);
        let pending = d.export_retry_pending;
        let needs_classify = d.runner.as_ref().is_some_and(DiscoveryRunner::needs_classification);
        let Ok(sessions) = result else {
            self.listing_failed(&instance_id, rescan, log);
            return Effects::default();
        };
        if needs_classify {
            let Some(mut known) = self.known_sessions_for_discovery(&instance_id, log) else {
                self.discovery.pass_finished(&instance_id, rescan, PassEnd::Failed);
                return Effects::default();
            };
            if let Some((started, writes)) = asked {
                known.listing_started = Some(started);
                known.listing_writes = u8::from(known.writes.latest >= Some(started));
                known.writes = writes;
            }
            if (pending || known.listing_writes > 0 || sessions.iter().any(|s| known.unseen(s)))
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
        if applied.read_failed {
            self.discovery.pass_finished(&instance_id, false, PassEnd::Failed);
            return applied.effects;
        }
        self.discovery_writes_done(&instance_id, applied.write_failed);
        self.discovery.pass_finished(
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

    /// Keeps a harness session that is Lever's own and no thread's, as one
    /// of a title's run or of a probe, so that discovery makes no thread of
    /// it.
    pub(super) fn ignore_session(&mut self, instance_id: &str, session_id: &str, reason: &str, log: &mut Log) {
        let ck = self.continuation_key_for_instance(instance_id);
        if let Err(err) =
            self.store
                .ignore_session_with_key(instance_id, session_id, reason, None, ck.as_deref(), unix_now())
        {
            store_failed(log, &err);
        }
    }

    fn known_sessions_for_discovery(&mut self, instance_id: &str, log: &mut Log) -> Option<KnownSessions> {
        let (peers, ck) = self.continuation_peers(instance_id);
        let peer_refs: Vec<&str> = peers.iter().map(String::as_str).collect();
        let read = self
            .store
            .known_harness_sessions_for_peers(&peer_refs, &ck)
            .and_then(|known| Ok((known, self.store.quiet_sessions_for_peers(&peer_refs, &ck)?)));
        let ((mut owned, mut ignored), quiet) = match read {
            Ok(read) => read,
            Err(err) => {
                self.discovery_read_failed(instance_id, &err, log);
                return None;
            }
        };
        let d = self.discovery.by_instance.get_mut(instance_id)?;
        d.read_retry = DISCOVERY_READ_RETRY;
        let writes = d.schedule.writes;
        let unverified = std::mem::take(&mut d.unverified);
        for sid in self.harnesses.own_session_ids_of_peers(&peers) {
            owned.insert(sid);
        }
        for cid in self.harness_children_for_instance(instance_id) {
            ignored.insert(cid);
        }
        Some(KnownSessions {
            owned,
            ignored,
            quiet,
            unverified,
            writes,
            ..KnownSessions::default()
        })
    }

    fn listing_failed(&mut self, instance_id: &str, rescan: bool, log: &mut Log) {
        self.discovery.pass_finished(instance_id, rescan, PassEnd::Failed);
        let _ = log.write(Event::Error, "could not list external harness sessions");
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id)
            && (d.export_retry_pending || d.write_retry_pending || d.read_retry_pending)
        {
            d.schedule.request_followup(Instant::now() + d.listing_retry);
            d.listing_retry = (d.listing_retry * 2).min(DISCOVERY_READ_RETRY_MAX);
        }
    }

    fn discovery_read_failed(&mut self, instance_id: &str, err: &str, log: &mut Log) {
        store_failed(log, err);
        if let Some(d) = self.discovery.by_instance.get_mut(instance_id) {
            d.read_retry_pending = true;
            d.schedule.request_followup(Instant::now() + d.read_retry);
            d.read_retry = (d.read_retry * 2).min(DISCOVERY_READ_RETRY_MAX);
        }
    }

    fn apply_discovered_sessions(
        &mut self,
        instance_id: &str,
        sessions: Vec<ExternalSession>,
        log: &mut Log,
    ) -> Applied {
        let (peers, ck) = self.continuation_peers(instance_id);
        let peer_refs: Vec<&str> = peers.iter().map(String::as_str).collect();
        let ck_opt = (!ck.is_empty()).then_some(ck.as_str());
        let read = self
            .store
            .known_harness_sessions_for_peers(&peer_refs, &ck)
            .and_then(|known| Ok((known, self.store.quiet_sessions_for_peers(&peer_refs, &ck)?)));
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
        let live_own: HashSet<String> = self.harnesses.own_session_ids_of_peers(&peers).collect();
        let Some(harness_name) = self.instance_config(instance_id).map(|c| c.name.clone()) else {
            return Applied::default();
        };
        let relists_for_classification = self
            .discovery
            .by_instance
            .get(instance_id)
            .and_then(|d| d.runner.as_ref())
            .is_some_and(DiscoveryRunner::needs_classification);
        let default_mode = if self.configured_access(instance_id) {
            crowbar_protocol::lever::CHOOSE_ACCESS.to_string()
        } else {
            crate::harness::STARTING_MODE.to_string()
        };
        let now = unix_now();
        let mut broadcasts = Vec::new();
        let mut create_failed = false;
        let mut settled = false;

        for session in sessions {
            if session.stamp.is_some() && quiet.get(&session.harness_session_id) == session.stamp.as_ref() {
                continue;
            }
            let ck_opt = session.continuation_key.as_deref().or(ck_opt);
            let sid = session.harness_session_id;
            if sid.is_empty() {
                continue;
            }
            if session.is_subagent {
                match self
                    .store
                    .ignore_session_with_key(instance_id, &sid, "subagent", None, ck_opt, now)
                {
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
            match self.store.thread_by_harness_session_for_peers(&peer_refs, &ck, &sid) {
                Ok(Some((tid, cur_title, cur_updated, needs_history))) => {
                    if let Some(expected) = ck_opt.filter(|_| needs_history || session.continuation_key.is_some()) {
                        match self.store.thread_session_scope(&tid) {
                            Ok((_, Some(saved))) if saved == expected => {}
                            Ok(_) => continue,
                            Err(err) => {
                                store_failed(log, &err);
                                create_failed = true;
                                continue;
                            }
                        }
                    }
                    if needs_history
                        && !session.relocated_from.is_empty()
                        && !self.thread_busy(&tid)
                        && let Some(key) = ck_opt
                    {
                        match self
                            .store
                            .relocate_discovered_thread(&tid, key, &session.relocated_from, &session.cwd)
                        {
                            Ok(true) => {
                                self.schedule_project_matches();
                                broadcasts.push(thread_updated(
                                    &tid,
                                    ThreadChange {
                                        cwd: Some(session.cwd.clone()),
                                        ..ThreadChange::default()
                                    },
                                ));
                            }
                            Ok(false) => {}
                            Err(err) => {
                                store_failed(log, &err);
                                create_failed = true;
                                continue;
                            }
                        }
                    }
                    let refresh = session.continuation_key.is_some()
                        && !live_own.contains(&sid)
                        && session.updated.is_some_and(|updated| updated >= cur_updated)
                        && !self.thread_busy(&tid);
                    if needs_history || refresh {
                        let updated = match session.updated {
                            Some(at) => at,
                            None if relists_for_classification && session.stamp.is_none() => cur_updated,
                            None => now,
                        };
                        match self.store.update_discovered_thread(
                            &tid,
                            &session.cwd,
                            session.title.as_deref(),
                            updated,
                            refresh,
                        ) {
                            Ok(true) => {
                                let title = session.title.as_deref().unwrap_or(&cur_title);
                                broadcasts.push(thread_updated(
                                    &tid,
                                    ThreadChange {
                                        title: Some(title.to_string()),
                                        ..ThreadChange::default()
                                    },
                                ));
                            }
                            Ok(false) => {}
                            Err(err) => {
                                store_failed(log, &err);
                                create_failed = true;
                            }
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
                    match self.store.create_discovered_thread_with_key(&NewDiscoveredThread {
                        id: &tid,
                        title,
                        cwd: &session.cwd,
                        harness_instance: instance_id,
                        session_continuation_key: ck_opt,
                        harness_name: &harness_name,
                        harness_session_id: &sid,
                        mode: &default_mode,
                        created,
                        updated,
                    }) {
                        Ok(()) => {
                            self.schedule_project_matches();
                            settled = true;
                            broadcasts.push(thread_updated(
                                &tid,
                                ThreadChange {
                                    title: Some(title.to_string()),
                                    instance: Some(instance_id.to_string()),
                                    harness_name: Some(harness_name.clone()),
                                    ..ThreadChange::default()
                                },
                            ));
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

    pub(super) fn hold_history_set_model(
        &mut self,
        client: super::SendClient,
        thread_id: &str,
        instance: Option<&str>,
        model: &str,
    ) {
        self.discovery.hold_set_model(client, thread_id, instance, model);
    }

    pub(super) fn history_instance<'a>(&self, meta: &'a ThreadMeta) -> &'a str {
        let session_inst = meta.session_owner();
        let target_id = meta.harness_instance.as_str();
        if self
            .resolve_session_instance(session_inst, Some(&meta.harness_name))
            .is_err()
            && target_id != session_inst
            && self.effective_session_continuation_key(meta).is_some()
            && self.effective_session_continuation_key(meta) == self.continuation_key_for_instance(target_id)
            && self.resolve_session_instance(target_id, None).is_ok()
        {
            target_id
        } else {
            session_inst
        }
    }

    pub(super) fn ensure_history_load_on(
        &mut self,
        thread_id: &str,
        session_id: &str,
        cwd: &str,
        instance_id: &str,
        folder: Option<FolderFingerprint>,
        log: &mut Log,
    ) -> Result<(), (ErrorCode, String)> {
        let meta = self
            .recorded()
            .meta(thread_id)
            .map_err(|e| (ErrorCode::StorageError, e))?
            .ok_or_else(|| (ErrorCode::NoThread, format!("There is no thread {thread_id}.")))?;
        if let Err(outcome) = self.resolve_session_instance(instance_id, Some(&meta.harness_name)) {
            let code = outcome
                .reply
                .as_ref()
                .and_then(ReplyFrame::refusal_code)
                .cloned()
                .unwrap_or(ErrorCode::NoHarness);
            let msg = outcome
                .reply
                .as_ref()
                .and_then(ReplyFrame::refusal_message)
                .unwrap_or("The thread's harness is not available.")
                .to_string();
            return Err((code, msg));
        }
        if self.recorded().being_deleted(thread_id) {
            return Err((ErrorCode::Working, "This thread is being deleted.".to_string()));
        }
        if self.any_free_models_stale_for(instance_id) {
            return Err((
                ErrorCode::Working,
                "Lever is restarting the harness after its settings changed; try again when active turns finish."
                    .to_string(),
            ));
        }
        if let Some(folder) = folder {
            self.select_session_folder(thread_id, instance_id, cwd, folder, log)?;
        }
        if let Some((loading, dir)) = self.discovery.loading_history.get(thread_id) {
            return if loading == session_id && dir == cwd {
                Ok(())
            } else {
                Err((ErrorCode::Working, "The thread is loading another session.".into()))
            };
        }
        let key = HarnessKey::Thread(thread_id.to_string());
        if let Err(err) = self.ensure_harness(key.clone(), instance_id, log) {
            return Err((ErrorCode::HarnessError, err.message));
        }
        self.note_starting_session_folder(thread_id, folder);
        self.clear_idle_since(&key);
        self.discovery
            .loading_history
            .insert(thread_id.to_string(), (session_id.to_string(), cwd.to_string()));
        if self
            .thread_harness(thread_id)
            .is_some_and(|h| h.is_initialized() && !h.has_background_archive())
        {
            if self.session_owned_or_loading_elsewhere(instance_id, thread_id, session_id)
                || self.session_disputed(instance_id, session_id)
            {
                self.discovery.loading_history.remove(thread_id);
                return Err((
                    ErrorCode::HarnessError,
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
                    ErrorCode::HarnessError,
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
        if self.session_owned_or_loading_elsewhere(&instance_id, thread_id, &session_id)
            || self.session_disputed(&instance_id, &session_id)
        {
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

    pub(super) fn fail_history_load(&mut self, thread_id: &str, message: &str) -> Effects {
        self.discovery.loading_history.remove(thread_id);
        self.discovery.dispatched_history.remove(thread_id);
        self.fail_history_waiters(thread_id, ErrorCode::HarnessError, message)
    }

    pub(super) fn fail_history_waiters(&mut self, thread_id: &str, code: ErrorCode, message: &str) -> Effects {
        let mut replies = Vec::new();
        for peer_id in self.discovery.take_resumes_waiting_on(thread_id) {
            replies.push(PeerReply {
                peer_id,
                message: error_reply(code.clone(), message),
                subscribe: None,
            });
        }
        for item in self.discovery.take_sends_waiting_on(thread_id) {
            replies.push(PeerReply {
                peer_id: item.client.peer_id,
                message: error_reply(code.clone(), message),
                subscribe: None,
            });
        }
        for item in self.discovery.take_set_models_waiting_on(thread_id) {
            replies.push(PeerReply {
                peer_id: item.client.peer_id,
                message: error_reply(code.clone(), message),
                subscribe: None,
            });
        }
        Effects {
            broadcasts: Vec::new(),
            replies,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{Listing, RECONCILE_AFTER};
    use crowbar_fs::dir_watcher::Target;

    struct EmptyStore;

    impl SessionDiscoverer for EmptyStore {
        fn watch_specs(&self) -> Vec<Target> {
            Vec::new()
        }

        fn has_store_data(&self) -> bool {
            false
        }

        fn list_sessions(&self) -> Result<Listing, String> {
            Ok(Listing::default())
        }
    }

    #[test]
    fn stop_drops_attached_values_before_a_delayed_history_read_returns() {
        let mut coordinator = DiscoveryCoordinator::new_empty(DEFAULT_DISCOVERY_DEBOUNCE);
        let client = crate::service::SendClient {
            peer_id: 7,
            caller: crate::service::SendCaller::Person,
            from_surface: true,
        };
        for thread in ["t-1", "t-2"] {
            let mut request = SendRequest::to_thread(thread, "Continue").ok().unwrap();
            request
                .secrets
                .insert("Key".into(), crowbar_protocol::lever::SecretValue::new("dummy-only"));
            coordinator.hold_send(client, thread, request);
        }
        coordinator.mark_pending_sends_stopped("t-1");
        let first = coordinator.take_sends_waiting_on("t-1").pop().unwrap();
        assert!(first.stopped && first.request.secrets.is_empty());
        let other = coordinator.take_sends_waiting_on("t-2").pop().unwrap();
        assert!(!other.stopped && other.request.secrets.len() == 1);
    }

    #[test]
    fn a_due_recheck_waits_for_the_pass_in_flight_without_waking_the_loop() {
        let start = Instant::now();
        let due = start + RECONCILE_AFTER;
        let mut coordinator = DiscoveryCoordinator::new_empty(DEFAULT_DISCOVERY_DEBOUNCE);
        let mut running = InstanceDiscovery::new(None, Some(Box::new(EmptyStore)), coordinator.waits);
        running.schedule.reconcile_write(start, start);
        running
            .runner
            .as_mut()
            .unwrap()
            .request_classify(Vec::new(), KnownSessions::default());
        coordinator.by_instance.insert("running".into(), running);
        let mut idle = InstanceDiscovery::new(None, None, coordinator.waits);
        idle.schedule.request(due);
        coordinator.by_instance.insert("idle".into(), idle);

        assert_eq!(coordinator.take_due_instances(due), ["idle"]);
        assert_eq!(coordinator.next_wait(due), None);
        let running = coordinator.by_instance.get_mut("running").unwrap();
        let runner = running.runner.as_mut().unwrap();
        let mut fd = libc::pollfd {
            fd: runner.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(sys::poll(std::slice::from_mut(&mut fd), 20_000).unwrap(), 1);
        assert!(matches!(runner.take_result(), Some((Ok(_), false))));
        assert_eq!(coordinator.next_wait(due), Some(Duration::ZERO));
        assert_eq!(coordinator.take_due_instances(due), ["running"]);
        assert_eq!(
            coordinator.by_instance["running"].schedule.writes.background,
            Some(start)
        );
        assert!(coordinator.take_due_instances(due).is_empty());
    }

    #[test]
    fn a_live_listing_keeps_its_timeout_when_a_recheck_comes_due() {
        let start = Instant::now();
        let due = start + RECONCILE_AFTER;
        let mut coordinator = DiscoveryCoordinator::new_empty(DEFAULT_DISCOVERY_DEBOUNCE);
        let mut live = InstanceDiscovery::new(None, None, coordinator.waits);
        live.live_list_owner = Some(HarnessKey::Probe("live".into()));
        live.live_list_asked = Some((start, StoreWrites::default()));
        live.schedule.reconcile_write(start, start);
        coordinator.by_instance.insert("live".into(), live);

        assert!(coordinator.next_wait(due).is_some_and(|wait| !wait.is_zero()));
        assert!(coordinator.take_due_instances(due).is_empty());
        coordinator.live_list_timeout = Duration::ZERO;
        assert_eq!(coordinator.next_wait(due), Some(Duration::ZERO));
        let live = coordinator.by_instance.get_mut("live").unwrap();
        live.live_list_owner = None;
        live.live_list_asked = None;
        assert_eq!(coordinator.take_due_instances(due), ["live"]);
    }
}

//! Harness instance management: settings file loading/watching, instance
//! probing, last-pick persistence, and Lever's instance-management wire
//! operations.

mod access;
pub(super) use access::{collect_instance_access, handle_instance_access};
mod mcp;
pub(super) use mcp::McpOperation;
mod ops;
mod projects;
mod providers;
#[cfg(any(test, feature = "test-support"))]
pub(super) mod test_stores;

use providers::{Capabilities, ProviderKeys};

pub(super) use projects::{
    ActionFolders, AssignmentAccess, AssignmentCheck, AutomaticCopy, AutomaticStart, COPY_CHANGED, CancelledCopy,
    CheckedActions, CheckedTaskCopy, CopyCompletion, CopyOrder, CopyOrders, DesktopCheck, DirectoryRequest,
    FolderRules, GroupResume, ImageScope, LaunchCallerFolder, LaunchCopyJoin, Preparing, ProjectCaller, ProjectCheck,
    ProjectMove, ProjectResult, ProjectScope, RecoveryCheck, RequestKey, ScopeCheck, ScopeStart, Slot, StartCheck,
    StartCopy, VerifiedScope,
};
pub(super) use providers::ResolvedImageTarget;

use super::Service;
use super::wire::{ACTIVITY, Broadcast, Effects, PeerReply, ReplyFrame, default_cwd, store_failed};
use crate::factory;
use crate::harness::AccountRequest;
use crate::keyring::{KEYRING_LOCKED_DETAIL, Keyring, KeyringError, KeyringSignal};
use crate::log::{Event, Log};
use crate::probe::{InstanceProber, ProbeBatchResults, ProbeResult, ProbeRunner};
use crate::settings::{self, LeverSettings, ReloadOutcome, SettingsManager};
use crate::skills::{SkillsSync, SkillsSyncWorker, skill_targets_changed};
use crowbar_protocol::lever::{
    CapabilityStatus, ErrorCode, HarnessInstanceConfig, InstanceState, InstancesSnapshot, LastPick, Reply as WireReply,
    SecretValue,
};
use std::collections::{HashMap, HashSet};
use std::os::fd::RawFd;
use std::sync::Arc;

#[cfg(test)]
type CopySync = Box<dyn Fn(&std::fs::File) -> std::io::Result<()> + Send>;

/// Coordinates Lever's harness instance settings, background version/sign-in
/// probing, keyring access, and persisted `last_pick`.
pub(super) struct InstanceCoordinator {
    settings: SettingsManager,
    #[cfg(any(test, feature = "test-support"))]
    store_home_for_test: Option<std::path::PathBuf>,
    keyring: Arc<dyn Keyring>,
    keyring_signal: Option<KeyringSignal>,
    last_desktop_locked: bool,
    probe_runner: Option<ProbeRunner>,
    probed: HashMap<String, ProbeResult>,
    before_lock: HashMap<String, ProbeResult>,
    first_checks: HashMap<String, FirstCheck>,
    launches_during_checks: HashMap<String, u64>,
    changed_names: HashSet<String>,
    /// Peers waiting for an `instances` or `check-instances` reply once the
    /// probe generation `>= target_gen` finishes: `(peer_id, is_person, target_gen)`.
    pending_checks: Vec<(u64, bool, u64)>,
    projects: Vec<projects::PendingProject>,
    ready_projects: std::vec::IntoIter<projects::CheckedProject>,
    copies: Vec<projects::PendingCopy>,
    #[cfg(any(test, feature = "test-support"))]
    copies_held_for_test: bool,
    #[cfg(test)]
    sync_copy_removal_for_test: Option<CopySync>,
    preparing: Vec<projects::Preparing>,
    start_copies: Vec<projects::StartCopy>,
    unused_copies: projects::UnusedCopies,
    match_projects: bool,
    project_watchers: HashSet<u64>,
    next_project_scan: Option<std::time::Instant>,
    last_report_folder: String,
    /// Most recent probe generation completed.
    completed_gen: u64,
    /// Latest probe generation requested.
    requested_gen: u64,
    /// Probe generation queued for the latest settings change; older in-flight
    /// probe batches must not overwrite newer `probed` entries.
    settings_probe_gen: u64,
    /// Last harness instance, Model, and effort picked by the person.
    last_pick: LastPick,
    /// Whether this service builds per-instance discoverers dynamically from
    /// settings (true in production and settings-file runs; false when a test
    /// injects a single fake discoverer via `Service::new`).
    dynamic_discovery: bool,
    /// Optional off-loop synchronizer keeping read-only OS skill symlinks in
    /// sync with configured harness instances.
    skills_sync: Option<SkillsSyncWorker>,
    /// Cached per-instance continuation keys refreshed whenever settings load
    /// or change so hot-path ownership checks avoid filesystem syscalls.
    continuation_keys: HashMap<String, String>,
    access: Option<access::Pending>,
    mcp: Option<mcp::Pending>,
    mcp_cleanup: mcp::Cleanup,
    mcp_refresh: mcp::Refresh,
    mcp_preview: Option<crate::shared_mcp::import::Lease>,
    provider_keys: ProviderKeys,
    last_capabilities: Option<CapabilityStatus>,
}

enum FirstCheck {
    Pending,
    Replacement(u64),
}

fn checks_sign_in(inst: &HarnessInstanceConfig) -> bool {
    inst.enabled && inst.kind.tracks_signin() && factory::describe(inst.kind).probe_account.is_some()
}

fn same_keys(previous: &[String], current: &[String]) -> bool {
    previous.len() == current.len() && current.iter().all(|key| previous.contains(key))
}

fn clear_account_answer(probe: &mut ProbeResult) {
    probe.account = None;
    probe.signed_in_as = None;
    probe.confirmed_by = None;
    probe.state = InstanceState::NotSignedIn;
    probe.state_detail = None;
}

fn keep_account_answer(probe: &mut ProbeResult, confirmed: ProbeResult) {
    probe.state = confirmed.state;
    probe.confirmed_by = confirmed.confirmed_by;
    probe.signed_in_as = confirmed.signed_in_as;
    probe.account = confirmed.account;
    probe.state_detail = None;
}

enum SettingsChange<'a> {
    Reload,
    Edit,
    Secret(&'a str),
}

impl SettingsChange<'_> {
    fn same_launch(&self, old: &HarnessInstanceConfig, new: &HarnessInstanceConfig) -> bool {
        !matches!(self, Self::Secret(id) if *id == new.id) && settings::launch_settings_equal(old, new)
    }
}

fn start_worker<T: Send + 'static>(
    wake: crate::sys::WakeSender,
    action: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<std::sync::mpsc::Receiver<T>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("lever-instance".into())
        .spawn(move || {
            if let Ok(result) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action)) {
                let _ = tx.send(result);
            }
            drop(tx);
            wake.wake();
        })?;
    Ok(rx)
}

fn compute_continuation_keys(
    settings: &LeverSettings,
    #[cfg(any(test, feature = "test-support"))] store_home_for_test: Option<&std::path::Path>,
) -> HashMap<String, String> {
    let home = std::path::PathBuf::from(default_cwd());
    settings
        .instances
        .iter()
        .map(|inst| {
            #[cfg(any(test, feature = "test-support"))]
            let inst = &test_stores::store_instance(inst, store_home_for_test);
            (
                inst.id.clone(),
                factory::describe(inst.kind).continuation_key(inst, &home),
            )
        })
        .collect()
}

impl InstanceCoordinator {
    pub(super) fn skills(&self) -> Option<SkillsSync> {
        self.skills_sync.as_ref().map(|worker| worker.targets().clone())
    }

    pub(super) fn project_revision(&self) -> u64 {
        self.settings.project_revision()
    }

    pub(super) fn project_settings_current(&self, revision: u64) -> bool {
        self.project_revision() == revision && self.settings.error().is_none() && self.settings.backing_file_unchanged()
    }

    pub(super) fn new(
        settings: SettingsManager,
        prober: Box<dyn InstanceProber>,
        keyring: Arc<dyn Keyring>,
        last_pick: LastPick,
        dynamic_discovery: bool,
        run_initial_probe: bool,
        #[cfg(any(test, feature = "test-support"))] store_home_for_test: Option<std::path::PathBuf>,
    ) -> Self {
        let mut probed = HashMap::new();
        for inst in &settings.settings().instances {
            probed.insert(inst.id.clone(), prober.quick_probe(inst));
        }
        let mut probe_runner = ProbeRunner::new(prober).ok();
        let mut first_checks = HashMap::new();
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
            first_checks.extend(
                settings
                    .settings()
                    .instances
                    .iter()
                    .filter(|inst| checks_sign_in(inst))
                    .map(|inst| (inst.id.clone(), FirstCheck::Pending)),
            );
            requested_gen = runner.request_probe(settings.settings().instances.clone());
            if settings_probe_gen == 0 {
                settings_probe_gen = requested_gen;
            }
        }
        let continuation_keys = compute_continuation_keys(
            settings.settings(),
            #[cfg(any(test, feature = "test-support"))]
            store_home_for_test.as_deref(),
        );
        let mut provider_keys = ProviderKeys::default();
        provider_keys.refresh(
            probe_runner.as_ref().map(ProbeRunner::wake_sender),
            Arc::clone(&keyring),
            &settings.settings().providers,
        );
        Self {
            mcp_refresh: mcp::Refresh::new(&settings.settings().mcp_servers, settings.path()),
            settings,
            #[cfg(any(test, feature = "test-support"))]
            store_home_for_test,
            keyring,
            keyring_signal: None,
            last_desktop_locked: false,
            probe_runner,
            probed,
            before_lock: HashMap::new(),
            first_checks,
            launches_during_checks: HashMap::new(),
            changed_names: HashSet::new(),
            pending_checks: Vec::new(),
            projects: Vec::new(),
            ready_projects: Default::default(),
            copies: Vec::new(),
            #[cfg(any(test, feature = "test-support"))]
            copies_held_for_test: false,
            #[cfg(test)]
            sync_copy_removal_for_test: None,
            preparing: Vec::new(),
            start_copies: Vec::new(),
            unused_copies: projects::UnusedCopies::default(),
            match_projects: true,
            project_watchers: HashSet::new(),
            next_project_scan: None,
            last_report_folder: String::new(),
            completed_gen: 0,
            requested_gen,
            settings_probe_gen,
            last_pick,
            dynamic_discovery,
            skills_sync: None,
            continuation_keys,
            access: None,
            mcp: None,
            mcp_cleanup: mcp::Cleanup::default(),
            mcp_preview: None,
            provider_keys,
            last_capabilities: None,
        }
    }

    fn refresh_provider_keys(&mut self) {
        self.provider_keys.refresh(
            self.probe_runner.as_ref().map(ProbeRunner::wake_sender),
            Arc::clone(&self.keyring),
            &self.settings.settings().providers,
        );
    }

    pub(super) fn on_peer_gone(&mut self, peer_id: u64) {
        self.pending_checks.retain(|(p, _, _)| *p != peer_id);
        self.provider_keys.forget(peer_id);
        if let Some(pending) = &mut self.mcp {
            pending.forget(peer_id);
        }
        if self.project_watchers.remove(&peer_id) && self.project_watchers.is_empty() {
            self.next_project_scan = None;
        }
        for job in &mut self.projects {
            job.forget(peer_id);
        }
        for job in &mut self.copies {
            job.forget(peer_id);
        }
        for entry in &mut self.preparing {
            entry.forget(peer_id);
        }
    }

    /// The settings Lever runs with now.
    pub(super) fn settings(&self) -> &LeverSettings {
        self.settings.settings()
    }

    /// Why the settings file could not be read, when Lever kept the last
    /// good settings over it.
    pub(super) fn settings_error(&self) -> Option<&str> {
        self.settings.error()
    }

    pub(super) fn project_budgets(&self) -> Option<&crowbar_protocol::lever::ProjectBudgets> {
        self.settings.project_budgets()
    }

    /// Where the settings file is, when the settings are kept in one.
    pub(super) fn settings_path(&self) -> Option<String> {
        self.settings.path_string()
    }

    /// Makes `next` the settings Lever runs with and writes them to the
    /// settings file.
    pub(super) fn save_settings(&mut self, next: LeverSettings) -> Result<(), String> {
        self.settings.save(next)?;
        self.refresh_continuation_keys();
        Ok(())
    }

    pub(super) fn refresh_continuation_keys(&mut self) {
        self.continuation_keys = compute_continuation_keys(
            self.settings.settings(),
            #[cfg(any(test, feature = "test-support"))]
            self.store_home_for_test.as_deref(),
        );
    }

    pub(super) fn continuation_key(&self, instance_id: &str) -> Option<&str> {
        self.continuation_keys.get(instance_id).map(String::as_str)
    }

    pub(super) fn continuation_peers(&self, instance_id: &str) -> (Vec<String>, String) {
        let Some(ck) = self.continuation_keys.get(instance_id) else {
            return (vec![instance_id.to_string()], String::new());
        };
        let mut peers: Vec<String> = self
            .settings
            .settings()
            .instances
            .iter()
            .filter(|inst| self.continuation_keys.get(&inst.id).map(String::as_str) == Some(ck.as_str()))
            .map(|inst| inst.id.clone())
            .collect();
        if !peers.iter().any(|p| p == instance_id) {
            peers.push(instance_id.to_string());
        }
        (peers, ck.clone())
    }

    pub(super) fn instances_matching_continuation_key(&self, key: &str) -> Vec<String> {
        self.settings
            .settings()
            .instances
            .iter()
            .filter(|inst| self.continuation_keys.get(&inst.id).map(String::as_str) == Some(key))
            .map(|inst| inst.id.clone())
            .collect()
    }

    /// What the person picked last: instance, Model, and effort.
    pub(super) fn last_pick(&self) -> &LastPick {
        &self.last_pick
    }

    /// What Lever last found of an instance: installed, version, sign-in,
    /// and keyring.
    pub(super) fn probe_of(&self, instance_id: &str) -> Option<&ProbeResult> {
        self.probed.get(instance_id)
    }

    pub(super) fn checking_sign_in(&self, id: &str) -> bool {
        self.first_checks.contains_key(id)
    }

    fn predates_launch(&self, id: &str, generation: u64) -> bool {
        matches!(self.first_checks.get(id), Some(FirstCheck::Replacement(first)) if generation < *first)
    }

    fn active_check(&self, id: &str) -> Option<u64> {
        self.probe_runner
            .as_ref()?
            .awaiting_full_generation(id)
            .filter(|generation| *generation >= self.settings_probe_gen && !self.predates_launch(id, *generation))
    }

    fn request_launch_check(&mut self, id: &str, active: Option<u64>) {
        if let Some(inst) = self.settings.settings().instance(id)
            && let Some(runner) = self.probe_runner.as_mut()
        {
            let generation = active.unwrap_or_else(|| runner.request_probe(vec![inst.clone()]));
            self.requested_gen = self.requested_gen.max(generation);
            self.first_checks
                .insert(id.to_owned(), FirstCheck::Replacement(generation));
            for (_, _, target) in &mut self.pending_checks {
                *target = (*target).max(generation);
            }
        }
    }

    fn accepts_check(&mut self, id: &str, generation: u64, result: &ProbeResult) -> bool {
        if self.predates_launch(id, generation) {
            return false;
        }
        if self.launches_during_checks.remove(id) == Some(generation)
            && let Some(launch) = self.probed.get(id)
            && (result.keyring_locked || !same_keys(&launch.sensitive_env_set, &result.sensitive_env_set))
        {
            let newer = self.active_check(id).filter(|active| *active > generation);
            self.request_launch_check(id, newer);
            return false;
        }
        true
    }

    fn reconcile_sign_in_keys(&mut self, id: &str, locked: bool, keys: &[String]) -> (bool, Option<ProbeResult>) {
        if !self.settings().instance(id).is_some_and(checks_sign_in) {
            return (false, None);
        }
        let previous = self
            .probed
            .get(id)
            .filter(|probe| probe.keyring_probed && !probe.keyring_locked);
        if locked {
            if let Some(previous) = previous {
                self.before_lock.insert(id.to_owned(), previous.clone());
            }
            return (false, None);
        }
        let Some(previous) = self.before_lock.remove(id).or_else(|| previous.cloned()) else {
            return (false, None);
        };
        if !same_keys(&previous.sensitive_env_set, keys) {
            return (true, None);
        }
        (false, previous.confirmed_by.is_some().then_some(previous))
    }

    fn mark_sign_in_check(&mut self, inst: &HarnessInstanceConfig) -> bool {
        if self.probe_runner.is_some()
            && checks_sign_in(inst)
            && self
                .probe_of(&inst.id)
                .is_some_and(|probe| matches!(probe.state, InstanceState::NotSignedIn | InstanceState::SignedIn))
            && let std::collections::hash_map::Entry::Vacant(check) = self.first_checks.entry(inst.id.clone())
        {
            check.insert(FirstCheck::Pending);
            return true;
        }
        false
    }

    fn probing(&self) -> bool {
        self.probe_runner.as_ref().is_some_and(ProbeRunner::in_flight)
    }

    pub(super) fn checking(&self) -> bool {
        self.probing() && self.completed_gen < self.requested_gen
    }

    pub(super) fn probe_generation(&self) -> (u64, u64) {
        (self.completed_gen, self.requested_gen)
    }

    /// Whether Lever has asked the keyring about an instance's secrets. An
    /// instance with no probe yet counts as asked when it declares none.
    pub(super) fn keyring_probed(&self, inst: &HarnessInstanceConfig) -> bool {
        self.probed
            .get(&inst.id)
            .map_or(inst.sensitive_env.is_empty(), |p| p.keyring_probed)
    }

    pub(super) fn record_launch_keys(&mut self, id: &str, keys: Vec<String>) -> bool {
        let active = self.active_check(id);
        let Some(inst) = self.settings.settings().instance(id) else {
            return false;
        };
        let Some(probe) = self.probed.get_mut(id) else {
            return false;
        };
        let known = probe.keyring_probed && !probe.keyring_locked;
        let checks = checks_sign_in(inst);
        if checks && let Some(generation) = active {
            self.launches_during_checks.insert(id.to_owned(), generation);
        }
        if known && (!checks || same_keys(&probe.sensitive_env_set, &keys)) {
            return false;
        }
        probe.sensitive_env_set = keys;
        probe.keyring_probed = true;
        if known {
            clear_account_answer(probe);
        }
        if known || self.first_checks.contains_key(id) {
            if active.is_some() {
                self.first_checks.insert(id.to_owned(), FirstCheck::Pending);
            } else {
                self.request_launch_check(id, None);
            }
        }
        known
    }

    /// Reads an instance's secrets from the keyring, as the environment its
    /// harness starts with.
    pub(super) fn secret_env(&self, inst: &HarnessInstanceConfig) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        self.keyring.read_env(&inst.id, &inst.sensitive_env)
    }

    /// The keyring a discoverer reads an instance's secrets from.
    pub(super) fn keyring(&self) -> Arc<dyn Keyring> {
        Arc::clone(&self.keyring)
    }

    /// Notes who a live harness session says is signed in to an instance,
    /// and says whether that changed what Lever holds of it. An instance
    /// that is not installed, unsupported, off, or locked stays as it is.
    pub(super) fn note_account(
        &mut self,
        instance_id: &str,
        request: AccountRequest,
        authenticated: bool,
        who: Option<String>,
    ) -> bool {
        let Some(instance) = self.settings.settings().instance(instance_id) else {
            return false;
        };
        let Some(probe) = self.probed.get_mut(instance_id) else {
            return false;
        };
        if probe.confirmed_by >= Some(request)
            || matches!(
                probe.state,
                InstanceState::NotInstalled
                    | InstanceState::UnsupportedVersion
                    | InstanceState::Off
                    | InstanceState::Locked
            )
        {
            return false;
        }
        let state =
            if authenticated || crate::probe::sensitive_env_implies_signin(instance.kind, &probe.sensitive_env_set) {
                InstanceState::SignedIn
            } else {
                InstanceState::NotSignedIn
            };
        probe.confirmed_by = Some(request);
        if probe.state == state && probe.signed_in_as == who {
            return false;
        }
        probe.state = state;
        probe.signed_in_as = who;
        probe.account = None;
        probe.state_detail = None;
        true
    }
}

/// Generic surface-safe settings error message (never discloses the person's
/// home path on the surface socket).
pub(super) const SURFACE_SETTINGS_ERROR: &str =
    "Lever's harness settings file could not be read; keeping last good settings.";

/// Strips person-private fields (`program`, `config_dir`, `args`, `env`,
/// `sensitive_env`, `watch_paths`, `signed_in_as`, `state_detail`,
/// `settings_path`, `delegation`, `project_delegation`, and path details in `settings_error`) from an
/// `InstancesSnapshot` before sending it over the surface (`crowbar-shell`)
/// socket.
pub(crate) fn sanitize_snapshot_for_surface(mut snapshot: InstancesSnapshot) -> InstancesSnapshot {
    snapshot.settings_path = None;
    snapshot.delegation = Default::default();
    snapshot.project_delegation.clear();
    snapshot.copy_retention = Default::default();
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

impl Service {
    pub(super) fn manage_mcp(&mut self, peer: u64, operation: McpOperation) -> super::wire::RequestOutcome {
        self.instances.manage_mcp(peer, operation)
    }

    pub(super) fn next_mcp_refresh(&self) -> Option<std::time::Duration> {
        if self.instances.mcp.is_some() {
            return None;
        }
        self.instances.mcp_refresh.wait()
    }

    pub(super) fn refresh_mcp_tools(&mut self) {
        self.instances.refresh_mcp_tools();
    }

    pub(super) fn collect_mcp(&mut self) -> Effects {
        self.instances.collect_mcp()
    }

    pub(super) fn capabilities(&mut self) -> Capabilities<'_> {
        let states = self
            .instances
            .settings()
            .instances
            .iter()
            .filter(|inst| inst.enabled && factory::native_image_generator(inst.kind).is_some())
            .map(|inst| (inst.id.clone(), self.instance_status(inst).state.for_work(inst.kind)))
            .collect();
        Capabilities::new(&mut self.instances, &self.store, states)
    }

    pub(super) fn capability_broadcast_if_changed(&mut self) -> Option<Broadcast> {
        self.capabilities().capability_broadcast_if_changed()
    }

    pub(super) fn copy_removal_check(&self) -> settings::CopyRemovalCheck {
        self.instances.settings.copy_removal_check()
    }

    pub(super) fn settings_file_unchanged(&self) -> bool {
        !self.instances.provider_keys.writing() && self.instances.settings.backing_file_unchanged()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn settings_snapshot(&self) -> &LeverSettings {
        self.instances.settings()
    }

    pub(super) fn take_renamed_instances(&mut self) -> HashSet<String> {
        std::mem::take(&mut self.instances.changed_names)
    }

    pub(super) fn instance_probe_generation(&self) -> (u64, u64) {
        self.instances.probe_generation()
    }

    /// Pollable `inotify` descriptor watching `~/.config/crowbaros/lever.json`.
    pub fn settings_watcher_fd(&self) -> Option<RawFd> {
        self.instances.settings.watcher_fd()
    }

    pub(super) fn settings_reload_pending(&self) -> bool {
        self.instances.settings.reload_pending()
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

    /// Configures the OS-skill symlink synchronizer, performs an initial sync
    /// before the event loop runs, and spawns its background worker for later
    /// settings updates.
    pub fn set_skills_sync(&mut self, sync: SkillsSync, log: &mut Log) {
        let worker = SkillsSyncWorker::start(sync, &self.instances.settings.settings().instances);
        for warning in worker.drain_new_warnings() {
            let _ = log.write(Event::Error, &warning);
        }
        self.instances.skills_sync = Some(worker);
    }

    /// Waits for any queued background OS-skill sync to finish.
    #[cfg(any(test, feature = "test-support"))]
    pub fn flush_skills_sync(&self) {
        if let Some(worker) = self.instances.skills_sync.as_ref() {
            worker.wait_idle();
        }
    }

    fn drain_skill_sync_warnings(&self, log: &mut Log) {
        let Some(worker) = self.instances.skills_sync.as_ref() else {
            return;
        };
        for warning in worker.drain_new_warnings() {
            let _ = log.write(Event::Error, &warning);
        }
    }

    fn sync_system_skills_if_changed(&self, prev: &LeverSettings, next: &LeverSettings, log: &mut Log) {
        self.drain_skill_sync_warnings(log);
        let Some(worker) = self.instances.skills_sync.as_ref() else {
            return;
        };
        if skill_targets_changed(&prev.instances, &next.instances) {
            worker.enqueue(next.instances.clone());
        }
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
        self.instances.refresh_provider_keys();
        self.instances.retry_mcp_cleanup();
        self.instances.mcp_refresh.request();
        let mut effects = self.refresh_keyring_instances(log);
        effects.broadcasts.extend(self.capability_broadcast_if_changed());
        effects
    }

    /// Notes whether the desktop is locked, and says whether it was
    /// unlocked just now.
    pub(super) fn note_desktop_locked(&mut self, desktop_locked: bool) -> bool {
        let desktop_unlocked = self.instances.last_desktop_locked && !desktop_locked;
        if self.instances.last_desktop_locked != desktop_locked {
            self.instances.refresh_provider_keys();
        }
        if desktop_unlocked {
            self.instances.retry_mcp_cleanup();
            self.instances.mcp_refresh.request();
        }
        self.instances.last_desktop_locked = desktop_locked;
        desktop_unlocked
    }

    pub(super) fn keyring_may_be_locked(&self) -> bool {
        self.instances.probing() || self.instances.probed.values().any(|p| p.keyring_locked)
    }

    pub(super) fn note_harness_account(
        &mut self,
        instance_id: &str,
        request: AccountRequest,
        authenticated: bool,
        who: Option<String>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let was_unknown = self
            .instances
            .probe_of(instance_id)
            .is_some_and(|probe| probe.state == InstanceState::SignInUnknown);
        if !self.instances.note_account(instance_id, request, authenticated, who) {
            return Vec::new();
        }
        if was_unknown {
            self.rearm_threads_for_runnable_instances(log);
        }
        vec![self.instances_broadcast()]
    }

    pub(super) fn recheck_sign_in(&mut self, id: String) {
        if self
            .instances
            .probe_of(&id)
            .is_some_and(|probe| probe.state == InstanceState::NotSignedIn)
            && let Some(inst) = self.instances.settings.settings().instance(&id)
            && inst.enabled
            && factory::describe(inst.kind).signin_in_keyring
            && let Some(runner) = self.instances.probe_runner.as_mut()
        {
            runner.request_probe(vec![inst.clone()]);
        }
    }

    /// Queues a keyring-only background probe (never starting harness
    /// programs) for every instance that keeps something in the keyring.
    pub(super) fn request_keyring_probe(&mut self) {
        let affected: Vec<HarnessInstanceConfig> = self
            .instances
            .settings
            .settings()
            .instances
            .iter()
            .filter(|inst| {
                !inst.sensitive_env.is_empty() || (inst.enabled && factory::describe(inst.kind).signin_in_keyring)
            })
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
                if self
                    .instances
                    .probed
                    .get(&inst.id)
                    .is_none_or(|known| !known.same_status(&next))
                {
                    changed = true;
                }
                self.instances.probed.insert(inst.id.clone(), next);
            }
        }
        if changed {
            if let Err(err) = self.refresh_report_harnesses() {
                store_failed(log, &err);
            }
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
        let outcome = self.instances.settings.on_watcher_readable();
        self.apply_reload(&prev, outcome, log)
    }

    /// Re-reads Lever's settings file whether or not the watcher woke.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn settings_reloaded(&mut self, log: &mut Log) -> Effects {
        let prev = self.instances.settings.settings().clone();
        let outcome = self.instances.settings.reload_now();
        self.apply_reload(&prev, outcome, log)
    }

    fn apply_reload(&mut self, prev: &LeverSettings, outcome: ReloadOutcome, log: &mut Log) -> Effects {
        match outcome {
            ReloadOutcome::Unchanged => Effects::default(),
            ReloadOutcome::Updated => {
                let _ = log.write(Event::Harness, "reloaded harness settings from file");
                self.apply_project_budgets();
                let mut effects = self.apply_settings_diff(prev, SettingsChange::Reload, log);
                effects.broadcasts.extend(self.activity_changed(log));
                effects.replies.extend(self.drain_peer_replies());
                effects.broadcasts.extend(self.take_deferred_broadcasts());
                effects.broadcasts.extend(self.capability_broadcast_if_changed());
                effects
            }
            ReloadOutcome::Error(err) => {
                let _ = log.write(Event::Error, &format!("settings reload failed: {err}"));
                let mut broadcasts = vec![self.instances_broadcast()];
                broadcasts.extend(self.capability_broadcast_if_changed());
                Effects {
                    broadcasts,
                    replies: Vec::new(),
                }
            }
        }
    }

    /// Collects background probe results as they arrive, updates instance
    /// states and broadcasts the updated snapshot. Peers waiting for
    /// `instances` / `check-instances` are answered once the probe finishes.
    pub(super) fn collect_instance_probes(&mut self, log: &mut Log) -> Effects {
        let Some(batch) = self.instances.probe_runner.as_mut().and_then(ProbeRunner::take_result) else {
            return Effects::default();
        };
        let mut changed = false;
        let mut unlocked_ids = Vec::new();
        let mut merged_home = Vec::new();
        let mut unasked_signins = Vec::new();
        if batch.generation >= self.instances.settings_probe_gen {
            match batch.results {
                ProbeBatchResults::Full(results) => {
                    for (id, mut res) in results {
                        if !self.instances.accepts_check(&id, batch.generation, &res) {
                            continue;
                        }
                        let first = self.instances.first_checks.remove(&id).is_some();
                        let (keys_changed, confirmed) =
                            self.instances
                                .reconcile_sign_in_keys(&id, res.keyring_locked, &res.sensitive_env_set);
                        if keys_changed {
                            self.forget_catalogs(&id, log);
                        }
                        if let Some(config) = self.instances.settings().instance(&id) {
                            let version_changed = config.enabled
                                && self.instances.settings_error().is_none()
                                && self
                                    .catalog
                                    .verify(&self.store, config, res.version.as_deref())
                                    .map_or_else(
                                        |err| {
                                            store_failed(log, &err);
                                            true
                                        },
                                        |verified| {
                                            if verified.merged_home {
                                                merged_home.push(id.clone());
                                            }
                                            verified.version_changed
                                        },
                                    );
                            let known = self.instances.probed.get(&id);
                            if let Some(confirmed) = confirmed
                                && confirmed.confirmed_by > res.confirmed_by
                                && matches!(
                                    res.state,
                                    InstanceState::SignInUnknown | InstanceState::SignedIn | InstanceState::NotSignedIn
                                )
                            {
                                keep_account_answer(&mut res, confirmed);
                            }
                            let was_locked = known.is_some_and(|p| p.keyring_locked);
                            if known.is_none_or(|known| !known.same_status(&res))
                                || first && res.state == InstanceState::NotSignedIn
                            {
                                changed = true;
                            }
                            if was_locked && !res.keyring_locked {
                                unlocked_ids.push(id.clone());
                            }
                            let previous = self.background_compaction_for(&id);
                            self.instances.probed.insert(id.clone(), res);
                            if keys_changed || version_changed || previous != self.background_compaction_for(&id) {
                                self.mark_instance_slots_stale(&id, log);
                            }
                        }
                    }
                }
                ProbeBatchResults::KeyringOnly(results) => {
                    for (id, kr) in results {
                        if self.instances.predates_launch(&id, batch.generation) {
                            continue;
                        }
                        let Some(inst) = self.instance_config(&id).cloned() else {
                            continue;
                        };
                        let was_locked = self.instances.probed.get(&id).is_some_and(|p| p.keyring_locked);
                        let (keys_changed, confirmed) =
                            self.instances
                                .reconcile_sign_in_keys(&id, kr.keyring_locked, &kr.sensitive_env_set);
                        let unlocked = was_locked && !kr.keyring_locked;
                        if let Some(existing) = self.instances.probed.get_mut(&id) {
                            let prev_entry = existing.clone();
                            existing.keyring_locked = kr.keyring_locked;
                            existing.keyring_probed = kr.keyring_probed;
                            existing.sensitive_env_set = kr.sensitive_env_set;
                            if (keys_changed || unlocked)
                                && checks_sign_in(&inst)
                                && matches!(
                                    existing.state,
                                    InstanceState::Locked
                                        | InstanceState::NotSignedIn
                                        | InstanceState::SignedIn
                                        | InstanceState::SignInUnknown
                                )
                            {
                                if let Some(confirmed) = confirmed {
                                    keep_account_answer(existing, confirmed);
                                } else {
                                    clear_account_answer(existing);
                                }
                            } else if inst.enabled {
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
                                    existing.state = if !factory::describe(inst.kind).tracks_signin {
                                        InstanceState::Ready
                                    } else if let Some(who) = kr.local_signin.clone() {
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
                                    };
                                    existing.state_detail = None;
                                } else if !kr.keyring_locked
                                    && existing.state == InstanceState::NotSignedIn
                                    && !checks_sign_in(&inst)
                                {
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
                                    if existing.state == InstanceState::SignedIn {
                                        existing.state_detail = None;
                                    }
                                }
                            }
                            if *existing != prev_entry {
                                changed = true;
                            }
                        }
                        if keys_changed {
                            self.forget_catalogs(&id, log);
                            self.mark_instance_slots_stale(&id, log);
                        }
                        if keys_changed || unlocked {
                            if self.instances.mark_sign_in_check(&inst)
                                || inst.enabled && factory::describe(inst.kind).signin_in_keyring
                            {
                                unasked_signins.push(inst);
                            }
                            if unlocked {
                                unlocked_ids.push(id);
                            }
                        }
                    }
                }
            }
        }
        let had_unlocked = !unlocked_ids.is_empty();
        for id in unlocked_ids {
            self.resume_deferred_discovery_for(&id);
        }
        if changed || had_unlocked {
            self.rearm_threads_for_runnable_instances(log);
        }
        if !unasked_signins.is_empty()
            && let Some(runner) = self.instances.probe_runner.as_mut()
        {
            self.instances.requested_gen = runner.request_probe(unasked_signins);
        } else if batch.finished {
            if !self.instances.probing() && !self.instances.first_checks.is_empty() {
                self.instances.first_checks.clear();
                changed = true;
            }
            self.instances.completed_gen = self.instances.completed_gen.max(batch.generation);
        }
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
        self.drain_skill_sync_warnings(log);
        let mut effects = Effects { broadcasts, replies };
        for id in merged_home {
            if let Ok(instance) = self.resolve_runnable_instance(&id, false, None) {
                effects.broadcasts.extend(self.catalog.home_models_event(&instance));
            }
        }
        effects
    }

    /// Applies differences between `prev` and the newly active settings:
    /// idle harnesses with changed launch settings (or removed/disabled
    /// instances) stop right away, active turns keep running and mark their
    /// slot `env_stale`, discovery reconciles, and a fresh state probe starts.
    fn apply_settings_diff(&mut self, prev: &LeverSettings, change: SettingsChange<'_>, log: &mut Log) -> Effects {
        let clean_removed_secrets = matches!(change, SettingsChange::Reload);
        self.instances.refresh_continuation_keys();
        let next = self.instances.settings.settings().clone();
        self.instances.changed_names.extend(
            prev.instances
                .iter()
                .filter(|old| next.instance(&old.id).is_none_or(|new| new.name != old.name))
                .chain(next.instances.iter().filter(|new| prev.instance(&new.id).is_none()))
                .map(|inst| inst.id.clone()),
        );
        let mut stale_ids: Vec<String> = Vec::new();
        let mut replies: Vec<PeerReply> = Vec::new();

        if clean_removed_secrets {
            if prev.mcp_servers != next.mcp_servers {
                self.instances.retire_mcp_keys(&prev.mcp_servers);
                self.instances.mcp_refresh.request();
            }
            for old in prev.providers.iter().filter(|old| old.needs_secret()) {
                let kept = next.provider(&old.id).is_some_and(|new| {
                    new.api_key_secret == old.api_key_secret
                        && new.kind == old.kind
                        && new.effective_base_url() == old.effective_base_url()
                });
                if !kept {
                    self.instances.provider_keys.defer_removal(&self.store, old.id.clone());
                }
            }
        }
        if prev.providers != next.providers {
            self.instances.refresh_provider_keys();
        }
        for old in &prev.instances {
            match next.instance(&old.id) {
                None => {
                    if clean_removed_secrets && !old.sensitive_env.is_empty() {
                        let _ = self.instances.keyring.remove_instance(&old.id);
                    }
                    stale_ids.push(old.id.clone());
                    self.catalog.refuse_probe_waiters(
                        &old.id,
                        ErrorCode::InstanceRemoved,
                        &format!("Harness instance '{}' was removed.", old.name),
                        &mut replies,
                    );
                    self.instances.probed.remove(&old.id);
                    self.instances.before_lock.remove(&old.id);
                    self.instances.first_checks.remove(&old.id);
                    self.forget_catalogs(&old.id, log);
                    self.catalog.remove_instance(&old.id);
                }
                Some(new_inst) => {
                    if clean_removed_secrets {
                        for removed_key in old.sensitive_env.iter().filter(|k| !new_inst.sensitive_env.contains(k)) {
                            let _ = self.instances.keyring.remove(&old.id, removed_key);
                        }
                    }
                    if old.background_compaction != new_inst.background_compaction && old.kind.idle_compaction() {
                        self.cancel_idle_compactions(Some(&old.id));
                    }
                    if !new_inst.enabled {
                        self.catalog.refuse_probe_waiters(
                            &old.id,
                            ErrorCode::InstanceOff,
                            &format!("Harness instance '{}' is switched off.", new_inst.name),
                            &mut replies,
                        );
                    }
                    let same_launch = change.same_launch(old, new_inst);
                    if !same_launch
                        && factory::describe(old.kind).live_models_imply_signin
                        && let Err(err) = self.store.set_instance_provider_models_seen(&old.id, false)
                    {
                        store_failed(log, &err);
                    }
                    if !new_inst.enabled || !same_launch {
                        stale_ids.push(old.id.clone());
                        self.instances.before_lock.remove(&old.id);
                        self.forget_catalogs(&old.id, log);
                    } else if old.prompt_suggestions != new_inst.prompt_suggestions
                        || (old.background_compaction != new_inst.background_compaction
                            && old.kind.native_background_compaction())
                    {
                        stale_ids.push(old.id.clone());
                    }
                }
            }
        }

        let mut new_probed = HashMap::new();
        for inst in &next.instances {
            let old = prev.instance(&inst.id);
            let prev_same = old.is_some_and(|old| old.enabled == inst.enabled && change.same_launch(old, inst));
            if prev_same && let Some(existing) = self.instances.probed.get(&inst.id) {
                new_probed.insert(inst.id.clone(), existing.clone());
            } else if let Some(runner) = self.instances.probe_runner.as_ref() {
                if checks_sign_in(inst) {
                    self.instances.first_checks.insert(inst.id.clone(), FirstCheck::Pending);
                } else {
                    self.instances.first_checks.remove(&inst.id);
                }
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
                        quick.version.clone_from(&existing.version);
                    }
                    if !checks_sign_in(inst) && quick.signed_in_as.is_none() {
                        quick.signed_in_as.clone_from(&existing.signed_in_as);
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
                        } else if !checks_sign_in(inst)
                            && !matches!(existing.state, InstanceState::Off | InstanceState::Locked)
                        {
                            existing.state
                        } else {
                            factory::describe(inst.kind).unknown_signin_state()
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
            self.instances.launches_during_checks.clear();
        }

        // Mark changed slots stale (stopping idle ones) so in-flight turns are never interrupted.
        for id in &stale_ids {
            self.mark_instance_slots_stale(id, log);
        }

        if self.instances.dynamic_discovery {
            self.reconcile_discovery();
        }
        self.rearm_threads_for_runnable_instances(log);
        self.sync_system_skills_if_changed(prev, &next, log);

        Effects {
            broadcasts: vec![self.instances_broadcast()],
            replies,
        }
    }
}

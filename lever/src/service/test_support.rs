//! What Lever's tests alone ask of the service, compiled for them and never
//! into what ships: a service made from one harness given in memory, the
//! hooks that shorten a wait or point Lever at a stand-in, and each frame as
//! the JSON a peer is sent.

use super::discovery::DiscoveryCoordinator;
use super::{HarnessKey, RequestSender, Service, ServiceTiming, instances, wire};
use crate::actions::ActionCatalog;
use crate::channel::PeerProcess;
use crate::discovery::SessionDiscoverer;
use crate::factory;
use crate::harness::{HarnessConfig, HarnessFactory};
use crate::keyring::{KEYRING_LOCKED_DETAIL, Keyring, LockedKeyring};
use crate::log::Log;
use crate::probe::{InstanceProber, KeyringProbe, ProbeResult};
use crate::settings::{self, LeverSettings, SettingsManager};
use crate::store::Store;
use crowbar_protocol::lever::{HarnessInstanceConfig, InstanceModelsConfig, InstanceState};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Static prober used by `Service::new` in-process tests where fake harnesses
/// do not correspond to real executable files on disk.
struct StaticReadyProber {
    keyring: Arc<dyn Keyring>,
    store_home: PathBuf,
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
                confirmed_by: None,
                account: None,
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
                confirmed_by: None,
                account: None,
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
        let spec = factory::describe(instance.kind);
        let state = if spec.tracks_signin {
            InstanceState::SignedIn
        } else {
            InstanceState::Ready
        };
        let fixture = instances::test_stores::store_instance(instance, Some(&self.store_home));
        let store = spec.continuation_key(&fixture, &self.store_home);
        ProbeResult {
            confirmed_by: spec.tracks_signin.then(crate::harness::AccountRequest::start),
            account: Some(crate::harness::AccountIdentity {
                continuation_key: store.clone(),
                store,
            }),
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
        if !kr.keyring_locked && instance.enabled && factory::describe(instance.kind).tracks_signin {
            kr.local_signin = Some(None);
        }
        kr
    }
}

/// One broadcast event targeted at peers subscribed to `thread_id`, as the
/// JSON a peer is sent.
pub struct Broadcast {
    pub thread_id: String,
    pub message: Value,
}

/// One deferred reply targeted at a specific peer connection, as the JSON
/// the peer is sent.
pub struct PeerReply {
    pub peer_id: u64,
    pub message: Value,
    pub subscribe: Option<String>,
}

/// Outbound messages produced by harness activity or timers, as the JSON
/// peers are sent.
#[derive(Default)]
pub struct Effects {
    pub broadcasts: Vec<Broadcast>,
    pub replies: Vec<PeerReply>,
}

/// Result of handling one request from a peer, as the JSON peers are sent.
pub struct RequestOutcome {
    /// Immediate reply, or `None` when the reply waits on the harness.
    pub reply: Option<Value>,
    /// Thread ID to subscribe the requesting peer to, if any.
    pub subscribe: Option<String>,
    /// Broadcasts to emit to subscribed peers after the reply is queued.
    pub broadcasts: Vec<Broadcast>,
}

impl From<wire::Broadcast> for Broadcast {
    fn from(broadcast: wire::Broadcast) -> Self {
        Self {
            thread_id: broadcast.thread_id,
            message: wire::to_wire(&broadcast.message),
        }
    }
}

impl From<wire::PeerReply> for PeerReply {
    fn from(reply: wire::PeerReply) -> Self {
        Self {
            peer_id: reply.peer_id,
            message: wire::to_wire(&reply.message),
            subscribe: reply.subscribe,
        }
    }
}

impl From<wire::Effects> for Effects {
    fn from(effects: wire::Effects) -> Self {
        Self {
            broadcasts: broadcasts(effects.broadcasts),
            replies: replies(effects.replies),
        }
    }
}

impl From<wire::RequestOutcome> for RequestOutcome {
    fn from(outcome: wire::RequestOutcome) -> Self {
        Self {
            reply: outcome.reply.as_ref().map(wire::to_wire),
            subscribe: outcome.subscribe,
            broadcasts: broadcasts(outcome.broadcasts),
        }
    }
}

fn broadcasts(typed: Vec<wire::Broadcast>) -> Vec<Broadcast> {
    typed.into_iter().map(Broadcast::from).collect()
}

fn replies(typed: Vec<wire::PeerReply>) -> Vec<PeerReply> {
    typed.into_iter().map(PeerReply::from).collect()
}

impl Service {
    pub fn use_agent_home_for_test(&mut self, home: PathBuf) {
        self.set_person_home(home);
    }

    /// Convenience constructor for in-process tests that supply a single
    /// in-memory `HarnessConfig` and optional fake `SessionDiscoverer`.
    #[expect(
        clippy::too_many_arguments,
        reason = "public test constructor accepts injected OS ports and discovery stub"
    )]
    pub fn new(
        store: Store,
        harness_config: Option<HarnessConfig>,
        harness_factory: Box<dyn HarnessFactory>,
        discoverer: Option<Box<dyn SessionDiscoverer>>,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        idle_timeout: Duration,
        stop_timeout: Duration,
        wake_quiet: Duration,
        discovery_debounce: Duration,
    ) -> Self {
        let legacy_free = store.free_hosted_models().unwrap_or(false);
        let mut settings_list = Vec::new();
        let mut single_id = None;
        if let Some(cfg) = harness_config {
            let kind = cfg.kind;
            let id = if cfg.id.is_empty() {
                settings::OPENCODE_INSTANCE_ID.to_string()
            } else {
                cfg.id
            };
            single_id = Some(id.clone());
            settings_list.push(HarnessInstanceConfig {
                id,
                kind,
                name: cfg.name,
                accent: settings::default_accent(kind).to_string(),
                enabled: true,
                program: cfg.program,
                config_dir: None,
                args: cfg.args,
                env: cfg.env.into_iter().collect(),
                sensitive_env: Vec::new(),
                free_hosted_models: legacy_free && factory::describe(kind).supports_free_hosted_models,
                background_compaction: None,
                prompt_suggestions: true,
                models: InstanceModelsConfig::default(),
                watch_paths: cfg
                    .watch_paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            });
        }
        let mut lever_settings = LeverSettings {
            instances: settings_list,
            ..LeverSettings::default()
        };
        if let Ok(Some(legacy_mode)) = store.default_mode() {
            lever_settings.new_thread.mode = Some(legacy_mode);
        }
        let last_pick = store.last_pick().unwrap_or_default();
        let settings_mgr = SettingsManager::in_memory(lever_settings);
        let keyring: Arc<dyn Keyring> = Arc::new(LockedKeyring);
        let store_home = store.path().with_file_name("home");
        let prober = StaticReadyProber {
            keyring: Arc::clone(&keyring),
            store_home: store_home.clone(),
        };
        let instances = instances::InstanceCoordinator::new(
            settings_mgr,
            Box::new(prober),
            keyring,
            last_pick,
            false,
            false,
            Some(store_home),
        );
        let discovery = DiscoveryCoordinator::new_single(single_id, discoverer, discovery_debounce);
        Self::build(
            store,
            instances,
            harness_factory,
            discovery,
            fulcrum_wayland_socket,
            tool_socket,
            ServiceTiming {
                idle_timeout,
                stop_timeout,
                wake_quiet,
            },
        )
    }

    /// Overrides volatile capture TTL and inline Share timeout (for tests).
    pub fn set_share_timeouts_for_test(&mut self, capture_ttl: Duration, share_request_timeout: Duration) {
        self.set_capture_ttl_for_test(capture_ttl);
        self.share_request_timeout = share_request_timeout;
    }

    pub fn set_secret_runtime_dir_for_test(&mut self, dir: PathBuf) {
        self.secret_files().set_runtime(dir);
    }

    /// Overrides the volatile capture runtime root (for tests running in
    /// environments without `$XDG_RUNTIME_DIR`).
    pub fn set_capture_runtime_dir_for_test(&mut self, dir: PathBuf) {
        self.set_capture_runtime_dir_override_for_test(dir);
    }

    /// Overrides the `crowbar` command binary path watched by `ActionCatalog`
    /// (for in-process tests).
    pub fn set_crowbar_bin_for_test(&mut self, bin: PathBuf) {
        self.actions = ActionCatalog::new(Some(bin));
    }

    pub fn set_cgroup_root_for_test(&mut self, root: PathBuf, log: &mut Log) {
        self.set_cgroups(crate::cgroup::CgroupManager::init(root, log));
    }

    pub fn place_thread_for_test(&mut self, thread: &str) -> Result<PathBuf, String> {
        self.prepare_work_group(thread)?
            .ok_or_else(|| "Missing simulated group.".into())
    }

    pub fn queries_for_test(&mut self, work: impl FnOnce(&mut Self)) -> usize {
        self.count_queries_for_test();
        work(self);
        self.count_queries_for_test()
    }

    pub fn wait_for_copy_result_for_test(&mut self, child: &str) -> bool {
        self.pending_actions().wait_for_copy_result_for_test(child, true)
    }

    pub fn wait_for_copy_error_for_test(&mut self, child: &str) -> bool {
        self.pending_actions().wait_for_copy_result_for_test(child, false)
    }

    pub fn expire_active_creation_for_test(&mut self, child: &str) -> bool {
        self.pending_actions().expire_active_creation_for_test(child)
    }

    pub fn expire_copy_retry_for_test(&mut self, child: &str) -> bool {
        self.pending_actions().expire_copy_retry_for_test(child)
    }

    pub fn start_prompt_checks_for_test(&mut self, log: &mut Log) -> Vec<Broadcast> {
        self.check_prompt_folders(log).into_iter().map(Into::into).collect()
    }

    pub fn retry_wait_for_test(&mut self, thread: &str) {
        self.rearm_later_waits_for_thread(thread);
    }

    pub fn check_wait_clock_for_test(&mut self, now: i64, log: &mut Log) {
        let (events, _) = self.look_at_later_waits_at(now, log);
        self.defer_broadcasts(events);
    }

    pub fn hold_reminder_check_for_test(&mut self, thread: &str) -> Option<impl FnMut(&mut Self, &mut Log) + use<>> {
        let (
            instances::ProjectCheck::Prompt {
                child,
                turn,
                folders,
                reminder: Some(check),
                ..
            },
            result,
            mut retire,
        ) = self.hold_reminder_result_for_test(thread)?
        else {
            return None;
        };
        Some(move |service: &mut Self, log: &mut Log| {
            retire(service);
            let events = service.checked_reminder(&child, turn, check, &folders, &result, log);
            service.defer_broadcasts(events);
        })
    }

    pub fn expire_project_checks_for_test(&mut self) {
        self.expire_pending_project_checks_for_test();
    }

    pub fn next_project_check_for_test(&self) -> Option<Duration> {
        self.next_project_check()
    }

    pub fn next_authorized_prompt_for_test(&self) -> Option<Duration> {
        self.next_authorized_prompt()
    }

    pub fn expire_copies_for_test(&mut self) {
        self.expire_pending_copies_for_test();
    }

    /// Lets no copy be saved for as long as `hold` stands.
    pub fn hold_copies_for_test(&mut self, hold: bool) {
        self.hold_pending_copies_for_test(hold);
    }

    /// Ends every copy under way as one whose source kept changing.
    pub fn end_copies_as_changing_for_test(&mut self) {
        self.end_changing_copies_for_test();
    }

    fn answer_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        self.answer_request_as(peer_id, is_person, is_tool, RequestSender::Person, value, log)
    }
}

/// What the tests that call the service in process read: each frame as the
/// JSON a peer is sent.
impl Service {
    /// Handles one request from a peer.
    pub fn handle_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.answer_request(peer_id, is_person, is_tool, value, log).into()
    }

    /// Handles a request from the process `peer`, when Lever knows which
    /// process sent it (`SO_PEERCRED`).
    pub fn handle_request_from(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        peer: Option<PeerProcess>,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.answer_request_from(peer_id, is_person, is_tool, peer, value, log)
            .into()
    }

    pub fn handle_thread_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        owner: &str,
        value: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        self.answer_request_as(
            peer_id,
            is_person,
            false,
            RequestSender::Thread(owner.to_owned()),
            value,
            log,
        )
        .into()
    }

    /// As [`Service::take_reply_frames`].
    pub fn take_peer_replies(&mut self) -> Vec<PeerReply> {
        replies(self.drain_peer_replies())
    }

    /// As [`Service::frames_on_wake`] and [`Service::search_replies`] with every peer ready.
    pub fn on_wake(&mut self, log: &mut Log) -> Effects {
        let mut effects = self.wake(log);
        effects.replies.extend(self.collect_searches(log, |_| true));
        effects.into()
    }

    /// As [`Service::frames_on_harness_readable_for`].
    pub fn on_harness_readable_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        self.harness_readable_for(key, log).into()
    }

    /// As [`Service::frames_on_harness_writable_for`].
    pub fn on_harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        self.harness_writable_for(key, log).into()
    }

    /// Reads pending events from all running harnesses.
    pub fn on_harness_readable(&mut self, log: &mut Log) -> Effects {
        self.harness_readable(log).into()
    }

    /// Collects completed background discovery across all instances.
    pub fn on_discovery_ready(&mut self, log: &mut Log) -> Effects {
        self.discovery_ready(log).into()
    }

    /// As [`Service::frames_on_keyring_changed`].
    pub fn on_keyring_changed(&mut self, log: &mut Log) -> Effects {
        self.keyring_changed(log).into()
    }

    /// As [`Service::frames_on_settings_changed`], whether or not the
    /// settings watcher has woken.
    pub fn on_settings_changed(&mut self, log: &mut Log) -> Effects {
        self.settings_reloaded(log).into()
    }

    /// As [`Service::frames_on_probe_ready`].
    pub fn on_probe_ready(&mut self, log: &mut Log) -> Effects {
        self.probe_ready(log).into()
    }

    /// How many captures wait for an act to show them.
    pub fn waiting_captures_for_test(&mut self) -> usize {
        self.waiting_captures()
    }

    /// As [`Service::frames_on_capture_ready`].
    pub fn on_capture_ready(&mut self, log: &mut Log) -> Effects {
        self.capture_ready(log).into()
    }

    pub fn check_catalog_choice_for_test(
        peer: u64,
        instance: &str,
        cwd: &str,
        model: &str,
        effort: Option<&str>,
    ) -> impl FnMut(&mut Self, &mut Log) -> std::task::Poll<Result<(), RequestOutcome>> + use<> {
        let mut choice = super::catalog::CatalogChoice::new(instance, cwd, Some(model), effort, None);
        move |service, log| choice.validate(service, peer, None, log).map_err(Into::into)
    }

    pub fn thread_harness_stale(&self, thread: &str) -> bool {
        self.slot_is_stale(&HarnessKey::Thread(thread.into()))
    }

    pub fn answer_steer_after(
        &mut self,
        steer: u64,
        taken: Result<(), String>,
        elapsed: Duration,
        log: &mut Log,
    ) -> Effects {
        self.steer_answered(steer, taken, std::time::Instant::now() + elapsed, log)
            .into()
    }

    pub fn check_steers_after(&mut self, elapsed: Duration, log: &mut Log) -> Effects {
        self.advance_steers(std::time::Instant::now() + elapsed, log).into()
    }

    pub fn start_again_after(&mut self, elapsed: Duration, log: &mut Log) -> Vec<Broadcast> {
        let now = std::time::Instant::now() + elapsed;
        self.restore_due_reminders(now);
        broadcasts(self.start_again(now, log))
    }

    pub fn advance_waiting_tasks_after(&mut self, elapsed: Duration, log: &mut Log) -> Vec<Broadcast> {
        broadcasts(self.advance_waiting_tasks(std::time::Instant::now() + elapsed, log))
    }

    pub fn compact_after_idle(&mut self, elapsed: Duration, log: &mut Log) -> Vec<Broadcast> {
        broadcasts(self.compact_idle_threads(std::time::Instant::now() + elapsed, log))
    }
}

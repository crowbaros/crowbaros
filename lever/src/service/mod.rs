//! Lever's core service controller: owns the SQLite thread store, per-thread
//! harness processes and control groups (ADR 0050), active turns across
//! concurrent threads, discovery, catalog caching, and Lever's wire messages.

mod captures;
mod catalog;
mod discovery;
mod events;
mod instances;
mod journal;
mod later;
mod lifecycle;
mod machine_events;
mod mcp_tools;
mod ops;
mod queue;
mod requests;
mod root_asks;
mod shares;
mod subagents;
mod terminal;
mod titles;
mod trees;
mod turns;
mod waits;
mod wire;

pub use discovery::DEFAULT_DISCOVERY_DEBOUNCE;
pub use instances::sanitize_instances_event_for_surface;
pub use shares::sweep_stale_captures_dir;
pub use wire::{Broadcast, Effects, PeerReply, RequestOutcome, THREAD_LIST_SUBSCRIPTION, unix_now};

use captures::CaptureCoordinator;
use catalog::CatalogState;
use discovery::DiscoveryCoordinator;
use journal::WriteBehindJournal;
use mcp_tools::McpTools;
use shares::CaptureEntry;
use turns::{TurnDispatch, TurnTracker, WorkingSubagent};
use wire::{store_failed, subagent_event_json};

use crate::actions::ActionCatalog;
use crate::cgroup::CgroupManager;
use crate::discovery::SessionDiscoverer;
use crate::fulcrum;
use crate::harness::{
    Harness, HarnessConfig, HarnessDialect, HarnessEvent, HarnessFactory, HarnessLaunchOptions, HarnessSpawnError,
};
use crate::keyring::{Keyring, LockedKeyring};
use crate::log::{Event, Log};
use crate::probe::InstanceProber;
use crate::settings::{self, LeverSettings, SettingsManager};
use crate::store::{Store, SubagentRecord};
use crate::wayland::FulcrumWaylandManager;
use crowbar_ipc::protocol::{HarnessInstanceConfig, HarnessKind, InstanceModelsConfig};
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Default time an idle thread's harness process stays running after its last
/// active turn, subagent, or waiting request ends (2 minutes).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// Maximum idle time for the short-lived probe harness used for non-thread
/// catalog (`models`, `efforts`, `commands`) and idle-thread `delete` calls.
const MAX_PROBE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Default time a harness has to end a turn after Lever asks it to stop.
pub const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the harness says nothing in a turn it began itself before Lever
/// takes that turn as done. ACP gives such a turn no end of its own.
pub const DEFAULT_WAKE_QUIET: Duration = Duration::from_secs(10);
/// Minimum interval between background reconnect attempts to Fulcrum's agent
/// socket when Lever started ahead of Fulcrum or dropped the socket fail-closed.
const FULCRUM_RECONNECT_INTERVAL: Duration = Duration::from_secs(2);
/// Short timeout for non-critical proactive reconnect attempts to Fulcrum.
const FULCRUM_RECONNECT_TIMEOUT: Duration = Duration::from_millis(100);

/// Identifies which live harness process a slot belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HarnessKey {
    /// Dedicated harness process for one thread (runs in `threads/<thread_id>`).
    Thread(String),
    /// Utility harness process for non-thread catalog queries (`models`,
    /// `efforts`, `commands`) and deleting sessions of idle threads, scoped
    /// to one harness instance ID.
    Probe(String),
    /// A process that writes one thread's title and is no thread's
    /// (ADR 0065). It is never among the service's harness slots.
    Title(u64),
}

impl HarnessKey {
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Thread(tid) => Some(tid.as_str()),
            Self::Probe(_) | Self::Title(_) => None,
        }
    }

    pub fn probe_instance_id(&self) -> Option<&str> {
        match self {
            Self::Probe(id) => Some(id.as_str()),
            Self::Thread(_) | Self::Title(_) => None,
        }
    }
}

/// Pollable stdio descriptors for one running harness process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessPollFd {
    pub key: HarnessKey,
    pub stdout_fd: Option<RawFd>,
    pub stdin_fd: Option<RawFd>,
}

pub(super) struct ManagedHarness {
    pub(super) instance_id: String,
    pub(super) harness: Box<dyn Harness>,
    pub(super) generation: u64,
    pub(super) idle_since: Option<Instant>,
    /// True when launch settings, `free_hosted_models`, or OS action
    /// permissions changed while this harness was running, so it should be
    /// stopped once idle.
    pub(super) env_stale: bool,
    /// True when `free_hosted_models` changed while this harness was running,
    /// holding new turns and catalog queries on this instance until active
    /// turns finish.
    pub(super) free_models_stale: bool,
    /// Why this harness is to be stopped once the event in hand is applied.
    pub(super) kill_wanted: Option<&'static str>,
    /// True once this harness left a live `session/list` unanswered.
    pub(super) live_list_unanswered: bool,
    /// True when the slot was configured for per-thread cgroup placement.
    pub(super) in_cgroup: bool,
}

pub(super) fn session_owned_by_other_in(
    harnesses: &BTreeMap<HarnessKey, ManagedHarness>,
    instance_id: &str,
    thread_id: &str,
    session_id: &str,
) -> bool {
    harnesses.values().any(|slot| {
        slot.instance_id == instance_id
            && slot
                .harness
                .thread_for_session(session_id)
                .is_some_and(|owner| owner != thread_id)
    })
}

/// Shared field-level helper so callers that hold disjoint borrows on `Service`
/// (such as `handle_mcp_call`) refresh `actions` and mark running harnesses
/// stale identically to [`Service::refresh_actions`].
pub(super) fn refresh_actions_catalog(
    actions: &mut ActionCatalog,
    harnesses: &mut BTreeMap<HarnessKey, ManagedHarness>,
) -> bool {
    match actions.refresh() {
        Ok(true) => {
            for slot in harnesses.values_mut() {
                slot.env_stale = true;
            }
            true
        }
        Ok(false) | Err(_) => false,
    }
}
pub struct Service {
    store: Store,
    instances: instances::InstanceCoordinator,
    fulcrum_wayland: Option<FulcrumWaylandManager>,
    fulcrum_wayland_gen: u64,
    captures: CaptureCoordinator,
    harnesses: BTreeMap<HarnessKey, ManagedHarness>,
    harness_factory: Box<dyn HarnessFactory>,
    next_harness_gen: u64,
    cgroups: CgroupManager,
    /// Where a thread's own files are kept, one directory a thread, such as
    /// the profile of a Chromium it starts (ADR 0061). Lever removes a
    /// thread's directory when the thread is deleted.
    thread_files: Option<PathBuf>,
    idle_timeout: Duration,
    stop_timeout: Duration,
    wake_quiet: Duration,
    /// Lever is applying a batch of what a harness sent.
    in_harness_batch: bool,
    turns: TurnTracker,
    discovery: DiscoveryCoordinator,
    catalog: CatalogState,
    journal: WriteBehindJournal,
    mcp: McpTools,
    actions: ActionCatalog,
    /// Connected Agent's surface peer IDs (used to decide whether an unshared
    /// MCP tool call can pause for an inline Share card).
    surface_peers: HashSet<u64>,
    /// Deferred replies to other peers queued by a synchronous request handler
    /// (for example `answer-share` unblocking a paused MCP tool peer).
    pending_peer_replies: Vec<PeerReply>,
    /// Broadcasts queued outside `handle_request` (e.g. a paused tool peer
    /// disconnecting in `on_peer_gone`), flushed on `on_wake`.
    pending_peer_broadcasts: Vec<Broadcast>,
    /// Volatile `0600` PNG files created in `$XDG_RUNTIME_DIR` when a harness
    /// does not advertise `prompt_capabilities.image`, keyed by thread ID.
    capture_files: HashMap<String, Vec<CaptureEntry>>,
    /// TTL before volatile capture PNG files are automatically swept.
    capture_ttl: Duration,
    /// Optional runtime root override for tests where `$XDG_RUNTIME_DIR` is unset.
    capture_runtime_override: Option<PathBuf>,
    /// Maximum wait before an unanswered inline Share card expires.
    share_request_timeout: Duration,
    /// Serialized in-flight `foot` terminal read and bounded wait queue (#529).
    terminal_reads: terminal::TerminalReadTracker,
    /// In-turn event gathering and active `wait` tool calls (ADR 0052, #590).
    waits: waits::WaitCoordinator,
    /// Waits that outlast their turn, and schedules (ADR 0052, ADR 0058, #592).
    later: later::LaterWaits,
    /// The process that sent the request in hand, when Lever knows it.
    request_peer: Option<crate::channel::PeerProcess>,
    /// A thread's acts as root waiting on the person's ask (ADR 0054, #566).
    root_asks: root_asks::RootAskCoordinator,
    /// Non-blocking worker invocations for non-root OS actions (`crowbar`), so
    /// long-running actions (downloads or recipes waiting on a Fulcrum ask)
    /// never stall Lever's event loop.
    pending_actions: PendingActions,
    /// Lever's bridge from the accessibility bus to Fulcrum's trees (#530).
    trees: trees::TreeBridgeState,
    /// The runs that write threads' titles (ADR 0065).
    titles: titles::TitleCoordinator,
}

struct PendingActionEntry {
    req_id: u64,
    thread_id: String,
    turn: Option<u64>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Coordinates background worker threads running non-root `crowbar` OS actions.
struct PendingActions {
    wake_rx: Option<std::os::unix::net::UnixStream>,
    wake_tx: Option<std::os::unix::net::UnixStream>,
    next_req_id: u64,
    tx: std::sync::mpsc::Sender<(u64, u64, bool, String)>,
    rx: std::sync::mpsc::Receiver<(u64, u64, bool, String)>,
    active: HashMap<u64, PendingActionEntry>,
}

impl Default for PendingActions {
    fn default() -> Self {
        let (wake_rx, wake_tx) = match std::os::unix::net::UnixStream::pair() {
            Ok((rx, tx)) => {
                let _ = rx.set_nonblocking(true);
                let _ = tx.set_nonblocking(true);
                (Some(rx), Some(tx))
            }
            Err(_) => (None, None),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            wake_rx,
            wake_tx,
            next_req_id: 0,
            tx,
            rx,
            active: HashMap::new(),
        }
    }
}

impl Drop for PendingActions {
    fn drop(&mut self) {
        for entry in self.active.values() {
            entry.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl PendingActions {
    fn wake_fd(&self) -> Option<RawFd> {
        use std::os::fd::AsRawFd;
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    fn drain_wake(&mut self) {
        use std::io::Read;
        if let Some(rx) = self.wake_rx.as_mut() {
            let mut buf = [0u8; 64];
            while rx.read(&mut buf).is_ok_and(|n| n > 0) {}
        }
    }

    fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.active.values().any(|e| e.thread_id == thread_id)
    }

    fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.active
            .values()
            .any(|e| e.thread_id == thread_id && e.turn == Some(turn))
    }

    fn active_thread_ids(&self) -> Vec<String> {
        self.active.values().map(|e| e.thread_id.clone()).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn(
        &mut self,
        peer_id: u64,
        thread_id: String,
        turn: Option<u64>,
        bin: PathBuf,
        action: crate::actions::ActionTool,
        arguments: serde_json::Value,
        cgroup_dir: Option<PathBuf>,
        wayland_display: Option<PathBuf>,
    ) {
        if let Some(prev) = self.active.remove(&peer_id) {
            prev.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.next_req_id = self.next_req_id.wrapping_add(1);
        let req_id = self.next_req_id;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.active.insert(
            peer_id,
            PendingActionEntry {
                req_id,
                thread_id: thread_id.clone(),
                turn,
                cancel: cancel.clone(),
            },
        );
        let tx = self.tx.clone();
        let wake = self.wake_tx.as_ref().and_then(|s| s.try_clone().ok());
        std::thread::spawn(move || {
            let (ok, text) = crate::actions::invoke_binary(
                &bin,
                &action,
                &arguments,
                &thread_id,
                cgroup_dir.as_deref(),
                wayland_display.as_deref(),
                None,
                Some(&cancel),
            );
            let _ = tx.send((peer_id, req_id, ok, text));
            if let Some(mut w) = wake {
                use std::io::Write;
                let _ = w.write_all(&[1]);
            }
        });
    }

    fn drain_replies(&mut self) -> Vec<PeerReply> {
        self.drain_wake();
        let mut replies = Vec::new();
        while let Ok((peer_id, req_id, ok, text)) = self.rx.try_recv() {
            if self.active.get(&peer_id).is_some_and(|e| e.req_id == req_id) {
                self.active.remove(&peer_id);
                replies.push(PeerReply {
                    peer_id,
                    message: json!({
                        "reply": "mcp-result",
                        "ok": ok,
                        "text": text,
                    }),
                    subscribe: None,
                });
            }
        }
        replies
    }

    fn cancel_peer(&mut self, peer_id: u64) {
        if let Some(entry) = self.active.remove(&peer_id) {
            entry.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn cancel_thread(&mut self, thread_id: &str, why: &str) -> Vec<PeerReply> {
        self.cancel_for_turn(thread_id, None, why)
    }

    fn cancel_for_turn(&mut self, thread_id: &str, turn: Option<u64>, why: &str) -> Vec<PeerReply> {
        let matching: Vec<u64> = self
            .active
            .iter()
            .filter(|(_, entry)| entry.thread_id == thread_id && turn.is_none_or(|t| entry.turn == Some(t)))
            .map(|(peer, _)| *peer)
            .collect();
        let mut replies = Vec::new();
        for peer_id in matching {
            if let Some(entry) = self.active.remove(&peer_id) {
                entry.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                replies.push(PeerReply {
                    peer_id,
                    message: json!({
                        "reply": "mcp-result",
                        "ok": false,
                        "text": why,
                    }),
                    subscribe: None,
                });
            }
        }
        replies
    }
}

impl Service {
    /// Constructs Lever's production service backed by a watched
    /// [`SettingsManager`] (`~/.config/crowbaros/lever.json`), a non-blocking
    /// [`InstanceProber`], and a [`Keyring`].
    #[allow(clippy::too_many_arguments)]
    pub fn with_settings(
        store: Store,
        settings_mgr: SettingsManager,
        harness_factory: Box<dyn HarnessFactory>,
        prober: Box<dyn InstanceProber>,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        idle_timeout: Duration,
        stop_timeout: Duration,
        wake_quiet: Duration,
        discovery_debounce: Duration,
    ) -> Self {
        Self::with_settings_and_keyring(
            store,
            settings_mgr,
            harness_factory,
            prober,
            std::sync::Arc::new(LockedKeyring),
            fulcrum_wayland_socket,
            tool_socket,
            idle_timeout,
            stop_timeout,
            wake_quiet,
            discovery_debounce,
        )
    }

    /// Constructs Lever's service with an explicit [`Keyring`] seam.
    #[allow(clippy::too_many_arguments)]
    pub fn with_settings_and_keyring(
        store: Store,
        mut settings_mgr: SettingsManager,
        harness_factory: Box<dyn HarnessFactory>,
        prober: Box<dyn InstanceProber>,
        keyring: std::sync::Arc<dyn Keyring>,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        idle_timeout: Duration,
        stop_timeout: Duration,
        wake_quiet: Duration,
        discovery_debounce: Duration,
    ) -> Self {
        let legacy_free = store.free_hosted_models().unwrap_or(false);
        settings_mgr.apply_legacy_free_models_if_no_file(legacy_free);
        if let Ok(legacy_mode) = store.default_mode() {
            settings_mgr.apply_legacy_default_mode_if_no_file(&legacy_mode);
        }
        let last_pick = store.last_pick().unwrap_or_default();
        let instances = instances::InstanceCoordinator::new(settings_mgr, prober, keyring, last_pick, true, true);
        let mut svc = Self::build(
            store,
            instances,
            harness_factory,
            DiscoveryCoordinator::new_empty(discovery_debounce),
            fulcrum_wayland_socket,
            tool_socket,
            idle_timeout,
            stop_timeout,
            wake_quiet,
        );
        svc.reconcile_discovery();
        svc.set_auto_titles(true);
        svc
    }

    /// Convenience constructor for in-process tests that supply a single
    /// in-memory `HarnessConfig` and optional fake `SessionDiscoverer`.
    #[allow(clippy::too_many_arguments)]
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
            let kind = match cfg.dialect {
                Some(HarnessDialect::GenericAcp) => HarnessKind::Acp,
                Some(HarnessDialect::ClaudeCode) => HarnessKind::ClaudeCode,
                Some(HarnessDialect::OpenCodeAcp) | None => HarnessKind::OpenCode,
            };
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
                free_hosted_models: legacy_free && kind == HarnessKind::OpenCode,
                models: InstanceModelsConfig::default(),
                watch_paths: cfg
                    .watch_paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            });
        }
        let mut lever_settings = LeverSettings {
            version: settings::SETTINGS_VERSION,
            instances: settings_list,
            new_thread: Default::default(),
            titles: Default::default(),
        };
        if let Ok(legacy_mode) = store.default_mode()
            && legacy_mode != crate::harness::STARTING_MODE
        {
            lever_settings.new_thread.mode = Some(legacy_mode);
        }
        let last_pick = store.last_pick().unwrap_or_default();
        let settings_mgr = SettingsManager::in_memory(lever_settings);
        let keyring: std::sync::Arc<dyn Keyring> = std::sync::Arc::new(LockedKeyring);
        let instances = instances::InstanceCoordinator::new(
            settings_mgr,
            Box::new(instances::StaticReadyProber::new(std::sync::Arc::clone(&keyring))),
            keyring,
            last_pick,
            false,
            false,
        );
        let discovery = DiscoveryCoordinator::new_single(single_id, discoverer, discovery_debounce);
        Self::build(
            store,
            instances,
            harness_factory,
            discovery,
            fulcrum_wayland_socket,
            tool_socket,
            idle_timeout,
            stop_timeout,
            wake_quiet,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        store: Store,
        instances: instances::InstanceCoordinator,
        harness_factory: Box<dyn HarnessFactory>,
        discovery: DiscoveryCoordinator,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        idle_timeout: Duration,
        stop_timeout: Duration,
        wake_quiet: Duration,
    ) -> Self {
        let mut captures = CaptureCoordinator::default();
        let mut fulcrum_wayland_gen = 0;
        let fulcrum_wayland = fulcrum_wayland_socket.map(|path| {
            let mut mgr = FulcrumWaylandManager::new(path);
            mgr.try_connect(fulcrum::SNAPSHOT_TIMEOUT);
            fulcrum_wayland_gen = mgr.reconnect_generation();
            let _ = captures.ensure_worker();
            mgr
        });
        Self {
            store,
            instances,
            fulcrum_wayland,
            fulcrum_wayland_gen,
            captures,
            harnesses: BTreeMap::new(),
            harness_factory,
            next_harness_gen: 0,
            cgroups: CgroupManager::disabled(),
            thread_files: None,
            idle_timeout,
            stop_timeout,
            wake_quiet,
            in_harness_batch: false,
            turns: TurnTracker::default(),
            discovery,
            catalog: CatalogState::default(),
            journal: WriteBehindJournal::default(),
            mcp: McpTools::new(tool_socket),
            actions: ActionCatalog::new(None),
            surface_peers: HashSet::new(),
            pending_peer_replies: Vec::new(),
            pending_peer_broadcasts: Vec::new(),
            capture_files: HashMap::new(),
            capture_ttl: shares::CAPTURE_TTL,
            capture_runtime_override: None,
            share_request_timeout: shares::SHARE_REQUEST_TIMEOUT,
            terminal_reads: terminal::TerminalReadTracker::default(),
            waits: waits::WaitCoordinator::default(),
            later: later::LaterWaits::default(),
            request_peer: None,
            root_asks: root_asks::RootAskCoordinator::default(),
            pending_actions: PendingActions::default(),
            trees: trees::TreeBridgeState::default(),
            titles: titles::TitleCoordinator::default(),
        }
    }

    /// Configures per-thread control group management (called by `crowbar-lever`
    /// at startup).
    pub fn set_cgroups(&mut self, cgroups: CgroupManager) {
        self.cgroups = cgroups;
    }

    /// Replaces the keyring seam (and updates the in-process static prober for
    /// unit tests without a session bus).
    pub fn set_keyring_for_tests(&mut self, keyring: std::sync::Arc<dyn Keyring>) {
        self.instances.keyring = std::sync::Arc::clone(&keyring);
        let prober = Box::new(instances::StaticReadyProber::new(keyring));
        let mut probed = HashMap::new();
        for inst in &self.instances.settings.settings().instances {
            probed.insert(inst.id.clone(), prober.quick_probe(inst));
        }
        self.instances.probed = probed;
        self.instances.probe_runner = crate::probe::ProbeRunner::new(prober).ok();
    }

    /// Drains queued `crowbar_agent_context_v1` and `crowbar_thread_socket_v1`
    /// events on Lever's persistent Fulcrum Wayland connection and resolves
    /// any in-turn waits woken by desktop window events.
    pub fn on_fulcrum_wayland_readable(&mut self) -> Effects {
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            mgr.drain_events();
        }
        self.sync_fulcrum_wayland_generation();
        self.pump_tree_bridge();
        let desktop_locked = self
            .fulcrum_wayland
            .as_ref()
            .and_then(FulcrumWaylandManager::is_desktop_locked)
            .unwrap_or(false);
        let desktop_unlocked = self.instances.last_desktop_locked && !desktop_locked;
        self.instances.last_desktop_locked = desktop_locked;
        let mut effects = self.process_waits();
        if desktop_unlocked && self.instances.probed.values().any(|p| p.keyring_locked) {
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
                let generation = runner.request_probe(affected);
                self.instances.requested_gen = generation;
            }
        }
        self.refresh_idle_timers();
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.take_peer_replies());
        effects
    }

    pub(super) fn fetch_fulcrum_snapshot(&mut self) -> Option<fulcrum::DesktopContext> {
        let snap = self
            .fulcrum_wayland
            .as_mut()
            .and_then(|mgr| mgr.fetch_snapshot(fulcrum::SNAPSHOT_TIMEOUT));
        self.sync_fulcrum_wayland_generation();
        snap
    }

    /// Runs `f` against `thread_id`'s Wayland socket (or an ephemeral socket
    /// when `key != thread_id`, such as a `"pending:..."` alias).
    pub(super) fn with_thread_wayland_socket<T>(
        &mut self,
        thread_id: &str,
        key: &str,
        f: impl FnOnce(&Path) -> Result<T, fulcrum::FulcrumError>,
    ) -> Result<T, fulcrum::FulcrumError> {
        let Some(mgr) = self.fulcrum_wayland.as_mut() else {
            return Err(fulcrum::FulcrumError::Unavailable(
                "Fulcrum is not configured.".to_string(),
            ));
        };
        let (path, ephemeral_id) = if key == thread_id {
            let p = mgr
                .ensure_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT)
                .map_err(fulcrum::FulcrumError::Unavailable)?;
            (p, None)
        } else {
            let (id, p) = mgr
                .create_ephemeral_socket(key, fulcrum::SNAPSHOT_TIMEOUT)
                .map_err(fulcrum::FulcrumError::Unavailable)?;
            (p, Some(id))
        };
        self.sync_fulcrum_wayland_generation();
        let res = f(&path);
        if let Some(id) = ephemeral_id {
            if let Some(mgr) = self.fulcrum_wayland.as_mut() {
                mgr.destroy_ephemeral_socket(id);
            }
            self.sync_fulcrum_wayland_generation();
        }
        res
    }

    /// The thread's own Fulcrum Wayland socket, made if it has none yet: the
    /// `WAYLAND_DISPLAY` of its harness and of every `crowbar` it runs. `None`
    /// when Lever has no Fulcrum connection or Fulcrum made no socket, which
    /// is logged.
    pub(super) fn thread_wayland_socket(&mut self, thread_id: &str, log: &mut Log) -> Option<PathBuf> {
        let mgr = self.fulcrum_wayland.as_mut()?;
        match mgr.ensure_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT) {
            Ok(path) => Some(path),
            Err(err) => {
                let _ = log.write(
                    Event::Error,
                    &format!("could not create Wayland socket for {thread_id}: {err}"),
                );
                None
            }
        }
    }

    /// Marks running per-thread harnesses stale whenever Fulcrum's Wayland
    /// manager connection dropped or reconnected (e.g. Fulcrum restarted), so
    /// harnesses pick up fresh `WAYLAND_DISPLAY` sockets once idle.
    pub(super) fn sync_fulcrum_wayland_generation(&mut self) {
        let Some(gen_now) = self
            .fulcrum_wayland
            .as_ref()
            .map(FulcrumWaylandManager::reconnect_generation)
        else {
            return;
        };
        if gen_now != self.fulcrum_wayland_gen {
            self.fulcrum_wayland_gen = gen_now;
            self.captures.clear_sessions();
            self.clear_tree_bridge();
            self.waits.on_fulcrum_reconnected();
            for (key, slot) in &mut self.harnesses {
                if matches!(key, HarnessKey::Thread(_)) {
                    slot.env_stale = true;
                }
            }
        }
    }

    /// Overrides volatile capture TTL and inline Share timeout (for tests).
    pub fn set_share_timeouts_for_test(&mut self, capture_ttl: Duration, share_request_timeout: Duration) {
        self.capture_ttl = capture_ttl;
        self.share_request_timeout = share_request_timeout;
    }

    /// Overrides the volatile capture runtime root (for tests running in
    /// environments without `$XDG_RUNTIME_DIR`).
    pub fn set_capture_runtime_dir_for_test(&mut self, dir: PathBuf) {
        self.capture_runtime_override = Some(dir);
    }

    /// Overrides the `crowbar` command binary path watched by `ActionCatalog`
    /// (for in-process tests).
    pub fn set_crowbar_bin_for_test(&mut self, bin: PathBuf) {
        self.actions = ActionCatalog::new(Some(bin));
    }

    /// Drains any deferred peer replies queued by a request handler (such as
    /// `answer-share` or `stop` unblocking a paused MCP tool peer).
    pub fn take_peer_replies(&mut self) -> Vec<PeerReply> {
        std::mem::take(&mut self.pending_peer_replies)
    }

    /// Pollable descriptors for every running harness process.
    pub fn harness_poll_fds(&self) -> Vec<HarnessPollFd> {
        self.harnesses
            .iter()
            .map(|(key, slot)| HarnessPollFd {
                key: key.clone(),
                stdout_fd: slot.harness.stdout_fd(),
                stdin_fd: slot.harness.wants_write().then(|| slot.harness.stdin_fd()).flatten(),
            })
            .chain(self.title_poll_fds())
            .collect()
    }

    pub fn fulcrum_wayland_fd(&self) -> Option<RawFd> {
        self.fulcrum_wayland.as_ref().and_then(FulcrumWaylandManager::raw_fd)
    }

    pub fn capture_worker_fd(&self) -> Option<RawFd> {
        self.captures.fd()
    }

    pub fn actions_watcher_fd(&self) -> Option<RawFd> {
        self.actions.watcher_fd()
    }

    /// Refreshes the OS action catalog on demand and marks running harnesses
    /// stale whenever the catalog changes so OpenCode permission rules update
    /// once idle.
    pub(super) fn refresh_actions(&mut self) -> bool {
        refresh_actions_catalog(&mut self.actions, &mut self.harnesses)
    }

    /// Handles an `inotify` event on the `crowbar` command binary, reloading
    /// its action catalog and marking running harnesses stale so permissions
    /// refresh once idle.
    pub fn on_actions_changed(&mut self, log: &mut Log) {
        match self.actions.on_watcher_readable() {
            Ok(true) => {
                let count = self.actions.tools().len();
                let _ = log.write(
                    Event::Harness,
                    &format!("reloaded {count} OS action tool(s) from crowbar describe"),
                );
                for slot in self.harnesses.values_mut() {
                    slot.env_stale = true;
                }
            }
            Ok(false) => {}
            Err(err) => {
                let _ = log.write(Event::Error, &format!("could not reload crowbar actions: {err}"));
            }
        }
    }

    pub(super) fn thread_harness(&self, thread_id: &str) -> Option<&dyn Harness> {
        self.harnesses
            .get(&HarnessKey::Thread(thread_id.to_string()))
            .map(|s| s.harness.as_ref())
    }

    pub(super) fn thread_harness_mut(&mut self, thread_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses
            .get_mut(&HarnessKey::Thread(thread_id.to_string()))
            .map(|s| &mut s.harness)
    }

    pub(super) fn probe_harness(&self, instance_id: &str) -> Option<&dyn Harness> {
        self.harnesses
            .get(&HarnessKey::Probe(instance_id.to_string()))
            .map(|s| s.harness.as_ref())
    }

    pub(super) fn probe_harness_mut(&mut self, instance_id: &str) -> Option<&mut Box<dyn Harness>> {
        self.harnesses
            .get_mut(&HarnessKey::Probe(instance_id.to_string()))
            .map(|s| &mut s.harness)
    }

    pub(super) fn slot_instance_id(&self, key: &HarnessKey) -> Option<String> {
        self.harnesses
            .get(key)
            .map(|s| s.instance_id.clone())
            .or_else(|| key.probe_instance_id().map(str::to_string))
    }

    pub(super) fn any_free_models_stale_for(&self, instance_id: &str) -> bool {
        self.harnesses
            .values()
            .any(|s| s.instance_id == instance_id && s.free_models_stale)
    }

    /// The harness processes Lever has running, a title's run among them:
    /// what ending another harness's processes, or reaping orphans, must
    /// leave alone.
    pub(super) fn active_harness_pids(&self, exclude: Option<&HarnessKey>) -> Vec<u32> {
        self.harnesses
            .iter()
            .filter(|(k, _)| exclude != Some(*k))
            .filter_map(|(_, s)| s.harness.pid())
            .chain(self.title_run_pids())
            .collect()
    }

    /// Whether `session_id` is currently owned or being loaded by any running
    /// harness of the same instance for a thread other than `thread_id`.
    pub(super) fn session_owned_or_loading_elsewhere(
        &self,
        instance_id: &str,
        thread_id: &str,
        session_id: &str,
    ) -> bool {
        self.harnesses.iter().any(|(key, slot)| {
            if slot.instance_id != instance_id || key.thread_id() == Some(thread_id) {
                return false;
            }
            slot.harness
                .thread_for_session(session_id)
                .is_some_and(|owner| owner != thread_id)
                || slot.harness.is_loading_session(session_id)
        })
    }

    /// Whether `session_id` is currently owned by any running harness of the
    /// same instance for a thread other than `thread_id`.
    pub(super) fn session_owned_by_other(&self, instance_id: &str, thread_id: &str, session_id: &str) -> bool {
        session_owned_by_other_in(&self.harnesses, instance_id, thread_id, session_id)
    }

    /// Resolves the harness instance owning `thread_id` from its live slot,
    /// falling back to the stored thread record.
    pub(super) fn live_thread_instance(&self, thread_id: &str) -> Option<String> {
        if let Some(id) = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string())) {
            return Some(id);
        }
        self.store
            .thread_meta(thread_id)
            .ok()
            .flatten()
            .and_then(|meta| self.resolve_thread_instance(&meta))
    }

    /// All live child/subagent session IDs belonging to threads on `instance_id`.
    pub(super) fn harness_children_for_instance(&self, instance_id: &str) -> Vec<String> {
        self.turns
            .harness_children_where(|tid| self.live_thread_instance(tid).as_deref() == Some(instance_id))
    }

    /// Whether `child_sid` is a live child/subagent session on `instance_id`.
    pub(super) fn instance_has_harness_child(&self, instance_id: &str, child_sid: &str) -> bool {
        self.turns.contains_harness_child_where(child_sid, |tid| {
            self.live_thread_instance(tid).as_deref() == Some(instance_id)
        })
    }

    /// Whether `child_sid` is currently owned by another thread on the same
    /// harness instance as `thread_id`.
    pub(super) fn subagent_owned_by_other_in_instance(&self, thread_id: &str, child_sid: &str) -> bool {
        let Some(instance_id) = self.live_thread_instance(thread_id) else {
            return false;
        };
        self.turns.subagent_owned_by_other_where(thread_id, child_sid, |tid| {
            self.live_thread_instance(tid).as_deref() == Some(instance_id.as_str())
        })
    }

    pub(super) fn clear_idle_since(&mut self, key: &HarnessKey) {
        if let Some(slot) = self.harnesses.get_mut(key) {
            slot.idle_since = None;
        }
    }

    pub(super) fn request_kill_for_thread(&mut self, thread_id: &str, why: &'static str) {
        if let Some(slot) = self.harnesses.get_mut(&HarnessKey::Thread(thread_id.to_string())) {
            slot.kill_wanted = Some(why);
        }
    }

    fn holds_prompt_during_subagent_request(&self, thread_id: &str) -> bool {
        self.thread_harness(thread_id)
            .is_some_and(|h| h.capabilities().holds_prompt_during_subagent_request)
    }

    fn subagent_request_holds_prompt(&self, thread_id: &str) -> bool {
        self.holds_prompt_during_subagent_request(thread_id) && self.turns.has_waiting_subagent_request(thread_id)
    }

    pub(super) fn slot_has_active_work(&self, key: &HarnessKey) -> bool {
        self.turns.has_active_work_for(key)
            || key.thread_id().is_some_and(|tid| {
                self.terminal_reads.has_work_for_thread(tid)
                    || self.captures.has_work_for_thread(tid)
                    || self.waits.has_work_for_thread(tid)
                    || self.pending_actions.has_work_for_thread(tid)
            })
            || self.catalog.has_active_work_for(key)
            || self.discovery.has_active_work_for(key)
            || self.harnesses.get(key).is_some_and(|s| s.harness.probing_models())
    }

    fn harness_label(&self, key: &HarnessKey, instance_id: Option<&str>, pid: Option<u32>) -> String {
        let name = instance_id
            .and_then(|id| self.instance_config(id))
            .map(|c| c.name.as_str())
            .or(instance_id)
            .unwrap_or("harness");
        match (pid, key.thread_id()) {
            (Some(pid), Some(tid)) => format!("{name} (process {pid}) for {tid}"),
            (Some(pid), None) => format!("{name} (process {pid})"),
            (None, Some(tid)) => format!("{name} for {tid}"),
            (None, None) => name.to_string(),
        }
    }

    fn slot_idle_timeout(&self, key: &HarnessKey) -> Duration {
        match key {
            HarnessKey::Thread(_) => self.idle_timeout,
            HarnessKey::Probe(_) | HarnessKey::Title(_) => self.idle_timeout.min(MAX_PROBE_IDLE_TIMEOUT),
        }
    }

    /// How long `key` may still sit idle, when it is idle.
    fn slot_idle_remaining(&self, key: &HarnessKey) -> Option<Duration> {
        let slot = self.harnesses.get(key)?;
        let since = slot.idle_since?;
        if self.slot_has_active_work(key) {
            return None;
        }
        Some(self.slot_idle_timeout(key).saturating_sub(since.elapsed()))
    }

    /// Attempts to re-establish Lever's persistent Wayland manager connection
    /// to Fulcrum when configured and currently disconnected.
    pub(super) fn maybe_reconnect_fulcrum(&mut self, force: bool) {
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            mgr.reconnect_if_needed(FULCRUM_RECONNECT_TIMEOUT, FULCRUM_RECONNECT_INTERVAL, force);
        }
        self.sync_fulcrum_wayland_generation();
    }

    fn next_fulcrum_reconnect(&self) -> Option<Duration> {
        self.fulcrum_wayland
            .as_ref()
            .and_then(|m| m.next_reconnect_wait(FULCRUM_RECONNECT_INTERVAL))
    }

    /// Timeout in milliseconds for `poll(2)`, or `-1` when Lever waits for
    /// nothing but its peers and its harnesses.
    pub fn poll_timeout_ms(&self) -> libc::c_int {
        if self.harnesses.values().any(|s| s.harness.has_pending_events()) || self.titles.has_pending_events() {
            return 0;
        }
        let idle = self
            .harnesses
            .keys()
            .filter_map(|key| self.slot_idle_remaining(key))
            .min();
        let retry = self.journal.retry_wait();
        let stop = self
            .turns
            .working_turns
            .values()
            .filter_map(|t| t.stop_asked)
            .chain(self.turns.working_subagents.values().filter_map(|s| s.stop_asked))
            .map(|asked| self.stop_timeout.saturating_sub(asked.elapsed()))
            .chain(self.catalog.min_mode_wait(self.stop_timeout))
            .min();
        let quiet = self
            .turns
            .working_turns
            .iter()
            .filter_map(|(tid, active)| self.harness_turn_quiet_in(tid, active))
            .min();
        let discovery = self.discovery.next_wait(Instant::now());
        let share_timeout = self.next_share_request_timeout();
        let terminal_timeout = self.terminal_reads.next_timeout();
        let wait_timeout = self.waits.next_timeout();
        let machine_timeout = self.machine_next_timeout();
        let later_timeout = self.later_next_timeout();
        let root_ask_timeout = self.root_asks.next_timeout();
        let capture_expiry = self.next_capture_expiry();
        let fulcrum_reconnect = self.next_fulcrum_reconnect();
        let title_timeout = self.titles.next_timeout();
        match [
            idle,
            retry,
            stop,
            quiet,
            discovery,
            share_timeout,
            terminal_timeout,
            wait_timeout,
            machine_timeout,
            later_timeout,
            root_ask_timeout,
            capture_expiry,
            fulcrum_reconnect,
            title_timeout,
        ]
        .into_iter()
        .flatten()
        .min()
        {
            None => -1,
            // Rounded up: the last part of a millisecond is waited for, not
            // spun through.
            Some(wait) => wait.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as libc::c_int,
        }
    }

    /// How long until a `HarnessStarted` turn may be taken as done once quiet,
    /// returning `None` while any act, waiting request, subagent, or terminal
    /// read still holds it.
    fn harness_turn_quiet_in(&self, tid: &str, active: &turns::WorkingTurn) -> Option<Duration> {
        if self.terminal_reads.has_work_for_turn(tid, active.turn)
            || self.captures.has_work_for_turn(tid, active.turn)
            || self.waits.has_work_for_turn(tid, active.turn)
            || self.root_asks.has_work_for_turn(tid, active.turn)
            || self.pending_actions.has_work_for_turn(tid, active.turn)
        {
            return None;
        }
        self.turns.harness_turn_quiet_in(tid, active, self.wake_quiet)
    }

    /// Detects any harness process that exited on its own (even when a
    /// surviving child still holds its stdout pipe open, #427), drains any
    /// remaining buffered stdout without running post-batch idle reaping or
    /// queue draining, and runs full exit teardown right away.
    pub fn reap_exited_harnesses(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        let exited_keys: Vec<HarnessKey> = self
            .harnesses
            .iter_mut()
            .filter_map(|(k, slot)| slot.harness.has_exited().then(|| k.clone()))
            .collect();
        for key in exited_keys {
            if self.harnesses.contains_key(&key) {
                effects.extend(self.drain_harness_readable_only(&key, log));
            }
            if self.harnesses.contains_key(&key) {
                effects.extend(self.on_harness_exited_for(&key, log));
            }
        }
        self.harvest_reaped_orphans();
        effects.extend(self.process_waits());
        effects
    }

    /// What Lever does each time it wakes: tears down any exited harness, reaps
    /// ended orphans, saves the ends of turns the database did not take before,
    /// carries out a Stop a harness did not, stops harnesses whose environment
    /// changed once idle, and stops any harness that has been idle for its
    /// timeout.
    pub fn on_wake(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects {
            broadcasts: std::mem::take(&mut self.pending_peer_broadcasts),
            replies: std::mem::take(&mut self.pending_peer_replies),
        };
        effects.extend(self.reap_exited_harnesses(log));
        for _ in 0..8 {
            let pending_keys: Vec<HarnessKey> = self
                .harnesses
                .iter()
                .filter(|(_, slot)| slot.harness.has_pending_events())
                .map(|(k, _)| k.clone())
                .collect();
            if pending_keys.is_empty() {
                break;
            }
            for key in pending_keys {
                if self.harnesses.contains_key(&key) {
                    effects.extend(self.on_harness_readable_for(&key, log));
                }
            }
        }
        effects.broadcasts.extend(self.process_titles(log));
        self.harvest_reaped_orphans();
        self.maybe_reconnect_fulcrum(false);
        self.give_up_unanswered_live_list(log);
        for inst_id in self.discovery.take_due_instances(Instant::now()) {
            self.trigger_discovery_for(&inst_id, log);
        }
        self.save_endings();
        self.sweep_expired_captures();
        let expired_shares = self.expire_waiting_shares();
        let expired_terminal = self.expire_terminal_reads();
        let wait_effects = self.process_waits();
        let root_effects = self.process_root_asks(log);
        effects.extend(root_effects);
        effects.replies.extend(self.pending_actions.drain_replies());
        effects
            .broadcasts
            .extend(std::mem::take(&mut self.pending_peer_broadcasts));
        effects.replies.extend(std::mem::take(&mut self.pending_peer_replies));
        effects.broadcasts.extend(expired_shares);
        effects.broadcasts.extend(expired_terminal);
        effects.extend(wait_effects);
        effects.broadcasts.extend(self.send_held_prompts(log));
        // A turn the harness began that it has said nothing in since the
        // person stopped it, with nothing of it still working, has stopped:
        // the harness need not be.
        let mut stopped_quiet: Vec<(String, u64)> = self
            .turns
            .working_turns
            .iter()
            .filter(|(tid, t)| {
                let TurnDispatch::HarnessStarted {
                    last_heard, open_acts, ..
                } = &t.dispatch
                else {
                    return false;
                };
                // What an older turn still does does not hold this one: a
                // subagent of it stopped on its own is given its own time.
                t.stop_asked
                    .is_some_and(|asked| asked.elapsed() >= self.stop_timeout && *last_heard <= asked)
                    && open_acts.is_empty()
                    && !self
                        .turns
                        .waiting
                        .values()
                        .any(|w| &w.thread_id == *tid && w.turn == t.turn)
                    && !self
                        .turns
                        .waiting_shares
                        .values()
                        .any(|w| &w.thread_id == *tid && w.turn == t.turn)
                    && !self.terminal_reads.has_work_for_turn(tid, t.turn)
                    && !self.captures.has_work_for_turn(tid, t.turn)
                    && !self.waits.has_work_for_turn(tid, t.turn)
                    && !self.pending_actions.has_work_for_turn(tid, t.turn)
                    && !self
                        .turns
                        .working_subagents
                        .values()
                        .any(|s| &s.thread_id == *tid && s.turn == t.turn)
            })
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        stopped_quiet.sort();
        for (thread_id, turn) in stopped_quiet {
            self.turns.working_turns.remove(&thread_id);
            effects
                .broadcasts
                .extend(self.end_turn(&thread_id, turn, "stopped", None, log));
            effects.broadcasts.push(Broadcast {
                thread_id: thread_id.clone(),
                message: json!({ "event": "stopped", "thread": thread_id, "turn": turn }),
            });
        }
        let mut overdue: Vec<(String, u64)> = self
            .turns
            .working_turns
            .iter()
            .filter(|(_, t)| t.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        overdue.sort();
        for (thread_id, turn) in overdue {
            effects.extend(self.force_stop(&thread_id, turn, log));
        }
        // A turn the harness began that has gone quiet is done.
        let mut quiet: Vec<(String, u64)> = self
            .turns
            .working_turns
            .iter()
            .filter(|(tid, active)| {
                self.harness_turn_quiet_in(tid, active)
                    .is_some_and(|left| left.is_zero())
            })
            .map(|(tid, active)| (tid.clone(), active.turn))
            .collect();
        quiet.sort();
        for (thread_id, turn) in quiet {
            effects.broadcasts.extend(self.end_harness_turn(&thread_id, turn, log));
        }
        self.refresh_idle_timers();
        let mut overdue_subagent_threads: Vec<String> = self
            .turns
            .working_subagents
            .values()
            .filter(|s| s.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|s| s.thread_id.clone())
            .collect();
        overdue_subagent_threads.sort();
        overdue_subagent_threads.dedup();
        for tid in overdue_subagent_threads {
            effects.extend(self.kill_harness_slot(
                &HarnessKey::Thread(tid),
                "it did not stop a subagent when asked",
                log,
            ));
        }
        // A harness that has not answered a mode change in that time, a
        // stopped turn's or one set between turns, is ended too: until it
        // answers, the thread is held, and its session's mode is not known.
        let overdue_mode_threads = self.catalog.overdue_mode_threads(self.stop_timeout);
        for tid in overdue_mode_threads {
            let key = HarnessKey::Thread(tid);
            if self.harnesses.contains_key(&key) {
                effects.extend(self.kill_harness_slot(&key, "it did not answer a change of mode", log));
            }
        }
        self.reap_stale_and_idle_harnesses(log);
        effects.broadcasts.extend(self.drain_queues(log));
        // After the turns this wake ended, and the messages that wait: a
        // wait's turn goes when its thread is free of both.
        effects.broadcasts.extend(self.run_later_waits(log));
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.take_peer_replies());
        effects
    }

    fn reap_stale_and_idle_harnesses(&mut self, log: &mut Log) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let Some(slot) = self.harnesses.get(&key) else {
                continue;
            };
            let stale = slot.env_stale;
            let active = self.slot_has_active_work(&key);
            if stale && !active {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else if let HarnessKey::Probe(ref inst_id) = key
                && self.catalog.instance(inst_id).is_some_and(|c| c.models_refresh_pending)
                && !active
            {
                let inst_id = inst_id.clone();
                self.catalog.instance_mut(&inst_id).models_refresh_pending = false;
                self.stop_harness_slot(&key, "to refresh Models after sign-in", log);
                self.read_what_the_harness_offers(&inst_id, log);
            } else if self.slot_idle_remaining(&key).is_some_and(|left| left.is_zero()) {
                self.stop_harness_slot(&key, "after idle timeout", log);
            }
        }
    }

    /// Drops any deferred replies waiting for a peer that has disconnected.
    /// An in-flight `session/set_config_option` RPC keeps its thread locked
    /// until the harness answers, with `peer_id` cleared so no reply is sent.
    pub fn on_peer_gone(&mut self, peer_id: u64) {
        let was_surface = self.surface_peers.remove(&peer_id);
        let withdrawn = self.withdraw_waiting_shares(|w| w.peer_id == peer_id, "The tool connection closed.");
        self.pending_peer_broadcasts.extend(withdrawn);
        self.cancel_terminal_reads(|r| r.peer_id == peer_id, "The tool connection closed.", false);
        let cancelled_waits = self.cancel_waits_for_peer(peer_id, "The connection closed.");
        self.pending_peer_broadcasts.extend(cancelled_waits);
        self.captures.cancel_for_peer(peer_id, "The connection closed.");
        self.pending_actions.cancel_peer(peer_id);
        if was_surface && self.surface_peers.is_empty() && !self.turns.waiting_shares.is_empty() {
            let no_surface = self.withdraw_waiting_shares(
                |_| true,
                "The Agent's surface closed before the share request was answered.",
            );
            self.pending_peer_broadcasts.extend(no_surface);
        }
        self.catalog.on_peer_gone(peer_id);
        self.turns.on_peer_gone(peer_id);
        self.discovery.on_peer_gone(peer_id);
        self.instances.on_peer_gone(peer_id);
        self.refresh_idle_timers();
    }

    pub fn on_harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_writable(*id, log);
            return Effects {
                broadcasts,
                replies: self.take_peer_replies(),
            };
        }
        let ok = self.harnesses.get_mut(key).is_none_or(|s| s.harness.on_writable());
        if !ok {
            let mut effects = self.on_harness_exited_for(key, log);
            effects.broadcasts.extend(self.drain_queues(log));
            effects.broadcasts.extend(self.turns.activity_changed());
            effects.replies.extend(self.take_peer_replies());
            return effects;
        }
        Effects::default()
    }

    /// Flushes writable buffers across all running harnesses (convenience for
    /// in-process tests).
    pub fn on_harness_writable(&mut self, log: &mut Log) -> Effects {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        let mut effects = Effects::default();
        for key in keys {
            effects.extend(self.on_harness_writable_for(&key, log));
        }
        effects
    }

    fn drain_harness_readable_only(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let (events, probes, batch_gen, instance_id) = match self.harnesses.get_mut(key) {
            Some(slot) => {
                let events = slot.harness.on_readable();
                let probes = slot.harness.take_new_probe_sessions();
                (events, probes, slot.generation, slot.instance_id.clone())
            }
            None => return Effects::default(),
        };
        // A session Lever opened only to read what the harness offers is
        // never a thread, after this harness is gone too: it is remembered
        // before anything in the batch can end the harness.
        for probe in probes {
            if let Err(err) = self
                .store
                .remember_ignored_session(&instance_id, &probe, "probe", unix_now())
            {
                store_failed(log, &err);
            }
        }
        let mut effects = Effects::default();
        self.in_harness_batch = true;
        for ev in events {
            match ev {
                HarnessEvent::Exited => {
                    effects.extend(self.on_harness_exited_for(key, log));
                    break;
                }
                other => effects.extend(self.apply_harness_event(key, other, log)),
            }
            let kill_why = self.harnesses.get_mut(key).and_then(|s| s.kill_wanted.take());
            if let Some(why) = kill_why {
                effects.extend(self.kill_harness_slot(key, why, log));
            }
            // What came after in the same read was the stopped harness's:
            // it says nothing of the work Lever has ended.
            if self.harnesses.get(key).is_none_or(|s| s.generation != batch_gen) {
                break;
            }
        }
        self.in_harness_batch = false;
        effects
    }

    pub fn on_harness_readable_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_readable(*id, log);
            return Effects {
                broadcasts,
                replies: self.take_peer_replies(),
            };
        }
        // What a turn changed before it ended is its own (#591).
        self.mark_own_turn_changes();
        let mut effects = self.drain_harness_readable_only(key, log);
        // If the harness process itself already exited while a surviving child
        // still holds stdout open (no EOF), tear down its group before running
        // post-batch idle reaping or queue draining (#427).
        if self.harnesses.get_mut(key).is_some_and(|s| s.harness.has_exited()) {
            effects.extend(self.on_harness_exited_for(key, log));
        }
        // A request the harness withdrew, or a subagent's end, can free a
        // prompt that waited on it, as can the end of the batch.
        effects.broadcasts.extend(self.send_held_prompts(log));
        self.refresh_idle_timers();
        self.reap_stale_and_idle_harnesses(log);
        effects.broadcasts.extend(self.drain_queues(log));
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.take_peer_replies());
        effects
    }

    /// Reads pending events from all running harnesses (convenience for
    /// in-process tests).
    pub fn on_harness_readable(&mut self, log: &mut Log) -> Effects {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        let mut effects = Effects::default();
        for key in keys {
            effects.extend(self.on_harness_readable_for(&key, log));
        }
        for id in self.title_run_ids() {
            effects.broadcasts.extend(self.on_title_readable(id, log));
        }
        effects.replies.extend(self.take_peer_replies());
        effects
    }

    pub fn shutdown(mut self, log: &mut Log) -> Result<(), String> {
        self.captures.shutdown();
        self.cleanup_all_captures();
        // Dropping the persistent Fulcrum Wayland connection immediately clears
        // any memory-only Allowances and per-thread Wayland sockets held by
        // Fulcrum for this Lever instance.
        if let Some(mut mgr) = self.fulcrum_wayland.take() {
            mgr.shutdown();
        }
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            self.stop_harness_slot(&key, "on Lever stop", log);
        }
        self.stop_title_runs();
        // How requests and turns ended goes in first, if the database takes
        // it now. What was working ends here, and the record says so now,
        // not at the next start.
        self.save_endings();
        if let Err(err) = self.store.interrupt_all_working(unix_now()) {
            store_failed(log, &err);
        }
        if let Err(err) = self.store.withdraw_all_waiting() {
            store_failed(log, &err);
        }
        self.save_endings();
        self.store.close()
    }

    pub(super) fn ensure_harness(&mut self, key: HarnessKey, instance_id: &str, log: &mut Log) -> Result<(), String> {
        if self.harnesses.contains_key(&key) {
            if self.harnesses.get(&key).is_some_and(|s| s.env_stale) && !self.slot_has_active_work(&key) {
                self.stop_harness_slot(&key, "after harness settings changed", log);
            } else {
                return Ok(());
            }
        }
        let cfg = self
            .resolve_harness_config(instance_id)
            .map_err(|err| err.message().to_string())?;
        let free_hosted_models = self.free_hosted_models_for(instance_id);
        self.refresh_actions();
        let thread_id = key.thread_id().map(str::to_string);
        let cgroup_dir = thread_id
            .as_deref()
            .and_then(|tid| self.cgroups.prepare_thread_group(tid, log));
        let wayland_display = thread_id
            .as_deref()
            .and_then(|tid| self.thread_wayland_socket(tid, log));
        self.sync_fulcrum_wayland_generation();
        let mcp_server = self.mcp.register_harness(&key, self.actions.permission_specs());

        let spawn_opts = HarnessLaunchOptions {
            free_hosted_models,
            mcp_server: mcp_server.clone(),
            thread_id: thread_id.clone(),
            cgroup_dir: cgroup_dir.clone(),
            wayland_display: wayland_display.clone(),
            unsaved: false,
        };
        let (harness, in_cgroup) = match self.harness_factory.spawn(&cfg, spawn_opts) {
            Ok(harness) => (harness, cgroup_dir.is_some()),
            Err(HarnessSpawnError::Cgroup(io_err)) => {
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.note_spawn_placement_failed(tid, &io_err, log);
                }
                match self.harness_factory.spawn(
                    &cfg,
                    HarnessLaunchOptions {
                        free_hosted_models,
                        mcp_server,
                        thread_id: thread_id.clone(),
                        cgroup_dir: None,
                        wayland_display,
                        unsaved: false,
                    },
                ) {
                    Ok(harness) => (harness, false),
                    Err(err) => {
                        self.mcp.remove_harness(&key);
                        return Err(err.to_string());
                    }
                }
            }
            Err(HarnessSpawnError::Harness(msg)) => {
                self.mcp.remove_harness(&key);
                if let Some(tid) = thread_id.as_deref() {
                    self.cgroups.remove_if_empty(tid);
                }
                return Err(msg);
            }
        };

        if !in_cgroup && let (Some(tid), Some(pid)) = (thread_id.as_deref(), harness.pid()) {
            self.cgroups
                .record_fallback_process(tid, pid, harness.start_time().unwrap_or(0));
        }

        let who = self.harness_label(&key, Some(instance_id), harness.pid());
        let _ = log.write(Event::Harness, &format!("started {who}"));

        self.next_harness_gen = self.next_harness_gen.wrapping_add(1);
        let generation = self.next_harness_gen;
        if let Some(tid) = thread_id.as_deref() {
            self.turns.pending_session_resets.remove(tid);
        }
        let slot_in_cgroup = in_cgroup && harness.is_in_cgroup();
        self.harnesses.insert(
            key,
            ManagedHarness {
                instance_id: instance_id.to_string(),
                harness,
                generation,
                idle_since: None,
                env_stale: false,
                free_models_stale: false,
                kill_wanted: None,
                live_list_unanswered: false,
                in_cgroup: slot_in_cgroup,
            },
        );
        Ok(())
    }

    /// Records the harness child's fallback process group when the child
    /// spawns lazily after `ensure_harness` (for example in `ensure_session`)
    /// without cgroup placement.
    pub(super) fn sync_fallback_pid(&mut self, key: &HarnessKey) {
        let Some(tid) = key.thread_id() else {
            return;
        };
        let Some(slot) = self.harnesses.get(key) else {
            return;
        };
        if let Some(pid) = slot.harness.pid()
            && (!slot.in_cgroup || !slot.harness.is_in_cgroup())
        {
            self.cgroups
                .record_fallback_process(tid, pid, slot.harness.start_time().unwrap_or(0));
        }
    }

    pub(super) fn stop_harness_slot(&mut self, key: &HarnessKey, reason: &str, log: &mut Log) {
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.stop();
            if let Some(tid) = key.thread_id() {
                self.cgroups.remove_if_empty(tid);
                self.cgroups.prune_fallback_groups(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cleanup_slot_ephemeral(key, stopped_instance.as_deref());
    }

    pub(super) fn kill_harness_slot(&mut self, key: &HarnessKey, why: &str, log: &mut Log) -> Effects {
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            if let Some(tid) = key.thread_id() {
                self.cgroups.kill_thread_group(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let _ = log.write(
                Event::Harness,
                &format!("stopped {who} and every process under it: {why}"),
            );
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.cgroups.kill_thread_group(tid, &keep);
        }
        self.after_harness_gone_for(key, stopped_instance.as_deref(), "The harness was stopped.", log)
    }

    pub(super) fn end_thread_processes(&mut self, thread_id: &str, reason: &str, log: &mut Log) -> Effects {
        let key = HarnessKey::Thread(thread_id.to_string());
        let keep = self.active_harness_pids(Some(&key));
        let mut stopped_instance = None;
        let had_harness = self.harnesses.contains_key(&key);
        if let Some(slot) = self.harnesses.remove(&key) {
            let pid = slot.harness.pid();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            let who = self.harness_label(&key, Some(&inst_id), pid);
            let _ = log.write(Event::Harness, &format!("stopped {who} {reason}"));
            stopped_instance = Some(inst_id);
        }
        self.cgroups.kill_thread_group(thread_id, &keep);
        if had_harness {
            self.after_harness_gone_for(&key, stopped_instance.as_deref(), reason, log)
        } else {
            self.mcp.remove_harness(&key);
            Effects::default()
        }
    }

    fn on_harness_exited_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let keep = self.active_harness_pids(Some(key));
        let mut stopped_instance = None;
        if let Some(slot) = self.harnesses.remove(key) {
            let pid = slot.harness.pid();
            let fault = slot.harness.fault();
            let inst_id = slot.instance_id;
            slot.harness.kill_tree(&keep);
            if let Some(tid) = key.thread_id() {
                self.cgroups.kill_thread_group(tid, &keep);
            }
            let who = self.harness_label(key, Some(&inst_id), pid);
            let what = match fault {
                Some(fault) => format!("{who} was stopped: it {fault}"),
                None => format!("{who} exited unexpectedly"),
            };
            let _ = log.write(Event::Harness, &what);
            stopped_instance = Some(inst_id);
        } else if let Some(tid) = key.thread_id() {
            self.cgroups.kill_thread_group(tid, &keep);
        }
        self.after_harness_gone_for(
            key,
            stopped_instance.as_deref(),
            "The harness exited unexpectedly.",
            log,
        )
    }

    fn cleanup_slot_ephemeral(&mut self, key: &HarnessKey, instance_id: Option<&str>) {
        self.mcp.remove_harness(key);
        self.lose_live_list_for(key);
        match key {
            HarnessKey::Thread(tid) => {
                self.turns.clear_thread_harness_ephemeral(tid);
                self.drop_thread_capture_sessions(tid);
                self.discovery.clear_history_load_for(tid);
            }
            HarnessKey::Probe(inst_id) => {
                if let Some(cat) = self.catalog.by_instance.get_mut(inst_id) {
                    cat.probe_wanted = false;
                    cat.models_refresh_pending = false;
                }
            }
            HarnessKey::Title(_) => {}
        }
        if let Some(inst_id) = instance_id
            && !self.harnesses.values().any(|s| s.instance_id == inst_id)
        {
            self.catalog.clear_on_all_harnesses_stopped_for(inst_id);
        }
        if self.harnesses.is_empty() {
            self.catalog.clear_thread_ephemeral_on_all_stopped();
        }
    }

    fn after_harness_gone_for(
        &mut self,
        key: &HarnessKey,
        instance_id: Option<&str>,
        why: &str,
        log: &mut Log,
    ) -> Effects {
        self.cleanup_slot_ephemeral(key, instance_id);

        let mut replies = self.fail_pending_peer_requests_for(key, why);
        let Some(tid) = key.thread_id() else {
            return Effects {
                broadcasts: Vec::new(),
                replies,
            };
        };

        self.catalog.modes_in_flight.retain(|(t, _)| t != tid);
        let mut broadcasts = self.withdraw_requests(|w| w.thread_id == tid, log);
        broadcasts.extend(self.withdraw_waiting_shares(|w| w.thread_id == tid, why));
        self.cancel_terminal_reads(|r| r.thread_id == tid, why, true);
        broadcasts.extend(self.cancel_waits(|t, _, _| t == tid, why, true));
        self.captures.cancel_for_thread(tid, why);
        replies.extend(self.take_peer_replies());

        // What this thread's harness had yet to say it took waits behind it.
        let mut remaining_steers = Vec::new();
        for pending in std::mem::take(&mut self.turns.pending_steers) {
            if pending.thread_id == tid {
                let effects = self.queue_untaken(pending, log);
                replies.extend(effects.replies);
                broadcasts.extend(effects.broadcasts);
            } else {
                remaining_steers.push(pending);
            }
        }
        self.turns.pending_steers = remaining_steers;

        // Every working subagent of this thread is interrupted, or stopped when
        // the person had asked to stop it.
        let now = unix_now();
        let sub_ids: Vec<String> = self
            .turns
            .working_subagents
            .iter()
            .filter(|(_, s)| s.thread_id == tid)
            .map(|(id, _)| id.clone())
            .collect();
        let mut ended_subs: Vec<WorkingSubagent> = sub_ids
            .into_iter()
            .filter_map(|id| self.turns.working_subagents.remove(&id))
            .collect();
        ended_subs.sort_by(|a, b| a.thread_id.cmp(&b.thread_id).then(a.subagent_id.cmp(&b.subagent_id)));
        for sub in ended_subs {
            let state = if sub.stop_asked.is_some() {
                "stopped"
            } else {
                "interrupted"
            };
            broadcasts.extend(self.end_subagent(&sub.thread_id, sub.turn, &sub.subagent_id, state, None, log));
            let record = SubagentRecord {
                id: sub.subagent_id,
                title: sub.title,
                state: state.to_string(),
                error: None,
                started: sub.started,
                ended: Some(now),
                messages: Vec::new(),
                acts: Vec::new(),
            };
            broadcasts.push(Broadcast {
                thread_id: sub.thread_id.clone(),
                message: subagent_event_json(&sub.thread_id, sub.turn, &record),
            });
        }

        // This thread's working turn is interrupted, or stopped when the person
        // had asked to stop it.
        if let Some(active) = self.turns.working_turns.remove(tid) {
            let state = if active.stop_asked.is_some() {
                "stopped"
            } else {
                "interrupted"
            };
            broadcasts.extend(self.end_turn(tid, active.turn, state, None, log));
            broadcasts.push(Broadcast {
                thread_id: tid.to_string(),
                message: json!({
                    "event": state,
                    "thread": tid,
                    "turn": active.turn,
                }),
            });
        }

        Effects { broadcasts, replies }
    }

    fn fail_pending_peer_requests_for(&mut self, key: &HarnessKey, message: &str) -> Vec<PeerReply> {
        let mut replies = Vec::new();
        self.turns.fail_pending_deletes_for(key, message, &mut replies);
        match key {
            HarnessKey::Thread(tid) => {
                self.catalog.fail_pending_for_thread(tid, message, &mut replies);
                self.discovery.fail_pending_for_thread(tid, message, &mut replies);
            }
            HarnessKey::Probe(inst_id) => {
                self.catalog.fail_pending_probe(inst_id, message, &mut replies);
            }
            HarnessKey::Title(_) => {}
        }
        replies
    }

    pub(super) fn refresh_idle_timers(&mut self) {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            let active = self.slot_has_active_work(&key);
            if let Some(slot) = self.harnesses.get_mut(&key) {
                if !active {
                    if slot.idle_since.is_none() {
                        slot.idle_since = Some(Instant::now());
                    }
                } else {
                    slot.idle_since = None;
                }
            }
        }
    }
}

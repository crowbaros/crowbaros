//! Lever's core service controller: owns the SQLite thread store, per-thread
//! harness processes and control groups (ADR 0050), active turns across
//! concurrent threads, discovery, catalog caching, and Lever's wire messages.

mod action_worker;
mod captures;
mod catalog;
mod coords;
mod decode;
mod discovery;
mod dispatch;
mod events;
mod harness_gone;
mod harness_io;
mod instance_resolve;
mod instances;
mod journal;
mod later;
mod lifecycle;
mod machine_events;
mod mcp_tools;
mod ops;
mod own_act;
mod queue;
mod record;
mod requests;
mod root_asks;
mod share_audit_state;
mod share_cards;
mod share_ledger;
mod shares;
mod slots;
mod socket;
mod stop;
mod subagents;
mod terminal;
mod titles;
mod trees;
mod turns;
mod waits;
mod wake;
mod wire;

pub use discovery::DEFAULT_DISCOVERY_DEBOUNCE;
pub use shares::sweep_stale_captures_dir;
pub use socket::{Broadcast, Effects, PeerReply, RequestOutcome};
pub use wire::{THREAD_LIST_SUBSCRIPTION, unix_now};

use action_worker::{ActionInvocationRequest, PendingActions, refresh_actions_catalog};
use captures::CaptureCoordinator;
use catalog::CatalogState;
use discovery::DiscoveryCoordinator;
use journal::WriteBehindJournal;
use mcp_tools::McpTools;
use record::{Recorded, Recorder};
use share_cards::ShareCards;
use shares::{CaptureEntry, short_app_label};
use turns::{TurnDispatch, TurnTracker};
use wire::store_failed;

use crate::actions::ActionCatalog;
use crate::cgroup::CgroupManager;
use crate::discovery::SessionDiscoverer;
use crate::fulcrum;
use crate::harness::{Harness, HarnessConfig, HarnessDialect, HarnessFactory};
use crate::keyring::{Keyring, LockedKeyring};
use crate::log::{Event, Log};
use crate::mcp::McpServerSpec;
use crate::probe::InstanceProber;
use crate::settings::{self, LeverSettings, SettingsManager};
use crate::store::Store;
use crate::wayland::FulcrumWaylandManager;
use crowbar_protocol::lever::{
    HarnessInstanceConfig, HarnessKind, InstanceModelsConfig, SHARE_KIND_DISPLAY, SHARE_KIND_USE_DISPLAY,
    SHARE_KIND_USE_WINDOW, SHARE_KIND_WINDOW,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Default time an idle thread's harness process stays running after its last
/// active turn, subagent, or waiting request ends (2 minutes).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60);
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
    pending_peer_replies: Vec<wire::PeerReply>,
    /// Broadcasts queued outside `handle_request` (e.g. a paused tool peer
    /// disconnecting in `on_peer_gone`), flushed on `on_wake`.
    pending_peer_broadcasts: Vec<wire::Broadcast>,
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

struct ServiceTiming {
    idle_timeout: Duration,
    stop_timeout: Duration,
    wake_quiet: Duration,
}

impl Service {
    /// Constructs Lever's production service backed by a watched
    /// [`SettingsManager`] (`~/.config/crowbaros/lever.json`), a non-blocking
    /// [`InstanceProber`], and a [`Keyring`].
    #[expect(
        clippy::too_many_arguments,
        reason = "public service constructor accepts injected OS ports and settings"
    )]
    pub fn with_settings(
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
            ServiceTiming {
                idle_timeout,
                stop_timeout,
                wake_quiet,
            },
        );
        svc.reconcile_discovery();
        svc.set_auto_titles(true);
        svc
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
            ServiceTiming {
                idle_timeout,
                stop_timeout,
                wake_quiet,
            },
        )
    }

    fn build(
        store: Store,
        instances: instances::InstanceCoordinator,
        harness_factory: Box<dyn HarnessFactory>,
        discovery: DiscoveryCoordinator,
        fulcrum_wayland_socket: Option<PathBuf>,
        tool_socket: PathBuf,
        timing: ServiceTiming,
    ) -> Self {
        let ServiceTiming {
            idle_timeout,
            stop_timeout,
            wake_quiet,
        } = timing;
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

    /// The tool servers Lever hands a thread's harness.
    fn mcp_servers_for_thread(&mut self, thread_id: &str) -> Vec<McpServerSpec> {
        let perms = self.actions.permission_specs();
        self.mcp.servers_for_thread(thread_id, perms)
    }

    /// Whether Lever has seen this instance offer a provider's Models.
    fn instance_provider_models_seen(&self, instance_id: &str) -> bool {
        self.store.instance_provider_models_seen(instance_id).unwrap_or(false)
    }

    /// Whether a thread has an act as root waiting on the person.
    fn has_root_ask(&self, thread_id: &str) -> bool {
        self.root_asks.has_work_for_thread(thread_id)
    }

    /// What Lever polls to hear the root helper answer an ask.
    fn root_ask_wake_fd(&self) -> Option<RawFd> {
        self.root_asks.wake_fd()
    }

    /// The threads that have an act as root waiting on the person, on its
    /// way or kept for a root helper that is not there yet.
    fn root_ask_thread_ids(&self) -> Vec<String> {
        self.root_asks
            .thread_ids()
            .chain(
                self.store
                    .root_asks()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| r.thread_id),
            )
            .collect()
    }

    /// Withdraws every act as root of `thread_id`: the root helper cancels
    /// each ask with Fulcrum, nothing runs, and a tool that waits is told.
    fn withdraw_root_asks(&mut self, thread_id: &str, why: &str, log: &mut Log) {
        for (record, peer, running) in self.root_asks.withdraw_thread(thread_id) {
            if let Err(err) = self.store.forget_root_ask(&record.id) {
                let _ = log.write(
                    Event::Error,
                    &format!("could not forget a withdrawn act as root: {err}"),
                );
            }
            if let Some(peer_id) = peer {
                self.pending_peer_replies.push(wire::PeerReply {
                    peer_id,
                    message: wire::mcp_result(
                        false,
                        if running {
                            format!("{why} The act as root had begun with the person's yes: a command is ended, and a software, power, or snapshot change finishes. Its result will not come: {}.", record.title)
                        } else {
                            format!("{why} The act as root was withdrawn, and nothing ran: {}.", record.title)
                        },
                        None,
                    ),
                    subscribe: None,
                });
            }
        }
        // Also purge unstarted DB rows queued for an unavailable root helper so they do not run after Stop.
        if let Err(err) = self.store.forget_root_asks_of(thread_id) {
            let _ = log.write(
                Event::Error,
                &format!("could not forget a thread's acts as root: {err}"),
            );
        }
    }

    /// What a share of `target` is called in a thread's record: a window by
    /// its app and title, as the thread last saw them or as Fulcrum has them.
    fn resolve_share_request_label(&mut self, thread_id: &str, kind: &str, target: Option<&str>) -> Option<String> {
        let target = target?;
        match kind {
            SHARE_KIND_DISPLAY | SHARE_KIND_USE_DISPLAY => Some(target.to_string()),
            SHARE_KIND_WINDOW | SHARE_KIND_USE_WINDOW => {
                let norm_target = fulcrum::normalize_window_id(target);
                let cached = self
                    .turns
                    .latest_desktop_context_for_thread(thread_id)
                    .and_then(|s| {
                        s.windows
                            .iter()
                            .find(|w| fulcrum::normalize_window_id(&w.id) == norm_target)
                    })
                    .cloned();
                let win = cached.or_else(|| {
                    self.fetch_fulcrum_snapshot().and_then(|s| {
                        s.windows
                            .into_iter()
                            .find(|w| fulcrum::normalize_window_id(&w.id) == norm_target)
                    })
                });
                if let Some(win) = win {
                    let app = short_app_label(&win.app_id);
                    let title = win.title.trim();
                    if !app.is_empty() && !title.is_empty() && !title.eq_ignore_ascii_case(app) {
                        return Some(format!("{app} — {title}"));
                    }
                    if !title.is_empty() {
                        return Some(title.to_string());
                    }
                    if !app.is_empty() {
                        return Some(app.to_string());
                    }
                }
                Some(target.to_string())
            }
            _ => None,
        }
    }

    /// Reconciles per-instance discovery watchers/runners against the current
    /// settings file.
    fn reconcile_discovery(&mut self) {
        self.discovery.reconcile(&self.instances);
    }

    /// Resumes any discovery scan that was skipped while `instance_id`'s
    /// keyring secrets were locked.
    fn resume_deferred_discovery_for(&mut self, instance_id: &str) {
        self.discovery.resume_deferred_for(instance_id);
    }

    /// Whether a thread's history is being read from its harness.
    fn loading_history(&self, thread_id: &str) -> bool {
        self.discovery.is_loading_history(thread_id)
    }

    /// Whether anything of a thread, or of an instance's probe, still needs
    /// the harness process in this slot.
    fn slot_has_active_work(&self, key: &HarnessKey) -> bool {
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

    /// Starts the idle clock of each harness nothing needs, and stops it for
    /// each that something does.
    fn refresh_idle_timers(&mut self) {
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

    /// The harness processes Lever has running, a title's run among them:
    /// what ending another harness's processes, or reaping orphans, must
    /// leave alone.
    fn active_harness_pids(&self, exclude: Option<&HarnessKey>) -> Vec<u32> {
        self.harnesses
            .iter()
            .filter(|(k, _)| exclude != Some(*k))
            .filter_map(|(_, s)| s.harness.pid())
            .chain(self.titles.run_pids())
            .collect()
    }

    /// Whether the request in hand came from inside a thread's control group:
    /// from the Agent, not the person.
    fn request_from_thread(&self) -> bool {
        self.request_peer.is_some_and(|peer| {
            sender_is_a_thread(peer.start_time, crate::sys::start_time(peer.pid), || {
                self.cgroups.thread_id_for_pid(peer.pid).is_some()
            })
        })
    }

    /// The Share cards that wait, and what the threads were shown, with the
    /// replies kept for the tools that wait on them.
    fn share_cards(&mut self) -> ShareCards<'_> {
        ShareCards::new(&mut self.turns, &mut self.pending_peer_replies)
    }

    /// Records one Agent input act (including exact typed text for `type`) in
    /// Lever's SQLite thread record and broadcasts it to subscribed peers.
    fn record_input_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        op: &shares::PendingInputOp,
        ok: bool,
        error_text: Option<&str>,
    ) -> Vec<wire::Broadcast> {
        let win_label = self
            .resolve_share_request_label(thread_id, SHARE_KIND_USE_WINDOW, Some(op.window_id()))
            .unwrap_or_else(|| op.window_id().to_string());
        let (title, detail) = shares::format_input_act_record(op, &win_label, error_text);
        let call_id = format!("input-{}", crate::sys::random_hex(6));
        let state = if ok {
            crowbar_protocol::lever::ActState::Done
        } else {
            crowbar_protocol::lever::ActState::Failed
        };
        self.record().own_act(
            thread_id,
            turn,
            subagent_id,
            own_act::OwnAct {
                call_id: &call_id,
                kind: "input",
                title: &title,
                state: &state,
                detail: detail.as_deref(),
            },
        )
    }

    /// Keeps a reply for a peer other than the one whose request is in hand,
    /// to go once that request is answered or Lever next wakes.
    fn reply_later(&mut self, reply: wire::PeerReply) {
        self.pending_peer_replies.push(reply);
    }

    /// As [`Self::reply_later`], for each of `replies`.
    fn reply_later_all(&mut self, replies: impl IntoIterator<Item = wire::PeerReply>) {
        self.pending_peer_replies.extend(replies);
    }

    /// Cancels the captures and the actions a turn still has on their way,
    /// and tells each tool that waits on one why.
    fn cancel_turn_work(&mut self, thread_id: &str, turn: u64, capture_why: &str, action_why: &str) {
        self.captures.cancel_for_turn(thread_id, Some(turn), capture_why);
        let cancelled_actions = self.pending_actions.cancel_for_turn(thread_id, Some(turn), action_why);
        self.reply_later_all(cancelled_actions);
    }

    /// A thread's record as it is to be read.
    fn recorded(&self) -> Recorded<'_> {
        Recorded::new(&self.store, &self.journal, &self.turns)
    }

    /// The in-turn waits, with a thread's record to read beside them.
    fn waits_beside_record(&mut self) -> (&mut waits::WaitCoordinator, Recorded<'_>) {
        (&mut self.waits, Recorded::new(&self.store, &self.journal, &self.turns))
    }

    /// What writes a thread's record.
    fn record(&mut self) -> Recorder<'_> {
        Recorder::new(&self.store, &mut self.journal, &mut self.turns)
    }

    /// Configures per-thread control group management (called by `crowbar-lever`
    /// at startup).
    pub fn set_cgroups(&mut self, cgroups: CgroupManager) {
        self.cgroups = cgroups;
    }

    /// Takes what Fulcrum sent on Lever's own connection, and notes whether
    /// that connection went or came back.
    fn drain_fulcrum_events(&mut self) {
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            mgr.drain_events();
        }
        self.sync_fulcrum_wayland_generation();
    }

    /// Whether Fulcrum says the desktop is locked.
    fn desktop_locked(&self) -> bool {
        self.fulcrum_wayland
            .as_ref()
            .and_then(FulcrumWaylandManager::is_desktop_locked)
            .unwrap_or(false)
    }

    /// What ends each time Fulcrum or a wait woke Lever: the idle clocks are
    /// set, and the effects leave with the change in what works and waits,
    /// and with the replies kept for other peers.
    fn settle(&mut self, mut effects: wire::Effects) -> wire::Effects {
        self.refresh_idle_timers();
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.drain_peer_replies());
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
            self.trees.on_fulcrum_reconnected();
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
    fn drain_peer_replies(&mut self) -> Vec<wire::PeerReply> {
        std::mem::take(&mut self.pending_peer_replies)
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

    /// The turns a harness began that were asked to stop, have said nothing
    /// since, and have nothing of theirs still on its way.
    fn harness_turns_stopped_and_quiet(&self) -> Vec<(String, u64)> {
        // Quiet HarnessStarted turns with no active work after Stop end as stopped without killing the harness.
        let mut stopped_quiet: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(tid, t)| {
                let TurnDispatch::HarnessStarted {
                    last_heard, open_acts, ..
                } = &t.dispatch
                else {
                    return false;
                };
                // Scope hold checks to `t.turn` so work on older turns (with their own stop timers) does not block.
                t.stop_asked
                    .is_some_and(|asked| asked.elapsed() >= self.stop_timeout && *last_heard <= asked)
                    && open_acts.is_empty()
                    && !self
                        .turns
                        .waiting_requests()
                        .any(|w| &w.thread_id == *tid && w.turn == t.turn)
                    && !self
                        .turns
                        .shares()
                        .waiting_shares()
                        .any(|w| &w.thread_id == *tid && w.turn == t.turn)
                    && !self.terminal_reads.has_work_for_turn(tid, t.turn)
                    && !self.captures.has_work_for_turn(tid, t.turn)
                    && !self.waits.has_work_for_turn(tid, t.turn)
                    && !self.pending_actions.has_work_for_turn(tid, t.turn)
                    && !self
                        .turns
                        .working_subagents()
                        .any(|s| &s.thread_id == *tid && s.turn == t.turn)
            })
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        stopped_quiet.sort();
        stopped_quiet
    }

    /// The turns that were asked to stop and have not within the time a
    /// harness has to.
    fn turns_overdue_to_stop(&self) -> Vec<(String, u64)> {
        let mut overdue: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(_, t)| t.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        overdue.sort();
        overdue
    }

    /// The turns a harness began that have been quiet for as long as Lever
    /// waits before it takes such a turn as done.
    fn harness_turns_gone_quiet(&self) -> Vec<(String, u64)> {
        let mut quiet: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(tid, active)| {
                self.harness_turn_quiet_in(tid, active)
                    .is_some_and(|left| left.is_zero())
            })
            .map(|(tid, active)| (tid.clone(), active.turn))
            .collect();
        quiet.sort();
        quiet
    }

    /// The threads with a subagent that was asked to stop and has not within
    /// the time a harness has to.
    fn threads_overdue_to_stop_a_subagent(&self) -> Vec<String> {
        let mut overdue_subagent_threads: Vec<String> = self
            .turns
            .working_subagents()
            .filter(|s| s.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|s| s.thread_id.clone())
            .collect();
        overdue_subagent_threads.sort();
        overdue_subagent_threads.dedup();
        overdue_subagent_threads
    }

    /// Whether a harness, or a title's run, has read what Lever has yet to
    /// apply.
    fn harness_events_pending(&self) -> bool {
        self.harnesses.values().any(|s| s.harness.has_pending_events()) || self.titles.has_pending_events()
    }

    /// The soonest of what the service keeps itself and waits on: an end the
    /// store has yet to take, a Stop or a change of mode a harness has yet to
    /// answer, a turn a harness began going quiet, the next discovery, a
    /// Share card, a terminal read, an in-turn wait, an act as root, the next
    /// try at Fulcrum, and a title's run.
    fn own_next_wait(&self) -> Option<Duration> {
        let retry = self.recorded().retry_wait();
        let stop = self
            .turns
            .working_turns()
            .filter_map(|(_, t)| t.stop_asked)
            .chain(self.turns.working_subagents().filter_map(|s| s.stop_asked))
            .map(|asked| self.stop_timeout.saturating_sub(asked.elapsed()))
            .chain(self.catalog.min_mode_wait(self.stop_timeout))
            .min();
        let quiet = self
            .turns
            .working_turns()
            .filter_map(|(tid, active)| self.harness_turn_quiet_in(tid, active))
            .min();
        let discovery = self.discovery.next_wait(Instant::now());
        let share_timeout = self.turns.shares().next_request_timeout(self.share_request_timeout);
        let terminal_timeout = self.terminal_reads.next_timeout();
        let wait_timeout = self.waits.next_timeout();
        let root_ask_timeout = self.root_asks.next_timeout();
        let fulcrum_reconnect = self.next_fulcrum_reconnect();
        let title_timeout = self.titles.next_timeout();
        [
            retry,
            stop,
            quiet,
            discovery,
            share_timeout,
            terminal_timeout,
            wait_timeout,
            root_ask_timeout,
            fulcrum_reconnect,
            title_timeout,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The change in what works and waits, when there is one since Lever
    /// last told its peers.
    fn activity_changed(&mut self) -> Option<wire::Broadcast> {
        self.turns.activity_changed()
    }

    /// Whether a Share card waits on the person.
    fn any_share_waits(&self) -> bool {
        self.turns.shares().any_share_waits()
    }

    /// Cancels the captures and the actions a peer that is gone still had
    /// on their way.
    fn cancel_peer_work(&mut self, peer_id: u64, why: &str) {
        self.captures.cancel_for_peer(peer_id, why);
        self.pending_actions.cancel_peer(peer_id);
    }

    /// Forgets what the service kept to answer a peer that is gone.
    fn forget_peer(&mut self, peer_id: u64) {
        self.catalog.on_peer_gone(peer_id);
        self.turns.on_peer_gone(peer_id);
        self.discovery.on_peer_gone(peer_id);
        self.instances.on_peer_gone(peer_id);
    }

    /// Stops the worker that takes captures off Lever's loop.
    fn stop_capture_worker(&mut self) {
        self.captures.shutdown();
    }

    /// Closes Lever's connection to Fulcrum, which takes back every
    /// allowance kept in memory and every thread's socket at once.
    fn close_fulcrum(&mut self) {
        // Drop Fulcrum Wayland connection early to immediately revoke memory-only allowances and thread sockets.
        if let Some(mut mgr) = self.fulcrum_wayland.take() {
            mgr.shutdown();
        }
    }

    /// Saves what the record has yet to take, marks what still works or
    /// waits as closed, and closes the store.
    fn close_record(mut self, log: &mut Log) -> Result<(), String> {
        // Flush pending endings before marking remaining working/waiting state closed so shutdown leaves SQLite consistent.
        self.record().save_endings();
        if let Err(err) = self.store.interrupt_all_working(unix_now()) {
            store_failed(log, &err);
        }
        if let Err(err) = self.store.withdraw_all_waiting() {
            store_failed(log, &err);
        }
        self.record().save_endings();
        self.store.close()
    }
}

/// Whether a message's sender counts as a thread's, not the person's: it is
/// in a thread's control group, or it is not the process that connected any
/// more (it is gone, or its ID is another's now), and so cannot be told from
/// a thread's. Such a sender lifts no hold (ADR 0058).
fn sender_is_a_thread(
    started_at_connect: Option<u64>,
    started_now: Option<u64>,
    in_thread: impl FnOnce() -> bool,
) -> bool {
    match (started_at_connect, started_now) {
        (Some(then), Some(now)) if then == now => in_thread(),
        _ => true,
    }
}

#[cfg(test)]
mod sender_tests {
    use super::sender_is_a_thread;

    #[test]
    fn only_the_process_that_connected_and_is_in_no_thread_counts_as_the_person() {
        assert!(!sender_is_a_thread(Some(7), Some(7), || false));
        assert!(sender_is_a_thread(Some(7), Some(7), || true));
        assert!(sender_is_a_thread(Some(7), None, || false));
        assert!(sender_is_a_thread(Some(7), Some(9), || false));
        assert!(sender_is_a_thread(None, Some(7), || false));
    }
}

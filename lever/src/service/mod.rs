//! Lever's core service controller: owns the SQLite thread store, per-thread
//! harness processes and control groups (ADR 0050), active turns across
//! concurrent threads, discovery, catalog caching, and Lever's wire messages.

mod action_worker;
mod captures;
mod catalog;
mod coords;
mod decode;
mod discovery;
mod events;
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
mod subagents;
mod terminal;
mod titles;
mod trees;
mod turns;
mod waits;
mod wire;

pub use discovery::DEFAULT_DISCOVERY_DEBOUNCE;
pub use shares::sweep_stale_captures_dir;
pub use socket::{Broadcast, Effects, PeerReply, RequestOutcome};
pub use wire::{THREAD_LIST_SUBSCRIPTION, unix_now};

use action_worker::{ActionInvocationRequest, PendingActions, refresh_actions_catalog};
use captures::CaptureCoordinator;
use catalog::CatalogState;
use decode::{McpCall, SendRequest, ThreadEnd};
use discovery::DiscoveryCoordinator;
use journal::WriteBehindJournal;
use mcp_tools::McpTools;
use record::{Recorded, Recorder};
use share_cards::ShareCards;
use shares::{CaptureEntry, ShareAnswer, short_app_label};
use titles::refused_for_thread;
use turns::{TurnDispatch, TurnTracker};
use wire::{ACTIVITY, error_outcome, refusal_about, store_failed};

use crate::actions::ActionCatalog;
use crate::cgroup::CgroupManager;
use crate::channel::PeerProcess;
use crate::discovery::SessionDiscoverer;
use crate::fulcrum;
use crate::harness::{Harness, HarnessConfig, HarnessDialect, HarnessEvent, HarnessFactory};
use crate::keyring::{Keyring, LockedKeyring};
use crate::log::{Event, Log};
use crate::mcp::McpServerSpec;
use crate::probe::InstanceProber;
use crate::settings::{self, LeverSettings, SettingsManager};
use crate::store::Store;
use crate::wayland::FulcrumWaylandManager;
use crowbar_protocol::lever::{
    ClientRequest, ErrorCode, HarnessInstanceConfig, HarnessKind, InstanceModelsConfig, Reply as WireReply, TurnState,
};
use serde_json::Value;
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
            "display" | "use_display" => Some(target.to_string()),
            "window" | "use_window" => {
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
            .chain(self.title_run_pids())
            .collect()
    }

    /// Stops any idle harness slots for `instance_id` and marks active ones
    /// `env_stale` so the next harness process reads updated settings/secrets
    /// without interrupting an active turn.
    fn mark_instance_slots_stale(&mut self, instance_id: &str, log: &mut Log) {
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
            .resolve_share_request_label(thread_id, "use_window", Some(op.window_id()))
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

    /// A Stop holds the waits of the thread it stops, or of every thread
    /// (ADR 0058).
    fn hold_waits_for_stop(&mut self, thread_id: Option<&str>, log: &mut Log) -> Vec<wire::Broadcast> {
        self.load_later_waits(log);
        self.later.hold_for_stop(&self.store, thread_id, log)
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

    /// Drains queued `crowbar_agent_context_v1` and `crowbar_thread_socket_v1`
    /// events on Lever's persistent Fulcrum Wayland connection and resolves
    /// any in-turn waits woken by desktop window events.
    fn fulcrum_wayland_readable(&mut self) -> wire::Effects {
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
        let effects = self.process_waits();
        if desktop_unlocked && self.instances.probed.values().any(|p| p.keyring_locked) {
            self.request_keyring_probe();
        }
        self.settle(effects)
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
    fn drain_peer_replies(&mut self) -> Vec<wire::PeerReply> {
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
            // Round sub-millisecond waits up so poll does not busy-spin.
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
    fn reap_harnesses(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects::default();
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
    fn wake(&mut self, log: &mut Log) -> wire::Effects {
        let mut effects = wire::Effects {
            broadcasts: std::mem::take(&mut self.pending_peer_broadcasts),
            replies: std::mem::take(&mut self.pending_peer_replies),
        };
        effects.extend(self.reap_harnesses(log));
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
                    effects.extend(self.harness_readable_for(&key, log));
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
        self.record().save_endings();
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
        for (thread_id, turn) in stopped_quiet {
            self.turns.take_working_turn(&thread_id);
            effects
                .broadcasts
                .extend(self.end_turn(&thread_id, turn, TurnState::Stopped, None, log));
            effects.broadcasts.push(wire::Broadcast {
                thread_id: thread_id.clone(),
                message: wire::turn_ended(wire::TurnEnd::Stopped, &thread_id, turn),
            });
        }
        let mut overdue: Vec<(String, u64)> = self
            .turns
            .working_turns()
            .filter(|(_, t)| t.stop_asked.is_some_and(|asked| asked.elapsed() >= self.stop_timeout))
            .map(|(tid, t)| (tid.clone(), t.turn))
            .collect();
        overdue.sort();
        for (thread_id, turn) in overdue {
            effects.extend(self.force_stop(&thread_id, turn, log));
        }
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
        for (thread_id, turn) in quiet {
            effects.broadcasts.extend(self.end_harness_turn(&thread_id, turn, log));
        }
        self.refresh_idle_timers();
        let mut overdue_subagent_threads: Vec<String> = self
            .turns
            .working_subagents()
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
        // Kill harnesses failing to answer a mode change within stop_timeout since the thread stays held and mode is unknown.
        let overdue_mode_threads = self.catalog.overdue_mode_threads(self.stop_timeout);
        for tid in overdue_mode_threads {
            let key = HarnessKey::Thread(tid);
            if self.harnesses.contains_key(&key) {
                effects.extend(self.kill_harness_slot(&key, "it did not answer a change of mode", log));
            }
        }
        self.reap_stale_and_idle_harnesses(log);
        effects.broadcasts.extend(self.drain_queues(log));
        // Run later-waits after ended turns and drain_queues so queued user messages take precedence.
        effects.broadcasts.extend(self.run_later_waits(log));
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.drain_peer_replies());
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
        if was_surface && self.surface_peers.is_empty() && self.turns.shares().any_share_waits() {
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

    fn harness_writable_for(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_writable(*id, log);
            return wire::Effects {
                broadcasts,
                replies: self.drain_peer_replies(),
            };
        }
        let ok = self.harnesses.get_mut(key).is_none_or(|s| s.harness.on_writable());
        if !ok {
            let mut effects = self.on_harness_exited_for(key, log);
            effects.broadcasts.extend(self.drain_queues(log));
            effects.broadcasts.extend(self.turns.activity_changed());
            effects.replies.extend(self.drain_peer_replies());
            return effects;
        }
        wire::Effects::default()
    }

    fn drain_harness_readable_only(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        let (events, probes, batch_gen, instance_id) = match self.harnesses.get_mut(key) {
            Some(slot) => {
                let events = slot.harness.on_readable();
                let probes = slot.harness.take_new_probe_sessions();
                (events, probes, slot.generation, slot.instance_id.clone())
            }
            None => return wire::Effects::default(),
        };
        // Persist probe sessions as ignored before handling events in case an event ends the harness.
        for probe in probes {
            self.ignore_session(&instance_id, &probe, "probe", log);
        }
        let mut effects = wire::Effects::default();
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
            // Stop processing remaining events from the batch if the slot was replaced or stopped.
            if self.harnesses.get(key).is_none_or(|s| s.generation != batch_gen) {
                break;
            }
        }
        self.in_harness_batch = false;
        effects
    }

    fn harness_readable_for(&mut self, key: &HarnessKey, log: &mut Log) -> wire::Effects {
        if let HarnessKey::Title(id) = key {
            let broadcasts = self.on_title_readable(*id, log);
            return wire::Effects {
                broadcasts,
                replies: self.drain_peer_replies(),
            };
        }
        // Mark file writes before draining harness events so a turn's own edits are not misattributed (#591).
        self.mark_own_turn_changes();
        let mut effects = self.drain_harness_readable_only(key, log);
        // Tear down exited harness groups even without stdout EOF (surviving child) before reaping/draining (#427).
        if self.harnesses.get_mut(key).is_some_and(|s| s.harness.has_exited()) {
            effects.extend(self.on_harness_exited_for(key, log));
        }
        // Flush held prompts after the batch in case a withdrawn request or ended subagent unblocked one.
        effects.broadcasts.extend(self.send_held_prompts(log));
        self.refresh_idle_timers();
        self.reap_stale_and_idle_harnesses(log);
        effects.broadcasts.extend(self.drain_queues(log));
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.drain_peer_replies());
        effects
    }

    /// Reads pending events from all running harnesses (convenience for
    /// in-process tests).
    fn harness_readable(&mut self, log: &mut Log) -> wire::Effects {
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        let mut effects = wire::Effects::default();
        for key in keys {
            effects.extend(self.harness_readable_for(&key, log));
        }
        for id in self.title_run_ids() {
            effects.broadcasts.extend(self.on_title_readable(id, log));
        }
        effects.replies.extend(self.drain_peer_replies());
        effects
    }

    pub fn shutdown(mut self, log: &mut Log) -> Result<(), String> {
        self.captures.shutdown();
        self.cleanup_all_captures();
        // Drop Fulcrum Wayland connection early to immediately revoke memory-only allowances and thread sockets.
        if let Some(mut mgr) = self.fulcrum_wayland.take() {
            mgr.shutdown();
        }
        let keys: Vec<HarnessKey> = self.harnesses.keys().cloned().collect();
        for key in keys {
            self.stop_harness_slot(&key, "on Lever stop", log);
        }
        self.stop_title_runs();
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

impl Service {
    fn answer_request(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        self.answer_request_from(peer_id, is_person, is_tool, None, value, log)
    }

    /// Handles a request from the process `pid`, when Lever knows which
    /// process sent it (`SO_PEERCRED`).
    fn answer_request_from(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        peer: Option<PeerProcess>,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        self.request_peer = peer;
        let mut outcome = self.handle_op(peer_id, is_person, is_tool, value, log);
        self.request_peer = None;
        outcome.broadcasts.extend(self.drain_queues(log));
        outcome.broadcasts.extend(self.send_held_prompts(log));
        self.refresh_idle_timers();
        outcome.broadcasts.extend(self.turns.activity_changed());
        outcome
    }

    fn handle_op(
        &mut self,
        peer_id: u64,
        is_person: bool,
        is_tool: bool,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        let Some(op) = value.as_object().and_then(|o| o.get("op")).and_then(Value::as_str) else {
            return error_outcome(
                ErrorCode::InvalidRequest,
                "Expected a JSON object with a string op field.",
            );
        };

        if is_tool {
            if !matches!(op, "mcp-list-tools" | "mcp-call") {
                return error_outcome(
                    ErrorCode::Unsupported,
                    "This request is not supported on the tool socket.",
                );
            }
        } else {
            if !is_person {
                let is_new_surface = self.surface_peers.insert(peer_id);
                self.maybe_reconnect_fulcrum(is_new_surface);
            }
            if !taken_from_a_client(op, is_person) {
                return error_outcome(ErrorCode::Unsupported, "This request is not supported.");
            }
            if matches!(op, "waits" | "end-wait") {
                self.load_later_waits(log);
            }
        }

        let request = decode::request(op, value);
        let writes_settings = match &request {
            Ok(request) => decode::writes_settings(request),
            Err(_) => decode::unread_frame_writes_settings(op),
        };
        if !is_tool
            && writes_settings
            && let Some(outcome) = self.refuse_if_settings_error()
        {
            return outcome;
        }
        let outcome = match request {
            Ok(request) => self.handle(peer_id, is_person, request, value, log),
            Err(outcome) => outcome,
        };
        match op {
            "archive" | "delete" => {
                let mut outcome = outcome;
                if let Some(thread) = value.get("thread").and_then(Value::as_str) {
                    outcome.reply = outcome.reply.map(|reply| refusal_about(reply, thread));
                }
                outcome
            }
            "rename" | "regenerate-title" | "mark-unread" | "seen" | "transcript" => refused_for_thread(outcome, value),
            _ => outcome,
        }
    }

    fn handle(
        &mut self,
        peer_id: u64,
        is_person: bool,
        request: ClientRequest,
        value: &Value,
        log: &mut Log,
    ) -> wire::RequestOutcome {
        match request {
            ClientRequest::Answer {
                thread,
                request,
                answer,
                responses,
            } => self.handle_answer(&thread, &request, &answer, responses, log),
            ClientRequest::AnswerShare {
                thread,
                request,
                answer,
            } => match self.handle_answer_share(peer_id, &thread, &request, &answer) {
                ShareAnswer::Given(outcome) => outcome,
                ShareAnswer::DrawWait(wait) => self.start_draw_wait(
                    wait.peer_id,
                    &thread,
                    wait.turn,
                    wait.subagent_id,
                    wait.op,
                    Some(wait.answer),
                ),
            },
            ClientRequest::SetMode { thread, mode } => self.handle_set_mode(peer_id, &thread, &mode, log),
            ClientRequest::SetDefaultMode { mode } => self.handle_set_default_mode(&mode, log),
            ClientRequest::Watch => {
                let (working, waiting) = self.turns.current_activity();
                wire::RequestOutcome {
                    reply: Some(WireReply::Activity { working, waiting }.into()),
                    subscribe: Some(ACTIVITY.to_string()),
                    broadcasts: Vec::new(),
                }
            }
            ClientRequest::Status => self.handle_status(is_person),
            ClientRequest::List { watch, archived } => self.handle_list(watch, archived),
            ClientRequest::Archive { thread, .. } => self.handle_lifecycle(
                peer_id,
                &thread,
                ThreadEnd::Archive {
                    archived: value.get("archived"),
                },
                log,
            ),
            ClientRequest::Delete { thread } => self.handle_lifecycle(peer_id, &thread, ThreadEnd::Delete, log),
            ClientRequest::Rename { thread, title } => self.handle_rename(&thread, &title, log),
            ClientRequest::RegenerateTitle { thread } => self.handle_regenerate_title(&thread, log),
            ClientRequest::MarkUnread { thread } => self.handle_set_unread(&thread, true),
            ClientRequest::Seen { thread } => self.handle_set_unread(&thread, false),
            ClientRequest::Transcript { thread } => self.handle_transcript(&thread),
            ClientRequest::SetTitleModel { titles } => self.handle_set_title_model(titles, log),
            ClientRequest::MakeProject {
                thread,
                name,
                place,
                path,
            } => self.handle_make_project(&thread, name.as_deref(), place.as_deref(), path.as_deref(), log),
            ClientRequest::ListDirs { path } => self.handle_list_dirs(path.as_deref()),
            ClientRequest::Send {
                thread,
                text,
                cwd,
                instance,
                mode,
                model,
                effort,
                shares,
            } => {
                let request = SendRequest {
                    thread,
                    text,
                    cwd,
                    instance,
                    mode,
                    model,
                    effort,
                    shares,
                };
                let outcome = self.send_message(peer_id, is_person, &request, false, log);
                // Only user-initiated sends lift a Stop wait hold; thread-originated sends do not (ADR 0058).
                if self.request_from_thread() {
                    outcome
                } else {
                    self.lift_holds_on_message(outcome, log)
                }
            }
            ClientRequest::Waits { thread, watch } => self.handle_waits(thread.as_deref(), watch, log),
            ClientRequest::EndWait { wait } => self.handle_end_wait(&wait, log),
            ClientRequest::Unqueue { thread, queued } => self.handle_unqueue(&thread, &queued, log),
            ClientRequest::Resume { thread } => self.handle_resume(peer_id, &thread, log),
            ClientRequest::Stop { thread, turn } => self.handle_stop(&thread, turn, log),
            ClientRequest::StopAll => self.handle_stop_all(log),
            ClientRequest::Models {
                instance,
                refresh,
                include_hidden,
            } => self.handle_models(peer_id, instance.as_deref(), refresh, include_hidden, log),
            ClientRequest::SetFreeModels { instance, enabled } => {
                self.handle_set_free_models(instance.as_deref(), enabled, log)
            }
            ClientRequest::SetModel { thread, model } => self.handle_set_model(peer_id, &thread, &model, log),
            ClientRequest::Commands { thread, instance } => {
                self.handle_commands(thread.as_deref(), instance.as_deref(), log)
            }
            ClientRequest::Efforts { instance, model } => {
                self.handle_efforts(peer_id, instance.as_deref(), &model, log)
            }
            ClientRequest::SetEffort { thread, effort } => self.handle_set_effort(&thread, effort.as_deref(), log),
            ClientRequest::Instances => self.handle_instances(peer_id, is_person),
            ClientRequest::CheckInstances { id } => self.handle_check_instances(peer_id, is_person, id.as_deref()),
            ClientRequest::AddInstance { instance, secrets } => self.handle_add_instance(instance, secrets, log),
            ClientRequest::UpdateInstance { instance } => self.handle_update_instance(instance, log),
            ClientRequest::RemoveInstance { id } => self.handle_remove_instance(&id, log),
            ClientRequest::ResetInstance { id } => self.handle_reset_instance(&id, log),
            ClientRequest::SetInstanceSecret {
                instance,
                name,
                value: secret,
            } => self.handle_set_instance_secret(&instance, &name, secret, log),
            ClientRequest::RemoveInstanceSecret { instance, name } => {
                self.handle_remove_instance_secret(&instance, &name, log)
            }
            ClientRequest::SetNewThread { new_thread } => self.handle_set_new_thread(new_thread, log),
            ClientRequest::SetLastPick { last_pick } => self.handle_set_last_pick(last_pick, log),
            ClientRequest::TerminalText {
                scope,
                text,
                truncated,
                total_bytes,
            } => self.handle_terminal_text(&scope, &text, truncated, total_bytes),
            ClientRequest::Notified { app } => self.handle_notified(&app, log),
            ClientRequest::McpListTools { auth } => self.handle_mcp_list_tools(&auth),
            ClientRequest::McpCall {
                auth,
                session,
                meta_session,
                tool,
                arguments,
            } => self.handle_mcp_call(
                peer_id,
                McpCall {
                    auth: &auth,
                    session: &session,
                    meta_session: meta_session.as_deref(),
                    tool: &tool,
                    arguments: &arguments,
                },
                log,
            ),
        }
    }
}

/// Whether Lever takes `op` from a client on the socket it came by: the
/// surface socket, or the person socket when `is_person`. The tool socket's
/// requests are taken from neither.
fn taken_from_a_client(op: &str, is_person: bool) -> bool {
    match op {
        "set-title-model"
        | "add-instance"
        | "update-instance"
        | "remove-instance"
        | "reset-instance"
        | "set-instance-secret"
        | "remove-instance-secret"
        | "set-new-thread"
        | "terminal-text" => is_person,
        "notified" => !is_person,
        "mcp-list-tools" | "mcp-call" => false,
        _ => true,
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

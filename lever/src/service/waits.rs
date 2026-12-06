//! In-turn event gathering and waiting for Lever (ADR 0052, #590).
//!
//! Lever's unified `wait` MCP tool lets a thread wait within its turn for:
//! - `window_opened`: a window visible in the thread's desktop context opens;
//! - `window_closed`: a window visible in the thread's desktop context closes;
//! - `window_drawn`: a shared window commits a visual change (also invoked by
//!   the backwards-compatible shorthand `wait(id, wait_ms?, capture?)`);
//! - `process_exited`: a non-harness process in the thread's own control group
//!   (ADR 0050; falling back to its POSIX process group when cgroups are
//!   unavailable) ends, returning its exit code or terminating signal.
//!
//! - `service_started` / `service_failed`: a service of Base starts or fails;
//! - `notification_arrived`: an app's notification comes, never its text;
//! - `file_changed`: a file in the thread's project folder changes
//!   (`machine_events`, #591).
//!
//! Window events carry only desktop-context metadata (`id`, `app_id`, `title`,
//! `workspace`), never window contents, and are delivered to a thread solely
//! from windows visible in that thread's desktop context. All event waits run
//! asynchronously on Lever's `poll(2)` loop and end immediately on Stop.

use super::Service;
use super::captures::AnswerShareCtx;
use super::machine_events::{MachineEvent, MachineEvents, format_machine_event_json};
use super::shares::{PendingInputOp, describe_input_done, format_input_refusal, mcp_result_json, normalize_window_id};
use super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, act_event_json, error_outcome_for_request, share_request_event_json,
    subagent_act_event_json, unix_now,
};
use crate::agent_ops::PendingDrawWait;
use crate::fulcrum::{self, DesktopWindow, FulcrumError, InputDonePayload};
use crate::mcp;
use crate::store::{ActPatch, SubagentActPatch};
use crate::sys::{self, PidFd, ProcEvent, ProcEvents, ProcessExitStatus, ReapedOrphan};
use crate::wayland::{ThreadContextWatcher, WindowEvent};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::time::{Duration, Instant};

/// Default timeout for in-turn event waits (`window_opened`, `window_closed`,
/// `process_exited`) when `timeout_ms` / `wait_ms` is omitted.
pub const DEFAULT_EVENT_WAIT_MS: u64 = 30_000;
/// Maximum allowed timeout for an in-turn event wait (3 minutes), bounded
/// comfortably inside OpenCode's 300 s MCP timeout and Lever's 210 s bridge
/// socket read timeout.
pub const MAX_EVENT_WAIT_MS: u64 = 180_000;
/// Maximum allowed timeout for `window_drawn` (matches Fulcrum's `MAX_WAIT_MS`).
pub const MAX_DRAW_WAIT_MS: u64 = 5_000;

/// Maximum recent events kept per kind / per thread before a wait consumes them.
const MAX_BUFFERED_EVENTS: usize = 64;
/// Maximum concurrent in-turn event waits a single thread may hold at once.
const MAX_ACTIVE_WAITS_PER_THREAD: usize = 8;
/// Maximum `pidfd`s attached to one unfiltered `process_exited` wait.
const MAX_PIDFDS_PER_WAIT: usize = 64;
/// Maximum byte length of string filter arguments (`app_id`, `title`, `command`).
const MAX_FILTER_BYTES: usize = 256;
/// Handshake timeout when opening a per-thread `crowbar_agent_context_v1`
/// watcher on a thread's Fulcrum Wayland socket.
const THREAD_CONTEXT_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
/// Tight timeout when creating/ensuring a thread or ephemeral alias Wayland
/// socket for a draw wait so a stalled compositor cannot delay Stop.
const DRAW_SOCKET_SETUP_TIMEOUT: Duration = Duration::from_millis(150);
/// Brief synchronous poll for `PendingDrawWait` before parking on Lever's main
/// poll loop so instant refusals or fast mock replies complete without an extra
/// poll cycle while real multi-frame waits or stalled handshakes never block Stop.
const DRAW_WAIT_BRIEF_POLL: Duration = Duration::from_millis(15);
/// Interval for discovering newly spawned processes while an unfiltered
/// `process_exited` wait is parked.
const PROCESS_RESCAN_INTERVAL: Duration = Duration::from_millis(50);

/// Parsed form of a `wait` MCP tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ParsedWait {
    /// Shared-window draw wait (legacy `wait(id, wait_ms?, capture?)` or
    /// explicit `on: "window_drawn"`), routed through Fulcrum's share-gated
    /// `crowbar_agent_ops_v1.wait`.
    WindowDrawn(PendingInputOp),
    /// General in-turn event wait handled asynchronously by [`WaitCoordinator`].
    Event(EventWaitSpec),
}

/// Validated event wait specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EventWaitSpec {
    pub(super) matcher: EventMatcher,
    pub(super) timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum EventMatcher {
    WindowOpened {
        id: Option<String>,
        app_id: Option<String>,
        title: Option<String>,
    },
    WindowClosed {
        id: Option<String>,
        app_id: Option<String>,
        title: Option<String>,
    },
    ProcessExited {
        pid: Option<u32>,
        command: Option<String>,
    },
    ServiceStarted {
        service: Option<String>,
    },
    ServiceFailed {
        service: Option<String>,
    },
    NotificationArrived {
        app: Option<String>,
    },
    /// `path` is under the thread's project folder, relative to it, once
    /// Lever has resolved it; `None` is the whole folder.
    FileChanged {
        path: Option<String>,
    },
}

impl EventMatcher {
    pub(super) fn kind_name(&self) -> &'static str {
        match self {
            Self::WindowOpened { .. } => "window_opened",
            Self::WindowClosed { .. } => "window_closed",
            Self::ProcessExited { .. } => "process_exited",
            Self::ServiceStarted { .. } => "service_started",
            Self::ServiceFailed { .. } => "service_failed",
            Self::NotificationArrived { .. } => "notification_arrived",
            Self::FileChanged { .. } => "file_changed",
        }
    }

    pub(super) fn is_window(&self) -> bool {
        matches!(self, Self::WindowOpened { .. } | Self::WindowClosed { .. })
    }

    /// An event from Base or the thread's project (`machine_events`).
    pub(super) fn is_machine(&self) -> bool {
        matches!(
            self,
            Self::ServiceStarted { .. }
                | Self::ServiceFailed { .. }
                | Self::NotificationArrived { .. }
                | Self::FileChanged { .. }
        )
    }

    pub(super) fn is_service(&self) -> bool {
        matches!(self, Self::ServiceStarted { .. } | Self::ServiceFailed { .. })
    }

    pub(super) fn matches_machine_event(&self, ev: &MachineEvent) -> bool {
        use crate::service_report::Change;
        match (self, ev) {
            (
                Self::ServiceStarted { service },
                MachineEvent::Service {
                    name,
                    change: Change::Started,
                },
            )
            | (
                Self::ServiceFailed { service },
                MachineEvent::Service {
                    name,
                    change: Change::Failed,
                },
            ) => service.as_deref().is_none_or(|want| want == name),
            (Self::NotificationArrived { app: want }, MachineEvent::Notification { app, .. }) => {
                want.as_deref().is_none_or(|want| want.eq_ignore_ascii_case(app))
            }
            (Self::FileChanged { path: want }, MachineEvent::File { path, .. }) => {
                super::machine_events::file_wanted(want.as_deref(), path)
            }
            _ => false,
        }
    }

    fn is_unfiltered_process(&self) -> bool {
        matches!(self, Self::ProcessExited { pid: None, .. })
    }

    pub(super) fn matches_window_event(&self, ev: &WindowEvent) -> bool {
        match (self, ev) {
            (Self::WindowOpened { id, app_id, title }, WindowEvent::Opened(win))
            | (Self::WindowClosed { id, app_id, title }, WindowEvent::Closed(win)) => {
                window_matches(win, id.as_deref(), app_id.as_deref(), title.as_deref())
            }
            _ => false,
        }
    }

    fn matches_process_event(&self, ev: &SequencedProcessEvent) -> bool {
        match self {
            Self::ProcessExited { pid, command } => {
                if let Some(want_pid) = pid
                    && ev.pid != *want_pid
                {
                    return false;
                }
                if let Some(want_cmd) = command
                    && ev.command.as_deref() != Some(want_cmd.as_str())
                {
                    return false;
                }
                true
            }
            _ => false,
        }
    }

    /// The act's title while the wait is in progress.
    fn act_title_in_progress(&self) -> String {
        self.act_title().replacen("Waited", "Waiting", 1)
    }

    fn act_title(&self) -> String {
        match self {
            Self::WindowOpened { id, app_id, title } => {
                format_window_wait_title("Waited for window to open", id, app_id, title)
            }
            Self::WindowClosed { id, app_id, title } => {
                format_window_wait_title("Waited for window to close", id, app_id, title)
            }
            Self::ProcessExited {
                pid: Some(pid),
                command: _,
            } => format!("Waited for process {pid} to end"),
            Self::ProcessExited {
                pid: None,
                command: Some(cmd),
            } => format!("Waited for process {cmd} to end"),
            Self::ProcessExited {
                pid: None,
                command: None,
            } => "Waited for process to end".to_string(),
            Self::ServiceStarted { service: Some(s) } => format!("Waited for service {s} to start"),
            Self::ServiceStarted { service: None } => "Waited for a service to start".to_string(),
            Self::ServiceFailed { service: Some(s) } => format!("Waited for service {s} to fail"),
            Self::ServiceFailed { service: None } => "Waited for a service to fail".to_string(),
            Self::NotificationArrived { app: Some(app) } => format!("Waited for a notification from {app}"),
            Self::NotificationArrived { app: None } => "Waited for a notification".to_string(),
            Self::FileChanged { path: Some(path) } => format!("Waited for {path} to change"),
            Self::FileChanged { path: None } => "Waited for a file in the project to change".to_string(),
        }
    }
}

fn format_window_wait_title(
    prefix: &str,
    id: &Option<String>,
    app_id: &Option<String>,
    title: &Option<String>,
) -> String {
    let mut parts = Vec::new();
    if let Some(id) = id {
        parts.push(id.clone());
    }
    if let Some(app) = app_id {
        parts.push(app.clone());
    }
    if let Some(t) = title {
        parts.push(format!("\"{t}\""));
    }
    if parts.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix} ({})", parts.join(", "))
    }
}

fn window_matches(win: &DesktopWindow, id: Option<&str>, app_id: Option<&str>, title: Option<&str>) -> bool {
    if let Some(want_id) = id
        && normalize_window_id(&win.id) != normalize_window_id(want_id)
    {
        return false;
    }
    if let Some(want_app) = app_id
        && !win.app_id.eq_ignore_ascii_case(want_app)
    {
        return false;
    }
    if let Some(want_title) = title
        && !win.title.to_lowercase().contains(&want_title.to_lowercase())
    {
        return false;
    }
    true
}

/// What `wait` waits on.
const WAIT_KINDS: &[&str] = &[
    "'window_opened'",
    "'window_closed'",
    "'window_drawn'",
    "'process_exited'",
    "'service_started'",
    "'service_failed'",
    "'notification_arrived'",
    "'file_changed'",
];

/// Parses and validates arguments for the unified `wait` MCP tool.
pub(super) fn parse_wait_args(arguments: &Value) -> Result<ParsedWait, String> {
    let map = arguments
        .as_object()
        .ok_or_else(|| "wait arguments must be a JSON object.".to_string())?;

    const ALLOWED_KEYS: &[&str] = &[
        "on",
        "id",
        "app_id",
        "title",
        "pid",
        "command",
        "service",
        "app",
        "path",
        "timeout_ms",
        "wait_ms",
        "capture",
    ];
    if let Some(extra) = map.keys().find(|k| !ALLOWED_KEYS.contains(&k.as_str())) {
        return Err(format!("wait does not accept the '{extra}' argument."));
    }

    let on = match map.get("on") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => match s.as_str() {
            "window_opened"
            | "window_closed"
            | "window_drawn"
            | "process_exited"
            | "service_started"
            | "service_failed"
            | "notification_arrived"
            | "file_changed" => Some(s.as_str()),
            _ => {
                return Err(format!("wait 'on' must be one of {}.", WAIT_KINDS.join(", ")));
            }
        },
        Some(_) => return Err("wait 'on' must be a string.".to_string()),
    };

    let has_timeout = map.get("timeout_ms").is_some_and(|v| !v.is_null());
    let has_wait_ms = map.get("wait_ms").is_some_and(|v| !v.is_null());
    if has_timeout && has_wait_ms {
        return Err("wait accepts either 'timeout_ms' or 'wait_ms', not both.".to_string());
    }

    let parse_opt_timeout = |max_ms: u64| -> Result<Option<u64>, String> {
        let (key, raw) = if has_timeout {
            ("timeout_ms", map.get("timeout_ms"))
        } else if has_wait_ms {
            ("wait_ms", map.get("wait_ms"))
        } else {
            return Ok(None);
        };
        let Some(val) = raw.filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let ms = val
            .as_u64()
            .filter(|&ms| ms <= max_ms)
            .ok_or_else(|| format!("wait '{key}' must be an integer between 0 and {max_ms}."))?;
        Ok(Some(ms))
    };

    let parse_opt_filter = |key: &str| -> Result<Option<String>, String> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return Err(format!("wait '{key}' must be a non-empty string."));
                }
                if trimmed.len() > MAX_FILTER_BYTES {
                    return Err(format!("wait '{key}' exceeds {MAX_FILTER_BYTES} bytes."));
                }
                Ok(Some(trimmed.to_string()))
            }
            Some(_) => Err(format!("wait '{key}' must be a string.")),
        }
    };

    let parse_opt_window_id = || -> Result<Option<String>, String> {
        match map.get("id") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    return Err("wait 'id' must be a non-empty string.".to_string());
                }
                if trimmed.len() > 64 {
                    return Err("wait 'id' exceeds 64 bytes.".to_string());
                }
                if !super::turns::is_valid_window_id(trimmed) {
                    return Err(format!(
                        "{trimmed:?} is not a window ID (window IDs look like \"0x5\" from desktop_context). Input tools only target open app windows, not displays or bare desktop space; call desktop_context to find a window ID first."
                    ));
                }
                Ok(Some(trimmed.to_string()))
            }
            Some(_) => Err("wait 'id' must be a string.".to_string()),
        }
    };

    let has_field = |k: &str| map.get(k).is_some_and(|v| !v.is_null());
    // The arguments each kind takes, besides 'on' and the timeout.
    let takes: &[&str] = match on {
        Some("window_opened" | "window_closed") => &["id", "app_id", "title"],
        Some("process_exited") => &["pid", "command"],
        Some("service_started" | "service_failed") => &["service"],
        Some("notification_arrived") => &["app"],
        Some("file_changed") => &["path"],
        _ => &["id", "capture"],
    };
    for key in ["service", "app", "path"] {
        if has_field(key) && !takes.contains(&key) {
            return Err(format!(
                "wait for '{}' does not accept the '{key}' argument.",
                on.unwrap_or("window_drawn")
            ));
        }
    }

    // Effective mode: explicit `on`, or legacy shorthand `wait(id, wait_ms?, capture?)`
    // when `on` is omitted and `id` is provided.
    let mode = match on {
        Some(kind) => kind,
        None if has_field("id") => "window_drawn",
        None => {
            return Err(format!(
                "wait requires 'on' ({}), or 'id' as a shorthand for 'window_drawn'.",
                WAIT_KINDS.join(", ")
            ));
        }
    };

    match mode {
        "window_drawn" => {
            for disallowed in ["app_id", "title", "pid", "command"] {
                if has_field(disallowed) {
                    return Err(format!(
                        "wait for 'window_drawn' does not accept the '{disallowed}' argument."
                    ));
                }
            }
            let id = parse_opt_window_id()?.ok_or_else(|| {
                "wait requires a non-empty string 'id' argument when waiting for 'window_drawn'.".to_string()
            })?;
            let wait_ms = parse_opt_timeout(MAX_DRAW_WAIT_MS)?;
            let capture = match map.get("capture") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err("wait 'capture' must be a boolean.".to_string()),
            };
            Ok(ParsedWait::WindowDrawn(PendingInputOp::Wait { id, wait_ms, capture }))
        }
        "window_opened" | "window_closed" => {
            for disallowed in ["pid", "command", "capture"] {
                if has_field(disallowed) {
                    if disallowed == "capture" {
                        return Err("wait 'capture' is only supported when waiting for 'window_drawn'.".to_string());
                    }
                    return Err(format!(
                        "wait for '{mode}' does not accept the '{disallowed}' argument."
                    ));
                }
            }
            let id = parse_opt_window_id()?;
            let app_id = parse_opt_filter("app_id")?;
            let title = parse_opt_filter("title")?;
            let timeout_ms = parse_opt_timeout(MAX_EVENT_WAIT_MS)?.unwrap_or(DEFAULT_EVENT_WAIT_MS);
            let matcher = if mode == "window_opened" {
                EventMatcher::WindowOpened { id, app_id, title }
            } else {
                EventMatcher::WindowClosed { id, app_id, title }
            };
            Ok(ParsedWait::Event(EventWaitSpec {
                matcher,
                timeout: Duration::from_millis(timeout_ms),
            }))
        }
        "process_exited" => {
            for disallowed in ["id", "app_id", "title", "capture"] {
                if has_field(disallowed) {
                    if disallowed == "capture" {
                        return Err("wait 'capture' is only supported when waiting for 'window_drawn'.".to_string());
                    }
                    return Err(format!(
                        "wait for 'process_exited' does not accept the '{disallowed}' argument."
                    ));
                }
            }
            let pid = match map.get("pid") {
                None | Some(Value::Null) => None,
                Some(val) => {
                    let raw = val
                        .as_u64()
                        .filter(|&p| p >= 1 && p <= u64::from(u32::MAX))
                        .ok_or_else(|| "wait 'pid' must be a positive integer.".to_string())?;
                    Some(raw as u32)
                }
            };
            let command = parse_opt_filter("command")?;
            let timeout_ms = parse_opt_timeout(MAX_EVENT_WAIT_MS)?.unwrap_or(DEFAULT_EVENT_WAIT_MS);
            Ok(ParsedWait::Event(EventWaitSpec {
                matcher: EventMatcher::ProcessExited { pid, command },
                timeout: Duration::from_millis(timeout_ms),
            }))
        }
        "service_started" | "service_failed" | "notification_arrived" | "file_changed" => {
            for disallowed in ["id", "app_id", "title", "pid", "command", "capture"] {
                if has_field(disallowed) {
                    if disallowed == "capture" {
                        return Err("wait 'capture' is only supported when waiting for 'window_drawn'.".to_string());
                    }
                    return Err(format!(
                        "wait for '{mode}' does not accept the '{disallowed}' argument."
                    ));
                }
            }
            let matcher = match mode {
                "service_started" | "service_failed" => {
                    let service = parse_opt_filter("service")?;
                    if let Some(name) = &service
                        && !crate::service_report::valid_name(name)
                    {
                        return Err(format!("{name:?} is not the name of a service."));
                    }
                    if mode == "service_started" {
                        EventMatcher::ServiceStarted { service }
                    } else {
                        EventMatcher::ServiceFailed { service }
                    }
                }
                "notification_arrived" => EventMatcher::NotificationArrived {
                    app: parse_opt_filter("app")?,
                },
                // Resolved against the thread's project folder when the wait starts.
                _ => EventMatcher::FileChanged {
                    path: parse_opt_filter("path")?,
                },
            };
            let timeout_ms = parse_opt_timeout(MAX_EVENT_WAIT_MS)?.unwrap_or(DEFAULT_EVENT_WAIT_MS);
            Ok(ParsedWait::Event(EventWaitSpec {
                matcher,
                timeout: Duration::from_millis(timeout_ms),
            }))
        }
        _ => unreachable!(),
    }
}

#[derive(Debug, Clone)]
struct SequencedWindowEvent {
    seq: u64,
    event: WindowEvent,
}

#[derive(Debug, Clone)]
pub(super) struct SequencedProcessEvent {
    pub(super) seq: u64,
    pub(super) pid: u32,
    pub(super) start_time: Option<u64>,
    pub(super) command: Option<String>,
    pub(super) status: ProcessExitStatus,
}

struct WatchedPid {
    pidfd: PidFd,
    start_time: Option<u64>,
    command: Option<String>,
}

/// A process Lever follows through the kernel's process events because it is
/// a thread's: a fork by it is the thread's too.
struct FollowedProcess {
    start_time: Option<u64>,
    command: Option<String>,
    /// The thread's harness. Its children are the thread's, and its own end
    /// is not an event.
    harness: bool,
    /// The process is over. It is followed until the kernel's events are
    /// next read to their end, since a fork of its own may still wait there.
    over: bool,
}

/// One in-flight asynchronous event `wait` MCP tool call parked on Lever's poll loop.
struct ActiveWait {
    peer_id: u64,
    thread_id: String,
    turn: u64,
    subagent_id: Option<String>,
    matcher: EventMatcher,
    started_at: Instant,
    deadline: Duration,
    /// True for a window wait when this thread's scoped context watcher was not
    /// established before the turn started, so early-turn window events before
    /// the late bind could have been absorbed into its initial snapshot.
    baseline_incomplete: bool,
    /// Watched `pidfd`s for `process_exited` waits.
    watched_pids: Vec<WatchedPid>,
    /// Last time Lever scanned the thread's control group / process group for
    /// newly spawned processes (only used for unfiltered `process_exited` waits).
    last_process_scan: Instant,
    /// The act that shows this wait in the thread's record while it is in
    /// progress. The same act takes the wait's outcome when it ends.
    act_call_id: String,
    /// For a wait on a file, the scope of the project files it holds.
    file_owner: Option<String>,
    /// Events up to this one came before the wait: for a wait on a file,
    /// which hears only what changes once it waits.
    after_seq: Option<u64>,
}

impl ActiveWait {
    fn remaining(&self) -> Duration {
        self.deadline.saturating_sub(self.started_at.elapsed())
    }

    fn is_overdue(&self) -> bool {
        self.started_at.elapsed() >= self.deadline
    }
}

/// One in-flight asynchronous `window_drawn` (`crowbar_agent_ops_v1.wait`) call
/// parked on Lever's poll loop so Stop cancels it immediately without waiting
/// for Fulcrum's draw timer.
struct ActiveDrawWait {
    peer_id: u64,
    thread_id: String,
    turn: u64,
    subagent_id: Option<String>,
    op: PendingInputOp,
    effective_wait_ms: u64,
    pending: PendingDrawWait,
    /// `(reconnect_generation, object_id)` of the ephemeral alias socket on
    /// `fulcrum_wayland`, so cleanup never destroys a reused ID after reconnect.
    ephemeral_socket: Option<(u64, u32)>,
    /// Pending share alias to retry on if the primary thread socket returns `NotShared`.
    alias_fallback: Option<String>,
    /// Present when this draw wait was resumed from an inline Share card approval.
    answer_share: Option<AnswerShareCtx>,
}

/// Manages bounded machine-event buffers, per-thread `crowbar_agent_context_v1`
/// watchers, and active in-turn `wait` tool calls (both event waits and
/// cancellable `window_drawn` waits).
#[derive(Default)]
pub(super) struct WaitCoordinator {
    next_seq: u64,
    /// Per-thread `crowbar_agent_context_v1` watchers connected to each thread's
    /// dedicated Fulcrum Wayland socket.
    thread_watchers: HashMap<String, ThreadContextWatcher>,
    /// Window events seen on each thread's own `ThreadContextWatcher`.
    thread_window_events: HashMap<String, VecDeque<SequencedWindowEvent>>,
    /// Process exit events attributed to each thread (from subreaper `waitpid`
    /// and `pidfd` completion).
    process_events: HashMap<String, VecDeque<SequencedProcessEvent>>,
    /// Sequence watermark established right before each thread's current turn
    /// is dispatched; unfiltered and window waits only match events with
    /// `seq > turn_start_seq[thread_id]`.
    turn_start_seq: HashMap<String, u64>,
    /// Threads whose scoped `crowbar_agent_context_v1` watcher was established
    /// before their current turn was dispatched (complete turn window baseline).
    turn_window_primed: HashSet<String>,
    /// Exact window event sequence numbers already delivered to a wait for each
    /// thread, so resolving one parked wait never discards earlier unmatched
    /// events for another concurrent wait.
    consumed_window_seqs: HashMap<String, HashSet<u64>>,
    /// Exact process event sequence numbers already delivered to a wait for
    /// each thread.
    consumed_process_seqs: HashMap<String, HashSet<u64>>,
    /// Process instances `(pid, start_time)` already delivered for each thread,
    /// kept independently of the 64-event ring buffer so an unreaped zombie can
    /// never be delivered a second time after newer exits evict its buffer slot.
    delivered_process_instances: HashMap<String, HashSet<(u32, u64)>>,
    /// The kernel's process events, open while a `process_exited` wait with
    /// no `pid` is parked. Looking at a thread's processes every
    /// `PROCESS_RESCAN_INTERVAL` misses one that starts, ends and is waited
    /// for by its own parent in between; the kernel reports each.
    proc_events: Option<ProcEvents>,
    /// The processes followed for each thread with such a wait, by process ID.
    followed: HashMap<String, HashMap<u32, FollowedProcess>>,
    /// Threads whose `followed` may hold a process that ended unseen, because
    /// the kernel dropped events. The next look at the thread puts it right.
    followed_stale: HashSet<String>,
    /// Active in-turn event waits parked awaiting an event, timeout, or Stop.
    active: Vec<ActiveWait>,
    /// Active in-turn `window_drawn` waits parked awaiting Fulcrum or Stop.
    active_draws: Vec<ActiveDrawWait>,
    /// Events from Base and the threads' projects (#591).
    pub(super) machine: MachineEvents,
}

impl WaitCoordinator {
    /// The sequence number the next event gets, less one: an event that comes
    /// after now has a higher one.
    pub(super) fn current_seq(&self) -> u64 {
        self.next_seq
    }

    /// The window events seen for `thread_id` after `seq`, oldest first, with
    /// their sequence numbers. In-turn waits taking them takes nothing here.
    pub(super) fn window_events_after(&self, thread_id: &str, seq: u64) -> Vec<(u64, WindowEvent)> {
        self.thread_window_events
            .get(thread_id)
            .map(|buf| {
                buf.iter()
                    .filter(|ev| ev.seq > seq)
                    .map(|ev| (ev.seq, ev.event.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The exit Lever saw of `pid`, when it was the process that started at
    /// `start_time`.
    pub(super) fn seen_exit(
        &self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
    ) -> Option<SequencedProcessEvent> {
        self.process_events
            .get(thread_id)?
            .iter()
            .rev()
            .find(|ev| {
                ev.pid == pid
                    && match (ev.start_time, start_time) {
                        (Some(a), Some(b)) => a == b,
                        _ => true,
                    }
            })
            .cloned()
    }

    /// Whether an in-turn wait on a service is parked.
    pub(super) fn has_service_wait(&self) -> bool {
        self.active.iter().any(|w| w.matcher.is_service())
    }

    /// The threads with an in-turn wait on a file.
    pub(super) fn file_threads(&self) -> HashSet<String> {
        self.active
            .iter()
            .filter(|w| matches!(w.matcher, EventMatcher::FileChanged { .. }))
            .map(|w| w.thread_id.clone())
            .collect()
    }

    /// The scopes of the project files the in-turn waits hold.
    pub(super) fn file_owners(&self) -> HashSet<String> {
        self.active.iter().filter_map(|w| w.file_owner.clone()).collect()
    }

    /// The first event from Base or the thread's project an in-turn wait
    /// matches, after its turn began, and not taken by another wait.
    fn find_buffered_machine_match(
        &mut self,
        thread_id: &str,
        matcher: &EventMatcher,
        after_seq: Option<u64>,
    ) -> Option<MachineEvent> {
        let turn_start = self.turn_start_seq.get(thread_id).copied().unwrap_or(0);
        let min_seq = after_seq.map_or(turn_start, |after| after.max(turn_start));
        let consumed = self.machine.consumed.get(thread_id);
        let found = self
            .machine
            .events_after(thread_id, min_seq)
            .into_iter()
            .find(|ev| !consumed.is_some_and(|s| s.contains(&ev.seq)) && matcher.matches_machine_event(&ev.event))
            .cloned()?;
        let taken = self.machine.consumed.entry(thread_id.to_string()).or_default();
        taken.insert(found.seq);
        // What has left the buffers needs no mark.
        if taken.len() > MAX_BUFFERED_EVENTS * 4 {
            let live: HashSet<u64> = self.machine.events_after(thread_id, 0).iter().map(|e| e.seq).collect();
            if let Some(taken) = self.machine.consumed.get_mut(thread_id) {
                taken.retain(|seq| live.contains(seq));
            }
        }
        Some(found.event)
    }

    pub(super) fn has_thread_watcher(&self, thread_id: &str) -> bool {
        self.thread_watchers.contains_key(thread_id)
    }

    pub(super) fn alloc_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    pub(super) fn has_work_for_thread(&self, thread_id: &str) -> bool {
        self.active.iter().any(|w| w.thread_id == thread_id)
            || self.active_draws.iter().any(|w| w.thread_id == thread_id)
    }

    pub(super) fn has_work_for_turn(&self, thread_id: &str, turn: u64) -> bool {
        self.active.iter().any(|w| w.thread_id == thread_id && w.turn == turn)
            || self
                .active_draws
                .iter()
                .any(|w| w.thread_id == thread_id && w.turn == turn)
    }

    pub(super) fn active_thread_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .active
            .iter()
            .map(|w| w.thread_id.clone())
            .chain(self.active_draws.iter().map(|w| w.thread_id.clone()))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Returns all pollable descriptors held by active waits, active draw waits,
    /// and per-thread `crowbar_agent_context_v1` watchers.
    pub(super) fn poll_fds(&self) -> Vec<RawFd> {
        let mut fds = Vec::new();
        for watcher in self.thread_watchers.values() {
            fds.push(watcher.raw_fd());
        }
        for wait in &self.active {
            for wp in &wait.watched_pids {
                fds.push(wp.pidfd.raw_fd());
            }
        }
        if let Some(events) = &self.proc_events {
            fds.push(events.raw_fd());
        }
        fds.extend(self.machine.poll_fds());
        for draw in &self.active_draws {
            if let Some(fd) = draw.pending.raw_fd() {
                fds.push(fd);
            }
        }
        fds
    }

    /// Earliest wakeup needed by any active wait deadline, draw-wait deadline,
    /// or process rescan.
    pub(super) fn next_timeout(&self) -> Option<Duration> {
        let mut earliest: Option<Duration> = None;
        for wait in &self.active {
            let rem = wait.remaining();
            earliest = Some(match earliest {
                Some(cur) => cur.min(rem),
                None => rem,
            });
            if wait.matcher.is_unfiltered_process() {
                let rescan = PROCESS_RESCAN_INTERVAL.saturating_sub(wait.last_process_scan.elapsed());
                earliest = Some(match earliest {
                    Some(cur) => cur.min(rescan),
                    None => rescan,
                });
            }
        }
        for draw in &self.active_draws {
            let rem = draw.pending.remaining();
            earliest = Some(match earliest {
                Some(cur) => cur.min(rem),
                None => rem,
            });
        }
        earliest
    }

    /// Advances `thread_id`'s turn baseline when a new turn is about to be
    /// dispatched so earlier turns' events never falsely match unfiltered or
    /// window waits in the new turn.
    pub(super) fn on_turn_started(&mut self, thread_id: &str, window_primed: bool) {
        let seq = self.next_seq;
        self.turn_start_seq.insert(thread_id.to_string(), seq);
        self.consumed_window_seqs.remove(thread_id);
        if window_primed {
            self.turn_window_primed.insert(thread_id.to_string());
        } else {
            self.turn_window_primed.remove(thread_id);
        }
    }

    fn is_window_baseline_primed(&self, thread_id: &str) -> bool {
        self.turn_window_primed.contains(thread_id)
    }

    fn on_thread_watcher_lost(&mut self, thread_id: &str) {
        self.thread_watchers.remove(thread_id);
        self.turn_window_primed.remove(thread_id);
    }

    /// Resolves an explicit-PID `ESRCH` race after `harvest_reaped_orphans` and
    /// buffered lookup already ran: requires a captured `start_time` so an
    /// already-delivered zombie reaped before `pidfd_open` cannot bypass
    /// `(pid, start_time)` deduplication.
    fn record_esrch_exit(
        &mut self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
        matcher: &EventMatcher,
    ) -> Result<Option<SequencedProcessEvent>, String> {
        let Some(st) = start_time else {
            return Err(format!("Process {pid} ended before Lever could verify its identity."));
        };
        self.record_process_exit(
            thread_id,
            pid,
            Some(st),
            command,
            ProcessExitStatus {
                exit_code: None,
                signal: None,
            },
        );
        Ok(self.find_buffered_process_match(thread_id, matcher))
    }

    /// Notes `pids` as `thread_id`'s processes, and `harness_pid` as the
    /// harness whose children are the thread's, for the kernel's process
    /// events to be read against.
    fn follow_processes(&mut self, thread_id: &str, harness_pid: Option<u32>, pids: &[u32]) {
        let followed = self.followed.entry(thread_id.to_string()).or_default();
        if self.followed_stale.remove(thread_id) {
            followed.retain(|pid, process| process.harness || pids.contains(pid));
        }
        for &pid in pids {
            followed.entry(pid).or_insert_with(|| FollowedProcess {
                start_time: sys::start_time(pid),
                command: sys::process_command(pid),
                harness: false,
                over: false,
            });
        }
        if let Some(pid) = harness_pid {
            followed.insert(
                pid,
                FollowedProcess {
                    start_time: None,
                    command: None,
                    harness: true,
                    over: false,
                },
            );
        }
    }

    /// Reads the kernel's process events that wait and records each exit of a
    /// followed process.
    fn read_proc_events(&mut self) {
        let Some(events) = self.proc_events.as_ref() else {
            return;
        };
        let batch = events.read();
        for event in batch.events {
            self.apply_proc_event(event);
        }
        if batch.lost {
            self.followed_stale.extend(self.followed.keys().cloned());
        }
        self.stop_following_processes_that_are_over();
    }

    /// Notes that `pid` is over: a pidfd said so, or the kernel's exit event.
    fn process_is_over(&mut self, thread_id: &str, pid: u32) {
        if let Some(process) = self.followed.get_mut(thread_id).and_then(|p| p.get_mut(&pid)) {
            process.over = true;
        }
    }

    /// Run once the kernel's events are read dry: every fork by a process
    /// that was over has been applied by now.
    fn stop_following_processes_that_are_over(&mut self) {
        for processes in self.followed.values_mut() {
            processes.retain(|_, process| !process.over);
        }
    }

    fn apply_proc_event(&mut self, event: ProcEvent) {
        let thread_of = |followed: &HashMap<String, HashMap<u32, FollowedProcess>>, pid: u32| {
            followed
                .iter()
                .find(|(_, processes)| processes.contains_key(&pid))
                .map(|(thread_id, _)| thread_id.clone())
        };
        match event {
            ProcEvent::Fork { parent, child } => {
                // A process ID given out again is no longer the process that
                // was followed, whichever thread that was for.
                for processes in self.followed.values_mut() {
                    processes.remove(&child);
                }
                let Some(thread_id) = thread_of(&self.followed, parent) else {
                    return;
                };
                // Until it runs another program, the child's command is its parent's.
                self.followed.entry(thread_id).or_default().insert(
                    child,
                    FollowedProcess {
                        start_time: sys::start_time(child),
                        command: sys::process_command(child),
                        harness: false,
                        over: false,
                    },
                );
            }
            ProcEvent::Exec { pid } => {
                for processes in self.followed.values_mut() {
                    if let Some(process) = processes.get_mut(&pid)
                        && !process.harness
                    {
                        process.command = sys::process_command(pid);
                    }
                }
            }
            ProcEvent::Exit { pid, status } => {
                let Some(thread_id) = thread_of(&self.followed, pid) else {
                    return;
                };
                let Some(process) = self.followed.get(&thread_id).and_then(|p| p.get(&pid)) else {
                    return;
                };
                let harness = process.harness;
                // What is left of an ended process still names its command.
                let command = sys::process_command(pid).or_else(|| process.command.clone());
                let start_time = process.start_time.or_else(|| sys::start_time(pid));
                // A process whose first thread ended is over only when the
                // rest are, and until then what they fork is the thread's. A
                // pidfd says when it is over, and with what status.
                if !harness && !is_mcp_bridge_process(pid, command.as_deref()) && sys::has_other_threads(pid) {
                    let holds = |wait: &ActiveWait| wait.watched_pids.iter().any(|wp| wp.pidfd.pid() == pid);
                    let mut held = self.active.iter().any(holds);
                    let mut gone = false;
                    for wait in self
                        .active
                        .iter_mut()
                        .filter(|wait| wait.thread_id == thread_id && wait.matcher.is_unfiltered_process())
                    {
                        if holds(wait) || wait.watched_pids.len() >= MAX_PIDFDS_PER_WAIT {
                            continue;
                        }
                        match PidFd::open(pid) {
                            Ok(pidfd) => {
                                held = true;
                                wait.watched_pids.push(WatchedPid {
                                    pidfd,
                                    start_time,
                                    command: command.clone(),
                                });
                            }
                            Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {
                                gone = true;
                                break;
                            }
                            Err(_) => {}
                        }
                    }
                    // A pidfd held gives the status the process ended with,
                    // which may not be its first thread's.
                    if held || !gone {
                        return;
                    }
                }
                // Followed to the end of this read: a fork by one of its
                // other threads may come after its first thread's exit.
                self.process_is_over(&thread_id, pid);
                if !harness && !is_mcp_bridge_process(pid, command.as_deref()) {
                    self.record_process_exit(&thread_id, pid, start_time, command, status);
                }
            }
        }
    }

    /// Stops following a thread's processes once no `process_exited` wait
    /// with no `pid` is parked for it, and closes the kernel's process events
    /// once none is parked at all.
    fn stop_following_idle_threads(&mut self) {
        let active = &self.active;
        self.followed.retain(|thread_id, _| {
            active
                .iter()
                .any(|wait| wait.thread_id == *thread_id && wait.matcher.is_unfiltered_process())
        });
        if self.followed.is_empty() {
            self.proc_events = None;
            self.followed_stale.clear();
        }
    }

    /// Drops per-thread watchers, buffers, and baselines when a thread is
    /// archived or deleted.
    pub(super) fn drop_thread(&mut self, thread_id: &str) {
        self.thread_watchers.remove(thread_id);
        self.thread_window_events.remove(thread_id);
        self.process_events.remove(thread_id);
        self.turn_start_seq.remove(thread_id);
        self.turn_window_primed.remove(thread_id);
        self.consumed_window_seqs.remove(thread_id);
        self.consumed_process_seqs.remove(thread_id);
        self.delivered_process_instances.remove(thread_id);
        self.followed.remove(thread_id);
        self.followed_stale.remove(thread_id);
        self.machine.drop_thread(thread_id);
    }

    /// Drops all per-thread Fulcrum context watchers when Fulcrum restarts or
    /// reconnects (their thread sockets have been recreated).
    pub(super) fn on_fulcrum_reconnected(&mut self) {
        self.thread_watchers.clear();
        self.thread_window_events.clear();
        self.consumed_window_seqs.clear();
        self.turn_window_primed.clear();
    }

    fn record_thread_window_events(&mut self, thread_id: &str, events: Vec<WindowEvent>) {
        if events.is_empty() {
            return;
        }
        let mut allocated = Vec::with_capacity(events.len());
        for ev in events {
            let seq = self.alloc_seq();
            allocated.push(SequencedWindowEvent { seq, event: ev });
        }
        let buf = self.thread_window_events.entry(thread_id.to_string()).or_default();
        let mut consumed = self.consumed_window_seqs.get_mut(thread_id);
        for ev in allocated {
            while buf.len() >= MAX_BUFFERED_EVENTS {
                if let Some(evicted) = buf.pop_front()
                    && let Some(set) = consumed.as_deref_mut()
                {
                    set.remove(&evicted.seq);
                }
            }
            buf.push_back(ev);
        }
    }

    fn record_process_exit(
        &mut self,
        thread_id: &str,
        pid: u32,
        start_time: Option<u64>,
        command: Option<String>,
        status: ProcessExitStatus,
    ) {
        // Suppress re-observing an already-delivered process instance `(pid,
        // start_time)` even after 64+ newer exits evicted it from the ring
        // buffer (prevents an unreaped zombie from ever being delivered twice).
        if let Some(st) = start_time
            && self
                .delivered_process_instances
                .get(thread_id)
                .is_some_and(|set| set.contains(&(pid, st)))
        {
            return;
        }
        let consumed = self.consumed_process_seqs.get(thread_id);
        let buf = self.process_events.entry(thread_id.to_string()).or_default();
        // Deduplicate against an existing buffered event:
        // - For an already-consumed entry, require positive identity evidence
        //   (`Some(a) == Some(b)`) so a consumed `start_time: None` exit never
        //   suppresses a later process that reuses the PID.
        // - For an unconsumed entry (e.g. subreaper + pidfd observing the same
        //   pending exit), merge richer status/command unless start_times differ.
        if let Some(existing) = buf.iter_mut().rev().find(|e| {
            if e.pid != pid {
                return false;
            }
            let is_consumed = consumed.is_some_and(|s| s.contains(&e.seq));
            match (e.start_time, start_time) {
                (Some(a), Some(b)) => a == b,
                _ => !is_consumed,
            }
        }) {
            if existing.start_time.is_none() && start_time.is_some() {
                existing.start_time = start_time;
            }
            if existing.status.exit_code.is_none() && existing.status.signal.is_none() {
                existing.status = status;
            }
            if existing.command.is_none() && command.is_some() {
                existing.command = command;
            }
            return;
        }
        let seq = self.alloc_seq();
        let buf = self.process_events.entry(thread_id.to_string()).or_default();
        let mut consumed_mut = self.consumed_process_seqs.get_mut(thread_id);
        while buf.len() >= MAX_BUFFERED_EVENTS {
            if let Some(evicted) = buf.pop_front()
                && let Some(set) = consumed_mut.as_deref_mut()
            {
                set.remove(&evicted.seq);
            }
        }
        buf.push_back(SequencedProcessEvent {
            seq,
            pid,
            start_time,
            command,
            status,
        });
    }

    fn find_buffered_window_match(&mut self, thread_id: &str, matcher: &EventMatcher) -> Option<WindowEvent> {
        let min_seq = self.turn_start_seq.get(thread_id).copied().unwrap_or(0);
        let consumed = self.consumed_window_seqs.get(thread_id);
        let buf = self.thread_window_events.get(thread_id)?;
        let found = buf
            .iter()
            .find(|ev| {
                ev.seq > min_seq
                    && !consumed.is_some_and(|s| s.contains(&ev.seq))
                    && matcher.matches_window_event(&ev.event)
            })
            .cloned()?;
        self.consumed_window_seqs
            .entry(thread_id.to_string())
            .or_default()
            .insert(found.seq);
        Some(found.event)
    }

    fn find_buffered_process_match(
        &mut self,
        thread_id: &str,
        matcher: &EventMatcher,
    ) -> Option<SequencedProcessEvent> {
        let min_seq = self.turn_start_seq.get(thread_id).copied().unwrap_or(0);
        let consumed = self.consumed_process_seqs.get(thread_id);
        let explicit_pid = matches!(matcher, EventMatcher::ProcessExited { pid: Some(_), .. });
        let buf = self.process_events.get(thread_id)?;
        let is_unconsumed = |ev: &SequencedProcessEvent| !consumed.is_some_and(|s| s.contains(&ev.seq));
        let found = if explicit_pid {
            // For an explicit PID, prefer an unconsumed match from the current
            // turn, then fall back to an earlier unconsumed exit in the bounded
            // buffer (e.g. a background process started in an earlier turn that
            // finished between turns).
            buf.iter()
                .rev()
                .find(|ev| ev.seq > min_seq && is_unconsumed(ev) && matcher.matches_process_event(ev))
                .or_else(|| {
                    buf.iter()
                        .rev()
                        .find(|ev| is_unconsumed(ev) && matcher.matches_process_event(ev))
                })
                .cloned()?
        } else {
            buf.iter()
                .find(|ev| ev.seq > min_seq && is_unconsumed(ev) && matcher.matches_process_event(ev))
                .cloned()?
        };
        self.consumed_process_seqs
            .entry(thread_id.to_string())
            .or_default()
            .insert(found.seq);
        if let Some(st) = found.start_time {
            let delivered = self
                .delivered_process_instances
                .entry(thread_id.to_string())
                .or_default();
            delivered.insert((found.pid, st));
            // Keep delivered-instance memory bounded by dropping entries whose
            // process has already been reaped from `/proc` while retaining every
            // still-observable unreaped zombie.
            if delivered.len() > MAX_BUFFERED_EVENTS * 4 {
                delivered.retain(|&(pid, start)| sys::start_time(pid) == Some(start));
            }
        }
        Some(found)
    }
}

/// Returns `true` when `pid` is Lever's own `crowbar-lever mcp-bridge` helper
/// process, so its lifecycle never falsely triggers an unfiltered
/// `process_exited` wait.
fn is_mcp_bridge_process(pid: u32, command: Option<&str>) -> bool {
    if let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) {
        let mut args = raw.split(|&b| b == 0).filter(|s| !s.is_empty());
        let first = args.next();
        let second = args.next();
        if second == Some(b"mcp-bridge")
            && first.is_some_and(|exe| String::from_utf8_lossy(exe).contains("crowbar-lever"))
        {
            return true;
        }
    }
    command == Some("crowbar-lever")
}

pub(super) fn format_window_event_json(ev: &WindowEvent) -> Value {
    let (kind, win) = match ev {
        WindowEvent::Opened(w) => ("window_opened", w),
        WindowEvent::Closed(w) => ("window_closed", w),
    };
    json!({
        "matched": true,
        "event": kind,
        "window": {
            "id": win.id,
            "app_id": win.app_id,
            "title": win.title,
            "workspace": win.workspace,
        }
    })
}

pub(super) fn format_process_event_json(ev: &SequencedProcessEvent) -> Value {
    let signal_name = ev.status.signal.and_then(sys::signal_label);
    let mut proc_obj = json!({
        "pid": ev.pid,
        "command": ev.command,
        "exit_code": ev.status.exit_code,
        "signal": ev.status.signal,
    });
    if let Some(name) = signal_name {
        proc_obj["signal_name"] = json!(name);
    }
    json!({
        "matched": true,
        "event": "process_exited",
        "process": proc_obj,
    })
}

fn format_timeout_json(matcher: &EventMatcher, waited_ms: u64, baseline_incomplete: bool) -> Value {
    let mut obj = json!({
        "matched": false,
        "timed_out": true,
        "event": matcher.kind_name(),
        "waited_ms": waited_ms,
    });
    if baseline_incomplete {
        obj["baseline_incomplete"] = json!(true);
        obj["note"] = json!(
            "Window events were not active when this turn started; a window opened or closed earlier in this turn before this wait may have been missed."
        );
    }
    obj
}

fn format_event_act_detail(ev: &Value) -> String {
    if ev.get("timed_out").and_then(Value::as_bool) == Some(true) {
        let ms = ev.get("waited_ms").and_then(Value::as_u64).unwrap_or(0);
        return format!("Timed out after {ms} ms");
    }
    match ev.get("event").and_then(Value::as_str) {
        Some("window_opened") => {
            let id = ev.pointer("/window/id").and_then(Value::as_str).unwrap_or("");
            let app = ev.pointer("/window/app_id").and_then(Value::as_str).unwrap_or("");
            format!("Window opened: {id} ({app})")
        }
        Some("window_closed") => {
            let id = ev.pointer("/window/id").and_then(Value::as_str).unwrap_or("");
            let app = ev.pointer("/window/app_id").and_then(Value::as_str).unwrap_or("");
            format!("Window closed: {id} ({app})")
        }
        Some("process_exited") => {
            let pid = ev.pointer("/process/pid").and_then(Value::as_u64).unwrap_or(0);
            if let Some(code) = ev.pointer("/process/exit_code").and_then(Value::as_i64) {
                format!("Process {pid} exited with code {code}")
            } else if let Some(sig_name) = ev.pointer("/process/signal_name").and_then(Value::as_str) {
                format!("Process {pid} ended by {sig_name}")
            } else if let Some(sig) = ev.pointer("/process/signal").and_then(Value::as_i64) {
                format!("Process {pid} ended by signal {sig}")
            } else {
                format!("Process {pid} ended")
            }
        }
        Some(kind @ ("service_started" | "service_failed")) => {
            let name = ev.pointer("/service/name").and_then(Value::as_str).unwrap_or("");
            let did = if kind == "service_started" { "started" } else { "failed" };
            format!("Service {name} {did}")
        }
        Some("notification_arrived") => {
            let app = ev.pointer("/notification/app").and_then(Value::as_str).unwrap_or("");
            format!("Notification from {app}")
        }
        Some("file_changed") => {
            let path = ev.pointer("/file/path").and_then(Value::as_str).unwrap_or("");
            let change = ev.pointer("/file/change").and_then(Value::as_str).unwrap_or("changed");
            format!("{path} {change}")
        }
        _ => "Event matched".to_string(),
    }
}

impl Service {
    /// Returns all pollable descriptors held by active waits, active draw waits,
    /// and per-thread `crowbar_agent_context_v1` watchers.
    pub fn wait_poll_fds(&self) -> Vec<RawFd> {
        let mut fds = self.waits.poll_fds();
        // Read only by `process_waits`, which every wake runs.
        fds.extend(self.later.poll_fds());
        // An act as root's answer wakes Lever too (#566).
        fds.extend(self.root_ask_wake_fd());
        // Background non-root OS actions wake Lever when finished.
        fds.extend(self.pending_actions.wake_fd());
        fds
    }

    /// Best-effort primes `thread_id`'s per-thread `crowbar_agent_context_v1`
    /// watcher and establishes the turn's event baseline right before a turn's
    /// prompt is dispatched, so windows opened early in the turn before the
    /// first `wait(on: "window_opened")` call are captured rather than absorbed
    /// into a late initial snapshot.
    pub(super) fn prime_turn_waits(&mut self, thread_id: &str) {
        let _ = self.ensure_thread_context_watcher_with_timeout(thread_id, THREAD_CONTEXT_CONNECT_TIMEOUT);
        self.drain_thread_watchers();
        self.harvest_reaped_orphans();
        // A turn works now: Lever reads Base's service report, so a wait in
        // it hears what changed since it began.
        self.sync_machine_sources();
        self.drain_machine_sources();
        let primed = self.waits.thread_watchers.contains_key(thread_id);
        self.waits.on_turn_started(thread_id, primed);
    }

    /// Handles a `wait` MCP tool call: routes `window_drawn` (including the
    /// legacy `wait(id, wait_ms?, capture?)` form) through an asynchronous,
    /// Stop-cancellable `crowbar_agent_ops_v1.wait`, and handles
    /// `window_opened`, `window_closed`, and `process_exited` asynchronously
    /// via [`WaitCoordinator`].
    pub(super) fn handle_mcp_wait_tool(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        arguments: &Value,
    ) -> RequestOutcome {
        let parsed = match parse_wait_args(arguments) {
            Ok(p) => p,
            Err(msg) => {
                let broadcasts =
                    self.record_failed_input_parse_act(thread_id, turn, subagent_id.as_deref(), mcp::TOOL_WAIT, &msg);
                return RequestOutcome {
                    reply: Some(mcp_result_json(false, msg, None)),
                    subscribe: None,
                    broadcasts,
                };
            }
        };

        match parsed {
            ParsedWait::WindowDrawn(op) => self.start_draw_wait(peer_id, thread_id, turn, subagent_id, op, None),
            ParsedWait::Event(spec) => self.start_event_wait(peer_id, thread_id, turn, subagent_id, spec),
        }
    }

    fn active_waits_for_thread(&self, thread_id: &str) -> usize {
        self.waits.active.iter().filter(|w| w.thread_id == thread_id).count()
            + self
                .waits
                .active_draws
                .iter()
                .filter(|w| w.thread_id == thread_id)
                .count()
    }

    /// Starts an asynchronous, cancellable `crowbar_agent_ops_v1.wait` on
    /// `thread_id`'s Wayland socket (falling back to a pending share alias if
    /// `NotShared`). Polls briefly for an immediate reply or refusal before
    /// parking on Lever's main poll loop so Stop always preempts it promptly.
    pub(super) fn start_draw_wait(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        op: PendingInputOp,
        answer_share: Option<AnswerShareCtx>,
    ) -> RequestOutcome {
        self.turns.fulcrum_turn_active.insert(thread_id.to_string());
        if self.active_waits_for_thread(thread_id) >= MAX_ACTIVE_WAITS_PER_THREAD {
            let msg =
                format!("Too many waits are already active on this thread (limit {MAX_ACTIVE_WAITS_PER_THREAD}).");
            return self.finish_draw_wait_outcome(
                peer_id,
                thread_id,
                turn,
                subagent_id,
                op,
                answer_share,
                Err(FulcrumError::InvalidRequest(msg)),
            );
        }
        let PendingInputOp::Wait {
            ref id,
            wait_ms,
            capture,
        } = op
        else {
            unreachable!("start_draw_wait only handles PendingInputOp::Wait");
        };
        let window_id = id.clone();
        let effective_wait_ms = match (wait_ms, capture) {
            (Some(ms), _) => ms,
            (None, true) => 500,
            (None, false) => 300,
        };
        let wait_ms_u32 = u32::try_from(effective_wait_ms).unwrap_or(u32::MAX);
        let timeout = Duration::from_millis(effective_wait_ms.max(500) + 4000);
        let alias = self.turns.pending_share_aliases.get(thread_id).cloned();

        let primary_path = match self
            .fulcrum_wayland
            .as_mut()
            .map(|mgr| mgr.ensure_thread_socket(thread_id, DRAW_SOCKET_SETUP_TIMEOUT))
        {
            Some(Ok(path)) => {
                self.sync_fulcrum_wayland_generation();
                path
            }
            Some(Err(err)) => {
                self.sync_fulcrum_wayland_generation();
                return self.finish_draw_wait_outcome(
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    op,
                    answer_share,
                    Err(FulcrumError::Unavailable(err)),
                );
            }
            None => {
                return self.finish_draw_wait_outcome(
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    op,
                    answer_share,
                    Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string())),
                );
            }
        };

        let mut pending = match PendingDrawWait::start(&primary_path, &window_id, wait_ms_u32, timeout) {
            Ok(p) => p,
            Err(err) => {
                return self.finish_draw_wait_outcome(
                    peer_id,
                    thread_id,
                    turn,
                    subagent_id,
                    op,
                    answer_share,
                    Err(err),
                );
            }
        };

        match pending.poll_briefly(DRAW_WAIT_BRIEF_POLL) {
            Some(Err(FulcrumError::NotShared)) if alias.is_some() => {
                let alias_key = alias.unwrap();
                match self.start_draw_wait_on_alias(&alias_key, &window_id, wait_ms_u32, timeout) {
                    Ok((eph, mut alias_pending)) => {
                        if let Some(res) = alias_pending.poll_briefly(DRAW_WAIT_BRIEF_POLL) {
                            self.release_draw_ephemeral_socket(Some(eph));
                            return self.finish_draw_wait_outcome(
                                peer_id,
                                thread_id,
                                turn,
                                subagent_id,
                                op,
                                answer_share,
                                res,
                            );
                        }
                        self.waits.active_draws.push(ActiveDrawWait {
                            peer_id,
                            thread_id: thread_id.to_string(),
                            turn,
                            subagent_id,
                            op,
                            effective_wait_ms,
                            pending: alias_pending,
                            ephemeral_socket: Some(eph),
                            alias_fallback: None,
                            answer_share,
                        });
                        RequestOutcome {
                            reply: None,
                            subscribe: None,
                            broadcasts: Vec::new(),
                        }
                    }
                    Err(err) => {
                        self.finish_draw_wait_outcome(peer_id, thread_id, turn, subagent_id, op, answer_share, Err(err))
                    }
                }
            }
            Some(res) => self.finish_draw_wait_outcome(peer_id, thread_id, turn, subagent_id, op, answer_share, res),
            None => {
                self.waits.active_draws.push(ActiveDrawWait {
                    peer_id,
                    thread_id: thread_id.to_string(),
                    turn,
                    subagent_id,
                    op,
                    effective_wait_ms,
                    pending,
                    ephemeral_socket: None,
                    alias_fallback: alias,
                    answer_share,
                });
                RequestOutcome {
                    reply: None,
                    subscribe: None,
                    broadcasts: Vec::new(),
                }
            }
        }
    }

    fn start_draw_wait_on_alias(
        &mut self,
        alias_key: &str,
        window_id: &str,
        wait_ms: u32,
        timeout: Duration,
    ) -> Result<((u64, u32), PendingDrawWait), FulcrumError> {
        let Some(mgr) = self.fulcrum_wayland.as_mut() else {
            return Err(FulcrumError::Unavailable("Fulcrum is not configured.".to_string()));
        };
        let (eph_id, path) = mgr
            .create_ephemeral_socket(alias_key, DRAW_SOCKET_SETUP_TIMEOUT)
            .map_err(FulcrumError::Unavailable)?;
        let generation = mgr.reconnect_generation();
        self.sync_fulcrum_wayland_generation();
        match PendingDrawWait::start(&path, window_id, wait_ms, timeout) {
            Ok(pending) => Ok(((generation, eph_id), pending)),
            Err(err) => {
                self.release_draw_ephemeral_socket(Some((generation, eph_id)));
                Err(err)
            }
        }
    }

    fn release_draw_ephemeral_socket(&mut self, ephemeral_socket: Option<(u64, u32)>) {
        if let Some((generation, id)) = ephemeral_socket
            && let Some(mgr) = self.fulcrum_wayland.as_mut()
            && mgr.reconnect_generation() == generation
        {
            mgr.destroy_ephemeral_socket(id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_draw_wait_outcome(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        op: PendingInputOp,
        answer_share: Option<AnswerShareCtx>,
        result: Result<InputDonePayload, FulcrumError>,
    ) -> RequestOutcome {
        let Some(ctx) = answer_share else {
            return self.finish_input_op_result(peer_id, thread_id, turn, subagent_id, mcp::TOOL_WAIT, op, result);
        };
        let kind = op.share_kind();
        let (ok, text) = match result {
            Ok(done) => {
                if op.wants_capture() {
                    return self.start_post_input_capture(
                        peer_id,
                        thread_id,
                        turn,
                        subagent_id,
                        op,
                        done.drawn,
                        Some(ctx),
                    );
                }
                (true, describe_input_done(&op, done.drawn))
            }
            Err(FulcrumError::NotShared) => {
                if let Some(w) = self.turns.waiting_shares.get_mut(&ctx.request_id) {
                    w.resolving = false;
                }
                return error_outcome_for_request(
                    "not-shared",
                    "Fulcrum has no active use share for this thread; answer the share card in the Agent's surface first.",
                    &ctx.request_id,
                );
            }
            Err(err) => (false, format_input_refusal(&err, kind, true)),
        };
        let err_ref = (!ok).then_some(text.as_str());
        let mut broadcasts = self.record_input_act(thread_id, turn, subagent_id.as_deref(), &op, ok, err_ref);
        if let Some(waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
            self.pending_peer_replies.push(PeerReply {
                peer_id: waiting.peer_id,
                message: mcp_result_json(ok, text, None),
                subscribe: None,
            });
            let mut record = waiting.record;
            record.state = "answered".to_string();
            record.answer = Some(ctx.answer);
            self.turns.heard_from(thread_id);
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: share_request_event_json(thread_id, turn, &record),
            });
        } else {
            self.pending_peer_replies.push(PeerReply {
                peer_id,
                message: mcp_result_json(ok, text, None),
                subscribe: None,
            });
        }
        RequestOutcome {
            reply: Some(json!({ "reply": "ok" })),
            subscribe: None,
            broadcasts,
        }
    }

    /// Ensures a per-thread `ThreadContextWatcher` is connected to `thread_id`'s
    /// Wayland socket. Window waits fail closed whenever this scoped watcher
    /// cannot be established so a thread never receives manager-only events.
    pub(super) fn ensure_thread_context_watcher(&mut self, thread_id: &str) -> Result<(), String> {
        self.ensure_thread_context_watcher_with_timeout(thread_id, THREAD_CONTEXT_CONNECT_TIMEOUT)
    }

    fn ensure_thread_context_watcher_with_timeout(
        &mut self,
        thread_id: &str,
        connect_timeout: Duration,
    ) -> Result<(), String> {
        if self.fulcrum_wayland.is_none() {
            return Err("Window events are not available right now: Fulcrum is not connected.".to_string());
        }
        if let Some(mgr) = self.fulcrum_wayland.as_mut() {
            mgr.drain_events();
        }
        self.sync_fulcrum_wayland_generation();

        if self.waits.thread_watchers.contains_key(thread_id) {
            return Ok(());
        }

        let sock_path = match self
            .fulcrum_wayland
            .as_mut()
            .map(|mgr| mgr.ensure_thread_socket(thread_id, fulcrum::SNAPSHOT_TIMEOUT))
        {
            Some(Ok(path)) => path,
            Some(Err(err)) => {
                self.sync_fulcrum_wayland_generation();
                return Err(format!("Window events are not available right now: {err}"));
            }
            None => return Err("Window events are not available right now: Fulcrum is not connected.".to_string()),
        };
        self.sync_fulcrum_wayland_generation();

        match ThreadContextWatcher::connect(&sock_path, connect_timeout) {
            Ok(watcher) => {
                self.waits.thread_watchers.insert(thread_id.to_string(), watcher);
                Ok(())
            }
            Err(err) => Err(format!("Window events are not available right now: {err}")),
        }
    }

    fn start_event_wait(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        spec: EventWaitSpec,
    ) -> RequestOutcome {
        let active_for_thread = self.active_waits_for_thread(thread_id);
        if active_for_thread >= MAX_ACTIVE_WAITS_PER_THREAD {
            let msg =
                format!("Too many waits are already active on this thread (limit {MAX_ACTIVE_WAITS_PER_THREAD}).");
            let broadcasts = self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
            return RequestOutcome {
                reply: Some(mcp_result_json(false, msg, None)),
                subscribe: None,
                broadcasts,
            };
        }

        if spec.matcher.is_machine() {
            return self.start_machine_wait(peer_id, thread_id, turn, subagent_id, spec);
        }

        if spec.matcher.is_window() {
            if let Err(msg) = self.ensure_thread_context_watcher(thread_id) {
                let broadcasts =
                    self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
                return RequestOutcome {
                    reply: Some(mcp_result_json(false, msg, None)),
                    subscribe: None,
                    broadcasts,
                };
            }
            // Drain any events already queued on the watcher before checking buffer.
            self.drain_thread_watchers();
            if let Some(ev) = self.waits.find_buffered_window_match(thread_id, &spec.matcher) {
                let payload = format_window_event_json(&ev);
                let detail = format_event_act_detail(&payload);
                let broadcasts =
                    self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
                return RequestOutcome {
                    reply: Some(mcp_result_json(true, payload.to_string(), None)),
                    subscribe: None,
                    broadcasts,
                };
            }
            let baseline_incomplete = !self.waits.is_window_baseline_primed(thread_id);
            if spec.timeout.is_zero() {
                let payload = format_timeout_json(&spec.matcher, 0, baseline_incomplete);
                let detail = format_event_act_detail(&payload);
                let broadcasts =
                    self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
                return RequestOutcome {
                    reply: Some(mcp_result_json(true, payload.to_string(), None)),
                    subscribe: None,
                    broadcasts,
                };
            }
            let (act_call_id, broadcasts) =
                self.record_wait_in_progress(thread_id, turn, subagent_id.as_deref(), &spec.matcher);
            self.waits.active.push(ActiveWait {
                peer_id,
                thread_id: thread_id.to_string(),
                turn,
                subagent_id,
                matcher: spec.matcher,
                started_at: Instant::now(),
                deadline: spec.timeout,
                baseline_incomplete,
                watched_pids: Vec::new(),
                last_process_scan: Instant::now(),
                act_call_id,
                file_owner: None,
                after_seq: None,
            });
            return RequestOutcome {
                reply: None,
                subscribe: None,
                broadcasts,
            };
        }

        // Process exit wait.
        self.harvest_reaped_orphans();
        if let Some(ev) = self.waits.find_buffered_process_match(thread_id, &spec.matcher) {
            let payload = format_process_event_json(&ev);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            return RequestOutcome {
                reply: Some(mcp_result_json(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
        }

        let (harness_pid, other_harnesses) = self.thread_harness_identity(thread_id);
        let mut watched_pids = Vec::new();
        match &spec.matcher {
            EventMatcher::ProcessExited {
                pid: Some(target_pid), ..
            } => {
                // Capture `(start_time, command)` BEFORE membership validation
                // so a zombie reaped right after membership succeeds still
                // carries its verified identity into the `ESRCH` path.
                let pre_start = sys::start_time(*target_pid);
                let pre_cmd = sys::process_command(*target_pid);
                if !self
                    .cgroups
                    .pid_belongs_to_thread(thread_id, *target_pid, harness_pid, &other_harnesses)
                {
                    let msg = format!("Process {target_pid} is not running in this thread's control group.");
                    let broadcasts =
                        self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
                    return RequestOutcome {
                        reply: Some(mcp_result_json(false, msg, None)),
                        subscribe: None,
                        broadcasts,
                    };
                }
                let proc_start = pre_start.or_else(|| sys::start_time(*target_pid));
                let cmd = pre_cmd.or_else(|| sys::process_command(*target_pid));
                match PidFd::open(*target_pid) {
                    Ok(pidfd) => {
                        if pidfd.has_exited() {
                            self.harvest_reaped_orphans();
                            let status = pidfd.read_exit_status().unwrap_or(ProcessExitStatus {
                                exit_code: None,
                                signal: None,
                            });
                            self.waits
                                .record_process_exit(thread_id, *target_pid, proc_start, cmd, status);
                            if let Some(ev) = self.waits.find_buffered_process_match(thread_id, &spec.matcher) {
                                let payload = format_process_event_json(&ev);
                                let detail = format_event_act_detail(&payload);
                                let broadcasts = self.record_wait_act(
                                    thread_id,
                                    turn,
                                    subagent_id.as_deref(),
                                    &spec.matcher,
                                    true,
                                    &detail,
                                );
                                return RequestOutcome {
                                    reply: Some(mcp_result_json(true, payload.to_string(), None)),
                                    subscribe: None,
                                    broadcasts,
                                };
                            }
                            // The process exited, but the caller's filter (e.g.
                            // `command`) excluded it or it was already delivered:
                            // fall through to timeout instead of fabricating a match.
                        } else {
                            watched_pids.push(WatchedPid {
                                pidfd,
                                start_time: proc_start,
                                command: cmd,
                            });
                        }
                    }
                    Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {
                        // Exited in the race window between membership check and `pidfd_open`.
                        self.harvest_reaped_orphans();
                        if let Some(ev) = self.waits.find_buffered_process_match(thread_id, &spec.matcher) {
                            let payload = format_process_event_json(&ev);
                            let detail = format_event_act_detail(&payload);
                            let broadcasts = self.record_wait_act(
                                thread_id,
                                turn,
                                subagent_id.as_deref(),
                                &spec.matcher,
                                true,
                                &detail,
                            );
                            return RequestOutcome {
                                reply: Some(mcp_result_json(true, payload.to_string(), None)),
                                subscribe: None,
                                broadcasts,
                            };
                        }
                        match self
                            .waits
                            .record_esrch_exit(thread_id, *target_pid, proc_start, cmd, &spec.matcher)
                        {
                            Ok(Some(ev)) => {
                                let payload = format_process_event_json(&ev);
                                let detail = format_event_act_detail(&payload);
                                let broadcasts = self.record_wait_act(
                                    thread_id,
                                    turn,
                                    subagent_id.as_deref(),
                                    &spec.matcher,
                                    true,
                                    &detail,
                                );
                                return RequestOutcome {
                                    reply: Some(mcp_result_json(true, payload.to_string(), None)),
                                    subscribe: None,
                                    broadcasts,
                                };
                            }
                            Ok(None) => {
                                // Excluded by filter (e.g. `command`) or already
                                // delivered for `(target_pid, proc_start)`: fall
                                // through to timeout without fabricating a match.
                            }
                            Err(msg) => {
                                let broadcasts = self.record_wait_act(
                                    thread_id,
                                    turn,
                                    subagent_id.as_deref(),
                                    &spec.matcher,
                                    false,
                                    &msg,
                                );
                                return RequestOutcome {
                                    reply: Some(mcp_result_json(false, msg, None)),
                                    subscribe: None,
                                    broadcasts,
                                };
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Could not watch process {target_pid}: {err}");
                        let broadcasts =
                            self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, false, &msg);
                        return RequestOutcome {
                            reply: Some(mcp_result_json(false, msg, None)),
                            subscribe: None,
                            broadcasts,
                        };
                    }
                }
            }
            EventMatcher::ProcessExited { pid: None, .. } => {
                self.attach_thread_child_pidfds(thread_id, harness_pid, &other_harnesses, &mut watched_pids);
            }
            _ => unreachable!(),
        }

        if spec.timeout.is_zero() {
            let payload = format_timeout_json(&spec.matcher, 0, false);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            return RequestOutcome {
                reply: Some(mcp_result_json(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
        }

        if spec.matcher.is_unfiltered_process() {
            if self.waits.proc_events.is_none() {
                self.waits.proc_events = ProcEvents::open().ok();
            }
            if self.waits.proc_events.is_some() {
                // Listed once the kernel sends its events, so a process of
                // the thread's is in this list or in a fork event that follows.
                let pids = self.cgroups.thread_child_pids(thread_id, harness_pid, &other_harnesses);
                self.waits.follow_processes(thread_id, harness_pid, &pids);
            }
        }
        let (act_call_id, broadcasts) =
            self.record_wait_in_progress(thread_id, turn, subagent_id.as_deref(), &spec.matcher);
        self.waits.active.push(ActiveWait {
            peer_id,
            thread_id: thread_id.to_string(),
            turn,
            subagent_id,
            matcher: spec.matcher,
            started_at: Instant::now(),
            deadline: spec.timeout,
            baseline_incomplete: false,
            watched_pids,
            last_process_scan: Instant::now(),
            act_call_id,
            file_owner: None,
            after_seq: None,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts,
        }
    }

    /// A wait in a turn on a service, a notification, or a file. It fails
    /// closed: when Lever cannot hear such events now, it says so.
    fn start_machine_wait(
        &mut self,
        peer_id: u64,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<String>,
        mut spec: EventWaitSpec,
    ) -> RequestOutcome {
        let refuse = |this: &mut Self, matcher: &EventMatcher, msg: String| {
            let broadcasts = this.record_wait_act(thread_id, turn, subagent_id.as_deref(), matcher, false, &msg);
            RequestOutcome {
                reply: Some(mcp_result_json(false, msg, None)),
                subscribe: None,
                broadcasts,
            }
        };
        let mut file_owner = None;
        match &spec.matcher {
            m if m.is_service() => {
                if let Err(msg) = self.ensure_services_report() {
                    return refuse(self, &spec.matcher, msg);
                }
            }
            EventMatcher::FileChanged { path } => {
                let rel = match self
                    .thread_project_root(thread_id)
                    .and_then(|root| super::machine_events::project_path(&root, path.as_deref()))
                {
                    Ok(rel) => rel,
                    Err(msg) => return refuse(self, &spec.matcher, msg),
                };
                spec.matcher = EventMatcher::FileChanged { path: rel.clone() };
                let owner = format!("turn-{}", sys::random_hex(6));
                if let Err(msg) = self.add_file_scope(&owner, thread_id, rel.as_deref()) {
                    return refuse(self, &spec.matcher, msg);
                }
                file_owner = Some(owner);
            }
            _ => {}
        }
        self.drain_machine_sources();
        // A file wait hears what changes once its folders are watched, so
        // only a service's or a notification's event can be waiting already.
        if file_owner.is_none()
            && let Some(ev) = self.waits.find_buffered_machine_match(thread_id, &spec.matcher, None)
        {
            let payload = format_machine_event_json(&ev);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            return RequestOutcome {
                reply: Some(mcp_result_json(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
        }
        if spec.timeout.is_zero() {
            // No wait holds its scope now: the sync below lets it go.
            let payload = format_timeout_json(&spec.matcher, 0, false);
            let detail = format_event_act_detail(&payload);
            let broadcasts =
                self.record_wait_act(thread_id, turn, subagent_id.as_deref(), &spec.matcher, true, &detail);
            let outcome = RequestOutcome {
                reply: Some(mcp_result_json(true, payload.to_string(), None)),
                subscribe: None,
                broadcasts,
            };
            self.sync_machine_sources();
            return outcome;
        }
        let (act_call_id, broadcasts) =
            self.record_wait_in_progress(thread_id, turn, subagent_id.as_deref(), &spec.matcher);
        self.waits.active.push(ActiveWait {
            peer_id,
            thread_id: thread_id.to_string(),
            turn,
            subagent_id,
            matcher: spec.matcher,
            started_at: Instant::now(),
            deadline: spec.timeout,
            baseline_incomplete: false,
            watched_pids: Vec::new(),
            last_process_scan: Instant::now(),
            act_call_id,
            after_seq: file_owner.is_some().then(|| self.waits.current_seq()),
            file_owner,
        });
        RequestOutcome {
            reply: None,
            subscribe: None,
            broadcasts,
        }
    }

    fn thread_harness_identity(&self, thread_id: &str) -> (Option<u32>, Vec<u32>) {
        let key = super::HarnessKey::Thread(thread_id.to_string());
        let harness_pid = self.harnesses.get(&key).and_then(|s| s.harness.pid());
        let other_harnesses = self.active_harness_pids(Some(&key));
        (harness_pid, other_harnesses)
    }

    fn attach_thread_child_pidfds(
        &self,
        thread_id: &str,
        harness_pid: Option<u32>,
        other_harnesses: &[u32],
        watched: &mut Vec<WatchedPid>,
    ) {
        if watched.len() >= MAX_PIDFDS_PER_WAIT {
            return;
        }
        let existing: HashSet<u32> = watched.iter().map(|w| w.pidfd.pid()).collect();
        let pids = self.cgroups.thread_child_pids(thread_id, harness_pid, other_harnesses);
        for pid in pids {
            if watched.len() >= MAX_PIDFDS_PER_WAIT {
                break;
            }
            if existing.contains(&pid) {
                continue;
            }
            let cmd = sys::process_command(pid);
            if is_mcp_bridge_process(pid, cmd.as_deref()) {
                continue;
            }
            let proc_start = sys::start_time(pid);
            if let Ok(pidfd) = PidFd::open(pid) {
                watched.push(WatchedPid {
                    pidfd,
                    start_time: proc_start,
                    command: cmd,
                });
            }
        }
    }

    /// Reaps orphaned descendants via `waitpid(WNOHANG)` and records every exit
    /// that belongs to a thread's control group / process group.
    pub(super) fn harvest_reaped_orphans(&mut self) {
        // The kernel's process events are read first, so the fork of an
        // orphan is read while `/proc` still tells when it started. That
        // start time is what keeps its exit, which both this and the kernel
        // report, in either order, from being recorded twice.
        self.waits.read_proc_events();
        let keep = self.active_harness_pids(None);
        let reaped = sys::reap_orphans_with_info(&keep);
        for orphan in reaped {
            self.record_reaped_orphan(orphan);
        }
    }

    fn record_reaped_orphan(&mut self, orphan: ReapedOrphan) {
        if is_mcp_bridge_process(orphan.pid, orphan.command.as_deref()) {
            return;
        }
        if let Some(tid) = self.cgroups.thread_id_for_orphan(&orphan) {
            self.waits
                .record_process_exit(&tid, orphan.pid, orphan.start_time, orphan.command, orphan.status);
        }
    }

    pub(super) fn drain_thread_watchers(&mut self) {
        let tids: Vec<String> = self.waits.thread_watchers.keys().cloned().collect();
        for tid in tids {
            let result = self
                .waits
                .thread_watchers
                .get_mut(&tid)
                .map(ThreadContextWatcher::drain_events);
            match result {
                Some(Ok(events)) => self.waits.record_thread_window_events(&tid, events),
                Some(Err(_)) => {
                    self.waits.on_thread_watcher_lost(&tid);
                }
                None => {}
            }
        }
    }

    /// Drains all machine event sources (per-thread context watchers, reaped
    /// orphans, ready `pidfd`s, active draw waits, and wait deadlines) and
    /// resolves any completed or expired in-turn waits.
    pub(super) fn process_waits(&mut self) -> Effects {
        self.drain_thread_watchers();
        self.harvest_reaped_orphans();
        self.drain_machine_sources();

        let mut effects = Effects::default();

        // Advance active `window_drawn` waits.
        if !self.waits.active_draws.is_empty() {
            let active_draws = std::mem::take(&mut self.waits.active_draws);
            let mut remaining_draws = Vec::with_capacity(active_draws.len());
            for mut draw in active_draws {
                let Some(mut result) = draw.pending.try_finish() else {
                    remaining_draws.push(draw);
                    continue;
                };
                self.release_draw_ephemeral_socket(draw.ephemeral_socket.take());
                if matches!(result, Err(FulcrumError::NotShared))
                    && let Some(alias_key) = draw.alias_fallback.take()
                {
                    let wait_ms_u32 = u32::try_from(draw.effective_wait_ms).unwrap_or(u32::MAX);
                    let timeout = Duration::from_millis(draw.effective_wait_ms.max(500) + 4000);
                    let window_id = draw.op.window_id().to_string();
                    match self.start_draw_wait_on_alias(&alias_key, &window_id, wait_ms_u32, timeout) {
                        Ok((eph, mut alias_pending)) => {
                            if let Some(alias_res) = alias_pending.poll_briefly(DRAW_WAIT_BRIEF_POLL) {
                                self.release_draw_ephemeral_socket(Some(eph));
                                result = alias_res;
                            } else {
                                draw.pending = alias_pending;
                                draw.ephemeral_socket = Some(eph);
                                remaining_draws.push(draw);
                                continue;
                            }
                        }
                        Err(err) => result = Err(err),
                    }
                }
                let reply_peer = draw.answer_share.as_ref().map_or(draw.peer_id, |a| a.shell_peer_id);
                let outcome = self.finish_draw_wait_outcome(
                    draw.peer_id,
                    &draw.thread_id,
                    draw.turn,
                    draw.subagent_id,
                    draw.op,
                    draw.answer_share,
                    result,
                );
                effects.broadcasts.extend(outcome.broadcasts);
                effects.replies.extend(self.take_peer_replies());
                if let Some(msg) = outcome.reply {
                    effects.replies.push(PeerReply {
                        peer_id: reply_peer,
                        message: msg,
                        subscribe: None,
                    });
                }
            }
            self.waits.active_draws = remaining_draws;
        }

        if self.waits.active.is_empty() {
            self.waits.stop_following_idle_threads();
            self.sync_machine_sources();
            return effects;
        }

        // Check `pidfd` readiness across active process waits and rescan for
        // newly spawned processes in unfiltered process waits.
        struct ObservedProcessExit {
            thread_id: String,
            pid: u32,
            start_time: Option<u64>,
            command: Option<String>,
            status: ProcessExitStatus,
        }
        let mut newly_exited: Vec<ObservedProcessExit> = Vec::new();
        let mut to_rescan: Vec<(usize, String)> = Vec::new();
        for (idx, wait) in self.waits.active.iter_mut().enumerate() {
            let mut still_running = Vec::with_capacity(wait.watched_pids.len());
            for wp in wait.watched_pids.drain(..) {
                if wp.pidfd.has_exited() {
                    let status = wp.pidfd.read_exit_status().unwrap_or(ProcessExitStatus {
                        exit_code: None,
                        signal: None,
                    });
                    newly_exited.push(ObservedProcessExit {
                        thread_id: wait.thread_id.clone(),
                        pid: wp.pidfd.pid(),
                        start_time: wp.start_time,
                        command: wp.command,
                        status,
                    });
                } else {
                    still_running.push(wp);
                }
            }
            wait.watched_pids = still_running;
            if wait.matcher.is_unfiltered_process() && wait.last_process_scan.elapsed() >= PROCESS_RESCAN_INTERVAL {
                wait.last_process_scan = Instant::now();
                to_rescan.push((idx, wait.thread_id.clone()));
            }
        }
        for exit in newly_exited {
            self.waits.process_is_over(&exit.thread_id, exit.pid);
            self.waits
                .record_process_exit(&exit.thread_id, exit.pid, exit.start_time, exit.command, exit.status);
        }
        for (idx, tid) in to_rescan {
            let (hpid, others) = self.thread_harness_identity(&tid);
            let mut extra = Vec::new();
            let existing: HashSet<u32> = self.waits.active[idx]
                .watched_pids
                .iter()
                .map(|w| w.pidfd.pid())
                .collect();
            let pids = self.cgroups.thread_child_pids(&tid, hpid, &others);
            if self.waits.proc_events.is_some() {
                self.waits.follow_processes(&tid, hpid, &pids);
            }
            let room = MAX_PIDFDS_PER_WAIT.saturating_sub(self.waits.active[idx].watched_pids.len());
            for pid in pids {
                if extra.len() >= room {
                    break;
                }
                if existing.contains(&pid) {
                    continue;
                }
                let cmd = sys::process_command(pid);
                if is_mcp_bridge_process(pid, cmd.as_deref()) {
                    continue;
                }
                let proc_start = sys::start_time(pid);
                if let Ok(pidfd) = PidFd::open(pid) {
                    extra.push(WatchedPid {
                        pidfd,
                        start_time: proc_start,
                        command: cmd,
                    });
                }
            }
            self.waits.active[idx].watched_pids.extend(extra);
        }

        // Resolve matched, disconnected, or timed-out event waits.
        let active = std::mem::take(&mut self.waits.active);
        let mut remaining = Vec::with_capacity(active.len());
        for wait in active {
            let matched_payload = if wait.matcher.is_window() {
                self.waits
                    .find_buffered_window_match(&wait.thread_id, &wait.matcher)
                    .map(|ev| format_window_event_json(&ev))
            } else if wait.matcher.is_machine() {
                self.waits
                    .find_buffered_machine_match(&wait.thread_id, &wait.matcher, wait.after_seq)
                    .map(|ev| format_machine_event_json(&ev))
            } else {
                self.waits
                    .find_buffered_process_match(&wait.thread_id, &wait.matcher)
                    .map(|ev| format_process_event_json(&ev))
            };
            if let Some(payload) = matched_payload {
                let detail = format_event_act_detail(&payload);
                effects.broadcasts.extend(self.record_wait_ended(&wait, true, &detail));
                effects.replies.push(PeerReply {
                    peer_id: wait.peer_id,
                    message: mcp_result_json(true, payload.to_string(), None),
                    subscribe: None,
                });
            } else if wait.matcher.is_window() && !self.waits.thread_watchers.contains_key(&wait.thread_id) {
                let msg = "Window events are not available right now: Fulcrum closed this thread's context watcher.";
                effects.broadcasts.extend(self.record_wait_ended(&wait, false, msg));
                effects.replies.push(PeerReply {
                    peer_id: wait.peer_id,
                    message: mcp_result_json(false, msg.to_string(), None),
                    subscribe: None,
                });
            } else if wait.is_overdue() {
                let waited_ms = wait.started_at.elapsed().as_millis().min(u64::MAX as u128) as u64;
                let payload = format_timeout_json(&wait.matcher, waited_ms, wait.baseline_incomplete);
                let detail = format_event_act_detail(&payload);
                effects.broadcasts.extend(self.record_wait_ended(&wait, true, &detail));
                effects.replies.push(PeerReply {
                    peer_id: wait.peer_id,
                    message: mcp_result_json(true, payload.to_string(), None),
                    subscribe: None,
                });
            } else {
                remaining.push(wait);
            }
        }
        self.waits.active = remaining;
        self.waits.stop_following_idle_threads();
        self.sync_machine_sources();
        effects
    }

    /// Immediately cancels every active in-turn wait (event wait or draw wait)
    /// matching `pred`, replying to its waiting peer(s) with `reason` (e.g. on
    /// Stop, turn end, or archive).
    pub(super) fn cancel_waits(
        &mut self,
        pred: impl Fn(&str, u64, u64) -> bool,
        reason: &str,
        send_reply: bool,
    ) -> Vec<Broadcast> {
        self.cancel_waits_with_reply_filter(pred, reason, |_| send_reply)
    }

    /// Immediately cancels every active wait held by `disconnected_peer_id`,
    /// suppressing replies to the disconnected peer while still replying to any
    /// surviving peer (for example, the shell peer or MCP bridge peer of an
    /// approved draw wait).
    pub(super) fn cancel_waits_for_peer(&mut self, disconnected_peer_id: u64, reason: &str) -> Vec<Broadcast> {
        self.cancel_waits_with_reply_filter(
            |_, _, p| p == disconnected_peer_id,
            reason,
            |p| p != disconnected_peer_id,
        )
    }

    fn cancel_waits_with_reply_filter(
        &mut self,
        pred: impl Fn(&str, u64, u64) -> bool,
        reason: &str,
        reply_to_peer: impl Fn(u64) -> bool,
    ) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        let active = std::mem::take(&mut self.waits.active);
        let mut kept = Vec::with_capacity(active.len());
        for wait in active {
            if pred(&wait.thread_id, wait.turn, wait.peer_id) {
                broadcasts.extend(self.record_wait_ended(&wait, false, reason));
                if reply_to_peer(wait.peer_id) {
                    self.pending_peer_replies.push(PeerReply {
                        peer_id: wait.peer_id,
                        message: mcp_result_json(false, reason.to_string(), None),
                        subscribe: None,
                    });
                }
            } else {
                kept.push(wait);
            }
        }
        self.waits.active = kept;

        let active_draws = std::mem::take(&mut self.waits.active_draws);
        let mut kept_draws = Vec::with_capacity(active_draws.len());
        for mut draw in active_draws {
            let matches = pred(&draw.thread_id, draw.turn, draw.peer_id)
                || draw
                    .answer_share
                    .as_ref()
                    .is_some_and(|ctx| pred(&draw.thread_id, draw.turn, ctx.shell_peer_id));
            if matches {
                draw.pending.cancel();
                self.release_draw_ephemeral_socket(draw.ephemeral_socket.take());
                if let Some(ctx) = draw.answer_share {
                    let had_waiting = if let Some(mut waiting) = self.turns.waiting_shares.remove(&ctx.request_id) {
                        broadcasts.extend(self.record_input_act(
                            &draw.thread_id,
                            draw.turn,
                            draw.subagent_id.as_deref(),
                            &draw.op,
                            false,
                            Some(reason),
                        ));
                        // Answered while it waited: the wait's cancelling
                        // does not undo the person's answer or grant.
                        waiting.record.state = "answered".to_string();
                        waiting.record.answer = Some(ctx.answer.clone());
                        broadcasts.push(Broadcast {
                            thread_id: waiting.thread_id.clone(),
                            message: share_request_event_json(&waiting.thread_id, waiting.turn, &waiting.record),
                        });
                        true
                    } else {
                        false
                    };
                    if reply_to_peer(ctx.shell_peer_id) {
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: ctx.shell_peer_id,
                            message: if had_waiting {
                                json!({ "reply": "ok" })
                            } else {
                                error_outcome_for_request("cancelled", reason, &ctx.request_id)
                                    .reply
                                    .unwrap()
                            },
                            subscribe: None,
                        });
                    }
                    if had_waiting && reply_to_peer(draw.peer_id) {
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: draw.peer_id,
                            message: mcp_result_json(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                } else {
                    broadcasts.extend(self.record_input_act(
                        &draw.thread_id,
                        draw.turn,
                        draw.subagent_id.as_deref(),
                        &draw.op,
                        false,
                        Some(reason),
                    ));
                    if reply_to_peer(draw.peer_id) {
                        self.pending_peer_replies.push(PeerReply {
                            peer_id: draw.peer_id,
                            message: mcp_result_json(false, reason.to_string(), None),
                            subscribe: None,
                        });
                    }
                }
            } else {
                kept_draws.push(draw);
            }
        }
        self.waits.active_draws = kept_draws;
        self.waits.stop_following_idle_threads();
        self.sync_machine_sources();
        broadcasts
    }

    /// Called by Lever's main poll loop whenever any wait descriptor (`pidfd`
    /// or per-thread `crowbar_agent_context_v1` socket) becomes readable.
    pub fn on_wait_fds_ready(&mut self) -> Effects {
        let mut effects = self.process_waits();
        self.refresh_idle_timers();
        effects.broadcasts.extend(self.turns.activity_changed());
        effects.replies.extend(self.take_peer_replies());
        effects
    }

    /// Records a wait that ended at once, as one finished act.
    fn record_wait_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        matcher: &EventMatcher,
        ok: bool,
        detail: &str,
    ) -> Vec<Broadcast> {
        let call_id = format!("wait-{}", sys::random_hex(6));
        let state = if ok { "done" } else { "failed" };
        self.upsert_wait_act(
            thread_id,
            turn,
            subagent_id,
            &call_id,
            &matcher.act_title(),
            state,
            Some(detail),
        )
    }

    /// Records a wait that Lever has parked as an act that works, so the
    /// thread's record shows what it waits for until the wait ends
    /// (ADR 0052). Returns the act's call ID for [`Self::record_wait_ended`].
    fn record_wait_in_progress(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        matcher: &EventMatcher,
    ) -> (String, Vec<Broadcast>) {
        let call_id = format!("wait-{}", sys::random_hex(6));
        let broadcasts = self.upsert_wait_act(
            thread_id,
            turn,
            subagent_id,
            &call_id,
            &matcher.act_title_in_progress(),
            "working",
            None,
        );
        (call_id, broadcasts)
    }

    /// Ends the act [`Self::record_wait_in_progress`] made for `wait`.
    fn record_wait_ended(&mut self, wait: &ActiveWait, ok: bool, detail: &str) -> Vec<Broadcast> {
        let state = if ok { "done" } else { "failed" };
        self.upsert_wait_act(
            &wait.thread_id,
            wait.turn,
            wait.subagent_id.as_deref(),
            &wait.act_call_id,
            &wait.matcher.act_title(),
            state,
            Some(detail),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_wait_act(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: Option<&str>,
        call_id: &str,
        title: &str,
        state: &str,
        detail: Option<&str>,
    ) -> Vec<Broadcast> {
        if let Some(sub_id) = subagent_id {
            let patch = SubagentActPatch {
                subagent_id: sub_id,
                thread_id,
                harness_call_id: call_id,
                kind: Some("wait"),
                title: Some(title),
                state: Some(state),
                detail,
                replace_detail: true,
            };
            return match self.store.upsert_subagent_act(&patch, unix_now()) {
                Ok(record) => vec![Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_act_event_json(thread_id, turn, sub_id, &record),
                }],
                Err(_) => Vec::new(),
            };
        }
        let patch = ActPatch {
            thread_id,
            turn_number: turn,
            harness_call_id: call_id,
            is_new: true,
            kind: Some("wait"),
            title: Some(title),
            state: Some(state),
            detail,
            replace_detail: true,
        };
        match self.store.upsert_act(&patch, unix_now()) {
            Ok((actual_turn, record)) => vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: act_event_json(thread_id, actual_turn, &record),
            }],
            Err(_) => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_wait_args_preserves_legacy_window_drawn_shorthand() {
        assert_eq!(
            parse_wait_args(&json!({ "id": "0x2a" })).unwrap(),
            ParsedWait::WindowDrawn(PendingInputOp::Wait {
                id: "0x2a".to_string(),
                wait_ms: None,
                capture: false,
            })
        );
        assert_eq!(
            parse_wait_args(&json!({ "id": "0x5", "wait_ms": 500, "capture": true })).unwrap(),
            ParsedWait::WindowDrawn(PendingInputOp::Wait {
                id: "0x5".to_string(),
                wait_ms: Some(500),
                capture: true,
            })
        );
        assert_eq!(
            parse_wait_args(&json!({ "on": "window_drawn", "id": "0x5", "timeout_ms": 750, "capture": true })).unwrap(),
            ParsedWait::WindowDrawn(PendingInputOp::Wait {
                id: "0x5".to_string(),
                wait_ms: Some(750),
                capture: true,
            })
        );
        assert!(
            parse_wait_args(&json!({ "id": "HDMI-A-1" }))
                .unwrap_err()
                .contains("not a window ID")
        );
        assert!(parse_wait_args(&json!({ "id": "0x5", "wait_ms": 5001 })).is_err());
    }

    #[test]
    fn parse_wait_args_validates_event_variants_and_caps() {
        let open = parse_wait_args(&json!({
            "on": "window_opened",
            "app_id": "foot",
            "title": "build",
            "timeout_ms": 120_000
        }))
        .unwrap();
        assert_eq!(
            open,
            ParsedWait::Event(EventWaitSpec {
                matcher: EventMatcher::WindowOpened {
                    id: None,
                    app_id: Some("foot".to_string()),
                    title: Some("build".to_string()),
                },
                timeout: Duration::from_millis(120_000),
            })
        );

        let closed = parse_wait_args(&json!({ "on": "window_closed", "id": "0x7" })).unwrap();
        assert_eq!(
            closed,
            ParsedWait::Event(EventWaitSpec {
                matcher: EventMatcher::WindowClosed {
                    id: Some("0x7".to_string()),
                    app_id: None,
                    title: None,
                },
                timeout: Duration::from_millis(DEFAULT_EVENT_WAIT_MS),
            })
        );

        let proc_wait = parse_wait_args(&json!({
            "on": "process_exited",
            "pid": 4321,
            "command": "cargo",
            "wait_ms": 60_000
        }))
        .unwrap();
        assert_eq!(
            proc_wait,
            ParsedWait::Event(EventWaitSpec {
                matcher: EventMatcher::ProcessExited {
                    pid: Some(4321),
                    command: Some("cargo".to_string()),
                },
                timeout: Duration::from_millis(60_000),
            })
        );

        // Exceeds cap.
        assert!(parse_wait_args(&json!({ "on": "window_opened", "timeout_ms": MAX_EVENT_WAIT_MS + 1 })).is_err());
        // Both timeout_ms and wait_ms.
        assert!(parse_wait_args(&json!({ "on": "window_opened", "timeout_ms": 100, "wait_ms": 100 })).is_err());
        // Capture not allowed on non-window_drawn.
        assert!(parse_wait_args(&json!({ "on": "window_opened", "capture": true })).is_err());
        assert!(parse_wait_args(&json!({ "on": "process_exited", "capture": true })).is_err());
        // Wrong filters rejected.
        assert!(parse_wait_args(&json!({ "on": "window_opened", "pid": 42 })).is_err());
        assert!(parse_wait_args(&json!({ "on": "process_exited", "app_id": "foot" })).is_err());
        // Missing both `on` and `id`.
        assert!(parse_wait_args(&json!({})).is_err());
    }

    #[test]
    fn window_event_payload_carries_only_desktop_context_metadata() {
        let win = DesktopWindow {
            id: "0x3".to_string(),
            app_id: "foot".to_string(),
            title: "terminal".to_string(),
            workspace: 2,
            display: Some("DP-1".to_string()),
            mode: Some("floating".to_string()),
            rect: None,
            attention: false,
            thread: None,
        };
        let payload = format_window_event_json(&WindowEvent::Opened(win.lean()));
        assert_eq!(payload["matched"], true);
        assert_eq!(payload["event"], "window_opened");
        assert_eq!(
            payload["window"],
            json!({
                "id": "0x3",
                "app_id": "foot",
                "title": "terminal",
                "workspace": 2
            })
        );
    }

    #[test]
    fn out_of_order_matches_consume_only_matched_event_without_discarding_earlier_events() {
        let mut coord = WaitCoordinator::default();
        coord.on_turn_started("t-1", true);

        let win_a = DesktopWindow {
            id: "0x1".to_string(),
            app_id: "alpha".to_string(),
            title: "first".to_string(),
            workspace: 1,
            display: None,
            mode: None,
            rect: None,
            attention: false,
            thread: None,
        };
        let win_b = DesktopWindow {
            id: "0x2".to_string(),
            app_id: "beta".to_string(),
            title: "second".to_string(),
            workspace: 1,
            display: None,
            mode: None,
            rect: None,
            attention: false,
            thread: None,
        };
        coord.record_thread_window_events("t-1", vec![WindowEvent::Opened(win_a), WindowEvent::Opened(win_b)]);

        let match_beta = EventMatcher::WindowOpened {
            id: None,
            app_id: Some("beta".to_string()),
            title: None,
        };
        let match_alpha = EventMatcher::WindowOpened {
            id: None,
            app_id: Some("alpha".to_string()),
            title: None,
        };

        // Matching the later event (`beta`) first must NOT discard `alpha`.
        let got_b = coord
            .find_buffered_window_match("t-1", &match_beta)
            .expect("beta matches");
        assert!(matches!(got_b, WindowEvent::Opened(w) if w.id == "0x2"));

        let got_a = coord
            .find_buffered_window_match("t-1", &match_alpha)
            .expect("earlier alpha must remain unconsumed");
        assert!(matches!(got_a, WindowEvent::Opened(w) if w.id == "0x1"));

        // Neither event is delivered a second time.
        assert!(coord.find_buffered_window_match("t-1", &match_alpha).is_none());
        assert!(coord.find_buffered_window_match("t-1", &match_beta).is_none());

        // Same invariant for process exits.
        coord.record_process_exit(
            "t-1",
            101,
            Some(1000),
            Some("alpha".to_string()),
            ProcessExitStatus {
                exit_code: Some(0),
                signal: None,
            },
        );
        coord.record_process_exit(
            "t-1",
            102,
            Some(1005),
            Some("beta".to_string()),
            ProcessExitStatus {
                exit_code: Some(1),
                signal: None,
            },
        );
        let proc_beta = EventMatcher::ProcessExited {
            pid: None,
            command: Some("beta".to_string()),
        };
        let proc_alpha = EventMatcher::ProcessExited {
            pid: None,
            command: Some("alpha".to_string()),
        };
        assert_eq!(coord.find_buffered_process_match("t-1", &proc_beta).unwrap().pid, 102);
        assert_eq!(coord.find_buffered_process_match("t-1", &proc_alpha).unwrap().pid, 101);
        assert!(coord.find_buffered_process_match("t-1", &proc_alpha).is_none());

        // Re-observing the same unreaped zombie `(pid=101, start_time=1000)`
        // after delivery must NOT assign a new sequence or re-deliver it.
        coord.record_process_exit(
            "t-1",
            101,
            Some(1000),
            Some("alpha".to_string()),
            ProcessExitStatus {
                exit_code: Some(0),
                signal: None,
            },
        );
        let match_pid_101 = EventMatcher::ProcessExited {
            pid: Some(101),
            command: None,
        };
        assert!(
            coord.find_buffered_process_match("t-1", &match_pid_101).is_none(),
            "already-delivered zombie exit must not be returned a second time"
        );

        // A genuinely recycled PID with a newer `start_time` gets a fresh event.
        coord.record_process_exit(
            "t-1",
            101,
            Some(2000),
            Some("alpha".to_string()),
            ProcessExitStatus {
                exit_code: Some(7),
                signal: None,
            },
        );
        let recycled = coord
            .find_buffered_process_match("t-1", &match_pid_101)
            .expect("recycled PID with different start_time must deliver");
        assert_eq!(recycled.status.exit_code, Some(7));

        // S7: Even after 70 newer exits evict `(pid=101, start_time=2000)` from
        // the 64-entry ring buffer, re-observing that same unreaped zombie must
        // NOT deliver it again.
        for extra_pid in 1000..1070u32 {
            coord.record_process_exit(
                "t-1",
                extra_pid,
                Some(3000 + u64::from(extra_pid)),
                Some("noise".to_string()),
                ProcessExitStatus {
                    exit_code: Some(0),
                    signal: None,
                },
            );
        }
        coord.record_process_exit(
            "t-1",
            101,
            Some(2000),
            Some("alpha".to_string()),
            ProcessExitStatus {
                exit_code: Some(7),
                signal: None,
            },
        );
        assert!(
            coord.find_buffered_process_match("t-1", &match_pid_101).is_none(),
            "delivered zombie must remain suppressed even after buffer eviction"
        );

        // S13: A consumed exit with unknown `start_time: None` (e.g. ESRCH) must
        // NOT suppress a later process that reuses the same PID with a known
        // `start_time`.
        let match_pid_202 = EventMatcher::ProcessExited {
            pid: Some(202),
            command: None,
        };
        coord.record_process_exit(
            "t-1",
            202,
            None,
            Some("old".to_string()),
            ProcessExitStatus {
                exit_code: None,
                signal: None,
            },
        );
        assert_eq!(
            coord.find_buffered_process_match("t-1", &match_pid_202).unwrap().pid,
            202
        );
        coord.record_process_exit(
            "t-1",
            202,
            Some(9999),
            Some("reused".to_string()),
            ProcessExitStatus {
                exit_code: Some(11),
                signal: None,
            },
        );
        let reused = coord
            .find_buffered_process_match("t-1", &match_pid_202)
            .expect("unknown-to-known PID reuse must not be suppressed by consumed None entry");
        assert_eq!(reused.status.exit_code, Some(11));
        assert_eq!(reused.command.as_deref(), Some("reused"));

        // S14: `record_esrch_exit` suppresses a re-observed `(pid, start_time)`
        // that was already delivered, and reports an unverified-identity error
        // when `start_time` is `None` instead of bypassing deduplication.
        assert!(
            coord
                .record_esrch_exit("t-1", 202, Some(9999), Some("reused".to_string()), &match_pid_202)
                .unwrap()
                .is_none(),
            "ESRCH carrying an already-delivered (pid, start_time) must not deliver twice"
        );
        let err = coord
            .record_esrch_exit("t-1", 202, None, None, &match_pid_202)
            .unwrap_err();
        assert!(
            err.contains("verify its identity"),
            "ESRCH with no captured start_time must report an unverified exit: {err}"
        );

        // S6: Losing a thread watcher clears the turn's primed-baseline mark so
        // any later rebind reports `baseline_incomplete` on timeout.
        assert!(coord.is_window_baseline_primed("t-1"));
        coord.on_thread_watcher_lost("t-1");
        assert!(!coord.is_window_baseline_primed("t-1"));
    }
    /// Process IDs above the kernel's largest, so `/proc` holds none of them.
    const NO_SUCH_PID: u32 = 5_000_000;

    #[test]
    fn kernel_process_events_record_exits_of_a_threads_processes_and_of_no_others() {
        let mut coord = WaitCoordinator::default();
        let (harness, parent, child, grandchild, of_harness, other) = (
            NO_SUCH_PID,
            NO_SUCH_PID + 1,
            NO_SUCH_PID + 2,
            NO_SUCH_PID + 3,
            NO_SUCH_PID + 4,
            NO_SUCH_PID + 5,
        );
        coord.follow_processes("t-1", Some(harness), &[parent]);
        let exit = |pid: u32, code: i32| ProcEvent::Exit {
            pid,
            status: ProcessExitStatus {
                exit_code: Some(code),
                signal: None,
            },
        };
        // A process of the thread's forks, and so does what it forked; the
        // harness forks; a process that is not the thread's forks.
        coord.apply_proc_event(ProcEvent::Fork { parent, child });
        coord.apply_proc_event(ProcEvent::Fork {
            parent: child,
            child: grandchild,
        });
        coord.apply_proc_event(ProcEvent::Fork {
            parent: harness,
            child: of_harness,
        });
        coord.apply_proc_event(ProcEvent::Fork {
            parent: NO_SUCH_PID + 100,
            child: other,
        });
        for event in [
            exit(grandchild, 7),
            exit(other, 1),
            exit(harness, 2),
            exit(of_harness, 4),
            exit(child, 5),
        ] {
            coord.apply_proc_event(event);
        }

        let recorded: Vec<(u32, Option<i32>)> = coord.process_events["t-1"]
            .iter()
            .map(|ev| (ev.pid, ev.status.exit_code))
            .collect();
        assert_eq!(
            recorded,
            vec![(grandchild, Some(7)), (of_harness, Some(4)), (child, Some(5))]
        );
        let any = EventMatcher::ProcessExited {
            pid: None,
            command: None,
        };
        assert_eq!(
            coord.find_buffered_process_match("t-1", &any).map(|ev| ev.pid),
            Some(grandchild)
        );
        // A process that ended is followed no longer once the read is done,
        // so its ID, used again by a process that is not the thread's,
        // records nothing.
        coord.stop_following_processes_that_are_over();
        coord.apply_proc_event(exit(grandchild, 9));
        assert_eq!(coord.process_events["t-1"].len(), 3);
        // So does the ID of a process whose exit was never read, once a
        // process that is not the thread's is forked with it.
        coord.apply_proc_event(ProcEvent::Fork {
            parent: NO_SUCH_PID + 100,
            child: parent,
        });
        coord.apply_proc_event(exit(parent, 9));
        assert_eq!(coord.process_events["t-1"].len(), 3);

        // A process that is over, by a pidfd's word and then by the kernel's
        // exit event for its first thread, is followed until the events are
        // read to their end, so a child one of its other threads forked
        // before the process ended is still the thread's.
        let (late_parent, late_child) = (NO_SUCH_PID + 7, NO_SUCH_PID + 8);
        coord.follow_processes("t-1", Some(harness), &[late_parent]);
        coord.process_is_over("t-1", late_parent);
        coord.apply_proc_event(exit(late_parent, 0));
        coord.apply_proc_event(ProcEvent::Fork {
            parent: late_parent,
            child: late_child,
        });
        coord.apply_proc_event(exit(late_child, 6));
        assert_eq!(
            coord.process_events["t-1"]
                .back()
                .map(|ev| (ev.pid, ev.status.exit_code)),
            Some((late_child, Some(6)))
        );
        coord.stop_following_processes_that_are_over();
        assert!(!coord.followed["t-1"].contains_key(&late_parent));

        // With no wait parked, nothing is followed.
        coord.stop_following_idle_threads();
        assert!(coord.followed.is_empty());
    }
}

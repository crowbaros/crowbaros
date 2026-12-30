use super::super::machine_events::MachineEvent;
use super::super::shares::{PendingInputOp, normalize_window_id};
use crate::fulcrum::DesktopWindow;
use crate::sys::{self, ProcessExitStatus};
use crate::wayland::WindowEvent;
use serde_json::{Value, json};
use std::time::Duration;

/// Default timeout for in-turn event waits (`window_opened`, `window_closed`,
/// `process_exited`) when `timeout_ms` / `wait_ms` is omitted.
pub(crate) const DEFAULT_EVENT_WAIT_MS: u64 = 30_000;
/// Maximum allowed timeout for an in-turn event wait (3 minutes), bounded
/// comfortably inside OpenCode's 300 s MCP timeout and Lever's 210 s bridge
/// socket read timeout.
pub(crate) const MAX_EVENT_WAIT_MS: u64 = 180_000;
/// Maximum allowed timeout for `window_drawn` (matches Fulcrum's `MAX_WAIT_MS`).
pub(crate) const MAX_DRAW_WAIT_MS: u64 = 5_000;
const _: () = assert!(
    (MAX_EVENT_WAIT_MS as u128) < crate::mcp::BRIDGE_LONG_CALL_TIMEOUT.as_millis()
        && MAX_DRAW_WAIT_MS < MAX_EVENT_WAIT_MS
);

/// Maximum recent events kept per kind / per thread before a wait consumes them.
pub(super) const MAX_BUFFERED_EVENTS: usize = 64;
/// Maximum concurrent in-turn event waits a single thread may hold at once.
pub(super) const MAX_ACTIVE_WAITS_PER_THREAD: usize = 8;
/// Maximum `pidfd`s attached to one unfiltered `process_exited` wait.
pub(super) const MAX_PIDFDS_PER_WAIT: usize = 64;
/// Maximum byte length of string filter arguments (`app_id`, `title`, `command`).
const MAX_FILTER_BYTES: usize = 256;
/// Handshake timeout when opening a per-thread `crowbar_agent_context_v1`
/// watcher on a thread's Fulcrum Wayland socket.
pub(super) const THREAD_CONTEXT_CONNECT_TIMEOUT: Duration = Duration::from_millis(250);
/// Tight timeout when creating/ensuring a thread or ephemeral alias Wayland
/// socket for a draw wait so a stalled compositor cannot delay Stop.
pub(super) const DRAW_SOCKET_SETUP_TIMEOUT: Duration = Duration::from_millis(150);
/// Brief synchronous poll for `PendingDrawWait` before parking on Lever's main
/// poll loop so instant refusals or fast mock replies complete without an extra
/// poll cycle while real multi-frame waits or stalled handshakes never block Stop.
pub(super) const DRAW_WAIT_BRIEF_POLL: Duration = Duration::from_millis(15);
/// Interval for discovering newly spawned processes while an unfiltered
/// `process_exited` wait is parked.
pub(super) const PROCESS_RESCAN_INTERVAL: Duration = Duration::from_millis(50);

/// Parsed form of a `wait` MCP tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ParsedWait {
    /// Shared-window draw wait (legacy `wait(id, wait_ms?, capture?)` or
    /// explicit `on: "window_drawn"`), routed through Fulcrum's share-gated
    /// `crowbar_agent_ops_v1.wait`.
    WindowDrawn(PendingInputOp),
    /// General in-turn event wait handled asynchronously by [`super::WaitCoordinator`].
    Event(EventWaitSpec),
}

/// Validated event wait specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EventWaitSpec {
    pub(super) matcher: EventMatcher,
    pub(super) timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum EventMatcher {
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
    pub(in super::super) fn kind_name(&self) -> &'static str {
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

    pub(in super::super) fn is_window(&self) -> bool {
        matches!(self, Self::WindowOpened { .. } | Self::WindowClosed { .. })
    }

    /// An event from Base or the thread's project (`machine_events`).
    pub(in super::super) fn is_machine(&self) -> bool {
        matches!(
            self,
            Self::ServiceStarted { .. }
                | Self::ServiceFailed { .. }
                | Self::NotificationArrived { .. }
                | Self::FileChanged { .. }
        )
    }

    pub(in super::super) fn is_service(&self) -> bool {
        matches!(self, Self::ServiceStarted { .. } | Self::ServiceFailed { .. })
    }

    pub(in super::super) fn matches_machine_event(&self, ev: &MachineEvent) -> bool {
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
                super::super::machine_events::file_wanted(want.as_deref(), path)
            }
            _ => false,
        }
    }

    pub(super) fn is_unfiltered_process(&self) -> bool {
        matches!(self, Self::ProcessExited { pid: None, .. })
    }

    pub(in super::super) fn matches_window_event(&self, ev: &WindowEvent) -> bool {
        match (self, ev) {
            (Self::WindowOpened { id, app_id, title }, WindowEvent::Opened(win))
            | (Self::WindowClosed { id, app_id, title }, WindowEvent::Closed(win)) => {
                window_matches(win, id.as_deref(), app_id.as_deref(), title.as_deref())
            }
            _ => false,
        }
    }

    pub(super) fn matches_process_event(&self, ev: &SequencedProcessEvent) -> bool {
        match self {
            Self::ProcessExited { pid, command } => {
                if ev.pid_only && pid.is_none() {
                    return false;
                }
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

    pub(super) fn act_title_in_progress(&self) -> String {
        self.act_title().replacen("Waited", "Waiting", 1)
    }

    pub(super) fn act_title(&self) -> String {
        match self {
            Self::WindowOpened { id, app_id, title } => format_window_wait_title(
                "Waited for window to open",
                id.as_deref(),
                app_id.as_deref(),
                title.as_deref(),
            ),
            Self::WindowClosed { id, app_id, title } => format_window_wait_title(
                "Waited for window to close",
                id.as_deref(),
                app_id.as_deref(),
                title.as_deref(),
            ),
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

fn format_window_wait_title(prefix: &str, id: Option<&str>, app_id: Option<&str>, title: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(id) = id {
        parts.push(id.to_owned());
    }
    if let Some(app) = app_id {
        parts.push(app.to_owned());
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
                if !super::super::coords::is_valid_window_id(trimmed) {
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
                        .filter(|&p| p >= 1 && u32::try_from(p).is_ok())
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
pub(super) struct SequencedWindowEvent {
    pub(super) seq: u64,
    pub(super) event: WindowEvent,
}

#[derive(Debug, Clone)]
pub(in super::super) struct SequencedProcessEvent {
    pub(in super::super) seq: u64,
    pub(in super::super) pid: u32,
    pub(in super::super) pid_only: bool,
    pub(in super::super) start_time: Option<u64>,
    pub(in super::super) command: Option<String>,
    pub(in super::super) status: ProcessExitStatus,
}

pub(in super::super) fn format_window_event_json(ev: &WindowEvent) -> Value {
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

pub(in super::super) fn format_process_event_json(ev: &SequencedProcessEvent) -> Value {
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

pub(super) fn format_timeout_json(matcher: &EventMatcher, waited_ms: u64, baseline_incomplete: bool) -> Value {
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

pub(super) fn format_event_act_detail(ev: &Value) -> String {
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

// SPDX-License-Identifier: MIT

use super::serde_helpers::{default_waiting, is_false};
use super::words::ShareRequestState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsStr;
use std::path::PathBuf;

/// Environment variable naming the Lever socket a process connects to. Which
/// socket that is depends on the process: Base gives the shell the path of
/// Lever's surface socket in it, and the shell connects to no Lever without
/// it; for a client of the person socket it replaces that socket's default
/// path ([`default_person_socket_path`]).
pub const LEVER_SOCKET_ENV: &str = "CROWBAR_LEVER_SOCKET";

pub(super) fn person_socket_path_from(
    lever_socket_env: Option<&OsStr>,
    xdg_runtime_dir: Option<&OsStr>,
    euid: u32,
) -> PathBuf {
    if let Some(path) = lever_socket_env.filter(|value| !value.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(dir) = xdg_runtime_dir.filter(|value| !value.is_empty()) {
        return PathBuf::from(dir).join("crowbar-lever/person");
    }
    PathBuf::from(format!("/run/user/{euid}/crowbar-lever/person"))
}

/// Default person socket path for Lever: `$CROWBAR_LEVER_SOCKET` if non-empty,
/// else `$XDG_RUNTIME_DIR/crowbar-lever/person`, else
/// `/run/user/<euid>/crowbar-lever/person`.
pub fn default_person_socket_path() -> PathBuf {
    person_socket_path_from(
        std::env::var_os(LEVER_SOCKET_ENV).as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        crowbar_ipc::peer::current_euid(),
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawerColumns {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<std::num::NonZeroU16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<std::num::NonZeroU16>,
}

impl DrawerColumns {
    pub fn from_value(place: &Value) -> Self {
        let width = |key: &str| {
            let pixels = place.get("columns")?.get(key)?.as_u64()?;
            std::num::NonZeroU16::new(u16::try_from(pixels).ok()?)
        };
        Self {
            threads: width("threads"),
            review: width("review"),
        }
    }
}

/// Persisted placement and pop-out state of the Agent's drawer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DrawerPlace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
    #[serde(default)]
    pub popped: bool,
}

impl DrawerPlace {
    /// The name the place is saved under in the person's `~/.config/crowbaros`.
    pub const FILE_NAME: &'static str = "drawer.json";
    pub const DEFAULT_FRACTION: f64 = 1.0 / 3.0;
    pub const MIN_FRACTION: f64 = 0.05;
    pub const MAX_FRACTION: f64 = 1.0;
    pub const MAX_FILE_BYTES: u64 = 64 * 1024;

    pub fn is_valid_fraction(fraction: f64) -> bool {
        fraction.is_finite() && (Self::MIN_FRACTION..=Self::MAX_FRACTION).contains(&fraction)
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(fraction) = self.fraction
            && !Self::is_valid_fraction(fraction)
        {
            return Err(format!(
                "drawer width fraction must be between {} and {}",
                Self::MIN_FRACTION,
                Self::MAX_FRACTION
            ));
        }
        Ok(())
    }

    pub fn normalized(mut self) -> Self {
        if self.fraction.is_some_and(|fraction| !Self::is_valid_fraction(fraction)) {
            self.fraction = None;
        }
        self
    }

    pub fn effective_fraction(self) -> f64 {
        self.fraction
            .filter(|&fraction| Self::is_valid_fraction(fraction))
            .unwrap_or(Self::DEFAULT_FRACTION)
    }

    pub fn width_percent(self) -> u32 {
        let pct = (self.effective_fraction() * 100.0).round();
        if !pct.is_finite() || pct <= 0.0 {
            0
        } else if pct >= 100.0 {
            100
        } else {
            pct as u32
        }
    }

    pub fn from_value(value: &Value) -> Self {
        let Some(map) = value.as_object() else {
            return Self::default();
        };
        let fraction = map
            .get("fraction")
            .and_then(Value::as_f64)
            .filter(|&fraction| Self::is_valid_fraction(fraction));
        let popped = map.get("popped").and_then(Value::as_bool).unwrap_or(false);
        Self { fraction, popped }
    }

    pub fn with_columns(self, columns: DrawerColumns) -> Value {
        let mut saved = serde_json::json!({"fraction": self.fraction, "popped": self.popped});
        if columns != DrawerColumns::default() {
            saved["columns"] = serde_json::json!(columns);
        }
        saved
    }

    pub fn from_slice_lenient(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Value>(bytes)
            .ok()
            .map(|v| Self::from_value(&v))
    }
}

/// Desktop rectangle of a window in logical pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// One open window reported by Fulcrum (metadata only, never contents).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopWindow {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub workspace: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<WindowRect>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub attention: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub minimized: bool,
    /// The thread that opened this window, if an Agent thread did (`"t-..."`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// The `workspace` Fulcrum gives a window in its thread's Agent's workspace.
pub const AGENT_WORKSPACE: i32 = 0;

impl DesktopWindow {
    /// Whether the window is in its thread's Agent's workspace, not on one of
    /// the person's workspaces.
    pub fn in_agent_workspace(&self) -> bool {
        self.workspace == AGENT_WORKSPACE
    }

    /// Returns the lean ambient view of this window (`id`, `app_id`, `title`,
    /// `workspace`, whether it is minimized, and the thread that opened it),
    /// omitting display, layout mode, geometry, and attention.
    pub fn lean(&self) -> Self {
        Self {
            id: self.id.clone(),
            app_id: self.app_id.clone(),
            title: self.title.clone(),
            workspace: self.workspace,
            display: None,
            mode: None,
            rect: None,
            attention: false,
            minimized: self.minimized,
            thread: self.thread.clone(),
        }
    }
}

/// One display reported by Fulcrum.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopDisplay {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub x: i32,
    pub y: i32,
    pub scale: i32,
}

/// A window that moved to another workspace between snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedWindow {
    pub from_workspace: i32,
    pub window: DesktopWindow,
}

/// A window whose title or app ID changed between snapshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetitledWindow {
    pub previous_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_app_id: Option<String>,
    pub window: DesktopWindow,
}

/// Ambient desktop changes between the last snapshot seen by a harness session
/// and the current snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopContextDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_changed: Option<(i32, i32)>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub active_changed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened: Vec<DesktopWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<DesktopWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<MovedWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retitled: Vec<RetitledWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub minimized: Vec<DesktopWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unminimized: Vec<DesktopWindow>,
}

impl DesktopContextDelta {
    pub fn is_empty(&self) -> bool {
        self.workspace_changed.is_none()
            && !self.active_changed
            && self.opened.is_empty()
            && self.closed.is_empty()
            && self.moved.is_empty()
            && self.retitled.is_empty()
            && self.minimized.is_empty()
            && self.unminimized.is_empty()
    }

    pub fn change_count(&self) -> usize {
        usize::from(self.workspace_changed.is_some())
            + usize::from(self.active_changed)
            + self.opened.len()
            + self.closed.len()
            + self.moved.len()
            + self.retitled.len()
            + self.minimized.len()
            + self.unminimized.len()
    }
}

/// Desktop context snapshot (or delta) attached to a message sent from the
/// Agent's surface, or returned in full by the `desktop_context` MCP tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopContext {
    pub workspace: i32,
    pub active: Option<DesktopWindow>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_display: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<DesktopWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub displays: Vec<DesktopDisplay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<Box<DesktopContextDelta>>,
}

impl DesktopContext {
    /// Returns the lean ambient baseline view of this snapshot, omitting
    /// displays, pointer display, window geometry, layout modes, and attention.
    pub fn lean_baseline(&self) -> Self {
        Self {
            workspace: self.workspace,
            active: self.active.as_ref().map(DesktopWindow::lean),
            locked: false,
            pointer_display: None,
            windows: self.windows.iter().map(DesktopWindow::lean).collect(),
            displays: Vec::new(),
            delta: None,
        }
    }
}

/// Lightweight audit metadata for a Share attached to a turn/steer or taken
/// via MCP (`kind`, `target`, target window `title`/`app_id`, dimensions,
/// `scale`, `mime`, `bytes`, `truncated`, `timestamp`). `mime` names the
/// delivered format (for example `image/png`, `image/jpeg`, `text/plain`,
/// `empty`, or `unchanged` when Fulcrum's damage reported no change and no
/// image was sent). Raw clipboard, selection, or image bytes are never
/// persisted or carried here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareAudit {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<u32>,
    pub mime: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(default)]
    pub timestamp: i64,
}

/// An explicit Share requested when sending a message from the Agent's surface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendShare {
    pub kind: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_thread: Option<String>,
    /// Optional single-use grant token binding a `"once"` Share to this exact
    /// send so a competing call on the same `(thread, target)` cannot consume it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// An inline Share request shown in the drawer when an MCP tool call needs a
/// Share from the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareRequestWire {
    #[serde(rename = "request")]
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default = "default_share_request_state")]
    pub state: ShareRequestState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

fn default_share_request_state() -> ShareRequestState {
    ShareRequestState::from(default_waiting())
}

/// Base64-encoded image payload returned by an MCP tool call (for example a
/// shared clipboard PNG).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpImageBlock {
    pub data: String,
    pub mime_type: String,
}

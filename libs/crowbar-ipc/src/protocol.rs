// SPDX-License-Identifier: MIT
//! Strongly typed wire contract for Lever's surface, person, and tool sockets,
//! plus shared desktop context structs and pure formatting helpers.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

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
    /// The thread whose program opened the window on that thread's Wayland
    /// socket, which sees and uses it with no share. `None` for the person's
    /// window. A window in its thread's Agent's workspace has `workspace` 0.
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
    /// `workspace`, and the thread that opened it), omitting display, layout
    /// mode, geometry, and attention.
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
}

impl DesktopContextDelta {
    pub fn is_empty(&self) -> bool {
        self.workspace_changed.is_none()
            && !self.active_changed
            && self.opened.is_empty()
            && self.closed.is_empty()
            && self.moved.is_empty()
            && self.retitled.is_empty()
    }

    pub fn change_count(&self) -> usize {
        usize::from(self.workspace_changed.is_some())
            + usize::from(self.active_changed)
            + self.opened.len()
            + self.closed.len()
            + self.moved.len()
            + self.retitled.len()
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
    #[serde(default = "default_waiting")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// Base64-encoded image payload returned by an MCP tool call (for example a
/// shared clipboard PNG).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpImageBlock {
    pub data: String,
    pub mime_type: String,
}

/// Lever's canonical mode IDs and their human-readable names.
pub const CANONICAL_MODES: [(&str, &str); 5] = [
    ("ask-first", "Ask first"),
    ("accept-edits", "Accept edits"),
    ("auto", "Auto"),
    ("plan", "Plan"),
    ("full-access", "Full access"),
];

/// Returns the canonical human-readable name for a built-in mode ID, if known.
pub fn canonical_mode_name(id: &str) -> Option<&'static str> {
    CANONICAL_MODES
        .iter()
        .find(|(mode_id, _)| *mode_id == id)
        .map(|(_, name)| *name)
}

/// Resolves a mode's display name: first from Lever's offered mode list, then
/// from [`canonical_mode_name`], falling back to the raw ID.
pub fn mode_name(id: &str, modes: &[ModeInfo]) -> String {
    if let Some(mode) = modes.iter().find(|m| m.id == id && !m.name.trim().is_empty()) {
        return mode.name.clone();
    }
    canonical_mode_name(id).unwrap_or(id).to_string()
}

/// Clamps a steered-message byte offset `at` within `whole` (already rendered
/// up to `from`), ensuring it never moves backwards or splits a UTF-8 code point.
pub fn steer_offset(whole: &str, from: usize, at: usize) -> usize {
    let clamped = at.min(whole.len());
    if clamped >= from && whole.is_char_boundary(clamped) {
        clamped
    } else {
        from
    }
}

/// Built-in and custom harness kinds Lever recognizes (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HarnessKind {
    #[serde(rename = "opencode")]
    OpenCode,
    ClaudeCode,
    Acp,
}

impl HarnessKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::ClaudeCode => "claude-code",
            Self::Acp => "acp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::ClaudeCode => "Claude Code",
            Self::Acp => "Agent Client Protocol",
        }
    }
}

/// Readiness state of a configured harness instance (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstanceState {
    Off,
    NotInstalled,
    NotSignedIn,
    SignedIn,
    /// An enabled, installed Agent Client Protocol command (which has no
    /// sign-in state of its own).
    Ready,
    Locked,
    UnsupportedVersion,
}

impl InstanceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NotInstalled => "not-installed",
            Self::NotSignedIn => "not-signed-in",
            Self::SignedIn => "signed-in",
            Self::Ready => "ready",
            Self::Locked => "locked",
            Self::UnsupportedVersion => "unsupported-version",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::NotInstalled => "not installed",
            Self::NotSignedIn => "not signed in",
            Self::SignedIn => "signed in",
            Self::Ready => "ready",
            Self::Locked => "locked",
            Self::UnsupportedVersion => "unsupported version",
        }
    }
}

/// A Model added manually to a harness instance's list in Lever's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedModel {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
}

/// Per-instance Model list customizations stored in Lever's settings file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceModelsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starred: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<AddedModel>,
}

impl InstanceModelsConfig {
    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty() && self.starred.is_empty() && self.order.is_empty() && self.added.is_empty()
    }
}

/// One configured harness instance as stored in `~/.config/crowbaros/lever.json`
/// and exchanged over Lever's wire protocol (ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessInstanceConfig {
    pub id: String,
    pub kind: HarnessKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub accent: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub program: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Names of environment variables whose values live in the keyring rather
    /// than the settings file (ADR 0062).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive_env: Vec<String>,
    /// Whether OpenCode's free hosted Models are enabled for this instance.
    #[serde(default, skip_serializing_if = "is_false")]
    pub free_hosted_models: bool,
    #[serde(default, skip_serializing_if = "InstanceModelsConfig::is_empty")]
    pub models: InstanceModelsConfig,
    /// Optional on-disk store paths watched for sessions started outside Lever
    /// (for generic ACP commands and tests).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch_paths: Vec<String>,
}

/// A secret string on the person socket whose `Debug` output is always
/// redacted and whose backing bytes are wiped on drop.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for SecretValue {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretValue {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}

impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"[redacted]\"")
    }
}

impl Drop for SecretValue {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        crate::secret::wipe(&mut bytes);
    }
}

/// One harness instance together with its probed state, version, and sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessInstanceStatus {
    #[serde(flatten)]
    pub config: HarnessInstanceConfig,
    #[serde(default)]
    pub builtin: bool,
    /// Whether the instance's program was found at the last look. An
    /// instance that is off still says so, so that Lever Settings can offer
    /// to install it.
    #[serde(default = "default_true")]
    pub installed: bool,
    pub state: InstanceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in_as: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_detail: Option<String>,
    /// Names of `sensitive_env` variables whose values are currently present
    /// in the keyring (person socket only; never values). Empty while locked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive_env_set: Vec<String>,
    /// Whether the keyring is currently locked or unavailable for this
    /// instance's sensitive environment variables (person socket only).
    #[serde(default, skip_serializing_if = "is_false")]
    pub keyring_locked: bool,
}

/// Configured starting harness instance, Model, effort, and mode for new threads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewThreadStart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

impl NewThreadStart {
    pub fn is_empty(&self) -> bool {
        self.instance.is_none() && self.model.is_none() && self.effort.is_none() && self.mode.is_none()
    }
}

/// Last harness instance, Model, and effort picked by the person, persisted by
/// Lever across restarts (ADR 0062).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastPick {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl LastPick {
    pub fn is_empty(&self) -> bool {
        self.instance.is_none() && self.model.is_none() && self.effort.is_none()
    }
}

/// The harness instance and Model that write a thread's title (ADR 0065).
/// With no instance, the thread's own harness writes it; with no Model, that
/// harness's small Model where Lever knows one, and the thread's otherwise.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleModel {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl TitleModel {
    pub fn is_empty(&self) -> bool {
        self.instance.is_none() && self.model.is_none()
    }
}

/// Full harness-instance snapshot carried by `instances` replies and events.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstancesSnapshot {
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub instances: Vec<HarnessInstanceStatus>,
    #[serde(default)]
    pub new_thread: NewThreadStart,
    #[serde(default)]
    pub last_pick: LastPick,
    /// Which harness instance and Model write a thread's title.
    #[serde(default, skip_serializing_if = "TitleModel::is_empty")]
    pub titles: TitleModel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
}

/// A harness entry reported in Lever's `status` reply.
///
/// Serializes as `{ "id": ..., "name": ..., ... }`; also accepts a bare string
/// name or an object omitting `id` when deserializing for compatibility with
/// older fixtures.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HarnessInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<HarnessKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<InstanceState>,
}

impl<'de> Deserialize<'de> for HarnessInfo {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Name(String),
            Obj {
                #[serde(default)]
                id: String,
                name: String,
                #[serde(default)]
                kind: Option<HarnessKind>,
                #[serde(default)]
                accent: Option<String>,
                #[serde(default)]
                state: Option<InstanceState>,
            },
        }
        match Raw::deserialize(deserializer)? {
            Raw::Name(name) => Ok(Self {
                id: String::new(),
                name,
                kind: None,
                accent: None,
                state: None,
            }),
            Raw::Obj {
                id,
                name,
                kind,
                accent,
                state,
            } => Ok(Self {
                id,
                name,
                kind,
                accent,
                state,
            }),
        }
    }
}

/// Lever's `status` reply payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    #[serde(rename = "version")]
    pub lever_version: String,
    #[serde(default)]
    pub harness_started: bool,
    #[serde(default)]
    pub harnesses: Vec<HarnessInfo>,
    #[serde(default)]
    pub free_hosted_models: bool,
    #[serde(default = "default_true")]
    pub models_chosen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<String>,
    #[serde(default, skip_serializing_if = "NewThreadStart::is_empty")]
    pub new_thread: NewThreadStart,
    #[serde(default, skip_serializing_if = "LastPick::is_empty")]
    pub last_pick: LastPick,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_error: Option<String>,
}

/// A mode Lever offers for the harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// A Model the harness offers, with the provider it has it from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub starred: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub added: bool,
}

impl ModelInfo {
    /// The name shown to the person: the Model's name, or its ID when empty.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// One effort level of a Model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffortInfo {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

impl EffortInfo {
    /// Human-readable label, falling back to `id` when `name` is blank.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// A slash command offered by the harness.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// What Lever says the harness offers in a `models` reply or event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default = "default_true")]
    pub supported: bool,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub models: Vec<ModelInfo>,
    #[serde(rename = "default", default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub free_hosted_models: bool,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub modes: Vec<ModeInfo>,
    #[serde(default)]
    pub steering: bool,
}

/// One thread summary entry in a `list` reply or `threads` event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSummary {
    #[serde(default)]
    pub archived: bool,
    pub thread: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default)]
    pub started: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub turns: u64,
    #[serde(default = "default_idle")]
    pub state: String,
    #[serde(default)]
    pub working: bool,
    #[serde(default)]
    pub waiting: bool,
    #[serde(default)]
    pub subagents: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// A turn of the thread ended since the person last looked at it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unread: bool,
    /// A Model is writing the thread's title.
    #[serde(default, skip_serializing_if = "is_false")]
    pub titling: bool,
}

/// One act on the wire (inside a turn, subagent, `act` event, or `subagent-act` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActWire {
    #[serde(rename = "act")]
    pub id: String,
    #[serde(default = "default_other")]
    pub kind: String,
    #[serde(default = "default_act_title")]
    pub title: String,
    #[serde(default = "default_pending")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// How many bytes of the turn's answer had come when the act began: where
    /// in the answer it falls. A subagent's act counts what the subagent had
    /// answered, over all its messages that are no prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// One note on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteWire {
    #[serde(rename = "note")]
    pub id: String,
    pub text: String,
}

/// One answer choice offered by a permission request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestAnswer {
    pub answer: String,
    #[serde(default)]
    pub name: String,
}

impl RequestAnswer {
    /// The harness's name for the answer, or a plain one when it gave none.
    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        answer_label(&self.answer).to_string()
    }
}

/// A plain name for an answer the harness did not name.
pub fn answer_label(answer: &str) -> &'static str {
    match answer {
        "once" => "Allow once",
        "always" => "Always allow",
        "no" => "Refuse",
        "never" => "Never allow",
        "reply" => "Answered",
        _ => "Answer",
    }
}

/// One selectable choice inside a harness question request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestQuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// One question the harness asks the person as part of a `question` request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestQuestion {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub options: Vec<RequestQuestionOption>,
}

/// A permission request on the wire (inside a turn or `request` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestWire {
    #[serde(rename = "request")]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    #[serde(default = "default_other")]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub answers: Vec<RequestAnswer>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub questions: Vec<RequestQuestion>,
    #[serde(default = "default_waiting")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// One message recorded inside a subagent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentMessage {
    pub role: String,
    pub text: String,
}

/// One subagent record on the wire (inside a resumed turn).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentWire {
    #[serde(rename = "subagent")]
    pub id: String,
    #[serde(default = "default_subagent_title")]
    pub title: String,
    #[serde(default = "default_done")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub messages: Vec<SubagentMessage>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub acts: Vec<ActWire>,
}

/// Subagent status payload carried by a live `subagent` event (without
/// re-sending `messages` or `acts`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentEventWire {
    #[serde(rename = "subagent")]
    pub id: String,
    #[serde(default = "default_subagent_title")]
    pub title: String,
    #[serde(default = "default_done")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub messages: Vec<SubagentMessage>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub acts: Vec<ActWire>,
}

/// A queued message on the wire (inside a turn or `queued` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedWire {
    #[serde(rename = "queued")]
    pub id: String,
    pub text: String,
    pub state: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_context"
    )]
    pub context: Option<DesktopContext>,
}

/// A steered message on the wire (inside a turn or `steered` event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteerWire {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_context"
    )]
    pub context: Option<DesktopContext>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub shares: Vec<ShareAudit>,
}

/// One turn on the wire (inside a `resumed` reply).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnWire {
    pub turn: u64,
    pub message: String,
    #[serde(default)]
    pub answer: String,
    #[serde(default = "default_done")]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_lenient_context"
    )]
    pub context: Option<DesktopContext>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub shares: Vec<ShareAudit>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub acts: Vec<ActWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub requests: Vec<RequestWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub share_requests: Vec<ShareRequestWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub notes: Vec<NoteWire>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub subagents: Vec<SubagentWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub steered: Vec<SteerWire>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_lenient_vec"
    )]
    pub queued: Vec<QueuedWire>,
}

/// One subdirectory entry returned by `list-dirs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
}

/// Directory listing returned by `list-dirs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirListing {
    pub path: String,
    pub home: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<DirEntry>,
}

/// One wait that outlasts its turn (ADR 0052, ADR 0058), in a `waits` reply
/// or a `wait` event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitWire {
    /// Lever's ID for it, `w-...`.
    pub wait: String,
    pub thread: String,
    /// What it waits on: `window_opened`, `window_closed`, `process_exited`,
    /// or `time`.
    pub on: String,
    /// What it waits on, in words the person reads.
    pub what: String,
    /// Whether it waits again after its turn starts.
    #[serde(default)]
    pub repeat: bool,
    /// Why it is held, when it is: `stop`, `too-often`, or `passed` (it was
    /// for once, and what it waited for came while a Stop held it: it comes
    /// never, and is kept until it is ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// For a wait on the clock, when it next comes, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<i64>,
    /// When it was set, in seconds since 1970.
    #[serde(default)]
    pub set: i64,
    /// How many turns it has started.
    #[serde(default)]
    pub turns: u64,
    /// Its event came, and its turn starts once the thread is free.
    #[serde(default, skip_serializing_if = "is_false")]
    pub came: bool,
}

/// Full payload of a `resumed` reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumedWire {
    pub thread: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_name: Option<String>,
    #[serde(default)]
    pub started: i64,
    #[serde(default)]
    pub updated: i64,
    #[serde(default)]
    pub working: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, deserialize_with = "deserialize_lenient_vec")]
    pub turns: Vec<TurnWire>,
}

/// Every client-to-Lever request frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum ClientRequest {
    Status,
    Watch,
    List {
        #[serde(default, skip_serializing_if = "is_false")]
        watch: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        archived: bool,
    },
    Resume {
        thread: String,
    },
    Send {
        thread: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shares: Vec<SendShare>,
    },
    Stop {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<u64>,
    },
    StopAll,
    Answer {
        thread: String,
        request: String,
        answer: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        responses: Option<BTreeMap<String, String>>,
    },
    AnswerShare {
        thread: String,
        request: String,
        answer: String,
    },
    Unqueue {
        thread: String,
        queued: String,
    },
    Archive {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
    },
    Delete {
        thread: String,
    },
    /// The person names the thread. The title stays theirs until they ask
    /// for another.
    Rename {
        thread: String,
        title: String,
    },
    /// Have a Model write the thread's title again, from the thread so far.
    RegenerateTitle {
        thread: String,
    },
    /// Show the thread as one the person has not looked at since its last
    /// turn ended.
    MarkUnread {
        thread: String,
    },
    /// The person looked at the thread.
    Seen {
        thread: String,
    },
    /// The thread as Markdown: its title, then each message and its answer.
    Transcript {
        thread: String,
    },
    MakeProject {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    ListDirs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Models {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        refresh: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        include_hidden: bool,
    },
    SetFreeModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        enabled: bool,
    },
    SetModel {
        thread: String,
        model: String,
    },
    Efforts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        model: String,
    },
    SetEffort {
        thread: String,
        effort: Option<String>,
    },
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
    },
    SetMode {
        thread: String,
        mode: String,
    },
    SetDefaultMode {
        mode: String,
    },
    Instances,
    AddInstance {
        instance: HarnessInstanceConfig,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        secrets: BTreeMap<String, SecretValue>,
    },
    UpdateInstance {
        instance: HarnessInstanceConfig,
    },
    RemoveInstance {
        id: String,
    },
    ResetInstance {
        id: String,
    },
    SetInstanceSecret {
        instance: String,
        name: String,
        value: SecretValue,
    },
    RemoveInstanceSecret {
        instance: String,
        name: String,
    },
    CheckInstances {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    SetNewThread {
        new_thread: NewThreadStart,
    },
    SetLastPick {
        last_pick: LastPick,
    },
    SetTitleModel {
        titles: TitleModel,
    },
    Waits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        watch: bool,
    },
    EndWait {
        wait: String,
    },
    /// The shell was given a notification by `app`, for the waits on one
    /// (ADR 0052). Never its text. Lever takes it on the surface socket alone.
    Notified {
        app: String,
    },
    McpListTools {
        auth: String,
    },
    McpCall {
        auth: String,
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        meta_session: Option<String>,
        tool: String,
        #[serde(default)]
        arguments: Value,
    },
}

/// Every Lever-to-client reply frame (`{"reply": ...}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "kebab-case")]
pub enum Reply {
    Ok,
    Error {
        #[serde(default = "default_error_code")]
        code: String,
        #[serde(default = "default_error_message")]
        message: String,
        /// Optional request ID when the error replies to a specific Share card
        /// answer (`answer-share`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
        /// The thread an `archive` or `delete` that was refused asked
        /// about, so a client with another thread open does not take the
        /// refusal to be about that one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
    },
    Status(StatusInfo),
    Activity {
        #[serde(default)]
        working: Vec<String>,
        #[serde(default)]
        waiting: Vec<String>,
    },
    List {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        threads: Vec<ThreadSummary>,
    },
    Resumed(ResumedWire),
    Sent {
        thread: String,
        turn: u64,
    },
    Steered {
        thread: String,
        turn: u64,
    },
    Queued {
        thread: String,
        turn: u64,
        #[serde(default)]
        queued: String,
    },
    Archived {
        thread: String,
        #[serde(default = "default_true")]
        archived: bool,
    },
    Deleted {
        thread: String,
        #[serde(default)]
        warning: Option<String>,
    },
    ProjectMade {
        thread: String,
        cwd: String,
        #[serde(default)]
        created: bool,
    },
    Dirs(DirListing),
    Models(Offer),
    FreeModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        models_chosen: Option<bool>,
    },
    Efforts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        model: String,
        #[serde(default)]
        efforts: Vec<EffortInfo>,
    },
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default)]
        commands: Vec<CommandInfo>,
        #[serde(default = "default_true")]
        known: bool,
    },
    ModelSet {
        thread: String,
        model: String,
    },
    EffortSet {
        thread: String,
        #[serde(default)]
        effort: Option<String>,
    },
    ModeSet {
        thread: String,
        mode: String,
    },
    DefaultMode {
        mode: String,
    },
    Instances(InstancesSnapshot),
    Instance {
        instance: HarnessInstanceStatus,
    },
    NewThread {
        new_thread: NewThreadStart,
    },
    LastPick {
        last_pick: LastPick,
    },
    TitleModel {
        titles: TitleModel,
    },
    Transcript {
        thread: String,
        markdown: String,
    },
    /// A request about a thread in the list (`rename`, `regenerate-title`,
    /// `mark-unread`, `seen`, `transcript`) was refused, and why. It is
    /// apart from `error` so that a client does not take it to be about
    /// the thread it has open or a message it is sending.
    ThreadRefused {
        #[serde(default)]
        thread: String,
        #[serde(default = "default_error_code")]
        code: String,
        #[serde(default = "default_error_message")]
        message: String,
    },
    McpTools {
        #[serde(default)]
        tools: Vec<Value>,
    },
    Waits {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        waits: Vec<WaitWire>,
    },
    McpResult {
        ok: bool,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<McpImageBlock>,
    },
    /// Any unrecognized future reply tag, kept so clients can preserve reply
    /// accounting instead of dropping the connection.
    #[serde(other)]
    Unknown,
}

/// Every Lever-to-client broadcast event frame (`{"event": ...}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
    Activity {
        #[serde(default)]
        working: Vec<String>,
        #[serde(default)]
        waiting: Vec<String>,
    },
    Threads {
        #[serde(default, deserialize_with = "deserialize_lenient_vec")]
        threads: Vec<ThreadSummary>,
        #[serde(default)]
        finished: bool,
    },
    Models(Offer),
    Instances(InstancesSnapshot),
    FreeModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        models_chosen: Option<bool>,
    },
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default)]
        commands: Vec<CommandInfo>,
    },
    Archived {
        thread: String,
        #[serde(default = "default_true")]
        archived: bool,
    },
    Deleted {
        thread: String,
    },
    ThreadUpdated {
        thread: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        harness_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_double_option"
        )]
        effort: Option<Option<String>>,
        /// Whether a turn ended since the person last looked, when that changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unread: Option<bool>,
        /// Whether a Model is writing the title, when that changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        titling: Option<bool>,
    },
    /// A title the person asked a Model for was not written, and why, in
    /// words for the person. To connections that watch the thread list.
    TitleFailed {
        thread: String,
        message: String,
    },
    Message {
        thread: String,
        turn: u64,
        text: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_lenient_context"
        )]
        context: Option<DesktopContext>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
    },
    TurnContext {
        thread: String,
        turn: u64,
        context: DesktopContext,
    },
    TurnShares {
        thread: String,
        turn: u64,
        shares: Vec<ShareAudit>,
    },
    Text {
        thread: String,
        turn: u64,
        text: String,
    },
    Steered {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        steer: SteerWire,
    },
    Queued {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        queued: QueuedWire,
    },
    Act {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        act: ActWire,
    },
    Note {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        note: NoteWire,
    },
    Request {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        request: RequestWire,
    },
    ShareRequest {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        request: ShareRequestWire,
    },
    Subagent {
        thread: String,
        turn: u64,
        #[serde(flatten)]
        subagent: SubagentEventWire,
    },
    SubagentText {
        thread: String,
        turn: u64,
        subagent: String,
        #[serde(default = "default_answer_role")]
        role: String,
        text: String,
    },
    SubagentAct {
        thread: String,
        turn: u64,
        subagent: String,
        #[serde(flatten)]
        act: ActWire,
    },
    Done {
        thread: String,
        turn: u64,
    },
    Stopped {
        thread: String,
        turn: u64,
    },
    Failed {
        thread: String,
        turn: u64,
        #[serde(default = "default_failed_message")]
        message: String,
    },
    Interrupted {
        thread: String,
        turn: u64,
    },
    /// A wait was set, came, was held or lifted, or ended. `state` is
    /// `waiting`, `held`, or `ended`; an ended wait says `why`: `came`,
    /// `ended` (the person or the Agent ended it), or `thread` (its thread
    /// was archived or deleted).
    Wait {
        state: String,
        wait: WaitWire,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
    },
    /// Any unrecognized future broadcast event tag, skipped cleanly by clients.
    #[serde(other)]
    Unknown,
}

/// Any message Lever sends on its surface or person socket: either a reply to
/// a client request or a broadcast event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ServerMessage {
    Reply(Reply),
    Event(Event),
}

impl<'de> Deserialize<'de> for ServerMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = serde_json::Map::<String, Value>::deserialize(deserializer)?;
        if map.contains_key("reply") {
            Reply::deserialize(Value::Object(map))
                .map(Self::Reply)
                .map_err(serde::de::Error::custom)
        } else if map.contains_key("event") {
            Event::deserialize(Value::Object(map))
                .map(Self::Event)
                .map_err(serde::de::Error::custom)
        } else {
            Err(serde::de::Error::custom(
                "expected a Lever message with a \"reply\" or \"event\" field",
            ))
        }
    }
}

impl ServerMessage {
    /// Parses a [`serde_json::Value`] into a typed [`ServerMessage`] without
    /// cloning the JSON tree.
    pub fn try_from_value(value: &Value) -> Result<Self, serde_json::Error> {
        let Some(map) = value.as_object() else {
            return Err(serde::de::Error::custom("expected a JSON object"));
        };
        if map.contains_key("reply") {
            Reply::deserialize(value).map(Self::Reply)
        } else if map.contains_key("event") {
            Event::deserialize(value).map(Self::Event)
        } else {
            Err(serde::de::Error::custom(
                "expected a Lever message with a \"reply\" or \"event\" field",
            ))
        }
    }

    /// Parses a [`serde_json::Value`] into a typed [`ServerMessage`], returning
    /// `None` for malformed messages.
    pub fn from_value(value: &Value) -> Option<Self> {
        Self::try_from_value(value).ok()
    }

    /// Returns `true` if this message had an unrecognized `reply` or `event` tag.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Reply(Reply::Unknown) | Self::Event(Event::Unknown))
    }
}

fn default_true() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_idle() -> String {
    "idle".to_string()
}

fn default_other() -> String {
    "other".to_string()
}

fn default_act_title() -> String {
    "Act".to_string()
}

fn default_subagent_title() -> String {
    "Subagent".to_string()
}

fn default_pending() -> String {
    "pending".to_string()
}

fn default_waiting() -> String {
    "waiting".to_string()
}

fn default_done() -> String {
    "done".to_string()
}

fn default_answer_role() -> String {
    "answer".to_string()
}

fn default_error_code() -> String {
    "error".to_string()
}

fn default_error_message() -> String {
    "The Agent could not carry out that request.".to_string()
}

fn default_failed_message() -> String {
    "The Agent failed to answer.".to_string()
}

/// Distinguishes an absent field (`None`) from an explicit `null` (`Some(None)`)
/// or string (`Some(Some(s))`) in `ThreadUpdated`.
fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

/// Ignores malformed `context` payloads instead of dropping the whole message.
fn deserialize_lenient_context<'de, D>(deserializer: D) -> Result<Option<DesktopContext>, D::Error>
where
    D: Deserializer<'de>,
{
    let val = Option::<Value>::deserialize(deserializer)?;
    Ok(val.and_then(|v| {
        if v.is_null() {
            None
        } else {
            serde_json::from_value(v).ok()
        }
    }))
}

/// Skips malformed array items instead of rejecting the entire payload, and
/// treats `null` or non-array values as an empty list.
fn deserialize_lenient_vec<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let Value::Array(items) = Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| serde_json::from_value(item).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn desktop_window_carries_the_thread_that_opened_it_and_old_json_still_parses() {
        let old: DesktopWindow =
            serde_json::from_value(json!({ "id": "0x1", "app_id": "foot", "title": "~", "workspace": 1 })).unwrap();
        assert_eq!(old.thread, None);
        assert!(!old.in_agent_workspace());
        assert!(serde_json::to_value(&old).unwrap().get("thread").is_none());

        let own: DesktopWindow = serde_json::from_value(
            json!({ "id": "0x7", "app_id": "foot", "title": "build", "workspace": 0, "thread": "t-1" }),
        )
        .unwrap();
        assert_eq!(own.thread.as_deref(), Some("t-1"));
        assert!(own.in_agent_workspace());
        assert_eq!(own.lean().thread.as_deref(), Some("t-1"));
        assert_eq!(serde_json::to_value(&own).unwrap()["thread"], "t-1");
    }

    #[test]
    fn thread_updated_distinguishes_absent_null_and_set_effort() {
        let absent: ServerMessage =
            serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "title": "Hi" })).unwrap();
        assert_eq!(
            absent,
            ServerMessage::Event(Event::ThreadUpdated {
                thread: "t-1".into(),
                title: Some("Hi".into()),
                cwd: None,
                instance: None,
                harness_name: None,
                mode: None,
                model: None,
                effort: None,
                unread: None,
                titling: None,
            })
        );

        let cleared: ServerMessage =
            serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "effort": null })).unwrap();
        assert_eq!(
            cleared,
            ServerMessage::Event(Event::ThreadUpdated {
                thread: "t-1".into(),
                title: None,
                cwd: None,
                instance: None,
                harness_name: None,
                mode: None,
                model: None,
                effort: Some(None),
                unread: None,
                titling: None,
            })
        );

        let set: ServerMessage =
            serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "effort": "high" })).unwrap();
        assert_eq!(
            set,
            ServerMessage::Event(Event::ThreadUpdated {
                thread: "t-1".into(),
                title: None,
                cwd: None,
                instance: None,
                harness_name: None,
                mode: None,
                model: None,
                effort: Some(Some("high".into())),
                unread: None,
                titling: None,
            })
        );
    }

    #[test]
    fn status_reply_accepts_object_partial_object_and_string_harnesses() {
        let full: ServerMessage = serde_json::from_value(json!({
            "reply": "status",
            "version": "0.1.0",
            "harness_started": true,
            "harnesses": [{ "id": "h-1", "name": "OpenCode" }, { "name": "Stub" }, "Bare"],
            "free_hosted_models": false,
            "default_mode": "ask-first"
        }))
        .unwrap();
        let ServerMessage::Reply(Reply::Status(status)) = full else {
            panic!("expected status reply");
        };
        assert_eq!(status.lever_version, "0.1.0");
        assert!(status.models_chosen);
        assert_eq!(
            status.harnesses.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            ["OpenCode", "Stub", "Bare"]
        );
    }

    #[test]
    fn client_request_and_reply_roundtrip() {
        let req = ClientRequest::Send {
            thread: Some("t-1".into()),
            text: "hello".into(),
            cwd: None,
            instance: None,
            mode: Some("plan".into()),
            model: None,
            effort: Some("high".into()),
            shares: Vec::new(),
        };
        let encoded = serde_json::to_value(&req).unwrap();
        assert_eq!(
            encoded,
            json!({ "op": "send", "thread": "t-1", "text": "hello", "mode": "plan", "effort": "high" })
        );
        assert_eq!(serde_json::from_value::<ClientRequest>(encoded).unwrap(), req);

        let share_req = ClientRequest::AnswerShare {
            thread: "t-1".into(),
            request: "sh-1".into(),
            answer: "allowance".into(),
        };
        let encoded_share = serde_json::to_value(&share_req).unwrap();
        assert_eq!(
            encoded_share,
            json!({ "op": "answer-share", "thread": "t-1", "request": "sh-1", "answer": "allowance" })
        );
        assert_eq!(
            serde_json::from_value::<ClientRequest>(encoded_share).unwrap(),
            share_req
        );

        let share_ev = Event::ShareRequest {
            thread: "t-1".into(),
            turn: 1,
            request: ShareRequestWire {
                id: "sh-1".into(),
                kind: "window".into(),
                target: Some("0x5".into()),
                label: Some("Editor — notes.md".into()),
                state: "waiting".into(),
                answer: None,
            },
        };
        let encoded_ev = serde_json::to_value(&share_ev).unwrap();
        assert_eq!(serde_json::from_value::<Event>(encoded_ev).unwrap(), share_ev);

        let turn_shares = Event::TurnShares {
            thread: "t-1".into(),
            turn: 1,
            shares: vec![
                ShareAudit {
                    kind: "clipboard".into(),
                    mime: "text/plain;charset=utf-8".into(),
                    bytes: 42,
                    timestamp: 1700000000,
                    ..Default::default()
                },
                ShareAudit {
                    kind: "window".into(),
                    target: Some("0x5".into()),
                    title: Some("notes.md".into()),
                    app_id: Some("com.crowbaros.Editor".into()),
                    width: Some(1280),
                    height: Some(800),
                    scale: Some(120),
                    mime: "image/png".into(),
                    bytes: 48120,
                    truncated: false,
                    timestamp: 1700000001,
                },
            ],
        };
        let encoded_ts = serde_json::to_value(&turn_shares).unwrap();
        assert_eq!(serde_json::from_value::<Event>(encoded_ts).unwrap(), turn_shares);

        let event = Event::Act {
            thread: "t-1".into(),
            turn: 2,
            act: ActWire {
                id: "act-1".into(),
                kind: "command".into(),
                title: "Run ls".into(),
                state: "done".into(),
                detail: Some("ok".into()),
                at: Some(12),
            },
        };
        let encoded = serde_json::to_value(&event).unwrap();
        assert_eq!(
            encoded,
            json!({
                "event": "act",
                "thread": "t-1",
                "turn": 2,
                "act": "act-1",
                "kind": "command",
                "title": "Run ls",
                "state": "done",
                "detail": "ok",
                "at": 12
            })
        );
        assert_eq!(
            serde_json::from_value::<ServerMessage>(encoded).unwrap(),
            ServerMessage::Event(event)
        );

        // An act kept before Lever marked its place says none.
        let placeless: ActWire = serde_json::from_value(json!({ "act": "act-2", "state": "done" })).unwrap();
        assert_eq!(placeless.at, None);
        assert!(serde_json::to_value(&placeless).unwrap().get("at").is_none());
    }

    #[test]
    fn steer_offset_and_mode_name_helpers() {
        let whole = "Looking. Took it.";
        assert_eq!(steer_offset(whole, 0, 9), 9);
        assert_eq!(steer_offset(whole, 0, 400), whole.len());
        assert_eq!(steer_offset(whole, 12, 9), 12);
        assert_eq!(steer_offset("né", 0, 2), 0);

        let custom = [ModeInfo {
            id: "ask-first".into(),
            name: "Confirm".into(),
        }];
        assert_eq!(mode_name("ask-first", &custom), "Confirm");
        assert_eq!(mode_name("accept-edits", &custom), "Accept edits");
        assert_eq!(mode_name("auto", &custom), "Auto");
        assert_eq!(mode_name("plan", &custom), "Plan");
        assert_eq!(mode_name("full-access", &custom), "Full access");
        assert_eq!(mode_name("other", &custom), "other");
    }

    #[test]
    fn request_questions_and_answer_responses_roundtrip() {
        let req = Event::Request {
            thread: "t-1".into(),
            turn: 2,
            request: RequestWire {
                id: "r-q1".into(),
                act: None,
                subagent: None,
                kind: "question".into(),
                title: "Which framework?".into(),
                detail: Some("Choose one".into()),
                path: None,
                answers: vec![RequestAnswer {
                    answer: "no".into(),
                    name: "Refuse".into(),
                }],
                questions: vec![RequestQuestion {
                    id: "q-1".into(),
                    header: Some("Framework".into()),
                    prompt: "Which framework should we use?".into(),
                    multi_select: false,
                    options: vec![
                        RequestQuestionOption {
                            id: "option-1".into(),
                            label: "Leptos".into(),
                            description: Some("Reactive Rust web UI".into()),
                            preview: Some("```rust\nrsx! { p { \"hi\" } }\n```".into()),
                        },
                        RequestQuestionOption {
                            id: "option-2".into(),
                            label: "Yew".into(),
                            description: None,
                            preview: None,
                        },
                    ],
                }],
                state: "waiting".into(),
                answer: None,
            },
        };
        let encoded = serde_json::to_value(&req).unwrap();
        assert_eq!(encoded["questions"][0]["id"], "q-1");
        assert_eq!(serde_json::from_value::<Event>(encoded).unwrap(), req);

        let ans = ClientRequest::Answer {
            thread: "t-1".into(),
            request: "r-q1".into(),
            answer: "reply".into(),
            responses: Some(BTreeMap::from([("q-1".into(), "Leptos".into())])),
        };
        let encoded_ans = serde_json::to_value(&ans).unwrap();
        assert_eq!(encoded_ans["responses"]["q-1"], "Leptos");
        assert_eq!(serde_json::from_value::<ClientRequest>(encoded_ans).unwrap(), ans);
    }

    #[test]
    fn models_reply_and_event_always_serialize_null_default() {
        let offer = Offer {
            instance: None,
            supported: true,
            models: Vec::new(),
            default_model: None,
            free_hosted_models: false,
            modes: Vec::new(),
            steering: true,
        };
        let reply = serde_json::to_value(Reply::Models(offer.clone())).unwrap();
        assert_eq!(reply["reply"], "models");
        assert!(reply.as_object().unwrap().contains_key("default"));
        assert!(reply["default"].is_null());

        let event = serde_json::to_value(Event::Models(offer)).unwrap();
        assert_eq!(event["event"], "models");
        assert!(event.as_object().unwrap().contains_key("default"));
        assert!(event["default"].is_null());
    }

    #[test]
    fn resumed_tolerates_malformed_sibling_records_and_null_lists() {
        let raw = json!({
            "reply": "resumed",
            "thread": "t-1",
            "turns": [
                { "bad": true },
                {
                    "turn": 1,
                    "message": "hello",
                    "acts": [
                        { "bad_act": 1 },
                        { "act": "a-1", "title": "List", "state": "done" }
                    ],
                    "requests": [
                        "not-an-object",
                        { "request": "r-1", "kind": "command", "title": "ls", "state": "waiting", "answers": [123, { "answer": "once", "name": "Allow once" }] }
                    ],
                    "notes": null,
                    "subagents": [
                        { "broken": true },
                        { "subagent": "s-1", "title": "Worker", "acts": [null, { "act": "sa-1", "title": "Read" }] }
                    ]
                },
                {
                    "turn": 2,
                    "message": "keep turn despite non-array child list",
                    "answer": "preserved",
                    "acts": {}
                }
            ]
        });
        let ServerMessage::Reply(Reply::Resumed(resumed)) = ServerMessage::try_from_value(&raw).unwrap() else {
            panic!("expected resumed reply");
        };
        assert_eq!(resumed.turns.len(), 2);
        let turn = &resumed.turns[0];
        assert_eq!(turn.turn, 1);
        assert_eq!(turn.acts.len(), 1);
        assert_eq!(turn.acts[0].id, "a-1");
        assert_eq!(turn.requests.len(), 1);
        assert_eq!(turn.requests[0].answers.len(), 1);
        assert_eq!(turn.requests[0].answers[0].answer, "once");
        assert!(turn.notes.is_empty());
        assert_eq!(turn.subagents.len(), 1);
        assert_eq!(turn.subagents[0].acts.len(), 1);

        let turn2 = &resumed.turns[1];
        assert_eq!(turn2.turn, 2);
        assert_eq!(turn2.answer, "preserved");
        assert!(turn2.acts.is_empty());
    }

    #[test]
    fn unknown_event_and_reply_decode_as_unknown_variants() {
        let ev: ServerMessage = serde_json::from_str(r#"{"event":"future-event","thread":"t-1","extra":42}"#).unwrap();
        assert_eq!(ev, ServerMessage::Event(Event::Unknown));
        assert!(ev.is_unknown());

        let rep: ServerMessage = serde_json::from_str(r#"{"reply":"future-reply","ok":true}"#).unwrap();
        assert_eq!(rep, ServerMessage::Reply(Reply::Unknown));
        assert!(rep.is_unknown());
    }

    #[test]
    fn desktop_context_parses_legacy_and_enriched_snapshots_and_deltas() {
        let legacy: DesktopContext = serde_json::from_value(json!({
            "workspace": 1,
            "active": { "id": "0x1", "app_id": "foot", "title": "~", "workspace": 1 },
            "locked": false,
            "windows": [
                { "id": "0x1", "app_id": "foot", "title": "~", "workspace": 1 }
            ],
            "displays": [
                { "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }
            ]
        }))
        .unwrap();
        assert_eq!(legacy.pointer_display, None);
        assert_eq!(legacy.delta, None);
        assert_eq!(legacy.windows[0].display, None);
        assert_eq!(legacy.windows[0].mode, None);
        assert_eq!(legacy.windows[0].rect, None);
        assert!(!legacy.windows[0].attention);

        let enriched: DesktopContext = serde_json::from_value(json!({
            "workspace": 2,
            "active": {
                "id": "0x2",
                "app_id": "com.crowbaros.Editor",
                "title": "main.rs",
                "workspace": 2,
                "display": "DP-1",
                "mode": "tiled",
                "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
                "attention": true
            },
            "locked": false,
            "pointer_display": "HDMI-A-1",
            "windows": [
                {
                    "id": "0x2",
                    "app_id": "com.crowbaros.Editor",
                    "title": "main.rs",
                    "workspace": 2,
                    "display": "DP-1",
                    "mode": "tiled",
                    "rect": { "x": 0, "y": 24, "width": 960, "height": 1008 },
                    "attention": true
                }
            ],
            "displays": [
                { "name": "DP-1", "width": 1920, "height": 1080, "x": 0, "y": 0, "scale": 120 }
            ]
        }))
        .unwrap();
        assert_eq!(enriched.pointer_display.as_deref(), Some("HDMI-A-1"));
        assert_eq!(enriched.windows[0].display.as_deref(), Some("DP-1"));
        assert_eq!(enriched.windows[0].mode.as_deref(), Some("tiled"));
        assert_eq!(
            enriched.windows[0].rect,
            Some(WindowRect {
                x: 0,
                y: 24,
                width: 960,
                height: 1008,
            })
        );
        assert!(enriched.windows[0].attention);

        let lean = enriched.lean_baseline();
        assert_eq!(lean.pointer_display, None);
        assert!(lean.displays.is_empty());
        assert_eq!(lean.windows[0].display, None);
        assert_eq!(lean.windows[0].mode, None);
        assert_eq!(lean.windows[0].rect, None);
        assert!(!lean.windows[0].attention);

        let delta_ctx = DesktopContext {
            workspace: 3,
            active: Some(lean.windows[0].clone()),
            locked: false,
            pointer_display: None,
            windows: Vec::new(),
            displays: Vec::new(),
            delta: Some(Box::new(DesktopContextDelta {
                workspace_changed: Some((2, 3)),
                active_changed: true,
                opened: vec![lean.windows[0].clone()],
                closed: Vec::new(),
                moved: vec![MovedWindow {
                    from_workspace: 1,
                    window: lean.windows[0].clone(),
                }],
                retitled: vec![RetitledWindow {
                    previous_title: "old.rs".into(),
                    previous_app_id: None,
                    window: lean.windows[0].clone(),
                }],
            })),
        };
        assert_eq!(delta_ctx.delta.as_ref().unwrap().change_count(), 5);
        let roundtrip: DesktopContext = serde_json::from_value(serde_json::to_value(&delta_ctx).unwrap()).unwrap();
        assert_eq!(roundtrip, delta_ctx);
    }

    #[test]
    fn harness_instance_requests_replies_and_events_roundtrip() {
        let cfg = HarnessInstanceConfig {
            id: "opencode-work".into(),
            kind: HarnessKind::OpenCode,
            name: "OpenCode Work".into(),
            accent: "#49D7E8".into(),
            enabled: true,
            program: "/usr/local/bin/opencode".into(),
            config_dir: Some("/home/alice/.config/opencode-work".into()),
            args: vec!["acp".into()],
            env: BTreeMap::from([("FOO".into(), "bar".into())]),
            sensitive_env: vec!["OPENAI_API_KEY".into()],
            free_hosted_models: false,
            models: InstanceModelsConfig {
                hidden: vec!["old/model".into()],
                starred: vec!["openai/gpt-5".into()],
                order: vec!["openai/gpt-5".into()],
                added: vec![AddedModel {
                    id: "custom/local".into(),
                    name: "Local".into(),
                    provider: Some("custom".into()),
                    provider_name: Some("Custom".into()),
                }],
            },
            watch_paths: Vec::new(),
        };
        let add = ClientRequest::AddInstance {
            instance: cfg.clone(),
            secrets: BTreeMap::new(),
        };
        let encoded_add = serde_json::to_value(&add).unwrap();
        assert_eq!(encoded_add["op"], "add-instance");
        assert!(encoded_add.get("secrets").is_none());
        assert_eq!(serde_json::from_value::<ClientRequest>(encoded_add).unwrap(), add);

        let set_secret = ClientRequest::SetInstanceSecret {
            instance: "opencode-work".into(),
            name: "OPENAI_API_KEY".into(),
            value: SecretValue::new("sk-test-never-print"),
        };
        assert!(!format!("{set_secret:?}").contains("sk-test-never-print"));
        let encoded_set = serde_json::to_value(&set_secret).unwrap();
        assert_eq!(encoded_set["op"], "set-instance-secret");
        assert_eq!(
            serde_json::from_value::<ClientRequest>(encoded_set).unwrap(),
            set_secret
        );

        let remove_secret = ClientRequest::RemoveInstanceSecret {
            instance: "opencode-work".into(),
            name: "OPENAI_API_KEY".into(),
        };
        let encoded_rm = serde_json::to_value(&remove_secret).unwrap();
        assert_eq!(encoded_rm["op"], "remove-instance-secret");
        assert_eq!(
            serde_json::from_value::<ClientRequest>(encoded_rm).unwrap(),
            remove_secret
        );

        let snap = InstancesSnapshot {
            instances: vec![HarnessInstanceStatus {
                config: cfg,
                builtin: false,
                installed: true,
                state: InstanceState::SignedIn,
                version: Some("2.4.1".into()),
                signed_in_as: Some("alice@example.org".into()),
                state_detail: None,
                sensitive_env_set: vec!["OPENAI_API_KEY".into()],
                keyring_locked: false,
            }],
            new_thread: NewThreadStart {
                instance: Some("opencode-work".into()),
                model: Some("openai/gpt-5".into()),
                effort: Some("high".into()),
                mode: Some("ask-first".into()),
            },
            last_pick: LastPick {
                instance: Some("opencode-work".into()),
                model: Some("openai/gpt-5".into()),
                effort: None,
            },
            titles: TitleModel {
                instance: Some("claude-code".into()),
                model: Some("haiku".into()),
            },
            settings_path: Some("/home/alice/.config/crowbaros/lever.json".into()),
            settings_error: None,
        };
        let rep = ServerMessage::Reply(Reply::Instances(snap.clone()));
        let rep_json = serde_json::to_value(&rep).unwrap();
        assert_eq!(rep_json["reply"], "instances");
        assert_eq!(serde_json::from_value::<ServerMessage>(rep_json).unwrap(), rep);

        let ev = ServerMessage::Event(Event::Instances(snap));
        let ev_json = serde_json::to_value(&ev).unwrap();
        assert_eq!(ev_json["event"], "instances");
        assert_eq!(serde_json::from_value::<ServerMessage>(ev_json).unwrap(), ev);
    }

    #[test]
    fn a_refused_archive_or_delete_names_its_thread_and_other_errors_name_none() {
        let refused = Reply::Error {
            code: "no-thread".into(),
            message: "This thread no longer exists.".into(),
            request: None,
            thread: Some("t-2".into()),
        };
        let wire = serde_json::to_value(&refused).unwrap();
        assert_eq!(
            wire,
            json!({
                "reply": "error",
                "code": "no-thread",
                "message": "This thread no longer exists.",
                "thread": "t-2",
            })
        );
        assert_eq!(serde_json::from_value::<Reply>(wire).unwrap(), refused);

        let other = Reply::Error {
            code: "no-thread".into(),
            message: "This thread no longer exists.".into(),
            request: None,
            thread: None,
        };
        let wire = serde_json::to_value(&other).unwrap();
        assert!(wire.get("thread").is_none(), "{wire}");
        assert_eq!(serde_json::from_value::<Reply>(wire).unwrap(), other);
    }

    #[test]
    fn a_threads_title_and_unread_messages_keep_their_wire_names() {
        for (request, op) in [
            (
                ClientRequest::Rename {
                    thread: "t-1".into(),
                    title: "Tidy the notes".into(),
                },
                json!({ "op": "rename", "thread": "t-1", "title": "Tidy the notes" }),
            ),
            (
                ClientRequest::RegenerateTitle { thread: "t-1".into() },
                json!({ "op": "regenerate-title", "thread": "t-1" }),
            ),
            (
                ClientRequest::MarkUnread { thread: "t-1".into() },
                json!({ "op": "mark-unread", "thread": "t-1" }),
            ),
            (
                ClientRequest::Seen { thread: "t-1".into() },
                json!({ "op": "seen", "thread": "t-1" }),
            ),
            (
                ClientRequest::Transcript { thread: "t-1".into() },
                json!({ "op": "transcript", "thread": "t-1" }),
            ),
            (
                ClientRequest::SetTitleModel {
                    titles: TitleModel {
                        instance: Some("claude-code".into()),
                        model: None,
                    },
                },
                json!({ "op": "set-title-model", "titles": { "instance": "claude-code" } }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&request).unwrap(), op);
            assert_eq!(serde_json::from_value::<ClientRequest>(op).unwrap(), request);
        }

        let transcript = json!({ "reply": "transcript", "thread": "t-1", "markdown": "# Tidy the notes\n" });
        assert_eq!(
            serde_json::from_value::<ServerMessage>(transcript).unwrap(),
            ServerMessage::Reply(Reply::Transcript {
                thread: "t-1".into(),
                markdown: "# Tidy the notes\n".into(),
            })
        );

        // A list from a Lever that says neither is a thread read, with no
        // title being written.
        let plain: ThreadSummary = serde_json::from_value(json!({ "thread": "t-1" })).unwrap();
        assert!(!plain.unread && !plain.titling);
        assert!(serde_json::to_value(&plain).unwrap().get("unread").is_none());
        let marked: ThreadSummary =
            serde_json::from_value(json!({ "thread": "t-1", "unread": true, "titling": true })).unwrap();
        assert!(marked.unread && marked.titling);

        let refused = json!({
            "reply": "thread-refused", "thread": "t-1", "code": "no-thread",
            "message": "This thread no longer exists."
        });
        assert_eq!(
            serde_json::from_value::<ServerMessage>(refused).unwrap(),
            ServerMessage::Reply(Reply::ThreadRefused {
                thread: "t-1".into(),
                code: "no-thread".into(),
                message: "This thread no longer exists.".into(),
            })
        );

        let failed = json!({ "event": "title-failed", "thread": "t-1", "message": "No title was written." });
        assert_eq!(
            serde_json::from_value::<ServerMessage>(failed).unwrap(),
            ServerMessage::Event(Event::TitleFailed {
                thread: "t-1".into(),
                message: "No title was written.".into(),
            })
        );

        let written: ServerMessage =
            serde_json::from_value(json!({ "event": "thread-updated", "thread": "t-1", "titling": false })).unwrap();
        let ServerMessage::Event(Event::ThreadUpdated { titling, unread, .. }) = written else {
            panic!("expected a thread-updated event");
        };
        assert_eq!((titling, unread), (Some(false), None));
    }
}

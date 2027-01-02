//! Protocol-agnostic Harness port and domain types.
//!
//! Every harness adapter (ACP in `acp/`, Claude Code in `claude/`, and the
//! tests' in-memory fakes) implements [`Harness`] behind this contract, and is
//! constructed on demand via [`HarnessFactory`]. No harness protocol's wire types, method
//! names, or internal IDs cross this boundary into Lever's service or store.

use crate::mcp::McpServerSpec;
pub use crate::project::copies::{PersonSettings, SettingsAbove, SettingsFiles, texts_in};
use crowbar_protocol::lever::{
    AccessMode, FailureCause, HarnessInstanceConfig, HarnessKind, InstanceState, ProjectCopy, Review, StartFailure,
    TurnOrigin, WaitWire, WriteScope,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::os::fd::{OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub use crate::departing::Departing;

pub(crate) mod task_failure;

pub const STARTING_MODE: &str = "ask-first";
pub(crate) const FULL_ACCESS: &str = "full-access";
pub(crate) const GIVEN: &str = "given:";

pub(crate) fn kept_access(mode: AccessMode, before: AccessMode, now: AccessMode) -> Option<AccessMode> {
    if before.within(now) || mode.within(now) {
        Some(mode)
    } else {
        now.within(mode).then_some(now)
    }
}

/// The person's name for one of Lever's modes.
pub fn mode_name(lever_id: &str) -> Option<&'static str> {
    crowbar_protocol::lever::canonical_mode_name(lever_id).or_else(|| crowbar_protocol::lever::access_label(lever_id))
}

/// Whether `id` is one of Lever's modes.
pub fn is_mode(id: &str) -> bool {
    crowbar_protocol::lever::canonical_mode_name(id).is_some()
        || crowbar_protocol::lever::AccessMode::parse(id).is_some()
}

/// Resolves `program` (expanding `~/` or searching `PATH`) and returns its
/// path if it exists as an executable regular file.
pub fn resolve_executable(program: &str, env: &[(String, String)]) -> Option<PathBuf> {
    let expanded = crowbar_protocol::lever::expand_tilde(program);
    if expanded.components().count() > 1 || expanded.is_absolute() {
        return is_executable_file(&expanded).then_some(expanded);
    }
    let path_var = env
        .iter()
        .rev()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var("PATH").ok())?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(&expanded);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

/// Configuration for a harness Lever can start on demand.
#[derive(Clone)]
pub struct HarnessConfig {
    pub id: String,
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Additional on-disk store paths to watch for sessions started outside
    /// Lever (used by tests or harnesses without built-in default paths).
    pub watch_paths: Vec<PathBuf>,
    pub kind: HarnessKind,
}

impl HarnessConfig {
    pub(crate) fn home_dir(&self) -> PathBuf {
        self.env
            .iter()
            .rev()
            .find(|(k, _)| k == "HOME")
            .map(|(_, v)| PathBuf::from(v))
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    pub(crate) fn command(&self, args: &[String], set: &[(String, String)], remove: &[&str]) -> std::process::Command {
        crate::sys::harness_command(&self.program, args, set, remove)
    }
}

/// Redacts environment variable values so sensitive values from the keyring
/// can never appear in debug output.
impl std::fmt::Debug for HarnessConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let env_keys: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("HarnessConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("program", &self.program)
            .field("args", &self.args)
            .field("env_keys", &env_keys)
            .field("watch_paths", &self.watch_paths)
            .field("kind", &self.kind)
            .finish()
    }
}

pub(crate) const LIMITED_ACCESS: AccessMode = AccessMode {
    writes: WriteScope::ReadOnly,
    review: Review::Never,
    automatic: false,
    network: false,
    exclude_tmp: false,
    exclude_tmpdir: false,
};

#[derive(Clone, Copy)]
pub struct PromptCheck {
    pub turn: u64,
}

#[derive(Clone)]
pub struct LaunchSession {
    pub mode: String,
    pub configured_access: bool,
    pub model: String,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitedSession {
    pub system_copy: bool,
    pub collaborate: bool,
    pub delegates: bool,
    pub access: crowbar_protocol::lever::DelegateAccess,
    pub cwd: String,
    pub model: String,
    pub effort: String,
}

impl LimitedSession {
    pub(crate) fn tools(&self) -> &'static [&'static str] {
        if self.system_copy {
            return crate::mcp::SYSTEM_COPY_TOOLS;
        }
        match (self.delegates, self.collaborate) {
            (true, _) => crate::mcp::LIMITED_TASK_TOOLS,
            (false, true) => crate::mcp::DISCUSSION_TOOLS,
            (false, false) => &[],
        }
    }

    pub(crate) fn has_tools(&self) -> bool {
        !self.tools().is_empty()
    }

    pub(crate) fn accepts_servers(&self, servers: &[McpServerSpec]) -> bool {
        if !self.has_tools() {
            return servers.is_empty();
        }
        let [server] = servers else { return false };
        let [socket, auth, session] = server.env.as_slice() else {
            return false;
        };
        server.name == crate::mcp::MCP_SERVER_NAME
            && server.command.is_absolute()
            && server.args == ["mcp-bridge"]
            && server.action_permissions.is_empty()
            && socket.0 == crate::mcp::ENV_MCP_SOCKET
            && !socket.1.is_empty()
            && auth.0 == crate::mcp::ENV_MCP_AUTH
            && !auth.1.is_empty()
            && session.0 == crate::mcp::ENV_MCP_SESSION
            && !session.1.is_empty()
    }
}

/// Ephemeral, headless, unsaved image-generation session configuration passed
/// when spawning a harness that declares native image generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralImageSession {
    /// Private `0700` staging directory owned by Lever for this single run.
    pub staging_dir: PathBuf,
    /// Output subdirectory inside `staging_dir` where the harness writes the
    /// generated image.
    pub output_dir: PathBuf,
    /// Absolute paths of staged read-only reference images inside `staging_dir`.
    pub reference_paths: Vec<PathBuf>,
}

/// Prompt inputs handed to a harness adapter's native image-generation prompt
/// builder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EphemeralImagePrompt<'a> {
    pub prompt: &'a str,
    pub aspect_ratio: Option<&'a str>,
    pub size: Option<&'a str>,
    pub reference_paths: &'a [PathBuf],
}

/// Static contract for a harness kind's built-in native image generator.
#[derive(Clone, Copy)]
pub struct NativeImageGeneratorSpec {
    /// Product-facing capability label (for example `"image-generator"`).
    pub capability_label: &'static str,
    /// Single native tool name permitted inside the ephemeral session (for
    /// example `"generate_image"` on Antigravity).
    pub native_tool: &'static str,
    /// Verified underlying Model ID passed explicitly to the ephemeral session
    /// (for example `"gemini-4-neon"` on Antigravity).
    pub model: &'static str,
    /// Whether this configured instance and detected CLI version satisfy the
    /// adapter's safety and isolation preconditions for ephemeral image runs.
    pub supports_ephemeral: fn(&HarnessInstanceConfig, Option<&str>) -> bool,
    /// Formats the single-turn prompt sent to the ephemeral session.
    pub build_prompt: fn(&EphemeralImagePrompt<'_>) -> String,
}

/// Where a harness kind takes added instructions, and what a resumed session
/// still has of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructionChannel {
    /// It has no place for them.
    Missing,
    /// Each start of a session has only what it was given then.
    EachStart,
    /// The session's history keeps what it was given before.
    History,
}

/// The guidance files a harness kind is known to read by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuidanceFiles {
    /// It reads the first file of each group that a folder has.
    pub names: &'static [&'static [&'static str]],
    /// It looks no higher than the Git repository around the working folder,
    /// and only in the working folder when there is none.
    pub within_repository: bool,
}

impl GuidanceFiles {
    pub const NONE: Self = Self {
        names: &[],
        within_repository: false,
    };
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GivenInstructions {
    pub text: Option<String>,
    pub changed: bool,
}

pub type InstructionPrefix = Box<dyn FnOnce() -> Result<String, String> + Send>;

/// Per-launch options passed when spawning a harness instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HarnessLaunchOptions {
    pub limited: Option<LimitedSession>,
    pub limited_home: Option<PathBuf>,
    pub image_generation: Option<EphemeralImageSession>,
    pub session_continuation_key: Option<String>,
    pub sensitive_env: Vec<String>,
    /// Whether free hosted Models (when the harness offers them) are enabled.
    pub free_hosted_models: bool,
    pub background_compaction: Option<bool>,
    pub prompt_suggestions: bool,
    /// Shared Lever MCP server specification for harnesses (such as OpenCode)
    /// that configure MCP servers at spawn time rather than per-session ACP.
    pub mcp_server: Option<McpServerSpec>,
    pub shared_mcp_servers: Vec<McpServerSpec>,
    /// Lever thread ID when this harness process serves a single thread.
    pub thread_id: Option<String>,
    /// Optional cgroup v2 directory (`threads/<thread_id>`) into which the
    /// spawned harness process should be placed before `exec`.
    pub cgroup_dir: Option<PathBuf>,
    /// Per-thread Fulcrum Wayland socket path exposed to the harness process
    /// (and everything it starts) as `WAYLAND_DISPLAY`.
    pub wayland_display: Option<PathBuf>,
    /// The process is for a run of Lever's own, such as a title's, and no
    /// thread's: the harness keeps no session of it where it can.
    pub unsaved: bool,
}

/// Error returned when spawning a harness fails, separating cgroup placement
/// failures (which Lever logs and retries without a cgroup) from harness start
/// failures.
#[derive(Debug)]
pub enum HarnessSpawnError {
    Cgroup(std::io::Error),
    /// The harness's program is not there, or cannot be executed.
    Missing(String),
    /// The system had no process, memory or descriptor to spare.
    Resources(String),
    Harness(String),
}

impl std::fmt::Display for HarnessSpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cgroup(err) => write!(f, "control group placement failed: {err}"),
            Self::Missing(msg) | Self::Resources(msg) | Self::Harness(msg) => f.write_str(msg),
        }
    }
}

/// Structured declaration of what a running harness adapter supports.
///
/// Adapters declare these honestly after initialization so Lever offers the
/// person what the harness can do and no more.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HarnessCapabilities {
    /// Whether the harness offers mode switching.
    pub supports_modes: bool,
    /// Whether the harness can steer a message into an active turn.
    pub supports_steering: bool,
    /// Whether the running harness can list sessions live.
    pub supports_list_sessions: bool,
    /// Whether the harness can load/resume an existing native session.
    pub supports_load_session: bool,
    /// Whether the harness can delete a native session from its store.
    pub supports_delete_session: bool,
    /// Whether the harness accepts native image blocks (`ContentBlock::Image`) in prompts.
    pub supports_prompt_images: bool,
    /// Whether the harness accepts native document blocks in prompts.
    pub supports_prompt_documents: bool,
    /// Whether the harness accepts ACP embedded resource blocks (`promptCapabilities.embeddedContext`).
    pub supports_embedded_context: bool,
    /// Whether the harness accepts ACP resource link blocks (`ContentBlock::ResourceLink`).
    pub supports_resource_links: bool,
    /// Whether sending a parent prompt while a subagent has a waiting request
    /// strands that request, requiring Lever to hold prompts until answered.
    pub holds_prompt_during_subagent_request: bool,
    /// Whether the harness begins turns itself and says when each one ends, so
    /// Lever never takes a quiet one as done.
    pub ends_its_own_turns: bool,
}

/// Base64-encoded image block attached to a prompt or steer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptImage {
    pub mime_type: String,
    pub data_base64: String,
}

/// How many pictures one act can hold.
pub const MAX_IMAGES_IN_ACT: usize = 16;

/// A picture the harness says the Agent looked at: the bytes it got, the file
/// it opened, or both. Nothing here is checked or decoded.
#[derive(Clone, PartialEq, Eq)]
pub struct ViewedImage {
    pub path: Option<PathBuf>,
    pub data_base64: Option<String>,
}

impl std::fmt::Debug for ViewedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewedImage")
            .field("has_path", &self.path.is_some())
            .field("data_bytes", &self.data_base64.as_ref().map(String::len))
            .finish()
    }
}

/// Persisted document attachment delivered with a prompt or steer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptDocument {
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub path: PathBuf,
}

/// Attached images and documents passed to a harness on prompt or steer delivery.
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptAttachments<'a> {
    pub images: &'a [PromptImage],
    pub documents: &'a [PromptDocument],
}

/// One Model option offered by a harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    #[serde(default)]
    pub auto_unavailable: bool,
    pub id: String,
    /// The Model's name, without its provider.
    pub name: String,
    /// The provider the harness has this Model from: its ID and its name.
    pub provider: Option<(String, String)>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct EffortTarget {
    pub cwd: String,
    pub model: String,
}

impl EffortTarget {
    pub fn new(cwd: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            cwd: cwd.into(),
            model: model.into(),
        }
    }
}

/// One effort level a harness offers for a session's Model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffortOption {
    pub id: String,
    pub name: String,
}

/// A session's effort selector: the levels of the session's Model and the one
/// it is currently at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortSelector {
    pub options: Vec<EffortOption>,
    pub current: String,
}

impl EffortSelector {
    pub fn offers(&self, effort: &str) -> bool {
        self.options.iter().any(|o| o.id == effort)
    }
}

pub use crowbar_protocol::lever::CommandInfo as HarnessCommand;
pub use crowbar_protocol::lever::{SwitchInfo, Switches};

/// The switches a session has, each on only when `chosen` has it on.
pub(crate) fn with_switches(mut session: Switches, chosen: &Switches) -> Switches {
    for (id, on) in &mut session {
        *on = chosen.get(id) == Some(&true);
    }
    session
}

/// What a typed command does to a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchTo {
    On,
    Off,
    /// The state it is not in.
    Other,
    /// The words after the command say none of these.
    Unclear,
}

/// A message that is a harness's own command for one of its switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedSwitch {
    pub id: &'static str,
    pub to: SwitchTo,
}

impl TypedSwitch {
    pub(crate) fn read(id: &'static str, command: &str, bare: SwitchTo, text: &str) -> Option<Self> {
        let text = text.to_lowercase();
        let mut words = text.split_whitespace();
        if !command.split(' ').all(|word| words.next() == Some(word)) {
            return None;
        }
        let to = match (words.next(), words.next()) {
            (None, _) => bare,
            (Some("on"), None) => SwitchTo::On,
            (Some("off"), None) => SwitchTo::Off,
            _ => SwitchTo::Unclear,
        };
        Some(Self { id, to })
    }

    pub(crate) fn state(self, now: bool) -> Option<bool> {
        match self.to {
            SwitchTo::On => Some(true),
            SwitchTo::Off => Some(false),
            SwitchTo::Other => Some(!now),
            SwitchTo::Unclear => None,
        }
    }
}

/// The Models and modes a harness offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalog {
    /// Whether this harness exposes Model selection (or reported that no
    /// Models are currently available).
    pub supported: bool,
    pub models: Vec<ModelOption>,
    pub efforts: HashMap<String, Vec<EffortOption>>,
    /// The switches each Model has. A Model is left out until its harness
    /// reports them.
    pub switches: HashMap<String, Vec<SwitchInfo>>,
    pub default_model: Option<String>,
    /// Lever's modes the harness offers, in Lever's order.
    pub modes: Vec<String>,
    /// Lever's modes that a policy on this machine forbids the harness.
    pub forbidden: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_source: Option<crowbar_protocol::lever::AccessSource>,
    #[serde(default)]
    pub requires_mode: bool,
}

impl ModelCatalog {
    pub(crate) fn initial_mode(&self) -> Option<&String> {
        self.modes.first().filter(|_| !self.requires_mode)
    }
}

/// How a prompt turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnOutcome {
    Done,
    Stopped,
    Failed(Failure),
}

/// Why a harness did not finish a turn: what it said, and its cause when the
/// adapter can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub prompt_refused: bool,
    pub cause: Option<FailureCause>,
    pub resets_at: Option<i64>,
    /// Set where a start failed for a reason that can pass by itself.
    pub passing: Option<StartFailure>,
    /// Whether the message is Lever's own, with nothing in it that came from
    /// a harness or its provider.
    pub ours: bool,
}

impl Failure {
    pub fn refused_prompt(mut self) -> Self {
        self.prompt_refused = true;
        self
    }

    pub fn new(message: impl Into<Self>, cause: Option<FailureCause>) -> Self {
        Self {
            cause,
            ..message.into()
        }
    }

    pub fn passing(message: impl Into<Self>, reason: StartFailure) -> Self {
        Self {
            passing: Some(reason),
            ..message.into()
        }
    }
}

impl From<HarnessSpawnError> for Failure {
    fn from(err: HarnessSpawnError) -> Self {
        let cause = matches!(err, HarnessSpawnError::Missing(_)).then_some(FailureCause::HarnessMissing);
        let passing = matches!(err, HarnessSpawnError::Resources(_)).then_some(StartFailure::Resources);
        Self {
            passing,
            ..Self::new(err.to_string(), cause)
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            prompt_refused: false,
            cause: None,
            resets_at: None,
            passing: None,
            ours: false,
        }
    }
}

impl From<&String> for Failure {
    fn from(message: &String) -> Self {
        message.clone().into()
    }
}

/// Only Lever's own code holds a message for as long as it runs.
impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Self {
            ours: true,
            ..message.to_owned().into()
        }
    }
}

/// One session reported by a harness's own store or listing command, before
/// Lever maps it to its own `t-...` thread ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalSession {
    pub continuation_key: Option<String>,
    pub harness_session_id: String,
    pub cwd: String,
    /// Folders the harness explicitly records this session moving from.
    pub relocated_from: Vec<String>,
    pub title: Option<String>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    /// The harness's own `updated` stamp, at its full precision: what tells
    /// one version of a session from the next.
    pub stamp: Option<String>,
    /// True when the harness reports this session is a child/subagent session
    /// rather than a top-level thread.
    pub is_subagent: bool,
}

/// One imported act within a turn read from a harness's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedAct {
    pub harness_call_id: String,
    pub kind: String,
    pub title: String,
    pub state: String,
    pub detail: Option<String>,
    /// How much of the turn's answer, in bytes, came before the act.
    pub at: Option<u64>,
}

/// One imported subagent within a turn read from a harness's history.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportedSubagent {
    pub parent: Option<String>,
    pub harness_session_id: String,
    pub title: String,
    pub state: String,
    pub error: Option<String>,
    pub prompt: Option<String>,
    pub answer: String,
    pub acts: Vec<ImportedAct>,
    pub at: Option<u64>,
    pub after_acts: Option<usize>,
}

/// One imported turn read from a harness's history into Lever's record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportedTurn {
    pub reference: Option<String>,
    pub in_progress: bool,
    pub message: String,
    pub answer: String,
    pub acts: Vec<ImportedAct>,
    pub notes: Vec<(String, String)>,
    pub subagents: Vec<ImportedSubagent>,
    pub origin: Option<TurnOrigin>,
}

#[derive(Debug)]
pub struct NativeFork {
    pub session: String,
    pub continuation_key: String,
    pub turns: Vec<ForkTurn>,
    pub known_sessions: Option<Vec<String>>,
}

#[derive(Debug)]
pub struct ForkTurn {
    pub reference: String,
    pub message: String,
    pub answer: String,
}

/// Harness-agnostic history read when opening an externally-started thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionHistory {
    pub title: Option<String>,
    pub turns: Vec<ImportedTurn>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

pub(crate) fn compact_slash_command(text: &str) -> bool {
    let text = text.trim();
    !text.contains(['\n', '\r']) && text.split_whitespace().next() == Some("/compact")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsage {
    pub used: u64,
    pub window: u64,
    pub compact_at: Option<u64>,
}

impl ContextUsage {
    pub(crate) fn description(self) -> String {
        let remaining = self.window.saturating_sub(self.used);
        let usage = format!("{} of {} tokens used · {remaining} left", self.used, self.window);
        match self.compact_at {
            Some(limit) if limit > 0 && limit < self.window => format!("{usage} · auto-compact at {limit}"),
            _ => usage,
        }
    }

    pub(crate) fn below_limit(self) -> bool {
        self.compact_at.is_some_and(|limit| limit > 0 && limit <= self.window) && !self.near_limit()
    }

    pub(crate) fn near_limit(self) -> bool {
        self.compact_at.is_some_and(|limit| {
            limit > 0 && limit <= self.window && u128::from(self.used) * 5 >= u128::from(limit) * 4
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionStatus {
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

impl From<CompactionStatus> for crowbar_protocol::lever::CompactionState {
    fn from(status: CompactionStatus) -> Self {
        match status {
            CompactionStatus::InProgress => Self::InProgress,
            CompactionStatus::Completed => Self::Completed,
            CompactionStatus::Failed => Self::Failed,
            CompactionStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Debug)]
pub struct BackgroundRequest {
    pub turn: u64,
    pub mode: String,
    pub cwd: String,
    pub revision: u64,
}

/// What the harness could establish about a turn it began on its own.
#[derive(Debug, Clone)]
pub enum OwnTurnSource {
    Callback,
    Scheduled,
    Report { turn: u64, reference: String },
}

/// Native sessions and the confirmed turn, if known, of each latest run.
pub type SubagentSessions = HashMap<String, Option<u64>>;

/// The sender identified by the harness at the start of a native call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchSender {
    Session,
    Turn(u64),
    Helper(u64),
    Unknown,
}

/// A call can precede the helper's first update or name it after the run ends.
#[derive(Clone, Debug)]
pub enum LaunchEvent {
    Sent { call: u64, sender: LaunchSender },
    Started { run: u64, calls: Vec<u64> },
    Matched { run: u64, call: u64 },
    UncertainFailure { run: u64, call: u64 },
    Unresolved { run: u64 },
    Finished { call: u64, unresolved: Vec<u64> },
}

/// Ownership captured when a harness reports a launch or explicit resumption.
#[derive(Clone, Copy, Debug, Default)]
pub struct SubagentLaunch {
    pub turn: Option<u64>,
    pub unfollowed: bool,
    pub pending: Option<u64>,
    pub run: Option<u64>,
}

impl SubagentLaunch {
    pub(crate) fn next_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
}

/// Protocol-agnostic events produced by any [`Harness`] adapter for Lever's
/// service layer.
#[derive(Debug, Clone)]
pub enum HarnessEvent {
    AccountChecked {
        request: AccountRequest,
        authenticated: bool,
        signed_in_as: Option<String>,
    },
    PromptSuggestion {
        session_id: String,
        turn: u64,
        text: Option<String>,
    },
    Compaction {
        status: CompactionStatus,
        id: Option<String>,
        session_id: String,
    },
    Usage {
        session_id: String,
        usage: crowbar_protocol::lever::ActivityUsage,
    },
    ContextUsage {
        session_id: String,
        usage: Option<ContextUsage>,
    },
    PromptAccepted {
        thread_id: String,
        turn: u64,
    },
    TurnBound {
        thread_id: String,
        turn: u64,
        reference: String,
    },
    PlanningChanged {
        thread_id: String,
        session_id: String,
        on: bool,
    },
    AccessChanged {
        thread_id: String,
        session_id: Option<String>,
        mode: String,
        configured: String,
        source: Option<crowbar_protocol::lever::AccessSource>,
    },
    AutoUnavailableBeforePrompt {
        thread_id: String,
        turn: u64,
        catalog: ModelCatalog,
    },
    PromptAccessReady {
        thread_id: String,
        session_id: String,
        turn: u64,
    },
    CheckForkDiscard {
        thread_id: String,
        session_id: String,
    },
    SessionDeleted {
        thread_id: String,
        result: Result<(), String>,
    },
    Initialized,
    InitializeFailed {
        failure: Failure,
    },
    /// The Models a session opened in `cwd` was offered, read for that
    /// working directory alone.
    ModelsProbed {
        cwd: String,
        result: Result<ModelCatalog, String>,
    },
    SessionReady {
        thread_id: String,
        session_id: String,
        /// The thread had a session before, and this is not it: the harness
        /// begins with none of the thread's earlier turns.
        afresh: bool,
        catalog: Option<ModelCatalog>,
        current_model: Option<String>,
    },
    SessionFailed {
        thread_id: String,
        turn: u64,
        failure: Failure,
        no_models: bool,
    },
    ModelSet {
        thread_id: String,
        turn: Option<u64>,
        model: String,
        catalog: Option<ModelCatalog>,
    },
    ModelSetFailed {
        thread_id: String,
        turn: Option<u64>,
        message: String,
    },
    CatalogUpdated {
        thread_id: String,
        catalog: Option<ModelCatalog>,
        current_model: Option<String>,
        /// The session's mode changed to this one of Lever's.
        current_mode: Option<String>,
        /// Whether the session's effort selector changed in this update.
        effort_changed: bool,
    },
    /// A session took a thread's mode: for `turn` before its prompt, or,
    /// with none, as the person set it between turns.
    ModeSet {
        thread_id: String,
        turn: Option<u64>,
    },
    ModeSetFailed {
        thread_id: String,
        turn: Option<u64>,
        message: String,
    },
    EffortSet {
        thread_id: String,
        turn: u64,
    },
    EffortSetFailed {
        thread_id: String,
        turn: u64,
        message: String,
    },
    /// A session took a turn's switches before its prompt.
    SwitchesSet {
        thread_id: String,
        turn: u64,
    },
    /// The harness did not put a turn's switches in force, and why, in words
    /// for the person.
    SwitchesSetFailed {
        thread_id: String,
        turn: u64,
        message: String,
    },
    /// A session's switches changed outside
    /// [`Harness::set_session_switches`]. One can come on only when the person
    /// typed a command for it, also one the harness refuses to turn off.
    /// `note` says why the harness turned one off or refused one.
    SwitchesChanged {
        thread_id: String,
        typed: bool,
        note: Option<String>,
    },
    /// The effort levels of a Model, read from a session Lever opened for
    /// that alone. A Model with none has an empty list.
    EffortsProbed {
        target: EffortTarget,
        result: Result<Vec<EffortOption>, String>,
    },
    /// The commands the harness offers: a thread's session's, or with no
    /// thread, those of a session Lever opened to read what the harness
    /// offers.
    Commands {
        thread_id: Option<String>,
        commands: Vec<HarnessCommand>,
    },
    /// The harness asks the person before it acts, or puts a question/plan to them.
    PermissionRequested {
        thread_id: String,
        /// The harness's session ID for the subagent that asked, when a
        /// subagent asked rather than the parent thread.
        harness_subagent_id: Option<String>,
        subagent_title: Option<String>,
        /// Lever's handle for answering it, never shown to anyone.
        handle: u64,
        harness_call_id: String,
        /// The act's kind, when the harness said it.
        kind: Option<String>,
        title: String,
        detail: Option<String>,
        path: Option<String>,
        /// Lever's answers with the harness's names for them.
        answers: Vec<(String, String)>,
        /// Structured questions when `kind == Some("question")`.
        questions: Vec<crowbar_protocol::lever::RequestQuestion>,
    },
    /// The harness withdrew a request it asked.
    PermissionWithdrawn {
        handle: u64,
    },
    /// A subagent of a thread started, changed title, or changed state.
    SubagentUpdated {
        thread_id: String,
        harness_subagent_id: String,
        title: Option<String>,
        state: Option<String>,
        error: Option<String>,
        launch: Option<SubagentLaunch>,
    },
    Launch {
        thread_id: String,
        event: LaunchEvent,
    },
    SubagentOwner {
        thread_id: String,
        pending: u64,
        parent: Option<u64>,
        turn: Option<u64>,
        launchers: HashMap<String, String>,
    },
    LaunchedPrompt {
        thread_id: String,
        run: u64,
        harness_subagent_id: String,
        text: String,
    },
    LauncherRefused {
        thread_id: String,
        call: u64,
        run: Option<u64>,
        parent: Option<String>,
        refused: Option<(String, Option<String>)>,
        harness_call_id: String,
        detail: Option<String>,
    },
    /// A piece of a subagent's prompt or answer message.
    SubagentMessage {
        thread_id: String,
        harness_subagent_id: String,
        title: Option<String>,
        /// `"prompt"` or `"answer"`.
        role: String,
        text: String,
        /// The harness gives this as a new prompt, not as more of the one
        /// before it.
        begins: bool,
    },
    /// An act carried out by a subagent.
    SubagentAct {
        thread_id: String,
        harness_subagent_id: String,
        subagent_title: Option<String>,
        harness_call_id: String,
        kind: Option<String>,
        title: Option<String>,
        state: Option<String>,
        detail: Option<String>,
    },
    TextChunk {
        thread_id: String,
        text: String,
    },
    ThoughtChunk {
        thread_id: String,
        harness_thought_id: Option<String>,
        text: String,
    },
    Act {
        thread_id: String,
        harness_call_id: String,
        is_new: bool,
        kind: Option<String>,
        title: Option<String>,
        state: Option<String>,
        detail: Option<String>,
    },
    CommandProcess {
        thread_id: String,
        harness_call_id: String,
        pid: u32,
    },
    /// The pictures of an act already reported, sent after its `Act` or
    /// `SubagentAct`. It can come before the act is done, and a later one
    /// takes its place. A picture with a path alone counts only on an act
    /// whose kind is `read`.
    ActImages {
        thread_id: String,
        harness_subagent_id: Option<String>,
        harness_call_id: String,
        images: Vec<ViewedImage>,
    },
    /// Files that a thread, or a subagent of it, finished changing.
    FilesEdited {
        thread_id: String,
        paths: Vec<PathBuf>,
    },
    ActOutput {
        thread_id: String,
        harness_call_id: String,
        text: String,
    },
    TitleUpdated {
        thread_id: String,
        title: String,
    },
    /// Something the person should read once in a thread, however often its
    /// harness starts.
    NoteOnce {
        thread_id: String,
        text: String,
    },
    UnknownUpdate {
        thread_id: String,
        raw_json: String,
        plain_text: String,
    },
    PromptFinished {
        thread_id: String,
        turn: u64,
        outcome: TurnOutcome,
    },
    /// The harness began a turn with no prompt from Lever, as when its
    /// background work reports back.
    OwnTurnBegan {
        thread_id: String,
        message: String,
        source: OwnTurnSource,
    },
    /// A turn the harness began ended.
    OwnTurnFinished {
        thread_id: String,
        outcome: TurnOutcome,
    },
    /// The harness answered a message Lever steered into a thread's running
    /// turn: it took it, or it did not, and why, in words for the person.
    SteerAnswered {
        steer: u64,
        taken: Result<(), String>,
    },
    SteerUnconfirmed {
        steer: u64,
        taken: bool,
    },
    SteerUncertain {
        steer: u64,
    },
    /// History of an externally-started session read into Lever's
    /// harness-agnostic [`SessionHistory`] format.
    HistoryLoaded {
        thread_id: String,
        history: SessionHistory,
        catalog: Option<ModelCatalog>,
    },
    /// Reading an externally-started session's history failed (or is unsupported).
    HistoryLoadFailed {
        thread_id: String,
        message: String,
    },
    /// Sessions listed on the already-running harness.
    SessionsListed(Result<Vec<ExternalSession>, String>),
    Exited,
}

/// What a harness process wrote outside its protocol: how many bytes in all,
/// and the last of them.
pub struct OffProtocol {
    pub bytes: u64,
    pub tail: String,
}

/// Where a harness process's writes outside its protocol are kept, to be read
/// once the process has ended.
pub struct OffProtocolTail {
    pub(crate) said: Arc<Mutex<Said>>,
    pub(crate) stderr: Option<OwnedFd>,
}

pub(crate) const SAID_TAIL: usize = 4 * 1024;

#[derive(Default)]
pub(crate) struct Said {
    tail: VecDeque<u8>,
    bytes: u64,
    pub(crate) stop: bool,
}

impl Said {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.bytes += bytes.len() as u64;
        let keep = &bytes[bytes.len().saturating_sub(SAID_TAIL)..];
        let over = (self.tail.len() + keep.len()).saturating_sub(SAID_TAIL);
        self.tail.drain(..over);
        self.tail.extend(keep);
    }
}

impl OffProtocolTail {
    /// What the harness wrote outside its protocol, with what is still in its
    /// standard error read at once and without waiting, or nothing when it
    /// wrote none. The thread that reads its standard error stops.
    pub(crate) fn collect(self) -> Option<OffProtocol> {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(fd) = self.stderr {
            let mut stderr = std::fs::File::from(fd);
            let mut buf = [0u8; 4096];
            loop {
                match std::io::Read::read(&mut stderr, &mut buf) {
                    Ok(0) => break,
                    Ok(n) => said.push(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        }
        said.stop = true;
        let (front, back) = said.tail.as_slices();
        let tail = String::from_utf8_lossy(&[front, back].concat()).trim().to_string();
        (said.bytes > 0).then_some(OffProtocol {
            bytes: said.bytes,
            tail,
        })
    }
}

pub(crate) fn protected_harness_pid(harness: &dyn Harness) -> Option<u32> {
    let pid = harness.pid()?;
    let ended = match harness.start_time() {
        None | Some(0) => crate::sys::pid_is_dead(pid),
        Some(birth) => crate::sys::identity_ended(pid, birth),
    };
    (!ended).then_some(pid)
}

/// Narrow, protocol-agnostic port for a live harness connection driven by
/// Lever's single-threaded `poll(2)` loop.
pub trait Harness {
    fn request_suggestion(&mut self, _turn: u64) {}

    fn cancel_suggestion(&mut self) {}

    fn terminal_command<'a>(&self, _call: &str, _title: Option<&'a str>, _detail: Option<&'a str>) -> Option<&'a str> {
        None
    }

    fn terminal_helper(&self) -> &'static [&'static str] {
        &[]
    }

    /// Whether the process may keep a Model connection open between turns.
    fn keeps_model_connection(&self) -> bool {
        false
    }

    /// OS process ID of the harness child, when backed by a child process.
    fn pid(&self) -> Option<u32>;
    /// Kernel start time (in `/proc/<pid>/stat` ticks) of the harness child,
    /// when backed by an OS process.
    fn start_time(&self) -> Option<u64> {
        None
    }
    /// The process group captured before reaping the child, if available.
    fn group_handle(&self) -> Option<Arc<crate::sys::GroupHandle>> {
        None
    }
    /// Readable file descriptor that tells `poll(2)` when to call `on_readable`.
    fn stdout_fd(&self) -> Option<RawFd>;
    /// Writable file descriptor for `poll(2)` when buffered writes wait to flush.
    fn stdin_fd(&self) -> Option<RawFd>;
    /// Whether outbound bytes wait to be flushed to the harness.
    fn wants_write(&self) -> bool;
    /// Flushes queued outbound bytes. Returns `false` on permanent write failure.
    fn on_writable(&mut self) -> bool;
    /// Reads available protocol traffic and translates it into [`HarnessEvent`]s.
    fn on_readable(&mut self) -> Vec<HarnessEvent>;
    /// Checks the turn requesting a native schedule before the harness can accept it.
    fn read_with_schedule_check(&mut self, _check: &dyn Fn(u64) -> Result<(), String>) -> Vec<HarnessEvent> {
        self.on_readable()
    }
    /// Non-empty when Lever itself is ending this harness due to a protocol fault.
    fn fault(&self) -> Option<&str>;
    /// What the harness process wrote outside its protocol, when it wrote
    /// anything.
    fn off_protocol(&self) -> Option<OffProtocolTail> {
        None
    }
    /// Whether the process has exited and the adapter can finish draining its
    /// input, even when a descendant still holds the output pipe open.
    fn has_exited(&mut self) -> bool {
        false
    }
    /// Ends the harness and every descendant process at once without touching
    /// PIDs in `keep_pids` (other active harnesses).
    fn kill_tree(self: Box<Self>, keep_pids: &[u32]);
    /// Releases the adapter after Lever has finished signalling the processes it owns.
    fn finish_kill(self: Box<Self>, _keep_pids: &[u32]) {}
    /// Flushes eligible pending writes and closes stdin ahead of [`Self::stop`].
    fn prepare_stop(&mut self) {}
    /// Closes the harness's input and returns at once with what has yet to
    /// end, for Lever to see to its end on later wakes.
    fn stop(self: Box<Self>) -> Vec<Departing>;
    /// Harness processes this connection let go of on its own and that have
    /// yet to end.
    fn take_departing(&mut self) -> Vec<Departing> {
        Vec::new()
    }

    /// Whether the harness handshake has completed.
    fn is_initialized(&self) -> bool;
    /// Whether queued in-memory events are immediately ready for `on_readable()`
    /// without waiting on `stdout_fd()` readability.
    fn has_pending_events(&self) -> bool {
        false
    }
    /// Earliest internal deadline the harness needs Lever's loop to wake for.
    fn next_timeout(&self) -> Option<Duration> {
        None
    }
    /// Whether the harness child was placed inside its thread cgroup.
    fn is_in_cgroup(&self) -> bool {
        true
    }
    /// Structured capabilities of this harness connection.
    fn capabilities(&self) -> HarnessCapabilities;

    /// Active harness session ID bound to `thread_id`, if any.
    fn session_for_thread(&self, thread_id: &str) -> Option<&str>;
    /// Lever thread ID bound to `session_id`, if any.
    fn thread_for_session(&self, session_id: &str) -> Option<&str>;
    /// Whether `session_id` is currently being loaded on this harness.
    fn is_loading_session(&self, _session_id: &str) -> bool {
        false
    }
    /// Whether `session_id` is a known subagent/child session.
    fn is_subagent_session(&self, session_id: &str) -> bool;
    /// Session IDs currently owned by this harness (active threads + probes).
    fn own_session_ids(&self) -> Vec<String>;
    /// Parent subagent session ID that launched `child_session_id`, if nested.
    fn launcher_of(&self, child_session_id: &str) -> Option<&str>;
    /// Original turn of a subagent reported after its prompt or root session retired.
    fn retired_turn_of(&self, child_session_id: &str) -> Option<u64>;
    /// Current Model ID of `session_id`, if known.
    fn session_current_model(&self, session_id: &str) -> Option<&str>;
    /// Current Lever mode ID of `session_id`, if known.
    fn session_current_mode(&self, session_id: &str) -> Option<&str>;
    /// Current effort selector of `session_id`, if its Model exposes efforts.
    fn session_effort(&self, session_id: &str) -> Option<&EffortSelector>;
    /// The switches the Model of `session_id` has, each as it was last asked
    /// for and not refused, or `None` until the harness has read which that
    /// Model has.
    fn session_switches(&self, _session_id: &str) -> Option<Switches> {
        Some(Switches::new())
    }

    /// Whether each of those switches is as [`Harness::session_switches`] has
    /// it, whatever the harness has yet to answer. No message goes out before.
    fn switches_settled(&self, _session_id: &str) -> bool {
        true
    }

    fn can_prompt_for_title(&self, _session_id: &str) -> bool {
        true
    }

    fn planning(&self) -> Option<bool> {
        None
    }

    fn is_planning(&self) -> bool {
        self.planning() == Some(true)
    }

    fn bridge_requires_confirmation(&self) -> Option<bool> {
        None
    }

    fn request_call_session<'a>(
        &'a self,
        thread: &str,
        evidence: Option<&'a str>,
        _tool: &str,
        _arguments: &serde_json::Value,
    ) -> Option<&'a str> {
        evidence.or_else(|| self.session_for_thread(thread))
    }

    fn ordinary_read_session<'a>(
        &'a self,
        thread: &str,
        evidence: &'a str,
        arguments: &serde_json::Value,
    ) -> Option<&'a str> {
        if evidence == crate::mcp::OTHER_AGENT && self.requires_session_token() {
            self.session_for_thread(thread)
        } else {
            self.request_call_session(thread, Some(evidence), crate::mcp::TOOL_READ_THREAD, arguments)
        }
    }

    fn task_calls_ready(&self) -> std::task::Poll<bool> {
        std::task::Poll::Ready(true)
    }

    /// Whether every tool call has to carry the token of the thread's current
    /// session.
    fn requires_session_token(&self) -> bool {
        false
    }

    /// A call that only the main session may make came without saying who
    /// made it.
    fn caller_not_named(&mut self) {}

    /// Why the main session cannot be told from its helpers, if it cannot.
    fn callers_unknown(&self) -> Option<&'static str> {
        None
    }

    /// Adapters that identify individual calls must reserve each one once.
    /// The default relies on a main session ID checked by `task_call_current`.
    fn claim_task_call(
        &mut self,
        _evidence: &str,
        _tool: &str,
        _arguments: &serde_json::Value,
        _has_token: bool,
    ) -> bool {
        true
    }

    fn task_call_current(&self, session: &str, evidence: &str) -> bool {
        session == evidence
    }

    fn begin_background_request(&mut self, _request: BackgroundRequest) {}

    fn revoke_background_request(&mut self, _turn: Option<u64>) {}

    fn reporting_request(&self) -> Option<&BackgroundRequest> {
        None
    }

    fn session_continuation_key(&self) -> Option<&str> {
        None
    }

    /// Backing store identity for this harness process, if known.
    fn store_identity(&self) -> Option<&str> {
        None
    }

    fn session_process_cwd(&self) -> Option<PathBuf> {
        None
    }

    fn opening_session(&self) -> bool {
        false
    }

    fn allows_fresh_fallback(&self) -> bool {
        true
    }

    fn prepare_access(&mut self, _mode: &str, _launch: Option<LaunchSession>) {}

    /// Names a delegate's copy, before a session or a catalog probe there. A
    /// harness that keeps settings of the person's own for a folder by its
    /// path treats the copy as it treats the folders it came from.
    fn prepare_copy(&mut self, _copy: &ProjectCopy) {}

    fn prepare_fork(&mut self, _history: Option<NativeFork>) {}

    fn instruction_prefix(&self, _cwd: &str) -> Option<InstructionPrefix> {
        None
    }

    fn prepare_instructions(&mut self, _given: GivenInstructions) -> Result<(), String> {
        Ok(())
    }

    /// Whether the running process would give a session it opens in `cwd`
    /// other instructions than `text`, whatever it is prepared with now.
    fn keeps_other_instructions(&self, _cwd: &str, _text: Option<&str>) -> bool {
        false
    }

    fn forked_session(&self, _session: &str) -> bool {
        false
    }

    /// Whether `a` and `b` name the same harness session ID.
    fn same_session_id(&self, a: &str, b: &str) -> bool {
        a == b
    }

    /// Whether a session-creating open is in flight whose session ID is not yet known.
    fn has_unresolved_session_open(&self) -> bool {
        false
    }

    /// Unused forked session ID waiting for Lever's approval before archival, if any.
    fn pending_fork_discard(&self) -> Option<&str> {
        None
    }

    /// All unarchived forked session IDs held by this harness that may still need deferred archival.
    fn pending_fork_discards(&self) -> Vec<String> {
        self.pending_fork_discard().into_iter().map(str::to_string).collect()
    }

    /// Unarchived forked session IDs that a graceful [`Self::stop`] will not deliver.
    fn pending_fork_discards_on_stop(&self) -> Vec<String> {
        self.pending_fork_discards()
    }

    /// Clears deferred or abandoned fork discard candidates after Lever parks them for another slot.
    fn clear_deferred_fork_discards(&mut self) {}

    /// Drains abandoned fork-archive session IDs collected after failed or timed-out archive attempts.
    fn take_abandoned_fork_archives(&mut self) -> Vec<String> {
        Vec::new()
    }

    /// Approves or refuses archival of a pending unused forked session.
    fn resolve_fork_discard(&mut self, _session_id: &str, _allowed: bool) {}

    /// Queues archival of an unused orphaned session on this harness, returning whether queued.
    fn archive_orphan_session(&mut self, _session_id: &str) -> bool {
        false
    }

    /// Whether the harness works in a turn it began itself, which it will end.
    fn runs_own_turn(&self) -> bool {
        false
    }

    /// Supplies the recorded turn number for work launched in a report or scheduled run.
    fn own_turn_recorded(&mut self, _turn: u64) {}

    /// Whether a session report or scheduled run is arriving before the harness begins its turn.
    fn starting_own_turn(&self) -> bool {
        false
    }

    /// When a background completion first suggested a report that might never begin.
    fn own_turn_announced(&self) -> Option<std::time::Instant> {
        None
    }

    /// Tells the harness to stop a turn it began itself that Lever no longer
    /// shows. Nothing more of that turn is reported.
    fn abandon_own_turn(&mut self, _session_id: &str) {}

    /// When such a turn was told to stop, until the harness ends it.
    fn own_turn_abandoned(&self) -> Option<std::time::Instant> {
        None
    }

    /// Work scheduled in this process. Ending its wait ends the process.
    fn session_wait(&self) -> Option<Arc<WaitWire>> {
        None
    }

    /// Whether a Stop must end this process to cancel scheduled work,
    /// including a call that could still set a wait.
    fn scheduling(&self) -> bool {
        self.session_wait().is_some()
    }

    /// A session that would restore scheduled jobs in another process.
    fn scheduled_session(&self) -> Option<&str> {
        None
    }

    fn retiring_after_move(&mut self) {}

    /// Release any scheduler hooks after the session has been recorded.
    fn schedule_recorded(&mut self, _visible: &dyn Fn(&str) -> bool) {}

    /// Whether work the harness left running between turns still runs in its
    /// process, such as a background command.
    fn has_background_work(&self) -> bool {
        false
    }

    /// When the session last switched between running background tasks and having none.
    fn background_work_changed_at(&self) -> Option<std::time::Instant> {
        None
    }

    /// Whether a background session archival request is currently in flight.
    fn has_background_archive(&self) -> bool {
        false
    }

    fn prepare_prompt_access(&mut self, _check: PromptCheck) -> std::task::Poll<()> {
        std::task::Poll::Ready(())
    }

    /// Ensures `thread_id` has a live harness session (resuming `existing_session_id`
    /// when supported and free, or creating a fresh one).
    fn ensure_session(
        &mut self,
        thread_id: &str,
        turn: u64,
        cwd: &str,
        existing_session_id: Option<&str>,
        mcp_servers: &[McpServerSpec],
    );
    /// Loads an externally-started session's history into [`HarnessEvent::HistoryLoaded`].
    fn load_session_history(
        &mut self,
        thread_id: &str,
        session_id: &str,
        cwd: &str,
        mcp_servers: &[McpServerSpec],
    ) -> bool;
    /// Requests deletion of `session_id` from the harness's own store.
    fn delete_session(&mut self, thread_id: &str, session_id: &str) -> bool;
    /// Detaches `thread_id`'s current root session (e.g., on a project move),
    /// keeping it retired for late subagent routing.
    fn detach_session(&mut self, thread_id: &str, retired_turn: Option<u64>);
    /// Forgets all session bindings for `thread_id` (e.g., on thread deletion).
    fn forget_session(&mut self, thread_id: &str);

    /// Sends a person's prompt turn to `session_id`.
    fn send_prompt(
        &mut self,
        thread_id: &str,
        turn: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: PromptAttachments<'_>,
        text: &str,
    );
    /// Whether `session_id` can accept a steering request right now. Checked
    /// before Lever commits a steering reservation to SQLite so an adapter
    /// decline needs no post-commit fallback write and a failed commit never
    /// dispatches a steer to the harness.
    fn can_steer(&self, _session_id: &str) -> bool {
        self.capabilities().supports_steering
    }
    /// Whether a missing reply leaves delivery unknown and rules out resending.
    fn requires_steer_confirmation(&self) -> bool {
        false
    }
    /// Steers a message into the running turn of `session_id`. Callers check
    /// [`Self::can_steer`] and commit the steering reservation first.
    fn steer(
        &mut self,
        thread_id: &str,
        steer: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: PromptAttachments<'_>,
        text: &str,
    );
    /// Asks the harness to move what its session waits on to the background,
    /// where it runs on, so that the message just sent is read soon. It never
    /// ends work, and does nothing where the harness has no such request.
    fn hurry_message(&mut self) {}
    /// Asks the harness to end the command of a call that
    /// [`Self::hurry_message`] moved.
    fn stop_moved_command(&mut self, _harness_call_id: &str) {}
    /// Interrupts the given prompt, or the harness's own turn when no prompt is named.
    fn cancel_prompt(&mut self, session_id: &str, _turn: Option<u64>) {
        self.cancel_session(session_id);
    }
    fn subagent_controls(&self, _session_id: &str) -> Option<crowbar_protocol::lever::SubagentControls> {
        None
    }
    fn stop_subagent(&mut self, _session_id: &str) -> bool {
        false
    }
    fn steer_subagent(&mut self, _session_id: &str, _steer: u64, _text: &str) -> bool {
        false
    }
    /// Requests cancellation of an active turn or subagent session.
    fn cancel_session(&mut self, session_id: &str);
    /// Answers (or withdraws with `None`) a waiting permission request.
    fn answer_permission(&mut self, handle: u64, answer: Option<&str>) -> bool;
    fn decline_tool_permission(&mut self, handle: u64, _reason: &str) {
        self.answer_permission(handle, None);
    }
    /// Whether `mode` covers this waiting permission request, so that Lever
    /// may answer it with its one-time allow choice. Lever checks that the
    /// thread is in `mode`.
    fn mode_covers_request(&self, _handle: u64, _mode: &str) -> bool {
        false
    }
    /// Answers a structured `question` request with keyed responses.
    fn answer_question(&mut self, _handle: u64, _responses: &std::collections::BTreeMap<String, String>) -> bool {
        false
    }

    /// Whether a Model catalog probe is currently in flight.
    fn probing_models(&self) -> bool;
    /// Opens a short-lived probe session in `cwd` to read the Models, modes,
    /// and commands offered there.
    fn probe_models(&mut self, cwd: &str);
    /// Opens a short-lived probe session to read effort levels for `model`.
    fn probe_efforts(&mut self, cwd: &str, model: &str);
    /// Drains newly opened probe session IDs so discovery ignores them.
    fn take_new_probe_sessions(&mut self) -> Vec<String>;
    /// Sets `session_id`'s Model.
    fn set_session_model(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, model: &str);
    /// Sets `session_id`'s Lever mode.
    fn set_session_mode(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, mode: &str);
    /// Sets `session_id`'s effort level.
    fn set_session_effort(&mut self, thread_id: &str, turn: u64, session_id: &str, effort: &str);
    /// Puts `switches` in force in `session_id`, and answers with
    /// [`HarnessEvent::SwitchesSet`] or [`HarnessEvent::SwitchesSetFailed`].
    /// Its effort and the switches left out stay as they are.
    fn set_session_switches(&mut self, thread_id: &str, turn: u64, _session_id: &str, _switches: &Switches) {
        debug_assert!(false, "{thread_id} turn {turn}: this harness reports no switches");
    }

    /// Whether a live session listing is currently in flight.
    fn is_listing_sessions(&self) -> bool;
    /// Abandons an unanswered live session listing.
    fn abandon_list_sessions(&mut self);
    /// Starts a live session listing on the running harness.
    fn list_sessions(&mut self) -> bool;

    /// Gives the Models Lever knows by the time a session starts, so that a
    /// resumed one can be listed under the ID the others know it by.
    fn remember_models(&mut self, _models: Vec<ModelOption>) {}

    /// Seeds previously recorded tool call IDs for redaction after restart.
    fn remember_tool_ids(&mut self, thread_id: &str, ids: Vec<String>);

    fn needs_turn_references(&self) -> bool {
        false
    }

    /// Restores opaque turn references. Missing history cannot prove freshness.
    fn remember_turn_references(&mut self, _references: Option<Vec<String>>) {}

    /// Restores each recorded subagent session and the turn that last launched it.
    fn remember_subagents(&mut self, thread_id: &str, sessions: SubagentSessions);
}

/// When Lever asks a Model to write a new thread's first title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstTitleTiming {
    /// The harness writes its own session titles; Lever does not ask.
    HarnessOwned,
    /// Ask as soon as the thread's first message is sent.
    OnFirstMessage,
    /// Ask when the first turn ends done if the harness did not set a title.
    OnFirstTurnDoneIfUntitled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountIdentity {
    pub store: String,
    pub continuation_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct AccountRequest(u64);

impl AccountRequest {
    pub fn start() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Outcome of a live account and version probe run by a harness adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountProbe {
    pub request: AccountRequest,
    pub answer: Option<AccountAnswer>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountAnswer {
    pub identity: Option<AccountIdentity>,
    pub authenticated: bool,
    pub signed_in_as: Option<String>,
}

pub(crate) struct AccessFolder {
    pub folder: String,
    pub source: String,
}

pub(crate) struct AccessTarget {
    pub config: HarnessConfig,
    pub folders: Vec<AccessFolder>,
}

pub(crate) struct AccessProjection {
    pub configured: AccessMode,
    pub inherited: AccessMode,
    pub after: String,
}

impl AccessProjection {
    pub(crate) fn preserves(&self, mode: AccessMode, baseline: AccessMode) -> bool {
        let current = if baseline == AccessMode::AUTO {
            self.inherited
        } else {
            self.configured
        };
        kept_access(mode, baseline, current) == Some(mode)
    }
}

pub(crate) type AccessBaselines = HashMap<String, HashMap<String, AccessProjection>>;
pub(crate) type AccessReply = Result<crowbar_protocol::lever::InstanceAccess, &'static str>;
pub(crate) type InstanceAccessResult = Result<(AccessReply, Option<AccessBaselines>), &'static str>;

/// Zero-subprocess local sign-in detector for a harness kind.
pub type LocalSignInDetector = fn(&[(String, String)], &[String]) -> Option<Option<String>>;
/// Live subprocess account and version prober for a harness kind.
pub type AccountProber = fn(&Path, &HarnessInstanceConfig, &[(String, String)], Duration) -> Option<AccountProbe>;
/// Spawns a live [`Harness`] process for a configured instance of a kind.
pub type HarnessSpawner = fn(&HarnessConfig, HarnessLaunchOptions) -> Result<Box<dyn Harness>, HarnessSpawnError>;
/// Resolves the skills directory for a configured instance of a kind, given
/// the instance configuration, the person's home directory, and their XDG
/// config directory.
pub type SkillsDirResolver = fn(&HarnessInstanceConfig, &Path, &Path) -> Option<PathBuf>;
/// Resolves the continuation key identifying the backing session store for a
/// configured instance of a kind, given the instance configuration and the
/// person's fallback home directory.
pub type ContinuationKeyResolver = fn(&HarnessInstanceConfig, &Path) -> String;

/// Canonicalizes `path` as far as the filesystem allows without requiring the
/// final path or intermediate directories to exist yet.
///
/// Resolves symlinks along existing prefixes and dangling symlink targets up to
/// a bounded link depth, and lexically normalizes `.` and `..` components.
/// Intended for identity comparisons such as continuation keys; callers must
/// not substitute its result for literal paths passed to child processes.
pub fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }

    const MAX_LINKS: usize = 40;

    enum Step {
        Prefix(OsString),
        Root,
        Parent,
        Normal(OsString),
    }

    fn push_components(target: &Path, into: &mut Vec<Step>) {
        for comp in target.components() {
            match comp {
                Component::Prefix(prefix) => into.push(Step::Prefix(prefix.as_os_str().to_os_string())),
                Component::RootDir => into.push(Step::Root),
                Component::CurDir => {}
                Component::ParentDir => into.push(Step::Parent),
                Component::Normal(seg) => into.push(Step::Normal(seg.to_os_string())),
            }
        }
    }

    let mut initial = Vec::new();
    push_components(path, &mut initial);
    let mut queue: VecDeque<Step> = initial.into();
    let mut out = PathBuf::new();
    let mut links = 0usize;

    while let Some(step) = queue.pop_front() {
        match step {
            Step::Prefix(prefix) => out.push(prefix),
            Step::Root => out.push(Path::new("/")),
            Step::Parent => match out.components().next_back() {
                None | Some(Component::ParentDir) => out.push(".."),
                Some(Component::RootDir | Component::Prefix(_)) => {}
                Some(Component::Normal(_) | Component::CurDir) => {
                    out.pop();
                }
            },
            Step::Normal(seg) => {
                out.push(&seg);
                if links < MAX_LINKS
                    && let Ok(target) = std::fs::read_link(&out)
                {
                    links += 1;
                    out.pop();
                    if target.is_absolute() {
                        out.clear();
                    }
                    let mut expanded = Vec::new();
                    push_components(&target, &mut expanded);
                    for next in expanded.into_iter().rev() {
                        queue.push_front(next);
                    }
                }
            }
        }
    }

    std::fs::canonicalize(&out).unwrap_or_else(|_| crate::sys::normalize_lexical(&out))
}

/// Resolves the effective home directory for `instance`: an explicit absolute
/// `HOME` in `instance.env`, falling back to `home_dir`.
pub(crate) fn instance_home_dir<'a>(
    instance: &HarnessInstanceConfig,
    home_dir: &'a Path,
) -> std::borrow::Cow<'a, Path> {
    if let Some(raw) = instance.env.get("HOME").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let candidate = PathBuf::from(raw);
        if candidate.is_absolute() {
            return std::borrow::Cow::Owned(candidate);
        }
    }
    std::borrow::Cow::Borrowed(home_dir)
}

/// Resolves an instance's explicit configuration directory with the same
/// precedence as [`HarnessInstanceConfig::effective_env`]: an explicit
/// `env_key` in `instance.env` wins over `instance.config_dir`, expanding a
/// leading `~` against `home_dir`.
pub(crate) fn instance_config_dir(
    instance: &HarnessInstanceConfig,
    env_key: Option<&str>,
    home_dir: &Path,
) -> Option<PathBuf> {
    let effective_home = instance_home_dir(instance, home_dir);
    let home = Some(effective_home.as_os_str());
    if let Some(key) = env_key
        && let Some(dir) = instance.env.get(key).map(|s| s.trim()).filter(|s| !s.is_empty())
    {
        return Some(crowbar_protocol::lever::expand_tilde_from(dir, home));
    }
    if let Some(dir) = instance.config_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return Some(crowbar_protocol::lever::expand_tilde_from(dir, home));
    }
    None
}

/// Static description of one harness kind, owned by its adapter module.
pub struct HarnessKindSpec {
    pub identifies_task_caller: bool,
    pub limited_efforts: &'static [&'static str],
    /// Default accent colour (`#RRGGBB`) for instances of this kind.
    pub default_accent: &'static str,
    /// Fixed built-in instance ID, if this kind ships a built-in instance.
    pub builtin_id: Option<&'static str>,
    pub allow_builtin_suffix: bool,
    /// Builder for the built-in instance configuration, if any.
    pub builtin_instance: Option<fn() -> HarnessInstanceConfig>,
    /// Whether added (non-built-in) instances get an isolated default config folder.
    pub isolates_added_config_dir: bool,
    /// Whether instances of this kind offer free hosted Models.
    pub supports_free_hosted_models: bool,
    /// Whether an instance counts as not signed in until a check finds a sign-in.
    /// Without it an instance is `Ready` until a check says otherwise.
    pub tracks_signin: bool,
    /// Whether seeing non-empty provider Models from a live session implies sign-in.
    pub live_models_imply_signin: bool,
    /// Minimum supported `(major, minor, patch)` version, if enforced.
    pub min_version: Option<(u64, u64, u64)>,
    pub version_args: fn(&HarnessInstanceConfig) -> Option<&[String]>,
    /// Environment variables removed from the inherited environment during `--version` probes.
    pub version_probe_scrub_inherited_env: &'static [&'static str],
    /// Subset of `version_probe_scrub_inherited_env` kept when explicitly set in instance config.
    pub version_probe_keep_configured_env: &'static [&'static str],
    /// Environment variables whose presence in the keyring implies sign-in.
    pub signin_env_vars: &'static [&'static str],
    /// Zero-subprocess local sign-in check reading disk state and env vars.
    pub detect_local_signin: LocalSignInDetector,
    /// Optional live subprocess probe for sign-in identity and version.
    pub probe_account: Option<AccountProber>,
    pub account_probe_needs_keyring: bool,
    /// Whether the program keeps its sign-in in the person's keyring, so that
    /// `probe_account` runs only while the keyring is unlocked.
    pub signin_in_keyring: bool,
    /// Small Model ID preferred by this kind when writing thread titles, if known.
    pub small_title_model: Option<&'static str>,
    /// When Lever asks a Model for a new thread's first title.
    pub first_title_timing: FirstTitleTiming,
    /// Spawns a live [`Harness`] process for a configured instance of this kind.
    pub spawn: HarnessSpawner,
    /// Removes what an earlier Lever left behind for this kind, run once at
    /// Lever's start, or `None` when the kind leaves nothing.
    pub sweep_at_start: Option<fn()>,
    /// Resolves the skills directory for a configured instance of this kind.
    pub skills_dir: SkillsDirResolver,
    /// Other folders in its home where this kind was seen to read skills.
    pub also_reads_skills: &'static [&'static str],
    pub instructions: InstructionChannel,
    pub guidance_files: GuidanceFiles,
    pub settings_files: SettingsFiles,
    /// Names the places where a configured harness of this kind keeps settings
    /// of the person's own that hold in every folder.
    pub person_settings: fn(&HarnessConfig) -> PersonSettings,
    /// Environment variables that decide what `person_settings` finds.
    pub person_settings_variables: &'static [&'static str],
    /// Resolves the continuation key identifying this instance's backing session store.
    pub continuation_key: ContinuationKeyResolver,
    /// Canonical Lever modes this harness kind is known to offer before live probing.
    pub known_modes: &'static [&'static str],
    pub default_mode: &'static str,
    /// Whether the Models this kind offers, and its default, depend on the
    /// working directory a session opens in.
    pub models_follow_cwd: bool,
    /// Reads a message as this harness's command for a switch, or `None` when
    /// its Models have no switches.
    pub typed_switch: Option<fn(&str) -> Option<TypedSwitch>>,
    /// Native image-generation capability declared by this harness kind, when
    /// supported for ephemeral headless runs and in-thread deferral.
    pub native_image_generator: Option<NativeImageGeneratorSpec>,
}

impl HarnessKindSpec {
    /// Readiness state of an enabled, installed instance whose sign-in Lever
    /// has not checked or could not learn.
    pub const fn unknown_signin_state(&self) -> InstanceState {
        if self.tracks_signin {
            InstanceState::NotSignedIn
        } else {
            InstanceState::Ready
        }
    }

    /// Where the person keeps their own settings of the harness in `config`.
    pub fn person_settings(&self, config: &HarnessConfig) -> PersonSettings {
        (self.person_settings)(config)
    }

    /// Computes the continuation key for `instance` using `home_dir` as the
    /// fallback home directory.
    pub fn continuation_key(&self, instance: &HarnessInstanceConfig, home_dir: &Path) -> String {
        (self.continuation_key)(instance, home_dir)
    }
}

/// Factory port that spawns a [`Harness`] instance on demand.
///
/// Production code wires protocol adapters (ACP today, Codex and Claude Code
/// next); tests inject an in-memory fake factory for fast in-process testing.
pub trait HarnessFactory {
    #[cfg(any(test, feature = "test-support"))]
    fn isolate_stores_for_test(&self) -> bool {
        true
    }

    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_typed_switch_reads_the_same_in_any_letter_case_and_spacing() {
        let mixed = |text: &str| text.replace('a', "A").replace('o', "O");
        let cases = [str::to_owned, str::to_uppercase, mixed];
        for (command, bare) in [("/fast", SwitchTo::Other), ("/effort ultracode", SwitchTo::On)] {
            for (rest, to) in [
                ("", bare),
                ("on", SwitchTo::On),
                ("off", SwitchTo::Off),
                ("on now", SwitchTo::Unclear),
                ("yes", SwitchTo::Unclear),
            ] {
                for gap in [" ", "\t", "\n", "  "] {
                    for text in cases.map(|case| case(&format!(" {command} {rest} ")).replace(' ', gap)) {
                        let read = TypedSwitch::read("id", command, bare, &text);
                        assert_eq!(read, Some(TypedSwitch { id: "id", to }), "{text:?}");
                    }
                }
            }
            for other in [
                "",
                "fast on",
                "/faster",
                "/effort",
                "/effort high",
                "/effort high ultracode",
                "/plan on",
            ] {
                assert_eq!(TypedSwitch::read("id", command, bare, other), None, "{other}");
            }
        }
    }

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "crowbar-lever-{label}-{}-{}",
                std::process::id(),
                crate::sys::random_hex(6)
            ));
            std::fs::create_dir_all(&path).expect("create test dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn harness_config_debug_never_exposes_env_values() {
        let cfg = HarnessConfig {
            id: "claude".into(),
            name: "Claude".into(),
            program: "claude".into(),
            args: Vec::new(),
            env: vec![("ANTHROPIC_API_KEY".into(), "sk-ant-super-secret".into())],
            watch_paths: Vec::new(),
            kind: HarnessKind::ClaudeCode,
        };
        let rendered = format!("{cfg:?}");
        assert!(rendered.contains("ANTHROPIC_API_KEY"));
        assert!(!rendered.contains("sk-ant-super-secret"));
    }

    #[test]
    fn canonicalize_best_effort_resolves_symlinks_and_nonexistent_tails() {
        let dir = TestDir::new("canon");
        let real_root = std::fs::canonicalize(dir.path()).expect("canonical root");
        let real_target = real_root.join("real-target");
        std::fs::create_dir_all(&real_target).expect("create real target");

        let link_dir = real_root.join("link-dir");
        symlink(&real_target, &link_dir).expect("symlink dir");

        assert_eq!(canonicalize_best_effort(&link_dir), real_target);
        assert_eq!(
            canonicalize_best_effort(&link_dir.join("missing/./sub/../leaf.db")),
            real_target.join("missing/leaf.db")
        );

        let dangling_abs = real_root.join("dangling-abs");
        symlink(real_target.join("future/opencode.db"), &dangling_abs).expect("dangling abs symlink");
        assert_eq!(
            canonicalize_best_effort(&dangling_abs),
            real_target.join("future/opencode.db")
        );

        let nested_real = real_target.join("nested");
        std::fs::create_dir_all(&nested_real).expect("create nested");
        let dangling_rel = nested_real.join("dangling-rel");
        symlink("../sibling/file.db", &dangling_rel).expect("dangling rel symlink");
        assert_eq!(
            canonicalize_best_effort(&link_dir.join("nested/dangling-rel")),
            real_target.join("sibling/file.db")
        );

        let deep_target = real_root.join("a/b");
        std::fs::create_dir_all(&deep_target).expect("create a/b");
        let via_link = real_root.join("jump");
        symlink(&deep_target, &via_link).expect("symlink jump");
        assert_eq!(
            canonicalize_best_effort(&via_link.join("../nonexistent")),
            real_root.join("a/nonexistent")
        );

        let loop_a = real_root.join("loop-a");
        let loop_b = real_root.join("loop-b");
        symlink(&loop_b, &loop_a).expect("loop a");
        symlink(&loop_a, &loop_b).expect("loop b");
        let looped = canonicalize_best_effort(&loop_a);
        assert!(looped.starts_with(&real_root));
    }
}

#[test]
fn a_pasted_compact_with_an_outer_line_ending_still_counts_as_compact() {
    assert!(compact_slash_command("/compact\n"));
    assert!(compact_slash_command("/compact\r\n"));
    assert!(!compact_slash_command("/compact\nkeep these words"));
}

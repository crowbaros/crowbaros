//! Lever's Agent Client Protocol (ACP) v1 adapter implementing [`Harness`].
//!
//! Organized internally into:
//! - [`transport`]: non-blocking stdio pipes, line buffering, JSON-RPC 2.0
//!   framing, and process-tree teardown
//! - [`dialect`]: `AcpDialect` seam isolating OpenCode-specific ACP extensions
//!   from generic ACP v1 harnesses
//! - [`responses`]: per-RPC response handlers
//! - [`sessions`]: what the harness keeps of its sessions, and the requests
//!   that open and close one
//! - [`updates`]: incoming notifications, permission requests, subagent routing,
//!   and ID redaction
//! - [`history`]: `session/load` history replay accumulator
//! - [`format`]: model/mode/effort parsing and request details
//! - [`discovery`]: one-shot ACP `session/list` discovery

mod dialect;
mod discovery;
mod format;
mod history;
mod pictures;
mod responses;
mod review;
mod sessions;
mod transport;
mod updates;
mod workers;

#[cfg(test)]
mod tests;

pub(crate) use dialect::{
    AcpDialect, ChildUpdateBody, ChildUpdateEnvelope, GenericAcpDialect, LeverCall, QuestionForms, ReadLaunch,
    SpawnEnvResult, Worker, WorkerBatch, WorkerLinks,
};
pub(crate) use discovery::AcpSessionDiscoverer;
pub(crate) use review::{AcpLimited, LimitedProbe};

use crate::discovery::{SessionDiscoverer, watch_specs_from_paths};
use crate::harness::{
    Departing, EffortSelector, EffortTarget, ExternalSession, Failure, FirstTitleTiming, GuidanceFiles, Harness,
    HarnessCapabilities, HarnessConfig, HarnessEvent, HarnessKindSpec, HarnessLaunchOptions, HarnessSpawnError,
    InstructionChannel, PersonSettings, SettingsFiles,
};
use crate::harness_process::HarnessProcess;
use crate::keyring::Keyring;
use crate::mcp::McpServerSpec;
use crate::version::LEVER_VERSION;
use agent_client_protocol_schema::ProtocolVersion;
use agent_client_protocol_schema::v1::{
    AGENT_METHOD_NAMES, CLIENT_METHOD_NAMES, CancelNotification, ClientCapabilities, CloseSessionRequest,
    CreateElicitationResponse, DeleteSessionRequest, ElicitationAction, ElicitationCapabilities,
    ElicitationFormCapabilities, Error as AcpError, Implementation, InitializeRequest, ListSessionsRequest,
    LoadSessionRequest, NewSessionRequest, PROTOCOL_LEVEL_METHOD_NAMES, PromptRequest, RequestId,
    RequestPermissionOutcome, RequestPermissionResponse, SelectedPermissionOutcome, SessionConfigId, SessionId,
    SetSessionConfigOptionRequest, SubagentCapabilities, ToolCallStatus,
};
use crowbar_fs::dir_watcher::Target;
use crowbar_protocol::lever::{HarnessInstanceConfig, HarnessKind, RequestQuestion};
use format::{prompt_blocks, to_acp_mcp_servers};
use history::HistoryBuilder;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use transport::AcpTransport;
use workers::WorkerTurn;

fn detect_acp_signin(_env: &[(String, String)], _sensitive_env_set: &[String]) -> Option<Option<String>> {
    None
}

fn spawn_acp(config: &HarnessConfig, options: HarnessLaunchOptions) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    Ok(Box::new(AcpHarness::spawn_with_dialect(
        config,
        options,
        Box::new(GenericAcpDialect),
    )?))
}

fn acp_skills_dir(_instance: &HarnessInstanceConfig, _home_dir: &Path, _xdg_config_dir: &Path) -> Option<PathBuf> {
    None
}

fn acp_continuation_key(instance: &HarnessInstanceConfig, _home_dir: &Path) -> String {
    format!("acp:instance:{}", instance.id)
}

/// Description of the generic Agent Client Protocol harness kind.
pub(crate) const HARNESS_SPEC: HarnessKindSpec = HarnessKindSpec {
    identifies_task_caller: false,
    limited_efforts: &[],
    default_accent: HarnessKind::Acp.default_accent(),
    builtin_id: None,
    allow_builtin_suffix: false,
    builtin_instance: None,
    isolates_added_config_dir: HarnessKind::Acp.isolates_added_config_dir(),
    supports_free_hosted_models: HarnessKind::Acp.supports_free_hosted_models(),
    tracks_signin: HarnessKind::Acp.tracks_signin(),
    live_models_imply_signin: false,
    min_version: None,
    version_args: |instance| instance.args.is_empty().then_some(&[]),
    version_probe_scrub_inherited_env: &[],
    version_probe_keep_configured_env: &[],
    signin_env_vars: &[],
    detect_local_signin: detect_acp_signin,
    account_probe_needs_keyring: false,
    signin_in_keyring: false,
    probe_account: None,
    small_title_model: None,
    first_title_timing: FirstTitleTiming::OnFirstTurnDoneIfUntitled,
    spawn: spawn_acp,
    sweep_at_start: None,
    skills_dir: acp_skills_dir,
    also_reads_skills: &[],
    instructions: InstructionChannel::Missing,
    guidance_files: GuidanceFiles::NONE,
    settings_files: SettingsFiles::NONE,
    person_settings: |config| PersonSettings {
        home: config.home_dir(),
        folders: Vec::new(),
        files: Vec::new(),
        variables: Vec::new(),
    },
    person_settings_variables: &[],
    continuation_key: acp_continuation_key,
    default_mode: HarnessKind::Acp.default_mode(),
    known_modes: &[],
    models_follow_cwd: true,
    typed_switch: None,
    native_image_generator: None,
};

const _: () = assert!(HARNESS_SPEC.small_title_model.is_some() == HarnessKind::Acp.has_small_title_model());

pub(crate) fn make_discoverer(
    config: &HarnessConfig,
    specs: Vec<Target>,
    dialect: Box<dyn AcpDialect>,
    keyring: Option<&Arc<dyn Keyring>>,
    sensitive_env: &[String],
) -> AcpSessionDiscoverer {
    match keyring {
        Some(kr) if !sensitive_env.is_empty() => {
            AcpSessionDiscoverer::with_keyring(config.clone(), specs, dialect, Arc::clone(kr), sensitive_env.to_vec())
        }
        _ => AcpSessionDiscoverer::new(config.clone(), specs, dialect),
    }
}

pub(crate) fn discoverer(
    config: &HarnessConfig,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
) -> Option<Box<dyn SessionDiscoverer>> {
    let explicit_watch = watch_specs_from_paths(&config.watch_paths);
    if !explicit_watch.is_empty() {
        return Some(Box::new(make_discoverer(
            config,
            explicit_watch,
            Box::new(GenericAcpDialect),
            keyring.as_ref(),
            &sensitive_env,
        )));
    }
    None
}

pub(super) struct LoadSessionContext {
    pub(super) commands: Option<Vec<crate::harness::HarnessCommand>>,
    pub(super) thread_id: String,
    pub(super) turn: u64,
    pub(super) session_id: String,
    pub(super) cwd: String,
    pub(super) mcp_servers: Vec<McpServerSpec>,
    pub(super) epoch: u64,
}

#[derive(Default)]
pub(super) struct PromptCalls {
    stopping: bool,
    worker_statuses: HashMap<String, ToolCallStatus>,
    empty_calls: HashSet<String>,
    cancel_reason: Option<Box<Failure>>,
    notice: Option<Box<Failure>>,
}

pub(super) enum PendingRpc {
    DeleteSession {
        thread_id: String,
        session_id: String,
    },
    Initialize,
    CheckLimited {
        thread_id: String,
        turn: u64,
        step: review::Step,
    },
    ResumeLimited {
        thread_id: String,
        turn: u64,
        session_id: String,
    },
    ProbeModels {
        cwd: String,
    },
    CloseProbe,
    NewSession {
        thread_id: String,
        turn: u64,
        afresh: bool,
        epoch: u64,
    },
    LoadSession(LoadSessionContext),
    /// Loads an externally-started session via `session/load` and captures its
    /// replayed updates into a [`SessionHistory`](crate::harness::SessionHistory).
    LoadHistory {
        commands: Option<Vec<crate::harness::HarnessCommand>>,
        thread_id: String,
        session_id: String,
    },
    /// Lists sessions on the already-running harness via paginated `session/list`.
    ListSessions {
        page: usize,
        prev_cursor: Option<String>,
    },
    SetModel {
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        model: String,
    },
    SetMode {
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        mode: String,
    },
    SetEffort {
        thread_id: String,
        turn: u64,
        session_id: String,
        effort: String,
    },
    /// A session opened to read a Model's effort levels.
    ProbeEffortSession {
        target: EffortTarget,
    },
    /// That session, set to the Model.
    ProbeEffortModel {
        target: EffortTarget,
        session_id: String,
    },
    Prompt {
        thread_id: String,
        session_id: String,
        turn: u64,
        mode: Option<String>,
        question_calls: HashMap<String, QuestionCall>,
        prompt_calls: PromptCalls,
        workers: Option<Box<WorkerTurn>>,
        steer: Option<PromptSteer>,
    },
    Steer {
        thread_id: String,
        steer: u64,
    },
}

#[derive(Default)]
struct ChildLauncher {
    control_run: Option<u64>,
    cancel_granted: bool,
    running: bool,
    stopping: bool,
    run: Option<u64>,
    ambiguous: bool,
    parent: Option<String>,
    status: ChildStatus,
    runs: Vec<ObservedRun>,
}

impl ChildLauncher {
    fn start_controls(&mut self, run: u64) {
        self.control_run = Some(run);
        self.running = false;
        self.stopping = false;
    }

    fn shares_failed_attempt(&self, run: &ObservedRun) -> bool {
        self.runs
            .iter()
            .any(|failed| failed.unconfirmed_end() && failed.calls.iter().any(|key| run.calls.contains(key)))
    }
}

type LauncherKey = (String, String);

struct ObservedRun {
    id: u64,
    calls: Vec<LauncherKey>,
    continuing: bool,
    stop_asked: bool,
    end: Option<RunEnd>,
    replaced: bool,
    link: RunLink,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunEnd {
    Unsuccessful,
    Done,
}

impl ObservedRun {
    fn unconfirmed_end(&self) -> bool {
        self.continuing && !self.stop_asked && self.end == Some(RunEnd::Unsuccessful) && self.link == RunLink::Waiting
    }
}

impl RunEnd {
    fn of(state: Option<&str>) -> Option<Self> {
        match state {
            None | Some("working") => None,
            Some("done") => Some(Self::Done),
            Some(_) => Some(Self::Unsuccessful),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunLink {
    Matched,
    Waiting,
    Indeterminate,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ChildStatus {
    #[default]
    Active,
    Ended,
    Unfollowed,
}

pub(super) struct PendingSubagentCall {
    pub(super) thread_id: String,
    id: u64,
    sender_run: Option<u64>,
    assigned_run: Option<u64>,
    awaiting_start: bool,
    observed: bool,
    pub(super) title: Option<String>,
    pub(super) prompt: Option<String>,
    pub(super) child_session_id: Option<String>,
    pub(super) prompt_waits: bool,
    pub(super) prompt_given: bool,
}

/// Where a subagent's prompts come from: the calls that launch and resume
/// it, the messages its parent sends it, or its own session's stream.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptFrom {
    Launcher,
    Message,
    Stream,
    Worker,
}

pub(super) struct ChildPrompts {
    from: PromptFrom,
    last: Option<String>,
}

pub(super) struct PromptSteer {
    previous: i64,
    number: u64,
}

#[derive(Default)]
pub(super) struct QuestionCall {
    worker: Option<String>,
    pending: bool,
    handle: Option<u64>,
}

struct Permission {
    rpc_id: RequestId,
    request: PendingRequest,
}

enum PendingRequest {
    Tool {
        covered: Covered,
        options: Vec<(String, String)>,
    },
    Questions(Vec<RequestQuestion>),
}

#[derive(Clone, Copy)]
enum Covered {
    Never,
    InFullAccess,
    WhenWritable,
}

impl Permission {
    fn cancel(self, transport: &mut AcpTransport) {
        match self.request {
            PendingRequest::Tool { .. } => transport.send_result_response(
                self.rpc_id,
                RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
            ),
            PendingRequest::Questions(_) => {
                transport.send_result_response(self.rpc_id, CreateElicitationResponse::new(ElicitationAction::Cancel));
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct AcpCapabilities {
    load_session: bool,
    list_sessions: bool,
    close_session: bool,
    delete_session: bool,
    steering: bool,
    prompt_steering: bool,
    prompt_images: bool,
    embedded_context: bool,
}

#[derive(Default)]
struct SessionModes {
    suggestions_enabled: bool,
    suggestion_source: Option<(u64, String)>,
    limited: Option<Box<AcpLimited>>,
    confirmed: HashMap<String, String>,
    full_access: HashSet<String>,
    failures: Vec<HarnessEvent>,
}

impl SessionModes {
    fn forget(&mut self, session_id: &str) {
        self.confirmed.remove(session_id);
        self.full_access.remove(session_id);
    }
}

/// Live ACP v1 harness adapter.
pub(crate) struct AcpHarness {
    transport: AcpTransport,
    dialect: Box<dyn AcpDialect>,
    initialized: bool,
    caps: AcpCapabilities,
    /// What each tool call has said, by `(thread_id, session_id, call_id)`: kept
    /// scoped to its session so root and subagent call IDs cannot collide. The
    /// raw output of a Share read must never be persisted into SQLite
    /// `acts.detail`, and pictures from Lever's own tools are never reported.
    share_tool_calls: HashMap<(String, String, String), pictures::CallFacts>,
    /// The working directories whose Models a probe session is being read for.
    probing_models: HashSet<String>,
    listing_sessions: bool,
    live_sessions_acc: Vec<ExternalSession>,
    live_sessions_seen: HashSet<String>,
    model_config_id: Option<String>,
    mode_config_id: Option<String>,
    pending: HashMap<i64, PendingRpc>,
    /// Requests the harness asked that wait for an answer, by Lever's handle:
    /// the harness's ID for the request, and its option for each of Lever's
    /// answers.
    permissions: HashMap<u64, Permission>,
    next_permission: u64,
    /// Each session's mode, as Lever's mode ID.
    session_modes: SessionModes,
    /// Home directory of the harness process, used to resolve `~` in request
    /// details identically to `project::resolve_project_path`.
    home: PathBuf,
    /// Per-thread session generation bumped on `forget_session`/`detach_session`
    /// so stale in-flight `session/new` or `session/load` replies from before a
    /// project move are discarded and closed instead of re-binding an old folder.
    session_gen: HashMap<String, u64>,
    thread_to_session: HashMap<String, String>,
    session_to_thread: HashMap<String, String>,
    /// Pre-move root session IDs detached from a thread, kept with the turn
    /// number that last ran on that session until the thread is forgotten or
    /// the session ID is deleted/reassigned, so late subagent updates from the
    /// old session still route to the thread (direct children attach to this
    /// turn; nested children resolve their parent subagent's recorded turn).
    retired_root_to_thread: HashMap<String, (String, Option<u64>)>,
    /// Original turn number recorded for a subagent routed from a retired
    /// pre-move session.
    child_retired_turn: HashMap<String, u64>,
    session_models: HashMap<String, String>,
    /// Each session's effort selector, when its Model has effort levels.
    session_efforts: HashMap<String, EffortSelector>,
    /// ACP configuration option ID for each session's effort selector.
    session_effort_config_ids: HashMap<String, String>,
    /// Sessions Lever opened to read what the harness offers, and closed.
    /// What the harness says of one after is its commands, which Lever keeps.
    /// Bounded so long-running harnesses do not accumulate stale probe IDs.
    probe_sessions: VecDeque<String>,
    new_probe_sessions: Vec<String>,
    /// Models whose effort levels are being read.
    probing_efforts: HashSet<EffortTarget>,
    loading_sessions: HashSet<String>,
    /// Externally-started sessions whose history is currently being replayed
    /// during `session/load`, keyed by harness session ID.
    history_loads: HashMap<String, HistoryBuilder>,
    /// Tool call IDs seen per thread, used only to redact harness error messages
    /// and unrecognized updates without altering normal model output.
    thread_tool_ids: HashMap<String, HashSet<String>>,
    /// Subagent session IDs seen per thread, used for redaction and to keep
    /// child sessions separate from top-level threads.
    thread_subagent_ids: HashMap<String, HashSet<String>>,
    /// Maps a harness's child session ID to the owning Lever thread ID.
    child_to_thread: HashMap<String, String>,
    /// Last known title of each harness child session, used to strip the
    /// harness's `"<title>: "` prefix from child acts and requests.
    child_titles: HashMap<String, String>,
    /// Parent tool calls that launch a subagent, kept so their prompt and
    /// description attach to the spawned child session without exposing the
    /// wrapper tool call or session ID. Keyed by the session that made the
    /// call and the call's ID: a call ID is unique only within its session.
    pending_subagent_calls: HashMap<(String, String), PendingSubagentCall>,
    /// Subagents whose prompts Lever has passed on, and the one place it
    /// takes them from, so that none is shown twice.
    child_prompts: HashMap<String, ChildPrompts>,
    child_launchers: HashMap<String, ChildLauncher>,
}

impl AcpHarness {
    /// Spawns the configured ACP harness child with explicit
    /// [`HarnessLaunchOptions`], speaking the `dialect` it is handed.
    pub(crate) fn spawn_with_dialect(
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
        mut dialect: Box<dyn AcpDialect>,
    ) -> Result<Self, HarnessSpawnError> {
        let home = config.home_dir();

        dialect.bind_session_store(config, &home);
        if let (Some(saved), Some(current)) = (options.session_continuation_key.as_deref(), dialect.session_store_key())
            && saved != current
        {
            return Err(HarnessSpawnError::Harness(format!(
                "The settings folder for {} has changed. Restore the original folder or move the thread to another harness.",
                config.name
            )));
        }
        let cgroup_dir = options.cgroup_dir.clone();
        // Unsaved runs (e.g. title generation) do not pass ENV_THREAD_ID.
        let thread_id = options.thread_id.clone().filter(|_| !options.unsaved);
        let wayland_display = options.wayland_display.clone();
        let suggestions = options.prompt_suggestions && thread_id.is_some();
        let (mut env_set, mut env_remove) = dialect.prepare_spawn_env(config, options)?;
        env_set.retain(|(k, _)| k != crate::actions::ENV_THREAD_ID);
        if let Some(tid) = thread_id.filter(|s| !s.is_empty()) {
            env_set.push((crate::actions::ENV_THREAD_ID.to_string(), tid));
        } else {
            env_remove.push(crate::actions::ENV_THREAD_ID);
        }
        if let Some(socket) = wayland_display {
            env_set.retain(|(k, _)| k != "WAYLAND_DISPLAY");
            env_remove.retain(|k| *k != "WAYLAND_DISPLAY");
            env_set.push(("WAYLAND_DISPLAY".to_string(), socket.to_string_lossy().into_owned()));
        }
        let cmd = config.command(&config.args, &env_set, &env_remove);
        Self::start(config, cmd, cgroup_dir.as_deref(), dialect, home, None, suggestions)
    }

    pub(crate) fn start(
        config: &HarnessConfig,
        cmd: std::process::Command,
        cgroup_dir: Option<&Path>,
        dialect: Box<dyn AcpDialect>,
        home: PathBuf,
        limited: Option<Box<AcpLimited>>,
        suggestions: bool,
    ) -> Result<Self, HarnessSpawnError> {
        let transport = AcpTransport::new(HarnessProcess::launch(&config.name, cmd, cgroup_dir)?);
        let mut capabilities = ClientCapabilities::new().subagents(SubagentCapabilities::new());
        let suggestions_enabled = suggestions && limited.is_none();
        if limited.is_none() {
            use agent_client_protocol_schema::v1::{ClientSessionCapabilities, CompactionCapabilities};
            let mut session = ClientSessionCapabilities::new().compaction(CompactionCapabilities::new());
            if suggestions_enabled {
                session =
                    session.prompt_suggestions(agent_client_protocol_schema::v1::PromptSuggestionsCapabilities::new());
            }
            capabilities = capabilities.session(session);
        }
        if dialect.question_forms().is_some() {
            capabilities =
                capabilities.elicitation(ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()));
        }
        if let Some(meta) = dialect.initialize_client_meta() {
            capabilities = capabilities.meta(meta);
        }
        let init = InitializeRequest::new(ProtocolVersion::V1)
            .client_capabilities(capabilities)
            .client_info(Implementation::new("crowbar-lever", LEVER_VERSION));

        let mut harness = Self {
            transport,
            dialect,
            initialized: false,
            caps: AcpCapabilities::default(),
            share_tool_calls: HashMap::new(),
            probing_models: HashSet::new(),
            listing_sessions: false,
            live_sessions_acc: Vec::new(),
            live_sessions_seen: HashSet::new(),
            model_config_id: None,
            mode_config_id: None,
            pending: HashMap::new(),
            permissions: HashMap::new(),
            next_permission: 1,
            session_modes: SessionModes {
                suggestions_enabled,
                limited,
                ..Default::default()
            },
            home,
            session_gen: HashMap::new(),
            thread_to_session: HashMap::new(),
            session_to_thread: HashMap::new(),
            retired_root_to_thread: HashMap::new(),
            child_retired_turn: HashMap::new(),
            session_models: HashMap::new(),
            session_efforts: HashMap::new(),
            session_effort_config_ids: HashMap::new(),
            probe_sessions: VecDeque::new(),
            new_probe_sessions: Vec::new(),
            probing_efforts: HashSet::new(),
            loading_sessions: HashSet::new(),
            history_loads: HashMap::new(),
            thread_tool_ids: HashMap::new(),
            thread_subagent_ids: HashMap::new(),
            child_to_thread: HashMap::new(),
            child_titles: HashMap::new(),
            pending_subagent_calls: HashMap::new(),
            child_prompts: HashMap::new(),
            child_launchers: HashMap::new(),
        };

        let id = harness.transport.send_request(AGENT_METHOD_NAMES.initialize, &init);
        harness.pending.insert(id, PendingRpc::Initialize);
        let _ = harness.transport.process.on_writable();
        Ok(harness)
    }

    fn limited_notification(&mut self, value: &Value, checking: bool, events: &mut Vec<HarnessEvent>) -> bool {
        let params = &value["params"];
        let u = &params["update"];
        if value["method"] == "session/update" && u["sessionUpdate"] == "available_commands_update" {
            return false;
        }
        let root_update = value["method"] == "session/update"
            && self.dialect.extract_child_meta(u).is_none()
            && self.dialect.extract_child_meta(params).is_none();
        let session = params["sessionId"].as_str();
        let own_session = session.is_some_and(|id| self.session_to_thread.contains_key(id))
            || self.pending.values().any(
                |rpc| matches!(rpc, PendingRpc::ResumeLimited { session_id, .. } if session == Some(session_id.as_str())),
            );
        if own_session
            && root_update
            && let Some(limited) = self.session_modes.limited.as_ref()
            && limited.keeps_selections(u)
        {
            return false;
        }
        if checking
            && root_update
            && let Some(limited) = self.session_modes.limited.as_ref()
            && limited.check_update(params)
        {
            return false;
        }
        let allowed = !checking
            && root_update
            && session.is_some_and(|id| self.session_to_thread.contains_key(id))
            && match u["sessionUpdate"].as_str() {
                Some("agent_message_chunk" | "agent_thought_chunk" | "usage_update" | "session_info_update") => true,
                Some("tool_call" | "tool_call_update") => self
                    .session_modes
                    .limited
                    .as_mut()
                    .is_some_and(|limited| limited.accept_tool(self.dialect.as_ref(), u)),
                _ => false,
            };
        if !allowed {
            if checking
                && let Some((thread, turn)) = self
                    .session_modes
                    .limited
                    .as_deref()
                    .and_then(AcpLimited::awaiting_prompt)
            {
                events.push(review::failed(thread, turn));
            }
            for pending in self.pending.values() {
                match pending {
                    PendingRpc::Prompt { thread_id, turn, .. } => events.push(HarnessEvent::PromptFinished {
                        thread_id: thread_id.clone(),
                        turn: *turn,
                        outcome: crate::harness::TurnOutcome::Failed(
                            "The harness reported unexpected activity during a read-only session.".into(),
                        ),
                    }),
                    PendingRpc::ResumeLimited { thread_id, turn, .. } => events.push(review::failed(thread_id, *turn)),
                    _ => {}
                }
            }
            self.transport.process.refuse("did what a read-only session must not");
            events.push(HarnessEvent::Exited);
        }
        allowed
    }

    fn worker_fd(&self) -> Option<RawFd> {
        if let Some(limited) = &self.session_modes.limited {
            return limited.fd();
        }
        self.pending.values().find_map(|rpc| match rpc {
            PendingRpc::Prompt {
                workers: Some(workers), ..
            } => workers.fd(),
            _ => None,
        })
    }

    fn poll_workers(&mut self, events: &mut Vec<HarnessEvent>) -> bool {
        for rpc in self.pending.values_mut() {
            if let PendingRpc::Prompt {
                thread_id,
                workers: Some(workers),
                ..
            } = rpc
            {
                match workers.poll() {
                    std::task::Poll::Pending => return false,
                    std::task::Poll::Ready(Some(batch)) => {
                        let thread = thread_id.clone();
                        if self.thread_to_session.get(&thread) != Some(&workers.root) {
                            return true;
                        }
                        let owned = self.own_session_ids();
                        if batch.members.iter().all(|worker| !owned.contains(&worker.session_id)) {
                            self.attach_workers(&thread, batch, events);
                        }
                        break;
                    }
                    std::task::Poll::Ready(None) => {}
                }
            }
        }
        true
    }

    fn drain_messages(&mut self, events: &mut Vec<HarnessEvent>) -> bool {
        while let Some(msg) = self.transport.inbox.pop_front() {
            self.handle_message(msg, events);
            if self.session_modes.limited.is_some() && matches!(events.last(), Some(HarnessEvent::Exited)) {
                self.transport.inbox.clear();
                self.pending.clear();
                return false;
            }
            if self.worker_fd().is_some() {
                return false;
            }
        }
        true
    }

    fn steerable_prompt(&self, session_id: &str) -> Option<i64> {
        if !self.initialized
            || !self.permissions.is_empty()
            || self.transport.process.wants_write()
            || self.worker_fd().is_some()
        {
            return None;
        }
        let thread = self.session_to_thread.get(session_id)?;
        let confirmed = self.session_current_mode(session_id)?;
        self.pending.iter().find_map(|(&id, rpc)| match rpc {
            PendingRpc::Prompt {
                thread_id,
                mode: Some(mode),
                steer: None,
                ..
            } if thread_id == thread && mode == confirmed => Some(id),
            _ => None,
        })
    }

    fn prompt_request(
        &mut self,
        session_id: &str,
        context: Option<&str>,
        attachments: crate::harness::PromptAttachments<'_>,
        text: &str,
    ) -> i64 {
        let literal;
        let text = if self.session_modes.limited.is_some() && text.trim_start().starts_with('/') {
            literal = format!("Message\n\n{text}");
            &literal
        } else {
            text
        };
        let req = PromptRequest::new(
            SessionId::new(session_id.to_string()),
            prompt_blocks(
                context,
                attachments.images,
                attachments.documents,
                self.caps.embedded_context,
                text,
            ),
        );
        self.transport.send_request(AGENT_METHOD_NAMES.session_prompt, &req)
    }

    /// Routes one message from the harness: a request to answer, a
    /// notification, or the response to a request of Lever's own.
    fn handle_message(&mut self, value: Value, events: &mut Vec<HarnessEvent>) {
        let has_method = value.get("method").and_then(Value::as_str).is_some();
        // A notification that carries `"id": null` is still a notification.
        let has_id = value.get("id").is_some_and(|id| !id.is_null());

        if let Some(limited) = &self.session_modes.limited {
            let mut checking = limited.probes_session();
            if checking
                && let Some((thread_id, turn, stopping)) = self.pending.values().find_map(|rpc| match rpc {
                    PendingRpc::Prompt {
                        thread_id,
                        turn,
                        prompt_calls,
                        ..
                    } => Some((thread_id, turn, prompt_calls.stopping)),
                    _ => None,
                })
            {
                if stopping {
                    events.push(HarnessEvent::PromptFinished {
                        thread_id: thread_id.clone(),
                        turn: *turn,
                        outcome: crate::harness::TurnOutcome::Stopped,
                    });
                    self.pending.clear();
                    return;
                }
                checking = false;
            }
            if has_method && (!has_id || checking) && !self.limited_notification(&value, checking, events) {
                return;
            }
        }
        if has_method && has_id {
            if let Ok(id) = serde_json::from_value::<RequestId>(value["id"].clone()) {
                let method = value.get("method").and_then(Value::as_str).unwrap_or("");
                if method == CLIENT_METHOD_NAMES.session_request_permission {
                    if self.session_modes.limited.is_some() {
                        self.transport.send_result_response(
                            id,
                            RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled),
                        );
                    } else {
                        self.handle_permission_request(id, value.get("params"), events);
                    }
                } else if method == CLIENT_METHOD_NAMES.elicitation_create
                    && self.session_modes.limited.is_none()
                    && self.dialect.question_forms().is_some()
                {
                    self.handle_question_form(id, value.get("params"), events);
                } else {
                    self.transport.send_error_response(id, AcpError::method_not_found());
                }
                let _ = self.transport.process.on_writable();
            }
            return;
        }

        if has_method {
            let method = value.get("method").and_then(Value::as_str);
            if method == Some(PROTOCOL_LEVEL_METHOD_NAMES.cancel_request) {
                self.handle_cancel_request(value.get("params"), events);
            } else if method.is_some() && method == self.dialect.child_update_notification_method() {
                self.handle_child_update_notification(value.get("params"), events);
            } else {
                self.handle_notification(&value, events);
            }
            return;
        }

        if has_id {
            self.handle_response(value, events);
        }
    }
}

impl Harness for AcpHarness {
    fn terminal_helper(&self) -> &'static [&'static str] {
        self.dialect.terminal_helper()
    }

    fn pid(&self) -> Option<u32> {
        Some(self.transport.process.pid())
    }

    fn start_time(&self) -> Option<u64> {
        Some(self.transport.process.started())
    }

    fn group_handle(&self) -> Option<std::sync::Arc<crate::sys::GroupHandle>> {
        self.transport.process.group.clone()
    }

    fn stdout_fd(&self) -> Option<RawFd> {
        self.worker_fd().or_else(|| Some(self.transport.process.stdout_fd()))
    }

    fn stdin_fd(&self) -> Option<RawFd> {
        self.transport.process.stdin_fd()
    }

    fn wants_write(&self) -> bool {
        self.transport.process.wants_write()
    }

    fn on_writable(&mut self) -> bool {
        self.transport.process.on_writable()
    }

    fn has_pending_events(&self) -> bool {
        !self.session_modes.failures.is_empty()
    }

    fn on_readable(&mut self) -> Vec<HarnessEvent> {
        let mut events = std::mem::take(&mut self.session_modes.failures);
        if let Some(limited) = self.session_modes.limited.as_mut() {
            match limited.poll(&mut self.transport, &mut self.pending, &mut events) {
                std::task::Poll::Pending => return events,
                std::task::Poll::Ready(Some(check)) => {
                    self.limited_resumed(check.thread, check.turn, check.session, check.selections, &mut events);
                }
                std::task::Poll::Ready(None) => {}
            }
        }
        if !self.poll_workers(&mut events) {
            return events;
        }
        if !self.drain_messages(&mut events) {
            return events;
        }
        if !self.transport.eof {
            let inbox = &mut self.transport.inbox;
            self.transport.eof = self.transport.process.read_messages(|msg| inbox.push_back(msg));
            if !self.drain_messages(&mut events) {
                return events;
            }
        }
        if self.transport.eof {
            events.push(HarnessEvent::Exited);
        }
        events
    }

    fn fault(&self) -> Option<&'static str> {
        self.transport.process.fault()
    }

    fn off_protocol(&self) -> Option<crate::harness::OffProtocolTail> {
        Some(self.transport.process.off_protocol())
    }

    fn has_exited(&mut self) -> bool {
        self.worker_fd().is_none() && self.transport.process.has_exited()
    }

    fn kill_tree(self: Box<Self>, keep_pids: &[u32]) {
        self.transport.process.kill_tree(keep_pids);
    }
    fn finish_kill(self: Box<Self>, _: &[u32]) {
        self.transport.process.finish_kill();
    }

    fn stop(self: Box<Self>) -> Vec<Departing> {
        self.transport.process.stop().into_iter().collect()
    }

    fn opening_session(&self) -> bool {
        self.session_modes
            .limited
            .as_ref()
            .is_some_and(|limited| self.thread_to_session.is_empty() || limited.awaiting_prompt().is_some())
    }

    fn allows_fresh_fallback(&self) -> bool {
        self.session_modes.limited.is_none()
    }

    fn session_process_cwd(&self) -> Option<PathBuf> {
        self.session_modes
            .limited
            .as_ref()
            .map(|_| PathBuf::from(format!("/proc/{}/cwd", self.transport.process.pid())))
    }

    fn is_initialized(&self) -> bool {
        self.initialized
    }

    fn capabilities(&self) -> HarnessCapabilities {
        if self.session_modes.limited.is_some() {
            return HarnessCapabilities::default();
        }
        HarnessCapabilities {
            supports_modes: self.mode_config_id.is_some() || self.dialect.requires_mode_confirmation(),
            supports_steering: self.initialized
                && (self.caps.prompt_steering || (self.caps.steering && self.dialect.steering_method().is_some())),
            supports_list_sessions: self.initialized && self.caps.list_sessions,
            supports_load_session: self.initialized && self.caps.load_session,
            supports_delete_session: self.initialized && self.caps.delete_session,
            supports_prompt_images: self.initialized && self.caps.prompt_images,
            supports_prompt_documents: false,
            supports_embedded_context: self.initialized && self.caps.embedded_context,
            supports_resource_links: self.initialized,
            holds_prompt_during_subagent_request: self.dialect.holds_prompt_during_subagent_request(),
            ends_its_own_turns: false,
        }
    }

    fn session_for_thread(&self, thread_id: &str) -> Option<&str> {
        self.thread_to_session.get(thread_id).map(String::as_str)
    }

    fn thread_for_session(&self, session_id: &str) -> Option<&str> {
        self.session_to_thread.get(session_id).map(String::as_str)
    }

    fn is_loading_session(&self, session_id: &str) -> bool {
        self.loading_sessions.contains(session_id) || self.history_loads.contains_key(session_id)
    }

    fn is_subagent_session(&self, session_id: &str) -> bool {
        self.child_to_thread.contains_key(session_id) && !self.is_prompt_worker(session_id)
    }

    fn own_session_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.probe_sessions.iter().cloned().collect();
        ids.extend(self.session_to_thread.keys().cloned());
        ids.extend(self.retired_root_to_thread.keys().cloned());
        ids.extend(self.loading_sessions.iter().cloned());
        ids.extend(self.history_loads.keys().cloned());
        ids.extend(self.child_to_thread.keys().cloned());
        ids
    }

    fn launcher_of(&self, child_session_id: &str) -> Option<&str> {
        self.child_launchers.get(child_session_id)?.parent.as_deref()
    }

    fn retired_turn_of(&self, child_session_id: &str) -> Option<u64> {
        self.child_retired_turn.get(child_session_id).copied()
    }

    fn session_continuation_key(&self) -> Option<&str> {
        self.dialect.session_store_key()
    }

    fn session_current_model(&self, session_id: &str) -> Option<&str> {
        self.session_models.get(session_id).map(String::as_str)
    }

    fn task_calls_ready(&self) -> std::task::Poll<bool> {
        std::task::Poll::Ready(self.dialect.callers_unknown().is_none())
    }

    fn requires_session_token(&self) -> bool {
        self.dialect.requires_session_token()
    }

    fn caller_not_named(&mut self) {
        self.dialect.caller_not_named();
    }

    fn callers_unknown(&self) -> Option<&'static str> {
        self.dialect.callers_unknown()
    }

    fn session_current_mode(&self, session_id: &str) -> Option<&str> {
        self.session_modes.confirmed.get(session_id).map(String::as_str)
    }

    fn can_prompt_for_title(&self, session_id: &str) -> bool {
        !self.dialect.requires_mode_confirmation()
            || self.session_current_mode(session_id) == Some(crate::harness::STARTING_MODE)
    }

    fn session_effort(&self, session_id: &str) -> Option<&EffortSelector> {
        self.session_efforts.get(session_id)
    }

    fn detach_session(&mut self, thread_id: &str, retired_turn: Option<u64>) {
        self.session_modes.suggestion_source = None;
        let entry = self.session_gen.entry(thread_id.to_string()).or_insert(0);
        *entry = entry.wrapping_add(1);
        let session_id = self.thread_to_session.remove(thread_id);
        if let Some(sid) = session_id {
            self.session_to_thread.remove(&sid);
            self.session_models.remove(&sid);
            self.session_modes.forget(&sid);
            self.session_efforts.remove(&sid);
            self.session_effort_config_ids.remove(&sid);
            self.retired_root_to_thread
                .insert(sid.clone(), (thread_id.to_string(), retired_turn));
            if self.caps.close_session {
                let close = CloseSessionRequest::new(SessionId::new(sid));
                let id = self.transport.send_request(AGENT_METHOD_NAMES.session_close, &close);
                self.pending.insert(id, PendingRpc::CloseProbe);
                let _ = self.transport.process.on_writable();
            }
        }
    }

    fn forget_session(&mut self, thread_id: &str) {
        self.session_modes.suggestion_source = None;
        let entry = self.session_gen.entry(thread_id.to_string()).or_insert(0);
        *entry = entry.wrapping_add(1);
        if let Some(session_id) = self.thread_to_session.remove(thread_id) {
            self.session_to_thread.remove(&session_id);
            self.session_models.remove(&session_id);
            self.session_modes.forget(&session_id);
            self.session_efforts.remove(&session_id);
            self.session_effort_config_ids.remove(&session_id);
        }
        let child_ids: Vec<String> = self
            .child_to_thread
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread_id)
            .map(|(cid, _)| cid.clone())
            .collect();
        for cid in child_ids {
            self.child_to_thread.remove(&cid);
            self.child_titles.remove(&cid);
            self.child_prompts.remove(&cid);
            self.child_launchers.remove(&cid);
            self.child_retired_turn.remove(&cid);
        }
        self.retired_root_to_thread.retain(|_, (owner, _)| owner != thread_id);
        self.pending_subagent_calls
            .retain(|_, call| call.thread_id != thread_id);
        self.share_tool_calls.retain(|(tid, _, _), _| tid != thread_id);
    }

    fn delete_session(&mut self, thread_id: &str, session_id: &str) -> bool {
        if self.session_modes.limited.is_some() || !self.caps.delete_session {
            return false;
        }
        let id = self.transport.send_request(
            AGENT_METHOD_NAMES.session_delete,
            &DeleteSessionRequest::new(session_id.to_string()),
        );
        self.pending.insert(
            id,
            PendingRpc::DeleteSession {
                thread_id: thread_id.into(),
                session_id: session_id.into(),
            },
        );
        let _ = self.transport.process.on_writable();
        true
    }

    fn prepare_instructions(&mut self, given: crate::harness::GivenInstructions) -> Result<(), String> {
        self.dialect.prepare_instructions(given.text)
    }

    fn keeps_other_instructions(&self, cwd: &str, text: Option<&str>) -> bool {
        self.dialect.keeps_other_instructions(cwd, text)
    }

    fn ensure_session(
        &mut self,
        thread_id: &str,
        turn: u64,
        cwd: &str,
        existing_session_id: Option<&str>,
        mcp_servers: &[McpServerSpec],
    ) {
        if let Some(limited) = self.session_modes.limited.as_mut() {
            let servers = to_acp_mcp_servers(mcp_servers, self.dialect.as_ref());
            if !limited.target.accepts_servers(mcp_servers)
                || servers.len() != mcp_servers.len()
                || !limited.begin(thread_id, turn, cwd, existing_session_id, servers)
            {
                self.session_modes.failures.push(review::failed(thread_id, turn));
            }
            return;
        }
        let cur_epoch = self.current_session_gen(thread_id);
        for pending in self.pending.values_mut() {
            match pending {
                PendingRpc::NewSession {
                    thread_id: waiting,
                    turn: waiting_turn,
                    epoch,
                    ..
                } if waiting == thread_id && *epoch == cur_epoch => {
                    *waiting_turn = turn;
                    return;
                }
                PendingRpc::LoadSession(ctx) if ctx.thread_id == thread_id && ctx.epoch == cur_epoch => {
                    ctx.turn = turn;
                    return;
                }
                _ => {}
            }
        }
        let Some(sid) = existing_session_id else {
            self.request_new_session(thread_id, turn, cwd, false, mcp_servers, cur_epoch);
            return;
        };
        // Treat empty, already-bound, or loading session IDs as unavailable so threads never cross-load.
        let taken = sid.is_empty()
            || self.session_to_thread.get(sid).is_some_and(|owner| owner != thread_id)
            || self.loading_sessions.contains(sid)
            || self.history_loads.contains_key(sid);
        if !self.caps.load_session || taken {
            self.request_new_session(thread_id, turn, cwd, true, mcp_servers, cur_epoch);
            return;
        }
        self.loading_sessions.insert(sid.to_string());
        self.dialect.folder_opened(cwd);
        let req = LoadSessionRequest::new(SessionId::new(sid.to_string()), PathBuf::from(cwd))
            .mcp_servers(to_acp_mcp_servers(mcp_servers, self.dialect.as_ref()));
        let id = self.transport.send_request(AGENT_METHOD_NAMES.session_load, &req);
        self.pending.insert(
            id,
            PendingRpc::LoadSession(LoadSessionContext {
                commands: None,
                thread_id: thread_id.to_string(),
                turn,
                session_id: sid.to_string(),
                cwd: cwd.to_string(),
                mcp_servers: mcp_servers.to_vec(),
                epoch: cur_epoch,
            }),
        );
        let _ = self.transport.process.on_writable();
    }

    fn load_session_history(
        &mut self,
        thread_id: &str,
        session_id: &str,
        cwd: &str,
        mcp_servers: &[McpServerSpec],
    ) -> bool {
        if self.session_modes.limited.is_some() || !self.caps.load_session || session_id.is_empty() {
            return false;
        }
        if self.history_loads.contains_key(session_id)
            || self.loading_sessions.contains(session_id)
            || self
                .session_to_thread
                .get(session_id)
                .is_some_and(|owner| owner != thread_id)
        {
            return false;
        }
        self.history_loads.insert(session_id.to_string(), HistoryBuilder::new());
        self.dialect.folder_opened(cwd);
        let req = LoadSessionRequest::new(SessionId::new(session_id.to_string()), PathBuf::from(cwd))
            .mcp_servers(to_acp_mcp_servers(mcp_servers, self.dialect.as_ref()));
        let id = self.transport.send_request(AGENT_METHOD_NAMES.session_load, &req);
        self.pending.insert(
            id,
            PendingRpc::LoadHistory {
                commands: None,
                thread_id: thread_id.to_string(),
                session_id: session_id.to_string(),
            },
        );
        let _ = self.transport.process.on_writable();
        true
    }

    fn send_prompt(
        &mut self,
        thread_id: &str,
        turn: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: crate::harness::PromptAttachments<'_>,
        text: &str,
    ) {
        if self
            .session_modes
            .limited
            .as_ref()
            .is_some_and(|limited| limited.probes_session())
            && (self.transport.eof || !self.transport.inbox.is_empty() || !self.transport.process.output_drained())
        {
            self.session_modes.failures.push(review::failed(thread_id, turn));
            return;
        }
        self.session_modes.suggestion_source = self
            .session_modes
            .suggestions_enabled
            .then(|| (turn, session_id.into()));
        let id = self.prompt_request(session_id, context, attachments, text);
        if let Some(limited) = &mut self.session_modes.limited {
            limited.prompt_sent();
        }
        self.pending.insert(
            id,
            PendingRpc::Prompt {
                thread_id: thread_id.to_string(),
                session_id: session_id.to_owned(),
                turn,
                mode: self.session_current_mode(session_id).map(str::to_owned),
                question_calls: HashMap::new(),
                prompt_calls: PromptCalls::default(),
                workers: self
                    .dialect
                    .worker_links(session_id)
                    .map(|links| WorkerTurn::new(session_id, links)),
                steer: None,
            },
        );
        let _ = self.transport.process.on_writable();
    }

    fn requires_steer_confirmation(&self) -> bool {
        self.caps.prompt_steering
    }

    fn can_steer(&self, session_id: &str) -> bool {
        if self.session_modes.limited.is_some() {
            return false;
        }
        if !self.caps.prompt_steering {
            return self.capabilities().supports_steering;
        }
        self.steerable_prompt(session_id).is_some()
    }

    fn steer(
        &mut self,
        thread_id: &str,
        steer: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: crate::harness::PromptAttachments<'_>,
        text: &str,
    ) {
        if self.session_modes.limited.is_some() {
            return;
        }
        if self.caps.prompt_steering {
            let Some(previous) = self
                .steerable_prompt(session_id)
                .filter(|_| self.thread_for_session(session_id) == Some(thread_id))
            else {
                return;
            };
            let Some(mut pending) = self.pending.remove(&previous) else {
                return;
            };
            if let PendingRpc::Prompt { steer: slot, .. } = &mut pending {
                *slot = Some(PromptSteer {
                    previous,
                    number: steer,
                });
            }
            let id = self.prompt_request(session_id, context, attachments, text);
            self.pending.insert(id, pending);
            let _ = self.transport.process.on_writable();
            return;
        }
        if !self.initialized || !self.caps.steering {
            return;
        }
        let Some(method) = self.dialect.steering_method() else {
            return;
        };
        let params = json!({
            "sessionId": session_id,
            "prompt": prompt_blocks(
                context,
                attachments.images,
                attachments.documents,
                self.caps.embedded_context,
                text,
            ),
        });
        let id = self.transport.send_request(method, &params);
        self.pending.insert(
            id,
            PendingRpc::Steer {
                thread_id: thread_id.to_string(),
                steer,
            },
        );
        let _ = self.transport.process.on_writable();
    }

    fn subagent_controls(&self, session_id: &str) -> Option<crowbar_protocol::lever::SubagentControls> {
        use crowbar_protocol::lever::SubagentControls;
        let launch = self.child_launchers.get(session_id)?;
        let run = launch.control_run?;
        if launch.status != ChildStatus::Active
            || self.session_to_thread.contains_key(session_id)
            || !self.child_to_thread.contains_key(session_id)
            || self.is_prompt_worker(session_id)
        {
            return None;
        }
        if launch.stopping {
            return Some(SubagentControls::stopping(run));
        }
        Some(if launch.running && launch.cancel_granted {
            SubagentControls::stop_only(run, "This harness doesn’t accept messages for individual subagents.")
        } else {
            SubagentControls {
                run,
                stop: false,
                steer: false,
                stopping: false,
                reason: Some("This harness hasn’t enabled Stop or messages for this subagent.".into()),
            }
        })
    }

    fn stop_subagent(&mut self, session_id: &str) -> bool {
        if !self.subagent_controls(session_id).is_some_and(|c| c.stop) {
            return false;
        }
        if let Some(launch) = self.child_launchers.get_mut(session_id) {
            launch.stopping = true;
        }
        self.cancel_session(session_id);
        true
    }

    fn cancel_session(&mut self, session_id: &str) {
        if self.is_prompt_worker(session_id) && !self.session_to_thread.contains_key(session_id) {
            return;
        }
        if let Some(thread_id) = self.session_to_thread.get(session_id).cloned()
            && let Some(calls) = self.prompt_calls(&thread_id)
        {
            calls.stopping = true;
            calls.cancel_reason = None;
        }
        if let Some(run) = self
            .child_launchers
            .get_mut(session_id)
            .and_then(|launch| launch.runs.last_mut())
            && !run.replaced
            && run.end.is_none()
        {
            run.stop_asked = true;
        }
        self.notify_cancel(session_id);
    }

    fn answer_permission(&mut self, handle: u64, answer: Option<&str>) -> bool {
        let Some(permission) = self.permissions.get(&handle) else {
            return false;
        };
        let selection = match (&permission.request, answer) {
            (_, None) | (PendingRequest::Questions(_), Some("no")) => None,
            (PendingRequest::Questions(_), Some(_)) => return false,
            (PendingRequest::Tool { options, .. }, Some(answer)) => {
                let Some((_, id)) = options.iter().find(|(ours, _)| ours == answer) else {
                    return false;
                };
                Some(SelectedPermissionOutcome::new(id.clone()))
            }
        };
        let Some(permission) = self.permissions.remove(&handle) else {
            return false;
        };
        if let Some(selected) = selection {
            self.transport.send_result_response(
                permission.rpc_id,
                RequestPermissionResponse::new(RequestPermissionOutcome::Selected(selected)),
            );
        } else {
            permission.cancel(&mut self.transport);
        }
        let _ = self.transport.process.on_writable();
        true
    }

    fn mode_covers_request(&self, handle: u64, mode: &str) -> bool {
        let Some(Permission {
            request: PendingRequest::Tool { covered, options },
            ..
        }) = self.permissions.get(&handle)
        else {
            return false;
        };
        options.iter().any(|(answer, _)| answer == "once")
            && match (covered, mode) {
                (Covered::InFullAccess | Covered::WhenWritable, crate::harness::FULL_ACCESS) => {
                    self.dialect.answers_in_full_access()
                }
                (Covered::WhenWritable, "ask-first" | "accept-edits" | "auto") => true,
                _ => false,
            }
    }

    fn answer_question(&mut self, handle: u64, responses: &BTreeMap<String, String>) -> bool {
        let Some(forms) = self.dialect.question_forms() else {
            return false;
        };
        let Some(Permission {
            request: PendingRequest::Questions(questions),
            ..
        }) = self.permissions.get(&handle)
        else {
            return false;
        };
        let action = forms.answer(questions, responses);
        let Some(permission) = self.permissions.remove(&handle) else {
            return false;
        };
        self.transport
            .send_result_response(permission.rpc_id, CreateElicitationResponse::new(action));
        let _ = self.transport.process.on_writable();
        true
    }

    fn probing_models(&self) -> bool {
        !self.probing_models.is_empty()
    }

    fn probe_models(&mut self, cwd: &str) {
        if self.session_modes.limited.is_some() || !self.probing_models.insert(cwd.to_string()) {
            return;
        }
        let req = NewSessionRequest::new(PathBuf::from(cwd));
        let id = self.transport.send_request(AGENT_METHOD_NAMES.session_new, &req);
        self.pending
            .insert(id, PendingRpc::ProbeModels { cwd: cwd.to_string() });
        let _ = self.transport.process.on_writable();
    }

    fn probe_efforts(&mut self, cwd: &str, model: &str) {
        let target = EffortTarget::new(cwd, model);
        if self.session_modes.limited.is_some() || !self.probing_efforts.insert(target.clone()) {
            return;
        }
        let req = NewSessionRequest::new(PathBuf::from(cwd));
        let id = self.transport.send_request(AGENT_METHOD_NAMES.session_new, &req);
        self.pending.insert(id, PendingRpc::ProbeEffortSession { target });
        let _ = self.transport.process.on_writable();
    }

    fn take_new_probe_sessions(&mut self) -> Vec<String> {
        std::mem::take(&mut self.new_probe_sessions)
    }

    fn set_session_model(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, model: &str) {
        if self.session_modes.limited.is_some() {
            return;
        }
        let config_id = self.model_config_id.as_deref().unwrap_or("model");
        let req = SetSessionConfigOptionRequest::new(
            SessionId::new(session_id.to_string()),
            SessionConfigId::new(config_id.to_string()),
            model,
        );
        let id = self
            .transport
            .send_request(AGENT_METHOD_NAMES.session_set_config_option, &req);
        self.pending.insert(
            id,
            PendingRpc::SetModel {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                model: model.to_string(),
            },
        );
        let _ = self.transport.process.on_writable();
    }

    fn set_session_mode(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, mode: &str) {
        if self.session_modes.limited.is_some() {
            return;
        }
        let config_id = self.mode_config_id.clone().unwrap_or_else(|| "mode".to_string());
        let value = match self.dialect.harness_mode(mode) {
            Some(value) => value,
            None if self.dialect.requires_mode_confirmation() => {
                self.session_modes.failures.push(HarnessEvent::ModeSetFailed {
                    thread_id: thread_id.into(),
                    turn,
                    message: "Choose a mode offered by this harness.".into(),
                });
                return;
            }
            None => mode,
        };
        let req = SetSessionConfigOptionRequest::new(
            SessionId::new(session_id.to_string()),
            SessionConfigId::new(config_id),
            value,
        );
        self.invalidate_mode(session_id);
        self.session_modes.full_access.remove(session_id);
        let id = self
            .transport
            .send_request(AGENT_METHOD_NAMES.session_set_config_option, &req);
        self.pending.insert(
            id,
            PendingRpc::SetMode {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                mode: mode.to_string(),
            },
        );
        let _ = self.transport.process.on_writable();
    }

    fn set_session_effort(&mut self, thread_id: &str, turn: u64, session_id: &str, effort: &str) {
        if self.session_modes.limited.is_some() {
            return;
        }
        let config_id = self
            .session_effort_config_ids
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| "effort".to_string());
        let req = SetSessionConfigOptionRequest::new(
            SessionId::new(session_id.to_string()),
            SessionConfigId::new(config_id),
            effort,
        );
        let id = self
            .transport
            .send_request(AGENT_METHOD_NAMES.session_set_config_option, &req);
        self.pending.insert(
            id,
            PendingRpc::SetEffort {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                effort: effort.to_string(),
            },
        );
        let _ = self.transport.process.on_writable();
    }

    fn is_listing_sessions(&self) -> bool {
        self.listing_sessions
    }

    fn abandon_list_sessions(&mut self) {
        self.pending
            .retain(|_, pending| !matches!(pending, PendingRpc::ListSessions { .. }));
        self.listing_sessions = false;
        self.live_sessions_acc.clear();
        self.live_sessions_seen.clear();
    }

    fn list_sessions(&mut self) -> bool {
        if !self.capabilities().supports_list_sessions || self.listing_sessions {
            return false;
        }
        self.listing_sessions = true;
        self.live_sessions_acc.clear();
        self.live_sessions_seen.clear();
        let req = ListSessionsRequest::new();
        let id = self.transport.send_request(AGENT_METHOD_NAMES.session_list, &req);
        self.pending.insert(
            id,
            PendingRpc::ListSessions {
                page: 0,
                prev_cursor: None,
            },
        );
        let _ = self.transport.process.on_writable();
        true
    }

    fn remember_tool_ids(&mut self, thread_id: &str, ids: Vec<String>) {
        self.thread_tool_ids
            .entry(thread_id.to_string())
            .or_default()
            .extend(ids);
    }

    fn remember_subagents(&mut self, thread_id: &str, sessions: HashMap<String, Option<u64>>) {
        for id in sessions.into_keys() {
            if !id.is_empty() {
                self.thread_subagent_ids
                    .entry(thread_id.to_string())
                    .or_default()
                    .insert(id);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    pub(crate) use super::format::{extract_effort, extract_model_catalog, extract_modes};
    pub(crate) use super::history::HistoryBuilder;

    pub(crate) fn handle_message(
        harness: &mut super::AcpHarness,
        value: serde_json::Value,
        events: &mut Vec<crate::harness::HarnessEvent>,
    ) {
        harness.handle_message(value, events);
    }
}

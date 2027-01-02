//! Direct adapter driving Claude Code over its bidirectional `stream-json`
//! NDJSON stdio protocol behind Lever's [`Harness`] port.

mod background;
mod caller;
mod discovery;
mod events;
mod failure;
pub(crate) mod format;
mod history;
mod permissions;
pub(crate) mod probe;
mod protocol;
mod review;
pub(crate) mod sandbox;
pub(crate) use review::supports_limited;
mod schedule;
mod session;
mod settings;
pub(crate) use settings::import_mcp;
mod switches;
mod transcript;
pub(crate) mod transport;
mod workflow;

#[cfg(test)]
mod tests;

use crate::actions::ActionPermission;
use crate::harness::{
    AccountRequest, Departing, EffortSelector, EffortTarget, Failure, FirstTitleTiming, GivenInstructions,
    GuidanceFiles, Harness, HarnessCapabilities, HarnessCommand, HarnessConfig, HarnessEvent, HarnessKindSpec,
    HarnessLaunchOptions, HarnessSpawnError, InstructionChannel, InstructionPrefix, ModelCatalog, ModelOption,
    Switches, TurnOutcome,
};
use crate::mcp::McpServerSpec;
use crate::sys::normalize_lexical;
use crowbar_protocol::lever::{
    CLAUDE_CONFIG_DIR_ENV, DEFAULT_CLAUDE_CODE_PROGRAM, HarnessInstanceConfig, HarnessKind, InstanceModelsConfig,
    ProjectCopy, RequestQuestion, StartFailure,
};
pub(crate) use discovery::discoverer;
use format::{
    crowbar_mcp_tool_name, format_exit_plan_mode, format_permission_request, format_tool_call,
    format_tool_result_detail, from_claude_mode, initialize_account, opened_file, parse_ask_user_question,
    parse_initialize_catalog, parse_initialize_commands, single_choice_answers_map, structured_question_answers_map,
    to_claude_mode, tool_result_images,
};
use protocol::{
    CanUseToolRequest, allow_control_response, background_task_request, cancel_async_message_request,
    deny_control_response, error_control_response, flag_settings_request, initialize_request, interrupt_request,
    is_valid_uuid, new_uuid_v4, parse_can_use_tool, question_updated_input, session_permission_updates,
    set_model_request, set_permission_mode_request, stop_task_request, user_message_line,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use transport::{ClaudeTransport, prepare_spawn_env, probe_args};

/// Oldest Claude Code version Lever supports (`2.1.49` effort levels, `2.1.111`
/// `auto` mode without opt-in flag & `xhigh`, `<=2.1.144` `apply_flag_settings`,
/// `2.1.211` `forwardSubagentText`, `2.1.285` background subagent `can_use_tool`
/// stdio routing).
pub(crate) const MIN_CLAUDE_CODE_VERSION: (u64, u64, u64) = (2, 1, 285);

const BUILTIN_INSTANCE_ID: &str = crowbar_protocol::lever::CLAUDE_CODE_INSTANCE_ID;
const SMALL_TITLE_MODEL: &str = "haiku";
const KEEP_CONFIGURED_VERSION_ENV: &[&str] = &[CLAUDE_CONFIG_DIR_ENV];

pub(crate) fn builtin_instance() -> HarnessInstanceConfig {
    HarnessInstanceConfig {
        id: BUILTIN_INSTANCE_ID.to_string(),
        kind: HarnessKind::ClaudeCode,
        name: "Claude Code".to_string(),
        accent: HarnessKind::ClaudeCode.default_accent().to_string(),
        enabled: false,
        program: DEFAULT_CLAUDE_CODE_PROGRAM.to_string(),
        config_dir: None,
        args: HarnessKind::ClaudeCode
            .default_args()
            .iter()
            .map(|a| (*a).to_string())
            .collect(),
        env: BTreeMap::new(),
        sensitive_env: Vec::new(),
        free_hosted_models: false,
        background_compaction: None,
        prompt_suggestions: true,
        models: InstanceModelsConfig::default(),
        watch_paths: Vec::new(),
    }
}

fn spawn_claude(config: &HarnessConfig, options: HarnessLaunchOptions) -> Result<Box<dyn Harness>, HarnessSpawnError> {
    Ok(Box::new(ClaudeHarness::spawn_with_options(config, options)?))
}

fn claude_skills_dir(instance: &HarnessInstanceConfig, home_dir: &Path, _xdg_config_dir: &Path) -> Option<PathBuf> {
    let base = crate::harness::instance_config_dir(instance, Some(CLAUDE_CONFIG_DIR_ENV), home_dir)
        .unwrap_or_else(|| crate::harness::instance_home_dir(instance, home_dir).join(".claude"));
    Some(base.join("skills"))
}

fn given_dir(config: &HarnessConfig) -> Option<PathBuf> {
    let home = config.home_dir();
    let mut given = config.env.iter().rev().filter(|(key, _)| key == CLAUDE_CONFIG_DIR_ENV);
    let given = given.next().map(|(_, value)| value.trim()).filter(|s| !s.is_empty())?;
    let given = crowbar_protocol::lever::expand_tilde_from(given, Some(home.as_os_str()));
    Some(home.join(given))
}

fn configured_dir(config: &HarnessConfig) -> PathBuf {
    given_dir(config).unwrap_or_else(|| config.home_dir().join(".claude"))
}

pub(crate) fn account_variable(name: &str) -> bool {
    settings::VARIABLES.contains(&name)
}

pub(crate) fn private_account(sensitive_env: &[String]) -> bool {
    sensitive_env.iter().any(|key| account_variable(key))
}

pub(crate) fn private_session_matches(config: &HarnessConfig, saved: &str) -> bool {
    saved == private_store_key(&configured_dir(config))
}

pub(crate) fn limited_store_key(config: &HarnessConfig, sensitive_env: &[String]) -> String {
    let dir = configured_dir(config);
    if private_account(sensitive_env) {
        private_store_key(&dir)
    } else {
        store_key(&dir)
    }
}

fn private_store_key(dir: &Path) -> String {
    let canonical = crate::harness::canonicalize_best_effort(dir);
    let fingerprint = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    format!("claude:store:{fingerprint:x}")
}

fn store_key(dir: &Path) -> String {
    let canonical = crate::harness::canonicalize_best_effort(dir);
    format!("claude:home:{}", canonical.to_string_lossy())
}

const ANOTHER_STORE: &str = "Restore the original Claude Code account folder to continue this thread.";

fn claude_continuation_key(instance: &HarnessInstanceConfig, home_dir: &Path) -> String {
    if private_account(&instance.sensitive_env) {
        return format!("claude:private-instance:{}", instance.id);
    }
    store_key(&instance.claude_home(home_dir))
}

/// Description of the Claude Code harness kind.
pub(crate) const HARNESS_SPEC: HarnessKindSpec = HarnessKindSpec {
    identifies_task_caller: true,
    limited_efforts: &["low", "medium", "high", "xhigh", "max"],
    default_accent: HarnessKind::ClaudeCode.default_accent(),
    builtin_id: Some(BUILTIN_INSTANCE_ID),
    allow_builtin_suffix: false,
    builtin_instance: Some(builtin_instance),
    isolates_added_config_dir: HarnessKind::ClaudeCode.isolates_added_config_dir(),
    supports_free_hosted_models: HarnessKind::ClaudeCode.supports_free_hosted_models(),
    tracks_signin: HarnessKind::ClaudeCode.tracks_signin(),
    live_models_imply_signin: false,
    min_version: Some(MIN_CLAUDE_CODE_VERSION),
    version_args: |_| Some(&[]),
    version_probe_scrub_inherited_env: transport::SCRUBBED_CLAUDE_ENV,
    version_probe_keep_configured_env: KEEP_CONFIGURED_VERSION_ENV,
    signin_env_vars: probe::CLAUDE_CODE_SIGNIN_VARS,
    detect_local_signin: probe::detect_claude_code_signin,
    account_probe_needs_keyring: false,
    signin_in_keyring: false,
    probe_account: Some(probe::probe_claude_account),
    small_title_model: Some(SMALL_TITLE_MODEL),
    first_title_timing: FirstTitleTiming::OnFirstMessage,
    spawn: spawn_claude,
    sweep_at_start: Some(transport::sweep_stale_mcp_configs),
    skills_dir: claude_skills_dir,
    also_reads_skills: &[],
    instructions: InstructionChannel::EachStart,
    guidance_files: GuidanceFiles {
        names: &[&["CLAUDE.md"], &[".claude/CLAUDE.md"], &["CLAUDE.local.md"]],
        within_repository: false,
    },
    settings_files: settings::FILES,
    person_settings: settings::of_person,
    person_settings_variables: &settings::VARIABLES,
    continuation_key: claude_continuation_key,
    default_mode: HarnessKind::ClaudeCode.default_mode(),
    known_modes: &format::CLAUDE_MODES,
    models_follow_cwd: false,
    typed_switch: Some(switches::typed_switch),
    native_image_generator: None,
};

const _: () = assert!(HARNESS_SPEC.small_title_model.is_some() == HarnessKind::ClaudeCode.has_small_title_model());

enum PendingControl {
    Context {
        session_id: String,
    },
    InitializeProbe(AccountRequest),
    InitializeThread {
        request: AccountRequest,
        thread_id: String,
        turn: u64,
        session_id: String,
        afresh: bool,
        requested_hooks: bool,
    },
    SetModel {
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        model: String,
        before: Option<String>,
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
        ultracode: Option<u64>,
    },
    ProbeModel(String),
    ProbeSwitches(String),
    StartSession(u64, Box<PendingSessionStart>),
    CheckModel {
        thread_id: String,
        turn: Option<u64>,
        session_id: String,
        model: String,
        read: u64,
    },
    SwitchesSent {
        thread_id: String,
        asked: Switches,
        number: u64,
        typed: bool,
    },
    SetSwitches {
        thread_id: String,
        turn: u64,
        number: u64,
    },
    VerifySwitches {
        thread_id: String,
        turn: u64,
        number: u64,
    },
    ReadSwitches {
        thread_id: String,
        read: u64,
        typed: bool,
    },
    Interrupt {
        cancel_queued: bool,
        prompt: Option<String>,
    },
    CancelPrompt {
        uuid: String,
    },
    CancelAsyncMessage {
        steer_id: u64,
        uuid: String,
    },
    StopTask(Option<String>),
    MoveToBackground {
        call_id: String,
        task_id: String,
        turn: Option<u64>,
        stop: bool,
    },
}

struct PendingSessionStart {
    thread_id: String,
    session_id: String,
    afresh: bool,
    catalog: ModelCatalog,
    mode: String,
}

#[derive(Debug, Clone)]
struct PendingSessionSpawn {
    thread_id: String,
    turn: u64,
    cwd: String,
    mcp_servers: Vec<McpServerSpec>,
}

enum PendingPermission {
    Tool {
        request_id: String,
        tool_use_id: Option<String>,
        orig_input: Value,
        session_updates: Vec<Value>,
    },
    Plan {
        request_id: String,
        tool_use_id: Option<String>,
        orig_input: Value,
    },
    Question {
        request_id: String,
        tool_use_id: Option<String>,
        orig_input: Value,
        questions: Vec<RequestQuestion>,
        raw_question_keys: Vec<String>,
        single_choice_ids: Vec<String>,
    },
}

/// A turn Claude Code runs with no prompt from Lever.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum OwnTurn {
    #[default]
    None,
    /// Its run has no turn yet, because a message's turn has still to end.
    Starting,
    Unattributed,
    Working,
    /// Lever told it to stop then and shows nothing more of it.
    Abandoned(std::time::Instant),
}

impl OwnTurn {
    fn starting(self) -> bool {
        matches!(self, Self::Starting | Self::Unattributed)
    }
}

struct PendingSteer {
    steer_id: u64,
    uuid: String,
    cancel_sent: bool,
    hurried: bool,
}

enum SteerStream {
    Main,
    JoinedCallback,
    AwaitingInit(String),
}

struct LateSteers {
    prior: TurnOutcome,
    commands: HashSet<String>,
    stream: SteerStream,
}

#[derive(Default)]
struct PendingPrompt {
    late_steers: Option<LateSteers>,
    behind_report: Option<(u64, String)>,
    request: Option<crate::harness::BackgroundRequest>,
    stopping: bool,
    cancel_sent: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunState {
    Working,
    Finishing,
    Stopping,
    Ended,
}

struct SubagentOwner {
    workflow_folder: Option<String>,
    reported: bool,
    ambiguous: bool,
    control_run: u64,
    parent: Option<String>,
    stop: bool,
    refused: bool,
    thread: String,
    retired_turn: Option<u64>,
    native_task: String,
    run: Option<String>,
    state: RunState,
}

impl SubagentOwner {
    fn ended(&self, tasks: &HashMap<String, Self>) -> bool {
        self.state == RunState::Ended
            || self
                .parent
                .as_ref()
                .is_some_and(|id| tasks.get(id).is_none_or(|parent| parent.state == RunState::Ended))
    }
}

#[derive(Debug, Clone)]
struct PendingSubagentLaunch {
    resume: Option<String>,
    title: Option<String>,
    prompt: Option<String>,
}

/// Live Claude Code adapter driven over stdio NDJSON.
pub(crate) struct ClaudeHarness {
    config: HarnessConfig,
    options: HarnessLaunchOptions,
    session_store: Option<String>,
    home: PathBuf,
    plans_dir: PathBuf,
    is_probe_slot: bool,
    transport: Option<ClaudeTransport>,
    startup_output: std::cell::Cell<Option<crate::harness::OffProtocolTail>>,
    history: Option<history::Load>,
    /// Earlier processes of this harness that were stopped and have yet to end.
    departing: Vec<Departing>,
    in_cgroup: bool,
    initialized: bool,
    pending_events: VecDeque<HarnessEvent>,
    pending_controls: HashMap<String, PendingControl>,
    pending_session: Option<PendingSessionSpawn>,
    instructions: Option<String>,
    limited: Option<review::Limited>,
    copy: Option<ProjectCopy>,
    caller: caller::ParentCalls,
    resuming_existing: bool,
    retried_fresh: bool,
    refused: Option<String>,
    session_initialized: bool,

    signed_in_as: Option<String>,
    cached_catalog: Option<ModelCatalog>,
    known_models: Vec<ModelOption>,
    cached_commands: Option<Vec<HarnessCommand>>,
    wanted_probe_models: bool,
    probing_models: bool,
    /// The working directory the last probe for Models was asked for.
    probe_cwd: String,
    probing_efforts: HashSet<EffortTarget>,

    thread_to_session: HashMap<String, String>,
    session_to_thread: HashMap<String, String>,
    session_models: HashMap<String, String>,
    session_modes: HashMap<String, String>,
    session_efforts: HashMap<String, EffortSelector>,
    session_current_effort: HashMap<String, String>,
    switches: switches::SwitchState,
    action_permissions: Vec<ActionPermission>,

    active_turn: Option<(u64, String)>,
    pending_prompt: PendingPrompt,
    prompt_uuid: Option<String>,
    prompt_taken: bool,
    prompt_hurried: bool,
    own_turn: OwnTurn,
    schedule: schedule::Schedule,
    background_work: bool,
    background_work_changed_at: Option<std::time::Instant>,
    suggestion_source: Option<(u64, String)>,
    deferred_turn_finish: Option<(u64, String, TurnOutcome)>,
    stop_requested: bool,
    api_failure: failure::ApiFailure,
    main_stream_session: Option<String>,
    main_stream_saw_text: bool,
    main_stream_saw_thinking: bool,
    main_thought_seq: u64,
    main_active_thought_id: Option<String>,
    pending_steers: Vec<PendingSteer>,
    step_work: background::StepWork,

    permissions: HashMap<u64, PendingPermission>,
    reader_permissions: Vec<permissions::Deferred>,
    next_permission: u64,

    emitted_tool_ids: HashSet<String>,
    tool_titles: HashMap<String, (String, bool)>,
    picture_calls: HashMap<String, Option<PathBuf>>,
    edit_calls: HashMap<String, PathBuf>,
    pending_plan_writes: HashMap<String, (PathBuf, String)>,
    tracked_plan_files: HashMap<String, String>,
    thread_tool_ids: HashMap<String, HashSet<String>>,

    thread_subagent_ids: HashMap<String, HashSet<String>>,
    pending_subagent_launches: HashMap<String, PendingSubagentLaunch>,
    launcher_to_task: HashMap<String, String>,
    task_to_thread: HashMap<String, SubagentOwner>,
    workflows: HashMap<String, workflow::Workflow>,
    workflow_exit: Option<std::time::Instant>,
    workflow_stop: bool,
    task_titles: HashMap<String, String>,
    latest_subagents: HashMap<String, String>,
    subagent_stream_saw_text: HashMap<String, bool>,
    tool_owner_subagent: HashMap<String, String>,
    buffered_child_messages: HashMap<String, Vec<Value>>,
}

impl ClaudeHarness {
    pub(crate) fn spawn_with_options(
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Self, HarnessSpawnError> {
        let home = config.home_dir();
        let dir = configured_dir(config);
        let session_store = if options.limited.is_some() {
            let key = limited_store_key(config, &options.sensitive_env);
            if options
                .session_continuation_key
                .as_ref()
                .is_some_and(|saved| saved != &key)
            {
                return Err(HarnessSpawnError::Harness(ANOTHER_STORE.into()));
            }
            Some(key)
        } else {
            private_account(&options.sensitive_env).then(|| private_store_key(&dir))
        };
        let plans_dir = dir.join("plans");

        let is_probe_slot = options.thread_id.is_none();
        let in_cgroup = options.cgroup_dir.is_some();

        let mut harness = Self {
            config: config.clone(),
            options: options.clone(),
            session_store,
            home,
            plans_dir,
            is_probe_slot,
            transport: None,
            startup_output: Default::default(),
            history: None,
            departing: Vec::new(),
            in_cgroup,
            initialized: !is_probe_slot,
            pending_events: VecDeque::new(),
            pending_controls: HashMap::new(),
            pending_session: None,
            instructions: None,
            limited: None,
            copy: None,
            caller: caller::ParentCalls::default(),
            resuming_existing: false,
            retried_fresh: false,
            refused: None,
            session_initialized: false,
            signed_in_as: None,
            cached_catalog: None,
            known_models: Vec::new(),
            cached_commands: None,
            wanted_probe_models: false,
            probing_models: false,
            probe_cwd: String::new(),
            probing_efforts: HashSet::new(),
            thread_to_session: HashMap::new(),
            session_to_thread: HashMap::new(),
            session_models: HashMap::new(),
            session_modes: HashMap::new(),
            session_efforts: HashMap::new(),
            session_current_effort: HashMap::new(),
            switches: switches::SwitchState::default(),
            action_permissions: options
                .mcp_server
                .as_ref()
                .map_or_default(|m| m.action_permissions.clone()),
            active_turn: None,
            pending_prompt: PendingPrompt::default(),
            prompt_uuid: None,
            prompt_taken: false,
            prompt_hurried: false,
            own_turn: OwnTurn::None,
            schedule: schedule::Schedule::default(),
            background_work: false,
            background_work_changed_at: None,
            suggestion_source: None,
            deferred_turn_finish: None,
            stop_requested: false,
            api_failure: failure::ApiFailure::default(),
            main_stream_session: None,
            main_stream_saw_text: false,
            main_stream_saw_thinking: false,
            main_thought_seq: 0,
            main_active_thought_id: None,
            pending_steers: Vec::new(),
            step_work: background::StepWork::default(),
            permissions: HashMap::new(),
            reader_permissions: Vec::new(),
            next_permission: 1,
            emitted_tool_ids: HashSet::new(),
            tool_titles: HashMap::new(),
            picture_calls: HashMap::new(),
            edit_calls: HashMap::new(),
            pending_plan_writes: HashMap::new(),
            tracked_plan_files: HashMap::new(),
            thread_tool_ids: HashMap::new(),
            thread_subagent_ids: HashMap::new(),
            pending_subagent_launches: HashMap::new(),
            launcher_to_task: HashMap::new(),
            task_to_thread: HashMap::new(),
            workflows: HashMap::new(),
            workflow_exit: None,
            workflow_stop: false,
            task_titles: HashMap::new(),
            latest_subagents: HashMap::new(),
            subagent_stream_saw_text: HashMap::new(),
            tool_owner_subagent: HashMap::new(),
            buffered_child_messages: HashMap::new(),
        };

        if is_probe_slot {
            harness.spawn_probe_transport()?;
        }
        Ok(harness)
    }

    fn spawn_probe_transport(&mut self) -> Result<(), HarnessSpawnError> {
        let mut args = probe_args();
        args.extend(self.config.args.iter().cloned());
        let (env_set, env_remove) = prepare_spawn_env(&self.config.env, None, None, true);
        let mut transport = ClaudeTransport::spawn(
            &self.config.name,
            &self.config.program,
            &args,
            transport::SpawnEnv {
                clear: false,
                set: &env_set,
                remove: &env_remove,
            },
            None,
            self.options.cgroup_dir.as_deref(),
            None,
        )?;
        self.in_cgroup = transport.is_in_cgroup();
        let req_id = transport.next_request_id();
        let request = AccountRequest::start();
        transport.send_json(&initialize_request(&req_id));
        self.pending_controls
            .insert(req_id, PendingControl::InitializeProbe(request));
        self.transport = Some(transport);
        Ok(())
    }
}

impl Harness for ClaudeHarness {
    fn keeps_model_connection(&self) -> bool {
        true
    }

    fn pid(&self) -> Option<u32> {
        self.transport.as_ref().map(|t| t.process.pid())
    }

    fn start_time(&self) -> Option<u64> {
        self.transport.as_ref().map(|t| t.process.started())
    }

    fn group_handle(&self) -> Option<std::sync::Arc<crate::sys::GroupHandle>> {
        self.transport.as_ref()?.process.group.clone()
    }

    fn stdout_fd(&self) -> Option<RawFd> {
        if self.workflow_exit.is_some() {
            return None;
        }
        self.transport
            .as_ref()
            .map(|t| t.process.stdout_fd())
            .or_else(|| self.history.as_ref().map(history::Load::fd))
    }

    fn stdin_fd(&self) -> Option<RawFd> {
        self.transport.as_ref().and_then(|t| t.process.stdin_fd())
    }

    fn wants_write(&self) -> bool {
        self.transport.as_ref().is_some_and(|t| t.process.wants_write())
    }

    fn on_writable(&mut self) -> bool {
        self.transport.as_mut().is_none_or(|t| t.process.on_writable())
    }

    fn on_readable(&mut self) -> Vec<HarnessEvent> {
        self.read_with_schedule_check(&|_| Err(caller::DENIED.into()))
    }

    fn read_with_schedule_check(&mut self, check: &dyn Fn(u64) -> Result<(), String>) -> Vec<HarnessEvent> {
        let mut events: Vec<HarnessEvent> = self.pending_events.drain(..).collect();
        if let Some(event) = self.history.as_ref().and_then(history::Load::poll) {
            self.history = None;
            events.push(event);
        }
        if events.iter().any(|ev| {
            matches!(
                ev,
                HarnessEvent::ModelsProbed { .. } | HarnessEvent::InitializeFailed { .. }
            )
        }) {
            self.probing_models = false;
        }
        let mut raw_messages = std::mem::take(&mut self.schedule.after_turn_change);
        let eof = if self.workflow_exit.is_some() {
            true
        } else if raw_messages.is_empty()
            && let Some(transport) = self.transport.as_mut()
        {
            transport.process.read_messages(|msg| raw_messages.push(msg))
        } else {
            false
        };
        let retried_before = self.retried_fresh;
        let mut messages = raw_messages.into_iter();
        while let Some(msg) = messages.next() {
            let before = events.len();
            self.handle_checked_message(msg, &mut events, check);
            if !eof
                && events[before..].iter().any(|ev| {
                    matches!(
                        ev,
                        HarnessEvent::OwnTurnBegan { .. } | HarnessEvent::OwnTurnFinished { .. }
                    )
                })
                && messages.as_slice().iter().any(schedule::requests_job)
            {
                self.schedule.after_turn_change = messages.collect();
                return events;
            }
        }
        let eof = eof
            || !self.workflows.is_empty() && self.transport.as_mut().is_some_and(|t| t.process.exited_after_output());
        workflow::poll_due(self, &mut events);
        if eof {
            self.reader_permissions.clear();
        } else {
            self.check_reader_permissions(&mut events);
        }
        self.schedule.expire(jiff::Timestamp::now().as_millisecond());
        let retried_during_messages = !retried_before && self.retried_fresh;
        if eof && self.transport.is_some() && !retried_during_messages {
            if workflow::finishing_at_exit(self, &mut events) {
                return events;
            }
            self.caller.close();
            for steer in std::mem::take(&mut self.pending_steers) {
                events.push(HarnessEvent::SteerUnconfirmed {
                    steer: steer.steer_id,
                    taken: false,
                });
            }
            if self.pending_prompt.late_steers.is_some()
                && let Some(outcome) = self.take_stop_or_failure()
                && let Some((turn, thread)) = self.active_turn.take()
            {
                self.deferred_turn_finish = Some((turn, thread, outcome));
            }
            self.flush_deferred_turn_finish(&mut events);
            if self.is_probe_slot && !self.initialized {
                events.push(HarnessEvent::InitializeFailed {
                    failure: "Claude Code exited before completing startup.".into(),
                });
            } else if !self.is_probe_slot && self.perform_missing_resume_retry(&mut events) {
                // Respawned fresh session; skip SessionFailed below.
            } else if !self.is_probe_slot && !self.session_initialized {
                if let Some(spawn) = self.pending_session.take() {
                    events.push(HarnessEvent::SessionFailed {
                        thread_id: spawn.thread_id,
                        turn: spawn.turn,
                        failure: Failure {
                            passing: self.fault().is_none().then_some(StartFailure::Exited),
                            ..if self.limited.as_ref().is_some_and(review::Limited::commands) {
                                crate::harness::task_failure::START.into()
                            } else {
                                "Claude Code exited before starting the session.".into()
                            }
                        },
                        no_models: false,
                    });
                } else {
                    events.push(HarnessEvent::Exited);
                }
            } else {
                events.push(HarnessEvent::Exited);
            }
        }
        events
    }

    fn fault(&self) -> Option<&str> {
        self.refused
            .as_deref()
            .or_else(|| self.transport.as_ref().and_then(|t| t.process.fault()))
    }

    fn off_protocol(&self) -> Option<crate::harness::OffProtocolTail> {
        self.transport
            .as_ref()
            .map(|t| t.process.off_protocol())
            .or_else(|| self.startup_output.take())
    }

    fn has_exited(&mut self) -> bool {
        if self.workflow_exit.is_some() || !self.schedule.after_turn_change.is_empty() {
            return false;
        }
        let exited = self.transport.as_mut().is_some_and(|t| {
            if self.workflows.is_empty() {
                t.process.has_exited()
            } else {
                t.process.exited_after_output()
            }
        });
        if !exited {
            return false;
        }
        self.caller.close();
        if !self.is_probe_slot && self.can_retry_missing_resume() {
            let mut events = Vec::new();
            // Drain final stdout lines before deciding whether to retry a missing resume.
            let mut raw_messages = Vec::new();
            if let Some(transport) = self.transport.as_mut() {
                let _ = transport.process.read_messages(|msg| raw_messages.push(msg));
            }
            for msg in raw_messages {
                self.handle_message(msg, &mut events);
            }
            if !self.retried_fresh {
                let _ = self.perform_missing_resume_retry(&mut events);
            }
            self.pending_events.extend(events);
            return false;
        }
        true
    }

    fn kill_tree(self: Box<Self>, keep_pids: &[u32]) {
        for departing in self.departing {
            let _ = departing.kill();
        }
        if let Some(transport) = self.transport {
            transport.kill_tree(keep_pids);
        }
    }

    fn finish_kill(self: Box<Self>, _: &[u32]) {
        for departing in self.departing {
            let _ = departing.kill();
        }
        if let Some(transport) = self.transport {
            transport.finish_kill();
        }
    }

    fn stop(self: Box<Self>) -> Vec<Departing> {
        let mut departing = self.departing;
        departing.extend(self.transport.and_then(ClaudeTransport::stop));
        departing
    }

    fn take_departing(&mut self) -> Vec<Departing> {
        std::mem::take(&mut self.departing)
    }

    fn is_initialized(&self) -> bool {
        self.initialized
    }

    fn has_pending_events(&self) -> bool {
        !self.pending_events.is_empty()
            || !self.schedule.after_turn_change.is_empty()
            || self.next_timeout() == Some(std::time::Duration::ZERO)
    }

    fn next_timeout(&self) -> Option<std::time::Duration> {
        self.schedule
            .timeout()
            .into_iter()
            .chain(self.workflows.values().filter_map(workflow::Workflow::timeout))
            .chain(self.reader_permissions.iter().map(permissions::Deferred::timeout))
            .min()
    }

    fn session_wait(&self) -> Option<std::sync::Arc<crowbar_protocol::lever::WaitWire>> {
        self.schedule.wait.clone()
    }

    fn scheduling(&self) -> bool {
        self.schedule.scheduling()
    }

    fn scheduled_session(&self) -> Option<&str> {
        if self.schedule.resumes_jobs() {
            self.session_for_thread(self.options.thread_id.as_deref()?)
        } else {
            None
        }
    }

    fn retiring_after_move(&mut self) {
        self.schedule.retiring = true;
    }

    fn schedule_recorded(&mut self, visible: &dyn Fn(&str) -> bool) {
        self.schedule.protect(visible);
        for request_id in std::mem::take(&mut self.schedule.hooks) {
            self.send_json(&serde_json::json!({"type":"control_response","response":{
                "subtype":"success","request_id":request_id,"response":{}
            }}));
        }
    }

    fn is_in_cgroup(&self) -> bool {
        self.in_cgroup
    }

    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            supports_modes: true,
            supports_steering: true,
            supports_list_sessions: false,
            supports_load_session: true,
            supports_delete_session: false,
            supports_prompt_images: true,
            supports_prompt_documents: true,
            supports_embedded_context: false,
            supports_resource_links: false,
            holds_prompt_during_subagent_request: false,
            ends_its_own_turns: true,
        }
    }

    fn prepare_copy(&mut self, copy: &ProjectCopy) {
        self.copy = Some(copy.clone());
    }

    fn session_for_thread(&self, thread_id: &str) -> Option<&str> {
        self.thread_to_session.get(thread_id).map(String::as_str)
    }

    fn thread_for_session(&self, session_id: &str) -> Option<&str> {
        self.session_to_thread.get(session_id).map(String::as_str)
    }

    fn request_call_session<'a>(
        &'a self,
        thread: &str,
        evidence: Option<&'a str>,
        tool: &str,
        arguments: &Value,
    ) -> Option<&'a str> {
        if self.stop_requested || self.active_thread_id() != Some(thread) {
            return None;
        }
        let owner = self.caller.request_session(evidence?, tool, arguments)?;
        if tool == crate::mcp::TOOL_SET_WAIT {
            return (self.main_has_wait_owner() || self.is_subagent_session(owner)).then_some(owner);
        }
        self.main_session_works().then_some(owner)
    }

    fn ordinary_read_session<'a>(&'a self, thread: &str, evidence: &'a str, arguments: &Value) -> Option<&'a str> {
        if self.stop_requested || !self.main_session_works() || self.active_thread_id() != Some(thread) {
            return None;
        }
        self.caller.ordinary_read_session(evidence, arguments)
    }

    fn task_calls_ready(&self) -> std::task::Poll<bool> {
        if self.pending_session.is_some()
            && self.pending_controls.values().any(|control| {
                matches!(
                    control,
                    PendingControl::InitializeThread {
                        requested_hooks: true,
                        ..
                    }
                )
            })
        {
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(self.caller.ready())
        }
    }

    fn claim_task_call(&mut self, evidence: &str, tool: &str, arguments: &Value, has_token: bool) -> bool {
        has_token && self.caller.claim(evidence, tool, arguments)
    }

    fn task_call_current(&self, session: &str, evidence: &str) -> bool {
        !self.stop_requested
            && (self.active_turn.is_some() || self.reporting_request().is_some())
            && self.caller.current(session, evidence)
    }

    fn begin_background_request(&mut self, request: crate::harness::BackgroundRequest) {
        if !self.prompt_taken && self.active_turn.as_ref().is_some_and(|(turn, _)| *turn == request.turn) {
            self.pending_prompt.request = Some(request);
        }
    }

    fn revoke_background_request(&mut self, turn: Option<u64>) {
        self.revoke_background_access(turn);
    }

    fn reporting_request(&self) -> Option<&crate::harness::BackgroundRequest> {
        if self.stop_requested || !self.runs_own_turn() {
            return None;
        }
        self.caller.reporting_request()
    }

    fn runs_own_turn(&self) -> bool {
        self.active_turn.is_none() && self.own_turn == OwnTurn::Working
    }

    fn own_turn_recorded(&mut self, turn: u64) {
        if self.runs_own_turn() {
            self.caller.own_turn_recorded(turn);
        }
    }

    fn starting_own_turn(&self) -> bool {
        self.active_turn.is_none()
            && (self.own_turn.starting()
                || self.caller.submitted_report()
                || self.schedule.delivering()
                || self.caller.report_announced().is_some())
    }

    fn own_turn_announced(&self) -> Option<std::time::Instant> {
        if self.own_turn.starting() || self.caller.submitted_report() || self.schedule.delivering() {
            return None;
        }
        self.caller.report_announced()
    }

    fn abandon_own_turn(&mut self, session_id: &str) {
        self.cancel_prompt(session_id, None);
        self.drop_own_turn();
    }

    fn own_turn_abandoned(&self) -> Option<std::time::Instant> {
        match self.own_turn {
            OwnTurn::Abandoned(since) => Some(since),
            _ => None,
        }
    }

    fn has_background_work(&self) -> bool {
        self.background_work || self.own_turn != OwnTurn::None
    }

    fn background_work_changed_at(&self) -> Option<std::time::Instant> {
        self.background_work_changed_at
    }

    fn is_subagent_session(&self, session_id: &str) -> bool {
        self.task_to_thread.contains_key(session_id)
    }

    fn own_session_ids(&self) -> Vec<String> {
        self.thread_to_session.values().cloned().collect()
    }

    fn launcher_of(&self, child_session_id: &str) -> Option<&str> {
        self.task_to_thread.get(child_session_id)?.parent.as_deref()
    }

    fn retired_turn_of(&self, child_session_id: &str) -> Option<u64> {
        self.task_to_thread.get(child_session_id)?.retired_turn
    }

    fn session_current_model(&self, session_id: &str) -> Option<&str> {
        self.session_models.get(session_id).map(String::as_str)
    }

    fn session_current_mode(&self, session_id: &str) -> Option<&str> {
        self.session_modes.get(session_id).map(String::as_str)
    }

    fn session_effort(&self, session_id: &str) -> Option<&EffortSelector> {
        self.session_efforts.get(session_id)
    }

    fn session_switches(&self, session_id: &str) -> Option<Switches> {
        self.switches_in(session_id)
    }

    fn switches_settled(&self, session_id: &str) -> bool {
        self.settled_in(session_id)
    }

    fn session_continuation_key(&self) -> Option<&str> {
        self.session_store.as_deref()
    }

    fn opening_session(&self) -> bool {
        self.limited.is_some() && self.pending_session.is_some()
    }

    fn session_process_cwd(&self) -> Option<PathBuf> {
        self.pid().map(|pid| PathBuf::from(format!("/proc/{pid}/cwd")))
    }

    fn instruction_prefix(&self, cwd: &str) -> Option<InstructionPrefix> {
        if self.options.unsaved || self.options.limited.is_some() {
            return None;
        }
        session::appended_prompt(&self.config.args, cwd)
    }

    fn prepare_instructions(&mut self, given: GivenInstructions) -> Result<(), String> {
        self.instructions = given.text;
        Ok(())
    }

    fn ensure_session(
        &mut self,
        thread_id: &str,
        turn: u64,
        cwd: &str,
        existing_session_id: Option<&str>,
        mcp_servers: &[McpServerSpec],
    ) {
        if self.thread_to_session.contains_key(thread_id) {
            return;
        }
        let spawn = PendingSessionSpawn {
            thread_id: thread_id.to_string(),
            turn,
            cwd: cwd.to_string(),
            mcp_servers: mcp_servers.to_vec(),
        };
        let (session_id, resume, afresh) = match existing_session_id {
            Some(sid) if is_valid_uuid(sid) => {
                let saved = self.options.session_continuation_key.as_deref();
                let matches = match self.session_store.as_deref() {
                    Some(current) => {
                        saved == Some(current)
                            && current == limited_store_key(&self.config, &self.options.sensitive_env)
                    }
                    None => saved.is_none_or(|key| key == store_key(&configured_dir(&self.config))),
                };
                if !matches {
                    self.pending_events.push_back(HarnessEvent::SessionFailed {
                        thread_id: thread_id.into(),
                        turn,
                        failure: ANOTHER_STORE.into(),
                        no_models: false,
                    });
                    return;
                }
                self.resuming_existing = true;
                self.retried_fresh = false;
                (sid.to_string(), true, false)
            }
            Some(_) => {
                self.resuming_existing = false;
                self.retried_fresh = false;
                (new_uuid_v4(), false, true)
            }
            None => {
                self.resuming_existing = false;
                self.retried_fresh = false;
                (new_uuid_v4(), false, false)
            }
        };
        self.pending_session = Some(spawn.clone());
        if let Err(err) = self.spawn_thread_process(&spawn, session_id, resume, afresh) {
            self.pending_session = None;
            self.resuming_existing = false;
            self.pending_events.push_back(HarnessEvent::SessionFailed {
                thread_id: thread_id.to_string(),
                turn,
                failure: err.into(),
                no_models: false,
            });
        }
    }

    fn load_session_history(
        &mut self,
        thread_id: &str,
        session_id: &str,
        cwd: &str,
        _mcp_servers: &[McpServerSpec],
    ) -> bool {
        if self.options.thread_id.as_deref() != Some(thread_id)
            || self.options.unsaved
            || self.options.limited.is_some()
            || self.session_store.is_some()
            || self.options.image_generation.is_some()
            || self.transport.is_some()
            || self.history.is_some()
        {
            return false;
        }
        self.history = history::Load::start(
            &self.config,
            self.options.session_continuation_key.clone(),
            thread_id,
            session_id,
            cwd,
        );
        if self.history.is_none() {
            self.pending_events.push_back(history::failed(thread_id));
        }
        true
    }

    fn delete_session(&mut self, _thread_id: &str, _session_id: &str) -> bool {
        false
    }

    fn detach_session(&mut self, thread_id: &str, _retired_turn: Option<u64>) {
        self.history = None;
        if let Some(old_sid) = self.thread_to_session.remove(thread_id) {
            self.session_to_thread.remove(&old_sid);
            self.session_models.remove(&old_sid);
            self.session_modes.remove(&old_sid);
            self.session_efforts.remove(&old_sid);
        }
        self.pending_session = None;
        self.reset_thread_ephemeral();
        if let Some(transport) = self.transport.take() {
            self.depart(transport);
        }
    }

    fn forget_session(&mut self, thread_id: &str) {
        self.detach_session(thread_id, None);
        self.caller = caller::ParentCalls::default();
        self.thread_tool_ids.remove(thread_id);
        self.thread_subagent_ids.remove(thread_id);
        self.tracked_plan_files.clear();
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
        self.stop_requested = false;
        self.api_failure.begin_prompt(
            session_id,
            self.signed_in_as.as_deref(),
            self.session_models.get(session_id).map(String::as_str),
            jiff::Timestamp::now().as_second(),
        );
        if !self.runs_own_turn() {
            self.reset_main_stream();
        }
        self.forget_context_request();
        self.suggestion_source = None;
        self.active_turn = Some((turn, thread_id.to_string()));
        self.pending_prompt = PendingPrompt::default();
        self.prompt_taken = false;
        self.prompt_hurried = false;
        let switched = self.typed_switch(thread_id, session_id, text);
        let text = switched.unwrap_or(text);
        let msg_uuid = new_uuid_v4();
        self.caller.begin(&msg_uuid);
        self.prompt_uuid = Some(msg_uuid.clone());
        let line = user_message_line(
            session_id,
            &msg_uuid,
            context,
            attachments.images,
            attachments.documents,
            text,
        );
        self.send_json(&line);
    }

    fn requires_steer_confirmation(&self) -> bool {
        true
    }

    fn hurry_message(&mut self) {
        if let Some(steer) = self.pending_steers.last_mut() {
            steer.hurried = true;
        } else {
            self.prompt_hurried = true;
        }
        self.free_step();
    }

    fn terminal_command<'a>(&self, _call: &str, _title: Option<&'a str>, detail: Option<&'a str>) -> Option<&'a str> {
        detail
    }

    fn stop_moved_command(&mut self, harness_call_id: &str) {
        self.stop_moved_tasks(Some(harness_call_id));
    }

    fn can_steer(&self, session_id: &str) -> bool {
        self.options.limited.is_none()
            && self.active_turn.is_some()
            && self.deferred_turn_finish.is_none()
            && self
                .pending_prompt
                .late_steers
                .as_ref()
                .is_none_or(|late| late.prior == TurnOutcome::Done)
            && !self.stop_requested
            && self.session_to_thread.contains_key(session_id)
    }

    fn steer(
        &mut self,
        _thread_id: &str,
        steer: u64,
        session_id: &str,
        context: Option<&str>,
        attachments: crate::harness::PromptAttachments<'_>,
        text: &str,
    ) {
        if !self.can_steer(session_id) {
            self.pending_events.push_back(HarnessEvent::SteerAnswered {
                steer,
                taken: Err("The turn is no longer accepting steers.".to_string()),
            });
            return;
        }
        self.switches.said(text);
        let steer_uuid = new_uuid_v4();
        self.pending_steers.push(PendingSteer {
            steer_id: steer,
            uuid: steer_uuid.clone(),
            cancel_sent: false,
            hurried: false,
        });
        let line = user_message_line(
            session_id,
            &steer_uuid,
            context,
            attachments.images,
            attachments.documents,
            text,
        );
        self.send_json(&line);
    }

    fn cancel_prompt(&mut self, session_id: &str, turn: Option<u64>) {
        if self.main_session_id() != Some(session_id) {
            return;
        }
        if let Some(turn) = turn {
            self.stop_deferred_prompt(Some(turn));
            let pending = self
                .pending_prompt
                .behind_report
                .as_ref()
                .is_some_and(|(id, _)| *id == turn);
            if !pending && self.active_turn.as_ref().is_none_or(|(id, _)| *id != turn) {
                return;
            }
            if !self.prompt_taken && (pending || self.caller.expects_report() || self.schedule.delivering()) {
                self.withdraw_prompt();
                return;
            }
        } else if !self.runs_own_turn() {
            return;
        }
        self.stop_main_run(false);
    }

    fn subagent_controls(&self, session_id: &str) -> Option<crowbar_protocol::lever::SubagentControls> {
        use crowbar_protocol::lever::SubagentControls;
        let owner = self.task_to_thread.get(session_id)?;
        let run = owner.control_run;
        if owner.state == RunState::Ended {
            return None;
        }
        if owner.state == RunState::Stopping {
            return Some(SubagentControls::stopping(run));
        }
        let live_parent = owner.parent.as_ref().is_none_or(|parent| {
            self.task_to_thread
                .get(parent)
                .is_some_and(|group| group.state == RunState::Working && group.thread == owner.thread)
        });
        if live_parent
            && owner.stop
            && self.workflow_exit.is_none()
            && self.transport.is_some()
            && !owner.refused
            && !owner.ambiguous
        {
            return Some(SubagentControls::stop_only(
                run,
                "Claude Code doesn’t take messages for individual subagents.",
            ));
        }
        let reason = if owner.state == RunState::Finishing {
            "Claude Code finished this reader. Waiting for its last records."
        } else if owner.ambiguous {
            "Claude Code gave this task the same ID as another. It can’t be stopped or messaged separately."
        } else if owner.refused {
            "Claude Code declined Stop and doesn’t take messages for this subagent."
        } else if self.workflows.contains_key(session_id) {
            "Open a reader to see its work. Claude Code can’t take messages for a workflow."
        } else if owner.parent.is_some() && !self.workflow_stop {
            "To stop one reader, use Claude Code version 2.1.358 or later. Claude Code doesn’t take messages for readers."
        } else if owner.parent.is_some() {
            "Claude Code hasn’t identified this reader for Stop and doesn’t take messages for it."
        } else {
            "Claude Code hasn’t enabled Stop or messages for this subagent."
        };
        Some(SubagentControls {
            run,
            stop: false,
            steer: false,
            stopping: false,
            reason: Some(reason.into()),
        })
    }

    fn stop_subagent(&mut self, session_id: &str) -> bool {
        if !self.subagent_controls(session_id).is_some_and(|controls| controls.stop) {
            return false;
        }
        let Some(owner) = self.task_to_thread.get_mut(session_id) else {
            return false;
        };
        owner.state = RunState::Stopping;
        let task = owner.native_task.clone();
        self.caller.retire_subagent(session_id);
        self.send_task_stop(&task, Some(session_id.into()));
        true
    }

    fn cancel_session(&mut self, session_id: &str) {
        let Some(owner) = self.task_to_thread.get_mut(session_id) else {
            if self.main_session_id() != Some(session_id) {
                return;
            }
            self.stop_deferred_prompt(None);
            self.revoke_background_request(None);
            self.stop_main_run(true);
            self.stop_moved_tasks(None);
            return;
        };
        if owner.state == RunState::Working && (owner.parent.is_none() || owner.stop && !owner.ambiguous) {
            owner.state = RunState::Stopping;
            let native_task = owner.native_task.clone();
            self.caller.retire_subagent(session_id);
            self.stop_task(&native_task);
        }
    }

    fn decline_tool_permission(&mut self, handle: u64, reason: &str) {
        let Some(PendingPermission::Tool {
            request_id,
            tool_use_id,
            ..
        }) = self.permissions.get(&handle)
        else {
            self.answer_permission(handle, None);
            return;
        };
        let response = deny_control_response(request_id, reason, false, tool_use_id.as_deref());
        if let Some(id) = tool_use_id {
            self.caller.answer_permission(id, handle, false);
        }
        self.permissions.remove(&handle);
        self.send_json(&response);
    }

    fn answer_permission(&mut self, handle: u64, answer: Option<&str>) -> bool {
        let valid = match self.permissions.get(&handle) {
            Some(PendingPermission::Tool { session_updates, .. }) => match answer {
                None | Some("once" | "no") => true,
                Some("always") => !session_updates.is_empty(),
                _ => false,
            },
            Some(PendingPermission::Plan { .. }) => matches!(answer, None | Some("once" | "no")),
            Some(PendingPermission::Question { single_choice_ids, .. }) => match answer {
                None | Some("no") => true,
                Some(choice) => single_choice_ids.iter().any(|id| id == choice),
            },
            None => return false,
        };
        if !valid {
            return false;
        }
        let Some(perm) = self.permissions.remove(&handle) else {
            return false;
        };
        if let PendingPermission::Tool {
            tool_use_id: Some(id), ..
        } = &perm
        {
            self.caller
                .answer_permission(id, handle, matches!(answer, Some("once" | "always")));
        }
        let line = match (perm, answer) {
            (
                PendingPermission::Tool {
                    request_id,
                    tool_use_id,
                    ..
                }
                | PendingPermission::Plan {
                    request_id,
                    tool_use_id,
                    ..
                }
                | PendingPermission::Question {
                    request_id,
                    tool_use_id,
                    ..
                },
                None,
            ) => deny_control_response(&request_id, "Cancelled by user.", true, tool_use_id.as_deref()),
            (
                PendingPermission::Tool {
                    request_id,
                    tool_use_id,
                    orig_input,
                    ..
                },
                Some("once"),
            ) => allow_control_response(&request_id, orig_input, None, tool_use_id.as_deref()),
            (
                PendingPermission::Tool {
                    request_id,
                    tool_use_id,
                    orig_input,
                    session_updates,
                },
                Some("always"),
            ) => allow_control_response(&request_id, orig_input, Some(session_updates), tool_use_id.as_deref()),
            (
                PendingPermission::Tool {
                    request_id,
                    tool_use_id,
                    ..
                },
                Some("no"),
            ) => deny_control_response(&request_id, "Refused by the person.", false, tool_use_id.as_deref()),
            (
                PendingPermission::Plan {
                    request_id,
                    tool_use_id,
                    orig_input,
                },
                Some("once"),
            ) => allow_control_response(&request_id, orig_input, None, tool_use_id.as_deref()),
            (
                PendingPermission::Plan {
                    request_id,
                    tool_use_id,
                    ..
                },
                Some("no"),
            ) => deny_control_response(
                &request_id,
                "The person did not approve this plan.",
                false,
                tool_use_id.as_deref(),
            ),
            (
                PendingPermission::Question {
                    request_id,
                    tool_use_id,
                    ..
                },
                Some("no"),
            ) => deny_control_response(
                &request_id,
                "The person skipped this question.",
                false,
                tool_use_id.as_deref(),
            ),
            (
                PendingPermission::Question {
                    request_id,
                    tool_use_id,
                    orig_input,
                    questions,
                    raw_question_keys,
                    ..
                },
                Some(choice),
            ) => {
                let Some(answers) = single_choice_answers_map(&questions, &raw_question_keys, choice) else {
                    return false;
                };
                allow_control_response(
                    &request_id,
                    question_updated_input(&orig_input, &answers),
                    None,
                    tool_use_id.as_deref(),
                )
            }
            _ => return false,
        };
        self.send_json(&line);
        true
    }

    fn answer_question(&mut self, handle: u64, responses: &BTreeMap<String, String>) -> bool {
        let answers = {
            let Some(PendingPermission::Question {
                questions,
                raw_question_keys,
                ..
            }) = self.permissions.get(&handle)
            else {
                return false;
            };
            let Some(answers) = structured_question_answers_map(questions, raw_question_keys, responses) else {
                return false;
            };
            answers
        };
        let Some(PendingPermission::Question {
            request_id,
            tool_use_id,
            orig_input,
            ..
        }) = self.permissions.remove(&handle)
        else {
            return false;
        };
        let line = allow_control_response(
            &request_id,
            question_updated_input(&orig_input, &answers),
            None,
            tool_use_id.as_deref(),
        );
        self.send_json(&line);
        true
    }

    fn probing_models(&self) -> bool {
        self.probing_models
    }

    fn probe_models(&mut self, cwd: &str) {
        if self.probing_models {
            return;
        }
        self.probing_models = true;
        cwd.clone_into(&mut self.probe_cwd);
        if self.cached_catalog.is_some() {
            self.enqueue_probe_models_result();
        } else {
            self.wanted_probe_models = true;
        }
    }

    fn probe_efforts(&mut self, cwd: &str, model: &str) {
        let target = EffortTarget::new(cwd, model);
        if self.initialized {
            self.enqueue_probe_efforts_result(target);
        } else {
            self.probing_efforts.insert(target);
        }
    }

    fn take_new_probe_sessions(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn set_session_model(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, model: &str) {
        self.forget_context_request();
        let Some(transport) = self.transport.as_mut() else {
            self.pending_events.push_back(HarnessEvent::ModelSetFailed {
                thread_id: thread_id.to_string(),
                turn,
                message: "Claude Code process is not running.".to_string(),
            });
            return;
        };
        let req_id = transport.next_request_id();
        transport.send_json(&set_model_request(&req_id, model));
        let changes = self.session_models.get(session_id).is_some_and(|now| now != model);
        self.pending_controls.insert(
            req_id,
            PendingControl::SetModel {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                model: model.to_string(),
                before: changes.then(|| self.session_models.remove(session_id)).flatten(),
            },
        );
    }

    fn set_session_mode(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, mode: &str) {
        let Some(claude_mode) = to_claude_mode(mode) else {
            self.pending_events.push_back(HarnessEvent::ModeSetFailed {
                thread_id: thread_id.to_string(),
                turn,
                message: format!("Claude Code does not support mode {mode}."),
            });
            return;
        };
        let Some(transport) = self.transport.as_mut() else {
            self.pending_events.push_back(HarnessEvent::ModeSetFailed {
                thread_id: thread_id.to_string(),
                turn,
                message: "Claude Code process is not running.".to_string(),
            });
            return;
        };
        let req_id = transport.next_request_id();
        transport.send_json(&set_permission_mode_request(&req_id, claude_mode));
        self.pending_controls.insert(
            req_id,
            PendingControl::SetMode {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                mode: mode.to_string(),
            },
        );
    }

    fn set_session_effort(&mut self, thread_id: &str, turn: u64, session_id: &str, effort: &str) {
        let (settings, ultracode) = self.switches.effort_settings(effort);
        let Some(transport) = self.transport.as_mut() else {
            self.pending_events.push_back(HarnessEvent::EffortSetFailed {
                thread_id: thread_id.to_string(),
                turn,
                message: "Claude Code process is not running.".to_string(),
            });
            return;
        };
        let req_id = transport.next_request_id();
        transport.send_json(&flag_settings_request(&req_id, settings));
        self.pending_controls.insert(
            req_id,
            PendingControl::SetEffort {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                effort: effort.to_string(),
                ultracode,
            },
        );
    }

    fn set_session_switches(&mut self, thread_id: &str, turn: u64, session_id: &str, switches: &Switches) {
        self.apply_switches(thread_id, turn, session_id, switches);
    }

    fn is_listing_sessions(&self) -> bool {
        false
    }

    fn abandon_list_sessions(&mut self) {}

    fn list_sessions(&mut self) -> bool {
        false
    }

    fn needs_turn_references(&self) -> bool {
        !self.options.unsaved && self.options.limited.is_none()
    }

    fn remember_turn_references(&mut self, references: Option<Vec<String>>) {
        self.caller.restore(references);
    }

    fn remember_models(&mut self, models: Vec<ModelOption>) {
        self.known_models = models;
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

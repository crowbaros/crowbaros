//! Direct adapter driving Claude Code over its bidirectional `stream-json`
//! NDJSON stdio protocol behind Lever's [`Harness`] port (ADR 0064).

mod events;
pub(crate) mod format;
pub(crate) mod probe;
mod protocol;
pub(crate) mod transport;

#[cfg(test)]
mod tests;

use crate::actions::ActionPermission;
use crate::harness::{
    EffortOption, EffortSelector, Harness, HarnessCapabilities, HarnessCommand, HarnessConfig, HarnessEvent,
    HarnessLaunchOptions, HarnessSpawnError, ModelCatalog, PromptImage, TurnOutcome,
};
use crate::mcp::{self, McpServerSpec};
use crate::sys::normalize_lexical;
use crowbar_protocol::lever::RequestQuestion;
use format::{
    crowbar_mcp_tool_name, format_exit_plan_mode, format_permission_request, format_tool_call,
    format_tool_result_detail, from_claude_mode, parse_account_auth, parse_ask_user_question, parse_initialize_catalog,
    parse_initialize_commands, redact_claude_text, should_auto_allow_crowbar_mcp, single_choice_answers_map,
    structured_question_answers_map, to_claude_mode,
};
use protocol::{
    CanUseToolRequest, allow_control_response, apply_flag_settings_request, cancel_async_message_request,
    deny_control_response, error_control_response, initialize_request, interrupt_request, is_valid_uuid, new_uuid_v4,
    parse_can_use_tool, question_updated_input, session_permission_updates, set_model_request,
    set_permission_mode_request, stop_task_request, user_message_line,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
pub use transport::sweep_stale_mcp_configs;
use transport::{ClaudeTransport, prepare_spawn_env, probe_args, thread_args, unsaved_args, write_private_mcp_config};

/// Oldest Claude Code version Lever supports (`2.1.49` effort levels, `2.1.111`
/// `auto` mode without opt-in flag & `xhigh`, `<=2.1.144` `apply_flag_settings`,
/// `2.1.211` `forwardSubagentText`, `2.1.285` background subagent `can_use_tool`
/// stdio routing).
pub const MIN_CLAUDE_CODE_VERSION: (u64, u64, u64) = (2, 1, 285);

enum PendingControl {
    InitializeProbe,
    InitializeThread {
        thread_id: String,
        turn: u64,
        session_id: String,
        afresh: bool,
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
    Interrupt,
    CancelAsyncMessage {
        steer_id: u64,
        uuid: String,
    },
    StopTask,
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

struct PendingSteer {
    steer_id: u64,
    uuid: String,
    cancel_sent: bool,
}

#[derive(Debug, Clone)]
struct PendingSubagentLaunch {
    title: Option<String>,
    prompt: Option<String>,
}

/// Live Claude Code adapter driven over stdio NDJSON.
pub(crate) struct ClaudeHarness {
    config: HarnessConfig,
    options: HarnessLaunchOptions,
    home: PathBuf,
    plans_dir: PathBuf,
    is_probe_slot: bool,
    transport: Option<ClaudeTransport>,
    in_cgroup: bool,
    initialized: bool,
    pending_events: VecDeque<HarnessEvent>,
    pending_controls: HashMap<String, PendingControl>,
    pending_session: Option<PendingSessionSpawn>,
    resuming_existing: bool,
    retried_fresh: bool,
    session_initialized: bool,

    signed_in_as: Option<String>,
    cached_catalog: Option<ModelCatalog>,
    cached_commands: Option<Vec<HarnessCommand>>,
    model_efforts: HashMap<String, Vec<EffortOption>>,
    wanted_probe_models: bool,
    probing_models: bool,
    probing_efforts: HashSet<String>,

    thread_to_session: HashMap<String, String>,
    session_to_thread: HashMap<String, String>,
    retired_session_ids: HashSet<String>,
    session_models: HashMap<String, String>,
    session_modes: HashMap<String, String>,
    session_efforts: HashMap<String, EffortSelector>,
    session_current_effort: HashMap<String, String>,
    action_permissions: Vec<ActionPermission>,

    active_turn: Option<(u64, String)>,
    deferred_turn_finish: Option<(u64, String, TurnOutcome)>,
    stop_requested: bool,
    main_stream_saw_text: bool,
    pending_steers: Vec<PendingSteer>,

    permissions: HashMap<u64, PendingPermission>,
    next_permission: u64,

    emitted_tool_ids: HashSet<String>,
    tool_titles: HashMap<String, String>,
    pending_plan_writes: HashMap<String, (PathBuf, String)>,
    tracked_plan_files: HashMap<String, String>,
    thread_tool_ids: HashMap<String, HashSet<String>>,

    thread_subagent_ids: HashMap<String, HashSet<String>>,
    pending_subagent_launches: HashMap<String, PendingSubagentLaunch>,
    launcher_to_task: HashMap<String, String>,
    task_to_thread: HashMap<String, String>,
    task_titles: HashMap<String, String>,
    prompted_subagents: HashSet<String>,
    stopped_subagent_tasks: HashSet<String>,
    subagent_stream_saw_text: HashMap<String, bool>,
    tool_owner_subagent: HashMap<String, String>,
    buffered_child_messages: HashMap<String, Vec<Value>>,
}

impl ClaudeHarness {
    pub(crate) fn spawn_with_options(
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Self, HarnessSpawnError> {
        let home = config
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == "HOME")
            .map(|(_, v)| PathBuf::from(v))
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"));

        let plans_dir = config
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == "CLAUDE_CONFIG_DIR")
            .map(|(_, v)| v.trim())
            .filter(|s| !s.is_empty())
            .map(|dir| crowbar_protocol::lever::expand_tilde(dir).join("plans"))
            .unwrap_or_else(|| home.join(".claude").join("plans"));

        let is_probe_slot = options.thread_id.is_none();
        let in_cgroup = options.cgroup_dir.is_some();

        let mut harness = Self {
            config: config.clone(),
            options: options.clone(),
            home,
            plans_dir,
            is_probe_slot,
            transport: None,
            in_cgroup,
            initialized: !is_probe_slot,
            pending_events: VecDeque::new(),
            pending_controls: HashMap::new(),
            pending_session: None,
            resuming_existing: false,
            retried_fresh: false,
            session_initialized: false,
            signed_in_as: None,
            cached_catalog: None,
            cached_commands: None,
            model_efforts: HashMap::new(),
            wanted_probe_models: false,
            probing_models: false,
            probing_efforts: HashSet::new(),
            thread_to_session: HashMap::new(),
            session_to_thread: HashMap::new(),
            retired_session_ids: HashSet::new(),
            session_models: HashMap::new(),
            session_modes: HashMap::new(),
            session_efforts: HashMap::new(),
            session_current_effort: HashMap::new(),
            action_permissions: options
                .mcp_server
                .as_ref()
                .map(|m| m.action_permissions.clone())
                .unwrap_or_default(),
            active_turn: None,
            deferred_turn_finish: None,
            stop_requested: false,
            main_stream_saw_text: false,
            pending_steers: Vec::new(),
            permissions: HashMap::new(),
            next_permission: 1,
            emitted_tool_ids: HashSet::new(),
            tool_titles: HashMap::new(),
            pending_plan_writes: HashMap::new(),
            tracked_plan_files: HashMap::new(),
            thread_tool_ids: HashMap::new(),
            thread_subagent_ids: HashMap::new(),
            pending_subagent_launches: HashMap::new(),
            launcher_to_task: HashMap::new(),
            task_to_thread: HashMap::new(),
            task_titles: HashMap::new(),
            prompted_subagents: HashSet::new(),
            stopped_subagent_tasks: HashSet::new(),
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
                set: &env_set,
                remove: &env_remove,
            },
            None,
            self.options.cgroup_dir.as_deref(),
            None,
        )?;
        self.in_cgroup = transport.is_in_cgroup();
        let req_id = transport.next_request_id();
        transport.send_json(&initialize_request(&req_id));
        self.pending_controls.insert(req_id, PendingControl::InitializeProbe);
        self.transport = Some(transport);
        Ok(())
    }

    fn spawn_thread_process(
        &mut self,
        spawn: &PendingSessionSpawn,
        session_id: String,
        resume: bool,
        afresh: bool,
    ) -> Result<(), HarnessSpawnError> {
        self.session_initialized = false;
        self.pending_controls.clear();
        self.permissions.clear();
        self.action_permissions = spawn
            .mcp_servers
            .iter()
            .find(|m| m.name == mcp::MCP_SERVER_NAME)
            .map(|m| m.action_permissions.clone())
            .unwrap_or_default();

        // Unsaved runs omit thread ID and start with probe-mode env.
        let unsaved = self.options.unsaved;
        let (env_set, env_remove) = prepare_spawn_env(
            &self.config.env,
            (!unsaved).then_some(spawn.thread_id.as_str()),
            self.options.wayland_display.as_deref(),
            unsaved,
        );
        let cwd_path = PathBuf::from(&spawn.cwd);
        let cwd_arg = cwd_path.is_dir().then_some(cwd_path.as_path());

        let mcp_cfg = write_private_mcp_config(&spawn.mcp_servers)?;
        let mut args = thread_args(&session_id, resume, mcp_cfg.path());
        if unsaved {
            args.extend(unsaved_args());
        }
        args.extend(self.config.args.iter().cloned());

        let env = transport::SpawnEnv {
            set: &env_set,
            remove: &env_remove,
        };
        let transport = match ClaudeTransport::spawn(
            &self.config.name,
            &self.config.program,
            &args,
            env,
            cwd_arg,
            self.options.cgroup_dir.as_deref(),
            Some(mcp_cfg),
        ) {
            Ok(t) => t,
            Err(HarnessSpawnError::Cgroup(_)) => {
                // Retry once without cgroup; Service records fallback PID via sync_fallback_pid.
                let retry_cfg = write_private_mcp_config(&spawn.mcp_servers)?;
                let mut retry_args = thread_args(&session_id, resume, retry_cfg.path());
                if unsaved {
                    retry_args.extend(unsaved_args());
                }
                retry_args.extend(self.config.args.iter().cloned());
                ClaudeTransport::spawn(
                    &self.config.name,
                    &self.config.program,
                    &retry_args,
                    transport::SpawnEnv {
                        set: &env_set,
                        remove: &env_remove,
                    },
                    cwd_arg,
                    None,
                    Some(retry_cfg),
                )?
            }
            Err(err) => return Err(err),
        };
        self.in_cgroup = transport.is_in_cgroup();
        let mut transport = transport;
        let req_id = transport.next_request_id();
        transport.send_json(&initialize_request(&req_id));
        self.pending_controls.insert(
            req_id,
            PendingControl::InitializeThread {
                thread_id: spawn.thread_id.clone(),
                turn: spawn.turn,
                session_id,
                afresh,
            },
        );
        self.transport = Some(transport);
        Ok(())
    }

    fn can_retry_missing_resume(&self) -> bool {
        self.resuming_existing && !self.retried_fresh && !self.session_initialized && self.pending_session.is_some()
    }

    fn perform_missing_resume_retry(&mut self, events: &mut Vec<HarnessEvent>) -> bool {
        if !self.can_retry_missing_resume() {
            return false;
        }
        let Some(spawn) = self.pending_session.clone() else {
            return false;
        };
        self.retried_fresh = true;
        if let Some(old) = self.transport.take() {
            old.stop();
        }
        let fresh_sid = new_uuid_v4();
        if let Err(err) = self.spawn_thread_process(&spawn, fresh_sid, false, true) {
            self.pending_session = None;
            self.resuming_existing = false;
            events.push(HarnessEvent::SessionFailed {
                thread_id: spawn.thread_id,
                turn: spawn.turn,
                message: err.to_string(),
                no_models: false,
            });
        }
        true
    }

    fn sync_session_effort(&mut self, session_id: &str, model: &str) {
        if let Some(opts) = self.model_efforts.get(model).cloned() {
            let cur = self
                .session_current_effort
                .get(session_id)
                .filter(|c| opts.iter().any(|o| o.id == **c))
                .cloned()
                .unwrap_or_default();
            self.session_efforts.insert(
                session_id.to_string(),
                EffortSelector {
                    options: opts,
                    current: cur,
                },
            );
        } else {
            self.session_efforts.remove(session_id);
        }
    }

    fn enqueue_probe_models_result(&mut self) {
        let Some(catalog) = self.cached_catalog.clone() else {
            return;
        };
        self.pending_events.push_back(HarnessEvent::ModelsProbed(Ok(catalog)));
        if let Some(commands) = self.cached_commands.clone() {
            self.pending_events.push_back(HarnessEvent::Commands {
                thread_id: None,
                commands,
            });
        }
    }

    fn enqueue_probe_efforts_result(&mut self, model: &str) {
        self.probing_efforts.remove(model);
        let levels = self.model_efforts.get(model).cloned().unwrap_or_default();
        self.pending_events.push_back(HarnessEvent::EffortsProbed {
            model: model.to_string(),
            result: Ok(levels),
        });
    }

    fn known_ids(&self, thread_id: Option<&str>) -> Vec<&str> {
        let mut ids = Vec::new();
        if let Some(tid) = thread_id {
            ids.extend(self.thread_to_session.get(tid).map(String::as_str));
            if let Some(tools) = self.thread_tool_ids.get(tid) {
                ids.extend(tools.iter().map(String::as_str));
            }
            if let Some(subs) = self.thread_subagent_ids.get(tid) {
                ids.extend(subs.iter().map(String::as_str));
            }
            for (launcher, task) in &self.launcher_to_task {
                if self.task_to_thread.get(task).map(String::as_str) == Some(tid) {
                    ids.push(launcher.as_str());
                }
            }
        } else {
            ids.extend(self.session_to_thread.keys().map(String::as_str));
            ids.extend(self.task_to_thread.keys().map(String::as_str));
            ids.extend(self.launcher_to_task.keys().map(String::as_str));
        }
        ids
    }

    fn redact_for_thread(&self, thread_id: Option<&str>, text: &str) -> String {
        redact_claude_text(text, self.known_ids(thread_id))
    }
}

impl Harness for ClaudeHarness {
    fn pid(&self) -> Option<u32> {
        self.transport.as_ref().map(|t| t.process.pid())
    }

    fn start_time(&self) -> Option<u64> {
        self.transport.as_ref().map(|t| t.process.started())
    }

    fn stdout_fd(&self) -> Option<RawFd> {
        self.transport.as_ref().map(|t| t.process.stdout_fd())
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
        let mut events: Vec<HarnessEvent> = self.pending_events.drain(..).collect();
        if events.iter().any(|ev| {
            matches!(
                ev,
                HarnessEvent::ModelsProbed(_) | HarnessEvent::InitializeFailed { .. }
            )
        }) {
            self.probing_models = false;
        }
        let mut raw_messages = Vec::new();
        let eof = if let Some(transport) = self.transport.as_mut() {
            transport.process.read_messages(|msg| raw_messages.push(msg))
        } else {
            false
        };
        let retried_before = self.retried_fresh;
        for msg in raw_messages {
            self.handle_message(msg, &mut events);
        }
        let retried_during_messages = !retried_before && self.retried_fresh;
        if eof && !retried_during_messages {
            for steer in std::mem::take(&mut self.pending_steers) {
                events.push(HarnessEvent::SteerAnswered {
                    steer: steer.steer_id,
                    taken: Err("Claude Code exited before the message was taken.".to_string()),
                });
            }
            self.flush_deferred_turn_finish(&mut events);
            if self.is_probe_slot && !self.initialized {
                events.push(HarnessEvent::InitializeFailed {
                    message: "Claude Code exited before completing startup.".to_string(),
                });
            } else if !self.is_probe_slot && self.perform_missing_resume_retry(&mut events) {
                // Respawned fresh session; skip SessionFailed below.
            } else if !self.is_probe_slot && !self.session_initialized {
                if let Some(spawn) = self.pending_session.take() {
                    events.push(HarnessEvent::SessionFailed {
                        thread_id: spawn.thread_id,
                        turn: spawn.turn,
                        message: "Claude Code exited before starting the session.".to_string(),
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

    fn fault(&self) -> Option<&'static str> {
        self.transport.as_ref().and_then(|t| t.process.fault())
    }

    fn has_exited(&mut self) -> bool {
        let exited = self.transport.as_mut().is_some_and(|t| t.process.has_exited());
        if !exited {
            return false;
        }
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
        if let Some(transport) = self.transport {
            transport.kill_tree(keep_pids);
        }
    }

    fn stop(self: Box<Self>) {
        if let Some(transport) = self.transport {
            transport.stop();
        }
    }

    fn is_initialized(&self) -> bool {
        self.initialized
    }

    fn has_pending_events(&self) -> bool {
        !self.pending_events.is_empty()
    }

    fn signed_in_as(&self) -> Option<&str> {
        self.signed_in_as.as_deref()
    }

    fn is_in_cgroup(&self) -> bool {
        self.in_cgroup
    }

    fn capabilities(&self) -> HarnessCapabilities {
        HarnessCapabilities {
            supports_modes: true,
            supports_steering: true,
            supports_list_sessions: false,
            supports_load_session: false,
            supports_delete_session: false,
            supports_prompt_images: true,
            holds_prompt_during_subagent_request: false,
        }
    }

    fn session_for_thread(&self, thread_id: &str) -> Option<&str> {
        self.thread_to_session.get(thread_id).map(String::as_str)
    }

    fn thread_for_session(&self, session_id: &str) -> Option<&str> {
        self.session_to_thread.get(session_id).map(String::as_str)
    }

    fn is_subagent_session(&self, session_id: &str) -> bool {
        self.task_to_thread.contains_key(session_id)
    }

    fn own_session_ids(&self) -> Vec<String> {
        self.thread_to_session.values().cloned().collect()
    }

    fn launcher_of(&self, _child_session_id: &str) -> Option<&str> {
        None
    }

    fn retired_turn_of(&self, _child_session_id: &str) -> Option<u64> {
        None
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
                message: err.to_string(),
                no_models: false,
            });
        }
    }

    fn load_session_history(
        &mut self,
        _thread_id: &str,
        _session_id: &str,
        _cwd: &str,
        _mcp_servers: &[McpServerSpec],
    ) -> bool {
        false
    }

    fn delete_session(&mut self, _thread_id: &str, _session_id: &str) -> bool {
        false
    }

    fn detach_session(&mut self, thread_id: &str, _retired_turn: Option<u64>) {
        if let Some(old_sid) = self.thread_to_session.remove(thread_id) {
            self.session_to_thread.remove(&old_sid);
            self.retired_session_ids.insert(old_sid.clone());
            self.session_models.remove(&old_sid);
            self.session_modes.remove(&old_sid);
            self.session_efforts.remove(&old_sid);
        }
        self.pending_session = None;
        self.reset_thread_ephemeral();
        if let Some(transport) = self.transport.take() {
            transport.stop();
        }
    }

    fn forget_session(&mut self, thread_id: &str) {
        self.detach_session(thread_id, None);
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
        images: &[PromptImage],
        text: &str,
    ) {
        self.stop_requested = false;
        self.main_stream_saw_text = false;
        self.active_turn = Some((turn, thread_id.to_string()));
        let msg_uuid = new_uuid_v4();
        let line = user_message_line(session_id, &msg_uuid, context, images, text);
        self.send_json(&line);
    }

    fn can_steer(&self, session_id: &str) -> bool {
        self.active_turn.is_some()
            && self.deferred_turn_finish.is_none()
            && !self.stop_requested
            && self.session_to_thread.contains_key(session_id)
    }

    fn steer(
        &mut self,
        _thread_id: &str,
        steer: u64,
        session_id: &str,
        context: Option<&str>,
        images: &[PromptImage],
        text: &str,
    ) {
        if !self.can_steer(session_id) {
            self.pending_events.push_back(HarnessEvent::SteerAnswered {
                steer,
                taken: Err("The turn is no longer accepting steers.".to_string()),
            });
            return;
        }
        let steer_uuid = new_uuid_v4();
        self.pending_steers.push(PendingSteer {
            steer_id: steer,
            uuid: steer_uuid.clone(),
            cancel_sent: false,
        });
        let line = user_message_line(session_id, &steer_uuid, context, images, text);
        self.send_json(&line);
    }

    fn cancel_session(&mut self, session_id: &str) {
        let Some(transport) = self.transport.as_mut() else {
            return;
        };
        if self.task_to_thread.contains_key(session_id) {
            self.stopped_subagent_tasks.insert(session_id.to_string());
            let req_id = transport.next_request_id();
            transport.send_json(&stop_task_request(&req_id, session_id));
            self.pending_controls.insert(req_id, PendingControl::StopTask);
        } else {
            self.stop_requested = true;
            let req_id = transport.next_request_id();
            transport.send_json(&interrupt_request(&req_id));
            self.pending_controls.insert(req_id, PendingControl::Interrupt);
        }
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

    fn probe_models(&mut self, _cwd: &str) {
        if self.probing_models {
            return;
        }
        self.probing_models = true;
        if self.cached_catalog.is_some() {
            self.enqueue_probe_models_result();
        } else {
            self.wanted_probe_models = true;
        }
    }

    fn probe_efforts(&mut self, _cwd: &str, model: &str) {
        if !self.probing_efforts.insert(model.to_string()) {
            return;
        }
        if self.initialized {
            self.enqueue_probe_efforts_result(model);
        }
    }

    fn take_new_probe_sessions(&mut self) -> Vec<String> {
        Vec::new()
    }

    fn set_session_model(&mut self, thread_id: &str, turn: Option<u64>, session_id: &str, model: &str) {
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
        self.pending_controls.insert(
            req_id,
            PendingControl::SetModel {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                model: model.to_string(),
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
        let Some(transport) = self.transport.as_mut() else {
            self.pending_events.push_back(HarnessEvent::EffortSetFailed {
                thread_id: thread_id.to_string(),
                turn,
                message: "Claude Code process is not running.".to_string(),
            });
            return;
        };
        let req_id = transport.next_request_id();
        transport.send_json(&apply_flag_settings_request(&req_id, effort));
        self.pending_controls.insert(
            req_id,
            PendingControl::SetEffort {
                thread_id: thread_id.to_string(),
                turn,
                session_id: session_id.to_string(),
                effort: effort.to_string(),
            },
        );
    }

    fn is_listing_sessions(&self) -> bool {
        false
    }

    fn abandon_list_sessions(&mut self) {}

    fn list_sessions(&mut self) -> bool {
        false
    }

    fn remember_tool_ids(&mut self, thread_id: &str, ids: Vec<String>) {
        self.thread_tool_ids
            .entry(thread_id.to_string())
            .or_default()
            .extend(ids);
    }

    fn remember_subagent_ids(&mut self, thread_id: &str, ids: Vec<String>) {
        for id in ids {
            if !id.is_empty() {
                self.thread_subagent_ids
                    .entry(thread_id.to_string())
                    .or_default()
                    .insert(id);
            }
        }
    }
}

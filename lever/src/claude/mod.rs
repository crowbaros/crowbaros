//! Direct adapter driving Claude Code over its bidirectional `stream-json`
//! NDJSON stdio protocol behind Lever's [`Harness`] port (ADR 0064).

pub(crate) mod format;
pub(crate) mod probe;
mod protocol;
pub(crate) mod transport;

#[cfg(test)]
mod tests;

use crate::acp::AcpHarness;
use crate::actions::ActionPermission;
use crate::harness::{
    EffortOption, EffortSelector, Harness, HarnessCapabilities, HarnessCommand, HarnessConfig, HarnessDialect,
    HarnessEvent, HarnessFactory, HarnessLaunchOptions, HarnessSpawnError, ModelCatalog, PromptImage, TurnOutcome,
};
use crate::mcp::{self, McpServerSpec};
use crowbar_ipc::protocol::RequestQuestion;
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

/// Production [`HarnessFactory`] routing Claude Code instances to
/// [`ClaudeHarness`] and ACP instances to [`AcpHarness`].
#[derive(Debug, Default, Clone, Copy)]
pub struct ProductionHarnessFactory;

impl HarnessFactory for ProductionHarnessFactory {
    fn spawn(
        &mut self,
        config: &HarnessConfig,
        options: HarnessLaunchOptions,
    ) -> Result<Box<dyn Harness>, HarnessSpawnError> {
        match config.dialect.unwrap_or_default() {
            HarnessDialect::ClaudeCode => Ok(Box::new(ClaudeHarness::spawn_with_options(config, options)?)),
            HarnessDialect::OpenCodeAcp | HarnessDialect::GenericAcp => {
                Ok(Box::new(AcpHarness::spawn_with_options(config, options)?))
            }
        }
    }
}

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
pub struct ClaudeHarness {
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
    pub fn spawn_with_options(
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
            .map(|dir| crate::settings::expand_tilde(dir).join("plans"))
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
            &env_set,
            &env_remove,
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

        // A run of Lever's own is no thread: it is not told it is one, and
        // it starts as a probe does.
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

        let transport = match ClaudeTransport::spawn(
            &self.config.name,
            &self.config.program,
            &args,
            &env_set,
            &env_remove,
            cwd_arg,
            self.options.cgroup_dir.as_deref(),
            Some(mcp_cfg),
        ) {
            Ok(t) => t,
            Err(HarnessSpawnError::Cgroup(_)) => {
                // Retry once without cgroup placement; Service records our PID
                // via `sync_fallback_pid` once spawned.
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
                    &env_set,
                    &env_remove,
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

    fn handle_message(&mut self, value: Value, events: &mut Vec<HarnessEvent>) {
        let Some(msg_type) = value.get("type").and_then(Value::as_str) else {
            return;
        };
        match msg_type {
            "control_response" => self.handle_control_response(&value, events),
            "control_request" => self.handle_control_request(&value, events),
            "control_cancel_request" => self.handle_control_cancel(&value, events),
            "stream_event" => self.handle_stream_event(&value, events),
            "assistant" => self.handle_assistant_message(&value, events),
            "user" => self.handle_user_message(&value, events),
            "system" => self.handle_system_message(&value, events),
            "command_lifecycle" => self.handle_command_lifecycle(&value, events),
            "result" => self.handle_result_message(&value, events),
            _ => {}
        }
    }

    fn handle_control_response(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(resp) = value.get("response") else {
            return;
        };
        let Some(req_id) = resp.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let Some(pending) = self.pending_controls.remove(req_id) else {
            return;
        };
        let ok = resp.get("subtype").and_then(Value::as_str) == Some("success");
        let body = resp.get("response").unwrap_or(&Value::Null);
        let err_msg = resp
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Claude Code rejected the request.");

        match pending {
            PendingControl::InitializeProbe => {
                if !ok {
                    if let Some(t) = self.transport.take() {
                        t.stop();
                    }
                    events.push(HarnessEvent::InitializeFailed {
                        message: err_msg.to_string(),
                    });
                    return;
                }
                if let Some(msg) = check_claude_version(body) {
                    if let Some(t) = self.transport.take() {
                        t.stop();
                    }
                    events.push(HarnessEvent::InitializeFailed { message: msg });
                    return;
                }
                let (_, who) = body.get("account").map(parse_account_auth).unwrap_or((false, None));
                self.signed_in_as = who;
                let parsed = parse_initialize_catalog(body);
                self.cached_catalog = Some(parsed.catalog);
                self.model_efforts = parsed.efforts;
                self.cached_commands = Some(parse_initialize_commands(body));
                self.initialized = true;
                events.push(HarnessEvent::Initialized);
                if std::mem::take(&mut self.wanted_probe_models) {
                    self.enqueue_probe_models_result();
                }
                let pending_models: Vec<String> = self.probing_efforts.iter().cloned().collect();
                for m in pending_models {
                    self.enqueue_probe_efforts_result(&m);
                }
            }
            PendingControl::InitializeThread {
                thread_id,
                turn,
                session_id,
                afresh,
            } => {
                if !ok {
                    if is_missing_session_text(err_msg) && self.perform_missing_resume_retry(events) {
                        return;
                    }
                    self.pending_session = None;
                    self.resuming_existing = false;
                    if let Some(t) = self.transport.take() {
                        t.stop();
                    }
                    let message = self.redact_for_thread(Some(&thread_id), err_msg);
                    events.push(HarnessEvent::SessionFailed {
                        thread_id,
                        turn,
                        message,
                        no_models: false,
                    });
                    return;
                }
                if let Some(msg) = check_claude_version(body) {
                    self.pending_session = None;
                    self.resuming_existing = false;
                    if let Some(t) = self.transport.take() {
                        t.stop();
                    }
                    events.push(HarnessEvent::SessionFailed {
                        thread_id,
                        turn,
                        message: msg,
                        no_models: false,
                    });
                    return;
                }
                self.pending_session = None;
                self.resuming_existing = false;
                self.session_initialized = true;
                let (_, who) = body.get("account").map(parse_account_auth).unwrap_or((false, None));
                if who.is_some() {
                    self.signed_in_as = who;
                }
                let parsed = parse_initialize_catalog(body);
                let commands = parse_initialize_commands(body);
                let mode = body
                    .get("current_permission_mode")
                    .and_then(Value::as_str)
                    .and_then(from_claude_mode)
                    .unwrap_or("ask-first")
                    .to_string();
                let current_model = parsed.catalog.default_model.clone();
                self.model_efforts = parsed.efforts;
                self.thread_to_session.insert(thread_id.clone(), session_id.clone());
                self.session_to_thread.insert(session_id.clone(), thread_id.clone());
                self.session_modes.insert(session_id.clone(), mode);
                if let Some(ref m) = current_model {
                    self.session_models.insert(session_id.clone(), m.clone());
                    self.sync_session_effort(&session_id, m);
                }
                self.cached_catalog = Some(parsed.catalog.clone());
                self.cached_commands = Some(commands.clone());

                events.push(HarnessEvent::SessionReady {
                    thread_id: thread_id.clone(),
                    session_id,
                    afresh,
                    catalog: Some(parsed.catalog),
                    current_model,
                });
                if !commands.is_empty() {
                    events.push(HarnessEvent::Commands {
                        thread_id: Some(thread_id),
                        commands,
                    });
                }
            }
            PendingControl::SetModel {
                thread_id,
                turn,
                session_id,
                model,
            } => {
                if ok {
                    self.session_models.insert(session_id.clone(), model.clone());
                    self.sync_session_effort(&session_id, &model);
                    events.push(HarnessEvent::ModelSet {
                        thread_id,
                        turn,
                        model,
                        catalog: None,
                    });
                } else {
                    events.push(HarnessEvent::ModelSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::SetMode {
                thread_id,
                turn,
                session_id,
                mode,
            } => {
                if ok {
                    self.session_modes.insert(session_id, mode);
                    events.push(HarnessEvent::ModeSet { thread_id, turn });
                } else {
                    events.push(HarnessEvent::ModeSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::SetEffort {
                thread_id,
                turn,
                session_id,
                effort,
            } => {
                if ok {
                    self.session_current_effort.insert(session_id.clone(), effort.clone());
                    if let Some(sel) = self.session_efforts.get_mut(&session_id) {
                        sel.current = effort;
                    }
                    events.push(HarnessEvent::EffortSet { thread_id, turn });
                } else {
                    events.push(HarnessEvent::EffortSetFailed {
                        thread_id: thread_id.clone(),
                        turn,
                        message: self.redact_for_thread(Some(&thread_id), err_msg),
                    });
                }
            }
            PendingControl::Interrupt => {
                if let Some(cancelled) = body.get("cancelled").and_then(Value::as_array) {
                    for uuid_val in cancelled {
                        if let Some(uuid) = uuid_val.as_str()
                            && let Some(pos) = self.pending_steers.iter().position(|s| s.uuid == uuid)
                        {
                            let steer = self.pending_steers.remove(pos);
                            events.push(HarnessEvent::SteerAnswered {
                                steer: steer.steer_id,
                                taken: Err("Stopped before the message was taken.".to_string()),
                            });
                        }
                    }
                }
                if let Some(still_queued) = body.get("still_queued").and_then(Value::as_array) {
                    let mut to_cancel = Vec::new();
                    for uuid_val in still_queued {
                        if let Some(uuid) = uuid_val.as_str()
                            && let Some(steer) = self
                                .pending_steers
                                .iter_mut()
                                .find(|s| s.uuid == uuid && !s.cancel_sent)
                        {
                            steer.cancel_sent = true;
                            to_cancel.push((steer.steer_id, steer.uuid.clone()));
                        }
                    }
                    for (steer_id, uuid) in to_cancel {
                        if let Some(transport) = self.transport.as_mut() {
                            let cancel_req = transport.next_request_id();
                            transport.send_json(&cancel_async_message_request(&cancel_req, &uuid));
                            self.pending_controls
                                .insert(cancel_req, PendingControl::CancelAsyncMessage { steer_id, uuid });
                        }
                    }
                }
                self.flush_deferred_turn_finish(events);
            }
            PendingControl::CancelAsyncMessage { steer_id, uuid } => {
                if let Some(pos) = self
                    .pending_steers
                    .iter()
                    .position(|s| s.steer_id == steer_id || s.uuid == uuid)
                {
                    let steer = self.pending_steers.remove(pos);
                    let stopped =
                        self.stop_requested || matches!(self.deferred_turn_finish, Some((_, _, TurnOutcome::Stopped)));
                    let confirmed_cancelled = ok && body.get("cancelled").and_then(Value::as_bool) == Some(true);
                    let taken = if confirmed_cancelled {
                        let msg = if stopped {
                            "Stopped before the message was taken."
                        } else {
                            "The turn ended before the message was taken."
                        };
                        Err(msg.to_string())
                    } else if stopped {
                        Err("Stopped before the message was taken.".to_string())
                    } else {
                        // On normal completion, `cancelled: false` or an error means
                        // Claude Code did not confirm dropping the message from its
                        // queue, so do not hand it back to Lever to replay twice.
                        Ok(())
                    };
                    events.push(HarnessEvent::SteerAnswered {
                        steer: steer.steer_id,
                        taken,
                    });
                }
                self.flush_deferred_turn_finish(events);
            }
            PendingControl::StopTask => {}
        }
    }

    fn handle_control_request(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(request_id) = value.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let Some(req) = value.get("request") else {
            self.send_json(&error_control_response(request_id, "Missing request payload."));
            return;
        };
        let Some(can_use) = parse_can_use_tool(request_id, req) else {
            self.send_json(&error_control_response(
                request_id,
                "Unsupported control request subtype.",
            ));
            return;
        };
        self.handle_can_use_tool(can_use, events);
    }

    fn handle_can_use_tool(&mut self, req: CanUseToolRequest, events: &mut Vec<HarnessEvent>) {
        // Root / Fulcrum-guarded / read-only CrowbarOS MCP tools raise an Ask in
        // Fulcrum directly in every mode so Claude never asks a second time.
        if let Some(tool) = crowbar_mcp_tool_name(&req.tool_name)
            && should_auto_allow_crowbar_mcp(tool, &self.action_permissions)
        {
            self.send_json(&allow_control_response(
                &req.request_id,
                req.input,
                None,
                req.tool_use_id.as_deref(),
            ));
            return;
        }

        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            self.send_json(&deny_control_response(
                &req.request_id,
                "No thread session owns this request.",
                true,
                req.tool_use_id.as_deref(),
            ));
            return;
        };

        let harness_subagent_id = req
            .tool_use_id
            .as_deref()
            .and_then(|id| self.tool_owner_subagent.get(id).cloned())
            .or_else(|| {
                req.agent_id
                    .as_deref()
                    .filter(|aid| self.task_to_thread.contains_key(*aid))
                    .map(str::to_string)
            });
        let subagent_title = harness_subagent_id
            .as_deref()
            .and_then(|sid| self.task_titles.get(sid).cloned());

        let handle = self.next_permission;
        self.next_permission += 1;

        match req.tool_name.as_str() {
            "AskUserQuestion" => {
                let parsed = parse_ask_user_question(&req.input);
                let single_choice_ids = if parsed.questions.len() == 1 && !parsed.questions[0].multi_select {
                    parsed.questions[0].options.iter().map(|o| o.id.clone()).collect()
                } else {
                    Vec::new()
                };
                self.permissions.insert(
                    handle,
                    PendingPermission::Question {
                        request_id: req.request_id,
                        tool_use_id: req.tool_use_id,
                        orig_input: req.input,
                        questions: parsed.questions.clone(),
                        raw_question_keys: parsed.raw_question_keys,
                        single_choice_ids,
                    },
                );
                events.push(HarnessEvent::PermissionRequested {
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    handle,
                    harness_call_id: String::new(),
                    kind: Some("question".to_string()),
                    title: parsed.title,
                    detail: parsed.detail,
                    path: None,
                    answers: parsed.answers,
                    questions: parsed.questions,
                });
            }
            "ExitPlanMode" => {
                let (title, detail) = format_exit_plan_mode(
                    &req.input,
                    &self.plans_dir,
                    &self.tracked_plan_files,
                    req.blocked_path.as_deref(),
                );
                self.permissions.insert(
                    handle,
                    PendingPermission::Plan {
                        request_id: req.request_id,
                        tool_use_id: req.tool_use_id,
                        orig_input: req.input,
                    },
                );
                events.push(HarnessEvent::PermissionRequested {
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    handle,
                    harness_call_id: String::new(),
                    kind: Some("plan".to_string()),
                    title,
                    detail,
                    path: None,
                    answers: vec![
                        ("once".to_string(), "Approve plan".to_string()),
                        ("no".to_string(), "Refuse".to_string()),
                    ],
                    questions: Vec::new(),
                });
            }
            _ => {
                let call_id = req.tool_use_id.clone().unwrap_or_default();
                if !call_id.is_empty() {
                    self.thread_tool_ids
                        .entry(thread_id.clone())
                        .or_default()
                        .insert(call_id.clone());
                }
                let fmt =
                    format_permission_request(&req.tool_name, &req.input, &self.home, req.display_name.as_deref());
                let session_updates = session_permission_updates(&req.permission_suggestions);
                let mut answers = vec![("once".to_string(), "Allow once".to_string())];
                if !session_updates.is_empty() {
                    answers.push(("always".to_string(), "Always allow".to_string()));
                }
                answers.push(("no".to_string(), "Refuse".to_string()));
                self.permissions.insert(
                    handle,
                    PendingPermission::Tool {
                        request_id: req.request_id,
                        tool_use_id: req.tool_use_id,
                        orig_input: req.input,
                        session_updates,
                    },
                );
                events.push(HarnessEvent::PermissionRequested {
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    handle,
                    harness_call_id: call_id,
                    kind: Some(fmt.kind.to_string()),
                    title: fmt.title,
                    detail: fmt.detail,
                    path: fmt.path,
                    answers,
                    questions: Vec::new(),
                });
            }
        }
    }

    fn handle_control_cancel(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(cancel_id) = value.get("request_id").and_then(Value::as_str) else {
            return;
        };
        let handle = self.permissions.iter().find_map(|(h, perm)| {
            let rid = match perm {
                PendingPermission::Tool { request_id, .. }
                | PendingPermission::Plan { request_id, .. }
                | PendingPermission::Question { request_id, .. } => request_id.as_str(),
            };
            (rid == cancel_id).then_some(*h)
        });
        if let Some(handle) = handle {
            self.permissions.remove(&handle);
            events.push(HarnessEvent::PermissionWithdrawn { handle });
        }
    }

    fn handle_stream_event(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let parent_id = value.get("parent_tool_use_id").and_then(Value::as_str);
        if parent_id.is_none() && self.active_turn.is_none() {
            return;
        }
        if let Some(pid) = parent_id
            && !self.launcher_to_task.contains_key(pid)
        {
            self.buffered_child_messages
                .entry(pid.to_string())
                .or_default()
                .push(value.clone());
            return;
        }
        let Some(ev) = value.get("event") else {
            return;
        };
        let Some(ev_type) = ev.get("type").and_then(Value::as_str) else {
            return;
        };
        match ev_type {
            "message_start" => {
                if let Some(pid) = parent_id {
                    self.subagent_stream_saw_text.remove(pid);
                } else {
                    self.main_stream_saw_text = false;
                }
            }
            "content_block_delta" => {
                let Some(delta) = ev.get("delta") else {
                    return;
                };
                if delta.get("type").and_then(Value::as_str) == Some("text_delta")
                    && let Some(text) = delta.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    if let Some(pid) = parent_id {
                        if let Some(task_id) = self.launcher_to_task.get(pid).cloned() {
                            self.subagent_stream_saw_text.insert(pid.to_string(), true);
                            let title = self.task_titles.get(&task_id).cloned();
                            events.push(HarnessEvent::SubagentMessage {
                                thread_id,
                                harness_subagent_id: task_id,
                                title,
                                role: "answer".to_string(),
                                text: text.to_string(),
                            });
                        }
                    } else {
                        self.main_stream_saw_text = true;
                        events.push(HarnessEvent::TextChunk {
                            thread_id,
                            text: text.to_string(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_assistant_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let parent_id = value.get("parent_tool_use_id").and_then(Value::as_str);
        if parent_id.is_none() && self.active_turn.is_none() {
            return;
        }
        if let Some(pid) = parent_id
            && !self.launcher_to_task.contains_key(pid)
        {
            self.buffered_child_messages
                .entry(pid.to_string())
                .or_default()
                .push(value.clone());
            return;
        }
        let child_task = parent_id.and_then(|pid| self.launcher_to_task.get(pid).cloned());
        let child_title = child_task.as_deref().and_then(|tid| self.task_titles.get(tid).cloned());

        let Some(blocks) = value
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };

        let already_streamed = if let Some(pid) = parent_id {
            self.subagent_stream_saw_text.remove(pid).unwrap_or(false)
        } else {
            std::mem::take(&mut self.main_stream_saw_text)
        };

        for block in blocks {
            let Some(kind) = block.get("type").and_then(Value::as_str) else {
                continue;
            };
            match kind {
                "text" => {
                    let Some(text) = block.get("text").and_then(Value::as_str) else {
                        continue;
                    };
                    if text.is_empty() || already_streamed {
                        continue;
                    }
                    if let (Some(_), Some(task_id)) = (parent_id, child_task.as_ref()) {
                        events.push(HarnessEvent::SubagentMessage {
                            thread_id: thread_id.clone(),
                            harness_subagent_id: task_id.clone(),
                            title: child_title.clone(),
                            role: "answer".to_string(),
                            text: text.to_string(),
                        });
                    } else {
                        events.push(HarnessEvent::TextChunk {
                            thread_id: thread_id.clone(),
                            text: text.to_string(),
                        });
                    }
                }
                "tool_use" => {
                    let call_id = block.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                    let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                    if call_id.is_empty() || name.is_empty() {
                        continue;
                    }
                    self.thread_tool_ids
                        .entry(thread_id.clone())
                        .or_default()
                        .insert(call_id.clone());

                    if matches!(name, "AskUserQuestion" | "ExitPlanMode" | "EnterPlanMode") {
                        continue;
                    }
                    if matches!(name, "Agent" | "Task") {
                        let title = input
                            .get("description")
                            .or_else(|| input.get("subagent_type"))
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        let prompt = input
                            .get("prompt")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string);
                        self.pending_subagent_launches
                            .insert(call_id, PendingSubagentLaunch { title, prompt });
                        continue;
                    }

                    let fmt = format_tool_call(name, &input, &self.home, None);
                    self.tool_titles.insert(call_id.clone(), fmt.title.clone());
                    if name == "Write"
                        && let Some(ref p) = fmt.path
                        && let Some(content) = input.get("content").and_then(Value::as_str)
                    {
                        let p_path = Path::new(p);
                        let norm_plans = normalize_lexical(&self.plans_dir);
                        let norm_file = normalize_lexical(p_path);
                        if (!norm_plans.is_absolute() || p_path.is_absolute())
                            && norm_file.starts_with(&norm_plans)
                            && norm_file != norm_plans
                        {
                            self.pending_plan_writes
                                .insert(call_id.clone(), (norm_file, content.to_string()));
                        }
                    } else if name == "Edit"
                        && let Some(ref p) = fmt.path
                    {
                        let norm = normalize_lexical(Path::new(p)).to_string_lossy().into_owned();
                        self.tracked_plan_files.remove(p);
                        self.tracked_plan_files.remove(&norm);
                    }

                    let is_new = self.emitted_tool_ids.insert(call_id.clone());
                    if let Some(ref task_id) = child_task {
                        self.tool_owner_subagent.insert(call_id.clone(), task_id.clone());
                        events.push(HarnessEvent::SubagentAct {
                            thread_id: thread_id.clone(),
                            harness_subagent_id: task_id.clone(),
                            subagent_title: child_title.clone(),
                            harness_call_id: call_id,
                            kind: Some(fmt.kind.to_string()),
                            title: Some(fmt.title),
                            state: Some("working".to_string()),
                            detail: fmt.detail,
                        });
                    } else {
                        events.push(HarnessEvent::Act {
                            thread_id: thread_id.clone(),
                            harness_call_id: call_id,
                            is_new,
                            kind: Some(fmt.kind.to_string()),
                            title: Some(fmt.title),
                            state: Some("working".to_string()),
                            detail: fmt.detail,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn handle_user_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let is_replay = value
            .get("isReplay")
            .or_else(|| value.get("is_replay"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !is_replay
            && let Some(uuid) = value.get("uuid").and_then(Value::as_str)
            && let Some(pos) = self.pending_steers.iter().position(|s| s.uuid == uuid)
        {
            let steer = self.pending_steers.remove(pos);
            events.push(HarnessEvent::SteerAnswered {
                steer: steer.steer_id,
                taken: Ok(()),
            });
            self.flush_deferred_turn_finish(events);
        }

        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let parent_id = value.get("parent_tool_use_id").and_then(Value::as_str);
        if let Some(pid) = parent_id
            && !self.launcher_to_task.contains_key(pid)
        {
            self.buffered_child_messages
                .entry(pid.to_string())
                .or_default()
                .push(value.clone());
            return;
        }
        let Some(blocks) = value
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            return;
        };

        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(call_id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            let is_error = block.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            if let Some((plan_path, content)) = self.pending_plan_writes.remove(call_id)
                && !is_error
            {
                self.tracked_plan_files
                    .insert(plan_path.to_string_lossy().into_owned(), content);
            }
            if self.pending_subagent_launches.contains_key(call_id) || self.launcher_to_task.contains_key(call_id) {
                continue;
            }
            if !self.emitted_tool_ids.contains(call_id) {
                continue;
            }
            let state = if is_error { "failed" } else { "done" };
            let title = self.tool_titles.get(call_id).map(String::as_str).unwrap_or("");
            let detail = format_tool_result_detail(title, block.get("content"), is_error)
                .map(|d| self.redact_for_thread(Some(&thread_id), &d));

            let subagent_id = parent_id
                .and_then(|pid| self.launcher_to_task.get(pid).cloned())
                .or_else(|| self.tool_owner_subagent.get(call_id).cloned());
            if let Some(task_id) = subagent_id {
                let sub_title = self.task_titles.get(&task_id).cloned();
                events.push(HarnessEvent::SubagentAct {
                    thread_id: thread_id.clone(),
                    harness_subagent_id: task_id,
                    subagent_title: sub_title,
                    harness_call_id: call_id.to_string(),
                    kind: None,
                    title: None,
                    state: Some(state.to_string()),
                    detail,
                });
            } else {
                events.push(HarnessEvent::Act {
                    thread_id: thread_id.clone(),
                    harness_call_id: call_id.to_string(),
                    is_new: false,
                    kind: None,
                    title: None,
                    state: Some(state.to_string()),
                    detail,
                });
            }
        }
    }

    fn handle_system_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(subtype) = value.get("subtype").and_then(Value::as_str) else {
            return;
        };
        let Some(thread_id) = self.active_thread_id().map(str::to_string) else {
            return;
        };
        let Some(session_id) = self.thread_to_session.get(&thread_id).cloned() else {
            return;
        };

        match subtype {
            "status" => {
                if let Some(raw_mode) = value.get("permissionMode").and_then(Value::as_str)
                    && let Some(mode) = from_claude_mode(raw_mode)
                {
                    let changed = self.session_modes.get(&session_id).map(String::as_str) != Some(mode);
                    if changed {
                        self.session_modes.insert(session_id, mode.to_string());
                        events.push(HarnessEvent::CatalogUpdated {
                            thread_id,
                            catalog: None,
                            current_model: None,
                            current_mode: Some(mode.to_string()),
                            effort_changed: false,
                        });
                    }
                }
            }
            "task_started" => {
                let tool_use_id = value.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                let raw_task_id = value
                    .get("task_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(tool_use_id);
                if raw_task_id.is_empty() {
                    return;
                }
                let task_id = raw_task_id.to_string();
                let launch = if !tool_use_id.is_empty() {
                    self.launcher_to_task.insert(tool_use_id.to_string(), task_id.clone());
                    self.pending_subagent_launches.remove(tool_use_id)
                } else {
                    None
                };
                self.thread_subagent_ids
                    .entry(thread_id.clone())
                    .or_default()
                    .insert(task_id.clone());
                self.task_to_thread.insert(task_id.clone(), thread_id.clone());

                let desc = value
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let title = desc
                    .or_else(|| launch.as_ref().and_then(|l| l.title.clone()))
                    .unwrap_or_else(|| "Subagent".to_string());
                self.task_titles.insert(task_id.clone(), title.clone());

                events.push(HarnessEvent::SubagentUpdated {
                    thread_id: thread_id.clone(),
                    harness_subagent_id: task_id.clone(),
                    title: Some(title.clone()),
                    state: Some("working".to_string()),
                    error: None,
                    from_launcher: false,
                });

                let prompt = value
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| launch.and_then(|l| l.prompt));
                if let Some(prompt_text) = prompt
                    && self.prompted_subagents.insert(task_id.clone())
                {
                    events.push(HarnessEvent::SubagentMessage {
                        thread_id,
                        harness_subagent_id: task_id,
                        title: Some(title),
                        role: "prompt".to_string(),
                        text: prompt_text,
                    });
                }

                if !tool_use_id.is_empty()
                    && let Some(buffered) = self.buffered_child_messages.remove(tool_use_id)
                {
                    for msg in buffered {
                        self.handle_message(msg, events);
                    }
                }
            }
            "task_progress" | "task_updated" => {
                let raw_task_id = value.get("task_id").and_then(Value::as_str).unwrap_or("");
                if raw_task_id.is_empty() {
                    return;
                }
                let new_title = value
                    .get("patch")
                    .and_then(|p| p.get("description"))
                    .or_else(|| value.get("description"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(ref t) = new_title
                    && self.task_titles.get(raw_task_id) != Some(t)
                {
                    self.task_titles.insert(raw_task_id.to_string(), t.clone());
                    events.push(HarnessEvent::SubagentUpdated {
                        thread_id,
                        harness_subagent_id: raw_task_id.to_string(),
                        title: new_title,
                        state: None,
                        error: None,
                        from_launcher: false,
                    });
                }
            }
            "task_notification" => {
                let tool_use_id = value.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                let task_id = value
                    .get("task_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .or_else(|| self.launcher_to_task.get(tool_use_id).map(String::as_str))
                    .unwrap_or("");
                if task_id.is_empty() {
                    return;
                }
                let raw_status = value.get("status").and_then(Value::as_str).unwrap_or("completed");
                let state = if self.stopped_subagent_tasks.remove(task_id) || raw_status == "stopped" {
                    "stopped"
                } else if raw_status == "failed" {
                    "failed"
                } else {
                    "done"
                };
                let summary = value
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| self.redact_for_thread(Some(&thread_id), s));
                let error = (state == "failed").then_some(summary).flatten();
                events.push(HarnessEvent::SubagentUpdated {
                    thread_id,
                    harness_subagent_id: task_id.to_string(),
                    title: None,
                    state: Some(state.to_string()),
                    error,
                    from_launcher: false,
                });
            }
            _ => {}
        }
    }

    fn handle_command_lifecycle(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let Some(cmd_uuid) = value.get("command_uuid").and_then(Value::as_str) else {
            return;
        };
        let Some(state) = value.get("state").and_then(Value::as_str) else {
            return;
        };
        match state {
            "started" => {
                if let Some(pos) = self.pending_steers.iter().position(|s| s.uuid == cmd_uuid) {
                    let steer = self.pending_steers.remove(pos);
                    events.push(HarnessEvent::SteerAnswered {
                        steer: steer.steer_id,
                        taken: Ok(()),
                    });
                    self.flush_deferred_turn_finish(events);
                }
            }
            "cancelled" | "discarded" | "refused" => {
                if let Some(pos) = self.pending_steers.iter().position(|s| s.uuid == cmd_uuid) {
                    let steer = self.pending_steers.remove(pos);
                    let reason = value
                        .get("reason")
                        .or_else(|| value.get("error"))
                        .or_else(|| value.get("message"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("The harness could not take that steer.")
                        .to_string();
                    let tid = self.active_thread_id().map(str::to_string);
                    let clean = self.redact_for_thread(tid.as_deref(), &reason);
                    events.push(HarnessEvent::SteerAnswered {
                        steer: steer.steer_id,
                        taken: Err(clean),
                    });
                    self.flush_deferred_turn_finish(events);
                }
            }
            _ => {}
        }
    }

    fn flush_deferred_turn_finish(&mut self, events: &mut Vec<HarnessEvent>) {
        if self.pending_steers.is_empty()
            && let Some((turn, thread_id, outcome)) = self.deferred_turn_finish.take()
        {
            events.push(HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome,
            });
        }
    }

    fn send_cancel_for_pending_steers(&mut self) {
        let mut to_cancel = Vec::new();
        for steer in &mut self.pending_steers {
            if !steer.cancel_sent {
                steer.cancel_sent = true;
                to_cancel.push((steer.steer_id, steer.uuid.clone()));
            }
        }
        for (steer_id, uuid) in to_cancel {
            if let Some(transport) = self.transport.as_mut() {
                let req_id = transport.next_request_id();
                transport.send_json(&cancel_async_message_request(&req_id, &uuid));
                self.pending_controls
                    .insert(req_id, PendingControl::CancelAsyncMessage { steer_id, uuid });
            }
        }
    }

    fn handle_result_message(&mut self, value: &Value, events: &mut Vec<HarnessEvent>) {
        let errors: Vec<String> = value
            .get("errors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();

        if !self.session_initialized
            && errors.iter().any(|e| is_missing_session_text(e))
            && self.perform_missing_resume_retry(events)
        {
            return;
        }

        let Some((turn, thread_id)) = self.active_turn.take() else {
            self.send_cancel_for_pending_steers();
            return;
        };
        let was_stopped = std::mem::take(&mut self.stop_requested);
        self.main_stream_saw_text = false;

        let is_error = value.get("is_error").and_then(Value::as_bool).unwrap_or(false);
        let subtype = value.get("subtype").and_then(Value::as_str).unwrap_or("success");

        let outcome = if was_stopped {
            TurnOutcome::Stopped
        } else if is_error || subtype != "success" {
            let raw_msg = if !errors.is_empty() {
                errors.join("; ")
            } else {
                value
                    .get("result")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Claude Code did not finish the turn.")
                    .to_string()
            };
            TurnOutcome::Failed(self.redact_for_thread(Some(&thread_id), &raw_msg))
        } else {
            TurnOutcome::Done
        };
        if !self.pending_steers.is_empty() {
            self.send_cancel_for_pending_steers();
            self.deferred_turn_finish = Some((turn, thread_id, outcome));
        } else {
            events.push(HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome,
            });
        }
    }

    fn active_thread_id(&self) -> Option<&str> {
        self.options
            .thread_id
            .as_deref()
            .or_else(|| self.pending_session.as_ref().map(|s| s.thread_id.as_str()))
    }

    fn send_json(&mut self, value: &Value) {
        if let Some(transport) = self.transport.as_mut() {
            transport.send_json(value);
        }
    }

    fn reset_thread_ephemeral(&mut self) {
        self.active_turn = None;
        self.deferred_turn_finish = None;
        self.stop_requested = false;
        self.main_stream_saw_text = false;
        self.pending_steers.clear();
        self.pending_controls.clear();
        self.permissions.clear();
        self.emitted_tool_ids.clear();
        self.tool_titles.clear();
        self.pending_plan_writes.clear();
        self.pending_subagent_launches.clear();
        self.launcher_to_task.clear();
        self.task_to_thread.clear();
        self.task_titles.clear();
        self.prompted_subagents.clear();
        self.stopped_subagent_tasks.clear();
        self.subagent_stream_saw_text.clear();
        self.tool_owner_subagent.clear();
        self.buffered_child_messages.clear();
        self.session_initialized = false;
    }
}

fn is_missing_session_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("no conversation found")
}

/// Missing `claude_code_version` is tolerated here because
/// `probe_program_version` already enforces `--version` before launch.
fn check_claude_version(body: &Value) -> Option<String> {
    let raw = body.get("claude_code_version").and_then(Value::as_str)?;
    let parsed = crate::probe::parse_semver(raw)?;
    (parsed < crate::probe::MIN_CLAUDE_CODE_VERSION).then(|| {
        format!(
            "Version {raw} is older than Lever supports (requires {}.{}.{} or newer).",
            crate::probe::MIN_CLAUDE_CODE_VERSION.0,
            crate::probe::MIN_CLAUDE_CODE_VERSION.1,
            crate::probe::MIN_CLAUDE_CODE_VERSION.2
        )
    })
}

pub(crate) fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    out
}

impl Harness for ClaudeHarness {
    fn pid(&self) -> Option<u32> {
        self.transport.as_ref().map(ClaudeTransport::pid)
    }

    fn start_time(&self) -> Option<u64> {
        self.transport.as_ref().map(ClaudeTransport::started)
    }

    fn stdout_fd(&self) -> Option<RawFd> {
        self.transport.as_ref().map(ClaudeTransport::stdout_fd)
    }

    fn stdin_fd(&self) -> Option<RawFd> {
        self.transport.as_ref().and_then(ClaudeTransport::stdin_fd)
    }

    fn wants_write(&self) -> bool {
        self.transport.as_ref().is_some_and(ClaudeTransport::wants_write)
    }

    fn on_writable(&mut self) -> bool {
        self.transport.as_mut().is_none_or(ClaudeTransport::on_writable)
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
            transport.read_messages(|msg| raw_messages.push(msg))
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
                // Retry respawned a fresh process with `--session-id`.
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
        self.transport.as_ref().and_then(ClaudeTransport::fault)
    }

    fn has_exited(&mut self) -> bool {
        let exited = self.transport.as_mut().is_some_and(ClaudeTransport::has_exited);
        if !exited {
            return false;
        }
        if !self.is_probe_slot && self.can_retry_missing_resume() {
            let mut events = Vec::new();
            // Drain any final lines emitted before exit (such as "No conversation found"),
            // which may themselves trigger the retry, or fall back to retrying now.
            let mut raw_messages = Vec::new();
            if let Some(transport) = self.transport.as_mut() {
                let _ = transport.read_messages(|msg| raw_messages.push(msg));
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
                },
                None,
            )
            | (
                PendingPermission::Plan {
                    request_id,
                    tool_use_id,
                    ..
                },
                None,
            )
            | (
                PendingPermission::Question {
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

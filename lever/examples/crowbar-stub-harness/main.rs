//! A scripted ACP v1 stub harness for Lever's and `crowbar-agent`'s tests.
//!
//! Reads newline-delimited JSON-RPC 2.0 messages on standard input and writes
//! responses and `session/update` notifications on standard output, using the
//! official `agent-client-protocol-schema` v1 types for known ACP messages.
//!
//! A session's ID is `session_prefix` and a count. With no prefix in the
//! script, the prefix has the stub's process ID in it, so a stub started
//! again gives no ID the one before it gave. A script that sets the prefix
//! gets the same IDs from every stub, which is how a test has a harness hand
//! out an ID twice.
//!
//! With `modes` in the script, it offers modes as OpenCode does: a session
//! configuration option of category `mode` with each primary agent in
//! `OPENCODE_CONFIG_CONTENT`, then `build` and `plan`, starting in that
//! configuration's `default_agent`. An `ask` step asks before it acts when the
//! session's agent has `ask` for its permission, as OpenCode does: it waits
//! for the answer, and a reject ends the turn as cancelled. A turn that is
//! cancelled while it asks withdraws the request with `$/cancel_request`.
//!
//! A Model with `efforts` in the script has effort levels as OpenCode's have:
//! a session configuration option of category `thought_level`, offered only
//! while the session is at that Model, with those levels and `default`. With
//! `commands` in the script, each new or loaded session is followed by an
//! `available_commands_update` that names them.
//!
//! With `steering` in the script, it steers as OpenCode 2.4.1 does: its
//! `initialize` answer says `_meta.steering.supported`, and a
//! `_session/steering` request for a session whose prompt runs is answered
//! `injected` and handed to that prompt, where an `await_steer` step takes
//! it. For a session with no prompt running, or with `steer_refused`, it is
//! answered `promptRequired`.
//!
//! Usage:
//!   crowbar-stub-harness --script <path> [--log <path>]

#![expect(clippy::unwrap_used, reason = "test-only stub harness binary")]
#![expect(clippy::expect_used, reason = "test-only stub harness binary")]

mod script;
mod steps;
mod subagent;

use agent_client_protocol_schema::ProtocolVersion;
use agent_client_protocol_schema::v1::{
    AGENT_METHOD_NAMES, AgentCapabilities, AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate,
    CLIENT_METHOD_NAMES, CancelNotification, CloseSessionRequest, CloseSessionResponse, ConfigOptionUpdate,
    ContentBlock, Error as AcpError, Implementation, InitializeRequest, InitializeResponse, JsonRpcMessage,
    ListSessionsRequest, ListSessionsResponse, LoadSessionRequest, LoadSessionResponse, McpServer, NewSessionRequest,
    NewSessionResponse, Notification, PromptRequest, PromptResponse, Request, RequestId, Response, SessionCapabilities,
    SessionCloseCapabilities, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOption, SessionId,
    SessionInfo, SessionListCapabilities, SessionNotification, SessionUpdate, SetSessionConfigOptionRequest,
    SetSessionConfigOptionResponse, StopReason, UnstructuredCommandInput,
};
use crowbar_ipc::root_helper::ENV_THREAD_ID;
use script::{
    DEFAULT_EFFORT, Modes, Script, ScriptPicker, Step, StubExternalSession, StubModel, change_store_after_listing,
    parse_stop_reason,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;
use steps::{AgyCallSpec, McpCallSpec, ask, emit_step, run_agy_call, run_mcp_call};
use subagent::run_subagent_step;

struct Options {
    script: PathBuf,
    log: Option<PathBuf>,
    env_out: Option<PathBuf>,
}

fn parse_options(args: &[String]) -> Option<Options> {
    let mut script = None;
    let mut log = None;
    let mut env_out = None;
    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let value = iter.next()?;
        match flag.as_str() {
            "--script" if script.is_none() => script = Some(PathBuf::from(value)),
            "--log" if log.is_none() => log = Some(PathBuf::from(value)),
            "--env-out" if env_out.is_none() => env_out = Some(PathBuf::from(value)),
            _ => return None,
        }
    }
    Some(Options {
        script: script?,
        log,
        env_out,
    })
}

struct Writer {
    stdout: Mutex<io::Stdout>,
    explicit_nulls: bool,
}

impl Writer {
    fn new(explicit_nulls: bool) -> Self {
        Self {
            stdout: Mutex::new(io::stdout()),
            explicit_nulls,
        }
    }

    /// Writes bytes with no line end after them.
    fn send_unfinished(&self, bytes: &[u8]) {
        let mut out = self.stdout.lock().unwrap();
        let _ = out.write_all(bytes);
        let _ = out.flush();
    }

    /// Writes messages in one write, so the reader takes them in one read.
    fn send_together(&self, values: &[Value]) {
        let text: String = values.iter().map(|v| format!("{v}\n")).collect();
        self.send_unfinished(text.as_bytes());
    }

    fn send(&self, value: &Value) {
        let line = value.to_string();
        let mut out = self.stdout.lock().unwrap();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    fn send_result<R: serde::Serialize>(&self, id: RequestId, result: R) {
        let msg = JsonRpcMessage::wrap(Response::<R, AcpError>::new(id, Ok(result)));
        let mut value = serde_json::to_value(msg).expect("serialize response");
        if self.explicit_nulls {
            value["error"] = Value::Null;
        }
        self.send(&value);
    }

    fn send_error(&self, id: RequestId, err: AcpError) {
        let msg = JsonRpcMessage::wrap(Response::<Value, AcpError>::new(id, Err(err)));
        let value = serde_json::to_value(msg).expect("serialize error response");
        self.send(&value);
    }

    fn send_update(&self, session_id: &SessionId, update: SessionUpdate) {
        let notif = JsonRpcMessage::wrap(Notification {
            method: CLIENT_METHOD_NAMES.session_update.into(),
            params: Some(SessionNotification::new(session_id.clone(), update)),
        });
        let mut value = serde_json::to_value(notif).expect("serialize session notification");
        if self.explicit_nulls {
            value["id"] = Value::Null;
        }
        self.send(&value);
    }

    fn send_raw_update(&self, session_id: &SessionId, raw_update: Value) {
        let msg = json!({
            "jsonrpc": "2.0",
            "method": CLIENT_METHOD_NAMES.session_update,
            "params": {
                "sessionId": session_id.0.as_ref(),
                "update": raw_update,
            }
        });
        self.send(&msg);
    }
}

struct CancelFlag {
    cancelled: Mutex<bool>,
    cv: Condvar,
}

impl CancelFlag {
    fn new() -> Self {
        Self {
            cancelled: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn cancel(&self) {
        let mut guard = self.cancelled.lock().unwrap();
        *guard = true;
        self.cv.notify_all();
    }

    fn is_cancelled(&self) -> bool {
        *self.cancelled.lock().unwrap()
    }

    /// Sleeps for `dur`, waking early if cancelled. Returns `true` if cancelled.
    fn sleep_or_cancel(&self, dur: Duration) -> bool {
        let guard = self.cancelled.lock().unwrap();
        if *guard {
            return true;
        }
        let (guard, _) = self.cv.wait_timeout(guard, dur).unwrap();
        *guard
    }

    fn wait_cancelled(&self) {
        let mut guard = self.cancelled.lock().unwrap();
        while !*guard {
            guard = self.cv.wait(guard).unwrap();
        }
    }
}

/// Messages steered into each session's running prompt, until a step takes them.
type Steers = Mutex<HashMap<String, std::collections::VecDeque<String>>>;

/// Waits until a message is steered into the session, or the turn is
/// cancelled, and returns the message, or `None` when cancelled.
fn await_steer(steers: &Steers, session: &str, cancel: &CancelFlag) -> Option<String> {
    loop {
        if let Some(text) = steers
            .lock()
            .unwrap()
            .get_mut(session)
            .and_then(std::collections::VecDeque::pop_front)
        {
            return Some(text);
        }
        if cancel.sleep_or_cancel(Duration::from_millis(10)) {
            return None;
        }
    }
}

/// What an `ask` step needs from the stub beyond its session.
struct Asking<'a> {
    modes: &'a Modes,
    session_modes: &'a Mutex<HashMap<String, String>>,
    always: &'a Mutex<HashMap<String, Vec<String>>>,
    replies: &'a Replies,
    next_request: &'a AtomicU64,
}

/// What an `ask` step came to.
#[derive(PartialEq)]
enum Asked {
    /// The turn goes on.
    Went,
    /// The person said no, or the turn was cancelled while it asked: the
    /// turn ends as cancelled.
    Ended,
}

/// Answers Lever sends to the stub's own requests, by request ID.
type Replies = Mutex<HashMap<String, std::sync::mpsc::Sender<Value>>>;

fn prompt_text(req: &PromptRequest) -> String {
    req.prompt
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The effort levels a session at `model` offers: the Model's own, then
/// `default`. None when the Model has no levels.
fn effort_levels(models: Option<&[StubModel]>, model: Option<&str>) -> Vec<String> {
    let model = model.or_else(|| models.and_then(|m| m.first()).map(|m| m.id.as_str()));
    let mut levels = models
        .and_then(|list| list.iter().find(|m| Some(m.id.as_str()) == model))
        .map_or_default(|m| m.efforts.clone());
    if !levels.is_empty() {
        levels.push(DEFAULT_EFFORT.to_string());
    }
    levels
}

/// A level's name, as OpenCode makes it: its ID with a capital.
fn effort_name(id: &str) -> String {
    let mut chars = id.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn build_config_options(
    models: Option<&[StubModel]>,
    current: Option<&str>,
    modes: &Modes,
    current_mode: Option<&str>,
    effort: Option<&str>,
) -> Option<Vec<SessionConfigOption>> {
    let mut options = Vec::new();
    if let Some(models) = models {
        let levels = effort_levels(Some(models), current);
        let current = current
            .or_else(|| models.first().map(|m| m.id.as_str()))
            .unwrap_or("")
            .to_string();
        let opts: Vec<SessionConfigSelectOption> = models
            .iter()
            .map(|m| SessionConfigSelectOption::new(m.id.clone(), m.name.clone()))
            .collect();
        options.push(
            SessionConfigOption::select("model", "Model", current, opts).category(SessionConfigOptionCategory::Model),
        );
        if !levels.is_empty() {
            let at = effort
                .filter(|e| levels.iter().any(|level| level == e))
                .unwrap_or(DEFAULT_EFFORT)
                .to_string();
            let opts: Vec<SessionConfigSelectOption> = levels
                .iter()
                .map(|level| SessionConfigSelectOption::new(level.clone(), effort_name(level)))
                .collect();
            options.push(
                SessionConfigOption::select("effort", "Effort", at, opts)
                    .category(SessionConfigOptionCategory::ThoughtLevel),
            );
        }
    }
    if modes.offered {
        let opts: Vec<SessionConfigSelectOption> = modes
            .agents
            .iter()
            .map(|(name, _)| SessionConfigSelectOption::new(name.clone(), name.clone()))
            .collect();
        let current = current_mode.unwrap_or(&modes.default).to_string();
        options.push(
            SessionConfigOption::select("mode", "Session Mode", current, opts)
                .category(SessionConfigOptionCategory::Mode),
        );
    }
    (!options.is_empty()).then_some(options)
}

fn wait_for_file(path: Option<&Path>) {
    while path.is_some_and(|path| !path.exists()) {
        thread::sleep(Duration::from_millis(10));
    }
}

fn read_external_sessions(script: &Script) -> Vec<StubExternalSession> {
    let mut all = script.external_sessions.clone();
    if let Some(path) = &script.sessions_file
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(from_file) = serde_json::from_str::<Vec<StubExternalSession>>(&raw)
    {
        all.extend(from_file);
    }
    all
}

fn run(options: Options) -> Result<(), String> {
    let script_text = std::fs::read_to_string(&options.script).map_err(|e| format!("could not read script: {e}"))?;
    let script: Script = serde_json::from_str(&script_text).map_err(|e| format!("invalid script JSON: {e}"))?;
    if let Some(path) = &script.touch_on_start {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("could not open {path}: {e}"))?;
        writeln!(file, "started").map_err(|e| format!("could not write {path}: {e}"))?;
    }
    if let Some(path) = &script.pid_file {
        std::fs::write(path, std::process::id().to_string()).map_err(|e| format!("could not write {path}: {e}"))?;
    }
    if let Some(env_path) = &options.env_out {
        let snapshot = json!({
            "OPENCODE_CONFIG_CONTENT": std::env::var("OPENCODE_CONFIG_CONTENT").ok(),
            "OPENCODE_DISABLE_FREE_MODELS": std::env::var("OPENCODE_DISABLE_FREE_MODELS").ok(),
            "OPENCODE_DISABLE_MODELS_FETCH": std::env::var("OPENCODE_DISABLE_MODELS_FETCH").ok(),
            ENV_THREAD_ID: std::env::var(ENV_THREAD_ID).ok(),
            "WAYLAND_DISPLAY": std::env::var("WAYLAND_DISPLAY").ok(),
        });
        std::fs::write(env_path, snapshot.to_string())
            .map_err(|e| format!("could not write env snapshot {}: {e}", env_path.display()))?;
    }
    let mut log_file = match &options.log {
        Some(path) => Some(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| format!("could not open log {}: {e}", path.display()))?,
        ),
        None => None,
    };

    let writer = Arc::new(Writer::new(script.explicit_nulls));
    let picker = Arc::new(Mutex::new(ScriptPicker {
        turns: script.turns.clone(),
        next_unmatched: 0,
    }));
    let active_cancels: Arc<Mutex<HashMap<String, Arc<CancelFlag>>>> = Arc::new(Mutex::new(HashMap::new()));
    let session_models: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let session_modes: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let session_efforts: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let session_cwds: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let session_mcps: Arc<Mutex<HashMap<String, Vec<McpServer>>>> = Arc::new(Mutex::new(HashMap::new()));
    let cwd_mcps: Arc<Mutex<HashMap<String, Vec<McpServer>>>> = Arc::new(Mutex::new(HashMap::new()));
    let commands_update = (!script.commands.is_empty()).then(|| {
        AvailableCommandsUpdate::new(
            script
                .commands
                .iter()
                .map(|command| {
                    AvailableCommand::new(command.name.clone(), command.description.clone()).input(
                        command
                            .hint
                            .clone()
                            .map(|hint| AvailableCommandInput::Unstructured(UnstructuredCommandInput::new(hint))),
                    )
                })
                .collect(),
        )
    });
    let always: Arc<Mutex<HashMap<String, Vec<String>>>> = Arc::new(Mutex::new(HashMap::new()));
    let steers: Arc<Steers> = Arc::new(Mutex::new(HashMap::new()));
    let replies: Arc<Replies> = Arc::new(Mutex::new(HashMap::new()));
    let next_request = Arc::new(AtomicU64::new(0));
    let modes = Arc::new(Modes::read(script.modes, script.mode_values.as_deref()));
    let next_session = AtomicU64::new(1);
    let prompted = std::sync::atomic::AtomicBool::new(false);
    let listings = AtomicU64::new(0);
    let free_disabled = std::env::var("OPENCODE_DISABLE_FREE_MODELS").ok().as_deref() == Some("1");
    let default_model = script
        .default_model
        .clone()
        .or_else(|| script.models.as_ref().and_then(|m| m.first().map(|x| x.id.clone())));

    let stdin = io::stdin();
    let reader = BufReader::new(stdin.lock());
    let mut workers = Vec::new();
    let mut awaiting_prompt = HashMap::<String, RequestId>::new();
    let mut delete_failed_once: std::collections::HashSet<String> = std::collections::HashSet::new();
    let instruction_files = configured_instruction_files();
    let mut known_folders: HashMap<std::path::PathBuf, Option<String>> = HashMap::new();
    let mut closed_sessions: std::collections::HashSet<String> = std::collections::HashSet::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(file) = log_file.as_mut() {
            file.write_all(format!("{trimmed}\n").as_bytes())
                .map_err(|e| format!("could not append a message to the stub log: {e}"))?;
        }

        let Ok(raw) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(method) = raw.get("method").and_then(Value::as_str) else {
            if let Some(id) = raw.get("id")
                && let Some(waiting) = replies
                    .lock()
                    .unwrap()
                    .remove(&id.to_string().trim_matches('"').to_string())
            {
                let _ = waiting.send(raw.clone());
            }
            continue;
        };

        if raw.get("id").is_none() {
            if method == AGENT_METHOD_NAMES.session_cancel
                && let Some(params) = raw.get("params")
                && let Ok(cancel) = serde_json::from_value::<CancelNotification>(params.clone())
            {
                let session = cancel.session_id.0.as_ref();
                if let Some(previous) = awaiting_prompt.remove(session) {
                    writer.send_result(previous, PromptResponse::new(StopReason::Cancelled));
                } else if let Some(flag) = active_cancels.lock().unwrap().get(session).cloned() {
                    flag.cancel();
                }
            }
            continue;
        }

        let Ok(req) = serde_json::from_value::<Request<Value>>(raw) else {
            continue;
        };
        let id = req.id;
        let params = req.params.unwrap_or(Value::Null);

        if [AGENT_METHOD_NAMES.session_new, AGENT_METHOD_NAMES.session_load].contains(&req.method.as_ref())
            && let Some(paths) = &instruction_files
            && let Some(file) = log_file.as_mut()
        {
            let mut folder = std::path::PathBuf::new();
            for part in std::path::Path::new(params["cwd"].as_str().unwrap_or_default()).components() {
                match part {
                    std::path::Component::ParentDir => drop(folder.pop()),
                    part => folder.push(part),
                }
            }
            let known = known_folders.entry(folder).or_insert_with(|| read_instructions(paths));
            writeln!(file, "{}", json!({ "instructions": known }))
                .map_err(|e| format!("could not append instructions to the stub log: {e}"))?;
        }

        if req.method.as_ref() == AGENT_METHOD_NAMES.initialize {
            if let Some(err) = &script.initialize_error {
                writer.send_error(id, AcpError::new(err.code, err.message.clone()));
                continue;
            }
            match serde_json::from_value::<InitializeRequest>(params) {
                Ok(_init) => {
                    let mut session_caps = SessionCapabilities::new().close(SessionCloseCapabilities::new());
                    if script.list_sessions || script.sessions_file.is_some() || !script.external_sessions.is_empty() {
                        session_caps = session_caps.list(SessionListCapabilities::new());
                    }
                    if script.delete_session {
                        session_caps =
                            session_caps.delete(agent_client_protocol_schema::v1::SessionDeleteCapabilities::new());
                    }
                    let caps = AgentCapabilities::new()
                        .load_session(script.load_session)
                        .session_capabilities(session_caps);
                    let resp = InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(caps)
                        .agent_info(
                            script
                                .agent_info
                                .clone()
                                .unwrap_or_else(|| Implementation::new("crowbar-stub-harness", "0.1.0")),
                        );
                    let mut resp = serde_json::to_value(resp).expect("serialize initialize response");
                    if script.steering {
                        // Attach steering capability in _meta to match OpenCode 2.4.1.
                        resp["_meta"] = json!({ "steering": { "supported": true } });
                    }
                    writer.send_result(id, resp);
                }
                Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_new {
            thread::sleep(Duration::from_millis(script.new_session_delay_ms));
            wait_for_file(script.new_session_waits_for.as_deref());
            let elsewhere = script
                .models_only_in
                .as_deref()
                .is_some_and(|only| params.get("cwd").and_then(Value::as_str) != Some(only));
            if (script.no_models_when_free_disabled && free_disabled) || elsewhere {
                writer.send_error(
                    id,
                    AcpError::new(-32603, "Internal error: No models are available")
                        .data(json!({ "errorName": "CatalogNotReady" })),
                );
                continue;
            }
            if let Some(err) = &script.new_session_error
                && !script.new_session_error_until.as_deref().is_some_and(Path::exists)
            {
                writer.send_error(id, AcpError::new(err.code, err.message.clone()));
                continue;
            }
            match serde_json::from_value::<NewSessionRequest>(params) {
                Ok(new_req) => {
                    let n = next_session.fetch_add(1, Ordering::Relaxed);
                    let sid = script
                        .session_id
                        .clone()
                        .unwrap_or_else(|| format!("{}{n}", script.session_prefix));
                    let cwd_str = new_req.cwd.to_string_lossy().into_owned();
                    closed_sessions.remove(&sid);
                    session_cwds.lock().unwrap().insert(sid.clone(), cwd_str.clone());
                    if !new_req.mcp_servers.is_empty() {
                        session_mcps
                            .lock()
                            .unwrap()
                            .insert(sid.clone(), new_req.mcp_servers.clone());
                        cwd_mcps.lock().unwrap().insert(cwd_str, new_req.mcp_servers.clone());
                    }
                    if script.emit_catalog_update_on_new_session {
                        let existing: Vec<_> = {
                            let models_map = session_models.lock().unwrap();
                            let modes_map = session_modes.lock().unwrap();
                            let efforts_map = session_efforts.lock().unwrap();
                            models_map
                                .keys()
                                .filter(|existing_sid| existing_sid.as_str() != sid.as_str())
                                .map(|existing_sid| {
                                    (
                                        existing_sid.clone(),
                                        models_map.get(existing_sid).cloned(),
                                        modes_map.get(existing_sid).cloned(),
                                        efforts_map.get(existing_sid).cloned(),
                                    )
                                })
                                .collect()
                        };
                        for (existing_sid, m, mo, ef) in existing {
                            if let Some(opts) = build_config_options(
                                script.models.as_deref(),
                                m.as_deref(),
                                &modes,
                                mo.as_deref(),
                                ef.as_deref(),
                            ) {
                                writer.send_update(
                                    &SessionId::new(existing_sid),
                                    SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(opts)),
                                );
                            }
                        }
                    }
                    if let Some(ref dm) = default_model {
                        session_models.lock().unwrap().insert(sid.clone(), dm.clone());
                    }
                    session_modes.lock().unwrap().insert(sid.clone(), modes.default.clone());
                    let mut resp = NewSessionResponse::new(SessionId::new(sid.clone()));
                    if let Some(opts) =
                        build_config_options(script.models.as_deref(), default_model.as_deref(), &modes, None, None)
                    {
                        resp = resp.config_options(opts);
                    }
                    writer.send_result(id, resp);
                    if let Some(update) = &commands_update {
                        writer.send_update(
                            &SessionId::new(sid),
                            SessionUpdate::AvailableCommandsUpdate(update.clone()),
                        );
                    } else if script.emit_available_commands {
                        writer.send_update(
                            &SessionId::new(sid),
                            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(Vec::new())),
                        );
                    }
                }
                Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_delete {
            if let Some(err) = &script.delete_session_error {
                writer.send_error(id, AcpError::new(err.code, err.message.clone()));
            } else if script.delete_session {
                match serde_json::from_value::<agent_client_protocol_schema::v1::DeleteSessionRequest>(params) {
                    Ok(req) => {
                        let sid = req.session_id.0.as_ref();
                        if script.delete_fail_for.iter().any(|s| s == sid) {
                            writer.send_error(id, AcpError::new(-32603, format!("cannot delete {sid}")));
                            continue;
                        }
                        if script.delete_fail_once_for.as_deref() == Some(sid)
                            && delete_failed_once.insert(sid.to_string())
                        {
                            writer.send_error(id, AcpError::new(-32603, format!("temporary error deleting {sid}")));
                            continue;
                        }
                        session_models.lock().unwrap().remove(sid);
                        let delay = Duration::from_millis(script.delete_delay_ms);
                        if delay.is_zero() {
                            writer.send_result(id, json!({}));
                        } else {
                            let writer = writer.clone();
                            workers.push(thread::spawn(move || {
                                thread::sleep(delay);
                                writer.send_result(id, json!({}));
                            }));
                        }
                    }
                    Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
                }
            } else {
                writer.send_error(id, AcpError::method_not_found());
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_close {
            match serde_json::from_value::<CloseSessionRequest>(params) {
                Ok(close_req) => {
                    session_models.lock().unwrap().remove(close_req.session_id.0.as_ref());
                    session_efforts.lock().unwrap().remove(close_req.session_id.0.as_ref());
                    closed_sessions.insert(close_req.session_id.0.as_ref().to_string());
                    writer.send_result(id, CloseSessionResponse::new());
                }
                Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_set_config_option {
            match serde_json::from_value::<SetSessionConfigOptionRequest>(params) {
                Ok(set_req) => {
                    let sid = set_req.session_id.0.as_ref().to_string();
                    let val = set_req.value.as_value_id().map_or_default(|v| v.0.as_ref().to_string());
                    if set_req.config_id.0.as_ref() == "mode" {
                        let refused = script.refuse_mode.as_deref() == Some(val.as_str());
                        if refused && let Some(child) = &script.refusal_rides_with {
                            let error = JsonRpcMessage::wrap(Response::<Value, AcpError>::new(
                                id,
                                Err(AcpError::invalid_params().data(json!("unknown mode"))),
                            ));
                            writer.send_together(&[
                                serde_json::to_value(error).expect("serialize error response"),
                                json!({
                                    "jsonrpc": "2.0",
                                    "method": "opencode/session/child_update",
                                    "params": {
                                        "rootSessionId": sid,
                                        "childSessionId": child,
                                        "parentSessionId": sid,
                                        "depth": 1,
                                        "type": "status",
                                        "status": "running",
                                    },
                                }),
                            ]);
                            continue;
                        }
                        if !modes.offered || !modes.has(&val) || refused {
                            writer.send_error(id, AcpError::invalid_params().data(json!("unknown mode")));
                            continue;
                        }
                        // Update mode immediately even when the RPC reply is delayed.
                        session_modes.lock().unwrap().insert(sid.clone(), val.clone());
                        let model = session_models.lock().unwrap().get(&sid).cloned();
                        let effort = session_efforts.lock().unwrap().get(&sid).cloned();
                        let mut opts = build_config_options(
                            script.models.as_deref(),
                            model.as_deref(),
                            &modes,
                            Some(&val),
                            effort.as_deref(),
                        )
                        .unwrap_or_default();
                        if script.partial_config_replies {
                            opts.retain(|o| o.id.0.as_ref() == "mode");
                        }
                        if script.mode_update_first {
                            writer.send_update(
                                &set_req.session_id,
                                SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(opts.clone())),
                            );
                        }
                        let delay = Duration::from_millis(script.set_config_delay_ms);
                        let waits_for = script.set_config_waits_for.clone();
                        let at_once = delay.is_zero() && waits_for.is_none();
                        let writer = writer.clone();
                        let rides = script.mode_reply_rides_with_ask.clone();
                        let rides_text = script.mode_reply_rides_with_text.clone();
                        let parent = sid.clone();
                        let respond = move || {
                            thread::sleep(delay);
                            wait_for_file(waits_for.as_deref());
                            if let Some(said) = rides_text {
                                let reply =
                                    JsonRpcMessage::wrap(Response::<SetSessionConfigOptionResponse, AcpError>::new(
                                        id,
                                        Ok(SetSessionConfigOptionResponse::new(opts)),
                                    ));
                                writer.send_together(&[
                                    serde_json::to_value(reply).expect("serialize response"),
                                    json!({
                                        "jsonrpc": "2.0",
                                        "method": CLIENT_METHOD_NAMES.session_update,
                                        "params": {
                                            "sessionId": parent,
                                            "update": {
                                                "sessionUpdate": "agent_message_chunk",
                                                "content": { "type": "text", "text": said }
                                            }
                                        }
                                    }),
                                ]);
                                return;
                            }
                            let Some(child) = rides else {
                                writer.send_result(id, SetSessionConfigOptionResponse::new(opts));
                                return;
                            };
                            let reply =
                                JsonRpcMessage::wrap(Response::<SetSessionConfigOptionResponse, AcpError>::new(
                                    id,
                                    Ok(SetSessionConfigOptionResponse::new(opts)),
                                ));
                            writer.send_together(&[
                                serde_json::to_value(reply).expect("serialize response"),
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": 9000,
                                    "method": CLIENT_METHOD_NAMES.session_request_permission,
                                    "params": {
                                        "sessionId": parent,
                                        "toolCall": {
                                            "toolCallId": format!("{child}:call_rides"),
                                            "title": "Rides: Read /tmp/rides",
                                            "kind": "read",
                                            "status": "pending",
                                            "rawInput": { "path": "/tmp/rides" },
                                            "_meta": { "opencode/child-session": {
                                                "id": child, "parentID": parent, "depth": 1, "title": "Rides"
                                            } }
                                        },
                                        "options": [
                                            { "optionId": "once", "name": "Allow once", "kind": "allow_once" },
                                            { "optionId": "reject", "name": "Reject", "kind": "reject_once" }
                                        ]
                                    }
                                }),
                            ]);
                        };
                        if at_once {
                            respond();
                        } else {
                            workers.push(thread::spawn(respond));
                        }
                        continue;
                    }
                    if set_req.config_id.0.as_ref() == "effort" {
                        let model = session_models.lock().unwrap().get(&sid).cloned();
                        let offered = effort_levels(script.models.as_deref(), model.as_deref()).contains(&val);
                        if !offered || script.refuse_effort.as_deref() == Some(val.as_str()) {
                            writer.send_error(id, AcpError::invalid_params().data(json!("unknown effort")));
                            continue;
                        }
                        let before = session_efforts.lock().unwrap().insert(sid.clone(), val.clone());
                        let mode = session_modes.lock().unwrap().get(&sid).cloned();
                        let options = |effort: Option<&str>| {
                            build_config_options(
                                script.models.as_deref(),
                                model.as_deref(),
                                &modes,
                                mode.as_deref(),
                                effort,
                            )
                            .unwrap_or_default()
                        };
                        let mut opts = options(Some(&val));
                        if script.partial_config_replies {
                            opts.retain(|o| o.id.0.as_ref() == "effort");
                        }
                        // When simulating effort lag, reply with the prior effort before emitting the update.
                        let lagging = script.effort_answer_lags.then(|| options(before.as_deref()));
                        let delay = Duration::from_millis(script.set_config_delay_ms);
                        let waits_for = script.set_config_waits_for.clone();
                        let at_once = delay.is_zero() && waits_for.is_none();
                        let writer = writer.clone();
                        let session = SessionId::new(sid.clone());
                        let respond = move || {
                            thread::sleep(delay);
                            wait_for_file(waits_for.as_deref());
                            match lagging {
                                Some(old) => {
                                    writer.send_result(id, SetSessionConfigOptionResponse::new(old));
                                    writer.send_update(
                                        &session,
                                        SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(opts)),
                                    );
                                }
                                None => writer.send_result(id, SetSessionConfigOptionResponse::new(opts)),
                            }
                        };
                        if at_once {
                            respond();
                        } else {
                            workers.push(thread::spawn(respond));
                        }
                        continue;
                    }
                    let valid = script
                        .models
                        .as_ref()
                        .is_some_and(|list| list.iter().any(|m| m.id == val));
                    if set_req.config_id.0.as_ref() != "model" || !valid {
                        writer.send_error(id, AcpError::invalid_params().data(json!("unknown model")));
                    } else {
                        let delay = Duration::from_millis(script.set_config_delay_ms);
                        let waits_for = script.set_config_waits_for.clone();
                        let at_once = delay.is_zero() && waits_for.is_none();
                        let writer = writer.clone();
                        let models = script.models.clone();
                        let session_models = Arc::clone(&session_models);
                        let mode = session_modes.lock().unwrap().get(&sid).cloned();
                        let effort = session_efforts.lock().unwrap().get(&sid).cloned();
                        let modes = Arc::clone(&modes);
                        let partial = script.partial_config_replies;
                        let respond = move || {
                            thread::sleep(delay);
                            wait_for_file(waits_for.as_deref());
                            session_models.lock().unwrap().insert(sid, val.clone());
                            let mut opts = build_config_options(
                                models.as_deref(),
                                Some(&val),
                                &modes,
                                mode.as_deref(),
                                effort.as_deref(),
                            )
                            .unwrap_or_default();
                            if partial {
                                opts.retain(|o| o.id.0.as_ref() == "model");
                            }
                            writer.send_result(id, SetSessionConfigOptionResponse::new(opts));
                        };
                        if at_once {
                            respond();
                        } else {
                            workers.push(thread::spawn(respond));
                        }
                    }
                }
                Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_list {
            if !(script.list_sessions || script.sessions_file.is_some() || !script.external_sessions.is_empty()) {
                writer.send_error(id, AcpError::method_not_found());
                continue;
            }
            if script.withhold_list_after_prompt && prompted.load(Ordering::Relaxed) {
                continue;
            }
            if let (Some(fail_on), Some(starts)) = (script.fail_list_on_start, &script.touch_on_start)
                && std::fs::read_to_string(starts).map_or(0, |t| t.lines().count()) == fail_on
            {
                writer.send_error(id, AcpError::new(-32000, "store is busy".to_string()));
                continue;
            }
            match serde_json::from_value::<ListSessionsRequest>(params) {
                Ok(list_req) => {
                    let all = read_external_sessions(&script);
                    let filtered: Vec<&StubExternalSession> = all
                        .iter()
                        .filter(|s| {
                            list_req
                                .cwd
                                .as_ref()
                                .is_none_or(|wanted| wanted.to_string_lossy() == s.cwd)
                        })
                        .collect();
                    let offset: usize = list_req
                        .cursor
                        .as_deref()
                        .and_then(|c| c.parse::<usize>().ok())
                        .unwrap_or(0);
                    let page_size = script.list_page_size.unwrap_or(filtered.len().max(1));
                    let end = (offset + page_size).min(filtered.len());
                    let page: Vec<SessionInfo> = filtered
                        .get(offset..end)
                        .unwrap_or(&[])
                        .iter()
                        .map(|s| {
                            let mut info = SessionInfo::new(s.session_id.clone(), PathBuf::from(&s.cwd));
                            if let Some(title) = &s.title {
                                info = info.title(title.clone());
                            }
                            if let Some(updated_at) = &s.updated_at {
                                info = info.updated_at(updated_at.clone());
                            }
                            if s.is_subagent || s.parent_session_id.is_some() {
                                let mut meta = serde_json::Map::new();
                                if s.is_subagent {
                                    meta.insert("isSubagent".to_string(), json!(true));
                                }
                                if let Some(parent) = &s.parent_session_id {
                                    meta.insert("parentSessionId".to_string(), json!(parent));
                                }
                                info = info.meta(meta);
                            }
                            info
                        })
                        .collect();
                    let mut resp = ListSessionsResponse::new(page);
                    let last_page = end >= filtered.len();
                    if !last_page {
                        resp = resp.next_cursor(end.to_string());
                    }
                    let listed = if last_page {
                        listings.fetch_add(1, Ordering::Relaxed) + 1
                    } else {
                        0
                    };
                    if let Some(path) = &script.touch_on_list
                        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path)
                    {
                        let _ = writeln!(file, "listed");
                    }
                    change_store_after_listing(&script, true, listed);
                    writer.send_result(id, resp);
                    change_store_after_listing(&script, false, listed);
                }
                Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_load {
            match serde_json::from_value::<LoadSessionRequest>(params) {
                Ok(load_req) => {
                    if !script.load_session {
                        writer.send_error(id, AcpError::method_not_found());
                    } else if let Some(err) = &script.load_session_error {
                        writer.send_error(id, AcpError::new(err.code, err.message.clone()));
                    } else {
                        let sid = load_req.session_id.0.as_ref().to_string();
                        let cwd_str = load_req.cwd.to_string_lossy().into_owned();
                        session_cwds.lock().unwrap().insert(sid.clone(), cwd_str.clone());
                        if !load_req.mcp_servers.is_empty() {
                            session_mcps
                                .lock()
                                .unwrap()
                                .insert(sid.clone(), load_req.mcp_servers.clone());
                            cwd_mcps.lock().unwrap().insert(cwd_str, load_req.mcp_servers.clone());
                        }
                        if let Some(mode) = &script.load_mode {
                            session_modes
                                .lock()
                                .unwrap()
                                .entry(sid.clone())
                                .or_insert_with(|| mode.clone());
                        }
                        let external = read_external_sessions(&script)
                            .into_iter()
                            .find(|s| s.session_id == sid);
                        let external_history = external.map(|s| s.history).filter(|h| !h.is_empty());
                        let (writer, replay) = (
                            writer.clone(),
                            external_history.unwrap_or_else(|| script.load_replay.clone()),
                        );
                        let delay = Duration::from_millis(script.load_delay_ms);
                        let waits_for = script.load_waits_for.clone();
                        let cur = session_models
                            .lock()
                            .unwrap()
                            .get(&sid)
                            .cloned()
                            .or_else(|| default_model.clone());
                        if let Some(model) = &cur {
                            session_models
                                .lock()
                                .unwrap()
                                .entry(sid.clone())
                                .or_insert_with(|| model.clone());
                        }
                        let mode = session_modes.lock().unwrap().get(&sid).cloned();
                        let effort = session_efforts.lock().unwrap().get(&sid).cloned();
                        let opts = build_config_options(
                            script.models.as_deref(),
                            cur.as_deref(),
                            &modes,
                            mode.as_deref(),
                            effort.as_deref(),
                        );
                        let commands = commands_update.clone();
                        workers.push(thread::spawn(move || {
                            thread::sleep(delay);
                            wait_for_file(waits_for.as_deref());
                            for step in &replay {
                                let _ = emit_step(&writer, &load_req.session_id, step, None, cur.as_deref());
                            }
                            let mut resp = LoadSessionResponse::new();
                            if let Some(opts) = opts {
                                resp = resp.config_options(opts);
                            }
                            writer.send_result(id, resp);
                            if let Some(update) = commands {
                                writer
                                    .send_update(&load_req.session_id, SessionUpdate::AvailableCommandsUpdate(update));
                            }
                        }));
                    }
                }
                Err(e) => writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string()))),
            }
        } else if script.steering && req.method.as_ref() == "_session/steering" {
            // Handle OpenCode's custom _session/steering extension by queuing into the active turn.
            let session = params
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let text: String = params.get("prompt").and_then(Value::as_array).map_or_default(|blocks| {
                blocks
                    .iter()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            if script.steer_exits {
                #[expect(clippy::disallowed_methods, reason = "test stub simulates immediate harness exit")]
                std::process::exit(1);
            }
            let prompt = active_cancels.lock().unwrap().get(&session).cloned();
            let refused = script.steer_refused || script.steer_refused_for.as_ref().is_some_and(|t| text.contains(t));
            let active_cancels = Arc::clone(&active_cancels);
            let steers = Arc::clone(&steers);
            let writer = Arc::clone(&writer);
            let answer = move || {
                let active = active_cancels.lock().unwrap();
                if !refused
                    && let (Some(before), Some(now)) = (prompt.as_ref(), active.get(&session))
                    && Arc::ptr_eq(before, now)
                {
                    writer.send_result(id, json!({ "outcome": "injected" }));
                    steers.lock().unwrap().entry(session).or_default().push_back(text);
                } else {
                    writer.send_result(id, json!({ "outcome": "promptRequired", "reason": "noRunningTurn" }));
                }
            };
            let delay = script.steer_delay_ms;
            if delay == 0 {
                answer();
            } else {
                workers.push(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(delay));
                    answer();
                }));
            }
        } else if req.method.as_ref() == AGENT_METHOD_NAMES.session_prompt {
            prompted.store(true, Ordering::Relaxed);
            let prompt_req = match serde_json::from_value::<PromptRequest>(params) {
                Ok(p) => p,
                Err(e) => {
                    writer.send_error(id, AcpError::invalid_params().data(json!(e.to_string())));
                    continue;
                }
            };
            if closed_sessions.contains(prompt_req.session_id.0.as_ref()) {
                writer.send_error(id, AcpError::invalid_params().data(json!("session not found")));
                continue;
            }
            let text = prompt_text(&prompt_req);
            let turn_script = picker.lock().unwrap().pick(&text);
            let cancel = Arc::new(CancelFlag::new());
            let sid_key = prompt_req.session_id.0.as_ref().to_string();
            if let Some(previous) = awaiting_prompt.remove(&sid_key) {
                if script.steer_exits {
                    return Ok(());
                }
                writer.send_result(previous, PromptResponse::new(StopReason::EndTurn));
            }
            if turn_script.wait_for_prompt {
                awaiting_prompt.insert(sid_key, id);
                for step in &turn_script.steps {
                    emit_step(&writer, &prompt_req.session_id, step, None, None);
                }
                continue;
            }
            let model = session_models.lock().unwrap().get(&sid_key).cloned();
            let effort = session_efforts.lock().unwrap().get(&sid_key).cloned();
            let session_cwd = session_cwds.lock().unwrap().get(&sid_key).cloned().unwrap_or_default();
            let prompt_full = text.clone();
            let session_mcps_ref = Arc::clone(&session_mcps);
            let cwd_mcps_ref = Arc::clone(&cwd_mcps);
            active_cancels.lock().unwrap().insert(sid_key.clone(), cancel.clone());

            let writer = writer.clone();
            let active_cancels = active_cancels.clone();
            let session_id = prompt_req.session_id;
            let steers = Arc::clone(&steers);
            let (modes, session_modes, always, replies, next_request) = (
                Arc::clone(&modes),
                Arc::clone(&session_modes),
                Arc::clone(&always),
                Arc::clone(&replies),
                Arc::clone(&next_request),
            );
            let script_models = script.models.clone();
            workers.push(thread::spawn(move || {
                let asking = Asking {
                    modes: &modes,
                    session_modes: &session_modes,
                    always: &always,
                    replies: &replies,
                    next_request: &next_request,
                };
                let unheard = CancelFlag::new();
                let heard = if turn_script.ignore_cancel { &unheard } else { &*cancel };
                let mut was_cancelled = false;
                let levels = effort_levels(script_models.as_deref(), model.as_deref());
                let at_effort = match &effort {
                    Some(effort) if levels.contains(effort) => effort.clone(),
                    _ if levels.is_empty() => "none".to_string(),
                    _ => DEFAULT_EFFORT.to_string(),
                };
                let steps: Vec<Step> = turn_script
                    .steps
                    .iter()
                    .map(|step| match step {
                        Step::Text { text } => Step::Text {
                            text: text
                                .replace("{effort}", &at_effort)
                                .replace("{cwd}", &session_cwd)
                                .replace("{prompt}", &prompt_full),
                        },
                        other => other.clone(),
                    })
                    .collect();
                let mut subagent_titles: HashMap<String, String> = HashMap::new();
                let change_mode = |mode: &String| {
                    let sid = session_id.0.as_ref().to_string();
                    session_modes.lock().unwrap().insert(sid, mode.clone());
                    let opts = build_config_options(
                        script_models.as_deref(),
                        model.as_deref(),
                        &modes,
                        Some(mode),
                        effort.as_deref(),
                    )
                    .unwrap_or_default();
                    writer.send_update(
                        &session_id,
                        SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(opts)),
                    );
                };
                for step in &steps {
                    if heard.is_cancelled() {
                        was_cancelled = true;
                        break;
                    }
                    match step {
                        Step::Elicit(step) => steps::elicit(&writer, &session_id, &asking, step),
                        Step::Ask(step) => {
                            let asked = ask(&writer, &session_id, &asking, Some(heard), step);
                            if asked == Asked::Ended {
                                was_cancelled = true;
                                break;
                            }
                        }
                        Step::McpCall {
                            id,
                            server,
                            tool,
                            arguments,
                            send_meta_session,
                            shared_by_cwd,
                            reply,
                            pid_from_file,
                        } => {
                            let mut effective_args = arguments.clone();
                            if let Some(path) = pid_from_file
                                && let Ok(raw) = std::fs::read_to_string(path)
                                && let Ok(pid) = raw.trim().parse::<u64>()
                                && let Some(obj) = effective_args.as_object_mut()
                            {
                                obj.insert("pid".to_string(), json!(pid));
                            }
                            let servers = if *shared_by_cwd {
                                cwd_mcps_ref
                                    .lock()
                                    .unwrap()
                                    .get(&session_cwd)
                                    .cloned()
                                    .unwrap_or_default()
                            } else {
                                session_mcps_ref
                                    .lock()
                                    .unwrap()
                                    .get(&sid_key)
                                    .cloned()
                                    .unwrap_or_default()
                            };
                            let asked = run_mcp_call(
                                &writer,
                                &session_id,
                                &session_cwd,
                                &asking,
                                heard,
                                &servers,
                                McpCallSpec {
                                    id,
                                    server,
                                    tool,
                                    arguments: &effective_args,
                                    send_meta_session: *send_meta_session,
                                    reply: reply.as_deref(),
                                },
                            );
                            if asked == Asked::Ended {
                                was_cancelled = true;
                                break;
                            }
                        }
                        Step::SubagentStart { .. }
                        | Step::SubagentText { .. }
                        | Step::SubagentAct { .. }
                        | Step::SubagentAsk { .. }
                        | Step::SubagentEnd { .. }
                        | Step::SubagentStall { .. } => {
                            run_subagent_step(
                                &writer,
                                &session_id,
                                &asking,
                                &active_cancels,
                                &mut subagent_titles,
                                step,
                            );
                        }
                        Step::AwaitSteer { text } => match await_steer(&steers, &sid_key, heard) {
                            Some(steer) => {
                                let step = Step::Text {
                                    text: text.replace("{steer}", &steer),
                                };
                                let _ = emit_step(&writer, &session_id, &step, Some(heard), model.as_deref());
                            }
                            None => {
                                was_cancelled = true;
                                break;
                            }
                        },
                        Step::AgyCall(step) => {
                            let mode_after = step.mode_after.as_ref().map(|mode| {
                                session_modes.lock().unwrap().insert(sid_key.clone(), mode.clone());
                                let options = build_config_options(
                                    script_models.as_deref(),
                                    model.as_deref(),
                                    &modes,
                                    Some(mode),
                                    effort.as_deref(),
                                )
                                .unwrap_or_default();
                                json!({
                                    "jsonrpc": "2.0", "method": CLIENT_METHOD_NAMES.session_update,
                                    "params": {
                                        "sessionId": sid_key,
                                        "update": SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options))
                                    }
                                })
                            });
                            let servers = session_mcps_ref
                                .lock()
                                .unwrap()
                                .get(&sid_key)
                                .cloned()
                                .unwrap_or_default();
                            let asked = run_agy_call(
                                &writer,
                                &session_id,
                                &session_cwd,
                                &asking,
                                heard,
                                &servers,
                                AgyCallSpec { step, mode_after },
                            );
                            if asked == Asked::Ended {
                                was_cancelled = true;
                                break;
                            }
                        }
                        Step::ModeChange { mode } => change_mode(mode),
                        _ => {
                            if emit_step(&writer, &session_id, step, Some(heard), model.as_deref()) {
                                was_cancelled = true;
                                break;
                            }
                        }
                    }
                }
                if turn_script.crash {
                    if let Some(text) = &turn_script.stderr {
                        let _ = std::io::Write::write_all(&mut std::io::stderr(), text.as_bytes());
                    }
                    #[expect(clippy::disallowed_methods, reason = "test stub simulates immediate harness exit")]
                    std::process::exit(1);
                }
                if !was_cancelled && turn_script.stall {
                    heard.wait_cancelled();
                    was_cancelled = true;
                }
                if was_cancelled && turn_script.exit_on_cancel {
                    #[expect(clippy::disallowed_methods, reason = "test stub simulates immediate harness exit")]
                    std::process::exit(0);
                }
                active_cancels.lock().unwrap().remove(&sid_key);
                steers.lock().unwrap().remove(&sid_key);

                if was_cancelled && let Some(step) = &turn_script.ask_on_cancel {
                    let _ = ask(&writer, &session_id, &asking, None, step);
                }
                if was_cancelled && turn_script.cancel_with_error {
                    writer.send_error(id, AcpError::request_cancelled());
                } else if was_cancelled && turn_script.error.is_none() {
                    writer.send_result(id, PromptResponse::new(StopReason::Cancelled));
                } else if let Some(err) = &turn_script.error {
                    let mut error = AcpError::new(err.code, err.message.clone());
                    if let Some(data) = &err.data {
                        error = error.data(data.clone());
                    }
                    writer.send_error(id, error);
                } else {
                    writer.send_result(id, PromptResponse::new(parse_stop_reason(&turn_script.stop_reason)));
                }

                // Run post-turn steps to simulate background subagent work continuing after PromptResponse.
                for step in &turn_script.after {
                    match step {
                        Step::Elicit(step) => steps::elicit(&writer, &session_id, &asking, step),
                        Step::Ask(step) => {
                            let _ = ask(&writer, &session_id, &asking, None, step);
                        }
                        Step::McpCall {
                            id,
                            server,
                            tool,
                            arguments,
                            send_meta_session,
                            shared_by_cwd,
                            reply,
                            pid_from_file,
                        } => {
                            let mut effective_args = arguments.clone();
                            if let Some(path) = pid_from_file
                                && let Ok(raw) = std::fs::read_to_string(path)
                                && let Ok(pid) = raw.trim().parse::<u64>()
                                && let Some(obj) = effective_args.as_object_mut()
                            {
                                obj.insert("pid".to_string(), json!(pid));
                            }
                            let servers = if *shared_by_cwd {
                                cwd_mcps_ref
                                    .lock()
                                    .unwrap()
                                    .get(&session_cwd)
                                    .cloned()
                                    .unwrap_or_default()
                            } else {
                                session_mcps_ref
                                    .lock()
                                    .unwrap()
                                    .get(&sid_key)
                                    .cloned()
                                    .unwrap_or_default()
                            };
                            let after_cancel = CancelFlag::new();
                            let _ = run_mcp_call(
                                &writer,
                                &session_id,
                                &session_cwd,
                                &asking,
                                &after_cancel,
                                &servers,
                                McpCallSpec {
                                    id,
                                    server,
                                    tool,
                                    arguments: &effective_args,
                                    send_meta_session: *send_meta_session,
                                    reply: reply.as_deref(),
                                },
                            );
                        }
                        Step::SubagentStart { .. }
                        | Step::SubagentText { .. }
                        | Step::SubagentAct { .. }
                        | Step::SubagentAsk { .. }
                        | Step::SubagentEnd { .. }
                        | Step::SubagentStall { .. } => {
                            run_subagent_step(
                                &writer,
                                &session_id,
                                &asking,
                                &active_cancels,
                                &mut subagent_titles,
                                step,
                            );
                        }
                        Step::ModeChange { mode } => change_mode(mode),
                        _ => {
                            let _ = emit_step(&writer, &session_id, step, None, model.as_deref());
                        }
                    }
                }
            }));
        } else {
            writer.send_error(id, AcpError::method_not_found());
        }
    }

    for worker in workers {
        let _ = worker.join();
    }
    if script.linger_after_close {
        let _held = crowbar_lever::sys::SignalPipe::install().map_err(|e| format!("could not hold SIGTERM: {e}"))?;
        loop {
            std::thread::park();
        }
    }
    Ok(())
}

fn configured_instruction_files() -> Option<Vec<String>> {
    let config: Value = serde_json::from_str(&std::env::var("OPENCODE_CONFIG_CONTENT").ok()?).ok()?;
    serde_json::from_value(config["instructions"].clone()).ok()
}

fn read_instructions(paths: &[String]) -> Option<String> {
    let read: Vec<_> = paths
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect();
    (!read.is_empty()).then(|| read.join("\n"))
}

/// Answers `session export --standalone <id>` as OpenCode does, from
/// `$STUB_EXPORT_DIR/export-<id>.json`, logging each to `exports.log` there
/// and writing to `$STUB_TOUCH` first, as OpenCode writes to its store as it
/// starts.
fn export_session(args: &[String]) -> ExitCode {
    let Ok(dir) = std::env::var("STUB_EXPORT_DIR") else {
        return ExitCode::from(1);
    };
    let dir = PathBuf::from(dir);
    if let Ok(touch) = std::env::var("STUB_TOUCH")
        && let Ok(mut file) = OpenOptions::new().create(true).append(true).open(touch)
    {
        let _ = writeln!(file, "export");
    }
    let id = args.last().cloned().unwrap_or_default();
    if let Ok(mut log) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("exports.log"))
    {
        let _ = writeln!(log, "{id}");
    }
    match std::fs::read_to_string(dir.join(format!("export-{id}.json"))) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::from(1),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        let ver = std::env::var("STUB_VERSION").unwrap_or_else(|_| "2.4.1".to_string());
        println!("stub-harness v{ver}");
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("session") && args.get(1).map(String::as_str) == Some("export") {
        return export_session(&args);
    }
    let Some(options) = parse_options(&args) else {
        eprintln!("usage: crowbar-stub-harness --script <path> [--log <path>]");
        return ExitCode::from(2);
    };
    if let Err(err) = run(options) {
        eprintln!("crowbar-stub-harness: {err}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

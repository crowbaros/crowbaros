//! Scripted Claude Code `stream-json` stub binary for Lever CI integration tests.

#![expect(clippy::unwrap_used, reason = "test-only stub harness binary")]

#[path = "crowbar-stub-claude/transcript.rs"]
mod transcript;

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Deserialize)]
struct StubModel {
    value: String,
    #[serde(default, rename = "resolvedModel")]
    resolved_model: Option<String>,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
    #[serde(default, rename = "supportsEffort")]
    supports_effort: bool,
    #[serde(default, rename = "supportedEffortLevels")]
    supported_effort_levels: Vec<String>,
    #[serde(default, rename = "supportsFastMode")]
    supports_fast_mode: bool,
    #[serde(default)]
    unlisted: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct StubCommand {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default, rename = "argumentHint")]
    argument_hint: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Rule {
    #[serde(default)]
    contains: String,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "step")]
enum Step {
    #[serde(rename = "text")]
    Text {
        text: String,
        #[serde(default = "yes")]
        stream: bool,
    },
    #[serde(rename = "tool_call")]
    ToolCall {
        id: String,
        tool: String,
        #[serde(default)]
        input: Value,
        #[serde(default = "yes")]
        ask: bool,
        #[serde(default)]
        ask_modes: Vec<String>,
        #[serde(default)]
        suggestions: Vec<Value>,
        #[serde(default)]
        blocked_path: Option<String>,
        #[serde(default = "default_ok")]
        output: String,
        #[serde(default)]
        content: Option<Value>,
        tool_use_result: Option<Value>,
        #[serde(default)]
        is_error: bool,
    },
    #[serde(rename = "ask_user_question")]
    AskUserQuestion {
        id: String,
        questions: Vec<Value>,
        #[serde(default = "default_answered_prefix")]
        reply_prefix: String,
    },
    #[serde(rename = "exit_plan_mode")]
    ExitPlanMode {
        id: String,
        #[serde(default)]
        plan: String,
    },
    #[serde(rename = "permission_mode")]
    PermissionMode { mode: String },
    #[serde(rename = "from_background")]
    FromBackground { task_id: String, steps: Vec<Step> },
    #[serde(rename = "subagent")]
    Subagent {
        task_id: String,
        tool_use_id: String,
        description: String,
        prompt: String,
        steps: Vec<Step>,
    },
    #[serde(rename = "call_mcp")]
    CallMcp {
        id: String,
        server: String,
        tool: String,
        origin: Option<Value>,
        wakeup_source: Option<String>,
        #[serde(default)]
        arguments: Value,
        #[serde(default)]
        ask: bool,
        #[serde(default)]
        ask_as: Option<String>,
        #[serde(default)]
        ignore_denial: bool,
    },
    #[serde(rename = "await_steer")]
    AwaitSteer {
        #[serde(default = "yes")]
        acknowledge: bool,
        #[serde(default = "default_steer_timeout")]
        timeout_ms: u64,
        #[serde(default = "default_steer_prefix")]
        reply_prefix: String,
    },
    #[serde(rename = "sleep_ms")]
    SleepMs { ms: u64 },
    #[serde(rename = "shell")]
    Shell { run: String },
    #[serde(rename = "commands")]
    Commands { run: Vec<LongCommand> },
    /// Leaves a background command running that reports back `after_ms` after
    /// the turn ends and starts a turn of `steps` with no prompt.
    #[serde(rename = "background")]
    Background {
        task_id: String,
        #[serde(default)]
        agent: bool,
        #[serde(default)]
        tool_use_id: Option<String>,
        after_ms: u64,
        steps: Vec<Step>,
        /// A message sent while the command still runs, after the turn ends.
        #[serde(default)]
        meanwhile: Option<Value>,
        /// A file the command waits for as well.
        #[serde(default)]
        until: Option<PathBuf>,
        /// How long after the report the turn starts.
        #[serde(default = "default_begins_ms")]
        begins_ms: u64,
        #[serde(default)]
        before_submit: Option<PathBuf>,
        #[serde(default)]
        before_init: Option<PathBuf>,
        #[serde(default)]
        register_after_interrupt: bool,
        #[serde(default)]
        notification_only: bool,
        #[serde(default)]
        honors_stop: bool,
    },
    #[serde(rename = "command")]
    Command {
        id: String,
        #[serde(default)]
        until: Option<PathBuf>,
        #[serde(default)]
        registers_ms: u64,
        #[serde(default = "yes")]
        movable: bool,
        #[serde(default)]
        output: String,
        #[serde(default)]
        fails: bool,
        #[serde(default)]
        notification_only: bool,
        #[serde(default)]
        begins_ms: u64,
        #[serde(default)]
        steps: Vec<Step>,
    },
    #[serde(rename = "emit")]
    Emit { message: Value },
    #[serde(rename = "session_event")]
    SessionEvent { message: Value },
    #[serde(rename = "end_with")]
    EndWith { result: Value },
    #[serde(rename = "exit_mid_turn")]
    ExitMidTurn {
        #[serde(default = "default_exit_code")]
        code: i32,
    },
    #[serde(rename = "report_switches")]
    ReportSwitches,
    #[serde(rename = "answer_switches")]
    AnswerSwitches {
        changes: VecDeque<Answer>,
        reads: VecDeque<Answer>,
    },
    #[serde(rename = "report_state")]
    ReportState {
        #[serde(default)]
        prefix: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
struct LongCommand {
    id: String,
    ms: u64,
    #[serde(default = "default_command_limit")]
    limit_ms: u64,
}

fn default_command_limit() -> u64 {
    120_000
}

fn yes() -> bool {
    true
}
fn default_ok() -> String {
    "ok".to_string()
}
fn default_answered_prefix() -> String {
    "Answers: ".to_string()
}
fn default_steer_timeout() -> u64 {
    5000
}
fn default_steer_prefix() -> String {
    "Steered: ".to_string()
}
fn default_begins_ms() -> u64 {
    10
}
fn default_exit_code() -> i32 {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Answer {
    Yes,
    No,
    LateYes,
    LateNo,
    Never,
    Bare,
}

impl Answer {
    fn takes(self) -> bool {
        matches!(self, Self::Yes | Self::LateYes | Self::Bare)
    }

    fn give(self, out: &Arc<Mutex<io::BufWriter<io::Stdout>>>, req_id: &str, response: &Value) {
        let mut answer = json!({"subtype":"success","request_id":req_id,"response":response});
        if self == Self::Bare {
            answer["response"] = json!({});
        }
        if !self.takes() {
            answer = json!({"subtype":"error","request_id":req_id,"error":"settings are managed"});
        }
        let answer = json!({"type":"control_response","response":answer});
        match self {
            Self::Yes | Self::No | Self::Bare => emit(out, &answer),
            Self::Never => {}
            Self::LateYes | Self::LateNo => {
                let out = Arc::clone(out);
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(80));
                    emit(&out, &answer);
                });
            }
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct Script {
    #[serde(default)]
    switch_answers: VecDeque<Answer>,
    #[serde(default)]
    settings_answers: VecDeque<Answer>,
    #[serde(default)]
    fast_unusable: Option<String>,
    #[serde(default)]
    fast_refused: Option<String>,
    #[serde(default)]
    no_workflows: bool,
    #[serde(default)]
    switch_error: Option<String>,
    #[serde(default)]
    late_switch_off_error: Option<String>,
    #[serde(default)]
    late_switch_off_after_models: usize,
    #[serde(default)]
    refuses_switch_off_at_once: bool,
    #[serde(default)]
    context_usage: Option<Value>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    ignore_interrupt: bool,
    #[serde(default)]
    keep_queued_on_interrupt: bool,
    #[serde(default)]
    background_always_on: bool,
    /// A permission mode whose change is answered after a while.
    #[serde(default)]
    slow_mode: Option<String>,
    /// A permission mode whose change is refused.
    #[serde(default)]
    refused_mode: Option<String>,
    #[serde(default)]
    hold_submit_on_turn: Option<usize>,
    #[serde(default)]
    prompt_ids: Vec<String>,
    #[serde(default)]
    limited_init: HashMap<String, Value>,
    #[serde(default)]
    limited_check_turns: u64,
    #[serde(default)]
    limited_check_message: Option<Value>,
    #[serde(default)]
    limited_controls: HashMap<String, Value>,
    #[serde(default)]
    init_error: Option<String>,
    #[serde(default)]
    startup_result: Option<Value>,
    #[serde(default)]
    startup_stderr: Option<String>,
    #[serde(default)]
    refuse_stop: bool,
    #[serde(default)]
    init_exit_after_error: bool,
    #[serde(default)]
    lists_tools: bool,
    #[serde(default)]
    account: Option<Value>,
    #[serde(default)]
    models: Vec<StubModel>,
    #[serde(default)]
    commands: Vec<StubCommand>,
    #[serde(default)]
    rules: Vec<Rule>,
    #[serde(default)]
    default_steps: Vec<Step>,
    /// What a run that Lever starts to write a thread's title answers.
    #[serde(default)]
    title: Option<String>,
    /// How long such a run takes to answer when the person asked for the
    /// title, which its prompt says by naming the title the thread has.
    #[serde(default)]
    regenerate_delay_ms: u64,
    /// Keep running after standard input closes, through `SIGTERM`.
    #[serde(default)]
    linger_after_close: bool,
}

struct Cli {
    print_version: bool,
    session_id: Option<String>,
    resume: Option<String>,
    no_session_persistence: bool,
    strict_mcp_config: bool,
    permission_mode: String,
    mcp_config_raw: Option<String>,
    script_path: Option<PathBuf>,
    log_path: Option<PathBuf>,
}

fn parse_cli(args: &[String]) -> Cli {
    let mut cli = Cli {
        print_version: false,
        session_id: None,
        resume: None,
        no_session_persistence: false,
        strict_mcp_config: false,
        permission_mode: "default".to_string(),
        mcp_config_raw: None,
        script_path: std::env::var_os("STUB_CLAUDE_SCRIPT").map(PathBuf::from),
        log_path: std::env::var_os("STUB_CLAUDE_LOG").map(PathBuf::from),
    };
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if a == "--version" || a == "-v" {
            cli.print_version = true;
        } else if a == "--no-session-persistence" {
            cli.no_session_persistence = true;
        } else if a == "--strict-mcp-config" {
            cli.strict_mcp_config = true;
        } else if let Some(val) = a.strip_prefix("--session-id=") {
            cli.session_id = Some(val.to_string());
        } else if a == "--session-id" && i + 1 < args.len() {
            i += 1;
            cli.session_id = Some(args[i].clone());
        } else if let Some(val) = a.strip_prefix("--resume=") {
            cli.resume = Some(val.to_string());
        } else if a == "--resume" && i + 1 < args.len() {
            i += 1;
            cli.resume = Some(args[i].clone());
        } else if let Some(val) = a.strip_prefix("--permission-mode=") {
            cli.permission_mode = val.to_string();
        } else if a == "--permission-mode" && i + 1 < args.len() {
            i += 1;
            cli.permission_mode.clone_from(&args[i]);
        } else if let Some(val) = a.strip_prefix("--mcp-config=") {
            cli.mcp_config_raw = Some(val.to_string());
        } else if a == "--mcp-config" && i + 1 < args.len() {
            i += 1;
            cli.mcp_config_raw = Some(args[i].clone());
        } else if a == "--script" && i + 1 < args.len() {
            i += 1;
            cli.script_path = Some(PathBuf::from(&args[i]));
        } else if a == "--log" && i + 1 < args.len() {
            i += 1;
            cli.log_path = Some(PathBuf::from(&args[i]));
        }
        i += 1;
    }
    cli
}

fn load_script(path: Option<&Path>) -> Script {
    let Some(p) = path else {
        return Script::default();
    };
    std::fs::read_to_string(p)
        .ok()
        .and_then(|raw| serde_json::from_str::<Script>(&raw).ok())
        .unwrap_or_default()
}

fn config_dir_path() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))
}

fn resolve_account(script: &Script) -> Value {
    if let Some(dir) = config_dir_path() {
        let acct_file = dir.join("account.json");
        if let Ok(raw) = std::fs::read_to_string(&acct_file)
            && let Ok(val) = serde_json::from_str::<Value>(&raw)
        {
            return val;
        }
        let claude_json = dir.join(".claude.json");
        if let Ok(raw) = std::fs::read_to_string(&claude_json)
            && let Ok(val) = serde_json::from_str::<Value>(&raw)
            && let Some(email) = val
                .get("oauthAccount")
                .and_then(|o| o.get("emailAddress"))
                .and_then(Value::as_str)
        {
            return json!({
                "tokenSource": "oauth",
                "email": email,
                "apiProvider": "firstParty"
            });
        }
    }
    if let Some(ref acct) = script.account {
        return acct.clone();
    }
    if std::env::var("ANTHROPIC_API_KEY").is_ok_and(|v| !v.trim().is_empty()) {
        return json!({
            "tokenSource": "none",
            "apiKeySource": "ANTHROPIC_API_KEY",
            "apiProvider": "firstParty"
        });
    }
    json!({
        "tokenSource": "none",
        "apiProvider": "firstParty"
    })
}

fn appended_prompt(dir: &Path, session: &str, request: &Value, args: &[String]) -> Option<String> {
    let given = request["appendSystemPrompt"].as_str().map(str::to_owned).or_else(|| {
        let option = |name: &str| {
            args.iter().enumerate().rev().find_map(|(index, arg)| {
                if arg == name {
                    args.get(index + 1).map(String::as_str)
                } else {
                    arg.split_once('=')
                        .filter(|(key, _)| *key == name)
                        .map(|(_, value)| value)
                }
            })
        };
        let file = option("--append-system-prompt-file").map(|path| std::fs::read_to_string(path).unwrap());
        file.into_iter()
            .chain(option("--append-system-prompt").map(String::from))
            .reduce(|file, text| format!("{file}\n\n{text}"))
    });
    if request["systemPromptSnapshot"] == false {
        return given;
    }
    let record = dir.join(format!("prompt-{session}.json"));
    if let Ok(recorded) = std::fs::read(&record) {
        return serde_json::from_slice(&recorded).unwrap();
    }
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(record, json!(given).to_string()).unwrap();
    given
}

fn append_log(path: Option<&Path>, entry: &Value) {
    let Some(p) = path else {
        return;
    };
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
        let _ = f.write_all(format!("{entry}\n").as_bytes());
    }
}

fn read_mcp_config(raw: Option<&str>) -> (Option<String>, Option<u32>, Value) {
    let Some(r) = raw else {
        return (None, None, json!({}));
    };
    if r.trim_start().starts_with('{') {
        let parsed = serde_json::from_str(r).unwrap_or_else(|_| json!({}));
        return (None, None, parsed);
    }
    let path = Path::new(r);
    let mode = std::fs::symlink_metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777);
    let parsed = std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    (Some(r.to_string()), mode, parsed)
}

#[derive(Debug, Clone)]
struct SteerMsg {
    uuid: String,
    text: String,
}

struct BackgroundWork {
    task_id: String,
    agent: bool,
    tool_use_id: Option<String>,
    after_ms: u64,
    steps: Vec<Step>,
    meanwhile: Option<Value>,
    until: Option<PathBuf>,
    begins_ms: u64,
    before_submit: Option<PathBuf>,
    before_init: Option<PathBuf>,
    notification_only: bool,
    honors_stop: bool,
}

struct Foreground {
    call: String,
    moved: bool,
}

struct SharedState {
    foreground: Option<Foreground>,
    moved: Vec<String>,
    turn_running: bool,
    interrupted: bool,
    result: Option<Value>,
    stopped_tasks: HashSet<String>,
    permission_mode: String,
    model: String,
    effort: String,
    ultracode: bool,
    fast: bool,
    session_allow_tools: HashSet<String>,
    control_replies: HashMap<String, Value>,
    steers: VecDeque<SteerMsg>,
    background: VecDeque<BackgroundWork>,
    reporting_background: bool,
    hooks: Value,
    last_task: Option<String>,
    goal_receipts: HashMap<String, Value>,
    mcp_servers: Value,
    session_id: String,
    prompts: usize,
    models_before_refusal: usize,
    scripted: bool,
    transcript: Option<transcript::Transcript>,
    log_path: Option<PathBuf>,
    script: Script,
}

impl StubModel {
    fn is_named(&self, model: &str) -> bool {
        self.value == model || self.resolved_model.as_deref() == Some(model)
    }
}

impl SharedState {
    fn background_tasks(&self) -> Value {
        let tasks: Vec<_> = self
            .background
            .iter()
            .map(|work| (&work.task_id, work.agent))
            .chain(self.moved.iter().map(|id| (id, false)))
            .map(|(task_id, agent)| json!({"task_id":task_id,"task_type":if agent {"local_agent"} else {"local_bash"}}))
            .collect();
        json!({"type":"system","subtype":"background_tasks_changed","tasks":tasks})
    }

    fn save(&mut self, agent: Option<&str>, frame: &Value) {
        if let Some(transcript) = self.transcript.as_mut() {
            transcript.append(agent, frame, &self.model);
        }
    }

    fn full_id<'a>(&'a self, model: &'a str) -> &'a str {
        let listed = self.script.models.iter().find(|listed| listed.value == model);
        listed
            .and_then(|listed| listed.resolved_model.as_deref())
            .unwrap_or(model)
    }

    fn with_fast_state(&self, mut frame: Value) -> Value {
        let has_it = self
            .script
            .models
            .iter()
            .any(|model| model.is_named(&self.model) && model.supports_fast_mode);
        let refused = self.script.fast_refused.clone();
        let on = self.fast && has_it && refused.is_none();
        frame["fast_mode_state"] = json!(if on { "on" } else { "off" });
        if let Some(reason) = refused
            .filter(|_| self.fast)
            .or_else(|| (!self.fast).then(|| "sdk_opt_in_required".to_owned()))
        {
            frame["fast_mode_disabled_reason"] = json!(reason);
        }
        frame
    }

    fn has_ultracode(&self) -> bool {
        !self.script.no_workflows
            && self.script.models.iter().any(|model| {
                model.is_named(&self.model) && model.supported_effort_levels.iter().any(|level| level == "xhigh")
            })
    }

    fn set_flags(&mut self, settings: &Value) {
        if let Some(effort) = settings["effortLevel"].as_str() {
            effort.clone_into(&mut self.effort);
            self.ultracode = false;
        }
        if let Some(on) = settings["ultracode"].as_bool() {
            self.ultracode = on && self.has_ultracode();
        }
        if let Some(on) = settings["fastMode"].as_bool() {
            self.fast = on;
        }
    }

    fn switch_refusal(&self, settings: &Value) -> Option<&String> {
        let asked = ["ultracode", "fastMode"].map(|id| settings[id].as_bool());
        let mut asked = asked.into_iter().flatten().peekable();
        asked.peek()?;
        let off = asked
            .all(|on| !on)
            .then_some(self.script.late_switch_off_error.as_ref());
        self.script.switch_error.as_ref().or(off.flatten())
    }

    fn typed(&mut self, prompt: &str) {
        if self.script.late_switch_off_error.is_some() || self.scripted {
            return;
        }
        let (command, argument) = prompt.split_once(char::is_whitespace).unwrap_or((prompt, ""));
        match (command, argument.trim().to_lowercase().as_str()) {
            ("/effort", "ultracode" | "ultracode on") => self.ultracode = self.has_ultracode(),
            ("/effort", "ultracode off") => self.ultracode = false,
            ("/fast", "" | "off") => self.fast = false,
            _ => {}
        }
    }

    fn prompt_id(&self) -> String {
        self.script
            .prompt_ids
            .get(self.prompts.saturating_sub(1))
            .cloned()
            .unwrap_or_else(|| self.prompts.to_string())
    }
}

fn emit(out: &Arc<Mutex<io::BufWriter<io::Stdout>>>, val: &Value) {
    let mut guard = out.lock().unwrap();
    let _ = writeln!(guard, "{val}");
    let _ = guard.flush();
}

fn emit_stream_text(out: &Arc<Mutex<io::BufWriter<io::Stdout>>>, text: &str, parent_tool_use_id: Option<&str>) {
    let mut delta_msg = json!({
        "type": "stream_event",
        "event": {
            "type": "content_block_delta",
            "index": 0,
            "delta": { "type": "text_delta", "text": text }
        }
    });
    if let Some(pid) = parent_tool_use_id {
        delta_msg["parent_tool_use_id"] = json!(pid);
    }
    let mut start_msg = json!({
        "type": "stream_event",
        "event": { "type": "message_start", "message": {} }
    });
    let mut block_start = json!({
        "type": "stream_event",
        "event": { "type": "content_block_start", "index": 0, "content_block": { "type": "text", "text": "" } }
    });
    let mut assistant = json!({
        "type": "assistant",
        "message": {
            "role": "assistant",
            "content": [{ "type": "text", "text": text }]
        }
    });
    if let Some(pid) = parent_tool_use_id {
        start_msg["parent_tool_use_id"] = json!(pid);
        block_start["parent_tool_use_id"] = json!(pid);
        assistant["parent_tool_use_id"] = json!(pid);
    }
    emit(out, &start_msg);
    emit(out, &block_start);
    emit(out, &delta_msg);
    emit(out, &assistant);
}

struct StubCtx<'a> {
    shared: &'a Arc<(Mutex<SharedState>, Condvar)>,
    out: &'a Arc<Mutex<io::BufWriter<io::Stdout>>>,
    next_req_id: &'a Arc<AtomicU64>,
}

fn send_can_use_tool(
    ctx: &StubCtx<'_>,
    tool_name: &str,
    tool_use_id: &str,
    input: &Value,
    suggestions: &[Value],
    blocked_path: Option<&str>,
) -> Option<Value> {
    let mut req = json!({
        "subtype": "can_use_tool",
        "tool_name": tool_name,
        "display_name": tool_name,
        "input": input,
        "permission_suggestions": suggestions,
        "tool_use_id": tool_use_id,
    });
    if let Some(bp) = blocked_path {
        req["blocked_path"] = json!(bp);
    }
    send_control(ctx, req)
}

fn send_control(ctx: &StubCtx<'_>, req: Value) -> Option<Value> {
    let req_id = format!("stub_req_{}", ctx.next_req_id.fetch_add(1, Ordering::Relaxed));
    emit(
        ctx.out,
        &json!({
            "type": "control_request",
            "request_id": req_id,
            "request": req,
        }),
    );

    let (lock, cv) = &**ctx.shared;
    let mut guard = lock.lock().unwrap();
    loop {
        if let Some(resp) = guard.control_replies.remove(&req_id) {
            return Some(resp);
        }
        if guard.interrupted {
            return None;
        }
        guard = cv.wait(guard).unwrap();
    }
}

fn apply_permission_updates(guard: &mut SharedState, resp: &Value, fallback_tool: &str) {
    if let Some(updates) = resp.get("updatedPermissions").and_then(Value::as_array) {
        append_log(
            guard.log_path.as_deref(),
            &json!({ "event": "updated_permissions", "updates": updates }),
        );
        for upd in updates {
            if let Some(rules) = upd.get("rules").and_then(Value::as_array) {
                for r in rules {
                    if let Some(name) = r.get("toolName").and_then(Value::as_str) {
                        guard.session_allow_tools.insert(name.to_string());
                    }
                }
            }
        }
    }
    let _ = fallback_tool;
}

fn callback(ctx: &StubCtx<'_>, event: &str, mut input: Value) -> Option<Value> {
    let guard = ctx.shared.0.lock().unwrap();
    let hook = if event == "PreToolUse" && matches!(input["tool_name"].as_str(), Some("CronCreate" | "ScheduleWakeup"))
    {
        guard.hooks[event]
            .as_array()?
            .iter()
            .find(|hook| hook["matcher"] == "^(CronCreate|ScheduleWakeup)$")?
    } else {
        &guard.hooks[event][0]
    };
    let callback = hook["hookCallbackIds"][0].as_str()?.to_string();
    input["hook_event_name"] = json!(event);
    input["session_id"] = json!(guard.session_id);
    input["prompt_id"] = json!(guard.prompt_id());
    input["permission_mode"] = json!(guard.permission_mode);
    drop(guard);
    send_control(
        ctx,
        json!({"subtype":"hook_callback","callback_id":callback,"tool_use_id":input["tool_use_id"],"input":input}),
    )
}

fn shortened_failure(text: String) -> String {
    const KEPT: usize = 5_000;
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= 2 * KEPT {
        return text;
    }
    let part = String::from_utf16_lossy;
    let (start, end) = (&units[..KEPT], &units[units.len() - KEPT..]);
    let cut = units.len() - 2 * KEPT;
    format!(
        "{}\n\n... [{cut} characters truncated] ...\n\n{}",
        part(start),
        part(end)
    )
}

fn run_mcp_tool_call(servers: &Value, server: &str, tool: &str, arguments: &Value, id: &str) -> Result<String, String> {
    let params = json!({"name": tool, "arguments": arguments, "_meta": {"claudecode/toolUseId": id}});
    let resp = ask_mcp_server(servers, server, "tools/call", &params)?;
    let text = resp
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|b| b.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("mcp ok")
        .to_string();
    if resp["result"]["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

fn list_mcp_tools(servers: &Value, log: Option<&Path>) {
    let listed = ask_mcp_server(servers, "crowbar", "tools/list", &json!({})).unwrap();
    let names: Vec<_> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| &tool["name"])
        .collect();
    let routes = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "delegate" && tool["inputSchema"]["properties"]["goal"].is_object());
    append_log(log, &json!({"event":"tools","names":names,"routes":routes}));
}

fn ask_mcp_server(servers: &Value, server: &str, method: &str, params: &Value) -> Result<Value, String> {
    let entry = servers
        .get("mcpServers")
        .and_then(|m| m.get(server))
        .ok_or_else(|| format!("MCP server {server} missing from --mcp-config"))?;
    let program = entry
        .get("command")
        .and_then(Value::as_str)
        .ok_or("MCP server missing command")?;
    let args: Vec<String> = entry
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let mut cmd = Command::new(program);
    cmd.args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(env_map) = entry.get("env").and_then(Value::as_object) {
        for (k, v) in env_map {
            if let Some(vs) = v.as_str() {
                cmd.env(k, vs);
            }
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not spawn MCP server: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("MCP stdin missing")?;
    let stdout = child.stdout.take().ok_or("MCP stdout missing")?;
    let mut reader = BufReader::new(stdout);

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "stub-claude", "version": "1.0" }
        }
    });
    writeln!(stdin, "{init}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    let _ = reader.read_line(&mut line);

    let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    writeln!(stdin, "{notif}").map_err(|e| e.to_string())?;

    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": method,
        "params": params,
    });
    writeln!(stdin, "{call}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    line.clear();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    drop(stdin);
    let _ = child.wait();

    serde_json::from_str(line.trim()).map_err(|e| e.to_string())
}

fn execute_steps(ctx: &StubCtx<'_>, steps: &[Step], parent_tool_use_id: Option<&str>, task_id_scope: Option<&str>) {
    let (shared, out) = (ctx.shared, ctx.out);
    let (lock, cv) = &**shared;
    let stream_text = |text: &str| {
        lock.lock().unwrap().save(
            task_id_scope,
            &json!({
                "type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":text}]}
            }),
        );
        emit_stream_text(out, text, parent_tool_use_id);
    };
    let message = |frame: &Value| {
        lock.lock().unwrap().save(task_id_scope, frame);
        emit(out, frame);
    };
    for step in steps {
        {
            let guard = lock.lock().unwrap();
            if guard.interrupted {
                return;
            }
            if let Some(tid) = task_id_scope
                && guard.stopped_tasks.contains(tid)
            {
                return;
            }
        }
        match step {
            Step::Text { text, stream } => {
                if *stream {
                    stream_text(text);
                } else {
                    let mut msg = json!({
                        "type": "assistant",
                        "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] }
                    });
                    if let Some(pid) = parent_tool_use_id {
                        msg["parent_tool_use_id"] = json!(pid);
                    }
                    message(&msg);
                }
            }
            Step::ToolCall {
                id,
                tool,
                input,
                ask,
                ask_modes,
                suggestions,
                blocked_path,
                output,
                content,
                tool_use_result,
                is_error,
            } => {
                let session = lock.lock().unwrap().session_id.clone();
                let tool_msg = json!({
                    "type": "assistant",
                    "session_id": session,
                    "parent_tool_use_id": parent_tool_use_id,
                    "message": {
                        "role": "assistant",
                        "content": [{ "type": "tool_use", "id": id, "name": tool, "input": input }]
                    }
                });
                message(&tool_msg);

                let needs_ask = {
                    let guard = lock.lock().unwrap();
                    *ask && !guard.session_allow_tools.contains(tool)
                        && guard.permission_mode != "bypassPermissions"
                        && (ask_modes.is_empty() || ask_modes.iter().any(|m| m == &guard.permission_mode))
                };

                let mut result = content.clone().unwrap_or_else(|| json!(output));
                let mut result_err = *is_error;
                if matches!(tool.as_str(), "CronCreate" | "ScheduleWakeup")
                    && let Some(response) = callback(
                        ctx,
                        "PreToolUse",
                        json!({
                            "tool_name":tool,"tool_input":input,"tool_use_id":id
                        }),
                    )
                    && response["hookSpecificOutput"]["permissionDecision"] == "deny"
                {
                    result_err = true;
                    result = response["hookSpecificOutput"]["permissionDecisionReason"].clone();
                    append_log(
                        lock.lock().unwrap().log_path.as_deref(),
                        &json!({"event":"refusal","id":id,"reason":result}),
                    );
                } else if needs_ask {
                    let Some(resp) = send_can_use_tool(ctx, tool, id, input, suggestions, blocked_path.as_deref())
                    else {
                        return;
                    };
                    if resp.get("behavior").and_then(Value::as_str) == Some("allow") {
                        let mut guard = lock.lock().unwrap();
                        apply_permission_updates(&mut guard, &resp, tool);
                    } else {
                        result_err = true;
                        result = json!(resp.get("message").and_then(Value::as_str).unwrap_or("Refused"));
                    }
                }

                let mut user_msg = json!({
                    "type": "user",
                    "session_id": session,
                    "parent_tool_use_id": parent_tool_use_id,
                    "message": {
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": id,
                            "content": result,
                            "is_error": result_err,
                        }]
                    }
                });
                if let Some(result) = tool_use_result {
                    user_msg["tool_use_result"] = result.clone();
                }
                message(&user_msg);
            }
            Step::AskUserQuestion {
                id,
                questions,
                reply_prefix,
            } => {
                let input = json!({ "questions": questions });
                let Some(resp) = send_can_use_tool(ctx, "AskUserQuestion", id, &input, &[], None) else {
                    return;
                };
                if resp.get("behavior").and_then(Value::as_str) == Some("allow") {
                    let answers = resp
                        .get("updatedInput")
                        .and_then(|u| u.get("answers"))
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    stream_text(&format!("{reply_prefix}{answers}"));
                } else {
                    stream_text("Question skipped.");
                }
            }
            Step::ExitPlanMode { id, plan } => {
                let input = if plan.is_empty() {
                    json!({})
                } else {
                    json!({ "plan": plan })
                };
                let Some(resp) = send_can_use_tool(ctx, "ExitPlanMode", id, &input, &[], None) else {
                    return;
                };
                if resp.get("behavior").and_then(Value::as_str) == Some("allow") {
                    {
                        let mut guard = lock.lock().unwrap();
                        guard.permission_mode = "default".to_string();
                    }
                    emit(
                        out,
                        &json!({
                            "type": "system",
                            "subtype": "status",
                            "status": Value::Null,
                            "permissionMode": "default",
                        }),
                    );
                    stream_text("Plan approved and executing.");
                } else {
                    stream_text("Plan refused; staying in plan mode.");
                }
            }
            Step::PermissionMode { mode } => {
                emit(out, &json!({"type":"system","subtype":"status","permissionMode":mode}));
            }
            Step::FromBackground { task_id, steps } => {
                let call = lock
                    .lock()
                    .unwrap()
                    .background
                    .iter()
                    .find(|work| work.agent && work.task_id == *task_id)
                    .and_then(|work| work.tool_use_id.clone())
                    .expect("running background agent");
                execute_steps(ctx, steps, Some(&call), Some(task_id));
            }
            Step::Subagent {
                task_id,
                tool_use_id,
                description,
                prompt,
                steps: sub_steps,
            } => {
                message(&json!({
                    "type": "assistant",
                    "message": {
                        "role": "assistant",
                        "content": [{
                            "type": "tool_use",
                            "id": tool_use_id,
                            "name": "Agent",
                            "input": { "description": description, "prompt": prompt }
                        }]
                    }
                }));
                lock.lock().unwrap().save(
                    Some(task_id),
                    &json!({
                        "type":"user","message":{"role":"user","content":prompt}
                    }),
                );
                emit(
                    out,
                    &json!({
                        "type": "system",
                        "subtype": "task_started",
                        "task_id": task_id,
                        "tool_use_id": tool_use_id,
                        "description": description,
                        "prompt": prompt,
                    }),
                );
                execute_steps(ctx, sub_steps, Some(tool_use_id), Some(task_id));
                let stopped = {
                    let guard = lock.lock().unwrap();
                    guard.stopped_tasks.contains(task_id) || guard.interrupted
                };
                let status = if stopped { "stopped" } else { "completed" };
                lock.lock().unwrap().save(
                    task_id_scope,
                    &json!({
                        "type":"user","toolUseResult":{"agentId":task_id,"status":status},
                        "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":tool_use_id,
                            "content":format!("Subagent {status}."),"is_error":stopped}]}
                    }),
                );
                emit(
                    out,
                    &json!({
                        "type": "system",
                        "subtype": "task_notification",
                        "task_id": task_id,
                        "tool_use_id": tool_use_id,
                        "status": status,
                        "summary": format!("Subagent {status}."),
                    }),
                );
            }
            Step::CallMcp {
                id,
                server,
                tool,
                origin,
                wakeup_source,
                arguments,
                ask,
                ask_as,
                ignore_denial,
            } => {
                let raw_name = format!("mcp__{server}__{tool}");
                let mut arguments = arguments.clone();
                if arguments["task"] == "receipt" {
                    arguments["task"] = json!(lock.lock().unwrap().last_task);
                }
                if let Some(from) = arguments["goal"]["receipt"].as_str() {
                    let saved = lock
                        .lock()
                        .unwrap()
                        .goal_receipts
                        .get(from)
                        .cloned()
                        .unwrap_or_default();
                    if tool == "delegate" {
                        arguments["goal"] = if arguments["goal"]["positional"] == true {
                            json!([saved["goal"], saved["revision"]])
                        } else {
                            json!({"goal":saved["goal"],"expected_revision":saved["revision"]})
                        };
                    } else if tool == "project_goal" {
                        arguments["goal"] = saved["goal"].clone();
                        arguments["expected_revision"] = saved["revision"].clone();
                    }
                }
                let mut tool_msg = json!({
                    "type": "assistant",
                    "session_id":lock.lock().unwrap().session_id,
                    "parent_tool_use_id":parent_tool_use_id,
                    "message": {
                        "role": "assistant",
                        "content": [{ "type": "tool_use", "id": id, "name": raw_name, "input": arguments }]
                    }
                });
                let mut input = json!({"tool_name":raw_name,"tool_input":arguments,"tool_use_id":id,
                    "mcp_server":{"name":server,"source":"dynamic"}});
                if let Some(origin) = origin {
                    tool_msg["origin"] = origin.clone();
                }
                if let Some(source) = wakeup_source {
                    tool_msg["wakeup_source"] = json!(source);
                }
                if let Some(agent) = task_id_scope {
                    tool_msg["agent_id"] = json!(agent);
                    input["agent_id"] = json!(agent);
                }
                message(&tool_msg);
                if matches!(
                    tool.as_str(),
                    "delegate_targets"
                        | "delegate"
                        | "project_goal"
                        | "cancel_task"
                        | "task_result"
                        | "launch_thread"
                        | "send_thread"
                        | "stop_thread"
                        | "update_project"
                        | "run_project_script"
                ) && let Some(response) = callback(ctx, "PreToolUse", input)
                    && let Some(reason) = response["hookSpecificOutput"]["permissionDecisionReason"].as_str()
                {
                    append_log(
                        lock.lock().unwrap().log_path.as_deref(),
                        &json!({"event":"refusal","id":id,"reason":reason}),
                    );
                }

                let allowed = if *ask {
                    let permission = ask_as.as_deref().unwrap_or(&raw_name);
                    let Some(resp) = send_can_use_tool(ctx, permission, id, &arguments, &[], None) else {
                        return;
                    };
                    resp.get("behavior").and_then(Value::as_str) == Some("allow")
                } else {
                    true
                };

                let (text, is_error) = if allowed || *ignore_denial {
                    let servers = lock.lock().unwrap().mcp_servers.clone();
                    match run_mcp_tool_call(&servers, server, tool, &arguments, id) {
                        Ok(t) => (t, false),
                        Err(e) => (shortened_failure(e), true),
                    }
                } else {
                    ("Refused MCP call.".to_string(), true)
                };
                {
                    let mut guard = lock.lock().unwrap();
                    if tool == "delegate"
                        && !is_error
                        && let Ok(receipt) = serde_json::from_str::<Value>(&text)
                    {
                        guard.last_task = receipt["tasks"][0]["task"].as_str().map(str::to_string);
                    }
                    if tool == "project_goal"
                        && !is_error
                        && let Ok(receipt) = serde_json::from_str::<Value>(&text)
                    {
                        let goal = &receipt["goal"];
                        if goal["goal"].is_string() && goal["revision"].is_u64() {
                            guard
                                .goal_receipts
                                .insert(id.clone(), json!({"goal":goal["goal"],"revision":goal["revision"]}));
                        }
                        let links = receipt["goals"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .flat_map(|goal| goal["routes"].as_array().into_iter().flatten())
                            .filter(|route| route["link"].is_string())
                            .count();
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({
                                "event":"goal","id":id,"linked":goal["link"].is_string(),
                                "source_included":goal.get("source").is_some()
                                    || receipt["goals"].as_array().is_some_and(|rows| rows.iter().any(|g| g.get("source").is_some())),
                                "replayed":receipt["replayed"],"routes":links,"targeted":receipt["target"].is_object()
                            }),
                        );
                    }
                    if tool == "list_waits" && !is_error {
                        append_log(guard.log_path.as_deref(), &json!({"event":"waits","text":text}));
                    }
                    append_log(
                        guard.log_path.as_deref(),
                        &json!({"event":"mcp","id":id,"ok":!is_error,"allowed":allowed}),
                    );
                }
                let mut user_msg = json!({
                    "type": "user",
                    "message": {
                        "role": "user",
                        "content": [{
                            "type": "tool_result",
                            "tool_use_id": id,
                            "content": text,
                            "is_error": is_error,
                        }]
                    }
                });
                if let Some(pid) = parent_tool_use_id {
                    user_msg["parent_tool_use_id"] = json!(pid);
                }
                message(&user_msg);
            }
            Step::AwaitSteer {
                acknowledge,
                timeout_ms,
                reply_prefix,
            } => {
                let deadline = Instant::now() + Duration::from_millis(*timeout_ms);
                let mut guard = lock.lock().unwrap();
                let mut got = None;
                while !guard.interrupted {
                    if let Some(s) = guard.steers.pop_front() {
                        got = Some(s);
                        break;
                    }
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    let (g, res) = cv.wait_timeout(guard, left).unwrap();
                    guard = g;
                    if res.timed_out() && guard.steers.is_empty() {
                        break;
                    }
                }
                drop(guard);
                if let Some(steer) = got {
                    emit(
                        out,
                        &json!({
                            "type": "command_lifecycle",
                            "command_uuid": steer.uuid,
                            "state": "queued",
                        }),
                    );
                    if !acknowledge {
                        continue;
                    }
                    callback(ctx, "UserPromptSubmit", json!({}));
                    emit(
                        out,
                        &json!({
                            "type": "command_lifecycle",
                            "session_id":lock.lock().unwrap().session_id,
                            "command_uuid": steer.uuid,
                            "state": "started",
                        }),
                    );
                    stream_text(&format!("{reply_prefix}{}", steer.text));
                }
            }
            Step::Shell { run } => {
                let output = Command::new("sh").args(["-c", run]).output().unwrap();
                stream_text(&String::from_utf8_lossy(&output.stdout));
            }
            Step::SleepMs { ms } => {
                let deadline = Instant::now() + Duration::from_millis(*ms);
                let mut guard = lock.lock().unwrap();
                while !guard.interrupted {
                    if let Some(tid) = task_id_scope
                        && guard.stopped_tasks.contains(tid)
                    {
                        break;
                    }
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    let (g, _) = cv.wait_timeout(guard, left).unwrap();
                    guard = g;
                }
            }
            Step::Commands { run } => {
                let backgrounds = lock.lock().unwrap().script.background_always_on
                    || std::env::var("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS").as_deref() != Ok("1");
                execute_steps(ctx, &command_steps(run, backgrounds), parent_tool_use_id, task_id_scope);
            }
            Step::SessionEvent { message: raw } => {
                let frames = raw.as_array().map_or_else(|| std::slice::from_ref(raw), Vec::as_slice);
                let mut batch = Vec::new();
                for mut event in frames.iter().cloned() {
                    let mut guard = lock.lock().unwrap();
                    event["session_id"] = json!(guard.session_id);
                    guard.save(task_id_scope, &event);
                    writeln!(batch, "{event}").unwrap();
                }
                let mut out = out.lock().unwrap();
                out.write_all(&batch).unwrap();
                out.flush().unwrap();
            }
            Step::Emit { message: raw } => match raw {
                Value::Array(all) => all.iter().for_each(message),
                raw => message(raw),
            },
            Step::Background {
                task_id,
                agent,
                tool_use_id,
                after_ms,
                steps,
                meanwhile,
                until,
                begins_ms,
                before_submit,
                before_init,
                register_after_interrupt,
                notification_only,
                honors_stop,
            } => {
                if let Some(id) = tool_use_id {
                    let session = lock.lock().unwrap().session_id.clone();
                    let (name, input) = if *agent {
                        (
                            "Agent",
                            json!({"prompt":"Read the draft","subagent_type":"general-purpose","run_in_background":true}),
                        )
                    } else {
                        ("Bash", json!({"command":"cat draft.txt","run_in_background":true}))
                    };
                    message(
                        &json!({"type":"assistant","session_id":session,"parent_tool_use_id":parent_tool_use_id,
                        "message":{"role":"assistant","content":[{"type":"tool_use","id":id,"name":name,"input":input}]}}),
                    );
                }
                let mut guard = lock.lock().unwrap();
                if *register_after_interrupt {
                    append_log(
                        guard.log_path.as_deref(),
                        &json!({"event":"launching","task_id":task_id}),
                    );
                    guard = cv.wait_while(guard, |state| !state.interrupted).unwrap();
                }
                guard.background.push_back(BackgroundWork {
                    task_id: task_id.clone(),
                    agent: *agent,
                    tool_use_id: tool_use_id.clone(),
                    after_ms: *after_ms,
                    steps: steps.clone(),
                    meanwhile: meanwhile.clone(),
                    until: until.clone(),
                    begins_ms: *begins_ms,
                    before_submit: before_submit.clone(),
                    before_init: before_init.clone(),
                    notification_only: *notification_only,
                    honors_stop: *honors_stop,
                });
                emit(out, &guard.background_tasks());
                let mut started = json!({"type":"system","subtype":"task_started","session_id":guard.session_id,
                    "task_id":task_id,"tool_use_id":tool_use_id,"run_id":format!("run-{task_id}"),
                    "task_type":"local_bash","is_backgrounded":true});
                if *agent {
                    started["task_type"] = json!("local_agent");
                    started["subagent_type"] = json!("general-purpose");
                    started["spawn_depth"] = json!(1);
                }
                emit(out, &started);
            }
            Step::Command {
                id,
                until,
                registers_ms,
                movable,
                output,
                fails,
                notification_only,
                begins_ms,
                steps,
            } => {
                message(&json!({"type":"assistant","message":{"content":[
                    {"type":"tool_use","id":id,"name":"Bash","input":{"command":format!("./{id}")}}]}}));
                let task_id = format!("task-{id}");
                let command = RunningCommand {
                    call: id.clone(),
                    task_id: task_id.clone(),
                    until: until.clone(),
                    output: output.clone(),
                    fails: *fails,
                    notification_only: *notification_only,
                    begins_ms: *begins_ms,
                    steps: steps.clone(),
                };
                let ended = |status: &str, output_file: Option<&Path>| {
                    json!({"type":"system","subtype":"task_notification","task_id":task_id,"tool_use_id":id,
                        "status":status,"output_file":output_file.unwrap_or(Path::new("")),"summary":""})
                };
                let registers = Instant::now() + Duration::from_millis(*registers_ms);
                let mut registered = false;
                let result = loop {
                    if *movable && !registered && Instant::now() >= registers {
                        registered = true;
                        lock.lock().unwrap().foreground = Some(Foreground {
                            call: id.clone(),
                            moved: false,
                        });
                        emit(
                            out,
                            &json!({"type":"system","subtype":"task_started","task_id":task_id,"tool_use_id":id,
                            "task_type":"local_bash","is_backgrounded":false}),
                        );
                    }
                    let mut guard = lock.lock().unwrap();
                    if guard.interrupted {
                        guard.foreground = None;
                        drop(guard);
                        emit(out, &ended("stopped", None));
                        break ("The user doesn't want to proceed with this tool use.".to_owned(), true);
                    }
                    if guard.foreground.as_ref().is_some_and(|foreground| foreground.moved) {
                        guard.foreground = None;
                        drop(guard);
                        command.runs_on(ctx);
                        break (
                            format!("Command was manually backgrounded by user with ID: {task_id}."),
                            false,
                        );
                    }
                    if command.has_ended() {
                        guard.foreground = None;
                        drop(guard);
                        emit(out, &ended("completed", None));
                        break (output.clone(), *fails);
                    }
                    drop(cv.wait_timeout(guard, Duration::from_millis(10)).unwrap());
                };
                message(&json!({"type":"user","message":{"content":[
                    {"type":"tool_result","tool_use_id":id,"content":result.0,"is_error":result.1}]}}));
                loop {
                    let mut guard = lock.lock().unwrap();
                    if guard.interrupted {
                        break;
                    }
                    let Some(steer) = guard.steers.pop_front() else {
                        break;
                    };
                    let session = guard.session_id.clone();
                    drop(guard);
                    callback(ctx, "UserPromptSubmit", json!({}));
                    emit(
                        out,
                        &json!({"type":"command_lifecycle","session_id":session,
                        "command_uuid":steer.uuid,"state":"started"}),
                    );
                    stream_text(&format!("Read: {} ", steer.text));
                }
            }
            Step::EndWith { result } => lock.lock().unwrap().result = Some(result.clone()),
            Step::ExitMidTurn { code } => {
                #[expect(clippy::disallowed_methods, reason = "test stub simulates immediate harness exit")]
                std::process::exit(*code);
            }
            Step::AnswerSwitches { changes, reads } => {
                let mut guard = lock.lock().unwrap();
                guard.scripted = true;
                guard.script.switch_answers.clone_from(changes);
                guard.script.settings_answers.clone_from(reads);
            }
            Step::ReportSwitches => {
                let guard = lock.lock().unwrap();
                let fast = &guard.with_fast_state(json!({}))["fast_mode_state"];
                let summary = format!(
                    "{} effort={} fast={} ultracode={}",
                    guard.model,
                    guard.effort,
                    fast.as_str().unwrap_or_default(),
                    if guard.ultracode { "on" } else { "off" }
                );
                drop(guard);
                stream_text(&summary);
            }
            Step::ReportState { prefix } => {
                let guard = lock.lock().unwrap();
                let summary = format!(
                    "{prefix}model={} mode={} effort={} prior_turns={}",
                    guard.model,
                    guard.permission_mode,
                    guard.effort,
                    guard.prompts.saturating_sub(1)
                );
                drop(guard);
                stream_text(&summary);
            }
        }
    }
}

struct RunningCommand {
    call: String,
    task_id: String,
    until: Option<PathBuf>,
    output: String,
    fails: bool,
    notification_only: bool,
    begins_ms: u64,
    steps: Vec<Step>,
}

impl RunningCommand {
    fn has_ended(&self) -> bool {
        self.until.as_ref().is_some_and(|file| file.exists())
    }

    fn runs_on(self, ctx: &StubCtx<'_>) {
        let (shared, out, next_req_id) = (Arc::clone(ctx.shared), Arc::clone(ctx.out), Arc::clone(ctx.next_req_id));
        thread::spawn(move || {
            let (lock, cv) = &*shared;
            let mut guard = lock.lock().unwrap();
            let stopped = loop {
                if guard.stopped_tasks.contains(&self.task_id) {
                    break true;
                }
                if self.has_ended() {
                    break false;
                }
                guard = cv.wait_timeout(guard, Duration::from_millis(10)).unwrap().0;
            };
            guard.moved.retain(|task_id| task_id != &self.task_id);
            let session = guard.session_id.clone();
            let file = std::env::temp_dir().join(format!("{}-{session}.output", self.task_id));
            std::fs::write(&file, &self.output).unwrap();
            let (status, summary) = match (stopped, self.fails) {
                (true, _) => ("stopped", self.call.clone()),
                (_, true) => (
                    "failed",
                    "Background command \"Run the tests\" failed with exit code 3".to_owned(),
                ),
                _ => (
                    "completed",
                    "Background command \"Run the tests\" completed (exit code 0)".to_owned(),
                ),
            };
            emit(
                &out,
                &json!({"type":"system","subtype":"task_notification","task_id":self.task_id,
                "tool_use_id":self.call,"status":status,"output_file":file,"summary":summary}),
            );
            emit(&out, &guard.background_tasks());
            if stopped || self.notification_only {
                return;
            }
            while guard.turn_running {
                guard = cv.wait(guard).unwrap();
            }
            guard.turn_running = true;
            guard.interrupted = false;
            drop(guard);
            let ctx = StubCtx {
                shared: &shared,
                out: &out,
                next_req_id: &next_req_id,
            };
            let init = json!({"type":"system","subtype":"init","session_id":session});
            thread::sleep(Duration::from_millis(self.begins_ms));
            run_unprompted(&ctx, &init, &self.steps, &json!({"kind":"task-notification"}));
            lock.lock().unwrap().turn_running = false;
            cv.notify_all();
        });
    }
}

fn command_steps(run: &[LongCommand], backgrounds: bool) -> Vec<Step> {
    let mut due = Vec::new();
    for LongCommand { id, ms, limit_ms } in run {
        let task = format!("b{id}");
        let returned = |content: String, is_error: bool| {
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":id,"content":content,"is_error":is_error}]}})
        };
        let started = |is_backgrounded: bool| {
            json!({"type":"system","subtype":"task_started","task_id":task,"tool_use_id":id,
                "description":"probe","is_backgrounded":is_backgrounded,"task_type":"local_bash"})
        };
        due.push((
            0,
            json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":id,
                "name":"Bash","input":{"command":format!("sleep {ms}"),"description":"probe","timeout":limit_ms}}]}}),
        ));
        let end = *ms.min(limit_ms);
        let reported = backgrounds && end > 3000;
        if reported {
            due.push((3000, started(false)));
        }
        for beat in 1..=end / 30_000 {
            due.push((
                beat * 30_000,
                json!({"type":"tool_progress","tool_use_id":format!("{id}-heartbeat-{}", beat - 1),
                    "tool_name":"Bash","parent_tool_use_id":id,"elapsed_time_seconds":beat * 30,
                    "heartbeat":true,"description":"probe"}),
            ));
        }
        if ms <= limit_ms {
            if reported {
                due.push((
                    end,
                    json!({"type":"system","subtype":"task_notification","task_id":task,"tool_use_id":id,
                        "status":"completed","output_file":"","summary":"probe","duration_ms":ms}),
                ));
            }
            due.push((end, returned("ok".into(), false)));
        } else if backgrounds {
            let moved = if reported {
                json!({"type":"system","subtype":"task_updated","task_id":task,"patch":{"is_backgrounded":true}})
            } else {
                started(true)
            };
            due.extend([
                (
                    end,
                    json!({"type":"system","subtype":"background_tasks_changed","tasks":[
                        {"task_id":task,"task_type":"local_bash","description":"probe"}]}),
                ),
                (end, moved),
                (
                    end,
                    returned(
                        format!("Command did not complete within its {}s timeout and was moved to the background (ID: {task}).", limit_ms / 1000),
                        false,
                    ),
                ),
            ]);
        } else {
            let text = format!("Exit code 143\nCommand timed out after {}s", limit_ms / 1000);
            due.push((end, returned(text, true)));
        }
    }
    due.sort_by_key(|(at, _)| *at);
    let mut now = 0;
    due.into_iter()
        .flat_map(|(at, message)| {
            let ms = at - std::mem::replace(&mut now, at);
            [Step::SleepMs { ms }, Step::Emit { message }]
        })
        .collect()
}

fn report_background_work(ctx: &StubCtx<'_>, init: &Value) {
    let (lock, cv) = &**ctx.shared;
    let mut guard = lock.lock().unwrap();
    if guard.reporting_background {
        return;
    }
    guard.reporting_background = true;
    while let Some(work) = guard.background.front_mut() {
        let (after_ms, meanwhile, until) = (work.after_ms, work.meanwhile.take(), work.until.take());
        let stop_id = work.honors_stop.then(|| work.task_id.clone());
        drop(guard);
        if let Some(message) = meanwhile {
            emit(ctx.out, &message);
        }
        thread::sleep(Duration::from_millis(after_ms));
        guard = lock.lock().unwrap();
        while until.as_ref().is_some_and(|file| !file.exists())
            && !stop_id.as_ref().is_some_and(|id| guard.stopped_tasks.contains(id))
        {
            guard = cv.wait_timeout(guard, Duration::from_millis(10)).unwrap().0;
        }
        guard = cv.wait_while(guard, |state| state.turn_running).unwrap();
        let stopped = stop_id.is_some_and(|id| guard.stopped_tasks.contains(&id));
        let status = if stopped { "stopped" } else { "completed" };
        guard.turn_running = true;
        guard.interrupted = false;
        let work = guard.background.pop_front().unwrap();
        let id = &work.task_id;
        let run = format!("run-{id}");
        let file = format!("/tmp/{id}.output");
        emit(
            ctx.out,
            &json!({"type":"system","subtype":"task_notification","session_id":guard.session_id,
            "task_id":id,"run_id":run,"tool_use_id":work.tool_use_id,"output_file":file,"status":status}),
        );
        emit(ctx.out, &guard.background_tasks());
        if stopped || work.notification_only {
            guard.turn_running = false;
            cv.notify_all();
            continue;
        }
        guard.prompts += 1;
        drop(guard);
        thread::sleep(Duration::from_millis(work.begins_ms));
        while work.before_submit.as_ref().is_some_and(|file| !file.exists()) {
            thread::sleep(Duration::from_millis(10));
        }
        if let Some(call) = &work.tool_use_id {
            let prompt = format!(
                "<task-notification>\n<task-id>{id}</task-id>\n<tool-use-id>{call}</tool-use-id>\n<output-file>{file}</output-file>\n<status>completed</status>\n<summary>Done</summary>\n</task-notification>"
            );
            callback(ctx, "UserPromptSubmit", json!({"prompt":prompt}));
        }
        if let Some(path) = work.before_init {
            append_log(
                lock.lock().unwrap().log_path.as_deref(),
                &json!({"event":"report_submitted","task_id":id}),
            );
            while !path.exists() {
                thread::sleep(Duration::from_millis(10));
            }
        }
        run_unprompted(
            ctx,
            init,
            &work.steps,
            &json!({"kind":"task-notification","producer":"session-task","runId":run}),
        );
        guard = lock.lock().unwrap();
        if guard.script.keep_queued_on_interrupt {
            guard = cv.wait_while(guard, |state| !state.steers.is_empty()).unwrap();
        }
        while let Some(message) = guard.steers.pop_front() {
            let steps = select_steps(&guard.script, &message.text, guard.prompts);
            guard.prompts += 1;
            drop(guard);
            emit(
                ctx.out,
                &json!({"type":"command_lifecycle","session_id":init["session_id"],
                    "command_uuid":message.uuid,"state":"started"}),
            );
            run_unprompted(ctx, init, &steps, &Value::Null);
            guard = lock.lock().unwrap();
        }
        guard.turn_running = false;
        cv.notify_all();
    }
    guard.reporting_background = false;
}

fn run_unprompted(ctx: &StubCtx<'_>, init: &Value, steps: &[Step], origin: &Value) {
    if matches!(steps.first(), Some(Step::ToolCall { tool, .. }) if matches!(tool.as_str(), "CronCreate" | "ScheduleWakeup"))
    {
        writeln!(ctx.out.lock().unwrap(), "{init}").unwrap();
    } else {
        emit(ctx.out, init);
    }
    execute_steps(ctx, steps, None, None);
    let interrupted = std::mem::take(&mut ctx.shared.0.lock().unwrap().interrupted);
    emit(
        ctx.out,
        &json!({"type":"result","session_id":init["session_id"],"is_error":interrupted,
            "subtype":if interrupted { "error_during_execution" } else { "success" },
            "origin":origin}),
    );
}

fn default_models() -> Vec<Value> {
    vec![
        json!({
            "value": "default",
            "resolvedModel": "claude-sonnet-4-6",
            "displayName": "Default (recommended)",
            "supportsEffort": true,
            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"]
        }),
        json!({
            "value": "sonnet",
            "resolvedModel": "claude-sonnet-4-6",
            "displayName": "Sonnet",
            "supportsEffort": true,
            "supportedEffortLevels": ["low", "medium", "high"]
        }),
        json!({
            "value": "haiku",
            "resolvedModel": "claude-haiku-4-5",
            "displayName": "Haiku",
            "supportsEffort": false,
            "supportedEffortLevels": []
        }),
    ]
}

fn split_guide(val: &Value) -> (Option<String>, String) {
    let mut val = val.clone();
    let guide = val
        .pointer_mut("/message/content")
        .and_then(Value::as_array_mut)
        .filter(|blocks| {
            blocks
                .first()
                .and_then(|block| block["text"].as_str())
                .is_some_and(|text| text.starts_with("<delegated-task>"))
        })
        .map(|blocks| blocks.remove(0));
    let guide = guide.and_then(|block| block["text"].as_str().map(str::to_owned));
    (guide, extract_prompt_text(&val))
}

fn extract_prompt_text(val: &Value) -> String {
    let content = val
        .get("message")
        .and_then(|m| m.get("content"))
        .unwrap_or(&Value::Null);
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(Value::as_str) == Some("text") {
                    b.get("text").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn select_steps(script: &Script, prompt: &str, prior_count: usize) -> Vec<Step> {
    for rule in &script.rules {
        if rule.contains.is_empty() || prompt.contains(&rule.contains) {
            return rule.steps.clone();
        }
    }
    if !script.default_steps.is_empty() {
        return script.default_steps.clone();
    }
    vec![Step::Text {
        text: format!("Stub reply (prior={prior_count}): {prompt}"),
        stream: true,
    }]
}

/// Whether this process is a run of Lever's own that is no thread's, as a
/// title's is: it has a session ID, as a probe has not, and saves no session.
fn is_unsaved_run(cli: &Cli) -> bool {
    cli.no_session_persistence && cli.session_id.is_some()
}

fn limited_control(subtype: &str, cwd: &str, tools: &[&str], settings: &Value) -> Value {
    match subtype {
        "list_permission_rules" => {
            let rules: Vec<_> = [
                "Agent",
                "AskUserQuestion",
                "Bash",
                "PowerShell",
                "Edit",
                "Write",
                "NotebookEdit",
                "WebFetch",
                "WebSearch",
                "Skill",
                "Workflow",
                "ToolSearch",
            ]
            .iter()
            .filter(|tool| !tools.contains(tool))
            .map(|tool| json!({"source":"toolsNarrowing","rule":tool,"behavior":"deny","editability":"readonly"}))
            .collect();
            json!({"state":{"originalCwd":cwd,"workspaceDirectories":[],"managedOnly":false,"rules":rules}})
        }
        "get_hooks_listing" => {
            json!({"hooks":[],"policy":{"allDisabled":true},"safeMode":{"managedHooksStillApply":false}})
        }
        "mcp_status" => json!({"mcpServers":[]}),
        _ => {
            json!({"effective":settings,"applied":{"model":"claude-sonnet-4-6","effort":"high","advisor":null,
                "ultracode":false,"outsideFileToolReadsBlocked":settings["permissions"]["blockReadsOutsideWorkingDirectories"]}})
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let mut cli = parse_cli(&args);
    let script = load_script(cli.script_path.as_deref());
    // Isolate unsaved run logs so tests can inspect thread logs separately.
    let unsaved_run = is_unsaved_run(&cli);
    if unsaved_run {
        cli.log_path = cli.log_path.map(|path| {
            let mut name = path.into_os_string();
            name.push(".titles");
            PathBuf::from(name)
        });
    }

    let version_str = std::env::var("STUB_CLAUDE_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| script.version.clone())
        .unwrap_or_else(|| "2.1.337 (Claude Code)".to_string());

    if cli.print_version {
        println!("{version_str}");
        return ExitCode::SUCCESS;
    }

    let (mcp_config_path, mcp_config_mode, mcp_servers) = read_mcp_config(cli.mcp_config_raw.as_deref());
    let cwd = std::env::current_dir().map_or_default(|p| p.display().to_string());
    let session_id = cli.resume.clone().or(cli.session_id.clone()).unwrap_or_else(|| {
        if cli.no_session_persistence {
            "00000000-0000-4000-8000-000000000000".into()
        } else {
            transcript::uuid()
        }
    });

    append_log(
        cli.log_path.as_deref(),
        &json!({
            "event": "spawn",
            "argv": args,
            "cwd": cwd,
            "claude_config_dir": std::env::var("CLAUDE_CONFIG_DIR").ok(),
            "has_crowbar_mcp_auth_env": std::env::var_os("CROWBAR_MCP_AUTH").is_some(),
            "has_claudecode_env": std::env::var_os("CLAUDECODE").is_some(),
            "forward_subagent_text": std::env::var("CLAUDE_CODE_FORWARD_SUBAGENT_TEXT").ok(),
            "mcp_config_path": mcp_config_path,
            "mcp_config_mode": mcp_config_mode,
            "session_id": session_id,
            "resumed": cli.resume.is_some(),
            "no_session_persistence": cli.no_session_persistence,
            "strict_mcp_config": cli.strict_mcp_config,
        }),
    );

    let out = Arc::new(Mutex::new(io::BufWriter::new(io::stdout())));

    if !cli.no_session_persistence
        && let Some(result) = &script.startup_result
    {
        if let Some(line) = &script.startup_stderr {
            eprintln!("{line}");
        }
        emit(&out, result);
        return ExitCode::FAILURE;
    }

    let transcript = if cli.no_session_persistence {
        None
    } else {
        transcript::Transcript::open(&cwd, &session_id, cli.resume.is_some())
    };
    if let Some(sid) = &cli.resume
        && transcript.is_none()
    {
        emit(
            &out,
            &json!({
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": true,
                "errors": [format!("No conversation found with session ID: {sid}")],
            }),
        );
        return ExitCode::from(1);
    }

    let limited = args.iter().any(|arg| arg == "--restricted");
    let flag = |name: &str| {
        args.windows(2)
            .find(|pair| pair[0] == name)
            .map(|pair| pair[1].as_str())
    };
    let tools: Vec<_> = flag("--tools").into_iter().flat_map(|value| value.split(',')).collect();
    let settings: Value = flag("--settings")
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let mut init = json!({
        "type":"system","subtype":"init","session_id":session_id,"cwd":cwd,"original_cwd":cwd,
        "additional_directories":[],"model":"claude-sonnet-4-6","permissionMode":cli.permission_mode,
        "mcp_servers":[],"tools":tools,"plugins":[],"skills":[],"slash_commands":[]
    });
    for (key, value) in &script.limited_init {
        init[key] = value.clone();
    }
    let init_model = transcript
        .as_ref()
        .and_then(|transcript| transcript.model.clone())
        .or_else(|| script.models.first().map(|m| m.value.clone()))
        .unwrap_or_else(|| "default".to_string());

    let shared = Arc::new((
        Mutex::new(SharedState {
            turn_running: false,
            interrupted: false,
            result: None,
            stopped_tasks: HashSet::new(),
            permission_mode: cli.permission_mode,
            model: init_model,
            effort: String::new(),
            ultracode: false,
            fast: false,
            session_allow_tools: HashSet::new(),
            control_replies: HashMap::new(),
            foreground: None,
            moved: Vec::new(),
            steers: VecDeque::new(),
            background: VecDeque::new(),
            reporting_background: false,
            hooks: Value::Null,
            last_task: None,
            goal_receipts: HashMap::new(),
            mcp_servers,
            session_id: session_id.clone(),
            prompts: transcript.as_ref().map_or(0, |t| t.prompts),
            models_before_refusal: 0,
            scripted: false,
            transcript,
            log_path: cli.log_path,
            script,
        }),
        Condvar::new(),
    ));
    let next_req_id = Arc::new(AtomicU64::new(1));

    let stdin = io::stdin();
    let reader = BufReader::new(stdin.lock());
    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match msg.get("type").and_then(Value::as_str) {
            Some("control_request") => {
                let req_id = msg.get("request_id").and_then(Value::as_str).unwrap_or("");
                let req = msg.get("request").unwrap_or(&Value::Null);
                let subtype = req.get("subtype").and_then(Value::as_str).unwrap_or("");
                let (lock, cv) = &*shared;
                let mut guard = lock.lock().unwrap();
                match subtype {
                    "initialize" => {
                        guard.hooks = req["hooks"].clone();
                        if let Some(dir) = config_dir_path() {
                            let hold = if guard.hooks.is_object() {
                                "hold-init"
                            } else {
                                "hold-account"
                            };
                            while dir.join(hold).exists() {
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                        let lists_tools = guard.hooks.is_object()
                            && guard.script.lists_tools
                            && guard.mcp_servers["mcpServers"]["crowbar"].is_object();
                        let waits_for_tools = std::env::var("MCP_CONNECTION_NONBLOCKING").is_ok_and(|v| v == "0");
                        if lists_tools && waits_for_tools {
                            list_mcp_tools(&guard.mcp_servers, guard.log_path.as_deref());
                        }
                        let init_err = std::env::var("STUB_CLAUDE_INIT_ERROR")
                            .ok()
                            .filter(|s| !s.is_empty())
                            .or_else(|| guard.script.init_error.clone());
                        if !cli.no_session_persistence
                            && let Some(err) = init_err
                        {
                            let resp = json!({
                                "type": "control_response",
                                "response": {
                                    "subtype": "error",
                                    "request_id": req_id,
                                    "error": err,
                                }
                            });
                            emit(&out, &resp);
                            if guard.script.init_exit_after_error {
                                drop(guard);
                                #[expect(
                                    clippy::disallowed_methods,
                                    reason = "test stub simulates immediate harness exit"
                                )]
                                std::process::exit(1);
                            }
                            continue;
                        }
                        if !cli.no_session_persistence
                            && let Some(dir) = config_dir_path()
                        {
                            let sent = appended_prompt(&dir, &session_id, req, &args);
                            append_log(
                                Some(&dir.join("instructions.jsonl")),
                                &json!({ "text": sent, "promptSuggestions": req["promptSuggestions"] }),
                            );
                        }
                        let acct = resolve_account(&guard.script);
                        let models_json = if guard.script.models.is_empty() {
                            default_models()
                        } else {
                            guard
                                .script
                                .models
                                .iter()
                                .filter(|m| !m.unlisted)
                                .map(|m| {
                                    let resumed = guard.transcript.as_ref().and_then(|t| t.model.as_ref());
                                    let named = m
                                        .resolved_model
                                        .as_ref()
                                        .filter(|_| resumed.is_some_and(|on| m.is_named(on)));
                                    json!({
                                        "value": named.unwrap_or(&m.value),
                                        "resolvedModel": m.resolved_model.as_deref().unwrap_or(&m.value),
                                        "displayName": m.display_name.as_deref().unwrap_or(&m.value),
                                        "supportsEffort": m.supports_effort,
                                        "supportedEffortLevels": m.supported_effort_levels,
                                        "supportsFastMode": m.supports_fast_mode,
                                    })
                                })
                                .collect()
                        };
                        let cmds_json: Vec<Value> = if limited {
                            Vec::new()
                        } else if guard.script.commands.is_empty() {
                            vec![
                                json!({ "name": "compact", "description": "Compact conversation", "argumentHint": "" }),
                                json!({ "name": "cost", "description": "Show cost", "argumentHint": "" }),
                            ]
                        } else {
                            guard
                                .script
                                .commands
                                .iter()
                                .map(|c| {
                                    json!({
                                        "name": c.name,
                                        "description": c.description,
                                        "argumentHint": c.argument_hint,
                                    })
                                })
                                .collect()
                        };
                        let ver_num = version_str.split_whitespace().next().unwrap_or("2.1.337");
                        let resp = json!({
                            "type": "control_response",
                            "response": {
                                "subtype": "success",
                                "request_id": req_id,
                                "response": {
                                    "claude_code_version": ver_num,
                                    "account": acct,
                                    "models": models_json,
                                    "commands": cmds_json,
                                    "current_permission_mode": guard.permission_mode,
                                    "sandbox_enabled":guard.script.limited_controls.get("sandbox_enabled")
                                        .unwrap_or(&settings["sandbox"]["enabled"]),
                                    "session_state":"idle",
                                    "fast_mode_state":"off",
                                    "fast_mode_disabled_reason":guard.script.fast_unusable.as_deref()
                                        .unwrap_or("sdk_opt_in_required"),
                                }
                            }
                        });
                        emit(&out, &resp);
                        if lists_tools && !waits_for_tools {
                            list_mcp_tools(&guard.mcp_servers, guard.log_path.as_deref());
                        }
                    }
                    "get_context_usage" => {
                        assert!(!limited);
                        assert_eq!(req["detail"], "summary");
                        emit(
                            &out,
                            &json!({"type":"control_response","response":{"subtype":"success","request_id":req_id,"response":guard.script.context_usage}}),
                        );
                    }
                    "list_permission_rules" | "get_hooks_listing" | "mcp_status" | "get_settings" if limited => {
                        if subtype == "get_settings"
                            && let Some(dir) = config_dir_path()
                        {
                            while dir.join("hold").exists() {
                                thread::sleep(Duration::from_millis(10));
                            }
                        }
                        let body = guard
                            .script
                            .limited_controls
                            .get(subtype)
                            .cloned()
                            .unwrap_or_else(|| limited_control(subtype, &cwd, &tools, &settings));
                        emit(
                            &out,
                            &json!({"type":"control_response","response":{"subtype":"success","request_id":req_id,"response":body}}),
                        );
                    }
                    "get_settings" => {
                        while config_dir_path().is_some_and(|dir| dir.join("hold-settings").exists()) {
                            thread::sleep(Duration::from_millis(10));
                        }
                        let applied = json!({"model":guard.full_id(&guard.model),"effort":guard.effort,
                            "ultracode":guard.ultracode,"ultracodeAvailable":guard.has_ultracode()});
                        let answer = guard.script.settings_answers.pop_front().unwrap_or(Answer::Yes);
                        answer.give(&out, req_id, &json!({"effective":{},"applied":applied}));
                    }
                    "set_permission_mode" => {
                        let mode = req.get("mode").and_then(Value::as_str).unwrap_or("default");
                        if guard.script.slow_mode.as_deref() == Some(mode) {
                            let reply = json!({"type":"control_response","response":{"subtype":"success",
                                "request_id":req_id,"response":{"mode":mode}}});
                            let out = Arc::clone(&out);
                            thread::spawn(move || {
                                thread::sleep(Duration::from_millis(400));
                                emit(&out, &reply);
                            });
                            continue;
                        }
                        if guard.script.refused_mode.as_deref() == Some(mode) {
                            emit(
                                &out,
                                &json!({"type":"control_response","response":{"subtype":"error",
                                    "request_id":req_id,"error":"That mode is not available."}}),
                            );
                            continue;
                        }
                        guard.permission_mode = mode.to_string();
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({ "event": "set_permission_mode", "mode": mode }),
                        );
                        emit(
                            &out,
                            &json!({
                                "type": "control_response",
                                "response": { "subtype": "success", "request_id": req_id, "response": { "mode": mode } }
                            }),
                        );
                    }
                    "set_model" => {
                        let model = req.get("model").and_then(Value::as_str).unwrap_or("default").to_owned();
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({ "event": "set_model", "model": model }),
                        );
                        let named = guard.full_id(&model);
                        let reply = json!({
                            "type": "control_response",
                            "response": { "subtype": "success", "request_id": req_id, "response": { "model": named } }
                        });
                        let (shared, out) = (Arc::clone(&shared), Arc::clone(&out));
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(5));
                            let mut guard = shared.0.lock().unwrap();
                            guard.model = model;
                            emit(&out, &reply);
                            guard.models_before_refusal = guard.models_before_refusal.saturating_sub(1);
                            shared.1.notify_all();
                        });
                    }
                    "apply_flag_settings" => {
                        let mut logged = req["settings"].clone();
                        logged["event"] = json!("apply_flag_settings");
                        append_log(guard.log_path.as_deref(), &logged);
                        if let Some(error) = guard.switch_refusal(&req["settings"]) {
                            let refusal = json!({"type":"control_response","response":{"subtype":"error",
                                "request_id":req_id,"error":error}});
                            if guard.script.switch_error.is_some() || guard.script.refuses_switch_off_at_once {
                                emit(&out, &refusal);
                                continue;
                            }
                            guard.models_before_refusal +=
                                std::mem::take(&mut guard.script.late_switch_off_after_models);
                            let (shared, out) = (Arc::clone(&shared), Arc::clone(&out));
                            thread::spawn(move || {
                                thread::sleep(Duration::from_millis(150));
                                let guard = shared.0.lock().unwrap();
                                let _guard = shared.1.wait_while(guard, |state| state.models_before_refusal > 0);
                                emit(&out, &refusal);
                            });
                            continue;
                        }
                        let answer = guard.script.switch_answers.pop_front().unwrap_or(Answer::Yes);
                        if answer.takes() {
                            guard.set_flags(&req["settings"]);
                        }
                        answer.give(&out, req_id, &json!({}));
                    }
                    "interrupt" if guard.script.ignore_interrupt => {
                        guard.script.hold_submit_on_turn = None;
                        cv.notify_all();
                        continue;
                    }
                    "interrupt" => {
                        guard.interrupted = true;
                        let cancel_queued = req.get("cancel_queued").and_then(Value::as_bool).unwrap_or(false);
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({ "event": "interrupt", "cancel_queued": cancel_queued, "send_now": req["send_now"] }),
                        );
                        let mut cancelled = Vec::new();
                        let mut still_queued = Vec::new();
                        if cancel_queued && !guard.script.keep_queued_on_interrupt {
                            for steer in guard.steers.drain(..) {
                                emit(
                                    &out,
                                    &json!({
                                        "type": "command_lifecycle",
                                        "command_uuid": steer.uuid,
                                        "state": "cancelled",
                                    }),
                                );
                                cancelled.push(steer.uuid);
                            }
                        } else {
                            still_queued = guard.steers.iter().map(|s| s.uuid.clone()).collect();
                        }
                        cv.notify_all();
                        emit(
                            &out,
                            &json!({
                                "type": "control_response",
                                "response": {
                                    "subtype": "success",
                                    "request_id": req_id,
                                    "response": {
                                        "cancelled": cancelled,
                                        "still_queued": still_queued,
                                    }
                                }
                            }),
                        );
                    }
                    "cancel_async_message" => {
                        let target_uuid = req.get("message_uuid").and_then(Value::as_str).unwrap_or("");
                        let pos = guard.steers.iter().position(|s| s.uuid == target_uuid);
                        let cancelled = if let Some(idx) = pos {
                            if let Some(steer) = guard.steers.remove(idx) {
                                emit(
                                    &out,
                                    &json!({
                                        "type": "command_lifecycle",
                                        "command_uuid": steer.uuid,
                                        "state": "cancelled",
                                    }),
                                );
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({
                                "event": "cancel_async_message",
                                "message_uuid": target_uuid,
                                "cancelled": cancelled,
                            }),
                        );
                        cv.notify_all();
                        emit(
                            &out,
                            &json!({
                                "type": "control_response",
                                "response": {
                                    "subtype": "success",
                                    "request_id": req_id,
                                    "response": {
                                        "cancelled": cancelled,
                                        "message_uuid": target_uuid,
                                    }
                                }
                            }),
                        );
                    }
                    "background_tasks" => {
                        let call = req["tool_use_id"].as_str().unwrap_or_default();
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({ "event": "background_tasks", "tool_use_id": call }),
                        );
                        let moved = guard
                            .foreground
                            .as_mut()
                            .filter(|foreground| foreground.call == call && !foreground.moved)
                            .is_some_and(|foreground| {
                                foreground.moved = true;
                                true
                            });
                        if moved {
                            let task_id = format!("task-{call}");
                            guard.moved.push(task_id.clone());
                            emit(&out, &guard.background_tasks());
                            emit(
                                &out,
                                &json!({"type":"system","subtype":"task_updated","task_id":task_id,
                                "patch":{"is_backgrounded":true}}),
                            );
                        }
                        emit(
                            &out,
                            &json!({"type":"control_response","response":{"subtype":"success",
                            "request_id":req_id,"response":{"backgrounded":moved}}}),
                        );
                        cv.notify_all();
                    }
                    "stop_task" => {
                        if guard.script.refuse_stop {
                            emit(
                                &out,
                                &json!({"type":"control_response","response":{
                                "subtype":"error","request_id":req_id,"error":"The task can’t be stopped."}}),
                            );
                            continue;
                        }
                        if let Some(tid) = req.get("task_id").and_then(Value::as_str) {
                            append_log(
                                guard.log_path.as_deref(),
                                &json!({ "event": "stop_task", "task_id": tid }),
                            );
                            guard.stopped_tasks.insert(tid.to_string());
                            cv.notify_all();
                        }
                        emit(
                            &out,
                            &json!({
                                "type": "control_response",
                                "response": { "subtype": "success", "request_id": req_id, "response": {} }
                            }),
                        );
                    }
                    _ => {
                        emit(
                            &out,
                            &json!({
                                "type": "control_response",
                                "response": { "subtype": "error", "request_id": req_id, "error": "Unsupported control subtype" }
                            }),
                        );
                    }
                }
            }
            Some("control_response") => {
                if let Some(resp) = msg.get("response")
                    && let Some(req_id) = resp.get("request_id").and_then(Value::as_str)
                {
                    let inner = resp.get("response").cloned().unwrap_or_else(|| json!({}));
                    let (lock, cv) = &*shared;
                    let mut guard = lock.lock().unwrap();
                    if limited {
                        append_log(guard.log_path.as_deref(), &json!({"event":"permission","answer":inner}));
                    }
                    if inner["behavior"] == "deny" {
                        append_log(
                            guard.log_path.as_deref(),
                            &json!({"event":"denied","request_id":req_id}),
                        );
                    }
                    guard.control_replies.insert(req_id.to_string(), inner);
                    cv.notify_all();
                }
            }
            Some("user") => {
                let (guide, prompt) = if limited {
                    split_guide(&msg)
                } else {
                    (None, extract_prompt_text(&msg))
                };
                let uuid = msg.get("uuid").and_then(Value::as_str).unwrap_or("").to_string();
                let (lock, cv) = &*shared;
                let mut guard = lock.lock().unwrap();
                let received = limited.then(|| {
                    json!({"event":"review","text":prompt,"guide":guide,"pid":std::process::id(),"session_id":session_id})
                });
                if limited {
                    emit(&out, &init);
                    if prompt == "/cost" {
                        append_log(guard.log_path.as_deref(), &received.unwrap_or_default());
                        let local = json!({"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"/cost isn't available in this environment."}]}});
                        emit(&out, guard.script.limited_check_message.as_ref().unwrap_or(&local));
                        emit(
                            &out,
                            &json!({"type":"result","subtype":"success","is_error":false,"session_id":session_id,"num_turns":guard.script.limited_check_turns}),
                        );
                        continue;
                    }
                }
                if guard.turn_running {
                    if let Some(received) = &received {
                        append_log(guard.log_path.as_deref(), received);
                    }
                    append_log(
                        guard.log_path.as_deref(),
                        &json!({ "event": "steer_queued", "uuid": uuid }),
                    );
                    guard.steers.push_back(SteerMsg { uuid, text: prompt });
                    cv.notify_all();
                    continue;
                }
                guard.turn_running = true;
                guard.interrupted = false;
                let prior_count = guard.prompts;
                guard.prompts += 1;
                guard.typed(&prompt);
                let prompt_id = guard.prompt_id();
                guard.save(
                    None,
                    &json!({
                        "type":"user","promptId":prompt_id,"message":{"role":"user","content":prompt}
                    }),
                );
                if let Some(received) = &received {
                    append_log(guard.log_path.as_deref(), received);
                }
                let steps = if unsaved_run {
                    let mut steps = Vec::new();
                    if guard.script.regenerate_delay_ms > 0 && prompt.contains("Its title now is:") {
                        steps.push(Step::SleepMs {
                            ms: guard.script.regenerate_delay_ms,
                        });
                    }
                    steps.push(Step::Text {
                        text: guard.script.title.clone().unwrap_or_else(|| "Stub title".to_string()),
                        stream: true,
                    });
                    steps
                } else {
                    select_steps(&guard.script, &prompt, prior_count)
                };
                let model_now = guard.model.clone();
                let mode_now = guard.permission_mode.clone();
                let sid_now = guard.session_id.clone();
                let init = guard.with_fast_state(json!({
                    "type": "system",
                    "subtype": "init",
                    "session_id": sid_now,
                    "model": model_now,
                    "permissionMode": mode_now,
                }));
                drop(guard);

                let shared_w = Arc::clone(&shared);
                let out_w = Arc::clone(&out);
                let req_id_w = Arc::clone(&next_req_id);
                thread::spawn(move || {
                    let ctx = StubCtx {
                        shared: &shared_w,
                        out: &out_w,
                        next_req_id: &req_id_w,
                    };
                    if !limited && !unsaved_run {
                        emit(
                            &out_w,
                            &json!({"type":"command_lifecycle","session_id":sid_now,"command_uuid":uuid,"state":"started"}),
                        );
                        let (lock, cv) = &*shared_w;
                        let mut guard = lock.lock().unwrap();
                        if guard.script.hold_submit_on_turn == Some(prior_count + 1) {
                            append_log(guard.log_path.as_deref(), &json!({"event":"holding_submit"}));
                            while guard.script.hold_submit_on_turn.is_some() {
                                guard = cv.wait(guard).unwrap();
                            }
                        }
                        drop(guard);
                        callback(&ctx, "UserPromptSubmit", json!({}));
                    }
                    if !limited {
                        let mut prompted = init.clone();
                        prompted["user_message_uuids"] = json!([uuid]);
                        emit(&out_w, &prompted);
                    }
                    execute_steps(&ctx, &steps, None, None);
                    let (lock, cv) = &*shared_w;
                    let running = lock
                        .lock()
                        .unwrap()
                        .background
                        .iter()
                        .filter(|work| work.tool_use_id.is_some())
                        .map(|work| json!({"id":work.task_id,"type":if work.agent {"subagent"} else {"shell"},"status":"running"}))
                        .collect::<Vec<_>>();
                    if !running.is_empty() {
                        callback(&ctx, "Stop", json!({"background_tasks":running}));
                    }
                    let mut guard = lock.lock().unwrap();
                    guard.turn_running = false;
                    let interrupted = std::mem::take(&mut guard.interrupted);
                    let mut result = guard.result.take().unwrap_or_else(|| {
                        if interrupted {
                            json!({
                                "subtype": "error_during_execution",
                                "is_error": true,
                                "errors": ["[ede_diagnostic] result_type=user last_content_type=n/a stop_reason=null"],
                                "terminal_reason": "aborted_streaming",
                            })
                        } else {
                            json!({ "subtype": "success", "is_error": false })
                        }
                    });
                    cv.notify_all();
                    result["type"] = json!("result");
                    result["session_id"] = json!(sid_now);
                    result["user_message_uuid"] = json!(uuid);
                    let result = guard.with_fast_state(result);
                    drop(guard);
                    emit(&out_w, &result);
                    report_background_work(&ctx, &init);
                });
            }
            _ => {}
        }
    }

    if shared.0.lock().is_ok_and(|state| state.script.linger_after_close)
        && let Ok(_held) = crowbar_lever::sys::SignalPipe::install()
    {
        loop {
            std::thread::park();
        }
    }
    ExitCode::SUCCESS
}

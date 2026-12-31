use super::{ClaudeTransport, new_uuid_v4, parse_initialize_catalog, user_message_line};
use crate::harness::{LimitedSession, task_failure};
use crowbar_protocol::lever::DelegateAccess;
use serde_json::{Value, json};
use std::collections::HashMap;

const MOST_RUNNING: usize = 256;

pub(crate) fn supports_limited(version: Option<&str>) -> bool {
    version
        .and_then(crate::version::parse_semver)
        .is_some_and(|v| v >= (2, 1, 345))
}

fn allowed_tools(session: &LimitedSession) -> &'static [&'static str] {
    if session.access == DelegateAccess::CommandsWithScratch {
        &["Read", "Glob", "Grep", "Bash"]
    } else {
        &["Read", "Glob", "Grep"]
    }
}

pub(super) fn restrict(args: &mut Vec<String>, session: &LimitedSession, settings: &Value) {
    args.extend([
        "--restricted".into(),
        "--safe-mode".into(),
        "--strict-mcp-config".into(),
        "--disable-slash-commands".into(),
        "--settings".into(),
        settings.to_string(),
        "--tools".into(),
        allowed_tools(session).join(","),
        "--permission-mode=dontAsk".into(),
        format!("--model={}", session.model),
        format!("--effort={}", session.effort),
    ]);
}

pub(super) fn message_name(msg: &Value) -> String {
    let word = |value: &Value| {
        value
            .as_str()
            .filter(|word| (1..=40).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
            .unwrap_or("unknown")
            .to_owned()
    };
    let kind = word(&msg["type"]);
    msg.get("subtype")
        .map_or_else(|| kind.clone(), |subtype| format!("{kind} {}", word(subtype)))
}

enum Step {
    Initialize,
    Rules,
    Hooks,
    Servers,
    Tools,
    Result,
    Settings,
    Ready,
}

pub(super) const INCOMPLETE: &str = "Claude Code did not complete the local tool check.";

pub(super) enum Progress {
    Checking,
    StartupFailure,
    Verified {
        session_id: String,
        effort: String,
        catalog: Box<crate::harness::ModelCatalog>,
    },
    Forward,
}

#[derive(PartialEq)]
enum Task {
    Unreported,
    Running(String),
    Over,
}

struct Call {
    tool: &'static str,
    waiting: bool,
    task: Task,
}

impl Call {
    fn runs(&self, task: &str) -> bool {
        matches!(&self.task, Task::Running(running) if running == task)
    }
}

pub(super) struct Limited {
    session: LimitedSession,
    settings: Value,
    id: String,
    request: String,
    resolved: String,
    catalog: Option<Box<crate::harness::ModelCatalog>>,
    step: Step,
    running: HashMap<String, Call>,
}

impl Limited {
    pub(super) fn new(session: LimitedSession, id: String, request: String, settings: Value) -> Self {
        Self {
            settings,
            session,
            id,
            request,
            resolved: String::new(),
            catalog: None,
            step: Step::Initialize,
            running: HashMap::new(),
        }
    }

    pub(super) fn session_id(&self) -> &str {
        &self.id
    }

    fn ask(&mut self, transport: &mut ClaudeTransport, step: Step, subtype: &str) {
        self.request = transport.next_request_id();
        self.step = step;
        transport.send_json(&super::protocol::control_request_line(
            &self.request,
            json!({"subtype":subtype}),
        ));
    }

    fn initialize(&mut self, body: &Value) -> Result<(), &'static str> {
        if self.commands()
            && (body["sandbox_enabled"] != true
                || !super::sandbox::supported_version(body["claude_code_version"].as_str()))
        {
            return Err(task_failure::SANDBOX);
        }
        if !supports_limited(body["claude_code_version"].as_str())
            || body["current_permission_mode"] != "dontAsk"
            || body["commands"] != json!([])
            || body["session_state"] != "idle"
        {
            return Err(task_failure::ACCESS);
        }
        let error = task_failure::MODEL;
        let mut models = body["models"]
            .as_array()
            .ok_or(error)?
            .iter()
            .filter(|m| m["value"] == self.session.model);
        let model = models.next().ok_or(error)?;
        if models.next().is_some()
            || model["supportsEffort"] != true
            || !model["supportedEffortLevels"]
                .as_array()
                .is_some_and(|levels| levels.iter().any(|level| level == &self.session.effort))
        {
            return Err(error);
        }
        self.catalog = Some(Box::new(parse_initialize_catalog(body)));
        self.resolved = model["resolvedModel"]
            .as_str()
            .filter(|m| !m.is_empty())
            .ok_or(error)?
            .to_owned();
        Ok(())
    }

    pub(super) fn commands(&self) -> bool {
        self.session.access == DelegateAccess::CommandsWithScratch
    }

    fn rules(&self, state: &Value) -> bool {
        let Some(rules) = state["rules"].as_array() else {
            return false;
        };
        state["originalCwd"] == self.session.cwd
            && state["workspaceDirectories"] == json!([])
            && state["managedOnly"] == false
            && state.get("withheld").is_none()
            && state.get("errors").is_none_or(|v| v == &json!([]))
            && rules.iter().all(|r| {
                r["source"] == "toolsNarrowing"
                    && r["behavior"] == "deny"
                    && r["editability"] == "readonly"
                    && r.get("notInEffect").is_none()
            })
            && rules.iter().all(|r| {
                r["rule"]
                    .as_str()
                    .is_some_and(|rule| !allowed_tools(&self.session).contains(&rule))
            })
            && (self.commands() || rules.iter().any(|r| r["rule"] == "Bash"))
            && [
                "Agent",
                "AskUserQuestion",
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
            .all(|name| rules.iter().any(|r| r["rule"] == *name))
    }

    fn tools(&self, msg: &Value) -> bool {
        msg["session_id"] == self.id
            && msg["cwd"] == self.session.cwd
            && msg["original_cwd"] == self.session.cwd
            && msg["model"] == self.resolved
            && msg["permissionMode"] == "dontAsk"
            && ["additional_directories", "mcp_servers", "skills", "slash_commands"]
                .iter()
                .all(|name| msg[*name] == json!([]))
            && msg["plugins"]
                .as_array()
                .is_some_and(|plugins| plugins.iter().all(|p| p["path"] == "builtin"))
            && msg["tools"].as_array().is_some_and(|tools| {
                let expected = allowed_tools(&self.session);
                tools.len() == expected.len() && expected.iter().all(|name| tools.iter().any(|t| t == name))
            })
    }

    fn verify_settings(&self, body: &Value) -> Result<(), &'static str> {
        let applied = &body["applied"];
        if self.commands()
            && (body["effective"] != self.settings
                || applied["outsideFileToolReadsBlocked"] != true
                || applied.get("sandboxEnabled").is_some_and(|enabled| enabled != true))
        {
            return Err(task_failure::SANDBOX);
        }
        if body["effective"] != self.settings
            || body.get("errors").is_some_and(|e| e != &json!([]))
            || applied["model"] != self.resolved
            || applied["effort"] != self.session.effort
            || applied["ultracode"] != false
            || !applied.get("advisor").is_some_and(Value::is_null)
        {
            return Err(task_failure::SETTINGS);
        }
        Ok(())
    }

    fn verify_event(&mut self, msg: &Value) -> Result<(), &'static str> {
        if self.commands()
            && msg["type"] == "system"
            && msg.get("sandbox_enabled").is_some_and(|enabled| enabled != true)
        {
            return Err(task_failure::SANDBOX);
        }
        if msg["type"] == "tool_progress" {
            let call = msg["parent_tool_use_id"].as_str().and_then(|id| self.running.get(id));
            return call
                .filter(|call| call.waiting && msg["tool_name"] == call.tool)
                .map(|_| ())
                .ok_or(task_failure::HELPER);
        }
        if !msg["parent_tool_use_id"].is_null() {
            return Err(task_failure::HELPER);
        }
        if msg["type"] != "system" {
            self.follow_calls(msg);
            return Ok(());
        }
        if msg.get("permissionMode").is_some_and(|mode| mode != "dontAsk") {
            return Err(task_failure::MODE_CHANGED);
        }
        match msg["subtype"].as_str() {
            Some("settings_changed") => Err(task_failure::SETTINGS_CHANGED),
            Some("tools_changed" | "commands_changed") => Err(task_failure::TOOLS_CHANGED),
            Some("mcp_servers_changed") => Err(task_failure::SERVERS_CHANGED),
            Some("background_tasks_changed") if msg["tasks"] != json!([]) => Err(task_failure::BACKGROUND),
            Some(subtype) if subtype.starts_with("task_") => self.verify_task(subtype, msg),
            _ => Ok(()),
        }
    }

    fn follow_calls(&mut self, msg: &Value) {
        if msg["type"] == "result" {
            self.running.clear();
        }
        for block in msg["message"]["content"].as_array().into_iter().flatten() {
            if msg["type"] == "assistant"
                && block["type"] == "tool_use"
                && self.running.len() < MOST_RUNNING
                && let Some(tool) = allowed_tools(&self.session).iter().find(|tool| block["name"] == **tool)
                && let Some(id) = block["id"].as_str().filter(|id| !id.is_empty())
            {
                self.running.entry(id.to_owned()).or_insert(Call {
                    tool,
                    waiting: true,
                    task: Task::Unreported,
                });
            } else if msg["type"] == "user"
                && block["type"] == "tool_result"
                && let Some(call) = block["tool_use_id"].as_str().and_then(|id| self.running.get_mut(id))
            {
                call.waiting = false;
            }
        }
        self.forget_finished_calls();
    }

    fn forget_finished_calls(&mut self) {
        self.running
            .retain(|_, call| call.waiting || matches!(call.task, Task::Running(_)));
    }

    fn verify_task(&mut self, subtype: &str, msg: &Value) -> Result<(), &'static str> {
        if subtype == "task_started" && msg["task_type"] != "local_bash" {
            return Err(task_failure::HELPER);
        }
        let moved = |part: &Value| part.get("is_backgrounded").is_some_and(|moved| moved != false);
        if moved(msg) || moved(&msg["patch"]) {
            return Err(task_failure::BACKGROUND);
        }
        let unseen = task_failure::UNSEEN_WORK;
        let task = msg["task_id"].as_str().filter(|id| !id.is_empty()).ok_or(unseen)?;
        let known = self.running.values_mut().find(|call| call.runs(task));
        match (subtype, known) {
            ("task_started", None) if msg["is_backgrounded"] == false => {
                let id = msg["tool_use_id"].as_str().ok_or(unseen)?;
                let command = self.running.get_mut(id);
                let command =
                    command.filter(|call| call.tool == "Bash" && call.waiting && call.task == Task::Unreported);
                command.ok_or(unseen)?.task = Task::Running(task.to_owned());
            }
            ("task_progress", Some(_)) => {}
            ("task_updated", Some(_)) if msg["patch"].is_object() => {}
            ("task_notification", Some(call)) => {
                call.task = Task::Over;
                self.forget_finished_calls();
            }
            _ => return Err(unseen),
        }
        Ok(())
    }

    pub(super) fn check(&mut self, msg: &Value, transport: &mut ClaudeTransport) -> Result<Progress, &'static str> {
        self.verify_event(msg)?;
        if msg["type"] == "system" && msg["subtype"] == "init" {
            if !self.tools(msg) {
                return Err(task_failure::TOOLS);
            }
            if matches!(self.step, Step::Tools) {
                self.step = Step::Result;
            }
        }
        if matches!(self.step, Step::Ready) {
            return Ok(Progress::Forward);
        }
        if msg["type"] == "stream_event"
            || msg["type"] == "assistant" && !(matches!(self.step, Step::Result)
                && msg["message"]["model"] == "<synthetic>"
                && msg["message"]["content"].as_array().is_some_and(|parts| {
                    matches!(parts.as_slice(), [part] if part["type"] == "text" && part["text"].is_string())
                }))
        {
            return Err("Claude Code produced unexpected output during the local tool check.");
        }
        if msg["type"] == "result" {
            if msg["startup_failure_reason"]
                .as_str()
                .is_some_and(|reason| !reason.trim().is_empty())
                && super::failure::startup_error(msg)
            {
                return Ok(Progress::StartupFailure);
            }
            if !matches!(self.step, Step::Result)
                || msg["session_id"] != self.id
                || msg["is_error"] != false
                || msg["subtype"] != "success"
                || msg["num_turns"] != 0
            {
                return Err(INCOMPLETE);
            }
            self.ask(transport, Step::Settings, "get_settings");
            return Ok(Progress::Checking);
        }
        if msg["type"] == "control_request" {
            return Err("Claude Code requested access during the read-only check.");
        }
        if msg["type"] != "control_response" {
            return Ok(Progress::Checking);
        }
        let response = &msg["response"];
        if response["request_id"] != self.request || response["subtype"] != "success" {
            return Err(task_failure::SETTINGS);
        }
        let body = &response["response"];
        match self.step {
            Step::Initialize => {
                self.initialize(body)?;
                self.ask(transport, Step::Rules, "list_permission_rules");
            }
            Step::Rules => {
                if !self.rules(&body["state"]) {
                    return Err(task_failure::TOOLS);
                }
                self.ask(transport, Step::Hooks, "get_hooks_listing");
            }
            Step::Hooks => {
                if body["hooks"] != json!([])
                    || body["policy"]["allDisabled"] != true
                    || body["safeMode"]["managedHooksStillApply"] != false
                {
                    return Err(task_failure::HOOKS);
                }
                self.ask(transport, Step::Servers, "mcp_status");
            }
            Step::Servers => {
                if body["mcpServers"] != json!([]) {
                    return Err(task_failure::SERVERS);
                }
                self.step = Step::Tools;
                transport.send_json(&user_message_line(&self.id, &new_uuid_v4(), None, &[], &[], "/cost"));
            }
            Step::Settings => {
                self.verify_settings(body)?;
                let catalog = self
                    .catalog
                    .take()
                    .ok_or("Claude Code did not supply a Model catalog.")?;
                self.step = Step::Ready;
                return Ok(Progress::Verified {
                    session_id: self.id.clone(),
                    effort: self.session.effort.clone(),
                    catalog,
                });
            }
            _ => return Err("Unexpected reply during the Claude Code read-only check."),
        }
        Ok(Progress::Checking)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::claude_thread_config;
    use super::super::transport::SpawnEnv;
    use super::*;
    use crate::claude::ClaudeHarness;
    use crate::harness::{Harness, HarnessEvent, HarnessLaunchOptions, TurnOutcome};
    use proptest::prelude::*;

    fn commands() -> Limited {
        let session = LimitedSession {
            system_copy: false,
            access: DelegateAccess::CommandsWithScratch,
            cwd: "/work".into(),
            model: "sonnet".into(),
            effort: "high".into(),
            collaborate: false,
            delegates: false,
        };
        Limited::new(
            session,
            "session".into(),
            "request".into(),
            json!({
                "disableAllHooks":true,
                "sandbox":{"enabled":true,"allowUnsandboxedCommands":false},
            }),
        )
    }

    #[test]
    fn a_delegate_with_commands_needs_live_isolation_evidence_even_after_initialization() {
        let mut limited = commands();
        let init = json!({
            "claude_code_version":"2.1.353", "current_permission_mode":"dontAsk",
            "commands":[], "session_state":"idle", "sandbox_enabled":true,
            "models":[{"value":"sonnet","supportsEffort":true,"supportedEffortLevels":["high"],"resolvedModel":"resolved"}]
        });
        for change in [
            json!({"sandbox_enabled":null}),
            json!({"sandbox_enabled":false}),
            json!({"claude_code_version":"2.1.352"}),
        ] {
            let mut bad = init.clone();
            bad.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
            assert_eq!(limited.initialize(&bad), Err(task_failure::SANDBOX));
        }
        limited.initialize(&init).unwrap();
        let settings = json!({
            "effective":limited.settings,
            "applied":{"outsideFileToolReadsBlocked":true, "model":"resolved", "effort":"high", "ultracode":false, "advisor":null}
        });
        limited.verify_settings(&settings).unwrap();
        for (key, value) in [
            ("/effective/sandbox/allowUnsandboxedCommands", json!(true)),
            ("/effective/sandbox/enabled", json!(false)),
            ("/applied/outsideFileToolReadsBlocked", json!(false)),
            ("/applied/outsideFileToolReadsBlocked", Value::Null),
        ] {
            let mut changed = settings.clone();
            *changed.pointer_mut(key).unwrap() = value;
            assert_eq!(limited.verify_settings(&changed), Err(task_failure::SANDBOX));
        }
        let mut changed = settings;
        changed["applied"]["sandboxEnabled"] = json!(false);
        assert_eq!(limited.verify_settings(&changed), Err(task_failure::SANDBOX));
        for event in ["init", "status"] {
            let message = json!({"type":"system","subtype":event,"sandbox_enabled":false});
            assert_eq!(limited.verify_event(&message), Err(task_failure::SANDBOX));
        }
        assert_eq!(
            limited.verify_event(&json!({"type":"system","subtype":"settings_changed"})),
            Err(task_failure::SETTINGS_CHANGED)
        );
    }

    fn working(access: DelegateAccess) -> ClaudeHarness {
        let options = HarnessLaunchOptions {
            thread_id: Some("child".into()),
            ..Default::default()
        };
        let mut harness = ClaudeHarness::spawn_with_options(&claude_thread_config(), options).unwrap();
        let env = SpawnEnv {
            clear: false,
            set: &[],
            remove: &[],
        };
        harness.transport = Some(ClaudeTransport::spawn("Claude", "/bin/cat", &[], env, None, None, None).unwrap());
        let mut limited = commands();
        limited.session.access = access;
        limited.step = Step::Ready;
        harness.limited = Some(limited);
        harness.thread_to_session.insert("child".into(), "session".into());
        harness.active_turn = Some((1, "child".into()));
        harness
    }

    fn starting() -> ClaudeHarness {
        let mut harness = working(DelegateAccess::FilesOnly);
        harness.active_turn = None;
        harness.thread_to_session.clear();
        harness.session_initialized = false;
        harness.pending_session = Some(crate::claude::PendingSessionSpawn {
            thread_id: "child".into(),
            turn: 1,
            cwd: "/work".into(),
            mcp_servers: Vec::new(),
        });
        let limited = harness.limited.as_mut().unwrap();
        limited.id = "local-id".into();
        limited.step = Step::Result;
        harness
    }

    #[test]
    fn an_incomplete_startup_error_cannot_pass_the_local_tool_check() {
        for (reason, detail) in [("worktree_unverified", "  "), ("", "unverified"), (" ", "unverified")] {
            let mut harness = starting();
            let mut events = Vec::new();
            harness.handle_message(
                json!({
                    "type":"result","subtype":"error_during_execution","is_error":true,
                    "num_turns":0, "startup_failure_reason":reason,"errors":[detail],
                }),
                &mut events,
            );
            assert!(harness.transport.is_none(), "{reason:?}");
            assert!(harness.pending_session.is_none());
            assert!(
                matches!(&events[..], [HarnessEvent::SessionFailed {failure, ..}, HarnessEvent::Exited]
                if failure.message == "Claude Code did not complete the local tool check." && failure.passing.is_none())
            );
        }
    }

    #[test]
    fn a_refusal_omits_the_local_session_id_even_if_the_result_names_another() {
        let mut harness = starting();
        let mut events = Vec::new();
        harness.handle_message(
            json!({
                "type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,
                "startup_failure_reason":"config_file_invalid","session_id":"result-id",
                "errors":["Invalid settings for local-id and result-id"],
            }),
            &mut events,
        );
        let [HarnessEvent::SessionFailed { failure, .. }] = &events[..] else {
            panic!("expected the startup refusal");
        };
        assert!(
            failure
                .message
                .contains("Invalid settings for [redacted] and [redacted]"),
            "{}",
            failure.message
        );
        assert!(harness.transport.is_none());
    }

    fn called(tool: &str, call: &str) -> Value {
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"role":"assistant","content":[
            {"type":"tool_use","id":call,"name":tool,"input":{}}]}})
    }

    fn command(call: &str) -> Value {
        called("Bash", call)
    }

    fn task(subtype: &str, call: &str, rest: &Value) -> Value {
        let mut message =
            json!({"type":"system","subtype":subtype,"task_id":format!("task-{call}"),"tool_use_id":call});
        message
            .as_object_mut()
            .unwrap()
            .extend(rest.as_object().unwrap().clone());
        message
    }

    fn started(call: &str) -> Value {
        let rest = json!({"description":"probe","is_backgrounded":false,"task_type":"local_bash"});
        task("task_started", call, &rest)
    }

    fn ended(call: &str, status: &str) -> Value {
        let rest = json!({"status":status,"output_file":"","summary":"probe","duration_ms":5019});
        task("task_notification", call, &rest)
    }

    fn progress(tool: &str, call: &str) -> Value {
        json!({"type":"tool_progress","tool_use_id":format!("{call}-heartbeat-0"),"tool_name":tool,
            "parent_tool_use_id":call,"elapsed_time_seconds":30,"heartbeat":true})
    }

    fn heartbeat(call: &str) -> Value {
        progress("Bash", call)
    }

    fn without_parent(mut message: Value, instead: Option<Value>) -> Value {
        match instead {
            Some(parent) => message["parent_tool_use_id"] = parent,
            None => drop(message.as_object_mut().unwrap().remove("parent_tool_use_id")),
        }
        message
    }

    fn returned(call: &str) -> Value {
        json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":call,"content":"ok","is_error":false}]}})
    }

    fn hear(harness: &mut ClaudeHarness, message: &Value) -> Result<(), (String, String)> {
        let mut events = Vec::new();
        harness.handle_message(message.clone(), &mut events);
        if !matches!(events.last(), Some(HarnessEvent::Exited)) {
            assert_eq!(harness.fault(), None);
            return Ok(());
        }
        assert!(harness.transport.is_none());
        let reason = events.into_iter().find_map(|event| match event {
            HarnessEvent::PromptFinished {
                outcome: TurnOutcome::Failed(failure),
                ..
            } => Some(failure.message),
            _ => None,
        });
        Err((reason.unwrap(), harness.fault().unwrap().to_owned()))
    }

    #[test]
    fn a_message_asks_no_command_to_move() {
        use crate::harness::Harness;
        let mut harness = working(DelegateAccess::CommandsWithScratch);
        harness.hurry_message();
        for message in [command("a"), started("a")] {
            assert_eq!(hear(&mut harness, &message), Ok(()));
        }
        assert!(harness.pending_controls.is_empty());
        harness.limited = None;
        assert_eq!(hear(&mut harness, &started("b")), Ok(()));
        assert!(!harness.pending_controls.is_empty());
    }

    #[test]
    fn long_commands_side_by_side_keep_the_session() {
        let mut harness = working(DelegateAccess::CommandsWithScratch);
        for message in [
            command("a"),
            command("b"),
            command("quick"),
            returned("quick"),
            started("b"),
            started("a"),
            heartbeat("a"),
            heartbeat("b"),
            ended("a", "completed"),
            heartbeat("a"),
            returned("a"),
            heartbeat("b"),
            returned("b"),
            task("task_updated", "b", &json!({"patch":{"status":"completed"}})),
            ended("b", "stopped"),
            json!({"type":"system","subtype":"background_tasks_changed","tasks":[]}),
        ] {
            assert_eq!(hear(&mut harness, &message), Ok(()), "{message}");
        }
        assert!(harness.limited.as_ref().unwrap().running.is_empty());
    }

    #[test]
    fn a_long_call_of_any_allowed_tool_keeps_the_session() {
        for tools in [DelegateAccess::FilesOnly, DelegateAccess::CommandsWithScratch] {
            let mut harness = working(tools);
            let allowed = allowed_tools(&harness.limited.as_ref().unwrap().session);
            for tool in allowed {
                assert_eq!(hear(&mut harness, &called(tool, tool)), Ok(()));
            }
            for tool in allowed {
                assert_eq!(hear(&mut harness, &progress(tool, tool)), Ok(()), "{tool}");
                assert_eq!(hear(&mut harness, &returned(tool)), Ok(()));
            }
            assert!(harness.limited.as_ref().unwrap().running.is_empty());
        }
    }

    #[test]
    fn progress_ends_the_session_unless_it_matches_a_call_the_session_is_waiting_for() {
        for tools in [DelegateAccess::FilesOnly, DelegateAccess::CommandsWithScratch] {
            for (before, message) in [
                (vec![], progress("Read", "a")),
                (vec![called("Read", "a")], progress("Read", "b")),
                (vec![called("Read", "a")], progress("Grep", "a")),
                (vec![called("Agent", "a")], progress("Agent", "a")),
                (vec![called("Read", "a"), returned("a")], progress("Read", "a")),
                (vec![called("Read", "a")], without_parent(progress("Read", "a"), None)),
                (
                    vec![called("Read", "a")],
                    without_parent(progress("Read", "a"), Some(Value::Null)),
                ),
            ] {
                let mut harness = working(tools);
                for before in before {
                    assert_eq!(hear(&mut harness, &before), Ok(()));
                }
                let (told, _) = hear(&mut harness, &message).expect_err(&message.to_string());
                assert_eq!(told, task_failure::HELPER, "{message}");
            }
        }
    }

    #[test]
    fn any_other_change_ends_the_session_and_is_named_in_the_failure_and_the_log() {
        let moved = json!({"patch":{"is_backgrounded":true}});
        let background = json!({"task_type":"local_bash","is_backgrounded":true});
        let widened = json!({"type":"system","subtype":"status","permissionMode":"bypassPermissions"});
        let from_helper = json!({"type":"assistant","parent_tool_use_id":"a","message":{"content":[]}});
        let mut other_tool = heartbeat("a");
        other_tool["tool_name"] = json!("Agent");
        let mut bad = vec![
            (heartbeat("unseen"), task_failure::HELPER),
            (other_tool, task_failure::HELPER),
            (task("task_started", "b", &background), task_failure::BACKGROUND),
            (task("task_updated", "a", &moved), task_failure::BACKGROUND),
            (task("task_updated", "a", &background), task_failure::BACKGROUND),
            (task("task_progress", "a", &background), task_failure::BACKGROUND),
            (task("task_notification", "a", &moved), task_failure::BACKGROUND),
            (task("task_updated", "a", &json!({})), task_failure::UNSEEN_WORK),
            (
                task("task_updated", "a", &json!({"patch":[]})),
                task_failure::UNSEEN_WORK,
            ),
            (started("read"), task_failure::UNSEEN_WORK),
            (started("unseen"), task_failure::UNSEEN_WORK),
            (started("a"), task_failure::UNSEEN_WORK),
            (heartbeat("returned"), task_failure::HELPER),
            (started("returned"), task_failure::UNSEEN_WORK),
            (started("over"), task_failure::UNSEEN_WORK),
            (ended("over", "completed"), task_failure::UNSEEN_WORK),
            (ended("unseen", "completed"), task_failure::UNSEEN_WORK),
            (ended("b", "completed"), task_failure::UNSEEN_WORK),
            (task("task_unknown", "a", &json!({})), task_failure::UNSEEN_WORK),
            (widened, task_failure::MODE_CHANGED),
            (from_helper, task_failure::HELPER),
        ];
        for kind in ["local_agent", "local_workflow", "remote_agent", "new_kind"] {
            let rest = json!({"task_type":kind,"is_backgrounded":false});
            bad.push((task("task_started", "b", &rest), task_failure::HELPER));
        }
        for (subtype, reason) in [
            ("settings_changed", task_failure::SETTINGS_CHANGED),
            ("tools_changed", task_failure::TOOLS_CHANGED),
            ("commands_changed", task_failure::TOOLS_CHANGED),
            ("mcp_servers_changed", task_failure::SERVERS_CHANGED),
        ] {
            bad.push((json!({"type":"system","subtype":subtype}), reason));
        }
        for (message, reason) in bad {
            let mut harness = working(DelegateAccess::CommandsWithScratch);
            for before in [
                command("a"),
                command("b"),
                called("Read", "read"),
                started("a"),
                command("returned"),
                started("returned"),
                returned("returned"),
                command("over"),
                started("over"),
                ended("over", "completed"),
            ] {
                assert_eq!(hear(&mut harness, &before), Ok(()));
            }
            let (told, logged) = hear(&mut harness, &message).expect_err(&message.to_string());
            assert_eq!(told, reason, "{message}");
            assert!(logged.ends_with(&message_name(&message)), "{message} {logged}");
            assert!(!logged.contains("task-") && !logged.contains("probe"), "{logged}");
        }
    }

    #[test]
    fn a_session_ends_when_background_work_is_running_or_cannot_be_read() {
        for tools in [DelegateAccess::FilesOnly, DelegateAccess::CommandsWithScratch] {
            for rest in [
                json!({"tasks":[{"task_id":"task-a","task_type":"local_bash"}]}),
                json!({"tasks":[{}]}),
                json!({"tasks":{}}),
                json!({"tasks":null}),
                json!({}),
            ] {
                let mut harness = working(tools);
                let message = task("background_tasks_changed", "a", &rest);
                let (told, logged) = hear(&mut harness, &message).expect_err(&message.to_string());
                assert_eq!(told, task_failure::BACKGROUND, "{message}");
                assert!(logged.ends_with("system background_tasks_changed"), "{logged}");
                assert!(!harness.has_background_work());
            }
        }
    }

    #[test]
    fn a_session_without_commands_accepts_no_task() {
        for message in [
            started("a"),
            ended("a", "completed"),
            task("task_updated", "a", &json!({"patch":{}})),
        ] {
            let mut harness = working(DelegateAccess::FilesOnly);
            assert_eq!(hear(&mut harness, &command("a")), Ok(()));
            let (told, _) = hear(&mut harness, &message).unwrap_err();
            assert_eq!(told, task_failure::UNSEEN_WORK, "{message}");
        }
        let mut harness = working(DelegateAccess::FilesOnly);
        assert_eq!(hear(&mut harness, &command("a")), Ok(()));
        assert_eq!(hear(&mut harness, &heartbeat("a")).unwrap_err().0, task_failure::HELPER);
    }

    #[test]
    fn what_a_session_remembers_is_bounded_and_dropped_when_the_turn_ends() {
        let mut limited = commands();
        for call in 0..MOST_RUNNING + 10 {
            limited.verify_event(&command(&call.to_string())).unwrap();
        }
        assert_eq!(limited.running.len(), MOST_RUNNING);
        limited.verify_event(&started("0")).unwrap();
        limited
            .verify_event(&json!({"type":"result","subtype":"success"}))
            .unwrap();
        assert!(limited.running.is_empty());
        assert_eq!(
            limited.verify_event(&ended("0", "completed")),
            Err(task_failure::UNSEEN_WORK)
        );
    }

    #[test]
    fn the_log_takes_only_plain_names_from_a_message() {
        for (message, name) in [
            (json!({"type":"system","subtype":"task_started"}), "system task_started"),
            (json!({"type":"assistant"}), "assistant"),
            (json!({"type":"system","subtype":"Private words"}), "system unknown"),
            (json!({"type":"system","subtype":"a".repeat(41)}), "system unknown"),
            (json!({"type":"system","subtype":null}), "system unknown"),
            (json!({"type":"system","subtype":""}), "system unknown"),
            (json!({"type":""}), "unknown"),
        ] {
            assert_eq!(message_name(&message), name);
        }
    }

    proptest! {
        #[test]
        fn a_message_about_work_passes_only_whole_and_while_that_work_goes_on(
            order in proptest::collection::vec((0_usize..3, 0_usize..7), 20..80),
            spoiled in any::<proptest::sample::Index>(),
            field in any::<proptest::sample::Index>(),
            value in proptest::sample::select(vec![
                None, Some(Value::Null), Some(json!("")), Some(json!(7)), Some(json!(true)), Some(json!("other")),
            ]),
        ) {
            const COMMAND: usize = 0;
            const STARTED: usize = 1;
            const ENDED: usize = 2;
            const RETURNED: usize = 3;
            const HEARTBEAT: usize = 4;
            let mut limited = commands();
            let mut seen = std::collections::HashSet::new();
            let mut messages = Vec::new();
            for (call, kind) in order {
                let had = |kind| seen.contains(&(call, kind));
                if kind == COMMAND && had(COMMAND) || kind == RETURNED && !had(COMMAND) {
                    continue;
                }
                let waiting = had(COMMAND) && !had(RETURNED);
                let passes = match kind {
                    COMMAND | RETURNED => true,
                    HEARTBEAT => waiting,
                    STARTED => waiting && !had(STARTED),
                    _ => had(STARTED) && !had(ENDED),
                };
                let id = call.to_string();
                let message = match kind {
                    COMMAND => command(&id),
                    STARTED => started(&id),
                    ENDED => ended(&id, "completed"),
                    RETURNED => returned(&id),
                    HEARTBEAT => heartbeat(&id),
                    5 => task("task_updated", &id, &json!({"patch":{"status":"completed"}})),
                    _ => task("task_progress", &id, &json!({})),
                };
                prop_assert_eq!(limited.verify_event(&message).is_ok(), passes, "{} after {:?}", message, messages);
                if passes {
                    seen.insert((call, kind));
                    messages.push(message);
                }
            }
            for call in 0..3 {
                let had = |kind| seen.contains(&(call, kind));
                let going = had(COMMAND) && !had(RETURNED) || had(STARTED) && !had(ENDED);
                prop_assert_eq!(limited.running.contains_key(&call.to_string()), going);
            }

            let tasks: Vec<_> = (0..messages.len()).filter(|at| messages[*at]["type"] == "system").collect();
            if tasks.is_empty() {
                return Ok(());
            }
            let at = *spoiled.get(&tasks);
            let mut message = messages[at].clone();
            let needed: &[&str] = match message["subtype"].as_str().unwrap() {
                "task_started" => &["task_id", "tool_use_id", "task_type", "is_backgrounded"],
                "task_updated" => &["task_id", "patch"],
                _ => &["task_id"],
            };
            let field = *field.get(needed);
            let known = field == "task_id" && message["subtype"] == "task_started";
            prop_assume!(!(known && value == Some(json!("other"))));
            match value {
                Some(value) => message[field] = value,
                None => drop(message.as_object_mut().unwrap().remove(field)),
            }
            let mut limited = commands();
            for before in &messages[..at] {
                prop_assert_eq!(limited.verify_event(before), Ok(()));
            }
            prop_assert!(limited.verify_event(&message).is_err(), "{}", message);
        }
    }
}

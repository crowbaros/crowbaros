use super::{
    ClaudeHarness, ClaudeTransport, HarnessEvent, TurnOutcome, new_uuid_v4, parse_initialize_catalog, user_message_line,
};
use crate::harness::{REVIEW_ACCESS, ReviewSession};
use serde_json::{Value, json};

pub(crate) fn supports_review(version: Option<&str>) -> bool {
    version
        .and_then(crate::version::parse_semver)
        .is_some_and(|v| v >= (2, 1, 345))
}

pub(super) fn restrict(args: &mut Vec<String>, session: &ReviewSession) {
    args.extend([
        "--restricted".into(),
        "--safe-mode".into(),
        "--strict-mcp-config".into(),
        "--disable-slash-commands".into(),
        "--settings".into(),
        r#"{"disableAllHooks":true}"#.into(),
        "--tools".into(),
        "Read,Glob,Grep".into(),
        "--permission-mode=dontAsk".into(),
        format!("--model={}", session.model),
        format!("--effort={}", session.effort),
    ]);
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

pub(super) struct Review {
    session: ReviewSession,
    id: String,
    request: String,
    resolved: String,
    catalog: Option<super::format::ParsedCatalog>,
    step: Step,
}

impl Review {
    pub(super) fn new(session: ReviewSession, id: String, request: String) -> Self {
        Self {
            session,
            id,
            request,
            resolved: String::new(),
            catalog: None,
            step: Step::Initialize,
        }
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
        if !supports_review(body["claude_code_version"].as_str())
            || body["current_permission_mode"] != "dontAsk"
            || body["commands"] != json!([])
            || body["session_state"] != "idle"
        {
            return Err("Claude Code did not confirm a restricted review session.");
        }
        let error = "Claude Code did not offer the review's Model and effort.";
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
        self.catalog = Some(parse_initialize_catalog(body));
        self.resolved = model["resolvedModel"]
            .as_str()
            .filter(|m| !m.is_empty())
            .ok_or(error)?
            .to_owned();
        Ok(())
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
            && [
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
                tools.len() == 3
                    && ["Glob", "Grep", "Read"]
                        .iter()
                        .all(|name| tools.iter().any(|t| t == name))
            })
    }

    fn check(&mut self, msg: &Value, transport: &mut ClaudeTransport) -> Result<(), &'static str> {
        if !msg["parent_tool_use_id"].is_null()
            || msg["type"] == "system"
                && (msg["subtype"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("task_") || s == "commands_changed")
                    || msg.get("permissionMode").is_some_and(|mode| mode != "dontAsk"))
        {
            return Err("Claude Code changed access or started a helper during the review.");
        }
        if msg["type"] == "system" && msg["subtype"] == "init" {
            if !self.tools(msg) {
                return Err("Claude Code did not confirm the review folder, Model and read-only tools.");
            }
            if matches!(self.step, Step::Tools) {
                self.step = Step::Result;
            }
            return Ok(());
        }
        if matches!(self.step, Step::Ready) {
            return Ok(());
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
            if !matches!(self.step, Step::Result)
                || msg["session_id"] != self.id
                || msg["is_error"] != false
                || msg["subtype"] != "success"
                || msg["num_turns"] != 0
            {
                return Err("Claude Code did not complete the local tool check.");
            }
            self.ask(transport, Step::Settings, "get_settings");
            return Ok(());
        }
        if msg["type"] == "control_request" {
            return Err("Claude Code requested access during the review check.");
        }
        if msg["type"] != "control_response" {
            return Ok(());
        }
        let response = &msg["response"];
        if response["request_id"] != self.request || response["subtype"] != "success" {
            return Err("Claude Code could not verify the review settings.");
        }
        let body = &response["response"];
        match self.step {
            Step::Initialize => {
                self.initialize(body)?;
                self.ask(transport, Step::Rules, "list_permission_rules");
            }
            Step::Rules => {
                if !self.rules(&body["state"]) {
                    return Err("Claude Code did not confirm the review folder and tool restrictions.");
                }
                self.ask(transport, Step::Hooks, "get_hooks_listing");
            }
            Step::Hooks => {
                if body["hooks"] != json!([])
                    || body["policy"]["allDisabled"] != true
                    || body["safeMode"]["managedHooksStillApply"] != false
                {
                    return Err("Claude Code did not confirm that hooks are disabled.");
                }
                self.ask(transport, Step::Servers, "mcp_status");
            }
            Step::Servers => {
                if body["mcpServers"] != json!([]) {
                    return Err("Claude Code did not confirm that tool servers are disabled.");
                }
                self.step = Step::Tools;
                transport.send_json(&user_message_line(&self.id, &new_uuid_v4(), None, &[], &[], "/cost"));
            }
            Step::Settings => {
                let applied = &body["applied"];
                if body["effective"] != json!({"disableAllHooks":true})
                    || body.get("errors").is_some_and(|e| e != &json!([]))
                    || applied["model"] != self.resolved
                    || applied["effort"] != self.session.effort
                    || applied["ultracode"] != false
                    || !applied.get("advisor").is_some_and(Value::is_null)
                {
                    return Err("Claude Code did not confirm the review's Model, effort and settings.");
                }
                self.step = Step::Ready;
            }
            _ => return Err("Unexpected reply during the Claude Code review check."),
        }
        Ok(())
    }
}

impl ClaudeHarness {
    pub(super) fn handle_review(&mut self, msg: &Value, events: &mut Vec<HarnessEvent>) -> bool {
        let (Some(review), Some(transport)) = (&mut self.review, &mut self.transport) else {
            return true;
        };
        let ready = matches!(review.step, Step::Ready);
        if let Err(message) = review.check(msg, transport) {
            if let Some(spawn) = self.pending_session.take() {
                events.push(HarnessEvent::SessionFailed {
                    thread_id: spawn.thread_id,
                    turn: spawn.turn,
                    message: message.into(),
                    no_models: false,
                });
            } else if let Some((turn, thread_id)) = self.active_turn.take() {
                events.push(HarnessEvent::PromptFinished {
                    thread_id,
                    turn,
                    outcome: TurnOutcome::Failed(message.into()),
                });
            }
            self.session_modes.clear();
            if let Some(transport) = self.transport.take() {
                self.depart(transport);
            }
            events.push(HarnessEvent::Exited);
            return true;
        }
        if ready {
            return false;
        }
        if matches!(review.step, Step::Ready)
            && let Some(spawn) = self.pending_session.take()
            && let Some(catalog) = review.catalog.take()
        {
            let session_id = review.id.clone();
            self.session_initialized = true;
            self.resuming_existing = false;
            self.session_current_effort
                .insert(session_id.clone(), review.session.effort.clone());
            self.session_ready(spawn.thread_id, session_id, false, catalog, REVIEW_ACCESS.id(), events);
        }
        true
    }
}

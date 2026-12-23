use super::{ClaudeTransport, new_uuid_v4, parse_initialize_catalog, user_message_line};
use crate::harness::{ReviewSession, review_failure};
use crowbar_protocol::lever::ReviewTools;
use serde_json::{Value, json};

pub(crate) fn supports_review(version: Option<&str>) -> bool {
    version
        .and_then(crate::version::parse_semver)
        .is_some_and(|v| v >= (2, 1, 345))
}

fn allowed_tools(session: &ReviewSession) -> &'static [&'static str] {
    if session.tools == Some(ReviewTools::CommandsWithScratch) {
        &["Read", "Glob", "Grep", "Bash"]
    } else {
        &["Read", "Glob", "Grep"]
    }
}

pub(super) fn restrict(args: &mut Vec<String>, session: &ReviewSession, settings: &Value) {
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

pub(super) enum Progress {
    Checking,
    Verified {
        session_id: String,
        effort: String,
        catalog: Box<crate::harness::ModelCatalog>,
    },
    Forward,
}

pub(super) struct Review {
    session: ReviewSession,
    settings: Value,
    id: String,
    request: String,
    resolved: String,
    catalog: Option<Box<crate::harness::ModelCatalog>>,
    step: Step,
}

impl Review {
    pub(super) fn new(session: ReviewSession, id: String, request: String, settings: Value) -> Self {
        Self {
            settings,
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
        if self.commands()
            && (body["sandbox_enabled"] != true
                || !super::sandbox::supported_version(body["claude_code_version"].as_str()))
        {
            return Err(review_failure::SANDBOX);
        }
        if !supports_review(body["claude_code_version"].as_str())
            || body["current_permission_mode"] != "dontAsk"
            || body["commands"] != json!([])
            || body["session_state"] != "idle"
        {
            return Err(review_failure::ACCESS);
        }
        let error = review_failure::MODEL;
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
        self.session.tools == Some(ReviewTools::CommandsWithScratch)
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
            return Err(review_failure::SANDBOX);
        }
        if body["effective"] != self.settings
            || body.get("errors").is_some_and(|e| e != &json!([]))
            || applied["model"] != self.resolved
            || applied["effort"] != self.session.effort
            || applied["ultracode"] != false
            || !applied.get("advisor").is_some_and(Value::is_null)
        {
            return Err(review_failure::SETTINGS);
        }
        Ok(())
    }

    fn verify_event(&self, msg: &Value) -> Result<(), &'static str> {
        if self.commands()
            && msg["type"] == "system"
            && msg.get("sandbox_enabled").is_some_and(|enabled| enabled != true)
        {
            return Err(review_failure::SANDBOX);
        }
        if !msg["parent_tool_use_id"].is_null()
            || msg["type"] == "system"
                && (msg["subtype"].as_str().is_some_and(|s| {
                    s.starts_with("task_")
                        || matches!(
                            s,
                            "commands_changed" | "settings_changed" | "tools_changed" | "mcp_servers_changed"
                        )
                }) || msg.get("permissionMode").is_some_and(|mode| mode != "dontAsk"))
        {
            return Err(review_failure::CHANGED);
        }
        Ok(())
    }

    pub(super) fn check(&mut self, msg: &Value, transport: &mut ClaudeTransport) -> Result<Progress, &'static str> {
        self.verify_event(msg)?;
        if msg["type"] == "system" && msg["subtype"] == "init" {
            if !self.tools(msg) {
                return Err(review_failure::TOOLS);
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
            if !matches!(self.step, Step::Result)
                || msg["session_id"] != self.id
                || msg["is_error"] != false
                || msg["subtype"] != "success"
                || msg["num_turns"] != 0
            {
                return Err("Claude Code did not complete the local tool check.");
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
            return Err(review_failure::SETTINGS);
        }
        let body = &response["response"];
        match self.step {
            Step::Initialize => {
                self.initialize(body)?;
                self.ask(transport, Step::Rules, "list_permission_rules");
            }
            Step::Rules => {
                if !self.rules(&body["state"]) {
                    return Err(review_failure::TOOLS);
                }
                self.ask(transport, Step::Hooks, "get_hooks_listing");
            }
            Step::Hooks => {
                if body["hooks"] != json!([])
                    || body["policy"]["allDisabled"] != true
                    || body["safeMode"]["managedHooksStillApply"] != false
                {
                    return Err(review_failure::HOOKS);
                }
                self.ask(transport, Step::Servers, "mcp_status");
            }
            Step::Servers => {
                if body["mcpServers"] != json!([]) {
                    return Err(review_failure::SERVERS);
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
    use super::*;

    fn commands() -> Review {
        let session = ReviewSession {
            tools: Some(ReviewTools::CommandsWithScratch),
            cwd: "/work".into(),
            model: "sonnet".into(),
            effort: "high".into(),
            collaborate: false,
        };
        Review::new(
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
    fn a_command_review_needs_live_isolation_evidence_even_after_initialization() {
        let mut review = commands();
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
            assert_eq!(review.initialize(&bad), Err(review_failure::SANDBOX));
        }
        review.initialize(&init).unwrap();
        let settings = json!({
            "effective":review.settings,
            "applied":{"outsideFileToolReadsBlocked":true, "model":"resolved", "effort":"high", "ultracode":false, "advisor":null}
        });
        review.verify_settings(&settings).unwrap();
        for (key, value) in [
            ("/effective/sandbox/allowUnsandboxedCommands", json!(true)),
            ("/effective/sandbox/enabled", json!(false)),
            ("/applied/outsideFileToolReadsBlocked", json!(false)),
            ("/applied/outsideFileToolReadsBlocked", Value::Null),
        ] {
            let mut changed = settings.clone();
            *changed.pointer_mut(key).unwrap() = value;
            assert_eq!(review.verify_settings(&changed), Err(review_failure::SANDBOX));
        }
        let mut changed = settings;
        changed["applied"]["sandboxEnabled"] = json!(false);
        assert_eq!(review.verify_settings(&changed), Err(review_failure::SANDBOX));
        for event in ["init", "status"] {
            let message = json!({"type":"system","subtype":event,"sandbox_enabled":false});
            assert_eq!(review.verify_event(&message), Err(review_failure::SANDBOX));
        }
        assert_eq!(
            review.verify_event(&json!({"type":"system","subtype":"settings_changed"})),
            Err(review_failure::CHANGED)
        );
    }
}

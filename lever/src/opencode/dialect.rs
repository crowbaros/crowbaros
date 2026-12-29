//! OpenCode's dialect of the Agent Client Protocol: the environment and
//! configuration it is started with, its agent names for Lever's modes, and
//! its own steering, child-session, and retry extensions.

use super::environment::configured_var;
use super::instructions::InstructionFile;
use super::permissions::OPENCODE_MCP_META_SESSION_KEY;
use super::{ASK_FIRST_AGENT, build_discovery_env, build_harness_env_with_mcp, person_settings, provider_name};
use crate::acp::{AcpDialect, ChildUpdateBody, ChildUpdateEnvelope, GenericAcpDialect};
use crate::harness::{HarnessConfig, HarnessLaunchOptions};
use crate::mcp::{self, McpServerSpec};
use agent_client_protocol_schema::v1::{
    ContentBlock, Implementation, ToolCall, ToolCallContent, ToolCallLocation, ToolCallStatus, ToolCallUpdateFields,
    ToolKind,
};
use crowbar_protocol::lever::FailureCause;
use serde_json::{Map, Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// OpenCode's own request that steers a message into a session's running prompt.
const OPENCODE_STEERING: &str = "_session/steering";

/// OpenCode's custom notification carrying child/subagent session updates.
const OPENCODE_CHILD_UPDATE: &str = "opencode/session/child_update";

/// What the person is told when the harness did not take a message into its
/// turn because the turn had ended as the message came.
const STEER_TOO_LATE: &str = "The Agent's turn ended before it took your message. Send it again.";

/// After this many consecutive `provider.transport` retry attempts (for
/// example `ECONNREFUSED` or offline DNS failures), Lever cancels the retry
/// loop and fails the turn with the transport error instead of letting the
/// harness retry indefinitely.
const MAX_TRANSPORT_RETRY_ATTEMPT: u64 = 3;

/// OpenCode's mode mapping: Lever mode ID -> OpenCode agent value, in display order.
const OPENCODE_MODES: [(&str, &str); 3] = [
    ("ask-first", ASK_FIRST_AGENT),
    ("full-access", "build"),
    ("plan", "plan"),
];

/// OpenCode ACP dialect: encapsulates all OpenCode-specific env vars,
/// agent-mode mapping, steering RPC, child-session notifications, subagent
/// launcher normalization, transport retry detection, and MCP session meta key.
#[derive(Default)]
pub(crate) struct OpenCodeAcpDialect {
    /// True when the harness's `initialize` response named itself `opencode`,
    /// gating OpenCode's legacy `task` subagent launcher heuristic and
    /// spawn-time MCP configuration.
    is_opencode_agent: bool,
    /// True when `prepare_spawn_env` injected Lever's `crowbar` MCP server
    /// into `OPENCODE_CONFIG_CONTENT` with `codemode: false`.
    has_config_mcp: std::sync::atomic::AtomicBool,
    instructions: std::sync::OnceLock<InstructionFile>,
}

impl OpenCodeAcpDialect {
    fn empty_shell_input(input: Option<&Value>, locations: &[ToolCallLocation]) -> bool {
        match input {
            Some(Value::Object(map)) if map.len() == 1 => {
                let Some(cwd) = map.get("cwd").and_then(Value::as_str) else {
                    return false;
                };
                matches!(locations, [loc] if loc.line.is_none() && loc.path == std::path::Path::new(cwd))
            }
            None => locations.is_empty(),
            Some(input) => {
                locations.is_empty() && (input.as_str() == Some("") || input.as_object().is_some_and(Map::is_empty))
            }
        }
    }

    fn extract_child_error(error: Option<&Value>) -> Option<String> {
        let val = error?;
        match val {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Object(map) => ["message", "error", "detail"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            _ => None,
        }
    }
}

impl AcpDialect for OpenCodeAcpDialect {
    fn terminal_helper(&self) -> &'static [&'static str] {
        &["opencode-pty", "daemon", "--runtime-dir"]
    }

    fn command_process(&self, name: Option<&str>, update: &Value) -> Option<u32> {
        let metadata = &update["rawOutput"]["metadata"];
        if name != Some("shell")
            || update["status"] != "completed"
            || metadata["status"] != "running"
            || metadata["shellID"].as_str().is_none_or(str::is_empty)
        {
            return None;
        }
        let pid = u32::try_from(metadata["pid"].as_u64()?).ok()?;
        (pid > 0).then_some(pid)
    }

    fn limited_tool(&self, update: &Value, expected: &str) -> bool {
        let meta = &update["_meta"];
        [
            &meta["toolName"],
            &meta["opencode/toolName"],
            &meta["opencode"]["toolName"],
        ]
        .iter()
        .all(|name| name.is_null() || *name == expected)
            && !self.is_launcher_placeholder_title(update["title"].as_str().unwrap_or_default().trim())
    }

    fn prepare_spawn_env(&self, config: &HarnessConfig, options: HarnessLaunchOptions) -> crate::acp::SpawnEnvResult {
        self.has_config_mcp.store(
            options
                .mcp_server
                .as_ref()
                .is_some_and(|s| s.name == mcp::MCP_SERVER_NAME),
            std::sync::atomic::Ordering::Relaxed,
        );
        let existing_config = configured_var(&config.env, "OPENCODE_CONFIG_CONTENT");
        let person = person_settings(&config.env);
        let instructions = options.thread_id.as_deref().filter(|_| !options.unsaved);
        let instructions = instructions.and_then(InstructionFile::path_for);
        if let Some(path) = &instructions {
            let _ = self.instructions.set(InstructionFile::at(path.clone()));
        }
        build_harness_env_with_mcp(
            &config.env,
            existing_config.as_deref(),
            &person,
            options.free_hosted_models,
            options.background_compaction,
            options.mcp_server.as_ref(),
            instructions.as_deref(),
        )
    }

    fn prepare_instructions(&mut self, text: Option<String>) -> Result<(), String> {
        match self.instructions.get_mut() {
            Some(file) => file.hold(text.as_deref()),
            None if text.is_none() => Ok(()),
            None => Err("Lever could not prepare a private file for OpenCode to read them from.".into()),
        }
    }

    fn folder_opened(&mut self, cwd: &str) {
        if let Some(file) = self.instructions.get_mut() {
            file.folder_opened(cwd);
        }
    }

    fn keeps_other_instructions(&self, cwd: &str, text: Option<&str>) -> bool {
        self.instructions.get().is_some_and(|file| file.differs_in(cwd, text))
    }

    fn prepare_discovery_env(&self, config: &HarnessConfig) -> crate::acp::SpawnEnvResult {
        build_discovery_env(config)
    }

    fn on_initialize(&mut self, agent: Option<&Implementation>) {
        self.is_opencode_agent = agent.is_some_and(|info| info.name.eq_ignore_ascii_case("opencode"));
    }

    fn initialize_client_meta(&self) -> Option<Map<String, Value>> {
        let mut client_meta = Map::new();
        client_meta.insert("opencode/child-session-updates".to_string(), json!(true));
        Some(client_meta)
    }

    fn mode_pairs(&self) -> &'static [(&'static str, &'static str)] {
        &OPENCODE_MODES
    }

    fn steering_method(&self) -> Option<&'static str> {
        Some(OPENCODE_STEERING)
    }

    /// Whether an `initialize` answer's `_meta` says the harness steers, as
    /// OpenCode 2.4.1 says it.
    fn steering_supported(&self, init_meta: Option<&Map<String, Value>>) -> bool {
        init_meta
            .and_then(|m| m.get("steering"))
            .and_then(|s| s.get("supported"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn parse_steer_response(&self, result: &Value) -> Result<(), String> {
        match result.get("outcome").and_then(Value::as_str) {
            Some("injected") => Ok(()),
            Some("promptRequired") => Err(STEER_TOO_LATE.to_string()),
            _ => Err("The Agent did not take your message into its turn. Send it again.".to_string()),
        }
    }

    fn child_update_notification_method(&self) -> Option<&'static str> {
        Some(OPENCODE_CHILD_UPDATE)
    }

    fn parse_child_update<'a>(&self, params: &'a Value) -> Option<ChildUpdateEnvelope<'a>> {
        let obj = params.as_object()?;
        let child_session_id = obj
            .get("childSessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        let root_session_id = obj.get("rootSessionId").and_then(Value::as_str);
        let parent_session_id = obj.get("parentSessionId").and_then(Value::as_str);
        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let body = match obj.get("type").and_then(Value::as_str) {
            Some("status") => {
                let state = match obj.get("status").and_then(Value::as_str) {
                    Some("created" | "running") => Some("working".to_string()),
                    Some("completed") => Some("done".to_string()),
                    Some("cancelled" | "canceled") => Some("stopped".to_string()),
                    Some("interrupted") => Some("interrupted".to_string()),
                    Some("failed") => Some("failed".to_string()),
                    _ => None,
                };
                let error = if state.as_deref() == Some("failed") {
                    Self::extract_child_error(obj.get("error"))
                } else {
                    None
                };
                ChildUpdateBody::Status {
                    created: obj.get("status").and_then(Value::as_str) == Some("created"),
                    state,
                    error,
                }
            }
            Some("update") => match obj.get("update") {
                Some(update) => ChildUpdateBody::Update(update),
                None => ChildUpdateBody::Ignored,
            },
            _ => ChildUpdateBody::Ignored,
        };
        Some(ChildUpdateEnvelope {
            child_session_id,
            root_session_id,
            parent_session_id,
            title,
            body,
        })
    }

    fn extract_child_meta(&self, val: &Value) -> Option<(String, Option<String>)> {
        let meta = val.get("_meta")?.get("opencode/child-session")?;
        let id = meta
            .get("id")
            .or_else(|| meta.get("sessionId"))
            .or_else(|| meta.get("childSessionId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())?;
        let title = meta
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Some((id.to_string(), title))
    }

    fn child_parent<'a>(&self, val: &'a Value) -> Option<&'a str> {
        let meta = val.get("_meta")?.get("opencode/child-session")?;
        meta.get("parentID")
            .or_else(|| meta.get("parentSessionId"))?
            .as_str()
            .filter(|id| !id.is_empty())
    }

    fn strip_child_title_prefix(&self, title: &str, child_title: Option<&str>) -> String {
        if let Some(prefix) = child_title.map(str::trim).filter(|s| !s.is_empty())
            && let Some(rest) = title.strip_prefix(prefix)
            && let Some(after_colon) = rest.strip_prefix(": ")
            && !after_colon.trim().is_empty()
        {
            return after_colon.to_string();
        }
        title.to_string()
    }

    fn is_subagent_tool(&self, title: &str, kind: ToolKind, raw_input: Option<&Value>, raw_update: &Value) -> bool {
        let named = |pointer: &str| {
            matches!(
                raw_update.pointer(pointer).and_then(Value::as_str),
                Some("subagent" | "task")
            )
        };
        if named("/_meta/opencode/toolName") || (self.is_opencode_agent && named("/_meta/toolName")) {
            return true;
        }
        let clean = title.trim();
        if clean.eq_ignore_ascii_case("subagent") {
            return true;
        }
        self.is_opencode_agent
            && clean.eq_ignore_ascii_case("task")
            && (kind == ToolKind::Think
                || raw_input.is_some_and(|v| {
                    v.get("prompt").is_some() && (v.get("agent").is_some() || v.get("subagent_type").is_some())
                }))
    }

    fn is_launcher_placeholder_title(&self, title: &str) -> bool {
        title.eq_ignore_ascii_case("subagent") || title.eq_ignore_ascii_case("task")
    }

    fn extract_subagent_call_fields(
        &self,
        raw_input: Option<&Value>,
        raw_output: Option<&Value>,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let non_empty = |v: Option<&Value>| {
            v.and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let title = raw_input.and_then(|v| non_empty(v.get("description")));
        let prompt = raw_input.and_then(|v| non_empty(v.get("prompt")));
        let child_sid = raw_output
            .and_then(|v| {
                non_empty(v.pointer("/metadata/sessionID"))
                    .or_else(|| non_empty(v.pointer("/metadata/sessionId")))
                    .or_else(|| non_empty(v.get("sessionID")))
                    .or_else(|| non_empty(v.get("sessionId")))
            })
            .or_else(|| {
                raw_input.and_then(|v| {
                    non_empty(v.get("sessionID"))
                        .or_else(|| non_empty(v.get("sessionId")))
                        .or_else(|| non_empty(v.get("session_id")))
                        .or_else(|| non_empty(v.get("task_id")))
                })
            });
        (title, prompt, child_sid)
    }

    fn extract_session_id_from_text(&self, text: &str) -> Option<String> {
        let idx = text.find("sessionID:")?;
        let rest = text[idx + "sessionID:".len()..].trim_start();
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .collect();
        (!id.is_empty()).then_some(id)
    }

    fn empty_call_limit(&self, call: &ToolCall) -> Option<(usize, &'static str)> {
        (self.is_opencode_agent
            && call.kind == ToolKind::Execute
            && call.status == ToolCallStatus::Pending
            && call.title == "shell"
            && call.name.as_deref().is_none_or(|name| name == "shell")
            && call.content.is_empty()
            && call.raw_output.is_none()
            && Self::empty_shell_input(call.raw_input.as_ref(), &call.locations))
        .then_some((
            64,
            "OpenCode didn’t finish preparing a command.\nToo many empty shell calls arrived in a row.",
        ))
    }

    fn empty_call_interrupted(&self, fields: &ToolCallUpdateFields) -> bool {
        const MESSAGE: &str = "Tool execution interrupted";
        self.is_opencode_agent
            && fields.status == Some(ToolCallStatus::Failed)
            && fields.kind == Some(ToolKind::Execute)
            && fields.title.as_deref() == Some("shell")
            && fields.name.as_deref().is_none_or(|name| name == "shell")
            && Self::empty_shell_input(
                fields.raw_input.as_ref(),
                fields.locations.as_deref().unwrap_or_default(),
            )
            && matches!(fields.content.as_deref(), Some([ToolCallContent::Content(c)])
                if matches!(&c.content, ContentBlock::Text(text) if text.text == MESSAGE))
            && fields
                .raw_output
                .as_ref()
                .is_some_and(|output| *output == json!({"metadata": {}, "error": MESSAGE}))
    }

    fn extract_transport_retry_failure(&self, raw_update: &Value) -> Option<String> {
        let retry = raw_update.get("_meta")?.get("opencode/retry")?;
        let attempt = retry.get("attempt")?.as_u64()?;
        if attempt < MAX_TRANSPORT_RETRY_ATTEMPT {
            return None;
        }
        let err = retry.get("error")?;
        if err.get("type").and_then(Value::as_str) != Some("provider.transport") {
            return None;
        }
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Could not reach the Model.");
        Some(msg.to_string())
    }

    fn failure_cause(&self, error: &Value) -> Option<FailureCause> {
        match error["data"]["errorName"].as_str() {
            Some("provider.transport") => Some(FailureCause::Unreachable),
            Some(
                "provider.quota"
                | "provider.free-limit"
                | "provider.go-limit"
                | "provider.budget-limit"
                | "provider.model-budget-limit"
                | "provider.chatgpt-limit"
                | "provider.chatgpt-workspace-limit",
            ) => Some(FailureCause::UsageLimit),
            Some("provider.rate-limit" | "provider.rate_limit") => Some(FailureCause::RateLimited),
            _ => GenericAcpDialect.failure_cause(error),
        }
    }

    fn usage_reset_at(&self, error: &Value, now: SystemTime) -> Option<i64> {
        if self.failure_cause(error) != Some(FailureCause::UsageLimit) {
            return None;
        }
        let ms = error["data"]["retryAfterMs"].as_u64().filter(|ms| *ms > 0)?;
        let due = now
            .checked_add(Duration::from_millis(ms))?
            .duration_since(UNIX_EPOCH)
            .ok()?;
        i64::try_from(due.as_nanos().div_ceil(1_000_000_000)).ok()
    }

    fn is_no_models_error(&self, err_val: &Value, message: &str) -> bool {
        if err_val
            .get("data")
            .and_then(|d| d.get("errorName"))
            .and_then(Value::as_str)
            == Some("CatalogNotReady")
        {
            return true;
        }
        message.to_ascii_lowercase().contains("no models are available")
    }

    fn provider_display_name(&self, provider_id: &str) -> String {
        provider_name(provider_id)
    }

    fn enrich_mcp_server(&self, spec: &McpServerSpec) -> McpServerSpec {
        let mut enriched = spec.clone();
        if !enriched.env.iter().any(|(k, _)| k == mcp::ENV_MCP_META_SESSION_KEY) {
            enriched.env.push((
                mcp::ENV_MCP_META_SESSION_KEY.to_string(),
                OPENCODE_MCP_META_SESSION_KEY.to_string(),
            ));
        }
        enriched
    }

    fn include_acp_mcp_server(&self, spec: &McpServerSpec) -> bool {
        !(self.is_opencode_agent
            && self.has_config_mcp.load(std::sync::atomic::Ordering::Relaxed)
            && spec.name == mcp::MCP_SERVER_NAME)
    }

    fn holds_prompt_during_subagent_request(&self) -> bool {
        true
    }
}

//! ACP dialect seam.
//!
//! Isolates harness-specific ACP extensions (such as OpenCode's
//! `OPENCODE_CONFIG_CONTENT`, `crowbar-ask-first` mode mapping,
//! `_session/steering`, `opencode/session/child_update`, child metadata, and
//! transport retry loop detection) behind a narrow trait so generic ACP v1
//! harnesses stay completely clean of OpenCode-specific logic.

use crate::harness::{HarnessConfig, HarnessLaunchOptions};
use crate::mcp::McpServerSpec;
use agent_client_protocol_schema::v1::{
    ElicitationAction, ElicitationSchema, Error as AcpError, ErrorCode, Implementation, PermissionOption, ToolCall,
    ToolCallUpdateFields, ToolKind,
};
use crowbar_protocol::lever::{FailureCause, RequestQuestion};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Generic ACP mode pass-through: Lever canonical mode IDs.
const GENERIC_MODES: [(&str, &str); 3] = [
    ("ask-first", "ask-first"),
    ("full-access", "full-access"),
    ("plan", "plan"),
];

/// Dialect-parsed body of a vendor child-session notification.
pub(crate) enum ChildUpdateBody<'a> {
    Status {
        created: bool,
        state: Option<String>,
        error: Option<String>,
    },
    Update(&'a Value),
    /// Notification recognized for child registration/metadata bookkeeping,
    /// carrying no status or session-update payload to emit.
    Ignored,
}

/// Dialect-parsed envelope of a vendor child-session notification.
pub(crate) struct ChildUpdateEnvelope<'a> {
    pub(crate) child_session_id: &'a str,
    pub(crate) root_session_id: Option<&'a str>,
    pub(crate) parent_session_id: Option<&'a str>,
    pub(crate) title: Option<&'a str>,
    pub(crate) body: ChildUpdateBody<'a>,
}

pub(crate) trait QuestionForms {
    fn is_question_tool(&self, update: &Value, known: bool) -> bool;
    fn questions(&self, schema: &ElicitationSchema) -> Option<Vec<RequestQuestion>>;
    /// Whether `message` is what the harness says of every form, which tells
    /// the person nothing about this one.
    fn generic_message(&self, message: &str) -> bool;
    fn answer(&self, questions: &[RequestQuestion], responses: &BTreeMap<String, String>) -> ElicitationAction;
}

pub(crate) struct Worker {
    pub(crate) session_id: String,
    pub(crate) title: String,
    pub(crate) prompt: String,
}

pub(crate) struct LeverCall<'a> {
    pub(crate) tool: &'a str,
    pub(crate) arguments: &'a Value,
    pub(crate) guarded: bool,
}

pub(crate) type ReadReports = Box<dyn FnOnce() -> BTreeMap<String, String> + Send>;

pub(crate) struct WorkerBatch {
    pub(crate) members: Vec<Worker>,
    pub(crate) reports: ReadReports,
}

pub(crate) type ReadLaunch = Box<dyn FnOnce() -> Option<WorkerBatch> + Send>;

pub(crate) trait WorkerLinks {
    fn launch(&mut self, update: &Value) -> Option<ReadLaunch>;
}

pub(crate) type SpawnEnvResult = Result<(Vec<(String, String)>, Vec<&'static str>), crate::harness::HarnessSpawnError>;

/// Per-harness ACP dialect hooks, handed to the ACP adapter by whoever starts it.
pub(crate) trait AcpDialect: Send + Sync {
    fn terminal_helper(&self) -> &'static [&'static str] {
        &[]
    }

    fn command_process(&self, _name: Option<&str>, _update: &Value) -> Option<u32> {
        None
    }

    fn limited_tool(&self, _update: &Value, _name: &str) -> bool {
        false
    }

    /// Builds `(env_set, env_remove)` for spawning the long-lived ACP child.
    fn prepare_spawn_env(&self, config: &HarnessConfig, options: HarnessLaunchOptions) -> SpawnEnvResult;

    /// Builds `(env_set, env_remove)` for a one-shot ACP discovery child.
    fn prepare_discovery_env(&self, config: &HarnessConfig) -> SpawnEnvResult {
        let env_set: Vec<(String, String)> = config.env.iter().filter(|(k, _)| k != "PWD").cloned().collect();
        Ok((env_set, vec!["PWD"]))
    }

    /// Records the agent identity reported in the ACP `initialize` response.
    fn on_initialize(&mut self, _agent: Option<&Implementation>) {}

    fn worker_links(&self, _session_id: &str) -> Option<Box<dyn WorkerLinks>> {
        None
    }

    fn worker_caller<'a>(&self, _call_id: &'a str) -> Option<&'a str> {
        None
    }

    /// Optional `_meta` map attached to `ClientCapabilities` in `initialize`.
    fn initialize_client_meta(&self) -> Option<Map<String, Value>> {
        None
    }

    /// Maps a harness mode value into Lever's canonical mode ID.
    fn lever_mode(&self, harness_value: &str) -> Option<&'static str> {
        self.mode_pairs()
            .iter()
            .find(|(_, value)| *value == harness_value)
            .map(|(id, _)| *id)
    }

    /// Maps Lever's canonical mode ID into the harness's config option value.
    fn harness_mode(&self, lever_id: &str) -> Option<&'static str> {
        self.mode_pairs()
            .iter()
            .find(|(id, _)| *id == lever_id)
            .map(|(_, value)| *value)
    }

    /// Ordered `(lever_id, harness_value)` pairs recognized by this dialect.
    fn mode_pairs(&self) -> &'static [(&'static str, &'static str)];

    fn bind_session_store(&mut self, _config: &HarnessConfig, _home: &std::path::Path) {}

    fn prepare_instructions(&mut self, _text: Option<String>) -> Result<(), String> {
        Ok(())
    }

    fn folder_opened(&mut self, _cwd: &str) {}

    fn keeps_other_instructions(&self, _cwd: &str, _text: Option<&str>) -> bool {
        false
    }

    fn session_store_key(&self) -> Option<&str> {
        None
    }

    fn requires_mode_confirmation(&self) -> bool {
        false
    }

    fn permission_command(&self, _fields: &ToolCallUpdateFields) -> Option<String> {
        None
    }

    fn permission_warning<'a>(&self, _option: &'a PermissionOption) -> Option<&'a str> {
        None
    }

    fn answers_in_full_access(&self) -> bool {
        false
    }

    /// See [`crate::harness::Harness::requires_session_token`].
    fn requires_session_token(&self) -> bool {
        false
    }

    /// See [`crate::harness::Harness::caller_not_named`].
    fn caller_not_named(&mut self) {}

    /// See [`crate::harness::Harness::callers_unknown`].
    fn callers_unknown(&self) -> Option<&'static str> {
        None
    }

    fn lever_call<'a>(&self, _update: &'a Value) -> Option<LeverCall<'a>> {
        None
    }

    fn rule_restricts(&self, _tool: &str) -> bool {
        false
    }

    fn generates_image(&self, _update: &Value) -> bool {
        false
    }

    fn tool_description(&self, _update: &Value) -> Option<(String, Option<String>)> {
        None
    }

    fn question_forms(&self) -> Option<&dyn QuestionForms> {
        None
    }

    fn steers_with_prompt(&self, _agent: Option<&Implementation>) -> bool {
        false
    }

    /// Custom JSON-RPC method used for active-turn steering, if any.
    fn steering_method(&self) -> Option<&'static str> {
        None
    }

    /// Whether the harness's `initialize` response `_meta` advertises steering.
    fn steering_supported(&self, _init_meta: Option<&Map<String, Value>>) -> bool {
        false
    }

    /// Parses the JSON-RPC result of a steering request.
    fn parse_steer_response(&self, _result: &Value) -> Result<(), String> {
        Err("The harness does not support steering into a running turn.".to_string())
    }

    /// Custom JSON-RPC notification method carrying child-session updates, if any.
    fn child_update_notification_method(&self) -> Option<&'static str> {
        None
    }

    /// Parses a dialect-specific child-session update notification payload.
    fn parse_child_update<'a>(&self, _params: &'a Value) -> Option<ChildUpdateEnvelope<'a>> {
        None
    }

    /// Extracts `(child_session_id, optional_title)` from vendor child-session `_meta`.
    fn extract_child_meta(&self, _val: &Value) -> Option<(String, Option<String>)> {
        None
    }

    fn child_parent<'a>(&self, _val: &'a Value) -> Option<&'a str> {
        None
    }

    /// Strips any dialect-specific `"<childTitle>: "` prefix from child act/request titles.
    fn strip_child_title_prefix(&self, title: &str, _child_title: Option<&str>) -> String {
        title.to_string()
    }

    /// Whether a tool call is this dialect's subagent wrapper launcher tool.
    fn is_subagent_tool(&self, _title: &str, _kind: ToolKind, _raw_input: Option<&Value>, _raw_update: &Value) -> bool {
        false
    }

    /// Whether a subagent launcher's fallback title is a generic placeholder
    /// (for example OpenCode's `"subagent"` or `"task"`).
    fn is_launcher_placeholder_title(&self, _title: &str) -> bool {
        false
    }

    /// Extracts `(title, prompt, child_session_id)` from a subagent launcher tool call.
    fn extract_subagent_call_fields(
        &self,
        _raw_input: Option<&Value>,
        _raw_output: Option<&Value>,
    ) -> (Option<String>, Option<String>, Option<String>) {
        (None, None, None)
    }

    /// Extracts a child session ID from a launcher's plain-text output when
    /// structured output metadata was omitted.
    fn extract_session_id_from_text(&self, _text: &str) -> Option<String> {
        None
    }

    fn empty_call_limit(&self, _call: &ToolCall) -> Option<(usize, &'static str)> {
        None
    }

    fn empty_call_interrupted(&self, _fields: &ToolCallUpdateFields) -> bool {
        false
    }

    /// Detects an endless provider transport retry loop from a raw update payload.
    fn extract_transport_retry_failure(&self, _raw_update: &Value) -> Option<String> {
        None
    }

    fn failure_cause(&self, error: &Value) -> Option<FailureCause> {
        (error["code"] == i32::from(ErrorCode::AuthRequired)).then_some(FailureCause::NotSignedIn)
    }

    fn usage_reset_at(&self, _error: &Value, _now: std::time::SystemTime) -> Option<i64> {
        None
    }

    fn failure_notice(&self, _text: &str) -> Option<FailureCause> {
        None
    }

    fn new_session_error_message(&self, error: AcpError) -> String {
        error.message
    }

    /// Whether a JSON-RPC error from `session/new` means the harness has no
    /// Models available (for example OpenCode's `CatalogNotReady` when free
    /// hosted Models are switched off and no provider is signed in).
    fn is_no_models_error(&self, _err_val: &Value, message: &str) -> bool {
        message.to_ascii_lowercase().contains("no models are available")
    }

    /// Display name for a provider prefix in an ungrouped `<provider>/<model>` ID.
    fn provider_display_name(&self, provider_id: &str) -> String {
        provider_id.to_string()
    }

    /// Optionally enriches Lever's [`McpServerSpec`] with dialect-specific env vars.
    fn enrich_mcp_server(&self, spec: &McpServerSpec) -> McpServerSpec {
        spec.clone()
    }

    /// Whether `spec` should be passed in ACP `session/new` / `session/load`
    /// `mcpServers`. Return `false` when the dialect already registered the
    /// server in spawn-time configuration and ACP `mcpServers` would overwrite
    /// dialect-specific flags (such as OpenCode's `codemode: false`).
    fn include_acp_mcp_server(&self, _spec: &McpServerSpec) -> bool {
        true
    }

    /// Whether sending a parent prompt while a subagent has a waiting request
    /// strands that request.
    fn holds_prompt_during_subagent_request(&self) -> bool {
        false
    }
}

/// Pure ACP v1 dialect with no vendor extensions.
pub(crate) struct GenericAcpDialect;

impl AcpDialect for GenericAcpDialect {
    fn prepare_spawn_env(&self, config: &HarnessConfig, _options: HarnessLaunchOptions) -> SpawnEnvResult {
        Ok((config.env.clone(), Vec::new()))
    }

    fn mode_pairs(&self) -> &'static [(&'static str, &'static str)] {
        &GENERIC_MODES
    }
}

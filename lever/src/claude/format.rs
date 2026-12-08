//! Normalization and formatting between Claude Code `stream-json` frames
//! and Lever's harness-agnostic domain model (ADR 0064).

use crate::actions::ActionPermission;
use crate::harness::{EffortOption, HarnessCommand, ModelCatalog, ModelOption};
use crate::mcp;
use crowbar_ipc::protocol::{RequestQuestion, RequestQuestionOption};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Canonical Lever modes offered by Claude Code, in UI order.
pub(crate) const CLAUDE_MODES: [&str; 5] = ["ask-first", "accept-edits", "auto", "plan", "full-access"];

/// Translates a Lever canonical mode ID to Claude Code's `permissionMode`.
pub(crate) fn to_claude_mode(lever_mode: &str) -> Option<&'static str> {
    match lever_mode {
        "ask-first" => Some("default"),
        "accept-edits" => Some("acceptEdits"),
        "auto" => Some("auto"),
        "plan" => Some("plan"),
        "full-access" => Some("bypassPermissions"),
        _ => None,
    }
}

/// Translates Claude Code's `permissionMode` to a Lever canonical mode ID.
pub(crate) fn from_claude_mode(raw: &str) -> Option<&'static str> {
    match raw {
        "default" | "manual" => Some("ask-first"),
        "acceptEdits" => Some("accept-edits"),
        "auto" => Some("auto"),
        "plan" => Some("plan"),
        "bypassPermissions" => Some("full-access"),
        _ => None,
    }
}

/// Sanitizes an optional sign-in identifier (trimmed, control-char free, bounded).
pub(crate) fn sanitize_account_label(raw: &str) -> Option<String> {
    let cleaned: String = raw.trim().chars().filter(|c| !c.is_control()).take(256).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Determines whether Claude Code's `initialize.account` object represents a
/// usable sign-in / credential, and extracts `signed_in_as` when available.
pub(crate) fn parse_account_auth(account: &Value) -> (bool, Option<String>) {
    let str_field = |key: &str| {
        account
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let email = str_field("email")
        .or_else(|| str_field("emailAddress"))
        .and_then(sanitize_account_label);
    let provider = str_field("apiProvider");
    let token_source = str_field("tokenSource");
    let api_key_source = str_field("apiKeySource");
    let subscription = str_field("subscriptionType");

    let authenticated = provider.is_some_and(|p| p != "firstParty")
        || token_source.is_some_and(|t| t != "none")
        || api_key_source.is_some_and(|k| k != "none")
        || email.is_some()
        || subscription.is_some();
    (authenticated, email)
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedCatalog {
    pub(crate) catalog: ModelCatalog,
    pub(crate) efforts: HashMap<String, Vec<EffortOption>>,
}

pub(crate) fn effort_label(id: &str) -> String {
    match id {
        "low" => "Low".to_string(),
        "medium" => "Medium".to_string(),
        "high" => "High".to_string(),
        "xhigh" => "Extra high".to_string(),
        "max" => "Max".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}

/// The name with its version where Claude Code's description of a Model
/// begins with it, as `Opus 5.5 · Best for…` does for `Opus`.
fn versioned_name(name: &str, description: &str) -> Option<String> {
    let lead = description.split('\u{b7}').next()?.trim();
    let version = lead.strip_prefix(name)?.strip_prefix(' ')?;
    (version.starts_with(|c: char| c.is_ascii_digit()) && version.len() <= 16 && !version.contains(char::is_whitespace))
        .then(|| lead.to_string())
}

/// Extracts Lever's [`ModelCatalog`], per-model [`EffortOption`]s, and alias map
/// from Claude Code's `initialize` response payload.
pub(crate) fn parse_initialize_catalog(init: &Value) -> ParsedCatalog {
    let mut models = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut efforts = HashMap::new();

    if let Some(items) = init.get("models").and_then(Value::as_array) {
        for item in items {
            let Some(id) = item
                .get("value")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !seen_ids.insert(id.to_string()) {
                continue;
            }
            let name = item
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_string();
            let name = item
                .get("description")
                .and_then(Value::as_str)
                .and_then(|desc| versioned_name(&name, desc))
                .unwrap_or(name);
            let supports_effort = item.get("supportsEffort").and_then(Value::as_bool).unwrap_or(false);
            if supports_effort && let Some(levels) = item.get("supportedEffortLevels").and_then(Value::as_array) {
                let mut opts = Vec::new();
                let mut seen_efforts = HashSet::new();
                for level in levels {
                    let Some(eid) = level.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    if seen_efforts.insert(eid.to_string()) {
                        opts.push(EffortOption {
                            id: eid.to_string(),
                            name: effort_label(eid),
                        });
                    }
                }
                if !opts.is_empty() {
                    efforts.insert(id.to_string(), opts);
                }
            }
            models.push(ModelOption {
                id: id.to_string(),
                name,
                provider: Some(("anthropic".to_string(), "Anthropic".to_string())),
            });
        }
    }

    let default_model = models.first().map(|m| m.id.clone());
    let catalog = ModelCatalog {
        supported: true,
        models,
        default_model,
        modes: CLAUDE_MODES.iter().map(|m| (*m).to_string()).collect(),
    };
    ParsedCatalog { catalog, efforts }
}

/// Extracts slash commands reported in Claude Code's `initialize` response.
pub(crate) fn parse_initialize_commands(init: &Value) -> Vec<HarnessCommand> {
    let mut commands = Vec::new();
    let mut seen = HashSet::new();
    let Some(items) = init.get("commands").and_then(Value::as_array) else {
        return commands;
    };
    for item in items {
        let Some(raw_name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let name = raw_name.trim().trim_start_matches('/').to_string();
        if name.is_empty() || !seen.insert(name.clone()) {
            continue;
        }
        let description = item
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let hint = item
            .get("argumentHint")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        commands.push(HarnessCommand {
            name,
            description,
            hint,
        });
    }
    commands
}

/// Extracts the bare CrowbarOS MCP tool name when `raw` names a tool on
/// Lever's registered `crowbar` MCP server (`mcp__crowbar__<name>`).
pub(crate) fn crowbar_mcp_tool_name(raw: &str) -> Option<&str> {
    raw.strip_prefix("mcp__crowbar__").filter(|s| !s.is_empty())
}

/// Normalizes a Claude Code tool name so internal `mcp__` prefixes never cross
/// Lever's wire protocol and Crowbar Share/input matchers recognize `crowbar_*`.
pub(crate) fn normalize_tool_name(raw: &str) -> String {
    if let Some(tool) = crowbar_mcp_tool_name(raw) {
        return format!("{}_{}", mcp::MCP_SERVER_NAME, tool);
    }
    if let Some(rest) = raw.strip_prefix("mcp__") {
        return format!("mcp_{}", rest.replace("__", "_"));
    }
    raw.to_string()
}

/// Returns `true` when `mcp__crowbar__<tool>` is read-only or guarded by
/// Fulcrum / root elevation so Claude Code should never prompt a second time.
pub(crate) fn should_auto_allow_crowbar_mcp(tool: &str, action_permissions: &[ActionPermission]) -> bool {
    if matches!(
        tool,
        mcp::TOOL_RUN_AS_ROOT
            | mcp::TOOL_RUN_AS_ROOT_IN_ORDER
            | mcp::TOOL_DESKTOP_CONTEXT
            | mcp::TOOL_READ_CLIPBOARD
            | mcp::TOOL_READ_SELECTION
            | mcp::TOOL_CAPTURE_WINDOW
            | mcp::TOOL_CAPTURE_DISPLAY
            | mcp::TOOL_CAPTURE
            | mcp::TOOL_READ_TREE
            | mcp::TOOL_CLICK
            | mcp::TOOL_DOUBLE_CLICK
            | mcp::TOOL_DRAG
            | mcp::TOOL_SCROLL
            | mcp::TOOL_TYPE
            | mcp::TOOL_KEY
            | mcp::TOOL_WAIT
            | mcp::TOOL_ZOOM
            | mcp::TOOL_READ_TERMINAL
            | mcp::TOOL_LIST_WAITS
            | mcp::TOOL_END_WAIT
    ) {
        return true;
    }
    if matches!(tool, mcp::TOOL_MAKE_PROJECT | mcp::TOOL_SET_WAIT) {
        return false;
    }
    action_permissions
        .iter()
        .find(|perm| perm.tool_name == tool)
        .is_some_and(|perm| perm.needs_root || !perm.mutates)
}

#[derive(Debug, Clone)]
pub(crate) struct FormattedTool {
    pub(crate) kind: &'static str,
    pub(crate) title: String,
    pub(crate) detail: Option<String>,
    pub(crate) path: Option<String>,
}

fn input_str<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

fn bounded_single_line(s: &str, max_chars: usize) -> String {
    let first = s.lines().next().unwrap_or("").trim();
    let count = first.chars().count();
    if count <= max_chars {
        return first.to_string();
    }
    let truncated: String = first.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{truncated}…")
}

/// Converts a Claude Code tool call into Lever's canonical act/request fields.
pub(crate) fn format_tool_call(
    raw_tool_name: &str,
    input: &Value,
    home: &Path,
    display_name: Option<&str>,
) -> FormattedTool {
    if let Some(tool) = crowbar_mcp_tool_name(raw_tool_name) {
        let title = format!("{}_{}", mcp::MCP_SERVER_NAME, tool);
        let kind = if matches!(
            tool,
            mcp::TOOL_DESKTOP_CONTEXT
                | mcp::TOOL_READ_CLIPBOARD
                | mcp::TOOL_READ_SELECTION
                | mcp::TOOL_CAPTURE_WINDOW
                | mcp::TOOL_CAPTURE_DISPLAY
                | mcp::TOOL_CAPTURE
                | mcp::TOOL_READ_TERMINAL
                | mcp::TOOL_READ_TREE
                | mcp::TOOL_LIST_WAITS
        ) {
            "read"
        } else {
            "other"
        };
        let detail = if tool == mcp::TOOL_MAKE_PROJECT {
            mcp::format_make_project_detail(input, home)
        } else {
            crowbar_tool_detail(input)
        };
        return FormattedTool {
            kind,
            title,
            detail,
            path: None,
        };
    }

    match raw_tool_name {
        "Bash" => {
            let cmd = input_str(input, &["command"]).map(str::to_string);
            let desc = input_str(input, &["description"]).map(|s| bounded_single_line(s, 140));
            let title = desc
                .or_else(|| cmd.as_deref().map(|c| bounded_single_line(c, 140)))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Run command".to_string());
            let detail = cmd.map(|c| crate::acp::format::truncate_detail_lines(c.trim_end()));
            FormattedTool {
                kind: "command",
                title,
                detail,
                path: None,
            }
        }
        "Edit" => {
            let path = input_str(input, &["file_path", "path", "filePath"]).map(str::to_string);
            let old = input
                .get("old_string")
                .or_else(|| input.get("oldString"))
                .and_then(Value::as_str);
            let new = input
                .get("new_string")
                .or_else(|| input.get("newString"))
                .and_then(Value::as_str);
            let detail = new.map(|n| crate::acp::format::line_diff(old, n));
            let title = path.clone().unwrap_or_else(|| "Edit file".to_string());
            FormattedTool {
                kind: "edit",
                title,
                detail,
                path,
            }
        }
        "MultiEdit" => {
            let path = input_str(input, &["file_path", "path", "filePath"]).map(str::to_string);
            let mut hunks = Vec::new();
            if let Some(edits) = input.get("edits").and_then(Value::as_array) {
                for edit in edits {
                    let old = edit
                        .get("old_string")
                        .or_else(|| edit.get("oldString"))
                        .and_then(Value::as_str);
                    if let Some(new) = edit
                        .get("new_string")
                        .or_else(|| edit.get("newString"))
                        .and_then(Value::as_str)
                    {
                        hunks.push(crate::acp::format::line_diff(old, new));
                    }
                }
            }
            let detail = (!hunks.is_empty()).then(|| crate::acp::format::truncate_detail_lines(&hunks.join("\n")));
            let title = path.clone().unwrap_or_else(|| "Edit file".to_string());
            FormattedTool {
                kind: "edit",
                title,
                detail,
                path,
            }
        }
        "Write" => {
            let path = input_str(input, &["file_path", "path", "filePath"]).map(str::to_string);
            let content = input.get("content").and_then(Value::as_str);
            let detail = content.map(|c| crate::acp::format::line_diff(None, c));
            let title = path.clone().unwrap_or_else(|| "Write file".to_string());
            FormattedTool {
                kind: "edit",
                title,
                detail,
                path,
            }
        }
        "NotebookEdit" => {
            let path = input_str(input, &["notebook_path", "path", "file_path"]).map(str::to_string);
            let source = input.get("new_source").and_then(Value::as_str);
            let detail = source.map(|s| crate::acp::format::line_diff(None, s));
            let title = path.clone().unwrap_or_else(|| "Edit notebook".to_string());
            FormattedTool {
                kind: "edit",
                title,
                detail,
                path,
            }
        }
        "Read" => {
            let path = input_str(input, &["file_path", "path", "filePath"]).map(str::to_string);
            let title = path.clone().unwrap_or_else(|| "Read file".to_string());
            FormattedTool {
                kind: "read",
                title,
                detail: None,
                path,
            }
        }
        "Glob" => {
            let pattern = input_str(input, &["pattern"]);
            let path = input_str(input, &["path"]).map(str::to_string);
            let title = pattern
                .map(|p| format!("Glob {p}"))
                .unwrap_or_else(|| "Search files".to_string());
            FormattedTool {
                kind: "search",
                title,
                detail: pattern.map(str::to_string),
                path,
            }
        }
        "Grep" => {
            let pattern = input_str(input, &["pattern"]);
            let path = input_str(input, &["path"]).map(str::to_string);
            let title = pattern
                .map(|p| format!("Grep {p}"))
                .unwrap_or_else(|| "Search contents".to_string());
            FormattedTool {
                kind: "search",
                title,
                detail: pattern.map(str::to_string),
                path,
            }
        }
        "WebFetch" => {
            let url = input_str(input, &["url"]);
            let title = url.unwrap_or("Fetch URL").to_string();
            FormattedTool {
                kind: "fetch",
                title,
                detail: url.map(str::to_string),
                path: None,
            }
        }
        "WebSearch" => {
            let query = input_str(input, &["query"]);
            let title = query.unwrap_or("Web search").to_string();
            FormattedTool {
                kind: "search",
                title,
                detail: query.map(str::to_string),
                path: None,
            }
        }
        _ => {
            let clean_display = display_name
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.contains("mcp__"))
                .map(str::to_string);
            let title = clean_display.unwrap_or_else(|| normalize_tool_name(raw_tool_name));
            FormattedTool {
                kind: "other",
                title,
                detail: crowbar_tool_detail(input),
                path: input_str(input, &["file_path", "path", "filePath"]).map(str::to_string),
            }
        }
    }
}

/// A tool call as the request that asks the person about it shows it: as
/// [`format_tool_call`] has it, but with an OS action's whole input.
pub(crate) fn format_permission_request(
    raw_tool_name: &str,
    input: &Value,
    home: &Path,
    display_name: Option<&str>,
) -> FormattedTool {
    let mut formatted = format_tool_call(raw_tool_name, input, home, display_name);
    if let Some(detail) = crowbar_mcp_tool_name(raw_tool_name).and_then(|tool| mcp::os_action_input_detail(tool, input))
    {
        formatted.detail = Some(detail);
    }
    formatted
}

fn crowbar_tool_detail(input: &Value) -> Option<String> {
    if let Some(direct) = input_str(input, &["command", "path", "file_path", "url", "query", "code"]) {
        let cleaned = crate::fulcrum::strip_share_fences(direct);
        let trimmed = cleaned.trim_end();
        return (!trimmed.is_empty()).then(|| crate::acp::format::truncate_detail_lines(trimmed));
    }
    let obj = input.as_object()?;
    if obj.is_empty() {
        return None;
    }
    let rendered = serde_json::to_string_pretty(input).ok()?;
    let cleaned = crate::fulcrum::strip_share_fences(&rendered);
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| crate::acp::format::truncate_detail_lines(trimmed))
}

/// Extracts sanitized output detail from a Claude Code `tool_result` block
/// without leaking Share contents or internal IDs.
pub(crate) fn format_tool_result_detail(title: &str, content: Option<&Value>, is_error: bool) -> Option<String> {
    if crate::fulcrum::share_tool_kind(title).is_some() {
        return None;
    }
    let raw = match content? {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            let mut parts = Vec::new();
            for block in blocks {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = block.get("text").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    parts.push(text.to_string());
                }
            }
            parts.join("\n")
        }
        _ => return None,
    };
    let stripped = crate::fulcrum::strip_share_fences(&raw);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Keep non-error details bounded so massive file reads/outputs don't bloat SQLite,
    // while preserving error explanations.
    let bounded = if !is_error && trimmed.len() > 16 * 1024 {
        let prefix: String = trimmed.chars().take(4096).collect();
        format!("{prefix}\n…")
    } else {
        trimmed.to_string()
    };
    Some(crate::acp::format::truncate_detail_lines(&bounded))
}

/// Parsed structure for an inbound Claude Code `AskUserQuestion` request.
#[derive(Debug, Clone)]
pub(crate) struct ParsedQuestionRequest {
    pub(crate) title: String,
    pub(crate) detail: Option<String>,
    pub(crate) answers: Vec<(String, String)>,
    pub(crate) questions: Vec<RequestQuestion>,
    /// Verbatim question key strings from Claude Code's `input.questions[i].question`.
    pub(crate) raw_question_keys: Vec<String>,
}

pub(crate) fn parse_ask_user_question(input: &Value) -> ParsedQuestionRequest {
    let mut questions = Vec::new();
    let mut raw_question_keys = Vec::new();
    if let Some(items) = input.get("questions").and_then(Value::as_array) {
        for (i, item) in items.iter().enumerate() {
            let Some(raw_prompt) = item.get("question").and_then(Value::as_str) else {
                continue;
            };
            let prompt = raw_prompt.trim().to_string();
            if prompt.is_empty() {
                continue;
            }
            let header = item
                .get("header")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let multi_select = item.get("multiSelect").and_then(Value::as_bool).unwrap_or(false);
            let mut options = Vec::new();
            if let Some(raw_opts) = item.get("options").and_then(Value::as_array) {
                for (j, opt) in raw_opts.iter().enumerate() {
                    let Some(label) = opt
                        .get("label")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let description = opt
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    let preview = opt
                        .get("preview")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    options.push(RequestQuestionOption {
                        id: format!("option-{}", j + 1),
                        label: label.to_string(),
                        description,
                        preview,
                    });
                }
            }
            questions.push(RequestQuestion {
                id: format!("q-{}", i + 1),
                header,
                prompt,
                multi_select,
                options,
            });
            raw_question_keys.push(raw_prompt.to_string());
        }
    }

    let title = questions
        .first()
        .map(|q| q.prompt.clone())
        .unwrap_or_else(|| "Question".to_string());

    let detail = if questions.is_empty() {
        None
    } else {
        let mut lines = Vec::new();
        for q in &questions {
            if let Some(ref h) = q.header {
                lines.push(format!("{h}: {}", q.prompt));
            } else {
                lines.push(q.prompt.clone());
            }
            for opt in &q.options {
                match &opt.description {
                    Some(desc) => lines.push(format!("  • {} — {desc}", opt.label)),
                    None => lines.push(format!("  • {}", opt.label)),
                }
            }
        }
        Some(lines.join("\n"))
    };

    let mut answers = Vec::new();
    if questions.len() == 1 && !questions[0].multi_select && !questions[0].options.is_empty() {
        for opt in &questions[0].options {
            answers.push((opt.id.clone(), opt.label.clone()));
        }
    }
    answers.push(("no".to_string(), "Skip".to_string()));

    ParsedQuestionRequest {
        title,
        detail,
        answers,
        questions,
        raw_question_keys,
    }
}

/// Resolves a single-choice button answer (`option-1`) into Claude Code's
/// `{ "<question>": "<label>" }` answers map.
pub(crate) fn single_choice_answers_map(
    questions: &[RequestQuestion],
    raw_keys: &[String],
    answer_id: &str,
) -> Option<Map<String, Value>> {
    if questions.len() != 1 || questions[0].multi_select {
        return None;
    }
    let opt = questions[0].options.iter().find(|o| o.id == answer_id)?;
    let key = raw_keys.first().unwrap_or(&questions[0].prompt).clone();
    let mut map = Map::new();
    map.insert(key, Value::String(opt.label.clone()));
    Some(map)
}

/// Resolves structured `responses` (keyed by Lever question ID `q-1..`) into
/// Claude Code's `{ "<question>": "<answer text>" }` answers map.
pub(crate) fn structured_question_answers_map(
    questions: &[RequestQuestion],
    raw_keys: &[String],
    responses: &BTreeMap<String, String>,
) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    for (idx, q) in questions.iter().enumerate() {
        let raw_val = responses.get(&q.id)?.trim();
        if raw_val.is_empty() {
            return None;
        }
        let resolved = if let Some(opt) = q.options.iter().find(|o| o.id == raw_val) {
            opt.label.clone()
        } else if q.multi_select && raw_val.contains(',') {
            let parts: Vec<&str> = raw_val.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
            if !parts.is_empty()
                && parts
                    .iter()
                    .all(|p| q.options.iter().any(|o| o.id == *p || o.label == *p))
            {
                parts
                    .iter()
                    .filter_map(|p| {
                        q.options
                            .iter()
                            .find(|o| o.id == *p || o.label == *p)
                            .map(|o| o.label.clone())
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                raw_val.to_string()
            }
        } else {
            raw_val.to_string()
        };
        let key = raw_keys.get(idx).unwrap_or(&q.prompt).clone();
        out.insert(key, Value::String(resolved));
    }
    Some(out)
}

/// Extracts a clean plan title + body from `ExitPlanMode` input, confined
/// disk reads inside `plans_dir`, or successfully written tracked plan files.
pub(crate) fn format_exit_plan_mode(
    input: &Value,
    plans_dir: &Path,
    tracked_plan_files: &HashMap<String, String>,
    blocked_path: Option<&str>,
) -> (String, Option<String>) {
    let direct = input
        .get("plan")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let plan_path = input_str(input, &["planFilePath", "plan_file_path", "filePath", "file_path"]).or(blocked_path);
    let from_disk = || {
        let path = plan_path?;
        let p = Path::new(path);
        if !p.is_absolute() {
            return None;
        }
        let meta = std::fs::symlink_metadata(p).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > 256 * 1024 {
            return None;
        }
        let canon_plans = std::fs::canonicalize(plans_dir).ok()?;
        let canon_file = std::fs::canonicalize(p).ok()?;
        if !canon_file.starts_with(&canon_plans) || canon_file == canon_plans {
            return None;
        }
        let text = std::fs::read_to_string(&canon_file).ok()?;
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let from_tracked = || {
        plan_path.and_then(|p| {
            tracked_plan_files
                .get(p)
                .or_else(|| {
                    let norm = super::normalize_lexical(Path::new(p));
                    tracked_plan_files.get(norm.to_string_lossy().as_ref())
                })
                .cloned()
        })
    };
    let body = direct
        .or_else(from_disk)
        .or_else(from_tracked)
        .map(|text| crate::acp::format::truncate_detail_lines(&text));
    ("Approve this plan?".to_string(), body)
}

/// Scrubs Claude Code internal IDs and `mcp__crowbar__` prefixes from text
/// shown to the person or persisted in Lever's store.
pub(crate) fn redact_claude_text(input: &str, known_ids: Vec<&str>) -> String {
    let mut out = crate::acp::format::redact_ids(input, known_ids);
    if out.contains("mcp__crowbar__") {
        out = out.replace("mcp__crowbar__", "crowbar_");
    }
    out
}

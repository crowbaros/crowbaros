//! ACP payload formatting, config option parsing, and request details.

use super::dialect::{AcpDialect, LeverCall};
use crate::format::{line_diff, truncate_detail_lines};
use crate::harness::{
    EffortOption, EffortSelector, HarnessCommand, ModelCatalog, ModelOption, PromptDocument, PromptImage,
};
use crate::mcp::{self, McpServerSpec};
use agent_client_protocol_schema::v1::{
    Annotations, AvailableCommand, AvailableCommandInput, BlobResourceContents, ContentBlock, EmbeddedResource,
    EmbeddedResourceResource, EnvVariable, ImageContent, McpServer, McpServerStdio, ResourceLink, Role,
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelect,
    SessionConfigSelectOptions, SessionUpdate, TextContent, TextResourceContents, ToolCallContent, ToolCallStatus,
    ToolCallUpdateFields, ToolKind,
};

const ACP_EMBEDDED_TEXT_MAX_BYTES: u64 = 512 * 1024;
const ACP_EMBEDDED_BLOB_MAX_BYTES: u64 = 5 * 1024 * 1024;
use crowbar_protocol::lever::{TOOL_PREFIX, prefixed_tool_name};
use serde_json::Value;
use std::path::Path;

/// A session's mode selector, as Lever reads it from its configuration options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModeSelector {
    pub(crate) config_id: String,
    /// Lever's modes the harness offers, in Lever's order.
    pub(crate) modes: Vec<String>,
    /// The session's mode, when it is one of Lever's.
    pub(crate) current: Option<String>,
    /// The harness's value for the session's mode, whatever it is.
    pub(crate) current_value: String,
}

fn is_embeddable_text_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(
            mime,
            "application/json"
                | "application/xml"
                | "application/yaml"
                | "application/toml"
                | "application/sql"
                | "image/svg+xml"
        )
}

/// A prompt's content: desktop context and shared content, for the Model's eyes
/// alone so a slash command at the start of the person's text is still one,
/// followed by any attached image and document blocks, then the text.
pub(super) fn prompt_blocks(
    context: Option<&str>,
    images: &[PromptImage],
    documents: &[PromptDocument],
    supports_embedded_context: bool,
    text: &str,
) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    if let Some(ctx) = context {
        blocks.push(ContentBlock::Text(
            TextContent::new(format!("{ctx}\n")).annotations(Annotations::new().audience(vec![Role::Assistant])),
        ));
    }
    for img in images {
        blocks.push(ContentBlock::Image(
            ImageContent::new(img.data_base64.clone(), img.mime_type.clone())
                .annotations(Annotations::new().audience(vec![Role::Assistant])),
        ));
    }
    for doc in documents {
        let uri = format!("file://{}", crowbar_fs::percent_encode_path(&doc.path));
        if supports_embedded_context {
            if is_embeddable_text_mime(&doc.mime_type)
                && doc.size <= ACP_EMBEDDED_TEXT_MAX_BYTES
                && let Ok(bytes) = crowbar_fs::read_regular_bounded(&doc.path, ACP_EMBEDDED_TEXT_MAX_BYTES)
                && let Ok(body) = String::from_utf8(bytes)
            {
                blocks.push(ContentBlock::Text(
                    TextContent::new(crate::attachments::format_attached_document_path(
                        &doc.name,
                        &doc.mime_type,
                        doc.size,
                        &doc.path,
                    ))
                    .annotations(Annotations::new().audience(vec![Role::Assistant])),
                ));
                blocks.push(ContentBlock::Resource(
                    EmbeddedResource::new(EmbeddedResourceResource::TextResourceContents(
                        TextResourceContents::new(body, uri).mime_type(doc.mime_type.clone()),
                    ))
                    .annotations(Annotations::new().audience(vec![Role::Assistant])),
                ));
                continue;
            }
            if doc.mime_type == "application/pdf"
                && doc.size <= ACP_EMBEDDED_BLOB_MAX_BYTES
                && let Ok(bytes) = crowbar_fs::read_regular_bounded(&doc.path, ACP_EMBEDDED_BLOB_MAX_BYTES)
                && !bytes.is_empty()
            {
                blocks.push(ContentBlock::Text(
                    TextContent::new(crate::attachments::format_attached_document_path(
                        &doc.name,
                        &doc.mime_type,
                        doc.size,
                        &doc.path,
                    ))
                    .annotations(Annotations::new().audience(vec![Role::Assistant])),
                ));
                blocks.push(ContentBlock::Resource(
                    EmbeddedResource::new(EmbeddedResourceResource::BlobResourceContents(
                        BlobResourceContents::new(crate::fulcrum::encode_base64(&bytes), uri)
                            .mime_type(doc.mime_type.clone()),
                    ))
                    .annotations(Annotations::new().audience(vec![Role::Assistant])),
                ));
                continue;
            }
        }
        blocks.push(ContentBlock::ResourceLink(
            ResourceLink::new(doc.name.clone(), uri)
                .mime_type(doc.mime_type.clone())
                .size(i64::try_from(doc.size).unwrap_or(i64::MAX))
                .annotations(Annotations::new().audience(vec![Role::Assistant])),
        ));
    }
    if !text.is_empty() || blocks.is_empty() {
        blocks.push(ContentBlock::from(text.to_string()));
    }
    blocks
}

/// Reads a session's mode selector: the configuration option of category
/// `mode`, or with the ID `mode`.
pub(crate) fn extract_modes(options: &[SessionConfigOption], dialect: &dyn AcpDialect) -> Option<ModeSelector> {
    let opt = options
        .iter()
        .find(|o| o.category == Some(SessionConfigOptionCategory::Mode))
        .or_else(|| options.iter().find(|o| o.id.0.as_ref() == "mode"))?;
    let SessionConfigKind::Select(select) = &opt.kind else {
        return None;
    };
    let mut values = Vec::new();
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(items) => {
            values.extend(items.iter().map(|item| item.value.0.as_ref().to_string()));
        }
        SessionConfigSelectOptions::Grouped(groups) => {
            for group in groups {
                values.extend(group.options.iter().map(|item| item.value.0.as_ref().to_string()));
            }
        }
        _ => {}
    }
    let modes: Vec<String> = dialect
        .mode_pairs()
        .iter()
        .filter(|(_, value)| values.iter().any(|v| v == value))
        .map(|(id, _)| (*id).to_string())
        .collect();
    if modes.is_empty() {
        return None;
    }
    let current_value = select.current_value.0.as_ref().to_string();
    Some(ModeSelector {
        config_id: opt.id.0.as_ref().to_string(),
        modes,
        current: dialect.lever_mode(&current_value).map(str::to_string),
        current_value,
    })
}

pub(super) fn image_permission(fields: &ToolCallUpdateFields) -> bool {
    use crowbar_protocol::lever::GenerateImageRequest;
    use serde::Deserialize;

    matches!(fields.kind, None | Some(ToolKind::Other))
        && fields.title.as_deref().is_some_and(|title| {
            !title.trim().eq_ignore_ascii_case(mcp::TOOL_GENERATE_IMAGE) && mcp::image_tool_title(title)
        })
        && fields.content.as_ref().is_none_or(Vec::is_empty)
        && fields.locations.as_ref().is_none_or(Vec::is_empty)
        && fields
            .raw_input
            .as_ref()
            .is_some_and(|input| GenerateImageRequest::deserialize(input).is_ok())
}

pub(super) fn lever_request(call: &LeverCall<'_>) -> ToolCallUpdateFields {
    ToolCallUpdateFields::new()
        .title(prefixed_tool_name(call.tool))
        .kind(ToolKind::Other)
        .raw_input(call.arguments.clone())
}

pub(super) fn lever_request_detail(call: &LeverCall<'_>, home: &Path) -> Option<String> {
    let LeverCall { tool, arguments, .. } = *call;
    if mcp::thread_action_name(tool).is_some() {
        return mcp::thread_action_request(tool, arguments);
    }
    match tool {
        mcp::TOOL_SET_WAIT => mcp::wait_request_detail(arguments),
        mcp::TOOL_LAUNCH_THREAD => Some(mcp::launch_request_detail(arguments)),
        mcp::TOOL_UPDATE_PROJECT | mcp::TOOL_RUN_PROJECT_SCRIPT => Some(mcp::project_request_detail(tool, arguments)),
        mcp::TOOL_MAKE_PROJECT => {
            let known = |map: &serde_json::Map<String, Value>| map.keys().all(|key| key == "name" || key == "place");
            arguments
                .as_object()
                .filter(|map| known(map))
                .and_then(|_| mcp::format_make_project_detail(arguments, home))
                .or_else(|| shown_arguments(arguments))
        }
        _ => shown_arguments(arguments),
    }
}

fn shown_arguments(arguments: &Value) -> Option<String> {
    const MAX_BYTES: usize = 16 * 1024;
    if arguments.is_null() || arguments.as_object().is_some_and(serde_json::Map::is_empty) {
        return None;
    }
    let text = serde_json::to_string_pretty(&mcp::without_shares(arguments)).ok()?;
    let mut text = truncate_detail_lines(&text);
    if text.len() > MAX_BYTES {
        let more = text.split_off(text.floor_char_boundary(MAX_BYTES)).len();
        text = format!("{text}\n… {more} more bytes");
    }
    Some(text)
}

/// What a request shows the person: the exact command, or the file and the
/// change, and the file's path for an edit.
pub(super) fn request_detail(
    kind: Option<ToolKind>,
    fields: &ToolCallUpdateFields,
    home: &Path,
) -> (Option<String>, Option<String>) {
    if matches!(kind, None | Some(ToolKind::Other)) && fields.title.as_deref().is_some_and(mcp::wait_tool_title) {
        return (fields.raw_input.as_ref().and_then(mcp::wait_request_detail), None);
    }
    if let Some(tool) = fields.title.as_deref().and_then(mcp::thread_action_name) {
        return (
            fields
                .raw_input
                .as_ref()
                .and_then(|input| mcp::thread_action_request(tool, input)),
            None,
        );
    }
    let content = fields.content.as_deref().unwrap_or(&[]);
    let diffs: Vec<_> = content
        .iter()
        .filter_map(|c| match c {
            ToolCallContent::Diff(diff) => Some(diff),
            _ => None,
        })
        .collect();
    if !diffs.is_empty() {
        let path = diffs[0].path.display().to_string();
        let parts: Vec<String> = diffs
            .iter()
            .map(|d| {
                let body = line_diff(d.old_text.as_deref(), &d.new_text);
                if diffs.len() > 1 {
                    format!("{}\n{body}", d.path.display())
                } else {
                    body
                }
            })
            .collect();
        return (Some(parts.join("\n")), Some(path));
    }
    let input = fields.raw_input.as_ref();
    if fields
        .title
        .as_deref()
        .is_some_and(|name| name.strip_prefix(TOOL_PREFIX).unwrap_or(name) == mcp::TOOL_LAUNCH_THREAD)
    {
        return (input.map(mcp::launch_request_detail), None);
    }
    if let Some(tool) = fields
        .title
        .as_deref()
        .map(|name| name.strip_prefix(TOOL_PREFIX).unwrap_or(name))
        && matches!(tool, mcp::TOOL_UPDATE_PROJECT | mcp::TOOL_RUN_PROJECT_SCRIPT)
    {
        return (input.map(|value| mcp::project_request_detail(tool, value)), None);
    }
    let text = |name: &str| {
        input
            .and_then(|v| v.get(name))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    // Paths and commands must be non-empty; edit texts may be empty (e.g. deletions).
    let field = |name: &str| text(name).filter(|s| !s.is_empty());
    let path = field("path").or_else(|| field("filePath")).or_else(|| {
        fields
            .locations
            .as_ref()
            .and_then(|l| l.first())
            .map(|l| l.path.display().to_string())
    });
    match kind {
        Some(ToolKind::Execute) => (field("command").or_else(|| fields.title.clone()), None),
        Some(ToolKind::Read) => (
            if path.is_some() {
                None
            } else {
                tool_detail(content, None, input)
            },
            path,
        ),
        Some(ToolKind::Edit | ToolKind::Delete | ToolKind::Move) => {
            let change = match (text("oldString"), text("newString"), text("content")) {
                (old, Some(new), _) => Some(line_diff(old.as_deref(), &new)),
                (None, None, Some(content)) => Some(line_diff(None, &content)),
                _ => None,
            };
            (change, path)
        }
        _ => {
            let mcp_detail = fields
                .title
                .as_deref()
                .filter(|t| *t == mcp::TOOL_MAKE_PROJECT || t.ends_with(&format!("_{}", mcp::TOOL_MAKE_PROJECT)))
                .and_then(|_| input.and_then(|v| mcp::format_make_project_detail(v, home)));
            let action_detail = fields
                .title
                .as_deref()
                .and_then(|t| t.strip_prefix(TOOL_PREFIX))
                .zip(input)
                .and_then(|(tool, input)| mcp::os_action_input_detail(tool, input));
            let code_detail = field("code").map(|c| truncate_detail_lines(c.trim_end()));
            (
                mcp_detail
                    .or(action_detail)
                    .or(code_detail)
                    .or_else(|| tool_detail(content, None, input)),
                None,
            )
        }
    }
}

/// Translates Lever's harness-agnostic [`McpServerSpec`] list into ACP v1
/// stdio MCP server entries, applying any dialect-specific enrichments.
pub(super) fn to_acp_mcp_servers(specs: &[McpServerSpec], dialect: &dyn AcpDialect) -> Vec<McpServer> {
    specs
        .iter()
        .filter(|spec| dialect.include_acp_mcp_server(spec))
        .map(|spec| {
            let spec = dialect.enrich_mcp_server(spec);
            let env: Vec<EnvVariable> = spec
                .env
                .into_iter()
                .map(|(name, value)| EnvVariable::new(name, value))
                .collect();
            McpServer::Stdio(McpServerStdio::new(spec.name, spec.command).args(spec.args).env(env))
        })
        .collect()
}

/// The Model selector among a session's configuration options: the option of
/// category `model`, or with the ID `model`.
pub(super) fn model_option(options: &[SessionConfigOption]) -> Option<(&SessionConfigOption, &SessionConfigSelect)> {
    let opt = options
        .iter()
        .find(|o| o.category == Some(SessionConfigOptionCategory::Model))
        .or_else(|| options.iter().find(|o| o.id.0.as_ref() == "model"))?;
    match &opt.kind {
        SessionConfigKind::Select(select) => Some((opt, select)),
        _ => None,
    }
}

/// A Model as the harness lists it with no group: its provider is what its ID
/// has before the first `/`, and its name loses that provider where present.
fn ungrouped_model(id: &str, name: &str, dialect: &dyn AcpDialect) -> ModelOption {
    let provider = id
        .split_once('/')
        .map(|(provider, _)| provider)
        .filter(|p| !p.is_empty());
    let short = provider
        .and_then(|p| name.strip_prefix(p))
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|rest| !rest.trim().is_empty())
        .unwrap_or(name);
    ModelOption {
        auto_unavailable: false,
        id: id.to_string(),
        name: short.to_string(),
        provider: provider.map(|p| (p.to_string(), dialect.provider_display_name(p))),
    }
}

/// Extracts the Model selector and its ACP configuration option ID from
/// session configuration options.
pub(crate) fn extract_model_catalog(
    options: &[SessionConfigOption],
    dialect: &dyn AcpDialect,
) -> Option<(ModelCatalog, String)> {
    let (opt, select) = model_option(options)?;
    let mut models = Vec::new();
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(items) => {
            for item in items {
                models.push(ungrouped_model(item.value.0.as_ref(), &item.name, dialect));
            }
        }
        SessionConfigSelectOptions::Grouped(groups) => {
            for group in groups {
                for item in &group.options {
                    models.push(ModelOption {
                        auto_unavailable: false,
                        id: item.value.0.as_ref().to_string(),
                        name: item.name.clone(),
                        provider: Some((group.group.0.as_ref().to_string(), group.name.clone())),
                    });
                }
            }
        }
        _ => {}
    }
    let default_model = (!select.current_value.0.is_empty()).then(|| select.current_value.0.as_ref().to_string());
    Some((
        ModelCatalog {
            supported: true,
            models,
            switches: Default::default(),
            efforts: default_model
                .iter()
                .map(|id| (id.clone(), extract_effort(options).map_or_default(|(s, _)| s.options)))
                .collect(),
            default_model,
            modes: Vec::new(),
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
        },
        opt.id.0.as_ref().to_string(),
    ))
}

/// Reads a session's effort selector and its ACP configuration option ID: the
/// configuration option of category `thought_level`. A selector with no levels
/// is none.
pub(crate) fn extract_effort(options: &[SessionConfigOption]) -> Option<(EffortSelector, String)> {
    let opt = options
        .iter()
        .find(|o| o.category == Some(SessionConfigOptionCategory::ThoughtLevel))?;
    let SessionConfigKind::Select(select) = &opt.kind else {
        return None;
    };
    let mut levels = Vec::new();
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(items) => {
            levels.extend(items.iter().map(|item| EffortOption {
                id: item.value.0.as_ref().to_string(),
                name: item.name.clone(),
            }));
        }
        SessionConfigSelectOptions::Grouped(groups) => {
            for group in groups {
                levels.extend(group.options.iter().map(|item| EffortOption {
                    id: item.value.0.as_ref().to_string(),
                    name: item.name.clone(),
                }));
            }
        }
        _ => {}
    }
    if levels.is_empty() {
        return None;
    }
    Some((
        EffortSelector {
            options: levels,
            current: select.current_value.0.as_ref().to_string(),
        },
        opt.id.0.as_ref().to_string(),
    ))
}

/// The commands of an ACP `available_commands_update`, as Lever keeps them.
pub(super) fn harness_commands(commands: Vec<AvailableCommand>) -> Vec<HarnessCommand> {
    commands
        .into_iter()
        .filter(|command| !command.name.trim().is_empty())
        .map(|command| HarnessCommand {
            kind: Default::default(),
            name: command.name,
            description: command.description,
            hint: match command.input {
                Some(AvailableCommandInput::Unstructured(input)) if !input.hint.trim().is_empty() => Some(input.hint),
                _ => None,
            },
        })
        .collect()
}

pub(super) fn map_tool_kind(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "command",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::SwitchMode => "mode",
        _ => "other",
    }
}

pub(super) fn map_tool_status(status: ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending => "pending",
        ToolCallStatus::InProgress => "working",
        ToolCallStatus::Completed => "done",
        ToolCallStatus::Failed => "failed",
        _ => "pending",
    }
}

pub(super) fn content_block_text(block: &ContentBlock) -> Option<String> {
    match block {
        ContentBlock::Text(text) => Some(text.text.clone()),
        ContentBlock::ResourceLink(link) => Some(format!("[resource: {}]", link.name)),
        _ => None,
    }
}

/// Extracts replayed user-message text during ACP `session/load` while
/// excluding Lever's assistant-only blocks (desktop context, attached Shares).
/// Share fences (`<shared-clipboard>` / `<shared-selection>`) are stripped
/// once on the fully assembled turn message in `HistoryBuilder::finish` so a
/// fence split across multiple chunks cannot leave payload text behind.
pub(super) fn user_message_chunk_text(block: &ContentBlock) -> Option<String> {
    match block {
        ContentBlock::Text(text) => {
            let assistant_only = text
                .annotations
                .as_ref()
                .and_then(|a| a.audience.as_ref())
                .is_some_and(|aud| !aud.is_empty() && aud.iter().all(|role| *role == Role::Assistant));
            if assistant_only {
                return None;
            }
            (!text.text.is_empty()).then(|| text.text.clone())
        }
        ContentBlock::ResourceLink(link) => Some(format!("[resource: {}]", link.name)),
        _ => None,
    }
}

pub(super) fn session_update(raw: &Value, dialect: &dyn AcpDialect) -> Result<SessionUpdate, serde_json::Error> {
    let mut update = serde_json::from_value(raw.clone())?;
    match &mut update {
        SessionUpdate::ToolCall(call) => {
            if let Some(lever) = dialect.lever_call(raw) {
                call.title = prefixed_tool_name(lever.tool);
                call.kind = ToolKind::Other;
            } else if let Some((title, brief)) = dialect.tool_description(raw) {
                call.title = title;
                if let Some(brief) = brief
                    && call.content.is_empty()
                    && call.raw_output.as_ref().and_then(raw_output_to_detail).is_none()
                {
                    call.content.push(ToolCallContent::from(ContentBlock::from(brief)));
                }
            }
        }
        SessionUpdate::ToolCallUpdate(call) => {
            if let Some(lever) = dialect.lever_call(raw) {
                call.fields.title = Some(prefixed_tool_name(lever.tool));
                call.fields.kind = Some(ToolKind::Other);
            } else if let Some((title, _)) = dialect.tool_description(raw) {
                call.fields.title = Some(title);
            }
        }
        _ => {}
    }
    Ok(update)
}

pub(super) fn tool_detail(
    content: &[ToolCallContent],
    raw_output: Option<&Value>,
    raw_input: Option<&Value>,
) -> Option<String> {
    let mut parts = Vec::new();
    for item in content {
        match item {
            ToolCallContent::Content(c) => {
                if let Some(text) = content_block_text(&c.content)
                    && !text.is_empty()
                {
                    parts.push(text);
                }
            }
            ToolCallContent::Diff(diff) => {
                parts.push(format!("diff {}", diff.path.display()));
            }
            _ => {}
        }
    }
    let detail = if parts.is_empty() {
        raw_output
            .and_then(raw_output_to_detail)
            .or_else(|| raw_input.and_then(value_to_detail))?
    } else {
        parts.join("\n")
    };
    // Strip share fences even on non-share titles so shared content never enters SQLite.
    let stripped = crate::fulcrum::strip_share_fences(&detail);
    (!stripped.trim().is_empty()).then_some(stripped)
}

fn raw_output_to_detail(val: &Value) -> Option<String> {
    if let Some(detail) = value_to_detail(val) {
        return Some(detail);
    }
    // Only unwrap rawOutput.output/content when it parses as DesktopContext so other tools keep fallback behavior.
    let map = val.as_object()?;
    let candidate = map
        .get("output")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let blocks = map.get("content")?.as_array()?;
            let parts: Vec<&str> = blocks
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    if obj.get("type").and_then(Value::as_str) == Some("text") {
                        obj.get("text").and_then(Value::as_str).filter(|s| !s.is_empty())
                    } else {
                        None
                    }
                })
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        })?;
    let parsed: Value = serde_json::from_str(&candidate).ok()?;
    let is_snapshot_obj = parsed
        .as_object()
        .is_some_and(|obj| obj.contains_key("workspace") && obj.contains_key("windows"));
    if is_snapshot_obj && serde_json::from_value::<crowbar_protocol::lever::DesktopContext>(parsed).is_ok() {
        return Some(candidate);
    }
    None
}

pub(super) fn value_to_detail(val: &Value) -> Option<String> {
    match val {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Object(map) => ["command", "path", "code"]
            .iter()
            .find_map(|field| map.get(*field).and_then(Value::as_str))
            .map(str::trim_end)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

#[cfg(test)]
mod share_tests {
    use super::*;

    #[test]
    fn a_request_for_levers_tool_shows_all_its_arguments_within_the_limit() {
        let shown = |tool: &str, arguments: &Value| {
            lever_request_detail(
                &LeverCall {
                    tool,
                    arguments,
                    guarded: false,
                },
                Path::new("/home/person"),
            )
        };
        let parsed =
            |tool: &str, arguments: &Value| serde_json::from_str::<Value>(&shown(tool, arguments).unwrap()).unwrap();
        let tools = mcp::tool_definitions();
        let names = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap());
        for tool in names.chain(["theme_edit", mcp::TOOL_GENERATE_IMAGE]) {
            if mcp::thread_action_name(tool).is_some()
                || [
                    mcp::TOOL_SET_WAIT,
                    mcp::TOOL_LAUNCH_THREAD,
                    mcp::TOOL_UPDATE_PROJECT,
                    mcp::TOOL_RUN_PROJECT_SCRIPT,
                ]
                .contains(&tool)
            {
                continue;
            }
            assert_eq!(shown(tool, &serde_json::json!({})), None);
            for field in [
                "code",
                "command",
                "path",
                "content",
                "newString",
                "oldString",
                "filePath",
            ] {
                let arguments = serde_json::json!({"name":"atlas", "wait":"w-1", field:"harmless preview"});
                assert_eq!(parsed(tool, &arguments), arguments, "{tool}");
            }
            for text in ["é".repeat(40_000), "a\n".repeat(20_000)] {
                let detail = shown(tool, &serde_json::json!({"code":"harmless preview", "note":text})).unwrap();
                assert!(detail.len() < 16 * 1024 + 32, "{}", detail.len());
                assert!(detail.contains("harmless preview") && detail.contains("note"), "{tool}");
                assert!(detail.ends_with("more bytes"), "{tool}");
            }
            let many: Vec<_> = (0..1000).collect();
            let detail = shown(tool, &serde_json::json!({"note":many, "filler":"x".repeat(20_000)})).unwrap();
            assert!(detail.lines().count() <= 401);
        }
        let private = "See <shared-clipboard>\nPRIVATE\n</shared-clipboard>";
        let detail = shown(
            "theme_edit",
            &serde_json::json!({"note":private, "on":"time", "in_minutes":30}),
        )
        .unwrap();
        assert!(!detail.contains("PRIVATE") && detail.contains("time"), "{detail}");
        assert_eq!(
            shown(mcp::TOOL_MAKE_PROJECT, &serde_json::json!({"name":"atlas"})).as_deref(),
            Some("~/Projects/atlas")
        );
    }

    #[test]
    fn a_set_wait_detail_keeps_the_original_note_for_permission_validation() {
        let arguments = serde_json::json!({
            "note": "See <shared-clipboard>\nPRIVATE\n</shared-clipboard>",
            "on": "time",
            "in_minutes": 30
        });
        let shown = |arguments: &Value| {
            lever_request_detail(
                &LeverCall {
                    tool: mcp::TOOL_SET_WAIT,
                    arguments,
                    guarded: false,
                },
                Path::new("/home/person"),
            )
        };
        assert_eq!(
            serde_json::from_str::<Value>(&shown(&arguments).unwrap()).unwrap(),
            arguments
        );
        for text in ["é".repeat(40_000), "a\n".repeat(20_000)] {
            assert!(shown(&serde_json::json!({"on":"time","in_minutes":30,"note":text})).is_none());
        }
    }

    #[test]
    fn a_tools_output_keeps_no_shared_block_whatever_its_title() {
        let tree = "<shared-tree>\n- button \"TREE_SECRET\"\n</shared-tree>";
        let out = serde_json::json!(format!("Inspect Notes controls\n{tree}"));
        let detail = tool_detail(&[], Some(&out), None).unwrap();
        assert!(!detail.contains("TREE_SECRET"), "{detail}");
        assert!(detail.contains("Inspect Notes controls"), "{detail}");
        let only = serde_json::json!(tree);
        assert_eq!(tool_detail(&[], Some(&only), None), None);
    }

    #[test]
    fn prompt_blocks_embeds_documents_when_supported_and_uses_resource_links_otherwise() {
        let dir = std::env::temp_dir().join(format!("crowbar-acp-doc-{}", crate::sys::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let md_path = dir.join("my notes.md");
        std::fs::write(&md_path, b"# Title\nBody").unwrap();
        let pdf_path = dir.join("spec.pdf");
        std::fs::write(&pdf_path, b"%PDF-1.4\nbody").unwrap();
        let bin_path = dir.join("archive.bin");
        std::fs::write(&bin_path, [0u8, 1, 2, 3]).unwrap();

        let docs = vec![
            PromptDocument {
                name: "my notes.md".into(),
                mime_type: "text/markdown".into(),
                size: 12,
                path: md_path.clone(),
            },
            PromptDocument {
                name: "spec.pdf".into(),
                mime_type: "application/pdf".into(),
                size: 13,
                path: pdf_path.clone(),
            },
            PromptDocument {
                name: "archive.bin".into(),
                mime_type: "application/octet-stream".into(),
                size: 4,
                path: bin_path.clone(),
            },
        ];

        let embedded = prompt_blocks(None, &[], &docs, true, "review");
        assert!(embedded.iter().any(|b| matches!(
            b,
            ContentBlock::Resource(r)
                if matches!(
                    &r.resource,
                    EmbeddedResourceResource::TextResourceContents(t)
                        if t.text == "# Title\nBody"
                            && t.uri.contains("my%20notes.md")
                            && t.mime_type.as_deref() == Some("text/markdown")
                )
        )));
        assert!(embedded.iter().any(|b| matches!(
            b,
            ContentBlock::Resource(r)
                if matches!(
                    &r.resource,
                    EmbeddedResourceResource::BlobResourceContents(blob)
                        if !blob.blob.is_empty() && blob.mime_type.as_deref() == Some("application/pdf")
                )
        )));
        assert!(embedded.iter().any(|b| matches!(
            b,
            ContentBlock::ResourceLink(link)
                if link.name == "archive.bin" && link.mime_type.as_deref() == Some("application/octet-stream")
        )));

        let linked = prompt_blocks(None, &[], &docs, false, "review");
        let link_names: Vec<&str> = linked
            .iter()
            .filter_map(|b| match b {
                ContentBlock::ResourceLink(link) => Some(link.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(link_names, vec!["my notes.md", "spec.pdf", "archive.bin"]);
        assert!(!linked.iter().any(|b| matches!(b, ContentBlock::Resource(_))));

        let attachment_only = prompt_blocks(None, &[], &docs[..1], false, "");
        assert_eq!(attachment_only.len(), 1);
        assert!(matches!(attachment_only[0], ContentBlock::ResourceLink(_)));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Wire protocol constructors and parsers for Claude Code's bidirectional
//! `stream-json` NDJSON stdio protocol.

use crate::harness::{PromptDocument, PromptImage};
use serde_json::{Map, Value, json};

const CLAUDE_INLINE_PDF_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Builds a fresh RFC 4122 version-4 UUID from the OS randomness source.
pub(crate) fn new_uuid_v4() -> String {
    let hex = crate::sys::random_hex(16);
    let mut bytes = [0u8; 16];
    let (chunks, _) = hex.as_bytes().as_chunks::<2>();
    for (slot, chunk) in bytes.iter_mut().zip(chunks) {
        let hi = hex_nibble(chunk[0]);
        let lo = hex_nibble(chunk[1]);
        *slot = (hi << 4) | lo;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Returns `true` when `s` is a valid hyphenated UUID string accepted by
/// `claude --resume` / `--session-id`.
pub(crate) fn is_valid_uuid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

pub(super) fn control_request_line(request_id: &str, request: Value) -> Value {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": request,
    })
}

pub(crate) fn initialize_request(request_id: &str) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "initialize",
            "hooks": Value::Null,
            "forwardSubagentText": true,
        }),
    )
}

pub(super) fn limited_initialize_request(request_id: &str) -> Value {
    control_request_line(request_id, json!({"subtype":"initialize","hooks":null,"title":"Task"}))
}

pub(crate) fn set_permission_mode_request(request_id: &str, mode: &str) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "set_permission_mode",
            "mode": mode,
        }),
    )
}

pub(crate) fn set_model_request(request_id: &str, model: &str) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "set_model",
            "model": model,
        }),
    )
}

pub(super) fn flag_settings_request(request_id: &str, settings: Value) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "apply_flag_settings",
            "settings": settings,
        }),
    )
}

pub(crate) fn interrupt_request(request_id: &str, cancel_queued: bool) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "interrupt",
            "cancel_queued": cancel_queued,
        }),
    )
}

pub(crate) fn cancel_async_message_request(request_id: &str, message_uuid: &str) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "cancel_async_message",
            "message_uuid": message_uuid,
        }),
    )
}

pub(super) fn background_task_request(request_id: &str, tool_use_id: &str) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "background_tasks",
            "tool_use_id": tool_use_id,
        }),
    )
}

pub(crate) fn stop_task_request(request_id: &str, task_id: &str) -> Value {
    control_request_line(
        request_id,
        json!({
            "subtype": "stop_task",
            "task_id": task_id,
        }),
    )
}

/// Filters Claude Code's `permission_suggestions` for "Always allow" so mode
/// changes (`setMode`) are dropped and every kept rule stays scoped strictly
/// to `"session"` (never writing `.claude/settings.local.json`).
/// Returns an empty list if Claude Code supplied no usable permission rules so
/// callers only offer "Always allow" when a concrete rule exists.
pub(crate) fn session_permission_updates(suggestions: &[Value]) -> Vec<Value> {
    let mut updates = Vec::new();
    for entry in suggestions {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) == Some("setMode") {
            continue;
        }
        let mut cloned = obj.clone();
        cloned.insert("destination".to_string(), Value::String("session".to_string()));
        updates.push(Value::Object(cloned));
    }
    updates
}

pub(crate) fn allow_control_response(
    request_id: &str,
    updated_input: Value,
    updated_permissions: Option<Vec<Value>>,
    tool_use_id: Option<&str>,
) -> Value {
    let mut inner = Map::new();
    inner.insert("behavior".to_string(), Value::String("allow".to_string()));
    inner.insert("updatedInput".to_string(), updated_input);
    if let Some(perms) = updated_permissions
        && !perms.is_empty()
    {
        inner.insert("updatedPermissions".to_string(), Value::Array(perms));
    }
    if let Some(id) = tool_use_id.filter(|s| !s.is_empty()) {
        inner.insert("toolUseID".to_string(), Value::String(id.to_string()));
    }
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": Value::Object(inner),
        }
    })
}

pub(crate) fn question_updated_input(orig_input: &Value, answers: &Map<String, Value>) -> Value {
    let mut out = orig_input.as_object().cloned().unwrap_or_default();
    out.insert("answers".to_string(), Value::Object(answers.clone()));
    Value::Object(out)
}

pub(crate) fn deny_control_response(
    request_id: &str,
    message: &str,
    interrupt: bool,
    tool_use_id: Option<&str>,
) -> Value {
    let mut inner = Map::new();
    inner.insert("behavior".to_string(), Value::String("deny".to_string()));
    inner.insert("message".to_string(), Value::String(message.to_string()));
    if interrupt {
        inner.insert("interrupt".to_string(), Value::Bool(true));
    } else {
        inner.insert("interrupt".to_string(), Value::Bool(false));
    }
    if let Some(id) = tool_use_id.filter(|s| !s.is_empty()) {
        inner.insert("toolUseID".to_string(), Value::String(id.to_string()));
    }
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": Value::Object(inner),
        }
    })
}

pub(crate) fn error_control_response(request_id: &str, error: &str) -> Value {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "error",
            "request_id": request_id,
            "error": error,
        }
    })
}

/// Builds a `type: "user"` NDJSON line for either a turn's prompt or a
/// mid-turn Steer injection.
pub(crate) fn user_message_line(
    session_id: &str,
    msg_uuid: &str,
    context: Option<&str>,
    images: &[PromptImage],
    documents: &[PromptDocument],
    text: &str,
) -> Value {
    let mut content = Vec::new();
    if let Some(ctx) = context.filter(|s| !s.trim().is_empty()) {
        content.push(json!({
            "type": "text",
            "text": format!("{ctx}\n"),
        }));
    }
    for img in images {
        content.push(json!({
            "type": "image",
            "source": {
                "type": "base64",
                "media_type": img.mime_type,
                "data": img.data_base64,
            }
        }));
    }
    for doc in documents {
        if doc.mime_type == "application/pdf"
            && doc.size <= CLAUDE_INLINE_PDF_MAX_BYTES
            && let Ok(bytes) = crowbar_fs::read_regular_bounded(&doc.path, CLAUDE_INLINE_PDF_MAX_BYTES)
            && !bytes.is_empty()
        {
            content.push(json!({
                "type": "document",
                "title": doc.name,
                "source": {
                    "type": "base64",
                    "media_type": "application/pdf",
                    "data": crate::fulcrum::encode_base64(&bytes),
                }
            }));
        } else {
            content.push(json!({
                "type": "text",
                "text": crate::attachments::format_attached_document_path(
                    &doc.name,
                    &doc.mime_type,
                    doc.size,
                    &doc.path,
                ),
            }));
        }
    }
    let content = if content.is_empty() && crate::harness::compact_slash_command(text) {
        Value::String(text.trim().to_owned())
    } else {
        if !text.is_empty() || content.is_empty() {
            content.push(json!({
                "type": "text",
                "text": text,
            }));
        }
        Value::Array(content)
    };
    json!({
        "type": "user",
        "session_id": session_id,
        "uuid": msg_uuid,
        "message": {
            "role": "user",
            "content": content,
        },
    })
}

/// Parsed subset of an inbound Claude Code `can_use_tool` control request.
#[derive(Debug, Clone)]
pub(crate) struct CanUseToolRequest {
    pub(crate) request_id: String,
    pub(crate) tool_name: String,
    pub(crate) display_name: Option<String>,
    pub(crate) input: Value,
    pub(crate) permission_suggestions: Vec<Value>,
    pub(crate) blocked_path: Option<String>,
    pub(crate) tool_use_id: Option<String>,
    pub(crate) agent_id: Option<String>,
}

pub(crate) fn parse_can_use_tool(request_id: &str, req: &Value) -> Option<CanUseToolRequest> {
    if req.get("subtype").and_then(Value::as_str) != Some("can_use_tool") {
        return None;
    }
    let tool_name = req.get("tool_name").and_then(Value::as_str)?.to_string();
    let display_name = req
        .get("display_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let input = req.get("input").cloned().unwrap_or_else(|| json!({}));
    let permission_suggestions = req
        .get("permission_suggestions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let blocked_path = req
        .get("blocked_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let tool_use_id = req
        .get("tool_use_id")
        .or_else(|| req.get("toolUseID"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let agent_id = req
        .get("agent_id")
        .or_else(|| req.get("agentId"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(CanUseToolRequest {
        request_id: request_id.to_string(),
        tool_name,
        display_name,
        input,
        permission_suggestions,
        blocked_path,
        tool_use_id,
        agent_id,
    })
}

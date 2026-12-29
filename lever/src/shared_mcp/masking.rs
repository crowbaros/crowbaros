// SPDX-License-Identifier: MIT

mod payload;

use super::{PROTOCOL, Result, Values, credential_parts, exposes, matches_at, validation, whole_word};
use aho_corasick::AhoCorasick;
use serde_json::Value;
use std::cell::OnceCell;

const CONFLICT: &str = "The server used a private value in an MCP identifier. Check its tool names and schemas.";

#[derive(Clone, Copy)]
enum Protection {
    Private,
    Setting,
    ToolsetHeader,
}

impl Protection {
    fn private(self) -> bool {
        !matches!(self, Self::Setting)
    }

    fn conflicts(self, value: &str, text: &str, tool_name: bool) -> bool {
        if tool_name
            && matches!(self, Self::ToolsetHeader)
            && text != value
            && text.split(['_', '-', '.']).any(|word| word == value)
        {
            return text.match_indices(value).any(|(at, _)| !whole_word(text, value, at));
        }
        self.private() && exposes(text, value)
    }
}

struct Mask<'a> {
    values: Vec<(&'a str, Protection)>,
    binary_patterns: OnceCell<Result<AhoCorasick>>,
}

#[derive(Clone, Copy)]
enum Field {
    Envelope,
    Body,
    Definition,
    Tool,
    ToolName,
    Text,
    Binary,
    Schema,
    Properties,
    Capabilities,
    Content,
    Annotations,
    Structured,
    Address,
    Error,
    Identifier,
    Kind,
    Literal,
    Data,
}

impl Field {
    fn member(self, key: &str) -> Option<Self> {
        use Field::*;
        Some(match (self, key) {
            (Envelope, "jsonrpc" | "id") => Literal,
            (Envelope, "method") => Identifier,
            (Envelope, "params" | "result") => Body,
            (Envelope, "error") => Error,
            (Error, "code") => Literal,
            (Error, "message" | "data") => Data,
            (Body, "protocolVersion" | "requestId" | "progressToken") => Literal,
            (Body, "capabilities") => Capabilities,
            (Body, "tools") => Tool,
            (Tool, "name") => ToolName,
            (Tool, _) => return Definition.member(key),
            (Body, "prompts" | "resources" | "resourceTemplates" | "serverInfo" | "arguments" | "roots") => Definition,
            (Definition, "arguments") => Definition,
            (Body, "structuredContent") => Structured,
            (Body | Definition | Content, "annotations") => Annotations,
            (Annotations, "audience") | (Body, "level") => Kind,
            (
                Annotations,
                "title" | "readOnlyHint" | "destructiveHint" | "idempotentHint" | "openWorldHint" | "priority"
                | "lastModified",
            ) => Data,
            (Body | Definition | Content, "uri" | "uriTemplate") => Address,
            (Body, "content" | "contents" | "messages") | (Content, "content" | "resource") => Content,
            (Body, "requestedSchema") | (Definition, "inputSchema" | "outputSchema") => Schema,
            (Body | Definition | Content, "name" | "nextCursor" | "mimeType") => Identifier,
            (Content, "type" | "role") | (Schema, "type") => Kind,
            (Content, "data" | "blob") => Binary,
            (Content, "text") => Text,
            (
                Body | Definition | Content,
                "text" | "description" | "title" | "data" | "blob" | "isError" | "message" | "instructions" | "icons"
                | "version" | "_meta" | "logger" | "progress" | "total" | "reason" | "required" | "completion"
                | "model" | "stopReason",
            ) => Data,
            (Schema, "properties" | "$defs" | "definitions" | "patternProperties" | "dependentSchemas") => Properties,
            (Schema, "required" | "enum" | "const" | "default" | "$ref" | "$id" | "$schema" | "format" | "pattern") => {
                Identifier
            }
            (
                Schema,
                "items"
                | "anyOf"
                | "oneOf"
                | "allOf"
                | "not"
                | "additionalProperties"
                | "if"
                | "then"
                | "else"
                | "contains"
                | "prefixItems"
                | "propertyNames",
            ) => Schema,
            (
                Schema,
                "description" | "title" | "examples" | "minimum" | "maximum" | "minLength" | "maxLength" | "minItems"
                | "maxItems" | "uniqueItems",
            ) => Data,
            (
                Capabilities,
                "tools" | "prompts" | "resources" | "logging" | "completions" | "tasks" | "listChanged" | "subscribe"
                | "requests" | "list" | "cancel" | "call",
            ) => Capabilities,
            _ => return None,
        })
    }
}

impl Mask<'_> {
    fn text(&self, text: &mut String, structured: bool) {
        for &(secret, kind) in &self.values {
            if structured && !kind.private() {
                continue;
            }
            let mut output = String::new();
            let mut start = 0;
            for (at, _) in text.match_indices(secret) {
                if whole_word(text, secret, at) || (kind.private() && matches_at(text, secret, at)) {
                    output.push_str(&text[start..at]);
                    output.push_str("[redacted]");
                    start = at + secret.len();
                }
            }
            if start != 0 {
                output.push_str(&text[start..]);
                *text = output;
            }
        }
    }

    fn identifier(&self, text: &str) -> Result<()> {
        self.check_identifier(text, false)
    }

    fn check_identifier(&self, text: &str, tool_name: bool) -> Result<()> {
        if self
            .values
            .iter()
            .any(|(secret, kind)| kind.conflicts(secret, text, tool_name))
        {
            return Err(CONFLICT);
        }
        Ok(())
    }

    fn child(&self, field: Field, key: &mut String) -> Result<Field> {
        if let Some(kind) = field.member(key) {
            return Ok(kind);
        }
        match field {
            Field::Properties | Field::Schema | Field::Identifier => {
                self.identifier(key)?;
                Ok(if matches!(field, Field::Properties) {
                    Field::Schema
                } else {
                    Field::Identifier
                })
            }
            Field::Structured if self.identifier(key).is_ok() => Ok(Field::Structured),
            _ => {
                self.text(key, false);
                Ok(Field::Data)
            }
        }
    }

    fn apply(&self, value: &mut Value, field: Field) -> Result<()> {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.apply(item, field)?;
                }
            }
            Value::Object(map) => {
                for (mut key, mut child) in std::mem::take(map) {
                    let kind = self.child(field, &mut key)?;
                    let checked = self.apply(&mut child, kind);
                    if matches!(field, Field::Schema) && key == "default" && checked == Err(CONFLICT) {
                        continue;
                    }
                    checked?;
                    if map.insert(key, child).is_some() {
                        return Err(
                            "Two fields would have the same name after hiding private values. Check the server result.",
                        );
                    }
                }
            }
            Value::String(text) => match field {
                Field::Kind
                    if matches!(
                        text.as_str(),
                        "text"
                            | "image"
                            | "audio"
                            | "resource"
                            | "resource_link"
                            | "user"
                            | "assistant"
                            | "object"
                            | "number"
                            | "integer"
                            | "array"
                            | "string"
                            | "boolean"
                            | "null"
                            | "debug"
                            | "info"
                            | "notice"
                            | "warning"
                            | "error"
                            | "critical"
                            | "alert"
                            | "emergency"
                    ) => {}
                Field::Kind | Field::Identifier => self.identifier(text)?,
                Field::Address => self.identifier(text).map_err(
                    |_| "The resource address contains a private value. Check the server’s resource settings.",
                )?,
                Field::Structured => self.text(text, true),
                Field::ToolName => self.check_identifier(text, true)?,
                Field::Text => self.content_text(text)?,
                Field::Binary => self.binary(text)?,
                Field::Literal => {}
                _ => self.text(text, false),
            },
            _ => {}
        }
        Ok(())
    }
}

fn valid_envelope(message: &Value) -> bool {
    if message["jsonrpc"] != "2.0" || message.get("id").is_some_and(|id| !id.is_number() && !id.is_string()) {
        return false;
    }
    let result = message.get("result");
    let error = message.get("error");
    if let Some(method) = message.get("method") {
        return method.as_str().is_some_and(|name| !name.is_empty()) && result.is_none() && error.is_none();
    }
    message.get("id").is_some()
        && result.is_some() != error.is_some()
        && error.is_none_or(|data| data["code"].is_i64() && data["message"].is_string())
}

pub(super) fn redact(message: &mut Value, values: &Values) -> Result<()> {
    protect(message, values, false)
}

pub(super) fn redact_http(message: &mut Value, values: &Values) -> Result<()> {
    protect(message, values, true)
}

pub(super) fn server_request(
    mut message: Value,
    values: &Values,
    headers: bool,
    reject: impl FnOnce(&Value) -> Result<()>,
) -> Result<Option<Value>> {
    let id = message.get("id").cloned();
    match protect(&mut message, values, headers) {
        Ok(()) => Ok(Some(message)),
        Err(PROTOCOL) => Err(PROTOCOL),
        Err(reason) => {
            if let Some(id) = id {
                reject(&super::error(&id, -32000, reason))?;
            }
            Ok(None)
        }
    }
}

fn protect(message: &mut Value, values: &Values, headers: bool) -> Result<()> {
    if !valid_envelope(message) {
        return Err(PROTOCOL);
    }
    if values.is_empty() {
        return Ok(());
    }
    let mut mask = Mask {
        values: Vec::new(),
        binary_patterns: OnceCell::new(),
    };
    for (key, value) in values {
        let kind = if headers && validation::toolset_header(key, value.as_str()) {
            Protection::ToolsetHeader
        } else if headers || validation::sensitive_variable(key, value.as_str()) {
            Protection::Private
        } else {
            Protection::Setting
        };
        for part in credential_parts(key, value.as_str()) {
            mask.values.push((part, kind));
        }
    }
    mask.values
        .sort_unstable_by_key(|secret| std::cmp::Reverse(secret.0.len()));
    mask.apply(message, Field::Envelope)
}

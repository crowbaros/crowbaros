// SPDX-License-Identifier: MIT

use super::{PROTOCOL, Result, Values, credential_parts, exposes, matches_at, validation, whole_word};
use serde_json::Value;

const CONFLICT: &str = "The server used a private value in an MCP identifier. Check its tool names and schemas.";

struct Mask<'a> {
    values: Vec<(&'a str, bool)>,
}

#[derive(Clone, Copy)]
enum Field {
    Envelope,
    Body,
    Definition,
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
            (Body, "tools" | "prompts" | "resources" | "resourceTemplates" | "serverInfo" | "arguments" | "roots") => {
                Definition
            }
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
    fn text(&self, text: &mut String) {
        for &(secret, private) in &self.values {
            let mut output = String::new();
            let mut start = 0;
            for (at, _) in text.match_indices(secret) {
                if whole_word(text, secret, at) || (private && matches_at(text, secret, at)) {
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
        if self
            .values
            .iter()
            .any(|(secret, private)| *private && exposes(text, secret))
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
                self.text(key);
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
                    self.apply(&mut child, kind)?;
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
                Field::Structured
                    if self.values.iter().any(|(v, _)| *v == text.as_str()) && self.identifier(text).is_ok() => {}
                Field::Literal => {}
                _ => self.text(text),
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

fn protect(message: &mut Value, values: &Values, headers: bool) -> Result<()> {
    if !valid_envelope(message) {
        return Err(PROTOCOL);
    }
    if values.is_empty() {
        return Ok(());
    }
    let mut mask = Mask { values: Vec::new() };
    for (key, value) in values {
        let private = headers || validation::sensitive_variable(key, value.as_str());
        for part in credential_parts(key, value.as_str()) {
            mask.values.push((part, private));
        }
    }
    mask.values
        .sort_unstable_by_key(|secret| std::cmp::Reverse(secret.0.len()));
    mask.apply(message, Field::Envelope)
}

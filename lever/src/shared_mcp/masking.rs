// SPDX-License-Identifier: MIT

mod field;

use super::{PROTOCOL, Result, Values, credential_parts, exposes, matches_at, validation, whole_word};
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use field::Field;
use serde_json::Value;
use std::cell::OnceCell;
use zeroize::Zeroizing;

const BINARY: &str = "The server sent binary data Lever could not safely forward. Check the resource.";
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

impl Mask<'_> {
    fn binary(&self, encoded: &str) -> Result<()> {
        if self.values.iter().all(|(_, kind)| !kind.private()) {
            return Ok(());
        }
        self.identifier(encoded).map_err(|_| BINARY)?;
        let engine = if encoded.ends_with('=') {
            STANDARD
        } else {
            STANDARD_NO_PAD
        };
        let decoded = Zeroizing::new(engine.decode(encoded).map_err(|_| BINARY)?);
        let patterns = self.binary_patterns.get_or_init(|| {
            AhoCorasick::builder()
                .kind(Some(AhoCorasickKind::ContiguousNFA))
                .build(
                    self.values
                        .iter()
                        .filter_map(|(value, kind)| kind.private().then_some(value.as_bytes())),
                )
                .map_err(|_| BINARY)
        });
        if patterns.as_ref().map_err(|_| BINARY)?.is_match(decoded.as_slice()) {
            return Err(BINARY);
        }
        Ok(())
    }

    fn content_text(&self, text: &mut String) -> Result<()> {
        if let Ok(mut document) = serde_json::from_str::<Value>(text) {
            if self.identifier(text).is_err() || text.contains('\\') {
                self.apply(&mut document, Field::Structured)?;
                let output = serde_json::to_string(&document).map_err(|_| PROTOCOL)?;
                self.identifier(&output)?;
                *text = output;
            }
        } else {
            self.text(text, false);
        }
        Ok(())
    }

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

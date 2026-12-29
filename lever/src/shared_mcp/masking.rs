// SPDX-License-Identifier: MIT

mod field;

use super::{PROTOCOL, Result, Values, credential_parts, exposes, matches_at, validation, whole_word};
use aho_corasick::{AhoCorasick, AhoCorasickKind};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use field::Field;
use serde::de::IgnoredAny;
use serde_json::{Deserializer, Value};
use std::cell::OnceCell;
use zeroize::Zeroizing;

const JSON_DATA: &str = "The result contains private data Lever cannot safely hide in JSON. Check the server’s output.";
const BINARY: &str = "The server sent binary data Lever could not safely forward. Check the resource.";
const CONFLICT: &str = "The server used a private value in an MCP identifier. Check its tool names and schemas.";

#[derive(Clone, Copy)]
enum Protection {
    Private,
    Setting,
    ToolComponent,
    Scalar,
}

impl Protection {
    fn private(self) -> bool {
        !matches!(self, Self::Setting)
    }

    fn protect_data(self) -> bool {
        matches!(self, Self::Private | Self::ToolComponent)
    }

    fn conflicts(self, value: &str, text: &str, tool_name: bool) -> bool {
        if tool_name && matches!(self, Self::ToolComponent) && text != value {
            let separator = |ch| matches!(ch, '-' | '_' | '.');
            return text.match_indices(value).any(|(at, _)| {
                !text[..at].chars().next_back().is_none_or(separator)
                    || !text[at + value.len()..].chars().next().is_none_or(separator)
            });
        }
        self.private() && exposes(text, value)
    }
}

struct Mask<'a> {
    values: Vec<(&'a str, Protection)>,
    binary_patterns: OnceCell<Result<AhoCorasick>>,
}

impl Mask<'_> {
    fn private_data(&self, text: &str) -> bool {
        self.values
            .iter()
            .any(|(value, kind)| kind.protect_data() && exposes(text, value))
    }

    fn binary(&self, encoded: &str) -> Result<()> {
        if self.values.iter().all(|(_, kind)| !kind.protect_data()) {
            return Ok(());
        }
        let compact;
        let body = if encoded.bytes().any(|b| b.is_ascii_whitespace()) {
            compact = Zeroizing::new(encoded.chars().filter(|c| !c.is_ascii_whitespace()).collect::<String>());
            compact.as_str()
        } else {
            encoded
        };
        if self.private_data(encoded) || (body.len() != encoded.len() && self.private_data(body)) {
            return Err(BINARY);
        }
        let engine = match (body.contains(['-', '_']), body.ends_with('=')) {
            (true, true) => URL_SAFE,
            (true, false) => URL_SAFE_NO_PAD,
            (false, true) => STANDARD,
            (false, false) => STANDARD_NO_PAD,
        };
        let decoded = Zeroizing::new(engine.decode(body).map_err(|_| BINARY)?);
        let patterns = self.binary_patterns.get_or_init(|| {
            AhoCorasick::builder()
                .kind(Some(AhoCorasickKind::ContiguousNFA))
                .build(
                    self.values
                        .iter()
                        .filter_map(|(value, kind)| kind.protect_data().then_some(value.as_bytes())),
                )
                .map_err(|_| BINARY)
        });
        if patterns.as_ref().map_err(|_| BINARY)?.is_match(decoded.as_slice()) {
            return Err(BINARY);
        }
        Ok(())
    }

    fn content_text(&self, text: &mut String) -> Result<()> {
        if serde_json::from_str::<IgnoredAny>(text).is_err() {
            self.text(text, false);
            return Ok(());
        }
        if !text.trim_start().starts_with(['{', '[', '"']) {
            if self.private_data(text) {
                self.text(text, true);
            }
            return Ok(());
        }
        if self
            .values
            .iter()
            .any(|(secret, kind)| kind.private() && secret.contains('"') && exposes(text, secret))
        {
            return Err(JSON_DATA);
        }
        if self.identifier(text).is_ok() && !text.contains('\\') {
            return Ok(());
        }
        let mut output = String::new();
        let mut kept = 0;
        let mut cursor = 0;
        while let Some(offset) = text[cursor..].find('"') {
            let start = cursor + offset;
            if self.private_data(&text[cursor..start]) {
                return Err(JSON_DATA);
            }
            let mut tokens = Deserializer::from_str(&text[start..]).into_iter::<String>();
            let mut decoded = Zeroizing::new(tokens.next().ok_or(JSON_DATA)?.map_err(|_| JSON_DATA)?);
            cursor = start + tokens.byte_offset();
            if self.identifier(&decoded).is_ok() {
                self.identifier(&text[start + 1..cursor - 1]).map_err(|_| JSON_DATA)?;
                continue;
            }
            if text[cursor..].trim_start().starts_with(':') {
                return Err(JSON_DATA);
            }
            self.text(&mut decoded, true);
            self.identifier(&decoded).map_err(|_| JSON_DATA)?;
            output.push_str(&text[kept..start]);
            output.push_str(&serde_json::to_string(decoded.as_str()).map_err(|_| JSON_DATA)?);
            kept = cursor;
        }
        if self.private_data(&text[cursor..]) {
            return Err(JSON_DATA);
        }
        if kept != 0 {
            output.push_str(&text[kept..]);
            *text = output;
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
                Field::Dialect if field::standard_dialect(text) => {}
                Field::Kind | Field::Identifier | Field::Dialect => self.identifier(text)?,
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
            Value::Number(_) | Value::Bool(_) | Value::Null
                if matches!(field, Field::Structured | Field::Identifier) && self.private_data(&value.to_string()) =>
            {
                return Err(if matches!(field, Field::Identifier) {
                    CONFLICT
                } else {
                    JSON_DATA
                });
            }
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
        let kind = if !headers && !validation::sensitive_variable(key, value.as_str()) {
            Protection::Setting
        } else if validation::tool_component(key, value.as_str(), headers) {
            Protection::ToolComponent
        } else if validation::ordinary_scalar(key, value.as_str(), headers) {
            Protection::Scalar
        } else {
            Protection::Private
        };
        for part in credential_parts(key, value.as_str()) {
            mask.values.push((part, kind));
        }
    }
    mask.values
        .sort_unstable_by_key(|secret| std::cmp::Reverse(secret.0.len()));
    mask.apply(message, Field::Envelope)
}

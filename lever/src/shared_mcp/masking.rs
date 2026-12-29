// SPDX-License-Identifier: MIT

mod field;
mod json;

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

const COLLISION: &str = "Two fields would have the same name after hiding private values. Check the server result.";
const JSON_DATA: &str = "The result contains private data Lever cannot safely hide in JSON. Check the server’s output.";
const BINARY: &str = "The server sent binary data Lever could not safely forward. Check the resource.";
const CONFLICT: &str = "The server used a private value in an MCP identifier. Check its tool names and schemas.";

#[derive(Clone, Copy)]
enum Protection {
    Private,
    Setting,
    Service,
    Toolset,
    Scalar,
}

impl Protection {
    fn private(self) -> bool {
        !matches!(self, Self::Setting)
    }

    fn protect_data(self) -> bool {
        matches!(self, Self::Private | Self::Service | Self::Toolset)
    }

    fn conflicts(self, value: &str, text: &str, field: Field) -> bool {
        if matches!(field, Field::Choice) {
            return self.protect_data() && exposes(text, value);
        }
        if (matches!(field, Field::ToolName) && matches!(self, Self::Service | Self::Toolset) && text != value)
            || (matches!(field, Field::ServerName) && matches!(self, Self::Service))
        {
            return !validation::complete_components(text, value);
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

    fn check_encoded_string(&self, raw: &str, key: bool) -> Result<()> {
        if raw.contains('\\')
            && self.values.iter().any(|(value, kind)| {
                let private = if key { kind.protect_data() } else { kind.private() };
                private
                    && raw
                        .match_indices(value)
                        .any(|(at, _)| matches_at(raw, value, at) && !json::escape_syntax(raw, at, value.len()))
            })
        {
            return Err(JSON_DATA);
        }
        Ok(())
    }

    fn json_string(&self, decoded: &str, raw: &str, key: bool, keys: &mut json::ObjectKeys) -> Result<Option<String>> {
        let field = if key { Field::Choice } else { Field::Identifier };
        if self.check_identifier(decoded, field).is_ok() {
            self.check_encoded_string(raw, key)?;
            if key && !keys.accepts(decoded, decoded) {
                return Err(COLLISION);
            }
            return Ok(None);
        }
        let mut masked = Zeroizing::new(decoded.to_owned());
        if key {
            self.text(&mut masked, Protection::protect_data);
        } else {
            self.text(&mut masked, Protection::private);
        }
        self.check_identifier(&masked, field).map_err(|_| JSON_DATA)?;
        if key && !keys.accepts(&masked, decoded) {
            return Err(COLLISION);
        }
        let token = serde_json::to_string(masked.as_str()).map_err(|_| JSON_DATA)?;
        self.check_encoded_string(&token[1..token.len() - 1], key)?;
        Ok(Some(token))
    }

    fn content_text(&self, text: &mut String) -> Result<()> {
        if serde_json::from_str::<IgnoredAny>(text).is_err() {
            self.text(text, |_| true);
            return Ok(());
        }
        if !text.trim_start().starts_with(['{', '[', '"']) {
            if self.private_data(text) {
                self.text(text, Protection::private);
            }
            return Ok(());
        }
        let spans_tokens = |document: &str| {
            self.values
                .iter()
                .any(|(secret, kind)| kind.private() && secret.contains('"') && exposes(document, secret))
        };
        if spans_tokens(text) {
            return Err(JSON_DATA);
        }
        if self.values.iter().all(|(_, kind)| !kind.private())
            || (!text.contains('\\') && self.identifier(text).is_ok())
        {
            return Ok(());
        }
        let mut keys = json::ObjectKeys::default();
        let mut output = String::new();
        let mut kept = 0;
        let mut cursor = 0;
        while let Some(offset) = text[cursor..].find('"') {
            let start = cursor + offset;
            let syntax = &text[cursor..start];
            if self.private_data(syntax) {
                return Err(JSON_DATA);
            }
            keys.syntax(syntax);
            let mut tokens = Deserializer::from_str(&text[start..]).into_iter::<json::Token>();
            let token = tokens.next().ok_or(JSON_DATA)?.map_err(|_| JSON_DATA)?;
            cursor = start + tokens.byte_offset();
            let raw = &text[start + 1..cursor - 1];
            let key = text[cursor..].trim_start().starts_with(':');
            if key && token.truncated && self.private_data(&token.decoded) {
                return Err(JSON_DATA);
            }
            if let Some(token) = self.json_string(&token.decoded, raw, key, &mut keys)? {
                output.push_str(&text[kept..start]);
                output.push_str(&token);
                kept = cursor;
            }
        }
        if self.private_data(&text[cursor..]) {
            return Err(JSON_DATA);
        }
        if kept != 0 {
            output.push_str(&text[kept..]);
            if spans_tokens(&output) {
                return Err(JSON_DATA);
            }
            *text = output;
        }
        Ok(())
    }

    fn text(&self, text: &mut String, include: impl Fn(Protection) -> bool) {
        for &(secret, kind) in &self.values {
            if !include(kind) {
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
        self.check_identifier(text, Field::Identifier)
    }

    fn check_identifier(&self, text: &str, field: Field) -> Result<()> {
        if self
            .values
            .iter()
            .any(|(secret, kind)| kind.conflicts(secret, text, field))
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
            Field::Properties | Field::Choice => {
                self.check_identifier(key, Field::Choice)?;
                Ok(if matches!(field, Field::Properties) {
                    Field::Schema
                } else {
                    Field::Choice
                })
            }
            Field::Schema | Field::Identifier => {
                self.identifier(key)?;
                Ok(Field::Identifier)
            }
            Field::Structured => {
                self.text(key, Protection::protect_data);
                Ok(Field::Structured)
            }
            _ => {
                self.text(key, |_| true);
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
                        return Err(COLLISION);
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
                Field::Reference if text.starts_with('#') => self.check_identifier(text, Field::Choice)?,
                Field::Kind | Field::Identifier | Field::Dialect | Field::Reference => self.identifier(text)?,
                Field::Address => self.identifier(text).map_err(
                    |_| "The resource address contains a private value. Check the server’s resource settings.",
                )?,
                Field::Structured => self.text(text, Protection::private),
                Field::ToolName | Field::ServerName | Field::Choice => self.check_identifier(text, field)?,
                Field::Text => self.content_text(text)?,
                Field::Binary => self.binary(text)?,
                Field::Literal => {}
                _ => self.text(text, |_| true),
            },
            Value::Number(_) | Value::Bool(_) | Value::Null
                if matches!(
                    field,
                    Field::Structured | Field::Data | Field::Identifier | Field::Choice | Field::Reference
                ) && self.private_data(&value.to_string()) =>
            {
                return Err(
                    if matches!(field, Field::Identifier | Field::Choice | Field::Reference) {
                        CONFLICT
                    } else {
                        JSON_DATA
                    },
                );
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
        let variable = if headers {
            None
        } else {
            validation::Setting::classify(key, value.as_str())
        };
        let kind = match variable {
            Some(validation::Setting::Service) => Protection::Service,
            Some(_) => Protection::Setting,
            None if headers && validation::toolset_header(key, value.as_str()) => Protection::Toolset,
            None if validation::ordinary_scalar(key, value.as_str(), headers) => Protection::Scalar,
            None => Protection::Private,
        };
        for part in credential_parts(key, value.as_str()) {
            mask.values.push((part, kind));
        }
    }
    mask.values
        .sort_unstable_by_key(|secret| std::cmp::Reverse(secret.0.len()));
    mask.apply(message, Field::Envelope)
}

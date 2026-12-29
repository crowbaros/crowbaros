// SPDX-License-Identifier: MIT

mod http;
pub(crate) mod import;
mod local;
mod secrets;
#[cfg(test)]
mod tests;
mod validation;

use crate::keyring::{Keyring, SecretServiceKeyring};
use crate::mcp::McpServerSpec;
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_protocol::lever::{McpTarget, SecretValue, SharedMcpServer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) use secrets::{Change, key_status, keyring_entry};
pub(crate) use validation::validate_servers;

pub(crate) const ENV_SETUP: &str = "CROWBAR_MCP_SERVER";
pub const RUN_SERVER: &str = "mcp-server";
const INVALID: &str = "Check the MCP server settings.";
const FAILED: &str = "The server stopped responding. Check its command or address.";
const PROTOCOL: &str = "The server did not answer in MCP format. Check the command or address.";
const TIMEOUT: &str = "The server took too long to respond. Check its connection and try again.";
const MAX_MESSAGE: u64 = 8 * 1024 * 1024;
const CHECK_TIME: Duration = Duration::from_secs(10);
type Values = BTreeMap<String, SecretValue>;
type Result<T> = std::result::Result<T, &'static str>;

/// The registration a harness receives for a shared server. It carries no keyring values.
pub fn registration(exe: &Path, server: &SharedMcpServer) -> Option<McpServerSpec> {
    let encoded = STANDARD.encode(serde_json::to_vec(server).ok()?);
    let mut env = vec![(ENV_SETUP.into(), encoded)];
    if !server.setup.variables.is_empty()
        && let Some(address) = crate::keyring::session_bus_address()
    {
        env.push(("DBUS_SESSION_BUS_ADDRESS".into(), address));
    }
    Some(McpServerSpec {
        name: server.registered_name(),
        command: exe.to_owned(),
        args: vec![RUN_SERVER.into()],
        env,
        action_permissions: Vec::new(),
    })
}

fn read_message(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut bytes = Vec::new();
    input
        .take(MAX_MESSAGE + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| FAILED)?;
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() as u64 > MAX_MESSAGE {
        return Err("The server sent an MCP message over 8 MiB.");
    }
    serde_json::from_slice(&bytes).map(Some).map_err(|_| PROTOCOL)
}

fn send(output: &mut impl Write, message: &Value) -> Result<()> {
    serde_json::to_writer(&mut *output, message).map_err(|_| FAILED)?;
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .map_err(|_| FAILED)
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Lever","version":"1"}
    }})
}

fn check_exchange(mut exchange: impl FnMut(Value) -> Result<Value>) -> Result<usize> {
    let hello = exchange(initialize())?;
    if hello["jsonrpc"] != "2.0" || hello["id"] != 1 || !hello["result"]["protocolVersion"].is_string() {
        return Err("The server refused MCP initialization. Check its setup and credentials.");
    }
    if !hello["result"]["capabilities"]["tools"].is_object() {
        return Err("This MCP server does not offer tools.");
    }
    exchange(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    let mut count = 0;
    let mut params = json!({});
    let mut cursors = HashSet::new();
    for id in 2..=65 {
        let list = exchange(json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":params}))?;
        if list["jsonrpc"] != "2.0" || list["id"] != id || list.get("error").is_some() {
            return Err("The server could not list its tools. Check its permissions.");
        }
        let tools = list["result"]["tools"].as_array().ok_or(PROTOCOL)?;
        if tools
            .iter()
            .any(|tool| tool["name"].as_str().is_none_or(str::is_empty) || !tool["inputSchema"].is_object())
        {
            return Err("The server sent an incomplete tool definition.");
        }
        count += tools.len();
        let cursor = &list["result"]["nextCursor"];
        if cursor.is_null() {
            return Ok(count);
        }
        let cursor = cursor.as_str().ok_or(PROTOCOL)?;
        if cursor.is_empty() || cursor.len() > 2048 || !cursors.insert(cursor.to_owned()) {
            return Err("The server sent an invalid or repeated page of tools.");
        }
        params = json!({"cursor":cursor});
    }
    Err("The server has more than 64 pages of tools. Check its tool settings.")
}

pub(crate) fn check(server: &SharedMcpServer, keyring: &dyn Keyring) -> Result<usize> {
    let values = secrets::read(server, keyring)?;
    let deadline = Instant::now() + CHECK_TIME;
    match &server.setup.target {
        McpTarget::Command { program, args } => local::check(program, args, &values, deadline),
        McpTarget::Http { address } => {
            let mut client = http::Client::new(address, &values);
            check_exchange(|request| client.exchange(&request, Some(deadline), |_| Ok(())))
        }
    }
}

pub fn run() -> Result<()> {
    let bytes = STANDARD
        .decode(std::env::var(ENV_SETUP).map_err(|_| INVALID)?)
        .map_err(|_| INVALID)?;
    let server: SharedMcpServer = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    validation::validate_servers(std::slice::from_ref(&server)).map_err(|_| INVALID)?;
    let values = secrets::read(&server, &SecretServiceKeyring)?;
    match &server.setup.target {
        McpTarget::Command { program, args } => local::serve(program, args, &values),
        McpTarget::Http { address } => http::Client::new(address, &values).serve(),
    }
}

fn credentials(values: &Values) -> impl Iterator<Item = &str> {
    values.values().flat_map(|value| credential_parts(value.as_str()))
}

fn credential_parts(full: &str) -> impl Iterator<Item = &str> {
    let token = full
        .split_once(' ')
        .filter(|(scheme, _)| {
            ["bearer", "basic", "token"]
                .iter()
                .any(|known| scheme.eq_ignore_ascii_case(known))
        })
        .map(|(_, token)| token.trim());
    std::iter::once(full).chain(token).filter(|part| !part.is_empty())
}

fn exposes(text: &str, secret: &str) -> bool {
    if secret.len() >= 4 {
        return text.contains(secret);
    }
    let bound = |c: char| !c.is_alphanumeric();
    text.match_indices(secret).any(|(at, _)| {
        text[..at].chars().next_back().is_none_or(bound) && text[at + secret.len()..].chars().next().is_none_or(bound)
    })
}

fn redact_text(text: &mut String, secrets: &[&str]) {
    for &secret in secrets {
        if exposes(text, secret) {
            *text = text.replace(secret, "[redacted]");
        }
    }
}

fn redact(value: &mut Value, values: &Values) {
    if values.is_empty() {
        return;
    }
    let mut secrets = credentials(values).collect::<Vec<_>>();
    secrets.sort_unstable_by_key(|secret| std::cmp::Reverse(secret.len()));
    redact_value(value, &secrets);
}

fn redact_value(value: &mut Value, secrets: &[&str]) {
    match value {
        Value::Object(fields) => {
            if fields
                .keys()
                .any(|key| secrets.iter().any(|secret| exposes(key, secret)))
            {
                for (mut key, value) in std::mem::take(fields) {
                    redact_text(&mut key, secrets);
                    fields.insert(key, value);
                }
            }
            for (key, field) in fields {
                if key != "jsonrpc" || field != "2.0" {
                    redact_value(field, secrets);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item, secrets);
            }
        }
        Value::String(text) => redact_text(text, secrets),
        _ => {}
    }
}

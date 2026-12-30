// SPDX-License-Identifier: MIT

mod cache;
mod http;
pub(crate) mod import;
mod local;
mod masking;
mod secrets;
mod session;
#[cfg(test)]
mod tests;
mod tools;
mod validation;

use crate::keyring::SecretServiceKeyring;
use crate::mcp::McpServerSpec;
use base64::{Engine, engine::general_purpose::STANDARD};
use crowbar_protocol::lever::{McpTarget, SecretValue, SharedMcpServer};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) use cache::ToolCache;
use masking::redact;
pub(crate) use secrets::{Change, key_status, keyring_entry};
use tools::Tools;
pub(crate) use validation::{credential_in_prose, credential_marker, validate_servers};

pub(crate) const ENV_SETUP: &str = "CROWBAR_MCP_SERVER";
pub const RUN_SERVER: &str = crate::sys::MCP_SERVER_ARG;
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

fn error(id: &Value, code: i32, message: &'static str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn server_answer(request: &Value) -> Value {
    if request["method"] == "ping" {
        json!({"jsonrpc":"2.0", "id":request["id"], "result":{}})
    } else {
        error(&request["id"], -32601, "This client does not support this request.")
    }
}

fn initialize() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Lever","version":"1"}
    }})
}

fn check_exchange(exchange: impl FnMut(Value, &mut bool) -> Result<Value>) -> Result<Tools> {
    start_exchange(initialize(), exchange)
}

fn start_exchange(hello: Value, mut exchange: impl FnMut(Value, &mut bool) -> Result<Value>) -> Result<Tools> {
    let mut changed_during_setup = false;
    let id = hello["id"].clone();
    let hello = exchange(hello, &mut changed_during_setup)?;
    if hello["jsonrpc"] != "2.0" || hello["id"] != id || !hello["result"]["protocolVersion"].is_string() {
        return Err("The server refused MCP initialization. Check its setup and credentials.");
    }
    if !hello["result"]["capabilities"]["tools"].is_object() {
        return Err("This MCP server does not offer tools.");
    }
    exchange(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        &mut changed_during_setup,
    )?;
    let mut tools = tools::Pages::default().list(exchange)?;
    tools.instructions = hello["result"]["instructions"].as_str().map(str::to_owned);
    Ok(tools)
}

fn discover(server: &SharedMcpServer, values: &Values, deadline: Instant) -> Result<Tools> {
    match &server.setup.target {
        McpTarget::Command { program, args } => local::check(program, args, values, deadline),
        McpTarget::Http { address } => {
            let mut client = http::Client::new(address, values);
            check_exchange(|request, changed| client.discovery(&request, deadline, changed))
        }
    }
}

pub fn run() -> Result<()> {
    let bytes = STANDARD
        .decode(std::env::var(ENV_SETUP).map_err(|_| INVALID)?)
        .map_err(|_| INVALID)?;
    let server: SharedMcpServer = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    validation::validate_servers(std::slice::from_ref(&server)).map_err(|_| INVALID)?;
    if !server.setup.enabled {
        return Err("This server is turned off. Turn it on in Settings to use it.");
    }
    let mut values = secrets::read(&server, &SecretServiceKeyring);
    let mut cache = ToolCache::from_env().session(&server, values.as_ref().unwrap_or(&Values::new()));
    let opening = if server.setup.start_with_session {
        None
    } else {
        let mut waiting = session::Waiting::default();
        loop {
            let Some(opening) = waiting.wait(
                &server,
                &mut cache,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout().lock(),
            )?
            else {
                return Ok(());
            };
            if values.is_err() {
                values = secrets::read(&server, &SecretServiceKeyring);
            }
            if let Err(reason) = &values {
                opening.fail(reason)?;
            } else if Instant::now() >= opening.deadline {
                opening.fail(TIMEOUT)?;
            } else {
                break Some(opening);
            }
        }
    };
    let values = values?;
    match &server.setup.target {
        McpTarget::Command { program, args } => local::serve(program, args, values, opening, cache),
        McpTarget::Http { address } => http::Client::new(address, &values).serve(opening, cache),
    }
}

fn credentials(values: &Values) -> impl Iterator<Item = &str> {
    values
        .iter()
        .flat_map(|(name, value)| credential_parts(name, value.as_str()))
}

fn credential_parts<'a>(name: &str, full: &'a str) -> impl Iterator<Item = &'a str> {
    let trimmed = full.trim();
    let token = trimmed
        .split_once(' ')
        .filter(|(scheme, _)| {
            ["bearer", "basic", "token"]
                .iter()
                .any(|known| scheme.eq_ignore_ascii_case(known))
        })
        .map(|(_, token)| token.trim());
    let cookies = name
        .eq_ignore_ascii_case("cookie")
        .then_some(trimmed)
        .into_iter()
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.split_once('=').map(|(_, value)| value.trim().trim_matches('"')));
    std::iter::once(full)
        .chain((trimmed != full).then_some(trimmed))
        .chain(token)
        .chain(cookies)
        .filter(|part| !part.is_empty())
}

fn matches_at(text: &str, secret: &str, at: usize) -> bool {
    secret.len() >= 4 || whole_word(text, secret, at)
}

fn whole_word(text: &str, secret: &str, at: usize) -> bool {
    let bound = |c: char| !c.is_alphanumeric();
    text[..at].chars().next_back().is_none_or(bound) && text[at + secret.len()..].chars().next().is_none_or(bound)
}

fn exposes(text: &str, secret: &str) -> bool {
    text.match_indices(secret).any(|(at, _)| matches_at(text, secret, at))
}

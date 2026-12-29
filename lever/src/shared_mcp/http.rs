// SPDX-License-Identifier: MIT

use super::{FAILED, MAX_MESSAGE, PROTOCOL, Result, TIMEOUT, Values, read_message, redact, send};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};
use std::time::{Duration, Instant};

pub(super) struct Client<'a> {
    address: &'a str,
    values: &'a Values,
    session: Option<String>,
    version: Option<String>,
}

fn response_event(input: impl Read, id: &Value, mut notify: impl FnMut(Value) -> Result<()>) -> Result<Value> {
    let reader = BufReader::new(input.take(MAX_MESSAGE + 1));
    let mut data = String::new();
    for line in reader.lines() {
        let line = line.map_err(|_| FAILED)?;
        if let Some(part) = line.strip_prefix("data:") {
            data.push_str(part.trim_start());
            data.push('\n');
        } else if line.is_empty() && !data.is_empty() {
            let message: Value = serde_json::from_str(&data).map_err(|_| PROTOCOL)?;
            if message.get("id") == Some(id) && message.get("method").is_none() {
                return Ok(message);
            }
            if message.get("method").is_some() && message.get("id").is_none() {
                notify(message)?;
            }
            data.clear();
        }
    }
    Err(PROTOCOL)
}

impl<'a> Client<'a> {
    pub(super) fn new(address: &'a str, values: &'a Values) -> Self {
        Self {
            address,
            values,
            session: None,
            version: None,
        }
    }

    pub(super) fn exchange(
        &mut self,
        request: &Value,
        deadline: Option<Instant>,
        notify: impl FnMut(Value) -> Result<()>,
    ) -> Result<Value> {
        let remaining = deadline.map_or(Duration::from_secs(210), |end| {
            end.saturating_duration_since(Instant::now())
        });
        if remaining.is_zero() {
            return Err(TIMEOUT);
        }
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(remaining))
            .build()
            .new_agent();
        let mut post = agent
            .post(self.address)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (name, value) in self.values {
            post = post.header(name.as_str(), value.as_str());
        }
        if let Some(session) = &self.session {
            post = post.header("Mcp-Session-Id", session.as_str());
        }
        if let Some(version) = &self.version {
            post = post.header("Mcp-Protocol-Version", version.as_str());
        }
        let mut response = post.send(request.to_string().as_bytes()).map_err(|error| match error {
            ureq::Error::Timeout(_) => TIMEOUT,
            _ => "Could not reach this server. Check its address and the connection.",
        })?;
        match response.status().as_u16() {
            200..=299 => {}
            300..=399 => return Err("The server redirected the request. Enter its final address."),
            401 | 403 => return Err("The server refused access. Check its HTTP headers and credentials."),
            404 => return Err("MCP endpoint not found. Check the server address."),
            _ => return Err("The server returned an HTTP error. Check the address and server status."),
        }
        let Some(id) = request.get("id") else {
            return Ok(Value::Null);
        };
        let stream = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|kind| kind.starts_with("text/event-stream"));
        let value = if stream {
            response_event(response.body_mut().as_reader(), id, notify)?
        } else {
            let bytes = response
                .body_mut()
                .with_config()
                .limit(MAX_MESSAGE)
                .read_to_vec()
                .map_err(|_| FAILED)?;
            serde_json::from_slice(&bytes).map_err(|_| PROTOCOL)?
        };
        if value.get("id") != Some(id) || value.get("method").is_some() {
            return Err(PROTOCOL);
        }
        if request["method"] == "initialize" {
            self.session = response
                .headers()
                .get("mcp-session-id")
                .and_then(|s| s.to_str().ok())
                .map(str::to_owned);
            self.version = value["result"]["protocolVersion"].as_str().map(str::to_owned);
        }
        Ok(value)
    }

    pub(super) fn serve(&mut self) -> Result<()> {
        let mut input = std::io::stdin().lock();
        let mut output = std::io::stdout().lock();
        while let Some(request) = read_message(&mut input)? {
            let values = self.values;
            let mut write = |mut message: Value| {
                redact(&mut message, values);
                send(&mut output, &message)
            };
            if request["method"] == "server/discover" {
                write(json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32601,"message":"Use initialize."}}))?;
                continue;
            }
            let reply = self.exchange(&request, None, &mut write);
            if let Some(id) = request.get("id") {
                write(reply.unwrap_or_else(
                    |reason| json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":reason}}),
                ))?;
            }
        }
        Ok(())
    }
}

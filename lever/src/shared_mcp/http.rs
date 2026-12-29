// SPDX-License-Identifier: MIT

mod live;

use super::{
    FAILED, MAX_MESSAGE, PROTOCOL, Result, TIMEOUT, Values,
    masking::{redact_http, server_request},
    server_answer,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EXPIRED: &str = "The MCP session expired. The request was not repeated. Check the result before trying again.";

struct Endpoint {
    address: String,
    values: Values,
}

#[derive(Clone)]
pub(super) struct Client {
    endpoint: Arc<Endpoint>,
    session: Option<String>,
    version: Option<String>,
    capabilities: Value,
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
            if !data.trim().is_empty() {
                let message: Value = serde_json::from_str(&data).map_err(|_| PROTOCOL)?;
                if message.get("method").is_none() {
                    return if message.get("id") == Some(id) {
                        Ok(message)
                    } else {
                        Err(PROTOCOL)
                    };
                }
                notify(message)?;
            }
            data.clear();
        }
    }
    Err(PROTOCOL)
}

impl Client {
    pub(super) fn new(address: &str, values: &Values) -> Self {
        Self {
            endpoint: Arc::new(Endpoint {
                address: address.to_owned(),
                values: values.clone(),
            }),
            session: None,
            version: None,
            capabilities: Value::Null,
        }
    }

    fn post(&self, request: &Value, deadline: Option<Instant>) -> Result<ureq::http::Response<ureq::Body>> {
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
            .post(&self.endpoint.address)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        for (name, value) in &self.endpoint.values {
            post = post.header(name.as_str(), value.as_str());
        }
        if let Some(session) = &self.session {
            post = post.header("Mcp-Session-Id", session.as_str());
        }
        if let Some(version) = &self.version {
            post = post.header("Mcp-Protocol-Version", version.as_str());
        }
        let response = post.send(request.to_string().as_bytes()).map_err(|error| match error {
            ureq::Error::Timeout(_) => TIMEOUT,
            _ => "Could not reach this server. Check its address and the connection.",
        })?;
        match response.status().as_u16() {
            200..=299 => {}
            300..=399 => return Err("The server redirected the request. Enter its final address."),
            401 | 403 => return Err("The server refused access. Check its HTTP headers and credentials."),
            404 if self.session.is_some() => return Err(EXPIRED),
            404 => return Err("MCP endpoint not found. Check the server address."),
            _ => return Err("The server returned an HTTP error. Check the address and server status."),
        }
        Ok(response)
    }

    fn supports(&self, message: &Value) -> bool {
        let Some(method) = message["method"].as_str() else {
            return false;
        };
        let capability = match method {
            "roots/list" => "roots",
            "sampling/createMessage" => "sampling",
            "elicitation/create" => "elicitation",
            _ => return false,
        };
        self.capabilities[capability].is_object()
    }

    pub(super) fn exchange(
        &mut self,
        request: &Value,
        deadline: Option<Instant>,
        mut notify: impl FnMut(Value) -> Result<()>,
    ) -> Result<Value> {
        let hello = request["method"] == "initialize";
        let mut init;
        let request = if hello {
            self.session = None;
            self.version = None;
            self.capabilities = Value::Null;
            init = request.clone();
            let capabilities = &mut init["params"]["capabilities"];
            if let Some(map) = capabilities.as_object_mut() {
                map.retain(|key, v| matches!(key.as_str(), "roots" | "sampling" | "elicitation") && v.is_object());
            } else {
                *capabilities = json!({});
            }
            &init
        } else {
            request
        };
        let mut response = self.post(request, deadline)?;
        let Some(id) = request.get("id").filter(|_| request.get("method").is_some()) else {
            return Ok(Value::Null);
        };
        if hello {
            self.session = response
                .headers()
                .get("mcp-session-id")
                .and_then(|s| s.to_str().ok())
                .map(str::to_owned);
        }
        let stream = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|kind| {
                kind.split(';')
                    .next()
                    .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
            });
        let mut value = if stream {
            response_event(response.body_mut().as_reader(), id, |message| {
                let Some(message) = server_request(message, &self.endpoint.values, true, |reply| {
                    self.post(reply, deadline).map(|_| ())
                })?
                else {
                    return Ok(());
                };
                if message.get("id").is_some() && !self.supports(&message) {
                    self.post(&server_answer(&message), deadline)?;
                    return Ok(());
                }
                notify(message)
            })?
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
        redact_http(&mut value, &self.endpoint.values)?;
        if hello && value["result"].is_object() {
            self.version = value["result"]["protocolVersion"].as_str().map(str::to_owned);
            self.capabilities = request["params"]["capabilities"].clone();
        }
        Ok(value)
    }
}

// SPDX-License-Identifier: MIT

use super::{
    CHECK_TIME, FAILED, PROTOCOL, Result, SharedMcpServer, TIMEOUT, Tools, cache::SessionCache, error, read_message,
    send, tools,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

pub(super) const STARTING_LIMIT: usize = 32;
const TOO_MANY: &str = "Too many pending requests. Wait for one to finish.";

pub(super) struct Opening {
    pub(super) hello: Value,
    first: Value,
    listed: Option<[u8; 32]>,
    pub(super) deadline: Instant,
}

impl Opening {
    pub(super) fn fail(&self, reason: &'static str) -> Result<()> {
        send(&mut std::io::stdout().lock(), &error(&self.first["id"], -32000, reason))
    }
}

#[derive(Default)]
pub(super) struct Waiting {
    hello: Option<Value>,
    listed: Option<[u8; 32]>,
}

impl Waiting {
    pub(super) fn wait(
        &mut self,
        server: &SharedMcpServer,
        cache: &mut SessionCache,
        input: &mut impl BufRead,
        output: &mut impl Write,
    ) -> Result<Option<Opening>> {
        while let Some(request) = read_message(input)? {
            let Some(id) = request.get("id") else { continue };
            if request["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) {
                return Err(PROTOCOL);
            }
            let reply = match request["method"].as_str() {
                Some("initialize") => {
                    let version = request["params"]["protocolVersion"].as_str().ok_or(PROTOCOL)?;
                    let mut reply = json!({"jsonrpc":"2.0","id":id,"result":{
                        "protocolVersion":version, "capabilities":{"tools":{"listChanged":true}},
                        "serverInfo":{"name":server.setup.name,"version":"1"}
                    }});
                    if let Ok(tools) = cache.load() {
                        if let Some(instructions) = tools.instructions.as_deref() {
                            reply["result"]["instructions"] = json!(instructions);
                        }
                        cache.remember(tools);
                    }
                    self.hello = Some(request);
                    reply
                }
                Some("ping") => super::server_answer(&request),
                _ if self.hello.is_none() => error(id, -32002, "Initialize this MCP server first."),
                Some("tools/list") => match cache.load() {
                    Ok(tools) => {
                        let reply = tools.reply(&request);
                        self.listed = Some(tools.fingerprint()?);
                        cache.remember(tools);
                        reply
                    }
                    Err(reason) => error(id, -32000, reason),
                },
                Some("tools/call") if request["params"]["name"].as_str().is_some_and(|name| !name.is_empty()) => {
                    return Ok(Some(Opening {
                        hello: self.hello.clone().ok_or(PROTOCOL)?,
                        first: request,
                        listed: self.listed,
                        deadline: Instant::now() + CHECK_TIME,
                    }));
                }
                Some("tools/call") => error(id, -32602, "Choose a tool from the server’s list."),
                _ => error(id, -32601, "This server offers tools only."),
            };
            send(output, &reply)?;
        }
        Ok(None)
    }
}

pub(super) enum Event<T, C> {
    Input(Result<Option<Value>>),
    Ready(Result<(C, Tools)>),
    Server(T),
}

pub(super) struct Inbox<T, C> {
    pub(super) tx: SyncSender<Event<T, C>>,
    pub(super) rx: Receiver<Event<T, C>>,
    pub(super) queued: VecDeque<Value>,
    pub(super) list: LiveList,
}

impl<T: Send + 'static, C: Send + 'static> Inbox<T, C> {
    pub(super) fn new(cache: SessionCache) -> Result<Self> {
        let (tx, rx) = sync_channel(8);
        let requests = tx.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let mut input = std::io::stdin().lock();
                loop {
                    let request = read_message(&mut input);
                    let last = !matches!(request, Ok(Some(_)));
                    if requests.send(Event::Input(request)).is_err() || last {
                        return;
                    }
                }
            })
            .map_err(|_| FAILED)?;
        Ok(Self {
            tx,
            rx,
            queued: VecDeque::new(),
            list: LiveList { cache, current: None },
        })
    }

    pub(super) fn open(
        &mut self,
        opening: Opening,
        output: &mut impl Write,
        connect: impl FnOnce(Value, Instant) -> Result<(C, Tools)> + Send + 'static,
    ) -> Result<Option<C>> {
        let Opening {
            hello,
            first,
            deadline,
            listed,
        } = opening;
        self.queued.push_back(first);
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send(Event::Ready(connect(hello, deadline)));
            })
            .map_err(|_| FAILED)?;
        let reason = loop {
            match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::Input(request)) => {
                    let Some(request) = request? else { return Ok(None) };
                    if request["method"] == "notifications/cancelled" {
                        self.queued
                            .retain(|q| q.get("id") != request["params"].get("requestId"));
                        if self.queued.is_empty() {
                            return Ok(None);
                        }
                    } else if self.queued.len() >= STARTING_LIMIT {
                        if let Some(id) = request.get("id") {
                            send(output, &error(id, -32000, TOO_MANY))?;
                        }
                    } else if request.get("id").is_some() {
                        self.queued.push_back(request);
                    }
                }
                Ok(Event::Ready(Ok((client, tools)))) => {
                    let changed = match listed {
                        Some(old) => old != tools.fingerprint()?,
                        None => false,
                    };
                    self.list.update(tools, changed, output)?;
                    return Ok(Some(client));
                }
                Ok(Event::Ready(Err(reason))) => break reason,
                Ok(Event::Server(_)) => break PROTOCOL,
                Err(_) => break TIMEOUT,
            }
            if Instant::now() >= deadline {
                break TIMEOUT;
            }
        };
        for request in &self.queued {
            send(output, &error(&request["id"], -32000, reason))?;
        }
        Ok(None)
    }
}

pub(super) struct LiveList {
    cache: SessionCache,
    current: Option<Tools>,
}

impl LiveList {
    pub(super) fn update(&mut self, mut tools: Tools, notify: bool, output: &mut impl Write) -> Result<()> {
        if let Some(previous) = &self.current {
            tools.instructions.clone_from(&previous.instructions);
        }
        let _ = self.cache.save(&tools);
        self.current = Some(tools);
        if notify {
            send(output, &json!({"jsonrpc":"2.0", "method":tools::CHANGED}))?;
        }
        Ok(())
    }

    pub(super) fn handled(&self, request: &Value, output: &mut impl Write) -> Result<bool> {
        let Some(tools) = &self.current else { return Ok(false) };
        let Some(id) = request.get("id") else { return Ok(false) };
        let reply = match request["method"].as_str() {
            Some("tools/list") => tools.reply(request),
            Some("tools/call") if !tools.contains(&request["params"]["name"]) => error(id, -32602, tools::MISSING),
            _ => return Ok(false),
        };
        send(output, &reply)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_mcp::{ToolCache, Values};
    use std::time::Duration;

    fn opening() -> Opening {
        Opening {
            hello: super::super::initialize(),
            first: json!({"jsonrpc":"2.0","method":"tools/call","id":"first","params":{"name":"read"}}),
            deadline: Instant::now() + Duration::from_millis(100),
            listed: None,
        }
    }

    fn inbox() -> Inbox<(), ()> {
        let (tx, rx) = sync_channel(8);
        let server = serde_json::from_value(json!({
            "id":"0123456789ab","revision":"1".repeat(32),
            "setup":{"name":"books","enabled":true,"target":{"transport":"command","program":"books"}}
        }))
        .unwrap();
        Inbox {
            tx,
            rx,
            queued: VecDeque::new(),
            list: LiveList {
                cache: ToolCache::default().session(&server, &Values::new()),
                current: None,
            },
        }
    }

    #[test]
    fn shared_mcp_times_out_every_waiting_call_except_the_cancelled_one_without_replaying_any() {
        let mut inbox = inbox();
        let mut output = Vec::new();
        for request in [
            json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":"read"}}),
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"first"}}),
            json!({"jsonrpc":"2.0","method":"tools/call","id":3,"params":{"name":"read"}}),
        ] {
            inbox.tx.send(Event::Input(Ok(Some(request)))).unwrap();
        }
        let (finish, gate) = sync_channel::<()>(0);
        let ready = inbox
            .open(opening(), &mut output, move |_, _| {
                let _ = gate.recv_timeout(Duration::from_secs(5));
                Ok(((), Tools::default()))
            })
            .unwrap();
        drop(finish);
        assert!(ready.is_none());
        let replies = output
            .lines()
            .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            replies,
            [error(&json!(2), -32000, TIMEOUT), error(&json!(3), -32000, TIMEOUT)]
        );
    }
}

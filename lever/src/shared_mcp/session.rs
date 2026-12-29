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
                    if let Ok(tools) = cache.load()
                        && let Some(instructions) = tools.instructions.as_deref()
                    {
                        reply["result"]["instructions"] = json!(instructions);
                    }
                    self.hello = Some(request);
                    reply
                }
                Some("ping") => super::server_answer(&request),
                _ if self.hello.is_none() => error(id, -32002, "Initialize this MCP server first."),
                _ => {
                    if let Some(first) = standby(cache, request, &mut self.listed, output)? {
                        return Ok(Some(Opening {
                            hello: self.hello.clone().ok_or(PROTOCOL)?,
                            first,
                            listed: self.listed,
                            deadline: Instant::now() + CHECK_TIME,
                        }));
                    }
                    continue;
                }
            };
            send(output, &reply)?;
        }
        Ok(None)
    }
}

fn standby(
    cache: &mut SessionCache,
    request: Value,
    listed: &mut Option<[u8; 32]>,
    output: &mut impl Write,
) -> Result<Option<Value>> {
    let Some(id) = request.get("id") else { return Ok(None) };
    if request["jsonrpc"] != "2.0" || !(id.is_string() || id.is_number()) {
        return Err(PROTOCOL);
    }
    let reply = match request["method"].as_str() {
        Some("ping") => super::server_answer(&request),
        Some("tools/list") => match cache.load() {
            Ok(tools) => {
                *listed = Some(tools.fingerprint()?);
                tools.reply(&request)
            }
            Err(reason) => error(id, -32000, reason),
        },
        Some("tools/call") if request["params"]["name"].as_str().is_some_and(|name| !name.is_empty()) => {
            return Ok(Some(request));
        }
        Some("tools/call") => error(id, -32602, "Choose a tool from the server’s list."),
        _ => error(id, -32601, "This server offers tools only."),
    };
    send(output, &reply)?;
    Ok(None)
}

pub(super) enum Event<T, C> {
    Input(Result<Option<Value>>),
    Ready(u64, Result<(C, Tools)>),
    Server(T),
}

enum Attempt<C> {
    Connected(C),
    Retry,
    Closed,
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
            list: LiveList::new(cache),
        })
    }

    pub(super) fn start<G, F>(
        &mut self,
        mut opening: Opening,
        output: &mut impl Write,
        mut launch: impl FnMut(&mut SessionCache) -> Result<(G, F)>,
    ) -> Result<Option<(G, C)>>
    where
        F: FnOnce(Value, Instant) -> Result<(C, Tools)> + Send + 'static,
    {
        let mut generation = 0;
        loop {
            match launch(&mut self.list.cache) {
                Ok((guard, connect)) => match self.open(&mut opening, generation, output, connect)? {
                    Attempt::Connected(client) => return Ok(Some((guard, client))),
                    Attempt::Closed => return Ok(None),
                    Attempt::Retry => {}
                },
                Err(reason) => send(output, &error(&opening.first["id"], -32000, reason))?,
            }
            let Some(first) = self.next_call(&mut opening.listed, output)? else {
                return Ok(None);
            };
            generation += 1;
            opening.first = first;
            opening.deadline = Instant::now() + CHECK_TIME;
        }
    }

    fn next_call(&mut self, listed: &mut Option<[u8; 32]>, output: &mut impl Write) -> Result<Option<Value>> {
        loop {
            let request = match self.rx.recv().map_err(|_| FAILED)? {
                Event::Input(request) => request?,
                Event::Ready(..) => continue,
                Event::Server(_) => return Err(PROTOCOL),
            };
            let Some(request) = request else { return Ok(None) };
            if let Some(call) = standby(&mut self.list.cache, request, listed, output)? {
                return Ok(Some(call));
            }
        }
    }

    fn open(
        &mut self,
        opening: &mut Opening,
        generation: u64,
        output: &mut impl Write,
        connect: impl FnOnce(Value, Instant) -> Result<(C, Tools)> + Send + 'static,
    ) -> Result<Attempt<C>> {
        let hello = opening.hello.clone();
        let deadline = opening.deadline;
        self.queued.push_back(opening.first.take());
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let _ = tx.send(Event::Ready(generation, connect(hello, deadline)));
            })
            .map_err(|_| FAILED)?;
        let reason = loop {
            match self.rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Event::Input(request)) => {
                    let Some(request) = request? else {
                        return Ok(Attempt::Closed);
                    };
                    if request["method"] == "notifications/cancelled" {
                        self.queued
                            .retain(|q| q.get("id") != request["params"].get("requestId"));
                        if self.queued.is_empty() {
                            return Ok(Attempt::Retry);
                        }
                    } else if let Some(call) = standby(&mut self.list.cache, request, &mut opening.listed, output)? {
                        if self.queued.len() >= STARTING_LIMIT {
                            send(output, &error(&call["id"], -32000, TOO_MANY))?;
                        } else {
                            self.queued.push_back(call);
                        }
                    }
                }
                Ok(Event::Ready(id, _)) if id != generation => continue,
                Ok(Event::Ready(_, Ok((client, tools)))) => {
                    let changed = match opening.listed {
                        Some(old) => old != tools.fingerprint()?,
                        None => false,
                    };
                    self.list.update(tools, changed, output)?;
                    return Ok(Attempt::Connected(client));
                }
                Ok(Event::Ready(_, Err(reason))) => break reason,
                Ok(Event::Server(_)) => break PROTOCOL,
                Err(_) => break TIMEOUT,
            }
            if Instant::now() >= deadline {
                break TIMEOUT;
            }
        };
        for request in self.queued.drain(..) {
            send(output, &error(&request["id"], -32000, reason))?;
        }
        Ok(Attempt::Retry)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Check,
    Changed,
}

#[derive(PartialEq, Eq)]
enum Freshness {
    Fresh,
    Stale,
    Announced,
}

pub(super) struct LiveList {
    cache: SessionCache,
    current: Option<Tools>,
    freshness: Freshness,
    pending: Option<Refresh>,
    running: Option<Refresh>,
    waiting: Vec<Value>,
}

impl LiveList {
    pub(super) fn new(cache: SessionCache) -> Self {
        Self {
            cache,
            current: None,
            freshness: Freshness::Fresh,
            pending: None,
            running: None,
            waiting: Vec::new(),
        }
    }

    pub(super) fn update(&mut self, mut tools: Tools, notify: bool, output: &mut impl Write) -> Result<()> {
        if let Some(previous) = &self.current {
            tools.instructions.clone_from(&previous.instructions);
        }
        if self.current.as_ref() != Some(&tools) {
            self.cache.release_snapshot();
            let _ = self.cache.save(&tools);
            self.current = Some(tools);
            if notify {
                send(output, &json!({"jsonrpc":"2.0", "method":tools::CHANGED}))?;
            }
        }
        Ok(())
    }

    pub(super) fn schedule(&mut self, changed: bool) -> bool {
        if self.current.is_none() {
            return false;
        }
        if changed {
            self.pending = Some(Refresh::Changed);
        } else {
            self.pending.get_or_insert(Refresh::Check);
        }
        true
    }

    pub(super) fn begin(&mut self) -> bool {
        if self.running.is_some() {
            return false;
        }
        self.running = self.pending.take();
        self.running.is_some()
    }

    pub(super) fn interrupted(&mut self) {
        self.running = Some(Refresh::Changed);
    }

    pub(super) fn has_waiters(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(super) fn expire(&mut self, reason: &'static str, output: &mut impl Write) -> Result<()> {
        if self.pending.take() == Some(Refresh::Changed) {
            self.running = Some(Refresh::Changed);
        }
        self.finish(Err(reason), output)
    }

    pub(super) fn finish(&mut self, result: Result<Tools>, output: &mut impl Write) -> Result<()> {
        let reported = self.running.take() == Some(Refresh::Changed);
        match result {
            Ok(tools) => {
                let notify = self.freshness != Freshness::Announced && self.waiting.is_empty();
                self.update(tools, notify, output)?;
                self.freshness = Freshness::Fresh;
                let tools = self.current.as_ref().ok_or(PROTOCOL)?;
                for id in self.waiting.drain(..) {
                    send(output, &tools.reply(&json!({"id": id})))?;
                }
            }
            Err(reason) => {
                if self.freshness != Freshness::Announced {
                    self.freshness = Freshness::Stale;
                    if reported && self.waiting.is_empty() {
                        send(output, &json!({"jsonrpc":"2.0", "method":tools::CHANGED}))?;
                        self.freshness = Freshness::Announced;
                    }
                }
                for id in self.waiting.drain(..) {
                    send(output, &error(&id, -32000, reason))?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn handled(&mut self, request: &Value, output: &mut impl Write) -> Result<bool> {
        let Some(tools) = &self.current else { return Ok(false) };
        if request["method"] == "notifications/cancelled" {
            let count = self.waiting.len();
            self.waiting.retain(|id| id != &request["params"]["requestId"]);
            return Ok(self.waiting.len() != count);
        }
        let Some(id) = request.get("id") else { return Ok(false) };
        let reply = match request["method"].as_str() {
            Some("tools/list") if self.freshness != Freshness::Fresh && request["params"]["cursor"].is_null() => {
                if self.waiting.len() == STARTING_LIMIT {
                    error(id, -32000, TOO_MANY)
                } else {
                    self.freshness = Freshness::Stale;
                    self.waiting.push(id.clone());
                    if self.running.is_none() {
                        self.schedule(false);
                    }
                    return Ok(true);
                }
            }
            Some("tools/list") => tools.reply(request),
            Some("tools/call") if self.freshness == Freshness::Fresh && !tools.contains(&request["params"]["name"]) => {
                error(id, -32602, tools::MISSING)
            }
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
            list: LiveList::new(ToolCache::default().session(&server, &Values::new())),
        }
    }

    #[test]
    fn shared_mcp_refresh_only_announces_confirmed_changes_or_a_server_notification_once() {
        let mut list = inbox().list;
        let mut output = Vec::new();
        assert!(!list.schedule(true));
        list.update(Tools::default(), false, &mut output).unwrap();
        for result in [Ok(Tools::default()), Err(FAILED), Err(TIMEOUT)] {
            assert!(list.schedule(false));
            assert!(list.begin());
            list.finish(result, &mut output).unwrap();
        }
        assert!(output.is_empty());
        for _ in 0..2 {
            assert!(list.schedule(true));
            assert!(list.begin());
            list.finish(Err(FAILED), &mut output).unwrap();
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap()["method"],
            tools::CHANGED
        );
        output.clear();
        let request = json!({"jsonrpc":"2.0","method":"tools/list","id":"list"});
        assert!(list.handled(&request, &mut output).unwrap());
        assert!(output.is_empty() && list.begin());
        list.finish(Ok(Tools::default()), &mut output).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            Tools::default().reply(&request)
        );
    }

    #[test]
    fn shared_mcp_expiry_preserves_a_change_queued_during_an_ordinary_refresh() {
        let mut list = inbox().list;
        let mut output = Vec::new();
        list.update(Tools::default(), false, &mut output).unwrap();
        assert!(list.schedule(false) && list.begin());
        assert!(list.schedule(true));
        list.expire(FAILED, &mut output).unwrap();
        assert!(!list.begin());
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"jsonrpc":"2.0","method":tools::CHANGED})
        );
    }

    #[test]
    fn shared_mcp_refresh_announces_a_confirmed_change_after_an_unanswered_relist() {
        for cancel in [false, true] {
            unanswered_relist(cancel);
        }
    }

    fn unanswered_relist(cancel: bool) {
        let mut list = inbox().list;
        let mut output = Vec::new();
        list.update(Tools::default(), false, &mut output).unwrap();
        assert!(list.schedule(true) && list.begin());
        list.finish(Err(FAILED), &mut output).unwrap();
        let notice = json!({"jsonrpc":"2.0","method":tools::CHANGED});
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(), notice);
        output.clear();

        let request = json!({"jsonrpc":"2.0","method":"tools/list","id":"list"});
        assert!(list.handled(&request, &mut output).unwrap() && list.begin());
        if cancel {
            let cancellation =
                json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"list"}});
            assert!(list.handled(&cancellation, &mut output).unwrap());
            assert!(output.is_empty());
        } else {
            list.finish(Err(TIMEOUT), &mut output).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&output).unwrap(),
                error(&request["id"], -32000, TIMEOUT)
            );
            output.clear();
            assert!(list.schedule(true) && list.begin());
        }

        let renewed = json!([{"name":"renewed","inputSchema":{"type":"object"}}]);
        let tools = serde_json::from_value(json!({"definitions":renewed})).unwrap();
        list.finish(Ok(tools), &mut output).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(), notice);
        output.clear();
        assert!(list.handled(&request, &mut output).unwrap());
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap()["result"]["tools"],
            renewed
        );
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
            .open(&mut opening(), 0, &mut output, move |_, _| {
                let _ = gate.recv_timeout(Duration::from_secs(5));
                Ok(((), Tools::default()))
            })
            .unwrap();
        drop(finish);
        assert!(matches!(ready, Attempt::Retry));
        assert!(inbox.queued.is_empty());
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

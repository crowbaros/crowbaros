// SPDX-License-Identifier: MIT

use super::{Client, EXPIRED};
use crate::shared_mcp::{
    CHECK_TIME, FAILED, PROTOCOL, Result, Tools,
    cache::SessionCache,
    error, send,
    session::{self, Inbox, Opening},
    start_exchange, tools,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Arc, mpsc::SyncSender};
use std::time::{Duration, Instant};

type Event = session::Event<Response, Client>;

enum Response {
    Message(u64, Value),
    Done(u64, Result<Value>),
    Refreshed(u64, Result<Tools>, bool),
}

struct Pending {
    id: Option<Value>,
    cancelled: bool,
    tool: bool,
    generation: u64,
}

struct Calls {
    tx: SyncSender<Event>,
    pending: HashMap<u64, Pending>,
    questions: HashMap<Value, (u64, Value)>,
    next: u64,
    generation: u64,
    expired: bool,
    hello: Option<Value>,
}

impl Calls {
    fn refresh(&self, client: &Client) -> Result<()> {
        let mut endpoint = client.clone();
        let generation = self.generation;
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .spawn(move || {
                let deadline = Instant::now() + CHECK_TIME;
                let mut pages = tools::Pages::default();
                let result = pages.list(|request, changed| endpoint.discovery(&request, deadline, changed));
                let _ = tx.send(Event::Server(Response::Refreshed(
                    generation,
                    result,
                    pages.interrupted(),
                )));
            })
            .map_err(|_| FAILED)?;
        Ok(())
    }

    fn refreshed(
        &mut self,
        list: &mut session::LiveList,
        generation: u64,
        result: Result<Tools>,
        changed: bool,
        output: &mut impl Write,
    ) -> Result<()> {
        if self.expired || generation != self.generation {
            if changed {
                list.schedule(true);
            }
            return Ok(());
        }
        if changed {
            list.interrupted();
        }
        if result == Err(EXPIRED) {
            self.expired = true;
            self.questions.clear();
            list.expire(EXPIRED, output)
        } else {
            list.finish(result, output)
        }
    }

    fn live(&self, serial: u64) -> bool {
        !self.expired
            && self
                .pending
                .get(&serial)
                .is_some_and(|pending| !pending.cancelled && pending.generation == self.generation)
    }

    fn forward(&mut self, client: &Client, serial: u64, mut message: Value, output: &mut impl Write) -> Result<()> {
        if !self.live(serial) {
            return Ok(());
        }
        if let Some(id) = message.get_mut("id") {
            if self.questions.len() >= 32 {
                return self.dispatch(client, error(id, -32000, "Too many pending MCP questions."), output);
            }
            self.next += 1;
            let public = Value::String(format!("lever-{}", self.next));
            let original = std::mem::replace(id, public.clone());
            self.questions.insert(public, (serial, original));
        } else if message["method"] == "notifications/cancelled" {
            let Some(id) = self.questions.iter().find_map(|(id, (source, original))| {
                (*source == serial && *original == message["params"]["requestId"]).then(|| id.clone())
            }) else {
                return Ok(());
            };
            self.questions.remove(&id);
            message["params"]["requestId"] = id;
        }
        send(output, &message)
    }

    fn start(&mut self, client: &mut Client, mut request: Value, output: &mut impl Write) -> Result<()> {
        if request.get("method").is_none() {
            let Some((serial, original)) = self.questions.remove(&request["id"]) else {
                return Ok(());
            };
            if !self.live(serial) {
                return Ok(());
            }
            request["id"] = original;
            return self.dispatch(client, request, output);
        }
        let method = request.get("method").and_then(Value::as_str);
        let id = request.get("id").filter(|_| method.is_some());
        match method {
            Some("server/discover") => return send(output, &error(&request["id"], -32601, "Use initialize.")),
            Some("initialize") => {
                self.generation += 1;
                self.questions.clear();
                self.expired = false;
                self.hello = None;
                let reply = client.exchange(&request, Some(Instant::now() + CHECK_TIME), |message| {
                    send(output, &message)
                });
                if reply.as_ref().is_ok_and(|v| v["result"].is_object()) {
                    self.hello = Some(request.clone());
                }
                return send(
                    output,
                    &reply.unwrap_or_else(|reason| error(&request["id"], -32000, reason)),
                );
            }
            Some("notifications/initialized") => {
                match client.exchange(&request, Some(Instant::now() + CHECK_TIME), |_| Ok(())) {
                    Err(EXPIRED) => self.expired = true,
                    Err(reason) => return Err(reason),
                    Ok(_) => {}
                }
                return Ok(());
            }
            Some("notifications/cancelled") => {
                let Some((serial, call)) = self.pending.iter_mut().find(|(_, call)| {
                    call.generation == self.generation && call.id.as_ref() == Some(&request["params"]["requestId"])
                }) else {
                    return Ok(());
                };
                call.cancelled = true;
                self.questions.retain(|_, (source, _)| source != serial);
            }
            _ => {}
        }
        if self.expired {
            let Some(id) = id else {
                return Ok(());
            };
            if let Err(reason) = self.reconnect(client) {
                return send(output, &error(id, -32000, reason));
            }
        }
        self.dispatch(client, request, output)
    }

    fn reconnect(&mut self, client: &mut Client) -> Result<()> {
        client.reconnect(self.hello.as_ref().ok_or(PROTOCOL)?)?;
        self.expired = false;
        self.generation += 1;
        self.questions.clear();
        Ok(())
    }

    fn dispatch(&mut self, client: &Client, request: Value, output: &mut impl Write) -> Result<()> {
        let id = request.get("id").filter(|_| request.get("method").is_some());
        if self.pending.len() >= 32
            && let Some(id) = id
        {
            return send(
                output,
                &error(id, -32000, "Too many pending requests. Wait for one to finish."),
            );
        }
        if self.pending.len() >= 64 {
            return Err("Too many pending MCP messages. Check this server.");
        }
        self.next += 1;
        let serial = self.next;
        let mut endpoint = client.clone();
        let tx = self.tx.clone();
        self.pending.insert(
            serial,
            Pending {
                tool: request["method"] == "tools/call",
                id: id.cloned(),
                cancelled: false,
                generation: self.generation,
            },
        );
        std::thread::Builder::new()
            .spawn(move || {
                let answer = endpoint.exchange(&request, None, |message| {
                    tx.send(Event::Server(Response::Message(serial, message)))
                        .map_err(|_| FAILED)
                });
                let _ = tx.send(Event::Server(Response::Done(serial, answer)));
            })
            .map_err(|_| FAILED)?;
        Ok(())
    }

    fn finish(&mut self, serial: u64, result: Result<Value>, output: &mut impl Write) -> Result<()> {
        let pending = self.pending.remove(&serial).ok_or(PROTOCOL)?;
        self.questions.retain(|_, (source, _)| *source != serial);
        if result == Err(EXPIRED) && pending.generation == self.generation {
            self.expired = true;
            self.questions.clear();
        }
        if !pending.cancelled
            && let Some(id) = pending.id
        {
            send(output, &result.unwrap_or_else(|reason| error(&id, -32000, reason)))?;
        }
        Ok(())
    }
}

impl Client {
    fn reconnect(&mut self, hello: &Value) -> Result<()> {
        let deadline = Some(Instant::now() + CHECK_TIME);
        let mut fresh = self.clone();
        let response = fresh.exchange(hello, deadline, |_| Ok(()))?;
        if response["result"]["protocolVersion"].as_str().is_none() || fresh.version != self.version {
            return Err("This MCP session changed. Start the thread again to reconnect.");
        }
        fresh.exchange(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            deadline,
            |_| Ok(()),
        )?;
        *self = fresh;
        Ok(())
    }

    pub(in crate::shared_mcp) fn discovery(
        &mut self,
        request: &Value,
        deadline: Instant,
        changed: &mut bool,
    ) -> Result<Value> {
        let endpoint = self.clone();
        self.exchange(request, Some(deadline), |message| {
            if message.get("id").is_some() {
                endpoint.post(&crate::shared_mcp::server_answer(&message), Some(deadline))?;
            } else if message["method"] == tools::CHANGED {
                *changed = true;
            }
            Ok(())
        })
    }

    pub(in crate::shared_mcp) fn serve(mut self, opening: Option<Opening>, cache: SessionCache) -> Result<()> {
        let mut inbox = Inbox::<Response, Self>::new(cache)?;
        let mut output = std::io::stdout().lock();
        let hello = opening.as_ref().map(|o| o.hello.clone());
        if let Some(opening) = opening {
            let workers = Arc::new(());
            let Some((_, client)) = inbox.start(opening, &mut output, |_| {
                if Arc::strong_count(&workers) > session::STARTING_LIMIT {
                    return Err("Too many pending requests. Wait for one to finish.");
                }
                let worker = workers.clone();
                let active = Arc::new(());
                let attempt = Arc::downgrade(&active);
                let mut client = self.clone();
                Ok((active, move |hello, deadline| {
                    let _worker = worker;
                    let tools = start_exchange(hello, |request, changed| {
                        if attempt.strong_count() == 0 {
                            return Err(FAILED);
                        }
                        client.discovery(&request, deadline, changed)
                    })?;
                    Ok((client, tools))
                }))
            })?
            else {
                return Ok(());
            };
            self = client;
        }
        let mut calls = Calls {
            tx: inbox.tx.clone(),
            pending: HashMap::new(),
            questions: HashMap::new(),
            next: 0,
            generation: 0,
            expired: false,
            hello,
        };
        let mut closed: Option<Instant> = None;
        loop {
            if !calls.expired
                && inbox.list.begin()
                && let Err(reason) = calls.refresh(&self)
            {
                inbox.list.finish(Err(reason), &mut output)?;
            }
            let event = if let Some(request) = inbox.queued.pop_front() {
                Event::Input(Ok(Some(request)))
            } else if let Some(deadline) = closed {
                if calls.pending.values().all(|job| job.cancelled) {
                    break;
                }
                let Ok(event) = inbox
                    .rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                else {
                    break;
                };
                event
            } else {
                inbox.rx.recv().map_err(|_| FAILED)?
            };
            match event {
                Event::Input(request) => match request? {
                    Some(request) => {
                        if !inbox.list.handled(&request, &mut output)? {
                            calls.start(&mut self, request, &mut output)?;
                        } else if calls.expired
                            && inbox.list.has_waiters()
                            && let Err(reason) = calls.reconnect(&mut self)
                        {
                            inbox.list.expire(reason, &mut output)?;
                        }
                    }
                    None => closed = Some(Instant::now() + Duration::from_secs(1)),
                },
                Event::Ready(..) => continue,
                Event::Server(Response::Message(serial, message)) => {
                    if message["method"] == tools::CHANGED
                        && message.get("id").is_none()
                        && calls.live(serial)
                        && inbox.list.schedule(true)
                    {
                        continue;
                    }
                    calls.forward(&self, serial, message, &mut output)?;
                }
                Event::Server(Response::Done(serial, answer)) => {
                    if calls.live(serial)
                        && calls.pending.get(&serial).is_some_and(|p| p.tool)
                        && answer.as_ref().is_ok_and(tools::may_be_gone)
                    {
                        inbox.list.schedule(false);
                    }
                    let expired = calls.expired;
                    calls.finish(serial, answer, &mut output)?;
                    if !expired && calls.expired {
                        inbox.list.expire(EXPIRED, &mut output)?;
                    }
                }
                Event::Server(Response::Refreshed(generation, result, changed)) => {
                    calls.refreshed(&mut inbox.list, generation, result, changed, &mut output)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    fn calls() -> Calls {
        let (tx, _rx) = sync_channel(8);
        Calls {
            tx,
            pending: HashMap::from([(
                1,
                Pending {
                    tool: true,
                    id: Some(json!(1)),
                    cancelled: false,
                    generation: 1,
                },
            )]),
            questions: HashMap::new(),
            next: 1,
            generation: 1,
            expired: false,
            hello: None,
        }
    }

    #[test]
    fn shared_mcp_refresh_carries_a_late_change_into_the_next_http_session() {
        use crate::shared_mcp::{ToolCache, Values};

        let server = serde_json::from_value(json!({
            "id":"0123456789ab","revision":"1".repeat(32),
            "setup":{"name":"books","enabled":true,"target":{"transport":"http","address":"https://example.org/mcp"}}
        }))
        .unwrap();
        for (expired, generation) in [(true, 1), (false, 2)] {
            let mut calls = calls();
            let mut list = session::LiveList::new(ToolCache::default().session(&server, &Values::new()));
            let mut output = Vec::new();
            list.update(Tools::default(), false, &mut output).unwrap();
            assert!(list.schedule(false) && list.begin());
            list.expire(EXPIRED, &mut output).unwrap();
            calls.expired = expired;
            calls.generation = generation;
            calls
                .refreshed(&mut list, 1, Ok(Tools::default()), true, &mut output)
                .unwrap();
            assert!(output.is_empty() && list.begin());
            list.finish(Err(FAILED), &mut output).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&output).unwrap()["method"],
                tools::CHANGED
            );
        }
    }

    #[test]
    fn shared_mcp_releases_every_question_when_the_call_ends_or_the_server_cancels() {
        let client = Client::new("http://127.0.0.1:1", &Default::default());
        let mut calls = calls();
        let mut output = Vec::new();
        for id in 1..=32 {
            let question = json!({"jsonrpc":"2.0","id":id,"method":"roots/list"});
            calls.forward(&client, 1, question, &mut output).unwrap();
        }
        assert_eq!(calls.questions.len(), 32);
        let current = calls.questions.iter().find(|(_, (_, id))| *id == 1).unwrap().0.clone();
        output.clear();
        let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}});
        calls.forward(&client, 1, cancel, &mut output).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&output).unwrap()["params"]["requestId"],
            current
        );
        assert_eq!(calls.questions.len(), 31);
        calls.finish(1, Err(EXPIRED), &mut output).unwrap();
        assert!(calls.questions.is_empty() && calls.pending.is_empty());
    }
}

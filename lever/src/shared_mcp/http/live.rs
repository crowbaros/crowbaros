// SPDX-License-Identifier: MIT

use super::{Client, EXPIRED};
use crate::shared_mcp::{CHECK_TIME, FAILED, PROTOCOL, Result, error, read_message, send};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};

enum Event {
    Input(Result<Option<Value>>),
    Message(u64, Value),
    Done(u64, Result<Value>),
}

struct Pending {
    id: Option<Value>,
    cancelled: bool,
    generation: u64,
}

struct Calls {
    tx: SyncSender<Event>,
    pending: HashMap<u64, Pending>,
    next: u64,
    generation: u64,
    expired: bool,
    hello: Option<Value>,
}

fn listen(tx: SyncSender<Event>) -> Result<()> {
    std::thread::Builder::new()
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            loop {
                let request = read_message(&mut input);
                let last = !matches!(request, Ok(Some(_)));
                if tx.send(Event::Input(request)).is_err() || last {
                    return;
                }
            }
        })
        .map_err(|_| FAILED)?;
    Ok(())
}

impl Calls {
    fn start(&mut self, client: &mut Client, request: Value, output: &mut impl Write) -> Result<()> {
        let method = request.get("method").and_then(Value::as_str);
        let id = request.get("id").filter(|_| method.is_some());
        match method {
            Some("server/discover") => return send(output, &error(&request["id"], -32601, "Use initialize.")),
            Some("initialize") => {
                self.generation += 1;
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
                for pending in self.pending.values_mut() {
                    if pending.id.as_ref() == request["params"].get("requestId") {
                        pending.cancelled = true;
                    }
                }
            }
            _ => {}
        }
        if self.expired {
            let Some(id) = id else {
                return Ok(());
            };
            let hello = self.hello.as_ref().ok_or(PROTOCOL)?;
            if let Err(reason) = client.reconnect(hello) {
                return send(output, &error(id, -32000, reason));
            }
            self.expired = false;
            self.generation += 1;
        }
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
                id: id.cloned(),
                cancelled: false,
                generation: self.generation,
            },
        );
        std::thread::Builder::new()
            .spawn(move || {
                let answer = endpoint.exchange(&request, None, |message| {
                    tx.send(Event::Message(serial, message)).map_err(|_| FAILED)
                });
                let _ = tx.send(Event::Done(serial, answer));
            })
            .map_err(|_| FAILED)?;
        Ok(())
    }

    fn finish(&mut self, serial: u64, result: Result<Value>, output: &mut impl Write) -> Result<()> {
        let pending = self.pending.remove(&serial).ok_or(PROTOCOL)?;
        if result == Err(EXPIRED) && pending.generation == self.generation {
            self.expired = true;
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

    pub(in crate::shared_mcp) fn serve(&mut self) -> Result<()> {
        let (tx, rx) = sync_channel(8);
        listen(tx.clone())?;
        let mut calls = Calls {
            tx,
            pending: HashMap::new(),
            next: 0,
            generation: 0,
            expired: false,
            hello: None,
        };
        let mut output = std::io::stdout().lock();
        let mut closed: Option<Instant> = None;
        loop {
            let event = if let Some(deadline) = closed
                && !calls.pending.values().any(|job| job.id.is_some() && !job.cancelled)
            {
                if calls.pending.values().all(|job| job.cancelled) {
                    break;
                }
                let Ok(event) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
                    break;
                };
                event
            } else {
                rx.recv().map_err(|_| FAILED)?
            };
            match event {
                Event::Input(request) => match request? {
                    Some(request) => calls.start(self, request, &mut output)?,
                    None => closed = Some(Instant::now() + Duration::from_secs(1)),
                },
                Event::Message(serial, message) => {
                    if calls
                        .pending
                        .get(&serial)
                        .is_some_and(|pending| !pending.cancelled && pending.generation == calls.generation)
                    {
                        send(&mut output, &message)?;
                    }
                }
                Event::Done(serial, answer) => calls.finish(serial, answer, &mut output)?,
            }
        }
        Ok(())
    }
}

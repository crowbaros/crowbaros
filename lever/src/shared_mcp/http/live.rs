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
    questions: HashMap<Value, (u64, Value)>,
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
            let hello = self.hello.as_ref().ok_or(PROTOCOL)?;
            if let Err(reason) = client.reconnect(hello) {
                return send(output, &error(id, -32000, reason));
            }
            self.expired = false;
            self.generation += 1;
            self.questions.clear();
        }
        self.dispatch(client, request, output)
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

    pub(in crate::shared_mcp) fn serve(&mut self) -> Result<()> {
        let (tx, rx) = sync_channel(8);
        listen(tx.clone())?;
        let mut calls = Calls {
            tx,
            pending: HashMap::new(),
            questions: HashMap::new(),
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
                Event::Message(serial, message) => calls.forward(self, serial, message, &mut output)?,
                Event::Done(serial, answer) => calls.finish(serial, answer, &mut output)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_mcp_review_two_releases_every_question_when_the_call_ends_or_the_server_cancels() {
        let (tx, _rx) = sync_channel(8);
        let client = Client::new("http://127.0.0.1:1", &Default::default());
        let mut calls = Calls {
            tx,
            pending: HashMap::from([(
                1,
                Pending {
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
        };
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

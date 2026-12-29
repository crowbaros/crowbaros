// SPDX-License-Identifier: MIT

use super::{
    CHECK_TIME,
    cache::SessionCache,
    session::{Event, Inbox, LiveList, Opening},
    start_exchange,
    tools::{self, Pages},
};
use super::{
    FAILED, MAX_MESSAGE, PROTOCOL, Result, TIMEOUT, Values, check_exchange, error, masking::server_request,
    read_message, redact, send, server_answer,
};
use crate::sys::{self, WorkerChild};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::Instant;

fn command(program: &str, args: &[String], values: &Values) -> Command {
    let mut command = Command::new(crowbar_protocol::lever::expand_tilde(program));
    command.env_clear().args(args).stderr(Stdio::null());
    for name in [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LC_ALL",
        "TMPDIR",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_RUNTIME_DIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    for (name, value) in values {
        command.env(name, value.as_str());
    }
    command
}

fn start(mut cmd: Command) -> Result<(WorkerChild, BufReader<ChildStdout>)> {
    cmd.stdout(Stdio::piped());
    let mut process = WorkerChild::spawn(cmd).map_err(|error| match error.kind() {
        ErrorKind::NotFound => "Program not found. Check the executable name or use its full path.",
        ErrorKind::PermissionDenied => "Permission denied. Check that the server program is executable.",
        _ => "Could not start the server. Check the program and arguments.",
    })?;
    let output = process.child().stdout.take().ok_or(FAILED)?;
    Ok((process, BufReader::new(output)))
}

#[derive(Default)]
struct Requests {
    pending: HashMap<Value, Option<Value>>,
    cancelled: HashSet<Value>,
}

type Wire = (ChildStdin, BufReader<ChildStdout>);
type Mail = Inbox<Result<Option<Value>>, Wire>;

struct Refresh {
    id: Value,
    deadline: Instant,
    pages: Pages,
    again: bool,
}

fn checked_reply(
    mut message: Value,
    values: &Values,
    reject: impl FnOnce(&Value) -> Result<()>,
) -> Result<Option<Value>> {
    if message.get("method").is_some() {
        return server_request(message, values, false, reject);
    }
    let id = message.get("id").cloned().ok_or(PROTOCOL)?;
    match redact(&mut message, values) {
        Ok(()) => Ok(Some(message)),
        Err(PROTOCOL) => Err(PROTOCOL),
        Err(reason) => Ok(Some(error(&id, -32000, reason))),
    }
}

fn transmit(tx: &SyncSender<Value>, message: Value) -> Result<()> {
    tx.try_send(message).map_err(|_| FAILED)
}

fn forward((mut input, mut output): Wire, inbox: &Mail) -> Result<SyncSender<Value>> {
    let (tx, rx) = sync_channel(16);
    let server = inbox.tx.clone();
    std::thread::Builder::new()
        .spawn(move || {
            while let Ok(message) = rx.recv() {
                if let Err(reason) = send(&mut input, &message) {
                    let _ = server.send(Event::Server(Err(reason)));
                    return;
                }
            }
        })
        .map_err(|_| FAILED)?;
    let server = inbox.tx.clone();
    std::thread::Builder::new()
        .spawn(move || {
            loop {
                let message = read_message(&mut output);
                let last = !matches!(message, Ok(Some(_)));
                if server.send(Event::Server(message)).is_err() || last {
                    return;
                }
            }
        })
        .map_err(|_| FAILED)?;
    Ok(tx)
}

impl Requests {
    fn forward(&mut self, input: &SyncSender<Value>, message: Value) -> Result<()> {
        if message.get("method").is_some()
            && let Some(id) = message.get("id")
        {
            let tool = (message["method"] == "tools/call").then(|| message["params"]["name"].clone());
            if self.pending.len() >= 256 || self.pending.insert(id.clone(), tool).is_some() {
                return Err(PROTOCOL);
            }
            self.cancelled.remove(id);
        } else if message["method"] == "notifications/cancelled" {
            let id = &message["params"]["requestId"];
            if self.pending.remove(id).is_some() {
                if self.cancelled.len() >= 256 {
                    self.cancelled.clear();
                }
                self.cancelled.insert(id.clone());
            }
        }
        transmit(input, message)
    }
}

impl Refresh {
    fn begin(active: &mut Option<Self>, input: &SyncSender<Value>) -> Result<()> {
        if let Some(active) = active {
            active.again = true;
            return Ok(());
        }
        let mut refresh = Self {
            id: Value::Null,
            deadline: Instant::now() + CHECK_TIME,
            pages: Pages::default(),
            again: false,
        };
        refresh.ask(input, json!({}))?;
        *active = Some(refresh);
        Ok(())
    }

    fn ask(&mut self, input: &SyncSender<Value>, params: Value) -> Result<()> {
        self.id = json!(format!("lever-{}", sys::random_hex(16)));
        transmit(
            input,
            json!({"jsonrpc":"2.0","method":"tools/list","id":self.id,"params":params}),
        )
    }

    fn accept(
        mut self,
        reply: Value,
        input: &SyncSender<Value>,
        list: &mut LiveList,
        output: &mut impl std::io::Write,
    ) -> Result<Option<Self>> {
        if let Some(params) = self.pages.accept(reply, &self.id)? {
            self.ask(input, params)?;
            return Ok(Some(self));
        }
        list.update(self.pages.tools, true, output)?;
        let mut next = None;
        if self.again {
            Self::begin(&mut next, input)?;
        }
        Ok(next)
    }
}

fn relay(
    inbox: &mut Mail,
    input: &SyncSender<Value>,
    values: &Values,
    requests: &mut Requests,
    output: &mut impl std::io::Write,
) -> Result<()> {
    let mut refresh: Option<Refresh> = None;
    loop {
        let event = if let Some(request) = inbox.queued.pop_front() {
            Event::Input(Ok(Some(request)))
        } else if let Some(check) = &refresh {
            inbox
                .rx
                .recv_timeout(check.deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| TIMEOUT)?
        } else {
            inbox.rx.recv().map_err(|_| FAILED)?
        };
        let message = match event {
            Event::Input(request) => {
                let Some(request) = request? else { return Ok(()) };
                if !inbox.list.handled(&request, output)? {
                    requests.forward(input, request)?;
                }
                continue;
            }
            Event::Ready(_) => return Err(PROTOCOL),
            Event::Server(result) => match result? {
                Some(message) => message,
                None if requests.pending.is_empty() => return Ok(()),
                None => return Err(FAILED),
            },
        };
        let Some(reply) = checked_reply(message, values, |reply| transmit(input, reply.clone()))? else {
            continue;
        };
        if reply["method"] == tools::CHANGED && reply.get("id").is_none() {
            Refresh::begin(&mut refresh, input)?;
            continue;
        }
        if reply.get("method").is_none() {
            let id = &reply["id"];
            if let Some(check) = refresh.take_if(|check| &check.id == id) {
                refresh = check.accept(reply, input, &mut inbox.list, output)?;
                continue;
            }
            if requests.cancelled.remove(id) {
                continue;
            }
            let tool = requests.pending.remove(id).ok_or(PROTOCOL)?;
            if tool.is_some() && tools::may_be_gone(&reply) {
                Refresh::begin(&mut refresh, input)?;
            }
        }
        send(output, &reply)?;
    }
}

pub(super) fn serve(
    program: &str,
    args: &[String],
    values: Values,
    opening: Option<Opening>,
    cache: SessionCache,
) -> Result<()> {
    let mut cmd = command(program, args, &values);
    cmd.stdin(Stdio::piped());
    let (mut process, mut output) = match start(cmd) {
        Ok(pair) => pair,
        Err(reason) => {
            if let Some(opening) = opening {
                opening.fail(reason)?;
            }
            return Err(reason);
        }
    };
    let mut input = process.child().stdin.take().ok_or(FAILED)?;
    let mut inbox = Mail::new(cache)?;
    let mut stdout = std::io::stdout().lock();
    let wire = if let Some(opening) = opening {
        let keys = values.clone();
        let Some(wire) = inbox.open(opening, &mut stdout, move |hello, deadline| {
            let tools = start_exchange(hello, |request| {
                send(&mut input, &request)?;
                match request.get("id") {
                    Some(id) => response(&mut output, &mut input, id, deadline, &keys),
                    None => Ok(Value::Null),
                }
            })?;
            Ok(((input, output), tools))
        })?
        else {
            return Ok(());
        };
        wire
    } else {
        (input, output)
    };
    let input = forward(wire, &inbox)?;
    let mut requests = Requests::default();
    let result = relay(&mut inbox, &input, &values, &mut requests, &mut stdout);
    if let Err(reason) = result {
        for id in requests.pending.keys() {
            send(&mut stdout, &error(id, -32000, reason))?;
        }
    }
    result
}

fn response(
    output: &mut BufReader<ChildStdout>,
    input: &mut ChildStdin,
    id: &Value,
    deadline: Instant,
    values: &Values,
) -> Result<Value> {
    let mut bytes = Vec::new();
    let mut left = MAX_MESSAGE + 1;
    loop {
        let millis = deadline.saturating_duration_since(Instant::now()).as_millis();
        if millis == 0 {
            return Err(TIMEOUT);
        }
        let before = bytes.len();
        let read = output.by_ref().take(left).read_until(b'\n', &mut bytes);
        left -= (bytes.len() - before) as u64;
        if left == 0 {
            return Err(PROTOCOL);
        }
        match read {
            Ok(0) => return Err(FAILED),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let mut poll = [libc::pollfd {
                    fd: output.get_ref().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                }];
                if sys::poll(&mut poll, millis as i32).map_err(|_| FAILED)? == 0 {
                    return Err(TIMEOUT);
                }
            }
            Err(_) => return Err(FAILED),
            Ok(_) => {
                let mut message: Value = serde_json::from_slice(&bytes).map_err(|_| PROTOCOL)?;
                if message.get("method").is_none() {
                    redact(&mut message, values)?;
                    return if message.get("id") == Some(id) {
                        Ok(message)
                    } else {
                        Err(PROTOCOL)
                    };
                }
                if let Some(request) = server_request(message, values, false, |reply| send(input, reply))?
                    && request.get("id").is_some()
                {
                    send(input, &server_answer(&request))?;
                }
                bytes.clear();
            }
        }
    }
}

pub(super) fn check(program: &str, args: &[String], values: &Values, deadline: Instant) -> Result<super::Tools> {
    let mut cmd = command(program, args, values);
    cmd.stdin(Stdio::piped());
    let (mut process, mut output) = start(cmd)?;
    sys::set_nonblocking(output.get_ref().as_raw_fd()).map_err(|_| FAILED)?;
    let mut input = process.child().stdin.take().ok_or(FAILED)?;
    sys::set_nonblocking(input.as_raw_fd()).map_err(|_| FAILED)?;
    check_exchange(|request| {
        send(&mut input, &request)?;
        match request.get("id") {
            Some(id) => response(&mut output, &mut input, id, deadline, values),
            None => Ok(Value::Null),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_mcp_declines_an_unsafe_form_without_closing_the_command() {
        let values = [("KEY".into(), "dummy-private".into())].into();
        let question = json!({"jsonrpc":"2.0","id":"ask","method":"elicitation/create","params":{
             "message":"Choose","requestedSchema":{"type":"object","properties":{"answer":{"enum":["dummy-private"]}}}
        }});
        let mut answer = Value::Null;
        assert_eq!(
            checked_reply(question, &values, |reply| {
                answer = reply.clone();
                Ok(())
            }),
            Ok(None)
        );
        assert_eq!(answer["id"], "ask");
        assert!(answer["error"].is_object() && !answer.to_string().contains("dummy-private"));
        let next = json!({"jsonrpc":"2.0","id":"next","method":"roots/list"});
        assert_eq!(checked_reply(next.clone(), &values, |_| unreachable!()), Ok(Some(next)));
    }

    #[test]
    fn shared_mcp_private_resource_addresses_fail_only_the_affected_call() {
        let values = [("ROOT".into(), "/srv/library".into())].into();
        for result in [
            json!({"content":[{"type":"resource_link","name":"books","uri":"file:///srv/library/books"}]}),
            json!({"resources":[{"name":"books","uri":"file:///srv/library/books"}]}),
        ] {
            let response = checked_reply(
                json!({"jsonrpc":"2.0","id":3,"result":result}),
                &values,
                |_| unreachable!(),
            )
            .unwrap()
            .unwrap();
            assert_eq!(response["id"], 3);
            assert!(
                response["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("resource address")
            );
            assert!(!response.to_string().contains("/srv/library"));
        }
        let next = json!({"jsonrpc":"2.0","id":4,"result":{"tools":[]}});
        assert_eq!(checked_reply(next.clone(), &values, |_| unreachable!()), Ok(Some(next)));
        assert_eq!(
            checked_reply(json!({"id":5}), &values, |_| unreachable!()),
            Err(PROTOCOL)
        );
    }
}

// SPDX-License-Identifier: MIT

use super::{
    CHECK_TIME,
    cache::SessionCache,
    session::{Event, Inbox, Opening, STARTING_LIMIT},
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
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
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
    refresh: Option<Refresh>,
}

type Wire = (ChildStdin, BufReader<ChildStdout>);
type Mail = Inbox<Result<Option<Value>>, Wire>;

const REFRESH_PREFIX: &str = "refresh-";

struct Refresh {
    id: Value,
    deadline: Instant,
    pages: Pages,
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
    let (tx, rx) = sync_channel(STARTING_LIMIT);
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
    fn ignore(&mut self, id: Value) {
        if self.cancelled.len() >= 256 {
            self.cancelled.clear();
        }
        self.cancelled.insert(id);
    }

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
                self.ignore(id.clone());
            }
        }
        transmit(input, message)
    }
}

impl Refresh {
    fn start(input: &SyncSender<Value>) -> Result<Self> {
        let mut refresh = Self {
            id: Value::Null,
            deadline: Instant::now() + CHECK_TIME,
            pages: Pages::default(),
        };
        refresh.ask(input, json!({}))?;
        Ok(refresh)
    }

    fn ask(&mut self, input: &SyncSender<Value>, params: Value) -> Result<()> {
        let mut request = tools::list_request(params);
        let Value::String(id) = &mut request["id"] else {
            return Err(PROTOCOL);
        };
        id.insert_str(0, REFRESH_PREFIX);
        self.id = request["id"].clone();
        transmit(input, request)
    }

    fn accept(&mut self, mut reply: Value, input: &SyncSender<Value>, values: &Values) -> Result<bool> {
        redact(&mut reply, values)?;
        if let Some(params) = self.pages.accept(reply, &self.id)? {
            self.ask(input, params)?;
            return Ok(false);
        }
        Ok(true)
    }
}

fn relay(
    inbox: &mut Mail,
    input: &SyncSender<Value>,
    values: &Values,
    requests: &mut Requests,
    output: &mut impl std::io::Write,
) -> Result<()> {
    loop {
        if requests
            .refresh
            .take_if(|check| Instant::now() >= check.deadline)
            .is_some()
        {
            inbox.list.finish(Err(TIMEOUT), output)?;
        }
        if requests.pending.is_empty() && inbox.list.begin() {
            match Refresh::start(input) {
                Ok(check) => requests.refresh = Some(check),
                Err(reason) => inbox.list.finish(Err(reason), output)?,
            }
        }
        let event = if let Some(request) = inbox.queued.pop_front() {
            Event::Input(Ok(Some(request)))
        } else if let Some(check) = &requests.refresh {
            match inbox
                .rx
                .recv_timeout(check.deadline.saturating_duration_since(Instant::now()))
            {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(FAILED),
            }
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
            Event::Ready(..) => continue,
            Event::Server(result) => match result? {
                Some(message) => message,
                None if requests.pending.is_empty() && !inbox.list.has_waiters() => return Ok(()),
                None => return Err(FAILED),
            },
        };
        if message.get("method").is_none() {
            if requests.cancelled.remove(&message["id"]) {
                continue;
            }
            if let Some(mut check) = requests.refresh.take_if(|check| check.id == message["id"]) {
                match check.accept(message, input, values) {
                    Ok(false) => requests.refresh = Some(check),
                    Ok(true) => inbox.list.finish(Ok(check.pages.tools), output)?,
                    Err(reason) => inbox.list.finish(Err(reason), output)?,
                }
                continue;
            }
            if message["id"].as_str().is_some_and(|id| id.starts_with(REFRESH_PREFIX))
                && !requests.pending.contains_key(&message["id"])
            {
                continue;
            }
        }
        let Some(reply) = checked_reply(message, values, |reply| transmit(input, reply.clone()))? else {
            continue;
        };
        if reply["method"] == tools::CHANGED && reply.get("id").is_none() {
            if let Some(check) = &mut requests.refresh {
                check.pages.changed = true;
                inbox.list.interrupted();
                continue;
            }
            if inbox.list.schedule(true) {
                continue;
            }
        }
        if reply.get("method").is_none() {
            let tool = requests.pending.remove(&reply["id"]).ok_or(PROTOCOL)?;
            if tool.is_some() && tools::may_be_gone(&reply) {
                inbox.list.schedule(false);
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
    let launch = || -> Result<_> {
        let mut cmd = command(program, args, &values);
        cmd.stdin(Stdio::piped());
        let (mut process, output) = start(cmd)?;
        let input = process.child().stdin.take().ok_or(FAILED)?;
        Ok((process, (input, output)))
    };
    let mut inbox = Mail::new(cache)?;
    let mut stdout = std::io::stdout().lock();
    let (_process, wire) = if let Some(opening) = opening {
        let Some(pair) = inbox.start(opening, &mut stdout, |cache| {
            cache.connected(&values);
            let (process, (mut input, mut output)) = launch()?;
            let keys = values.clone();
            let connect = move |hello, deadline| {
                let tools = start_exchange(hello, |request, changed| {
                    send(&mut input, &request)?;
                    match request.get("id") {
                        Some(id) => response(&mut output, &mut input, id, deadline, &keys, changed),
                        None => Ok(Value::Null),
                    }
                })?;
                Ok(((input, output), tools))
            };
            Ok((process, connect))
        })?
        else {
            return Ok(());
        };
        pair
    } else {
        launch()?
    };
    let input = forward(wire, &inbox)?;
    run(&mut inbox, &input, &values, &mut stdout)
}

fn run(inbox: &mut Mail, input: &SyncSender<Value>, values: &Values, output: &mut impl std::io::Write) -> Result<()> {
    let mut requests = Requests::default();
    let result = relay(inbox, input, values, &mut requests, output);
    if let Err(reason) = result {
        if inbox.list.has_waiters() {
            inbox.list.expire(reason, output)?;
        }
        for id in requests.pending.keys() {
            send(output, &error(id, -32000, reason))?;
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
    changed: &mut bool,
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
                if let Some(request) = server_request(message, values, false, |reply| send(input, reply))? {
                    if request.get("id").is_some() {
                        send(input, &server_answer(&request))?;
                    } else if request["method"] == tools::CHANGED {
                        *changed = true;
                    }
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
    check_exchange(|request, changed| {
        send(&mut input, &request)?;
        match request.get("id") {
            Some(id) => response(&mut output, &mut input, id, deadline, values, changed),
            None => Ok(Value::Null),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_mcp::{ToolCache, Tools, session::LiveList};
    use serde_json::json;

    fn live_inbox() -> Mail {
        let server = serde_json::from_value(json!({
            "id":"0123456789ab","revision":"1".repeat(32),
            "setup":{"name":"books","enabled":true,"target":{"transport":"command","program":"books"}}
        }))
        .unwrap();
        let values = Values::new();
        let (tx, rx) = sync_channel(8);
        let mut inbox = Mail {
            tx,
            rx,
            queued: Default::default(),
            list: LiveList::new(ToolCache::default().session(&server, &values)),
        };
        inbox.list.update(Tools::default(), false, &mut Vec::new()).unwrap();
        inbox
    }

    #[test]
    fn shared_mcp_refresh_answers_waiting_lists_if_the_command_exits_or_fails() {
        for (event, reason) in [(Ok(None), FAILED), (Err(PROTOCOL), PROTOCOL)] {
            let mut inbox = live_inbox();
            let mut output = Vec::new();
            assert!(inbox.list.schedule(false) && inbox.list.begin());
            inbox.list.finish(Err(TIMEOUT), &mut output).unwrap();
            for id in [1, 2] {
                let request = json!({"jsonrpc":"2.0","id":id,"method":"tools/list"});
                inbox.tx.send(Event::Input(Ok(Some(request)))).unwrap();
            }
            inbox.tx.send(Event::Server(event)).unwrap();
            let (writer, reader) = sync_channel(8);
            assert_eq!(run(&mut inbox, &writer, &Values::new(), &mut output), Err(reason));
            assert_eq!(reader.try_recv().unwrap()["method"], "tools/list");
            let replies = output
                .lines()
                .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                replies,
                [error(&json!(1), -32000, reason), error(&json!(2), -32000, reason)]
            );
        }
    }

    #[test]
    fn shared_mcp_a_late_refresh_reply_neither_ends_nor_repeats_an_unrelated_tool_call() {
        let mut inbox = live_inbox();
        let values = Values::new();
        let mut output = Vec::new();
        assert!(inbox.list.schedule(false));
        assert!(inbox.list.begin());
        let (writer, reader) = sync_channel(8);
        let mut refresh = Refresh::start(&writer).unwrap();
        refresh.deadline = Instant::now();
        let late = json!({"jsonrpc":"2.0","id":reader.try_recv().unwrap()["id"],"result":{"tools":[]}});
        let mut requests = Requests {
            refresh: Some(refresh),
            cancelled: (10..265).map(Value::from).collect(),
            ..Default::default()
        };
        let call = json!({"jsonrpc":"2.0","id":format!("{REFRESH_PREFIX}client"),"method":"tools/call","params":{"name":"read"}});
        requests.forward(&writer, call.clone()).unwrap();
        let mut sent = vec![call.clone()];
        for id in [6, 7] {
            requests.pending.insert(json!(id), None);
            let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}});
            inbox.tx.send(Event::Input(Ok(Some(cancel.clone())))).unwrap();
            sent.push(cancel);
        }
        let answer = json!({"jsonrpc":"2.0","id":call["id"],"result":{"content":[]}});
        for reply in [late, answer.clone()] {
            inbox.tx.send(Event::Server(Ok(Some(reply)))).unwrap();
        }
        inbox.tx.send(Event::Input(Ok(None))).unwrap();
        relay(&mut inbox, &writer, &values, &mut requests, &mut output).unwrap();
        assert_eq!(reader.try_iter().collect::<Vec<_>>(), sent);
        assert_eq!(requests.cancelled.len(), 1);
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(), answer);
        assert!(requests.pending.is_empty() && requests.refresh.is_none());
    }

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

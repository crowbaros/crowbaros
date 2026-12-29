// SPDX-License-Identifier: MIT

use super::{
    FAILED, MAX_MESSAGE, PROTOCOL, Result, TIMEOUT, Values, check_exchange, error, masking::server_request,
    read_message, redact, send, server_answer,
};
use crate::sys::{self, WorkerChild};
use serde_json::Value;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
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
    pending: HashSet<Value>,
    cancelled: HashSet<Value>,
}

type Waiting = Arc<Mutex<Requests>>;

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

fn to_command(input: &Mutex<ChildStdin>, message: &Value) -> Result<()> {
    send(&mut *input.lock().map_err(|_| FAILED)?, message)
}

fn forward(input: Arc<Mutex<ChildStdin>>, waiting: Waiting) -> Result<()> {
    let mut stdin = std::io::stdin().lock();
    while let Some(message) = read_message(&mut stdin)? {
        if message.get("method").is_some()
            && let Some(id) = message.get("id")
        {
            let mut ids = waiting.lock().map_err(|_| FAILED)?;
            ids.cancelled.remove(id);
            if ids.pending.len() >= 256 || !ids.pending.insert(id.clone()) {
                return Err(PROTOCOL);
            }
        } else if message["method"] == "notifications/cancelled" {
            let mut ids = waiting.lock().map_err(|_| FAILED)?;
            if let Some(id) = ids.pending.take(&message["params"]["requestId"]) {
                if ids.cancelled.len() >= 256 {
                    ids.cancelled.clear();
                }
                ids.cancelled.insert(id);
            }
        }
        to_command(&input, &message)?;
    }
    Ok(())
}

pub(super) fn serve(program: &str, args: &[String], values: &Values) -> Result<()> {
    let mut cmd = command(program, args, values);
    cmd.stdin(Stdio::piped());
    let (mut process, mut output) = start(cmd)?;
    let input = Arc::new(Mutex::new(process.child().stdin.take().ok_or(FAILED)?));
    let feedback = Arc::downgrade(&input);
    let waiting = Waiting::default();
    let requests = waiting.clone();
    std::thread::Builder::new()
        .spawn(move || forward(input, requests))
        .map_err(|_| FAILED)?;
    let mut stdout = std::io::stdout().lock();
    let issue = loop {
        let reply = match read_message(&mut output) {
            Ok(Some(message)) => match checked_reply(message, values, |reply| {
                let input = feedback.upgrade().ok_or(FAILED)?;
                to_command(&input, reply)
            }) {
                Ok(Some(reply)) => reply,
                Ok(None) => continue,
                Err(reason) => break reason,
            },
            Ok(None) if waiting.lock().map_err(|_| FAILED)?.pending.is_empty() => return Ok(()),
            Ok(None) => break FAILED,
            Err(reason) => break reason,
        };
        if reply.get("method").is_none() {
            let mut ids = waiting.lock().map_err(|_| FAILED)?;
            if ids.cancelled.remove(&reply["id"]) {
                continue;
            }
            if !ids.pending.remove(&reply["id"]) {
                break PROTOCOL;
            }
        }
        send(&mut stdout, &reply)?;
    };
    for id in waiting.lock().map_err(|_| FAILED)?.pending.drain() {
        send(&mut stdout, &error(&id, -32000, issue))?;
    }
    Err(issue)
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

pub(super) fn check(program: &str, args: &[String], values: &Values, deadline: Instant) -> Result<usize> {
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

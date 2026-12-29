// SPDX-License-Identifier: MIT

use super::{FAILED, MAX_MESSAGE, PROTOCOL, Result, TIMEOUT, Values, check_exchange, read_message, redact, send};
use crate::sys::{self, WorkerChild};
use serde_json::Value;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::process::{ChildStdout, Command, Stdio};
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

pub(super) fn serve(program: &str, args: &[String], values: &Values) -> Result<()> {
    let mut cmd = command(program, args, values);
    cmd.stdin(Stdio::inherit());
    let (_process, mut output) = start(cmd)?;
    let mut stdout = std::io::stdout().lock();
    while let Some(mut reply) = read_message(&mut output)? {
        redact(&mut reply, values);
        send(&mut stdout, &reply)?;
    }
    Ok(())
}

fn response(output: &mut BufReader<ChildStdout>, id: &Value, deadline: Instant) -> Result<Value> {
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
                let message: Value = serde_json::from_slice(&bytes).map_err(|_| PROTOCOL)?;
                if message.get("id") == Some(id) && message.get("method").is_none() {
                    return Ok(message);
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
            Some(id) => response(&mut output, id, deadline),
            None => Ok(Value::Null),
        }
    })
}

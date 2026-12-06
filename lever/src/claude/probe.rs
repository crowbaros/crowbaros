//! Short-lived Claude Code `initialize` probe for sign-in identity and
//! version verification (ADR 0064).

use super::format::{parse_account_auth, sanitize_account_label};
use super::protocol::initialize_request;
use super::transport::{prepare_spawn_env, probe_args};
use crate::sys::{self, WorkerChild};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_PROBE_BYTES: usize = 512 * 1024;
const PROBE_REQ_ID: &str = "probe_init";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClaudeAccountProbe {
    pub(crate) authenticated: bool,
    pub(crate) signed_in_as: Option<String>,
    pub(crate) version: Option<String>,
}

/// Probes `program` with a short-lived `--no-session-persistence` `initialize`
/// handshake, returning `(authenticated, signed_in_as, claude_code_version)`
/// when a valid `control_response` arrives within `timeout`.
pub(crate) fn probe_claude_account(
    program: &Path,
    extra_args: &[String],
    env: &[(String, String)],
    timeout: Duration,
) -> Option<ClaudeAccountProbe> {
    let mut args = probe_args();
    args.extend(extra_args.iter().cloned());
    let (env_set, env_remove) = prepare_spawn_env(env, None, None, true);

    let mut worker = {
        let mut attempts = 0;
        loop {
            let mut cmd = Command::new(program);
            cmd.args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            for key in &env_remove {
                cmd.env_remove(key);
            }
            for (k, v) in &env_set {
                cmd.env(k, v);
            }
            match WorkerChild::spawn(cmd) {
                Ok(w) => break w,
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    };

    let mut stdin = worker.child().stdin.take()?;
    let mut stdout = worker.child().stdout.take()?;
    if sys::set_nonblocking(stdout.as_raw_fd()).is_err() {
        drop(stdin);
        worker.finish(Duration::from_millis(100));
        return None;
    }

    let req_line = format!("{}\n", initialize_request(PROBE_REQ_ID));
    if stdin.write_all(req_line.as_bytes()).is_err() || stdin.flush().is_err() {
        drop(stdin);
        worker.finish(Duration::from_millis(100));
        return None;
    }

    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    let mut scanned = 0usize;
    let mut chunk = [0u8; 8192];
    let mut result = None;
    let mut eof = false;

    let parse_line = |line: &[u8]| -> Option<Option<ClaudeAccountProbe>> {
        let text = std::str::from_utf8(line).ok()?;
        let val = serde_json::from_str::<Value>(text.trim()).ok()?;
        if val.get("type").and_then(Value::as_str) != Some("control_response") {
            return None;
        }
        let resp = val.get("response")?;
        if resp.get("request_id").and_then(Value::as_str) != Some(PROBE_REQ_ID) {
            return None;
        }
        if resp.get("subtype").and_then(Value::as_str) == Some("success") {
            let body = resp.get("response").unwrap_or(&Value::Null);
            let (authenticated, signed_in_as) = body.get("account").map(parse_account_auth).unwrap_or((false, None));
            let version = body
                .get("claude_code_version")
                .and_then(Value::as_str)
                .and_then(sanitize_account_label);
            Some(Some(ClaudeAccountProbe {
                authenticated,
                signed_in_as,
                version,
            }))
        } else {
            Some(None)
        }
    };

    'outer: loop {
        while let Some(pos) = buf[scanned..].iter().position(|&b| b == b'\n') {
            let end = scanned + pos;
            let line = buf[..end].to_vec();
            buf.drain(..=end);
            scanned = 0;
            if let Some(parsed) = parse_line(&line) {
                result = parsed;
                break 'outer;
            }
        }
        if eof {
            if !buf.is_empty()
                && let Some(parsed) = parse_line(&buf)
            {
                result = parsed;
            }
            break 'outer;
        }
        scanned = buf.len();
        if buf.len() >= MAX_PROBE_BYTES {
            break;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let timeout_ms = left.as_millis().min(libc::c_int::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: polling one valid non-blocking descriptor.
        let rc = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if rc == 0 {
            break;
        }
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() >= MAX_PROBE_BYTES {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
    }

    drop(stdin);
    worker.finish(Duration::from_millis(200));
    result
}

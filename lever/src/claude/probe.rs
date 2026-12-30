//! Short-lived Claude Code `initialize` probe for sign-in identity and
//! version verification.

use super::format::{parse_account_auth, sanitize_account_label};
use super::protocol::initialize_request;
use super::transport::{prepare_spawn_env, probe_args};
use crate::harness::{AccountProbe, AccountRequest};
use crate::sys::{self, WorkerChild};
use crowbar_protocol::lever::{CLAUDE_CONFIG_DIR_ENV, HarnessInstanceConfig};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_PROBE_BYTES: usize = 512 * 1024;
const PROBE_REQ_ID: &str = "probe_init";

/// Environment variables that sign Claude Code in on their own: an API key,
/// a bearer token for a gateway, or a long-lived token from `claude
/// setup-token`. Lever's account probe runs without the instance's sensitive
/// values, so one of these set in the keyring counts as a sign-in.
pub(crate) const CLAUDE_CODE_SIGNIN_VARS: &[&str] =
    &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"];

/// Lightweight filesystem check for Claude Code sign-in used for quick startup
/// probes or when `<program>` cannot run the `initialize` probe directly.
pub(crate) fn detect_claude_code_signin(
    env: &[(String, String)],
    sensitive_env_set: &[String],
) -> Option<Option<String>> {
    let explicit_config_dir = env
        .iter()
        .rev()
        .find(|(k, _)| k == CLAUDE_CONFIG_DIR_ENV)
        .map(|(_, v)| PathBuf::from(v))
        .filter(|p| !p.as_os_str().is_empty());
    let home_dir = env
        .iter()
        .rev()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from));

    let email = {
        let state_json = explicit_config_dir
            .as_ref()
            .map(|d| d.join(".claude.json"))
            .or_else(|| home_dir.as_ref().map(|h| h.join(".claude.json")));
        state_json
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| {
                v.get("oauthAccount")
                    .and_then(|a| a.get("emailAddress").or_else(|| a.get("email")))
                    .and_then(serde_json::Value::as_str)
                    .and_then(sanitize_account_label)
            })
    };

    let has_signin_var = sensitive_env_set
        .iter()
        .any(|k| CLAUDE_CODE_SIGNIN_VARS.contains(&k.as_str()))
        || CLAUDE_CODE_SIGNIN_VARS.iter().any(|key| {
            env.iter().rev().find(|(k, _)| k == key).map_or_else(
                || std::env::var(key).is_ok_and(|v| !v.trim().is_empty()),
                |(_, v)| !v.trim().is_empty(),
            )
        });
    if has_signin_var {
        return Some(email);
    }

    let creds_dir = explicit_config_dir.or_else(|| home_dir.map(|h| h.join(".claude")));
    if let Some(dir) = creds_dir {
        let creds = dir.join(".credentials.json");
        if let Ok(raw) = std::fs::read_to_string(&creds)
            && let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&raw)
            && !map.is_empty()
        {
            return Some(email);
        }
    }
    None
}

/// Probes `program` with a short-lived `--no-session-persistence` `initialize`
/// handshake, returning `(authenticated, signed_in_as, claude_code_version)`
/// when a valid `control_response` arrives within `timeout`.
pub(crate) fn probe_claude_account(
    program: &Path,
    instance: &HarnessInstanceConfig,
    env: &[(String, String)],
    timeout: Duration,
) -> Option<AccountProbe> {
    let mut args = probe_args();
    args.extend(instance.args.iter().cloned());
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
    let request = AccountRequest::start();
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

    let parse_line = |line: &[u8]| -> Option<Option<AccountProbe>> {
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
            let (authenticated, signed_in_as) = body.get("account").map_or((false, None), parse_account_auth);
            let version = body
                .get("claude_code_version")
                .and_then(Value::as_str)
                .and_then(sanitize_account_label);
            Some(Some(AccountProbe {
                request,
                identity: None,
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
        let timeout_ms = left.as_millis().clamp(1, libc::c_int::MAX as u128) as libc::c_int;
        let mut pfd = [libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let Ok(ready) = crate::sys::poll(&mut pfd, timeout_ms) else {
            break;
        };
        if ready == 0 {
            continue;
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
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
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

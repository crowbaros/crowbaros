//! One-shot ACP v1 session discovery (`initialize` + `session/list`).

use super::dialect::AcpDialect;
use crate::discovery::{Listing, SessionDiscoverer, meta_indicates_subagent, parse_rfc3339_unix, spec_has_data};
use crate::harness::{ExternalSession, HarnessConfig};
use crate::keyring::Keyring;
use crate::sys;
use crate::version::LEVER_VERSION;
use crate::watcher::StoreWatcher;
use agent_client_protocol_schema::ProtocolVersion;
use agent_client_protocol_schema::v1::{
    AGENT_METHOD_NAMES, ClientCapabilities, Implementation, InitializeRequest, InitializeResponse, JsonRpcMessage,
    ListSessionsRequest, ListSessionsResponse, Request, RequestId, SessionInfo,
};
use crowbar_fs::dir_watcher::Target;
use serde_json::Value;
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Upper bound for one-shot ACP discovery so a wedged harness never stalls
/// future discovery passes.
const DISCOVERY_RPC_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum pages followed via `nextCursor` in one `session/list` pass.
pub(crate) const MAX_LIST_PAGES: usize = 50;
/// Maximum line length accepted from a one-shot discovery child.
const MAX_DISCOVERY_LINE: usize = 16 * 1024 * 1024;

/// Converts an ACP v1 `SessionInfo` into Lever's harness-agnostic
/// [`ExternalSession`], skipping entries without an ID or absolute `cwd`.
pub(crate) fn session_info_to_external(info: &SessionInfo) -> Option<ExternalSession> {
    let sid = info.session_id.0.as_ref().to_string();
    if sid.is_empty() {
        return None;
    }
    let cwd = info.cwd.to_string_lossy().into_owned();
    if !Path::new(&cwd).is_absolute() {
        return None;
    }
    let title = info
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let updated = info.updated_at.as_deref().and_then(parse_rfc3339_unix);
    let is_subagent = meta_indicates_subagent(info.meta.as_ref());
    Some(ExternalSession {
        relocated_from: Vec::new(),
        continuation_key: None,
        harness_session_id: sid,
        cwd,
        title,
        created: None,
        updated,
        stamp: info.updated_at.clone(),
        is_subagent,
    })
}

/// Generic ACP v1 one-shot session discoverer: spawns an ACP harness, calls
/// `initialize` + paginated `session/list`, and immediately stops the child so
/// no harness process stays running for discovery.
pub(crate) struct AcpSessionDiscoverer {
    config: HarnessConfig,
    watch_specs: Vec<Target>,
    dialect: Box<dyn AcpDialect>,
    keyring: Option<Arc<dyn Keyring>>,
    sensitive_env: Vec<String>,
}

impl AcpSessionDiscoverer {
    pub(crate) fn new(config: HarnessConfig, watch_specs: Vec<Target>, dialect: Box<dyn AcpDialect>) -> Self {
        Self {
            config,
            watch_specs,
            dialect,
            keyring: None,
            sensitive_env: Vec::new(),
        }
    }

    pub(crate) fn with_keyring(
        config: HarnessConfig,
        watch_specs: Vec<Target>,
        dialect: Box<dyn AcpDialect>,
        keyring: Arc<dyn Keyring>,
        sensitive_env: Vec<String>,
    ) -> Self {
        Self {
            config,
            watch_specs,
            dialect,
            keyring: Some(keyring),
            sensitive_env,
        }
    }

    /// Runs a single one-shot ACP `initialize` + `session/list` against
    /// `self.config` and immediately terminates the child process.
    pub(crate) fn list_via_acp(&self) -> Result<Listing, String> {
        // Watch the store before spawn so startup writes are separated from post-answer writes.
        let mut watcher = StoreWatcher::watch(self.watch_specs.clone(), true).ok().flatten();
        let mut config = self.config.clone();
        if !self.sensitive_env.is_empty()
            && let Some(kr) = self.keyring.as_ref()
        {
            let secrets = kr
                .read_env(&config.id, &self.sensitive_env)
                .map_err(|e| e.message().to_string())?;
            for (k, v) in secrets {
                config.env.retain(|(ek, _)| ek != &k);
                config.env.push((k, v.as_str().to_string()));
            }
        }
        let (mut env_set, mut env_remove) = self.dialect.prepare_discovery_env(&config).map_err(|e| e.to_string())?;
        env_set.retain(|(k, _)| k != crate::actions::ENV_THREAD_ID);
        if !env_remove.contains(&crate::actions::ENV_THREAD_ID) {
            env_remove.push(crate::actions::ENV_THREAD_ID);
        }
        let cmd = config.command(&config.args, &env_set, &env_remove);
        let mut child = sys::WorkerChild::spawn(cmd).map_err(|e| {
            format!(
                "could not start {} to list sessions: {}",
                self.config.name,
                crate::harness_process::launch_failure(&e)
            )
        })?;
        let mut stdin = child
            .child()
            .stdin
            .take()
            .ok_or_else(|| "discovery child had no stdin pipe".to_string())?;
        let mut stdout = child
            .child()
            .stdout
            .take()
            .ok_or_else(|| "discovery child had no stdout pipe".to_string())?;
        sys::set_nonblocking(stdout.as_raw_fd())
            .map_err(|e| format!("could not set discovery stdout nonblocking: {e}"))?;

        let deadline = Instant::now() + DISCOVERY_RPC_TIMEOUT;
        let mut rpc = OneShotRpc {
            stdin: &mut stdin,
            stdout: &mut stdout,
            read_buf: Vec::new(),
            next_id: 1,
            deadline,
        };

        let mut started = None;
        let mut startup_writes = None;
        let mut first_list_write = false;
        let mut cannot_list = false;
        let outcome = (|| -> Result<Vec<ExternalSession>, String> {
            let init = InitializeRequest::new(ProtocolVersion::V1)
                .client_capabilities(ClientCapabilities::new())
                .client_info(Implementation::new("crowbar-lever", LEVER_VERSION));
            let init_val = rpc.call(AGENT_METHOD_NAMES.initialize, &init)?;
            if let Some(err) = init_val.get("error").filter(|v| !v.is_null()) {
                return Err(format!("initialize failed during discovery: {err}"));
            }
            let init_resp: InitializeResponse =
                serde_json::from_value(init_val.get("result").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("invalid initialize response during discovery: {e}"))?;
            if init_resp.protocol_version != ProtocolVersion::V1 {
                return Err("harness uses an unsupported protocol version".to_string());
            }
            if init_resp.agent_capabilities.session_capabilities.list.is_none() {
                watcher = None;
                cannot_list = true;
                return Ok(Vec::new());
            }
            startup_writes = watcher.as_mut().and_then(StoreWatcher::drain_write_bound);
            started = Some(Instant::now());
            rpc.list_all()?;
            first_list_write = watcher.as_mut().is_some_and(StoreWatcher::drain_changed);
            rpc.list_all()
        })();

        // Close pipes and wait immediately so discovery never leaves a harness process running.
        drop(rpc);
        drop(stdin);
        drop(stdout);
        child.finish(Duration::from_millis(300));
        outcome.map(|sessions| Listing {
            sessions,
            started,
            startup_writes,
            first_list_write,
            watcher,
            cannot_list,
            ..Listing::default()
        })
    }
}

/// One-shot JSON-RPC calls to a harness started for one listing.
struct OneShotRpc<'a> {
    stdin: &'a mut std::process::ChildStdin,
    stdout: &'a mut std::process::ChildStdout,
    read_buf: Vec<u8>,
    next_id: i64,
    deadline: Instant,
}

impl OneShotRpc<'_> {
    fn call<P: serde::Serialize>(&mut self, method: &str, params: &P) -> Result<Value, String> {
        let id = send_acp_request(self.stdin, &mut self.next_id, method, params)?;
        recv_acp_response(self.stdout, &mut self.read_buf, id, self.deadline)
    }

    /// Every session the harness lists, following its pages.
    fn list_all(&mut self) -> Result<Vec<ExternalSession>, String> {
        let mut all = Vec::new();
        let mut seen_ids = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_LIST_PAGES {
            let mut req = ListSessionsRequest::new();
            if let Some(ref c) = cursor {
                req = req.cursor(c.clone());
            }
            let val = self.call(AGENT_METHOD_NAMES.session_list, &req)?;
            if let Some(err) = val.get("error").filter(|v| !v.is_null()) {
                return Err(format!("session/list failed: {err}"));
            }
            let resp: ListSessionsResponse = serde_json::from_value(val.get("result").cloned().unwrap_or(Value::Null))
                .map_err(|e| format!("invalid session/list response: {e}"))?;
            if resp.sessions.is_empty() {
                break;
            }
            let mut added = 0;
            for info in resp.sessions {
                let Some(ext) = session_info_to_external(&info) else {
                    continue;
                };
                if !seen_ids.insert(ext.harness_session_id.clone()) {
                    continue;
                }
                all.push(ext);
                added += 1;
            }
            if added == 0 {
                break;
            }
            match resp.next_cursor {
                Some(next) if !next.is_empty() && Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => break,
            }
        }
        Ok(all)
    }
}

impl SessionDiscoverer for AcpSessionDiscoverer {
    fn watch_specs(&self) -> Vec<Target> {
        self.watch_specs.clone()
    }

    fn has_store_data(&self) -> bool {
        self.watch_specs.iter().any(spec_has_data)
    }

    fn list_sessions(&self) -> Result<Listing, String> {
        self.list_via_acp()
    }
}

fn send_acp_request<P: serde::Serialize>(
    stdin: &mut impl Write,
    next_id: &mut i64,
    method: &str,
    params: &P,
) -> Result<i64, String> {
    let id = *next_id;
    *next_id += 1;
    let msg = JsonRpcMessage::wrap(Request {
        id: RequestId::Number(id),
        method: method.into(),
        params: Some(params),
    });
    let line = serde_json::to_string(&msg).map_err(|e| format!("could not encode discovery RPC: {e}"))?;
    stdin
        .write_all(line.as_bytes())
        .and_then(|()| stdin.write_all(b"\n"))
        .and_then(|()| stdin.flush())
        .map_err(|e| format!("could not write discovery RPC: {e}"))?;
    Ok(id)
}

fn recv_acp_response(
    stdout: &mut std::process::ChildStdout,
    buf: &mut Vec<u8>,
    expected_id: i64,
    deadline: Instant,
) -> Result<Value, String> {
    let mut chunk = [0u8; 8192];
    loop {
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = buf[..pos].to_vec();
            buf.drain(..=pos);
            let Ok(text) = std::str::from_utf8(&line) else {
                continue;
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if val.get("id").and_then(Value::as_i64) == Some(expected_id) && val.get("method").is_none() {
                return Ok(val);
            }
        }
        if buf.len() > MAX_DISCOVERY_LINE {
            return Err("discovery harness wrote a line longer than 16 MiB".to_string());
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err("timed out waiting for harness to list sessions".to_string());
        };
        let timeout_ms = remaining.as_millis().min(i32::MAX as u128) as libc::c_int;
        let mut pfd = [libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        sys::poll(&mut pfd, timeout_ms).map_err(|e| format!("discovery poll failed: {e}"))?;
        match stdout.read(&mut chunk) {
            Ok(0) => return Err("discovery harness exited before answering".to_string()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("could not read discovery harness: {e}")),
        }
    }
}

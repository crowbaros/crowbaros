//! Non-blocking stdio NDJSON transport, env hygiene, and private `0600` MCP
//! config management for Claude Code (ADR 0064).

use crate::cgroup;
use crate::harness::HarnessSpawnError;
use crate::mcp::{self, McpServerSpec};
use crate::runtime_dir;
use crate::sys::{self, SpawnHarnessError};
use serde_json::{Map, Value, json};
use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout};
use std::time::{Duration, Instant};

const READ_BUDGET: usize = 256 * 1024;
const MAX_LINE: usize = 16 * 1024 * 1024;
const LONG_LINE: &str = "wrote a line longer than 16 MiB";

/// Host Claude Code session/launcher variables scrubbed from child processes
/// before applying instance config so an ambient parent session never leaks
/// into Lever-managed threads or probes.
pub(crate) const SCRUBBED_CLAUDE_ENV: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_DESKTOP_APP_VERSION",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CONFIG_DIR",
];

/// Owns the temporary private `0600` JSON file passed to `--mcp-config`.
/// Removed deterministically on [`Drop`], `stop`, and `kill_tree` via the
/// verified directory descriptor so unlinking never follows symlinks.
pub(crate) struct TempMcpConfigFile {
    path: PathBuf,
    dir_fd: OwnedFd,
    filename: String,
}

impl TempMcpConfigFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempMcpConfigFile {
    fn drop(&mut self) {
        runtime_dir::unlink_at(self.dir_fd.as_fd(), &self.filename);
    }
}

fn open_mcp_dir_fd(
    xdg_runtime: Option<&OsStr>,
    uid: u32,
    create: bool,
) -> Result<(OwnedFd, PathBuf), HarnessSpawnError> {
    runtime_dir::open_lever_runtime_subdir(xdg_runtime, uid, "claude-mcp", create, true)
        .map_err(HarnessSpawnError::Harness)
}

/// Writes `mcp_servers` into a freshly created `0600` regular file inside a
/// `0700` runtime directory so `CROWBAR_MCP_AUTH` never appears on argv or in
/// `claude`'s own process environment.
pub(crate) fn write_private_mcp_config(mcp_servers: &[McpServerSpec]) -> Result<TempMcpConfigFile, HarnessSpawnError> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    write_private_mcp_config_in(runtime.as_deref(), mcp_servers)
}

pub(crate) fn write_private_mcp_config_in(
    xdg_runtime: Option<&OsStr>,
    mcp_servers: &[McpServerSpec],
) -> Result<TempMcpConfigFile, HarnessSpawnError> {
    let uid = sys::current_uid();
    let (dir_fd, dir_path) = open_mcp_dir_fd(xdg_runtime, uid, true)?;

    let mut servers_map = Map::new();
    for spec in mcp_servers {
        let mut env_obj = Map::new();
        for (k, v) in &spec.env {
            env_obj.insert(k.clone(), Value::String(v.clone()));
        }
        servers_map.insert(
            spec.name.clone(),
            json!({
                "command": spec.command.to_string_lossy().into_owned(),
                "args": spec.args,
                "env": Value::Object(env_obj),
            }),
        );
    }
    let body = serde_json::to_vec(&json!({ "mcpServers": Value::Object(servers_map) }))
        .map_err(|e| HarnessSpawnError::Harness(format!("could not serialize MCP config: {e}")))?;

    for _ in 0..16 {
        let name = format!("mcp-{}-{}.json", std::process::id(), sys::random_hex(6));
        match runtime_dir::create_private_file_at(dir_fd.as_fd(), &name, &body, true) {
            Ok(()) => {
                return Ok(TempMcpConfigFile {
                    path: dir_path.join(&name),
                    dir_fd,
                    filename: name,
                });
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => {
                return Err(HarnessSpawnError::Harness(format!(
                    "could not write private MCP config file: {err}"
                )));
            }
        }
    }
    Err(HarnessSpawnError::Harness(
        "could not allocate unique private MCP config file".to_string(),
    ))
}

fn parse_mcp_config_pid(name: &[u8]) -> Option<u32> {
    let s = std::str::from_utf8(name).ok()?;
    let rest = s.strip_prefix("mcp-")?.strip_suffix(".json")?;
    let (pid_str, hex_part) = rest.split_once('-')?;
    if hex_part.is_empty() || !hex_part.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    pid_str.parse::<u32>().ok().filter(|&p| p > 0)
}

/// Startup orphan sweep: removes leftover `mcp-<pid>-<hex>.json` files from
/// crashed prior `crowbar-lever` processes while leaving any owned by live PIDs.
pub fn sweep_stale_mcp_configs() {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    sweep_stale_mcp_configs_in(runtime.as_deref());
}

pub(crate) fn sweep_stale_mcp_configs_in(xdg_runtime: Option<&OsStr>) {
    let uid = sys::current_uid();
    let Ok((dir_fd, _)) = open_mcp_dir_fd(xdg_runtime, uid, false) else {
        return;
    };
    runtime_dir::sweep_regular_files_at(dir_fd.as_fd(), uid, |name| {
        parse_mcp_config_pid(name).is_some_and(sys::pid_is_dead)
    });
}

/// Builds `(env_set, env_remove)` for spawning Claude Code cleanly.
pub(crate) fn prepare_spawn_env(
    config_env: &[(String, String)],
    thread_id: Option<&str>,
    wayland_display: Option<&Path>,
    is_probe: bool,
) -> (Vec<(String, String)>, Vec<&'static str>) {
    let mut env_remove: Vec<&'static str> = Vec::with_capacity(SCRUBBED_CLAUDE_ENV.len() + 6);
    env_remove.extend_from_slice(SCRUBBED_CLAUDE_ENV);
    env_remove.extend_from_slice(&[
        mcp::ENV_MCP_SOCKET,
        mcp::ENV_MCP_AUTH,
        mcp::ENV_MCP_SESSION,
        mcp::ENV_MCP_META_SESSION_KEY,
        crate::actions::ENV_THREAD_ID,
    ]);

    let mut env_set: Vec<(String, String)> = Vec::new();
    let set_var = |env_set: &mut Vec<(String, String)>, env_remove: &mut Vec<&'static str>, k: &str, v: &str| {
        env_set.retain(|(ek, _)| ek != k);
        env_remove.retain(|rk| *rk != k);
        env_set.push((k.to_string(), v.to_string()));
    };

    set_var(&mut env_set, &mut env_remove, "CLAUDE_CODE_ENTRYPOINT", "crowbar-lever");
    if is_probe {
        set_var(&mut env_set, &mut env_remove, "ENABLE_CLAUDEAI_MCP_SERVERS", "false");
        set_var(&mut env_set, &mut env_remove, "CLAUDE_CODE_AUTO_CONNECT_IDE", "0");
        set_var(&mut env_set, &mut env_remove, "CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1");
    } else {
        set_var(&mut env_set, &mut env_remove, "CLAUDE_CODE_FORWARD_SUBAGENT_TEXT", "1");
    }

    for (k, v) in config_env {
        // Keep MCP bridge credentials exclusively inside the private 0600 file.
        if matches!(
            k.as_str(),
            mcp::ENV_MCP_SOCKET | mcp::ENV_MCP_AUTH | mcp::ENV_MCP_SESSION | mcp::ENV_MCP_META_SESSION_KEY
        ) {
            continue;
        }
        set_var(&mut env_set, &mut env_remove, k, v);
        if !is_probe && k == "CLAUDE_CONFIG_DIR" && !v.trim().is_empty() {
            let expanded = crowbar_protocol::lever::expand_tilde(v.trim());
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&expanded);
        }
    }

    if let Some(tid) = thread_id.filter(|s| !s.is_empty()) {
        set_var(&mut env_set, &mut env_remove, crate::actions::ENV_THREAD_ID, tid);
    }
    if let Some(socket) = wayland_display {
        let val = socket.to_string_lossy().into_owned();
        set_var(&mut env_set, &mut env_remove, "WAYLAND_DISPLAY", &val);
    }

    (env_set, env_remove)
}

/// CLI flags for short-lived Claude Code probe processes (initialize handshake
/// only; never writes sessions, never runs hooks, never opens MCP servers).
pub(crate) fn probe_args() -> Vec<String> {
    let mut args = vec![
        "--output-format".into(),
        "stream-json".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--no-session-persistence".into(),
        "--settings".into(),
        r#"{"disableAllHooks":true}"#.into(),
        "--mcp-config".into(),
        r#"{"mcpServers":{}}"#.into(),
    ];
    if !Path::new("/etc/claude-code/managed-mcp.json").exists() {
        args.push("--strict-mcp-config".into());
    }
    args
}

/// CLI flags for persistent per-thread Claude Code processes.
pub(crate) fn thread_args(session_id: &str, resume: bool, mcp_config_path: &Path) -> Vec<String> {
    let mut args = vec![
        "--output-format".into(),
        "stream-json".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--permission-prompt-tool".into(),
        "stdio".into(),
        "--include-partial-messages".into(),
        "--allow-dangerously-skip-permissions".into(),
        "--permission-mode=default".into(),
        "--mcp-config".into(),
        mcp_config_path.to_string_lossy().into_owned(),
    ];
    if resume {
        args.push(format!("--resume={session_id}"));
    } else {
        args.push(format!("--session-id={session_id}"));
    }
    args
}

/// CLI flags added for a run of Lever's own, such as a title's: Claude Code
/// saves no session of it, runs none of the person's hooks in it, and has
/// none of its own tools or the person's tool servers to act with.
pub(crate) fn unsaved_args() -> Vec<String> {
    let mut args = vec![
        "--no-session-persistence".into(),
        "--settings".into(),
        r#"{"disableAllHooks":true}"#.into(),
        "--tools".into(),
        String::new(),
    ];
    if !Path::new("/etc/claude-code/managed-mcp.json").exists() {
        args.push("--strict-mcp-config".into());
    }
    args
}

/// Non-blocking stdio NDJSON transport owning one Claude Code child process.
pub(crate) struct ClaudeTransport {
    child: Child,
    started: u64,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    write_buf: Vec<u8>,
    read_buf: Vec<u8>,
    scanned: usize,
    next_id: u64,
    fault: Option<&'static str>,
    exited: bool,
    in_cgroup: bool,
    _mcp_config: Option<TempMcpConfigFile>,
}

pub(crate) struct SpawnEnv<'a> {
    pub(crate) set: &'a [(String, String)],
    pub(crate) remove: &'a [&'a str],
}

impl ClaudeTransport {
    pub(crate) fn spawn(
        name: &str,
        program: &str,
        args: &[String],
        env: SpawnEnv<'_>,
        cwd: Option<&Path>,
        cgroup_dir: Option<&Path>,
        mcp_config: Option<TempMcpConfigFile>,
    ) -> Result<Self, HarnessSpawnError> {
        let mut attempts = 0;
        let (mut child, in_cgroup) = loop {
            let cgroup_procs = cgroup_dir
                .map(cgroup::open_procs_for_exec)
                .transpose()
                .map_err(HarnessSpawnError::Cgroup)?;
            match sys::spawn_harness_in_cgroup_cwd(program, args, env.set, env.remove, cwd, cgroup_procs) {
                Ok(child) => break (child, cgroup_dir.is_some()),
                Err(SpawnHarnessError::Cgroup(err)) => {
                    return Err(HarnessSpawnError::Cgroup(err));
                }
                Err(SpawnHarnessError::Spawn(err)) if err.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(SpawnHarnessError::Spawn(err)) => {
                    return Err(HarnessSpawnError::Harness(format!(
                        "could not start harness {name}: {err}"
                    )));
                }
            }
        };
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| HarnessSpawnError::Harness("harness child had no stdin pipe".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HarnessSpawnError::Harness("harness child had no stdout pipe".to_string()))?;
        if let Err(e) = sys::set_nonblocking(stdin.as_raw_fd()).and_then(|()| sys::set_nonblocking(stdout.as_raw_fd()))
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(HarnessSpawnError::Harness(format!(
                "could not set the pipes of harness {name} nonblocking: {e}"
            )));
        }
        let started = sys::start_time(child.id()).unwrap_or(0);
        Ok(Self {
            child,
            started,
            stdin: Some(stdin),
            stdout,
            write_buf: Vec::new(),
            read_buf: Vec::new(),
            scanned: 0,
            next_id: 1,
            fault: None,
            exited: false,
            in_cgroup,
            _mcp_config: mcp_config,
        })
    }

    pub(crate) fn is_in_cgroup(&self) -> bool {
        self.in_cgroup
    }

    pub(crate) fn has_exited(&mut self) -> bool {
        if self.exited {
            return true;
        }
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            self.exited = true;
            return true;
        }
        false
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn started(&self) -> u64 {
        self.started
    }

    pub(crate) fn stdout_fd(&self) -> RawFd {
        self.stdout.as_raw_fd()
    }

    pub(crate) fn stdin_fd(&self) -> Option<RawFd> {
        self.stdin.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub(crate) fn wants_write(&self) -> bool {
        !self.write_buf.is_empty() && self.stdin.is_some()
    }

    pub(crate) fn fault(&self) -> Option<&'static str> {
        self.fault
    }

    pub(crate) fn next_request_id(&mut self) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("req_{id}")
    }

    pub(crate) fn send_json(&mut self, value: &Value) {
        let line = value.to_string();
        self.write_buf.extend_from_slice(line.as_bytes());
        self.write_buf.push(b'\n');
        let _ = self.on_writable();
    }

    pub(crate) fn on_writable(&mut self) -> bool {
        let Some(stdin) = self.stdin.as_mut() else {
            return false;
        };
        while !self.write_buf.is_empty() {
            match stdin.write(&self.write_buf) {
                Ok(0) => return false,
                Ok(n) => {
                    self.write_buf.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    pub(crate) fn read_messages(&mut self, mut on_message: impl FnMut(Value)) -> bool {
        let mut buf = [0u8; 16384];
        let mut taken = 0;
        while taken < READ_BUDGET {
            match self.stdout.read(&mut buf) {
                Ok(0) => {
                    self.drain_lines(&mut on_message);
                    return true;
                }
                Ok(n) => {
                    taken += n;
                    self.read_buf.extend_from_slice(&buf[..n]);
                    self.drain_lines(&mut on_message);
                    if self.read_buf.len() > MAX_LINE {
                        self.fault = Some(LONG_LINE);
                    }
                    if self.fault.is_some() {
                        return true;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return true,
            }
        }
        false
    }

    fn drain_lines(&mut self, on_message: &mut impl FnMut(Value)) {
        while let Some(found) = self.read_buf[self.scanned..].iter().position(|&b| b == b'\n') {
            let pos = self.scanned + found;
            if pos > MAX_LINE {
                self.fault = Some(LONG_LINE);
                return;
            }
            let line = self.read_buf[..pos].to_vec();
            self.read_buf.drain(..=pos);
            self.scanned = 0;
            let Ok(text) = std::str::from_utf8(&line) else {
                continue;
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            on_message(value);
        }
        self.scanned = self.read_buf.len();
    }

    pub(crate) fn kill_tree(mut self, keep_pids: &[u32]) {
        self.stdin.take();
        let pid = self.child.id();
        sys::kill_all_of_harness(pid, self.started, keep_pids);
        if !self.exited {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = true;
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            sys::reap_orphans(keep_pids);
            if sys::live_of_harness(pid, self.started, keep_pids).is_empty() || Instant::now() >= deadline {
                break;
            }
            sys::kill_all_of_harness(pid, self.started, keep_pids);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn stop(mut self) {
        self.stdin.take();
        if self.exited {
            return;
        }
        if self.wait_exit(Duration::from_millis(200)) {
            self.exited = true;
            return;
        }
        sys::signal_pid(self.child.id(), libc::SIGTERM);
        if self.wait_exit(Duration::from_millis(500)) {
            self.exited = true;
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.exited = true;
    }

    fn wait_exit(&mut self, patience: Duration) -> bool {
        let deadline = Instant::now() + patience;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                Ok(None) => return false,
                Err(_) => return true,
            }
        }
    }
}

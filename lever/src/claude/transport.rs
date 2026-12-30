//! Non-blocking stdio NDJSON transport, env hygiene, and private `0600` MCP
//! config management for Claude Code.

use crate::cgroup;
use crate::disk_worker::DiskWorker;
use crate::harness::{Departing, HarnessSpawnError};
use crate::harness_process::{HarnessProcess, start_failure};
use crate::mcp::{self, McpServerSpec};
use crate::runtime_dir;
use crate::sys::{self, SpawnHarnessError};
use crowbar_protocol::lever::CLAUDE_CONFIG_DIR_ENV;
use serde_json::{Map, Value, json};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    "MCP_CONNECTION_NONBLOCKING",
    CLAUDE_CONFIG_DIR_ENV,
];

/// Owns the temporary private `0600` JSON file passed to `--mcp-config`.
/// Removed deterministically on [`Drop`], `stop`, and `kill_tree` via the
/// verified directory descriptor so unlinking never follows symlinks.
pub(crate) struct TempMcpConfigFile {
    path: PathBuf,
    dir_fd: OwnedFd,
    filename: String,
    #[cfg(test)]
    removed: Option<std::sync::mpsc::Sender<std::thread::ThreadId>>,
}

thread_local! {
    static REMOVALS: RefCell<Option<DiskWorker<TempMcpConfigFile>>> = const { RefCell::new(None) };
}

pub(crate) fn finish_mcp_config_removals() {
    drop(REMOVALS.take());
}

impl TempMcpConfigFile {
    fn remove(self) {
        REMOVALS.with_borrow_mut(|slot| {
            if slot.is_none() {
                *slot = DiskWorker::start("mcp-unlink", 64, drop).ok();
            }
            if let Some(worker) = slot {
                let _ = worker.offer(self);
            }
        });
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempMcpConfigFile {
    fn drop(&mut self) {
        runtime_dir::unlink_at(self.dir_fd.as_fd(), &self.filename);
        #[cfg(test)]
        if let Some(removed) = &self.removed {
            let _ = removed.send(std::thread::current().id());
        }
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
        if spec.name == mcp::MCP_SERVER_NAME {
            let (name, key) = mcp::call_meta_key("claudecode/toolUseId");
            env_obj.insert(name, Value::String(key));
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
                    #[cfg(test)]
                    removed: None,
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
pub(crate) fn sweep_stale_mcp_configs() {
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

const KEEP_CHOSEN_MODEL_ENV: &str = "CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK";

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
        set_var(&mut env_set, &mut env_remove, KEEP_CHOSEN_MODEL_ENV, "1");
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
        if !is_probe && k == CLAUDE_CONFIG_DIR_ENV && !v.trim().is_empty() {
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
pub(crate) fn thread_args(session_id: &str, resume: bool, mcp_config_path: Option<&Path>) -> Vec<String> {
    let mut args = vec![
        "--output-format".into(),
        "stream-json".into(),
        "--input-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--permission-prompt-tool".into(),
        "stdio".into(),
        "--include-partial-messages".into(),
        "--mcp-config".into(),
        mcp_config_path.map_or_else(
            || r#"{"mcpServers":{}}"#.into(),
            |path| path.to_string_lossy().into_owned(),
        ),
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
    pub(super) process: HarnessProcess,
    next_id: u64,
    in_cgroup: bool,
    mcp_config: Option<TempMcpConfigFile>,
}

pub(crate) struct SpawnEnv<'a> {
    pub(crate) clear: bool,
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
        let (child, in_cgroup) = loop {
            let cgroup_procs = cgroup_dir
                .map(cgroup::open_procs_for_exec)
                .transpose()
                .map_err(HarnessSpawnError::Cgroup)?;
            let mut command = sys::harness_command(program, args, env.set, env.remove);
            if env.clear {
                command
                    .env_clear()
                    .envs(env.set.iter().map(|(key, value)| (key, value)));
            }
            if let Some(directory) = cwd {
                command.current_dir(directory);
            }
            match sys::spawn_harness_command(command, cgroup_procs) {
                Ok(child) => break (child, cgroup_dir.is_some()),
                Err(SpawnHarnessError::Cgroup(err)) => {
                    return Err(HarnessSpawnError::Cgroup(err));
                }
                Err(SpawnHarnessError::Spawn(err)) if err.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(SpawnHarnessError::Spawn(err)) => {
                    return Err(start_failure(name, &err, cwd));
                }
            }
        };
        Ok(Self {
            process: HarnessProcess::from_child(name, child)?,
            next_id: 1,
            in_cgroup,
            mcp_config,
        })
    }

    pub(crate) fn is_in_cgroup(&self) -> bool {
        self.in_cgroup
    }

    pub(crate) fn next_request_id(&mut self) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("req_{id}")
    }

    pub(crate) fn send_json(&mut self, value: &Value) {
        self.process.queue_line(value);
        let _ = self.process.on_writable();
    }

    pub(crate) fn kill_tree(self, keep_pids: &[u32]) {
        self.process.kill_tree(keep_pids);
        if let Some(file) = self.mcp_config {
            file.remove();
        }
    }

    pub(crate) fn finish_kill(self, keep_pids: &[u32]) {
        self.process.finish_kill(keep_pids);
        if let Some(file) = self.mcp_config {
            file.remove();
        }
    }

    pub(crate) fn stop(self) -> Option<Departing> {
        let departing = self.process.stop();
        if let Some(file) = self.mcp_config {
            file.remove();
        }
        departing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_io_joins_the_removal_worker_before_service_shutdown_returns() {
        use crate::factory::ProductionHarnessFactory;
        use crate::log::Log;
        use crate::service::Service;
        use crate::store::Store;

        let runtime = tempfile::tempdir().unwrap();
        let dir = runtime.path();
        let mut log = Log::open(dir.join("lever.log")).unwrap();
        let service = Service::new(
            Store::open(&dir.join("lever.sqlite"), 1).unwrap(),
            None,
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let config = write_private_mcp_config_in(Some(dir.as_os_str()), &[]).unwrap();
        let path = config.path().to_owned();
        config.remove();
        assert!(REMOVALS.with_borrow(Option::is_some));
        service.shutdown(&mut log).unwrap();
        assert!(!path.exists());
        assert!(REMOVALS.with_borrow(Option::is_none));
    }

    #[test]
    fn cleanup_io_unlinks_the_session_file_outside_the_loop() {
        if !crate::sys::in_reaper_test() {
            return;
        }
        let runtime = tempfile::tempdir().unwrap();
        for force in [false, true] {
            let (removed, done) = std::sync::mpsc::channel();
            let mut config = write_private_mcp_config_in(Some(runtime.path().as_os_str()), &[]).unwrap();
            config.removed = Some(removed);
            let path = config.path().to_owned();
            let transport = ClaudeTransport::spawn(
                "fixture",
                "/bin/cat",
                &[],
                SpawnEnv {
                    clear: true,
                    set: &[],
                    remove: &[],
                },
                None,
                None,
                Some(config),
            )
            .ok()
            .unwrap();
            assert!(path.is_file());
            if force {
                transport.kill_tree(&[]);
            } else if let Some(departing) = transport.stop() {
                departing.kill();
            }
            let remover = done.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(!path.exists());
            assert_ne!(remover, std::thread::current().id());
        }
    }
}

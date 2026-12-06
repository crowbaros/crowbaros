//! Non-blocking stdio NDJSON transport, env hygiene, and private `0600` MCP
//! config management for Claude Code (ADR 0064).

use crate::harness::HarnessSpawnError;
use crate::mcp::{self, McpServerSpec};
use crate::sys::{self, SpawnHarnessError};
use serde_json::{Map, Value, json};
use std::ffi::{CStr, CString, OsStr};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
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
    filename: CString,
}

impl TempMcpConfigFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempMcpConfigFile {
    fn drop(&mut self) {
        // SAFETY: `dir_fd` is an open directory fd and `filename` is a NUL-terminated component.
        unsafe {
            libc::unlinkat(self.dir_fd.as_raw_fd(), self.filename.as_ptr(), 0);
        }
    }
}

fn normalize_abs_dir(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::RootDir => normalized.push(comp.as_os_str()),
            std::path::Component::Normal(part) => normalized.push(part),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir | std::path::Component::Prefix(_) => return None,
        }
    }
    let bytes = normalized.as_os_str().as_bytes();
    let mut end = bytes.len();
    while end > 1 && bytes[end - 1] == b'/' {
        end -= 1;
    }
    Some(PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

fn cstring_from_os(s: &OsStr) -> Option<CString> {
    CString::new(s.as_bytes()).ok()
}

fn verify_dir_fd(fd: RawFd, expected_uid: Option<u32>) -> bool {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return false;
    }
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return false;
    }
    expected_uid.is_none_or(|uid| stat.st_uid == uid)
}

fn open_verified_root_dir(root: &Path, expected_uid: Option<u32>) -> Option<OwnedFd> {
    let clean = normalize_abs_dir(root)?;
    let meta = std::fs::symlink_metadata(&clean).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    let c_root = cstring_from_os(clean.as_os_str())?;
    let fd = unsafe {
        libc::open(
            c_root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    verify_dir_fd(owned.as_raw_fd(), expected_uid).then_some(owned)
}

fn open_verified_subdir(parent: RawFd, name: &CStr, uid: u32, create_mode: Option<libc::mode_t>) -> Option<OwnedFd> {
    if let Some(mode) = create_mode {
        let rc = unsafe { libc::mkdirat(parent, name.as_ptr(), mode) };
        if rc != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
            return None;
        }
    }
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    if !verify_dir_fd(owned.as_raw_fd(), Some(uid)) {
        return None;
    }
    if let Some(mode) = create_mode
        && unsafe { libc::fchmod(owned.as_raw_fd(), mode) } != 0
    {
        return None;
    }
    Some(owned)
}

fn open_mcp_dir_fd(
    xdg_runtime: Option<&OsStr>,
    uid: u32,
    create: bool,
) -> Result<(OwnedFd, PathBuf), HarnessSpawnError> {
    let mode = create.then_some(0o700);
    if let Some(rt) = xdg_runtime.filter(|s| !s.is_empty()) {
        let root_path = normalize_abs_dir(Path::new(rt)).ok_or_else(|| {
            HarnessSpawnError::Harness("XDG_RUNTIME_DIR is not a clean absolute directory".to_string())
        })?;
        let root_fd = open_verified_root_dir(&root_path, Some(uid)).ok_or_else(|| {
            HarnessSpawnError::Harness("XDG_RUNTIME_DIR failed UID/symlink directory verification".to_string())
        })?;
        let lever_fd = open_verified_subdir(root_fd.as_raw_fd(), c"crowbar-lever", uid, mode)
            .ok_or_else(|| HarnessSpawnError::Harness("could not open verified crowbar-lever runtime dir".into()))?;
        let mcp_fd = open_verified_subdir(lever_fd.as_raw_fd(), c"claude-mcp", uid, mode)
            .ok_or_else(|| HarnessSpawnError::Harness("could not open verified claude-mcp runtime dir".into()))?;
        return Ok((mcp_fd, root_path.join("crowbar-lever").join("claude-mcp")));
    }

    let tmp_raw = std::env::temp_dir();
    let tmp_path = normalize_abs_dir(&tmp_raw)
        .ok_or_else(|| HarnessSpawnError::Harness("temp dir is not a valid absolute directory".to_string()))?;
    let tmp_fd = open_verified_root_dir(&tmp_path, None)
        .ok_or_else(|| HarnessSpawnError::Harness("temp dir failed directory/symlink verification".to_string()))?;
    let user_dir_name = format!("crowbar-lever-{uid}");
    let c_user_dir = CString::new(user_dir_name.as_bytes())
        .map_err(|_| HarnessSpawnError::Harness("invalid runtime dir name".to_string()))?;
    let parent_fd = open_verified_subdir(tmp_fd.as_raw_fd(), &c_user_dir, uid, mode).ok_or_else(|| {
        HarnessSpawnError::Harness("private runtime fallback directory failed ownership/symlink verification".into())
    })?;
    let mcp_fd = open_verified_subdir(parent_fd.as_raw_fd(), c"claude-mcp", uid, mode)
        .ok_or_else(|| HarnessSpawnError::Harness("could not open verified claude-mcp fallback dir".into()))?;
    Ok((mcp_fd, tmp_path.join(user_dir_name).join("claude-mcp")))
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
        let Ok(c_name) = CString::new(name.as_bytes()) else {
            continue;
        };
        let fd = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::AlreadyExists {
                continue;
            }
            return Err(HarnessSpawnError::Harness(format!(
                "could not create private MCP config file: {err}"
            )));
        }
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        if let Err(err) = sys::fchmod(&file, 0o600)
            .and_then(|()| file.write_all(&body))
            .and_then(|()| file.flush())
        {
            unsafe {
                libc::unlinkat(dir_fd.as_raw_fd(), c_name.as_ptr(), 0);
            }
            return Err(HarnessSpawnError::Harness(format!(
                "could not write private MCP config file: {err}"
            )));
        }
        return Ok(TempMcpConfigFile {
            path: dir_path.join(name),
            dir_fd,
            filename: c_name,
        });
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

fn pid_is_dead(pid: u32) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: `kill(pid, 0)` probes existence without delivering a signal.
    unsafe { libc::kill(raw_pid, 0) != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) }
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
    let dup_fd = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return;
    }
    let dir = unsafe { libc::fdopendir(dup_fd) };
    if dir.is_null() {
        unsafe {
            libc::close(dup_fd);
        }
        return;
    }
    let mut names = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if let Some(pid) = parse_mcp_config_pid(name.to_bytes())
            && pid_is_dead(pid)
        {
            names.push(name.to_owned());
        }
    }
    unsafe {
        libc::closedir(dir);
    }
    for name in names {
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstatat(dir_fd.as_raw_fd(), name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW) } == 0
            && (stat.st_mode & libc::S_IFMT) == libc::S_IFREG
            && stat.st_uid == uid
        {
            unsafe {
                libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), 0);
            }
        }
    }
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
            let expanded = crate::settings::expand_tilde(v.trim());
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

impl ClaudeTransport {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn(
        name: &str,
        program: &str,
        args: &[String],
        env_set: &[(String, String)],
        env_remove: &[&str],
        cwd: Option<&Path>,
        cgroup_dir: Option<&Path>,
        mcp_config: Option<TempMcpConfigFile>,
    ) -> Result<Self, HarnessSpawnError> {
        let mut attempts = 0;
        let (mut child, in_cgroup) = loop {
            match sys::spawn_harness_in_cgroup_cwd(program, args, env_set, env_remove, cwd, cgroup_dir) {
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
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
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
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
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

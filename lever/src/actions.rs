// SPDX-License-Identifier: MIT
//! Dynamic OS action tool discovery and invocation from `crowbar describe`.
//!
//! Lever writes no OS action tools by hand. At startup, and whenever the
//! `crowbar` binary changes on disk, [`ActionCatalog`] runs `crowbar describe`,
//! validates the returned JSON catalog, converts each action into an MCP tool
//! definition for the `crowbar` server, and supplies read-only vs. mutating
//! metadata for OpenCode's `ask-first` permission rules.

pub(crate) mod project;

use crate::cgroup;
use crate::log::{Event, Log};
use crate::mcp;
pub(crate) use crate::mcp::ActionPermission;
use crate::sys::{ENV_WAYLAND_DISPLAY, SpawnHarnessError, WorkerChild};
use crate::watcher::StoreWatcher;
use crowbar_fs::dir_watcher::Target;
use crowbar_protocol::describe::{ACTION_WAIT, CatalogDescription, DESCRIPTION_SCHEMA_VERSION};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::fd::RawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) use crowbar_ipc::root_helper::ENV_THREAD_ID;

/// Environment variable overriding the `crowbar` command path (useful for tests).
pub(crate) const ENV_CROWBAR_BIN: &str = "CROWBAR_BIN";

/// Default installed location of `crowbar` on Base.
pub(crate) const DEFAULT_CROWBAR_BIN: &str = crowbar_protocol::describe::CROWBAR_PROGRAM;

const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(4);
/// Wait cap for one non-root OS action, aligned with [`IN_TURN_ROOT_WAIT`].
const INVOKE_TIMEOUT: Duration = ACTION_WAIT;
/// How long a thread's root action waits within its turn before parking.
pub(crate) const IN_TURN_ROOT_WAIT: Duration = Duration::from_secs(170);
const _: () = assert!(INVOKE_TIMEOUT.as_secs() == IN_TURN_ROOT_WAIT.as_secs());
const _: () = assert!(INVOKE_TIMEOUT.as_secs() < crate::mcp::BRIDGE_LONG_CALL_TIMEOUT.as_secs());
const MAX_CATALOG_BYTES: usize = crowbar_ipc::frames::DEFAULT_MAX_FRAME;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// One OS action discovered from `crowbar describe`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ActionTool {
    pub tool_name: String,
    pub thing: String,
    pub act: String,
    pub description: String,
    pub mutates: bool,
    pub needs_root: bool,
    /// Whether `crowbar` has to work out the act as root from the arguments.
    pub prepared: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl ActionTool {
    /// Renders this OS action as an MCP `tools/list` entry.
    pub(crate) fn to_mcp_tool_json(&self) -> Value {
        crowbar_protocol::lever::action_tool_definition(
            &self.tool_name,
            &self.description,
            &self.input_schema,
            self.mutates,
        )
    }
}

fn is_valid_word(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= 64
        && word
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && word.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
}

/// Parses and validates the JSON output of `crowbar describe`.
pub(crate) fn parse_description(bytes: &[u8]) -> Result<Vec<ActionTool>, String> {
    let raw: CatalogDescription =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid crowbar describe JSON: {e}"))?;
    if raw.schema_version != DESCRIPTION_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported crowbar describe schema version {} (expected {}).",
            raw.schema_version, DESCRIPTION_SCHEMA_VERSION
        ));
    }

    let mut seen = HashSet::new();
    let mut tools = Vec::with_capacity(raw.actions.len());
    for action in raw.actions {
        if !is_valid_word(&action.thing) || !is_valid_word(&action.act) {
            return Err(format!(
                "Invalid action name '{} {}': expected two lowercase words.",
                action.thing, action.act
            ));
        }
        let tool_name = crowbar_protocol::lever::action_tool_name(&action.thing, &action.act);
        if mcp::is_builtin_tool(&tool_name) {
            return Err(format!("OS action '{tool_name}' collides with a built-in Lever tool."));
        }
        if !seen.insert(tool_name.clone()) {
            return Err(format!("Duplicate OS action tool '{tool_name}'."));
        }
        if !action.input_schema.is_object() || action.input_schema.get("type").and_then(Value::as_str) != Some("object")
        {
            return Err(format!(
                "OS action '{tool_name}' input_schema must be a JSON Schema object."
            ));
        }
        let command = format!("{} {}", action.thing, action.act);
        if raw.person_only.contains(&command) {
            continue;
        }
        let description = action.tool_description();
        tools.push(ActionTool {
            tool_name,
            thing: action.thing,
            act: action.act,
            description,
            mutates: action.mutates,
            needs_root: action.needs_root,
            prepared: raw.prepared.contains(&command),
            input_schema: action.input_schema,
            output_schema: action.output_schema,
        });
    }
    Ok(tools)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BinaryFingerprint {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    len: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
}

fn binary_fingerprint(path: &Path) -> Option<BinaryFingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.mode() & 0o111 == 0 {
        return None;
    }
    Some(BinaryFingerprint {
        dev: meta.dev(),
        ino: meta.ino(),
        mode: meta.mode(),
        uid: meta.uid(),
        gid: meta.gid(),
        len: meta.len(),
        mtime_sec: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
    })
}

/// Resolves the `crowbar` executable path from `CROWBAR_BIN`, `/usr/local/bin/crowbar`,
/// or `PATH`. Returns `None` when `CROWBAR_BIN` is explicitly set to an empty string
/// (allowing tests to disable OS action discovery).
pub(crate) fn resolve_crowbar_bin() -> Option<PathBuf> {
    if let Some(val) = std::env::var_os(ENV_CROWBAR_BIN) {
        if val.is_empty() {
            return None;
        }
        return Some(PathBuf::from(val));
    }
    let default = PathBuf::from(DEFAULT_CROWBAR_BIN);
    if default.is_file() {
        return Some(default);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("crowbar");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // Watch the default install path so a future `crowbar` installation is picked up automatically.
    Some(default)
}

/// Runs `program` with `args` and optional stdin via [`WorkerChild`] (so
/// Lever's orphan reaper and harness process-tree tracking never interfere with
/// it), setting [`ENV_THREAD_ID`] and placing the child in `cgroup_dir` when
/// invoked for a thread, setting [`ENV_WAYLAND_DISPLAY`] to `wayland_display`
#[derive(Default, Clone, Copy)]
pub(crate) struct ActionRunContext<'a> {
    pub(crate) thread_id: Option<&'a str>,
    pub(crate) cgroup_dir: Option<&'a Path>,
    pub(crate) wayland_display: Option<&'a Path>,
    pub(crate) cancel: Option<&'a StartGate>,
    pub(crate) copy_create_deadline: Option<Instant>,
}

pub(crate) fn copy_creation_timeout(deadline: Option<Instant>) -> Option<String> {
    deadline
        .filter(|at| *at <= Instant::now())
        .map(|_| format!("conflict: {}", crowbar_protocol::describe::SYSTEM_COPY_BUSY))
}

const CANCELLED: &str = "The crowbar command was cancelled.";

/// Whether an action may still start a program. Once `close` returns, none
/// starts.
#[derive(Default)]
pub(crate) struct StartGate(std::sync::Mutex<bool>);

impl StartGate {
    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn close(&self) {
        *self.lock() = true;
    }

    fn closed(&self) -> bool {
        *self.lock()
    }

    fn start<T>(&self, start: impl FnOnce() -> T) -> Option<T> {
        let closed = self.lock();
        (!*closed).then(start)
    }
}

/// (and removing Lever's own otherwise), and collecting bounded stdout and
/// stderr within `timeout`.
fn run_bounded(
    program: &Path,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    ctx: ActionRunContext<'_>,
    mut log: Option<&mut Log>,
    timeout: Duration,
    stdout_limit: usize,
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    let build_cmd = || {
        let mut cmd = Command::new(program);
        cmd.args(args);
        set_child_env(&mut cmd, ctx.thread_id, ctx.wayland_display);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin_bytes.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        cmd
    };

    let mut worker = {
        let mut attempt = 0;
        let mut active_cgroup = ctx.cgroup_dir;
        loop {
            let start = || {
                active_cgroup
                    .map(cgroup::open_procs_for_exec)
                    .transpose()
                    .map_err(SpawnHarnessError::Cgroup)
                    .and_then(|procs| WorkerChild::spawn_in_cgroup_before(build_cmd(), procs, ctx.copy_create_deadline))
            };
            if let Some(reason) = copy_creation_timeout(ctx.copy_create_deadline) {
                return Err(reason);
            }
            let spawned = match ctx.cancel {
                Some(gate) => gate.start(start).ok_or(CANCELLED)?,
                None => start(),
            };
            match spawned {
                Ok(child) => break child,
                Err(SpawnHarnessError::Cgroup(err)) => {
                    if let (Some(log), Some(dir)) = (log.as_deref_mut(), active_cgroup) {
                        let who = ctx.thread_id.unwrap_or("unknown");
                        let _ = log.write(
                            Event::Error,
                            &format!(
                                "could not place crowbar for thread {who} in control group {} ({err}); running without control group placement",
                                dir.display()
                            ),
                        );
                    }
                    active_cgroup = None;
                }
                Err(SpawnHarnessError::Spawn(e))
                    if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 5 =>
                {
                    attempt += 1;
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(SpawnHarnessError::Spawn(e))
                    if e.kind() == std::io::ErrorKind::TimedOut
                        && let Some(reason) = copy_creation_timeout(ctx.copy_create_deadline) =>
                {
                    return Err(reason);
                }
                Err(SpawnHarnessError::Spawn(e)) => return Err(format!("Could not start crowbar: {e}")),
            }
        }
    };

    let stdout_pipe = worker.child().stdout.take();
    let stderr_pipe = worker.child().stderr.take();
    let out_thread = std::thread::spawn(move || read_bounded_pipe(stdout_pipe, stdout_limit));
    let err_thread = std::thread::spawn(move || read_bounded_pipe(stderr_pipe, MAX_OUTPUT_BYTES));
    let stdin_thread = if let Some(bytes) = stdin_bytes
        && let Some(mut stdin) = worker.child().stdin.take()
    {
        let owned = bytes.to_vec();
        Some(std::thread::spawn(move || {
            let _ = stdin.write_all(&owned);
        }))
    } else {
        None
    };

    let cleanup = |mut worker: crate::sys::WorkerChild,
                   stdin_thread: Option<std::thread::JoinHandle<()>>,
                   out_thread: std::thread::JoinHandle<(Vec<u8>, bool)>,
                   err_thread: std::thread::JoinHandle<(Vec<u8>, bool)>| {
        let _ = worker.finish(Duration::from_millis(50));
        if let Some(t) = stdin_thread {
            let _ = t.join();
        }
        let _ = out_thread.join();
        let _ = err_thread.join();
    };

    let deadline = Instant::now() + timeout;
    let status = loop {
        match worker.child().try_wait() {
            Ok(Some(status)) => {
                let _ = worker.finish(Duration::from_millis(50));
                break status;
            }
            Ok(None) => {
                if ctx.cancel.is_some_and(StartGate::closed) {
                    cleanup(worker, stdin_thread, out_thread, err_thread);
                    return Err(CANCELLED.to_string());
                }
                if Instant::now() >= deadline {
                    cleanup(worker, stdin_thread, out_thread, err_thread);
                    return Err(
                        "The crowbar command timed out. Check the current state (for example with the matching list or get action) before retrying."
                            .to_string(),
                    );
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                cleanup(worker, stdin_thread, out_thread, err_thread);
                return Err(format!("Failed waiting for crowbar: {e}"));
            }
        }
    };

    if let Some(t) = stdin_thread {
        let _ = t.join();
    }
    let (stdout, out_overflow) = out_thread.join().unwrap_or_default();
    let (stderr, err_overflow) = err_thread.join().unwrap_or_default();
    if out_overflow || err_overflow {
        let limit = if err_overflow { MAX_OUTPUT_BYTES } else { stdout_limit };
        return Err(format!(
            "The crowbar command exceeded the {} KiB output limit.",
            limit / 1024
        ));
    }
    let code = status.code().unwrap_or(-1);
    Ok((code, stdout, stderr))
}

/// Sets the environment of a `crowbar` child: strips Lever's internal MCP
/// bridge secrets, and sets [`ENV_THREAD_ID`] and [`ENV_WAYLAND_DISPLAY`] for
/// a thread's call, removing both otherwise.
fn set_child_env(cmd: &mut Command, thread_id: Option<&str>, wayland_display: Option<&Path>) {
    for key in [
        mcp::ENV_MCP_SOCKET,
        mcp::ENV_MCP_AUTH,
        mcp::ENV_MCP_SESSION,
        mcp::ENV_MCP_META_SESSION_KEY,
    ] {
        cmd.env_remove(key);
    }
    if let Some(tid) = thread_id {
        cmd.env(ENV_THREAD_ID, tid);
    } else {
        cmd.env_remove(ENV_THREAD_ID);
    }
    // Thread calls use only that thread's Wayland socket, never Lever's ambient display.
    if let Some(display) = wayland_display.filter(|_| thread_id.is_some()) {
        cmd.env(ENV_WAYLAND_DISPLAY, display);
    } else {
        cmd.env_remove(ENV_WAYLAND_DISPLAY);
    }
}

fn read_bounded_pipe(pipe: Option<impl Read>, limit: usize) -> (Vec<u8>, bool) {
    let Some(pipe) = pipe else {
        return (Vec::new(), false);
    };
    let mut buf = Vec::new();
    let _ = pipe.take((limit + 1) as u64).read_to_end(&mut buf);
    if buf.len() > limit {
        buf.truncate(limit);
        return (buf, true);
    }
    (buf, false)
}

/// Discovered OS actions and `inotify` watcher on the `crowbar` binary.
pub(crate) struct ActionCatalog {
    binary: Option<PathBuf>,
    tools: Vec<ActionTool>,
    watcher: Option<StoreWatcher>,
    last_fingerprint: Option<BinaryFingerprint>,
}

impl ActionCatalog {
    /// Creates an [`ActionCatalog`] for `binary` (or [`resolve_crowbar_bin`] when
    /// `None`), immediately running `crowbar describe` if the binary is present
    /// and arming an `inotify` watch on its directory.
    pub(crate) fn new(binary: Option<PathBuf>) -> Self {
        let binary = binary.or_else(resolve_crowbar_bin);
        let watcher = binary.as_ref().and_then(|path| {
            let parent = path.parent()?.to_path_buf();
            let name = path.file_name()?.to_str()?.to_string();
            StoreWatcher::new(vec![Target {
                dir: parent,
                filenames: vec![name],
            }])
            .ok()
            .flatten()
        });
        let mut catalog = Self {
            binary,
            tools: Vec::new(),
            watcher,
            last_fingerprint: None,
        };
        let _ = catalog.refresh();
        catalog
    }

    pub(crate) fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }

    pub(crate) fn watcher_fd(&self) -> Option<RawFd> {
        self.watcher.as_ref().map(StoreWatcher::fd)
    }

    pub(crate) fn tools(&self) -> &[ActionTool] {
        &self.tools
    }

    pub(crate) fn copy_action(&self, tool: &str) -> Option<&ActionTool> {
        let act = tool.strip_prefix("system_copy_")?;
        let (writes, prepares) = match act {
            "create" | "run" => (true, false),
            "list" | "changes" => (false, false),
            "apply" => (true, true),
            _ => return None,
        };
        self.get(tool).filter(|action| {
            action.thing == "system-copy"
                && action.act == act
                && action.mutates == writes
                && action.needs_root == prepares
                && action.prepared == prepares
        })
    }

    pub(crate) fn supports_system_copy(&self) -> bool {
        self.binary().is_some()
            && ["system_copy_create", "system_copy_list"]
                .iter()
                .chain(crate::mcp::SYSTEM_COPY_TOOLS)
                .all(|tool| self.copy_action(tool).is_some())
    }

    pub(crate) fn get(&self, tool_name: &str) -> Option<&ActionTool> {
        self.tools.iter().find(|t| t.tool_name == tool_name)
    }

    /// MCP `tools/list` JSON definitions for every discovered OS action.
    pub(crate) fn mcp_tool_definitions(&self) -> Vec<Value> {
        self.tools.iter().map(ActionTool::to_mcp_tool_json).collect()
    }

    /// Permission metadata (`mutates`, `needs_root`) for every discovered OS
    /// action, used by harness config builders such as OpenCode's `ask-first`
    /// rules.
    pub(crate) fn permission_specs(&self) -> Vec<ActionPermission> {
        self.tools
            .iter()
            .map(|t| ActionPermission {
                tool_name: t.tool_name.clone(),
                mutates: t.mutates,
                needs_root: t.needs_root,
            })
            .collect()
    }

    /// Drains the `inotify` watcher and reloads `crowbar describe` when the
    /// binary changed. Returns `Ok(true)` if the catalog of tools changed.
    pub(crate) fn on_watcher_readable(&mut self) -> Result<bool, String> {
        let woke = self.watcher.as_mut().is_some_and(StoreWatcher::drain_changed);
        if !woke {
            return Ok(false);
        }
        self.refresh()
    }

    /// Re-checks the binary fingerprint and runs `crowbar describe` if the binary
    /// appeared, changed, or disappeared. Returns `Ok(true)` if `self.tools` changed.
    pub(crate) fn refresh(&mut self) -> Result<bool, String> {
        let Some(bin) = self.binary.as_ref() else {
            return Ok(false);
        };
        let fp = binary_fingerprint(bin);
        if fp == self.last_fingerprint {
            return Ok(false);
        }
        let previous = std::mem::take(&mut self.tools);
        self.last_fingerprint = None;
        if fp.is_none() {
            return Ok(!previous.is_empty());
        }

        let (code, stdout, stderr) = run_bounded(
            bin,
            &["describe"],
            None,
            ActionRunContext::default(),
            None,
            DESCRIBE_TIMEOUT,
            MAX_CATALOG_BYTES,
        )?;
        if code != 0 {
            let err_text = String::from_utf8_lossy(&stderr).trim().to_string();
            return Err(format!("crowbar describe exited with status {code}: {err_text}"));
        }
        let next = parse_description(&stdout)?;
        self.last_fingerprint = fp;
        let changed = next != previous;
        self.tools = next;
        Ok(changed)
    }

    /// Invokes one discovered OS action via `crowbar <thing> <act> --json --input -`
    /// on behalf of `thread_id`, setting [`ENV_THREAD_ID`] and placing the child
    /// into `cgroup_dir` when available so the root helper attributes
    /// the act to that thread, and setting [`ENV_WAYLAND_DISPLAY`] to the
    /// thread's own Fulcrum socket when there is one, so an action that reaches
    /// Fulcrum does so as that thread. With no socket, the child has no
    /// `WAYLAND_DISPLAY`, and an action that needs one reports it unavailable.
    #[cfg(test)]
    pub(crate) fn invoke(
        &self,
        action: &ActionTool,
        arguments: &Value,
        thread_id: &str,
        cgroup_dir: Option<&Path>,
        wayland_display: Option<&Path>,
        log: Option<&mut Log>,
    ) -> (bool, String) {
        let Some(bin) = self.binary.as_ref() else {
            return (false, "The crowbar command is not configured.".to_string());
        };
        invoke_binary(
            bin,
            action,
            arguments,
            ActionRunContext {
                thread_id: Some(thread_id),
                cgroup_dir,
                wayland_display,
                cancel: None,
                copy_create_deadline: None,
            },
            log,
        )
    }
}

/// Invokes one discovered OS action using an explicit `crowbar` binary path,
/// suitable for running off Lever's main event loop with cancellation support.
/// Of an action that is `prepared`, it answers with the act as root to ask
/// for, and nothing is asked for or changed.
pub(crate) fn invoke_binary(
    bin: &Path,
    action: &ActionTool,
    arguments: &Value,
    ctx: ActionRunContext<'_>,
    log: Option<&mut Log>,
) -> (bool, String) {
    if ctx.thread_id.unwrap_or_default().is_empty() {
        return (false, "Missing calling thread ID for action invocation.".to_string());
    }
    let payload = match arguments {
        Value::Null => json!({}),
        Value::Object(_) => arguments.clone(),
        _ => return (false, format!("{} arguments must be a JSON object.", action.tool_name)),
    };
    let bytes = match serde_json::to_vec(&payload) {
        Ok(b) => b,
        Err(e) => return (false, format!("Failed to encode arguments: {e}")),
    };
    let prepare = action.prepared.then_some("--prepare");
    let words: Vec<&str> = [action.thing.as_str(), &action.act, "--json", "--input", "-"]
        .into_iter()
        .chain(prepare)
        .collect();
    match run_bounded(bin, &words, Some(&bytes), ctx, log, INVOKE_TIMEOUT, MAX_OUTPUT_BYTES) {
        Ok((0, stdout, _)) => {
            let text = String::from_utf8_lossy(&stdout).trim().to_string();
            (true, text)
        }
        Ok((code, stdout, stderr)) => {
            if let Ok(val) = serde_json::from_slice::<Value>(&stderr)
                && let Some(err_obj) = val.get("error").and_then(Value::as_object)
            {
                let kind = err_obj.get("kind").and_then(Value::as_str).unwrap_or("error");
                let msg = err_obj
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Action failed.");
                return (false, format!("{kind}: {msg}"));
            }
            let err_text = String::from_utf8_lossy(&stderr).trim().to_string();
            let out_text = String::from_utf8_lossy(&stdout).trim().to_string();
            let detail = if !err_text.is_empty() {
                err_text
            } else if !out_text.is_empty() {
                out_text
            } else {
                format!("crowbar exited with status {code}.")
            };
            (false, detail)
        }
        Err(err) => (false, err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lever-actions-test-{label}-{}-{stamp}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_valid_description_and_maps_read_only_vs_mutating_annotations() {
        let doc = json!({
            "schema_version": 1,
            "actions": [
                {
                    "thing": "appearance",
                    "act": "get",
                    "summary": "Read appearance.",
                    "description": "Read the person's desktop appearance.",
                    "mutates": false,
                    "needs_root": false,
                    "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
                    "output_schema": { "type": "object", "properties": {} }
                },
                {
                    "thing": "appearance",
                    "act": "set",
                    "summary": "Change appearance.",
                    "description": "Change the person's desktop appearance.",
                    "mutates": true,
                    "needs_root": false,
                    "input_schema": {
                        "type": "object",
                        "properties": { "theme": { "type": "string" } },
                        "additionalProperties": false
                    },
                    "output_schema": { "type": "object", "properties": {} }
                }
            ]
        });
        let tools = parse_description(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].tool_name, "appearance_get");
        assert_eq!(tools[0].to_mcp_tool_json()["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[0].to_mcp_tool_json()["annotations"]["destructiveHint"], false);
        assert_eq!(tools[1].tool_name, "appearance_set");
        assert_eq!(tools[1].to_mcp_tool_json()["annotations"]["readOnlyHint"], false);
        assert_eq!(tools[1].to_mcp_tool_json()["annotations"]["destructiveHint"], true);
    }

    #[test]
    fn descriptions_prefer_the_summary_and_keep_actions_without_one_discoverable() {
        let doc = json!({
            "schema_version": 1,
            "actions": [
                {"thing":"apps", "act":"list", "summary":" List apps. ", "description":"Long guide.",
                 "mutates":false, "needs_root":false, "input_schema":{"type":"object"}},
                {"thing":"snapshots", "act":"list", "summary":" ", "description":" List snapshots. ",
                 "mutates":false, "needs_root":true, "input_schema":{"type":"object"}},
                {"thing":"night-light", "act":"set", "mutates":true, "needs_root":false, "input_schema":{"type":"object"}}
            ]
        });
        let tools = parse_description(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(tools[0].to_mcp_tool_json()["description"], "List apps.");
        assert_eq!(
            tools[1].to_mcp_tool_json()["description"],
            "List snapshots. Reads as root."
        );
        assert_eq!(tools[2].to_mcp_tool_json()["description"], "night-light set");
    }

    #[test]
    fn rejects_builtin_collision_duplicate_and_bad_schema_version() {
        let bad_ver = json!({ "schema_version": 99, "actions": [] });
        assert!(parse_description(&serde_json::to_vec(&bad_ver).unwrap()).is_err());

        let collision = json!({
            "schema_version": 1,
            "actions": [{
                "thing": "make",
                "act": "project",
                "mutates": true,
                "needs_root": false,
                "input_schema": { "type": "object" }
            }]
        });
        assert!(
            parse_description(&serde_json::to_vec(&collision).unwrap())
                .unwrap_err()
                .contains("collides")
        );

        let dup = json!({
            "schema_version": 1,
            "actions": [
                { "thing": "appearance", "act": "get", "mutates": false, "needs_root": false, "input_schema": { "type": "object" } },
                { "thing": "appearance", "act": "get", "mutates": false, "needs_root": false, "input_schema": { "type": "object" } }
            ]
        });
        assert!(
            parse_description(&serde_json::to_vec(&dup).unwrap())
                .unwrap_err()
                .contains("Duplicate")
        );
    }

    #[test]
    fn catalog_reloads_when_binary_changes_on_disk() {
        let dir = temp_dir("reload");
        let bin = dir.join("crowbar");

        let write_script = |path: &Path, actions_json: &str| {
            let tmp = path.with_extension("tmp");
            let body = format!(
                "#!/bin/sh\nif [ \"$1\" = describe ]; then\n  cat <<'EOF'\n{actions_json}\nEOF\n  exit 0\nfi\necho '{{\"ok\":true}}'\n"
            );
            fs::write(&tmp, body).unwrap();
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
            fs::rename(&tmp, path).unwrap();
        };

        write_script(
            &bin,
            r#"{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}"#,
        );

        let mut catalog = ActionCatalog::new(Some(bin.clone()));
        assert_eq!(catalog.tools().len(), 1);
        assert_eq!(catalog.tools()[0].tool_name, "appearance_get");
        assert_eq!(
            catalog.permission_specs(),
            vec![ActionPermission {
                tool_name: "appearance_get".to_string(),
                mutates: false,
                needs_root: false,
            }]
        );

        write_script(
            &bin,
            r#"{"schema_version":1,"actions":[{"thing":"appearance","act":"get","summary":"Read","description":"Read","mutates":false,"needs_root":false,"input_schema":{"type":"object","properties":{}}},{"thing":"appearance","act":"set","summary":"Set","description":"Set","mutates":true,"needs_root":false,"input_schema":{"type":"object","properties":{}}}]}"#,
        );

        assert!(catalog.on_watcher_readable().unwrap());
        assert_eq!(catalog.tools().len(), 2);
        assert_eq!(
            catalog.permission_specs(),
            vec![
                ActionPermission {
                    tool_name: "appearance_get".to_string(),
                    mutates: false,
                    needs_root: false,
                },
                ActionPermission {
                    tool_name: "appearance_set".to_string(),
                    mutates: true,
                    needs_root: false,
                },
            ]
        );

        fs::set_permissions(&bin, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(catalog.refresh().unwrap());
        assert!(catalog.mcp_tool_definitions().is_empty());
        assert!(catalog.permission_specs().is_empty());
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(catalog.refresh().unwrap());
        assert_eq!(catalog.tools().len(), 2);

        fs::remove_file(&bin).unwrap();
        assert!(catalog.refresh().unwrap());
        assert!(catalog.tools().is_empty());
        assert!(!catalog.refresh().unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_retries_after_transient_describe_failure() {
        let dir = temp_dir("transient");
        let bin = dir.join("crowbar");
        let flag = dir.join("ready");
        let body = format!(
            "#!/bin/sh\nif [ ! -f \"{}\" ]; then\n  echo 'busy' >&2\n  exit 1\nfi\ncat <<'EOF'\n{{\"schema_version\":1,\"actions\":[{{\"thing\":\"appearance\",\"act\":\"get\",\"summary\":\"Read\",\"description\":\"Read\",\"mutates\":false,\"needs_root\":false,\"input_schema\":{{\"type\":\"object\",\"properties\":{{}}}}}}]}}\nEOF\n",
            flag.display()
        );
        fs::write(&bin, body).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let mut catalog = ActionCatalog::new(Some(bin.clone()));
        assert!(catalog.tools().is_empty());

        fs::write(&flag, b"ok").unwrap();
        assert!(catalog.refresh().unwrap());
        assert_eq!(catalog.tools().len(), 1);
        assert_eq!(catalog.tools()[0].tool_name, "appearance_get");

        fs::remove_file(&flag).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(catalog.refresh().is_err());
        assert!(catalog.mcp_tool_definitions().is_empty());
        assert!(catalog.permission_specs().is_empty());
        fs::write(&flag, b"ok").unwrap();
        assert!(catalog.refresh().unwrap());
        assert!(catalog.get("appearance_get").is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invoke_formats_structured_error_plain_stderr_and_rejects_non_object_args() {
        let dir = temp_dir("invoke-errors");
        let bin = dir.join("crowbar");
        let body = r#"#!/bin/sh
if [ "$1" = describe ]; then
  echo '{"schema_version":1,"actions":[{"thing":"demo","act":"jsonerr","mutates":false,"needs_root":false,"input_schema":{"type":"object"}},{"thing":"demo","act":"plainerr","mutates":false,"needs_root":false,"input_schema":{"type":"object"}}]}'
  exit 0
fi
if [ "$2" = jsonerr ]; then
  echo '{"error":{"kind":"invalid-input","message":"bad theme"}}' >&2
  exit 2
fi
echo 'plain failure line' >&2
exit 1
"#;
        fs::write(&bin, body).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let catalog = ActionCatalog::new(Some(bin));
        let json_action = catalog.get("demo_jsonerr").unwrap();
        let (ok, msg) = catalog.invoke(json_action, &json!({}), "t-test1", None, None, None);
        assert!(!ok);
        assert_eq!(msg, "invalid-input: bad theme");

        let (ok, msg) = catalog.invoke(json_action, &json!(["not-an-object"]), "t-test1", None, None, None);
        assert!(!ok);
        assert!(msg.contains("must be a JSON object"), "{msg}");

        let (ok, msg) = catalog.invoke(json_action, &json!({}), "", None, None, None);
        assert!(!ok);
        assert!(msg.contains("Missing calling thread ID"), "{msg}");

        let plain_action = catalog.get("demo_plainerr").unwrap();
        let (ok, msg) = catalog.invoke(plain_action, &Value::Null, "t-test1", None, None, None);
        assert!(!ok);
        assert_eq!(msg, "plain failure line");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_action_for_the_person_alone_is_no_tool() {
        let action = |act: &str| json!({"thing":"record","act":act,"mutates":true,"needs_root":false,"input_schema":{"type":"object"}});
        let doc = json!({
            "schema_version": 1,
            "actions": [action("start"), action("stop")],
            "person_only": ["record start"]
        });
        let tools = parse_description(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(
            tools.iter().map(|t| t.tool_name.as_str()).collect::<Vec<_>>(),
            ["record_stop"]
        );
    }

    #[test]
    fn parses_all_four_action_kinds_into_permission_specs() {
        let doc = json!({
            "schema_version": 1,
            "actions": [
                {
                    "thing": "appearance",
                    "act": "get",
                    "mutates": false,
                    "needs_root": false,
                    "input_schema": { "type": "object" }
                },
                {
                    "thing": "appearance",
                    "act": "set",
                    "mutates": true,
                    "needs_root": false,
                    "input_schema": { "type": "object" }
                },
                {
                    "thing": "snapshots",
                    "act": "list",
                    "mutates": false,
                    "needs_root": true,
                    "input_schema": { "type": "object" }
                },
                {
                    "thing": "software",
                    "act": "install",
                    "mutates": true,
                    "needs_root": true,
                    "input_schema": { "type": "object" }
                }
            ]
        });
        let tools = parse_description(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(tools.len(), 4);
        assert_eq!(
            tools
                .iter()
                .map(|t| (t.tool_name.as_str(), t.mutates, t.needs_root))
                .collect::<Vec<_>>(),
            vec![
                ("appearance_get", false, false),
                ("appearance_set", true, false),
                ("snapshots_list", false, true),
                ("software_install", true, true),
            ]
        );
        assert_eq!(tools[2].to_mcp_tool_json()["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[2].to_mcp_tool_json()["annotations"]["destructiveHint"], false);
        assert_eq!(tools[3].to_mcp_tool_json()["annotations"]["readOnlyHint"], false);
        assert_eq!(tools[3].to_mcp_tool_json()["annotations"]["destructiveHint"], true);
    }

    fn launch(gate: &StartGate, copy_create_deadline: Option<Instant>) -> (Result<(), String>, bool) {
        let dir = temp_dir("action-launch");
        let bin = dir.join("app");
        let ran = dir.join("launched");
        fs::write(&bin, format!("#!/bin/sh\n: > \"{}\"\n", ran.display())).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = ActionRunContext {
            thread_id: Some("child"),
            cancel: Some(gate),
            copy_create_deadline,
            ..Default::default()
        };
        let launched = run_bounded(&bin, &[], None, ctx, None, Duration::from_secs(5), 10);
        let ran = ran.exists();
        fs::remove_dir_all(dir).unwrap();
        (launched.map(|_| ()), ran)
    }

    #[test]
    fn an_expired_copy_retry_cannot_start_its_program_even_after_leaving_the_queue() {
        let expired = format!("conflict: {}", crowbar_protocol::describe::SYSTEM_COPY_BUSY);
        assert_eq!(
            launch(&StartGate::default(), Some(Instant::now())),
            (Err(expired), false)
        );
        assert_eq!(
            launch(&StartGate::default(), Some(Instant::now() + ACTION_WAIT)),
            (Ok(()), true)
        );
    }

    #[test]
    fn the_copy_deadline_still_applies_after_waiting_for_the_worker_registry() {
        let gate = StartGate::default();
        let registry = crate::sys::hold_worker_registry();
        let deadline = Instant::now() + Duration::from_millis(250);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| launch(&gate, Some(deadline)));
            while gate.0.try_lock().is_ok() {
                assert!(Instant::now() < deadline, "worker did not reach the start gate");
                std::thread::yield_now();
            }
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            drop(registry);
            let expired = format!("conflict: {}", crowbar_protocol::describe::SYSTEM_COPY_BUSY);
            assert_eq!(worker.join().unwrap(), (Err(expired), false));
        });
    }

    #[test]
    fn a_stopped_action_never_launches_its_program() {
        let gate = StartGate::default();
        gate.close();
        assert_eq!(launch(&gate, None), (Err(CANCELLED.into()), false));
        assert_eq!(launch(&StartGate::default(), None), (Ok(()), true));
    }

    #[test]
    fn closing_the_gate_waits_for_a_start_under_way_and_lets_none_begin_after() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for _ in 0..200 {
            let gate = StartGate::default();
            let started = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                let worker = scope.spawn(
                    || {
                        while gate.start(|| started.fetch_add(1, Ordering::SeqCst)).is_some() {}
                    },
                );
                gate.close();
                let at_close = started.load(Ordering::SeqCst);
                worker.join().unwrap();
                assert_eq!(started.load(Ordering::SeqCst), at_close);
            });
        }
    }

    #[test]
    fn invoke_passes_thread_id_and_places_child_in_cgroup_with_graceful_fallback() {
        let dir = temp_dir("thread-id-cgroup");
        let bin = dir.join("crowbar");
        let describe_env = dir.join("describe-thread.txt");
        let body = format!(
            r#"#!/bin/sh
if [ "$1" = describe ]; then
  printf '%s' "${{CROWBAR_THREAD_ID:-UNSET}}" > "{desc_env}"
  echo '{{"schema_version":1,"actions":[{{"thing":"snapshots","act":"list","mutates":false,"needs_root":true,"input_schema":{{"type":"object"}}}}]}}'
  exit 0
fi
printf '{{"thread":"%s","mcp_auth":"%s"}}\n' "${{CROWBAR_THREAD_ID:-UNSET}}" "${{CROWBAR_MCP_AUTH:-UNSET}}"
"#,
            desc_env = describe_env.display()
        );
        fs::write(&bin, body).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let catalog = ActionCatalog::new(Some(bin));
        assert_eq!(fs::read_to_string(&describe_env).unwrap(), "UNSET");
        let action = catalog.get("snapshots_list").unwrap();

        let cg_dir = dir.join("threads/t-alpha123");
        fs::create_dir_all(&cg_dir).unwrap();
        let procs_path = cg_dir.join("cgroup.procs");
        fs::write(&procs_path, "").unwrap();

        let log_path = dir.join("lever.log");
        let mut log = Log::open(log_path.clone()).unwrap();
        let (ok, out) = catalog.invoke(action, &json!({}), "t-alpha123", Some(&cg_dir), None, Some(&mut log));
        assert!(ok, "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["thread"], "t-alpha123");
        assert_eq!(parsed["mcp_auth"], "UNSET");
        assert_eq!(fs::read_to_string(&procs_path).unwrap(), "0\n");

        let missing_cg = dir.join("no-such-cgroup");
        let (ok, out) = catalog.invoke(action, &json!({}), "t-beta456", Some(&missing_cg), None, Some(&mut log));
        assert!(ok, "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["thread"], "t-beta456");
        let logged = fs::read_to_string(&log_path).unwrap();
        assert!(
            logged.contains("could not place crowbar for thread t-beta456 in control group"),
            "{logged}"
        );

        if Path::new("/dev/full").exists() {
            let full_cg = dir.join("threads/t-gamma789");
            fs::create_dir_all(&full_cg).unwrap();
            std::os::unix::fs::symlink("/dev/full", full_cg.join("cgroup.procs")).unwrap();

            let (ok, out) = catalog.invoke(action, &json!({}), "t-gamma789", Some(&full_cg), None, Some(&mut log));
            assert!(ok, "{out}");
            let parsed: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(parsed["thread"], "t-gamma789");
            let logged = fs::read_to_string(&log_path).unwrap();
            assert!(
                logged.contains("could not place crowbar for thread t-gamma789 in control group"),
                "{logged}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_threads_crowbar_runs_with_its_own_wayland_socket_and_others_with_none() {
        let dir = temp_dir("wayland-display");
        let bin = dir.join("crowbar");
        let describe_env = dir.join("describe-wayland.txt");
        let body = format!(
            r#"#!/bin/sh
if [ "$1" = describe ]; then
  printf '%s' "${{WAYLAND_DISPLAY:-UNSET}}" > "{desc_env}"
  echo '{{"schema_version":1,"actions":[{{"thing":"windows","act":"list","mutates":false,"needs_root":false,"input_schema":{{"type":"object"}}}}]}}'
  exit 0
fi
printf '{{"thread":"%s","wayland":"%s"}}\n' "${{CROWBAR_THREAD_ID:-UNSET}}" "${{WAYLAND_DISPLAY:-UNSET}}"
"#,
            desc_env = describe_env.display()
        );
        fs::write(&bin, body).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();

        let catalog = ActionCatalog::new(Some(bin));
        assert_eq!(fs::read_to_string(&describe_env).unwrap(), "UNSET");
        let action = catalog.get("windows_list").unwrap();

        let socket = dir.join("wayland-t-alpha");
        let (ok, out) = catalog.invoke(action, &json!({}), "t-alpha", None, Some(&socket), None);
        assert!(ok, "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["thread"], "t-alpha");
        assert_eq!(parsed["wayland"], socket.to_str().unwrap());

        let (ok, out) = catalog.invoke(action, &json!({}), "t-beta", None, None, None);
        assert!(ok, "{out}");
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["thread"], "t-beta");
        assert_eq!(parsed["wayland"], "UNSET");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_crowbar_child_never_inherits_levers_own_wayland_display() {
        let env_of = |cmd: &Command, key: &str| {
            cmd.get_envs()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let socket = Path::new("/run/fulcrum/threads/t-1");

        let mut thread = Command::new("crowbar");
        set_child_env(&mut thread, Some("t-1"), Some(socket));
        assert_eq!(env_of(&thread, ENV_THREAD_ID), Some(Some("t-1".to_string())));
        assert_eq!(
            env_of(&thread, ENV_WAYLAND_DISPLAY),
            Some(Some("/run/fulcrum/threads/t-1".to_string()))
        );

        let mut no_socket = Command::new("crowbar");
        set_child_env(&mut no_socket, Some("t-1"), None);
        assert_eq!(env_of(&no_socket, ENV_WAYLAND_DISPLAY), Some(None));

        let mut describe = Command::new("crowbar");
        set_child_env(&mut describe, None, Some(socket));
        assert_eq!(env_of(&describe, ENV_THREAD_ID), Some(None));
        assert_eq!(env_of(&describe, ENV_WAYLAND_DISPLAY), Some(None));
        assert_eq!(env_of(&describe, mcp::ENV_MCP_AUTH), Some(None));
    }

    #[test]
    fn run_bounded_times_out_when_stdin_pipe_fills_and_child_stalls() {
        let large_stdin = vec![b'x'; 200 * 1024];
        let started = Instant::now();
        let err = run_bounded(
            Path::new("/bin/sh"),
            &["-c", "exec sleep 60"],
            Some(&large_stdin),
            ActionRunContext::default(),
            None,
            Duration::from_millis(150),
            MAX_OUTPUT_BYTES,
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn only_catalog_stdout_gets_the_larger_output_limit() {
        for (stdout_limit, redirect, limit_kib) in [
            (MAX_OUTPUT_BYTES, "", 256),
            (MAX_CATALOG_BYTES, "", 4096),
            (MAX_CATALOG_BYTES, "1>&2", 256),
        ] {
            let command = format!("dd if=/dev/zero bs=1024 count={} {redirect} 2>/dev/null", limit_kib + 1);
            let err = run_bounded(
                Path::new("/bin/sh"),
                &["-c", &command],
                None,
                ActionRunContext::default(),
                None,
                Duration::from_secs(3),
                stdout_limit,
            )
            .unwrap_err();
            assert!(err.contains(&format!("{limit_kib} KiB output limit")), "{err}");
        }
    }
}

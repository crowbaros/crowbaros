// SPDX-License-Identifier: MIT
//! Dynamic OS action tool discovery and invocation from `crowbar describe` (ADR 0049).
//!
//! Lever writes no OS action tools by hand. At startup, and whenever the
//! `crowbar` binary changes on disk, [`ActionCatalog`] runs `crowbar describe`,
//! validates the returned JSON catalog, converts each action into an MCP tool
//! definition for the `crowbar` server, and supplies read-only vs. mutating
//! metadata for OpenCode's `ask-first` permission rules.

use crate::log::{Event, Log};
use crate::mcp;
use crate::sys::{SpawnHarnessError, WorkerChild};
use crate::watcher::{StoreWatcher, WatchSpec};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::fd::RawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Environment variable overriding the `crowbar` command path (useful for tests).
pub const ENV_CROWBAR_BIN: &str = "CROWBAR_BIN";

/// Environment variable carrying the calling Lever thread ID to `crowbar`
/// (and to each thread's harness process) so the root helper (ADR 0054) can
/// attribute acts to that thread alongside its control group.
pub const ENV_THREAD_ID: &str = "CROWBAR_THREAD_ID";

/// Environment variable naming a Wayland socket. Lever sets it to the
/// thread's own Fulcrum socket for each thread's `crowbar` call, so an action
/// that reaches Fulcrum, such as one on windows, does so as that thread.
pub const ENV_WAYLAND_DISPLAY: &str = "WAYLAND_DISPLAY";

/// Default installed location of `crowbar` on Base.
pub const DEFAULT_CROWBAR_BIN: &str = "/usr/local/bin/crowbar";

const EXPECTED_SCHEMA_VERSION: u32 = 1;
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(4);
/// Maximum time Lever waits for one non-root OS action invocation, matching
/// `IN_TURN_ROOT_WAIT` inside the MCP bridge's 210 s limit so long-running
/// actions (such as downloading a vendor app or waiting on a recipe's Fulcrum
/// ask) do not time out prematurely.
const INVOKE_TIMEOUT: Duration = Duration::from_secs(170);
const MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// Permission metadata for one OS action discovered from `crowbar describe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionPermission {
    pub tool_name: String,
    pub mutates: bool,
    pub needs_root: bool,
}

/// One OS action discovered from `crowbar describe`.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionTool {
    pub tool_name: String,
    pub thing: String,
    pub act: String,
    pub summary: String,
    pub description: String,
    pub mutates: bool,
    pub needs_root: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl ActionTool {
    /// Renders this OS action as an MCP `tools/list` entry.
    pub fn to_mcp_tool_json(&self) -> Value {
        let description = if self.description.is_empty() {
            self.summary.as_str()
        } else {
            self.description.as_str()
        };
        json!({
            "name": self.tool_name,
            "description": description,
            "inputSchema": self.input_schema,
            "annotations": {
                "readOnlyHint": !self.mutates,
                "destructiveHint": self.mutates,
                "idempotentHint": !self.mutates,
                "openWorldHint": false
            }
        })
    }
}

#[derive(Debug, Deserialize)]
struct RawCatalog {
    schema_version: u32,
    actions: Vec<RawAction>,
}

#[derive(Debug, Deserialize)]
struct RawAction {
    thing: String,
    act: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    description: String,
    mutates: bool,
    needs_root: bool,
    input_schema: Value,
    #[serde(default)]
    output_schema: Value,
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
pub fn parse_description(bytes: &[u8]) -> Result<Vec<ActionTool>, String> {
    let raw: RawCatalog = serde_json::from_slice(bytes).map_err(|e| format!("Invalid crowbar describe JSON: {e}"))?;
    if raw.schema_version != EXPECTED_SCHEMA_VERSION {
        return Err(format!(
            "Unsupported crowbar describe schema version {} (expected {}).",
            raw.schema_version, EXPECTED_SCHEMA_VERSION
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
        let tool_name = format!("{}_{}", action.thing.replace('-', "_"), action.act.replace('-', "_"));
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
        tools.push(ActionTool {
            tool_name,
            thing: action.thing,
            act: action.act,
            summary: action.summary,
            description: action.description,
            mutates: action.mutates,
            needs_root: action.needs_root,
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
    len: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
}

fn binary_fingerprint(path: &Path) -> Option<BinaryFingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    Some(BinaryFingerprint {
        dev: meta.dev(),
        ino: meta.ino(),
        len: meta.len(),
        mtime_sec: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
    })
}

/// Resolves the `crowbar` executable path from `CROWBAR_BIN`, `/usr/local/bin/crowbar`,
/// or `PATH`. Returns `None` when `CROWBAR_BIN` is explicitly set to an empty string
/// (allowing tests to disable OS action discovery).
pub fn resolve_crowbar_bin() -> Option<PathBuf> {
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
    // Watch the default installed location so an upgrade that installs `crowbar`
    // later is picked up automatically.
    Some(default)
}

/// Runs `program` with `args` and optional stdin via [`WorkerChild`] (so
/// Lever's orphan reaper and harness process-tree tracking never interfere with
/// it), setting [`ENV_THREAD_ID`] and placing the child in `cgroup_dir` when
/// invoked for a thread, setting [`ENV_WAYLAND_DISPLAY`] to `wayland_display`
/// (and removing Lever's own otherwise), and collecting bounded stdout and
/// stderr within `timeout`.
#[allow(clippy::too_many_arguments)]
fn run_bounded(
    program: &Path,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    thread_id: Option<&str>,
    cgroup_dir: Option<&Path>,
    wayland_display: Option<&Path>,
    log: Option<&mut Log>,
    timeout: Duration,
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    run_bounded_cancellable(
        program,
        args,
        stdin_bytes,
        thread_id,
        cgroup_dir,
        wayland_display,
        log,
        timeout,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_bounded_cancellable(
    program: &Path,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
    thread_id: Option<&str>,
    cgroup_dir: Option<&Path>,
    wayland_display: Option<&Path>,
    mut log: Option<&mut Log>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    let build_cmd = || {
        let mut cmd = Command::new(program);
        cmd.args(args);
        set_child_env(&mut cmd, thread_id, wayland_display);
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
        let mut active_cgroup = cgroup_dir;
        loop {
            match WorkerChild::spawn_in_cgroup(build_cmd(), active_cgroup) {
                Ok(child) => break child,
                Err(SpawnHarnessError::Cgroup(err)) => {
                    if let (Some(log), Some(dir)) = (log.as_deref_mut(), active_cgroup) {
                        let who = thread_id.unwrap_or("unknown");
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
                Err(SpawnHarnessError::Spawn(e)) => return Err(format!("Could not start crowbar: {e}")),
            }
        }
    };

    let stdout_pipe = worker.child().stdout.take();
    let stderr_pipe = worker.child().stderr.take();
    let out_thread = std::thread::spawn(move || read_bounded_pipe(stdout_pipe, MAX_OUTPUT_BYTES));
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
                if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                    cleanup(worker, stdin_thread, out_thread, err_thread);
                    return Err("The crowbar command was cancelled.".to_string());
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
        return Err("The crowbar command exceeded the 256 KiB output limit.".to_string());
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
    // A thread's call speaks to Fulcrum only on that thread's socket, and
    // never on whatever socket Lever itself was started with.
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
pub struct ActionCatalog {
    binary: Option<PathBuf>,
    tools: Vec<ActionTool>,
    watcher: Option<StoreWatcher>,
    last_fingerprint: Option<BinaryFingerprint>,
}

impl ActionCatalog {
    /// Creates an [`ActionCatalog`] for `binary` (or [`resolve_crowbar_bin`] when
    /// `None`), immediately running `crowbar describe` if the binary is present
    /// and arming an `inotify` watch on its directory.
    pub fn new(binary: Option<PathBuf>) -> Self {
        let binary = binary.or_else(resolve_crowbar_bin);
        let watcher = binary.as_ref().and_then(|path| {
            let parent = path.parent()?.to_path_buf();
            let name = path.file_name()?.to_str()?.to_string();
            StoreWatcher::new(vec![WatchSpec::files(parent, vec![name])])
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

    /// Creates an empty catalog with no binary or watcher (for tests).
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            binary: None,
            tools: Vec::new(),
            watcher: None,
            last_fingerprint: None,
        }
    }

    pub fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }

    pub fn watcher_fd(&self) -> Option<RawFd> {
        self.watcher.as_ref().map(StoreWatcher::fd)
    }

    pub fn tools(&self) -> &[ActionTool] {
        &self.tools
    }

    pub fn get(&self, tool_name: &str) -> Option<&ActionTool> {
        self.tools.iter().find(|t| t.tool_name == tool_name)
    }

    /// MCP `tools/list` JSON definitions for every discovered OS action.
    pub fn mcp_tool_definitions(&self) -> Vec<Value> {
        self.tools.iter().map(ActionTool::to_mcp_tool_json).collect()
    }

    /// Permission metadata (`mutates`, `needs_root`) for every discovered OS
    /// action, used by harness config builders such as OpenCode's `ask-first`
    /// rules.
    pub fn permission_specs(&self) -> Vec<ActionPermission> {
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
    pub fn on_watcher_readable(&mut self) -> Result<bool, String> {
        let woke = self.watcher.as_mut().is_some_and(StoreWatcher::drain_changed);
        if !woke {
            return Ok(false);
        }
        self.refresh()
    }

    /// Re-checks the binary fingerprint and runs `crowbar describe` if the binary
    /// appeared, changed, or disappeared. Returns `Ok(true)` if `self.tools` changed.
    pub fn refresh(&mut self) -> Result<bool, String> {
        let Some(bin) = self.binary.as_ref() else {
            return Ok(false);
        };
        let fp = binary_fingerprint(bin);
        if fp == self.last_fingerprint {
            return Ok(false);
        }
        if fp.is_none() {
            self.last_fingerprint = None;
            let changed = !self.tools.is_empty();
            self.tools.clear();
            return Ok(changed);
        }

        let (code, stdout, stderr) = run_bounded(bin, &["describe"], None, None, None, None, None, DESCRIBE_TIMEOUT)?;
        if code != 0 {
            let err_text = String::from_utf8_lossy(&stderr).trim().to_string();
            return Err(format!("crowbar describe exited with status {code}: {err_text}"));
        }
        let next = parse_description(&stdout)?;
        self.last_fingerprint = fp;
        let changed = next != self.tools;
        self.tools = next;
        Ok(changed)
    }

    /// Invokes one discovered OS action via `crowbar <thing> <act> --json --input -`
    /// on behalf of `thread_id`, setting [`ENV_THREAD_ID`] and placing the child
    /// into `cgroup_dir` when available so the root helper (ADR 0054) attributes
    /// the act to that thread, and setting [`ENV_WAYLAND_DISPLAY`] to the
    /// thread's own Fulcrum socket when there is one, so an action that reaches
    /// Fulcrum does so as that thread. With no socket, the child has no
    /// `WAYLAND_DISPLAY`, and an action that needs one reports it unavailable.
    #[cfg(test)]
    pub fn invoke(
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
            thread_id,
            cgroup_dir,
            wayland_display,
            log,
            None,
        )
    }
}

/// Invokes one discovered OS action using an explicit `crowbar` binary path,
/// suitable for running off Lever's main event loop with cancellation support.
#[allow(clippy::too_many_arguments)]
pub fn invoke_binary(
    bin: &Path,
    action: &ActionTool,
    arguments: &Value,
    thread_id: &str,
    cgroup_dir: Option<&Path>,
    wayland_display: Option<&Path>,
    log: Option<&mut Log>,
    cancel: Option<&AtomicBool>,
) -> (bool, String) {
    if thread_id.is_empty() {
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
    match run_bounded_cancellable(
        bin,
        &[&action.thing, &action.act, "--json", "--input", "-"],
        Some(&bytes),
        Some(thread_id),
        cgroup_dir,
        wayland_display,
        log,
        INVOKE_TIMEOUT,
        cancel,
    ) {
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

        // Removing the binary clears tools cleanly.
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

        // Without modifying the binary (same fingerprint), once the transient error clears,
        // refresh must retry and discover the action.
        fs::write(&flag, b"ok").unwrap();
        assert!(catalog.refresh().unwrap());
        assert_eq!(catalog.tools().len(), 1);
        assert_eq!(catalog.tools()[0].tool_name, "appearance_get");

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
        // Annotations reflect `mutates` independently of `needs_root`.
        assert_eq!(tools[2].to_mcp_tool_json()["annotations"]["readOnlyHint"], true);
        assert_eq!(tools[2].to_mcp_tool_json()["annotations"]["destructiveHint"], false);
        assert_eq!(tools[3].to_mcp_tool_json()["annotations"]["readOnlyHint"], false);
        assert_eq!(tools[3].to_mcp_tool_json()["annotations"]["destructiveHint"], true);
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

        // Simulated cgroup directory with writable `cgroup.procs` receives `"0\n"`.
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

        // When `cgroup.procs` is missing/unwritable, invoke logs the error and
        // falls back cleanly while still passing `CROWBAR_THREAD_ID`.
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

        // When `open_procs_for_exec` succeeds but `pre_exec`'s `write(2)` fails
        // (simulated with a symlink to `/dev/full`, which fails with `ENOSPC`),
        // the `err_pipe` propagates `SpawnHarnessError::Cgroup` and `invoke`
        // logs the OS error and falls back cleanly while still passing
        // `CROWBAR_THREAD_ID`.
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

        // No socket for the thread: the child has none, whatever Lever has.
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

        // `Some(None)` is an explicit removal of what Lever's own environment holds.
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
            &["-c", "sleep 5"],
            Some(&large_stdin),
            None,
            None,
            None,
            None,
            Duration::from_millis(150),
        )
        .unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn run_bounded_errors_when_output_exceeds_limit() {
        let err = run_bounded(
            Path::new("/bin/sh"),
            &["-c", "dd if=/dev/zero bs=1024 count=300 2>/dev/null | tr '\\0' 'a'"],
            None,
            None,
            None,
            None,
            None,
            Duration::from_secs(3),
        )
        .unwrap_err();
        assert!(err.contains("256 KiB output limit"), "{err}");
    }
}

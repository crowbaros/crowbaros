//! The root helper, `crowbar-root-helper` (ADR 0054).
//!
//! Runs as root under runit, listens on `/run/crowbar-root-helper/socket` in a
//! directory owned by `root:<person_group>` (`0750`), and checks every peer's
//! user ID with `SO_PEERCRED` against the person's account (`PERSON_UID`, 1003)
//! alone. `crowbar-shell` and every other account (including root) are refused
//! before any byte is read.
//!
//! For each accepted caller, the helper reads the peer's Linux control group
//! using `crowbar_ipc::cgroup` (preferring `SO_PEERPIDFD` verification) to
//! attribute the request to a Lever thread or the person's own program.
//!
//! Read-only root queries (`snapshots list` and `status`) run with no ask.
//! For the person's own system-changing acts (`software install`, `software
//! remove`, `software update`, `power restart`, `power off`, `power sleep`,
//! `snapshots create`, `snapshots restore`, and batches of them), the helper
//! builds the exact canonical act, sends it to Fulcrum's root-only ask socket,
//! carries it out only on Fulcrum's matching `yes` (exact ID and exact act
//! bytes), and streams any output directly back to the caller. Thread writes,
//! explicit commands, and other root actions remain refused until subsequent
//! slices.

use crate::snapshots::{self, Change};
use crate::sys;
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_DIR, DEFAULT_LEVER_CGROUP_PATH, THREADS_DIR_NAME, caller_for_peer_under,
    cgroup_path_from_dir, is_valid_thread_cgroup_name,
};
use crowbar_ipc::frames::{self, FrameError, FramedStream};
use crowbar_ipc::peer::{PeerCred, peer_cred};
use crowbar_ipc::root_helper::{
    CallerIdentity, DEFAULT_SOCKET_PATH, FulcrumAskDecision, FulcrumAskReply, FulcrumAskRequest, MAX_REPLY_FRAME,
    MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    is_valid_snapshot_label, is_valid_xbps_package_name, resolve_fulcrum_ask_socket_path,
};
use serde_json::{Value, json};
use std::io::{self, Read};
#[cfg(test)]
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const FULCRUM_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const MAX_PACKAGES_PER_ACT: usize = 64;
const MAX_BATCH_ACTS: usize = 32;
/// Matches Fulcrum's `MAX_ACT_BYTES` (128 KiB) so oversized batches return a
/// clear `invalid-input` before dialing Fulcrum.
const MAX_FULCRUM_ACT_BYTES: usize = 128 * 1024;
const MAX_STDERR_TAIL_BYTES: usize = 4096;

static NEXT_ASK_ID: AtomicU64 = AtomicU64::new(1);
/// Held for the whole of one confirmed act or batch, so two callers' package
/// transactions never meet on XBPS's package database lock, the machine never
/// restarts, powers off, or sleeps partway through one, and no other act runs
/// between two acts of a batch the person said yes to as one.
static ACT_LOCK: Mutex<()> = Mutex::new(());

/// Parsed CLI configuration for `crowbar-root-helper`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub socket: PathBuf,
    pub person_uid: u32,
    pub cgroup_dir: PathBuf,
    pub lever_subtree: String,
    pub fulcrum_socket: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            socket: PathBuf::from(DEFAULT_SOCKET_PATH),
            person_uid: crate::PERSON_UID,
            cgroup_dir: PathBuf::from(DEFAULT_LEVER_CGROUP_DIR),
            lever_subtree: DEFAULT_LEVER_CGROUP_PATH.to_string(),
            fulcrum_socket: resolve_fulcrum_ask_socket_path(),
        }
    }
}

/// Parses optional `--socket`, `--person-uid`, `--cgroup-dir`, and
/// `--fulcrum-socket` flags.
pub fn parse_args(args: &[String]) -> Result<Config, String> {
    let mut cfg = Config::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next = |i: &mut usize| -> Result<&str, String> {
            *i += 1;
            args.get(*i)
                .map(String::as_str)
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag {
            "--socket" => {
                let val = next(&mut i)?;
                if val.is_empty() {
                    return Err("--socket path must not be empty".into());
                }
                cfg.socket = PathBuf::from(val);
            }
            "--person-uid" => {
                let val = next(&mut i)?;
                cfg.person_uid = val
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --person-uid '{val}'"))?;
            }
            "--cgroup-dir" => {
                let val = next(&mut i)?;
                let dir = PathBuf::from(val);
                let Some(subtree) = cgroup_path_from_dir(&dir) else {
                    return Err(format!(
                        "--cgroup-dir '{val}' must be a canonical directory under /sys/fs/cgroup"
                    ));
                };
                cfg.cgroup_dir = dir;
                cfg.lever_subtree = subtree;
            }
            "--fulcrum-socket" => {
                let val = next(&mut i)?;
                if val.is_empty() {
                    return Err("--fulcrum-socket path must not be empty".into());
                }
                cfg.fulcrum_socket = PathBuf::from(val);
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}'; usage: crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH] [--fulcrum-socket PATH]"
                ));
            }
        }
        i += 1;
    }
    Ok(cfg)
}

/// One validated, canonical mutating act the root helper knows how to carry out.
#[allow(clippy::enum_variant_names)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedAct {
    SoftwareInstall { packages: Vec<String>, sync: bool },
    SoftwareRemove { packages: Vec<String> },
    SoftwareUpdate,
    PowerRestart,
    PowerOff,
    PowerSleep,
    SnapshotsCreate { label: String },
    SnapshotsRestore { label: String },
}

impl ResolvedAct {
    /// Exact executable path and argv spawned as root on yes, or `None` for a
    /// snapshot change, which the root helper makes itself.
    pub fn command_spec(&self) -> Option<(&'static str, Vec<String>)> {
        Some(match self {
            Self::SoftwareInstall { packages, sync } => {
                let mut args = Vec::with_capacity(packages.len() + 2);
                args.push(if *sync { "-Sy".into() } else { "-y".into() });
                args.push("--".into());
                args.extend(packages.iter().cloned());
                ("/usr/bin/xbps-install", args)
            }
            Self::SoftwareRemove { packages } => {
                let mut args = Vec::with_capacity(packages.len() + 2);
                args.push("-Ry".into());
                args.push("--".into());
                args.extend(packages.iter().cloned());
                ("/usr/bin/xbps-remove", args)
            }
            Self::SoftwareUpdate => ("/usr/bin/xbps-install", vec!["-Suy".into()]),
            Self::PowerRestart => ("/usr/bin/reboot", Vec::new()),
            Self::PowerOff => ("/usr/bin/poweroff", Vec::new()),
            Self::PowerSleep => ("/usr/bin/zzz", Vec::new()),
            Self::SnapshotsCreate { .. } | Self::SnapshotsRestore { .. } => return None,
        })
    }

    pub fn audit_label(&self) -> &'static str {
        match self {
            Self::SoftwareInstall { .. } => "act:software.install",
            Self::SoftwareRemove { .. } => "act:software.remove",
            Self::SoftwareUpdate => "act:software.update",
            Self::PowerRestart => "act:power.restart",
            Self::PowerOff => "act:power.off",
            Self::PowerSleep => "act:power.sleep",
            Self::SnapshotsCreate { .. } => "act:snapshots.create",
            Self::SnapshotsRestore { .. } => "act:snapshots.restore",
        }
    }

    /// Canonical, human-readable lines describing this exact act and its command.
    fn canonical_lines(&self) -> Vec<String> {
        let command = self
            .command_spec()
            .map(|(program, args)| {
                std::iter::once(program.to_string())
                    .chain(args)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        match self {
            Self::SoftwareInstall { packages, .. } => vec![
                "action: software install".into(),
                format!("packages: {}", packages.join(" ")),
                format!("command: {command}"),
            ],
            Self::SoftwareRemove { packages } => vec![
                "action: software remove".into(),
                format!("packages: {}", packages.join(" ")),
                format!("command: {command}"),
            ],
            Self::SoftwareUpdate => vec!["action: software update".into(), format!("command: {command}")],
            Self::PowerRestart => vec![
                "action: power restart".into(),
                "effect: the machine restarts now, and apps close without saving".into(),
                format!("command: {command}"),
            ],
            Self::PowerOff => vec![
                "action: power off".into(),
                "effect: the machine powers off now, and apps close without saving".into(),
                format!("command: {command}"),
            ],
            Self::PowerSleep => vec![
                "action: power sleep".into(),
                "effect: the desktop locks and the machine sleeps".into(),
                format!("command: {command}"),
            ],
            Self::SnapshotsCreate { label } => vec![
                "action: snapshots create".into(),
                format!("label: {label}"),
                "effect: a read-only snapshot of the system files; home is not in it".into(),
            ],
            Self::SnapshotsRestore { label } => vec![
                "action: snapshots restore".into(),
                format!("label: {label}"),
                "effect: the system files return to this snapshot at the next boot; home stays as it is".into(),
            ],
        }
    }

    /// Validates a [`RootAct`] into a [`ResolvedAct`], or returns an error before
    /// any ask is raised.
    pub fn resolve(act: &RootAct, needs_index: &dyn Fn() -> bool) -> Result<Self, (RootErrorCode, String)> {
        match act {
            RootAct::Action { thing, act, args } if thing == "software" && act == "install" => {
                let obj = args.as_object().ok_or_else(|| {
                    (
                        RootErrorCode::InvalidInput,
                        "Action 'software install' requires a JSON object of arguments.".into(),
                    )
                })?;
                for key in obj.keys() {
                    if !matches!(key.as_str(), "packages" | "sync") {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Action 'software install' does not accept argument '{key}'."),
                        ));
                    }
                }
                let packages = parse_package_list(obj.get("packages"), "software install")?;
                let sync = match obj.get("sync") {
                    None => needs_index(),
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err((
                            RootErrorCode::InvalidInput,
                            "Argument 'sync' for 'software install' must be a boolean.".into(),
                        ));
                    }
                };
                Ok(Self::SoftwareInstall { packages, sync })
            }
            RootAct::Action { thing, act, args } if thing == "software" && act == "remove" => {
                let obj = args.as_object().ok_or_else(|| {
                    (
                        RootErrorCode::InvalidInput,
                        "Action 'software remove' requires a JSON object of arguments.".into(),
                    )
                })?;
                for key in obj.keys() {
                    if key != "packages" {
                        return Err((
                            RootErrorCode::InvalidInput,
                            format!("Action 'software remove' does not accept argument '{key}'."),
                        ));
                    }
                }
                let packages = parse_package_list(obj.get("packages"), "software remove")?;
                Ok(Self::SoftwareRemove { packages })
            }
            RootAct::Action { thing, act, args } if thing == "software" && act == "update" => {
                if !no_arguments(args) {
                    return Err((
                        RootErrorCode::InvalidInput,
                        "Action 'software update' takes no arguments.".into(),
                    ));
                }
                Ok(Self::SoftwareUpdate)
            }
            RootAct::Action { thing, act, args } if thing == "power" && matches!(act.as_str(), "restart" | "off" | "sleep") => {
                if !no_arguments(args) {
                    return Err((
                        RootErrorCode::InvalidInput,
                        format!("Action 'power {act}' takes no arguments."),
                    ));
                }
                Ok(match act.as_str() {
                    "restart" => Self::PowerRestart,
                    "off" => Self::PowerOff,
                    _ => Self::PowerSleep,
                })
            }
            RootAct::Action { thing, act, args } if thing == "snapshots" && matches!(act.as_str(), "create" | "restore") => {
                let label = parse_snapshot_label(args, act)?;
                Ok(if act == "create" {
                    Self::SnapshotsCreate { label }
                } else {
                    Self::SnapshotsRestore { label }
                })
            }
            RootAct::Action { thing, act, .. } => Err((
                RootErrorCode::PermissionDenied,
                format!(
                    "The root helper does not carry out system-changing or unsupported action '{thing} {act}' yet; only read-only root queries and the software, power, and snapshot actions are allowed."
                ),
            )),
            RootAct::Command { .. } => Err((
                RootErrorCode::PermissionDenied,
                "The root helper does not carry out explicit root commands yet; only read-only root queries and the software, power, and snapshot actions are allowed.".into(),
            )),
        }
    }
}

fn no_arguments(args: &Value) -> bool {
    match args {
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

fn parse_snapshot_label(args: &Value, act: &str) -> Result<String, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let obj = args
        .as_object()
        .ok_or_else(|| invalid(format!("Action 'snapshots {act}' requires a JSON object of arguments.")))?;
    if let Some(key) = obj.keys().find(|key| *key != "label") {
        return Err(invalid(format!(
            "Action 'snapshots {act}' does not accept argument '{key}'."
        )));
    }
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'snapshots {act}' requires a 'label' string.")))?;
    if !is_valid_snapshot_label(label) {
        return Err(invalid(format!(
            "Invalid snapshot label '{}': use 1 to 48 letters, digits, hyphens, or underscores, starting with a letter or digit.",
            label.escape_default()
        )));
    }
    Ok(label.to_string())
}

fn parse_package_list(value: Option<&Value>, action_name: &str) -> Result<Vec<String>, (RootErrorCode, String)> {
    let Some(arr) = value.and_then(Value::as_array) else {
        return Err((
            RootErrorCode::InvalidInput,
            format!("Action '{action_name}' requires a non-empty 'packages' array."),
        ));
    };
    if arr.is_empty() || arr.len() > MAX_PACKAGES_PER_ACT {
        return Err((
            RootErrorCode::InvalidInput,
            format!("Action '{action_name}' takes between 1 and {MAX_PACKAGES_PER_ACT} packages."),
        ));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(name) = item.as_str() else {
            return Err((
                RootErrorCode::InvalidInput,
                format!("Each package for '{action_name}' must be a string."),
            ));
        };
        if !is_valid_xbps_package_name(name) {
            return Err((
                RootErrorCode::InvalidInput,
                format!("Invalid XBPS package name '{name}'."),
            ));
        }
        out.push(name.to_string());
    }
    Ok(out)
}

/// One validated act or ordered list of acts placed behind a single Fulcrum ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedPlan {
    Single(ResolvedAct),
    Batch(Vec<ResolvedAct>),
}

impl ResolvedPlan {
    pub fn canonical_act_text(&self) -> String {
        match self {
            Self::Single(act) => act.canonical_lines().join("\n"),
            Self::Batch(acts) => {
                let mut out = format!("batch ({} acts):", acts.len());
                for (i, act) in acts.iter().enumerate() {
                    let lines = act.canonical_lines();
                    for (j, line) in lines.iter().enumerate() {
                        out.push('\n');
                        if j == 0 {
                            out.push_str(&format!("{}. {line}", i + 1));
                        } else {
                            out.push_str(&format!("   {line}"));
                        }
                    }
                }
                out
            }
        }
    }

    pub fn audit_op(&self) -> String {
        match self {
            Self::Single(act) => act.audit_label().to_string(),
            Self::Batch(acts) => format!("batch:{}", acts.len()),
        }
    }
}

/// Result of consulting Fulcrum's root-only ask socket for exact canonical bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskOutcome {
    /// Fulcrum replied `yes` echoing the exact ask ID and exact canonical act bytes.
    Approved,
    /// The person refused (`no`, Escape, or No button).
    Refused,
    /// The caller disconnected before the person decided; ask was cancelled.
    CallerDisconnected,
    /// Fulcrum replied `yes` with a mismatched ID or mismatched act bytes.
    MismatchedAct,
    /// Fulcrum was unreachable, closed the socket, or sent a malformed reply.
    FulcrumUnavailable(String),
}

/// Asks Fulcrum over its root-only socket for a real `yes` to `canonical_act`,
/// cancelling the ask immediately if `caller_closed` becomes true while waiting.
pub fn ask_fulcrum_on_socket(
    fulcrum_socket: &Path,
    caller_closed: &dyn Fn() -> bool,
    canonical_act: &str,
) -> AskOutcome {
    let deadline = Instant::now() + FULCRUM_HANDSHAKE_TIMEOUT;
    let mut fulcrum = match FramedStream::connect_before(fulcrum_socket, MAX_REPLY_FRAME, deadline) {
        Ok(stream) => stream,
        Err(err) => return AskOutcome::FulcrumUnavailable(format!("Fulcrum ask socket unavailable: {err}")),
    };
    if let Err(err) = fulcrum.handshake_before(PROTOCOL_VERSION, deadline) {
        return AskOutcome::FulcrumUnavailable(format!("Fulcrum ask handshake failed: {err}"));
    }
    let ask_id = format!(
        "rh-{}-{}",
        std::process::id(),
        NEXT_ASK_ID.fetch_add(1, Ordering::Relaxed)
    );
    let req = FulcrumAskRequest::Ask {
        id: ask_id.clone(),
        caller: "person".to_string(),
        act: canonical_act.to_string(),
    };
    if let Err(err) = fulcrum.write_frame_before(&req, deadline) {
        return AskOutcome::FulcrumUnavailable(format!("Failed sending ask to Fulcrum: {err}"));
    }

    loop {
        if caller_closed() {
            let _ = fulcrum.write_frame_before(
                &FulcrumAskRequest::Cancel { id: ask_id },
                Instant::now() + Duration::from_secs(1),
            );
            return AskOutcome::CallerDisconnected;
        }
        let poll_deadline = Instant::now() + Duration::from_millis(50);
        let reply: FulcrumAskReply = match fulcrum.read_frame_before(poll_deadline) {
            Ok(reply) => reply,
            Err(FrameError::TimedOut) => continue,
            Err(err) => {
                return AskOutcome::FulcrumUnavailable(format!("Lost connection to Fulcrum while waiting: {err}"));
            }
        };
        return match reply {
            FulcrumAskReply::Ask { id, decision, act, .. } => match decision {
                FulcrumAskDecision::No => AskOutcome::Refused,
                FulcrumAskDecision::Yes => {
                    if id == ask_id && act == canonical_act {
                        AskOutcome::Approved
                    } else {
                        AskOutcome::MismatchedAct
                    }
                }
            },
            FulcrumAskReply::Error { message } => AskOutcome::FulcrumUnavailable(message),
            FulcrumAskReply::Ok => AskOutcome::FulcrumUnavailable("Unexpected ok frame from Fulcrum".into()),
        };
    }
}

/// One structured audit record written for every connection or request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditEvent {
    pub uid: u32,
    pub pid: u32,
    pub caller: Option<CallerIdentity>,
    pub op: String,
    pub outcome: String,
}

/// System operations the root helper delegates so tests can stand in cleanly.
pub trait Backend: Send + Sync {
    /// Classifies the peer process's control group under Lever's subtree.
    fn peer_cgroup(&self, socket: &UnixStream, pid: u32) -> io::Result<CgroupCaller>;
    /// Whether `<cgroup-dir>/threads` exists on disk (thread cgroups active).
    fn threads_dir_exists(&self) -> bool;
    /// Lists read-only system snapshots as JSON.
    fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)>;
    /// Whether XBPS needs a repository index sync before installing.
    fn needs_xbps_index(&self) -> bool;
    /// Consults Fulcrum's root-only ask socket for `canonical_act`.
    fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, canonical_act: &str) -> AskOutcome;
    /// Executes one approved [`ResolvedAct`] as root, streaming output chunks
    /// directly via `on_output`.
    fn run_resolved_act(
        &self,
        act: &ResolvedAct,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<Value, (RootErrorCode, String)>;
    /// Records an audit event.
    fn record(&self, event: AuditEvent);
}

struct SystemBackend {
    cgroup_dir: PathBuf,
    lever_subtree: String,
    fulcrum_socket: PathBuf,
}

impl Backend for SystemBackend {
    fn peer_cgroup(&self, socket: &UnixStream, pid: u32) -> io::Result<CgroupCaller> {
        caller_for_peer_under(socket, pid, &self.lever_subtree)
    }

    fn threads_dir_exists(&self) -> bool {
        self.cgroup_dir.join(THREADS_DIR_NAME).is_dir()
    }

    fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)> {
        snapshots::list_inventory()
    }

    fn needs_xbps_index(&self) -> bool {
        let Ok(out) = Command::new("/usr/bin/xbps-query")
            .arg("-L")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|line| line.split_whitespace().next() == Some("-1"))
    }

    fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, canonical_act: &str) -> AskOutcome {
        ask_fulcrum_on_socket(&self.fulcrum_socket, caller_closed, canonical_act)
    }

    fn run_resolved_act(
        &self,
        act: &ResolvedAct,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<Value, (RootErrorCode, String)> {
        match act {
            ResolvedAct::SnapshotsCreate { label } => {
                snapshots::change(Change::Create, label)?;
                Ok(json!({ "action": "create", "label": label }))
            }
            ResolvedAct::SnapshotsRestore { label } => {
                snapshots::change(Change::Restore, label)?;
                Ok(json!({ "action": "restore", "label": label }))
            }
            _ => run_act_command(act, on_output),
        }
    }

    fn record(&self, event: AuditEvent) {
        let caller = event
            .caller
            .as_ref()
            .map(CallerIdentity::audit_label)
            .unwrap_or_else(|| "none".to_string());
        println!(
            "ROOT_HELPER caller={} uid={} pid={} op={} outcome={}",
            caller, event.uid, event.pid, event.op, event.outcome
        );
    }
}

/// Incrementally decodes UTF-8 byte chunks without splitting multi-byte
/// characters across arbitrary pipe read boundaries.
#[derive(Default)]
struct Utf8ChunkDecoder {
    pending: Vec<u8>,
}

impl Utf8ChunkDecoder {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    out.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        out.push_str(std::str::from_utf8(&self.pending[..valid_up_to]).unwrap_or_default());
                    }
                    match err.error_len() {
                        Some(invalid_len) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..valid_up_to + invalid_len);
                        }
                        None => {
                            // Incomplete trailing sequence: keep for the next read.
                            self.pending.drain(..valid_up_to);
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let tail = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        tail
    }
}

/// Incrementally scans complete stderr lines for XBPS error markers while
/// retaining a bounded trailing window for error diagnostics.
#[derive(Default)]
struct StderrScanner {
    line_buf: String,
    failed: bool,
    tail: String,
}

impl StderrScanner {
    fn is_error_line(line: &str) -> bool {
        line.starts_with("ERROR:") || line.contains("failed to fetch")
    }

    fn push(&mut self, text: &str) {
        self.tail.push_str(text);
        if self.tail.len() > MAX_STDERR_TAIL_BYTES {
            let mut trim_to = self.tail.len() - MAX_STDERR_TAIL_BYTES;
            while trim_to < self.tail.len() && !self.tail.is_char_boundary(trim_to) {
                trim_to += 1;
            }
            self.tail.drain(..trim_to);
        }
        for ch in text.chars() {
            if ch == '\n' {
                if Self::is_error_line(self.line_buf.trim_end_matches('\r')) {
                    self.failed = true;
                }
                self.line_buf.clear();
            } else if self.line_buf.len() < 4096 {
                self.line_buf.push(ch);
            }
        }
    }

    fn finish(&mut self) -> (bool, &str) {
        if !self.line_buf.is_empty() && Self::is_error_line(self.line_buf.trim_end_matches('\r')) {
            self.failed = true;
        }
        self.line_buf.clear();
        (self.failed, self.tail.trim())
    }
}

/// Runs a software or power act's command as root, streaming its output.
fn run_act_command(
    act: &ResolvedAct,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<Value, (RootErrorCode, String)> {
    let Some((program, args)) = act.command_spec() else {
        return Err((RootErrorCode::Internal, "This act runs no command.".into()));
    };
    let mut child = Command::new(program)
        .args(&args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| (RootErrorCode::IoError, format!("Failed starting {program}: {e}")))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::sync_channel::<(OutputStream, String)>(32);

    let spawn_reader = |mut reader: Box<dyn Read + Send>,
                        stream: OutputStream,
                        tx: std::sync::mpsc::SyncSender<(OutputStream, String)>| {
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut decoder = Utf8ChunkDecoder::default();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        let tail = decoder.finish();
                        if !tail.is_empty() {
                            let _ = tx.send((stream, tail));
                        }
                        break;
                    }
                    Ok(n) => {
                        let text = decoder.push(&buf[..n]);
                        if !text.is_empty() && tx.send((stream, text)).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        })
    };

    let t_out = stdout.map(|s| spawn_reader(Box::new(s), OutputStream::Stdout, tx.clone()));
    let t_err = stderr.map(|s| spawn_reader(Box::new(s), OutputStream::Stderr, tx.clone()));
    drop(tx);

    let mut stderr_scan = StderrScanner::default();
    while let Ok((stream, text)) = rx.recv() {
        if stream == OutputStream::Stderr {
            stderr_scan.push(&text);
        }
        on_output(stream, &text);
    }
    if let Some(h) = t_out {
        let _ = h.join();
    }
    if let Some(h) = t_err {
        let _ = h.join();
    }

    let status = child
        .wait()
        .map_err(|e| (RootErrorCode::IoError, format!("Waiting for {program}: {e}")))?;
    let (stderr_failed, detail) = stderr_scan.finish();
    if !status.success() || stderr_failed {
        let message = if detail.is_empty() {
            format!("{program} exited with {status}")
        } else {
            format!("{program} ({status}): {detail}")
        };
        return Err((RootErrorCode::IoError, message));
    }

    let result = match act {
        ResolvedAct::SoftwareInstall { packages, .. } => {
            json!({ "action": "install", "packages": packages, "exit_code": 0 })
        }
        ResolvedAct::SoftwareRemove { packages } => {
            json!({ "action": "remove", "packages": packages, "exit_code": 0 })
        }
        ResolvedAct::SoftwareUpdate => json!({ "action": "update", "exit_code": 0 }),
        ResolvedAct::PowerRestart => json!({ "action": "restart", "exit_code": 0 }),
        ResolvedAct::PowerOff => json!({ "action": "off", "exit_code": 0 }),
        ResolvedAct::PowerSleep => json!({ "action": "sleep", "exit_code": 0 }),
        ResolvedAct::SnapshotsCreate { .. } | ResolvedAct::SnapshotsRestore { .. } => {
            return Err((RootErrorCode::Internal, "This act runs no command.".into()));
        }
    };
    Ok(result)
}

/// Sanitizes an untrusted identifier into a safe single-line log token.
fn sanitize_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars().take(64) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':') {
            out.push(ch);
        } else {
            out.push('?');
        }
    }
    if out.is_empty() { "empty".to_string() } else { out }
}

/// Attributes a request to a Lever thread or the person's own program per
/// ADR 0050, ADR 0054, and `libs/crowbar-actions/README.md` §4:
///
/// 1. **Control group first:** a peer in `<cgroup-dir>/threads/<thread_id>` is
///    always attributed to that `<thread_id>`, even if `tagged_thread_id` is
///    absent or differs.
/// 2. **Fallback tag:** a non-empty `tagged_thread_id` is honored only when the
///    peer is in Lever's own `<cgroup-dir>/lever` leaf or when
///    `<cgroup-dir>/threads` does not exist (thread cgroups unavailable).
/// 3. **Person's own program:** any caller outside Lever's control groups while
///    `<cgroup-dir>/threads` exists, or with no thread cgroup and no tag, is
///    attributed to the person.
pub fn attribute_caller(
    cgroup: &CgroupCaller,
    threads_dir_exists: bool,
    tagged_thread_id: Option<&str>,
) -> Result<CallerIdentity, String> {
    let parse_tag = || -> Result<Option<&str>, String> {
        match tagged_thread_id {
            None | Some("") => Ok(None),
            Some(tid) if is_valid_thread_cgroup_name(tid) => Ok(Some(tid)),
            Some(_) => Err("Invalid thread_id in root helper request.".into()),
        }
    };

    match cgroup {
        // Control group always wins over any tag (even an invalid or disagreeing one).
        CgroupCaller::Thread(tid) => Ok(CallerIdentity::Thread { thread_id: tid.clone() }),
        CgroupCaller::Lever => Ok(match parse_tag()? {
            Some(tid) => CallerIdentity::Thread {
                thread_id: tid.to_string(),
            },
            None => CallerIdentity::Person,
        }),
        CgroupCaller::Other => {
            if !threads_dir_exists && let Some(tid) = parse_tag()? {
                return Ok(CallerIdentity::Thread {
                    thread_id: tid.to_string(),
                });
            }
            Ok(CallerIdentity::Person)
        }
    }
}

/// Handles one parsed, authenticated, and attributed request, streaming any
/// intermediate [`RootReply::Output`] frames directly via `emit_output`.
///
/// Returns `(terminal_reply, audit_op, audit_outcome)`.
pub fn handle_request(
    request: RootRequest,
    caller: CallerIdentity,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit_output: &mut dyn FnMut(OutputStream, &str),
) -> (RootReply, String, String) {
    match request {
        RootRequest::Status { .. } => (
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller,
            },
            "status".to_string(),
            "ok".to_string(),
        ),
        RootRequest::Act { act, .. } => match act {
            RootAct::Action { thing, act, args } if thing == "snapshots" && act == "list" => {
                let valid_args = match &args {
                    Value::Null => true,
                    Value::Object(map) => map.is_empty(),
                    _ => false,
                };
                if !valid_args {
                    return (
                        RootReply::Error {
                            code: RootErrorCode::InvalidInput,
                            message: "Action 'snapshots list' takes no arguments.".into(),
                        },
                        "act:snapshots.list".to_string(),
                        "error:invalid-input".to_string(),
                    );
                }
                match backend.list_snapshots() {
                    Ok(result) => (
                        RootReply::Ok { result },
                        "act:snapshots.list".to_string(),
                        "ok".to_string(),
                    ),
                    Err((code, message)) => (
                        RootReply::Error { code, message },
                        "act:snapshots.list".to_string(),
                        format!("error:{}", code.as_str()),
                    ),
                }
            }
            other => {
                let label = match &other {
                    RootAct::Action { thing, act, .. } => {
                        format!("act:{}.{}", sanitize_token(thing), sanitize_token(act))
                    }
                    RootAct::Command { .. } => "act:command".to_string(),
                };
                if matches!(caller, CallerIdentity::Thread { .. }) {
                    return (
                        RootReply::Error {
                            code: RootErrorCode::PermissionDenied,
                            message: "Thread acts as root over the Agent's surface are not enabled yet; only read-only root queries are allowed for threads.".into(),
                        },
                        label,
                        "refused:thread_not_enabled".to_string(),
                    );
                }
                let resolved = match ResolvedAct::resolve(&other, &|| backend.needs_xbps_index()) {
                    Ok(resolved) => resolved,
                    Err((code, message)) => {
                        let outcome = if code == RootErrorCode::PermissionDenied {
                            "refused:mutating_or_unsupported".to_string()
                        } else {
                            format!("error:{}", code.as_str())
                        };
                        return (RootReply::Error { code, message }, label, outcome);
                    }
                };
                execute_plan_behind_ask(ResolvedPlan::Single(resolved), caller_closed, backend, emit_output)
            }
        },
        RootRequest::Batch { acts, .. } => {
            let label = format!("batch:{}", acts.len());
            if matches!(caller, CallerIdentity::Thread { .. }) {
                return (
                    RootReply::Error {
                        code: RootErrorCode::PermissionDenied,
                        message: "Thread acts as root over the Agent's surface are not enabled yet; only read-only root queries are allowed for threads.".into(),
                    },
                    label,
                    "refused:thread_not_enabled".to_string(),
                );
            }
            if acts.is_empty() || acts.len() > MAX_BATCH_ACTS {
                return (
                    RootReply::Error {
                        code: RootErrorCode::InvalidInput,
                        message: format!("A batch takes between 1 and {MAX_BATCH_ACTS} acts."),
                    },
                    label,
                    "error:invalid-input".to_string(),
                );
            }
            let mut resolved = Vec::with_capacity(acts.len());
            let cached_needs_index = std::cell::OnceCell::new();
            let needs_index = || *cached_needs_index.get_or_init(|| backend.needs_xbps_index());
            for act in &acts {
                match ResolvedAct::resolve(act, &needs_index) {
                    Ok(r) => resolved.push(r),
                    Err((code, message)) => {
                        let outcome = if code == RootErrorCode::PermissionDenied {
                            "refused:batch_unsupported_act".to_string()
                        } else {
                            format!("error:{}", code.as_str())
                        };
                        return (RootReply::Error { code, message }, label, outcome);
                    }
                }
            }
            execute_plan_behind_ask(ResolvedPlan::Batch(resolved), caller_closed, backend, emit_output)
        }
    }
}

fn execute_plan_behind_ask(
    plan: ResolvedPlan,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit_output: &mut dyn FnMut(OutputStream, &str),
) -> (RootReply, String, String) {
    let op = plan.audit_op();
    let canonical = plan.canonical_act_text();
    if canonical.len() > MAX_FULCRUM_ACT_BYTES {
        return (
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message: format!(
                    "Canonical act ({} bytes) exceeds the {MAX_FULCRUM_ACT_BYTES}-byte ask limit.",
                    canonical.len()
                ),
            },
            op,
            "error:act_too_long".to_string(),
        );
    }
    match backend.ask_fulcrum(caller_closed, &canonical) {
        AskOutcome::Approved => {}
        AskOutcome::Refused => {
            return (
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    message: "Refused at Fulcrum's ask.".into(),
                },
                op,
                "refused:person_no".to_string(),
            );
        }
        AskOutcome::CallerDisconnected => {
            return (
                RootReply::Error {
                    code: RootErrorCode::Unavailable,
                    message: "Caller disconnected before confirmation.".into(),
                },
                op,
                "cancelled:caller_disconnected".to_string(),
            );
        }
        AskOutcome::MismatchedAct => {
            return (
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    message: "Refused: Fulcrum's confirmation did not match the exact requested act.".into(),
                },
                op,
                "refused:act_mismatch".to_string(),
            );
        }
        AskOutcome::FulcrumUnavailable(detail) => {
            return (
                RootReply::Error {
                    code: RootErrorCode::Unavailable,
                    message: format!("Could not confirm act with Fulcrum: {detail}"),
                },
                op,
                "refused:fulcrum_unavailable".to_string(),
            );
        }
    }

    let _running = ACT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match plan {
        ResolvedPlan::Single(act) => match backend.run_resolved_act(&act, emit_output) {
            Ok(result) => (RootReply::Ok { result }, op, "ok".to_string()),
            Err((code, message)) => (
                RootReply::Error { code, message },
                op,
                format!("error:{}", code.as_str()),
            ),
        },
        ResolvedPlan::Batch(acts) => {
            let total = acts.len();
            let mut results = Vec::with_capacity(total);
            for (idx, act) in acts.iter().enumerate() {
                match backend.run_resolved_act(act, emit_output) {
                    Ok(value) => results.push(value),
                    Err((code, message)) => {
                        return (
                            RootReply::Error {
                                code,
                                message: format!("Batch failed at act {} of {total}: {message}", idx + 1),
                            },
                            op,
                            format!("error:batch_failed_at_{}", idx + 1),
                        );
                    }
                }
            }
            (
                RootReply::Ok {
                    result: json!({ "results": results }),
                },
                op,
                "ok".to_string(),
            )
        }
    }
}

/// Serves one already-accepted connection using caller-supplied `PeerCred`
/// (allowing unit tests to verify UID refusal for arbitrary UIDs such as
/// `crowbar-shell` or another account without needing root).
pub fn serve_connection(stream: UnixStream, cred: PeerCred, expected_uid: u32, backend: &dyn Backend) {
    if cred.uid != expected_uid {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "connect".to_string(),
            outcome: "refused:wrong_uid".to_string(),
        });
        // Close immediately without reading or writing any bytes.
        return;
    }

    let cgroup = match backend.peer_cgroup(&stream, cred.pid) {
        Ok(cgroup) => cgroup,
        Err(_) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:cgroup_unreadable".to_string(),
            });
            return;
        }
    };

    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let probe_stream = stream.try_clone().ok().map(|s| FramedStream::from_stream(s, 1));
    let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);

    // Expect exact version-1 handshake before echoing version 1.
    let hello = match framed.read_frame_bytes_before(deadline) {
        Ok(bytes) => bytes,
        Err(err) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "handshake".to_string(),
                outcome: format!("refused:{}", frame_err_label(&err)),
            });
            return;
        }
    };
    if !frames::states_version(&hello, PROTOCOL_VERSION) {
        backend.record(AuditEvent {
            uid: cred.uid,
            pid: cred.pid,
            caller: None,
            op: "handshake".to_string(),
            outcome: "refused:version_mismatch".to_string(),
        });
        return;
    }
    if framed
        .write_frame_before(&serde_json::json!({ "version": PROTOCOL_VERSION }), deadline)
        .is_err()
    {
        return;
    }

    let raw_request = match framed.read_frame_bytes_before(deadline) {
        Ok(bytes) => bytes,
        Err(err) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "read".to_string(),
                outcome: format!("error:{}", frame_err_label(&err)),
            });
            return;
        }
    };

    let request: RootRequest = match serde_json::from_slice(&raw_request) {
        Ok(req) => req,
        Err(err) => {
            let reply = RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message: format!("Invalid root helper request: {err}"),
            };
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "parse".to_string(),
                outcome: "error:invalid-input".to_string(),
            });
            let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
            return;
        }
    };

    let caller = match attribute_caller(&cgroup, backend.threads_dir_exists(), request.thread_id()) {
        Ok(caller) => caller,
        Err(message) => {
            let reply = RootReply::Error {
                code: RootErrorCode::InvalidInput,
                message,
            };
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "attribute".to_string(),
                outcome: "error:invalid_thread_id".to_string(),
            });
            let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
            return;
        }
    };

    let caller_closed = || probe_stream.as_ref().is_some_and(FramedStream::is_peer_closed);
    let mut client_broken = false;
    let mut emit_output = |stream: OutputStream, text: &str| {
        if text.is_empty() || client_broken {
            return;
        }
        let frame = RootReply::Output {
            stream,
            text: text.to_string(),
        };
        if framed
            .write_frame_before(&frame, Instant::now() + REPLY_TIMEOUT)
            .is_err()
        {
            // Stop writing on the first error or timeout so a stalled caller
            // cannot corrupt subsequent framing or stall XBPS per 4 KiB chunk.
            client_broken = true;
        }
    };
    let (reply, op, outcome) = handle_request(request, caller.clone(), &caller_closed, backend, &mut emit_output);
    backend.record(AuditEvent {
        uid: cred.uid,
        pid: cred.pid,
        caller: Some(caller),
        op,
        outcome,
    });
    if !client_broken {
        let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
    }
}

fn frame_err_label(err: &FrameError) -> &'static str {
    match err {
        FrameError::TooLong { .. } => "frame_too_long",
        FrameError::TimedOut => "timed_out",
        FrameError::Closed => "closed",
        FrameError::VersionMismatch { .. } => "version_mismatch",
        FrameError::Json(_) => "invalid_json",
        FrameError::Io(_) => "io_error",
    }
}

/// Accepts and serves one connection synchronously using real `SO_PEERCRED`.
#[cfg(test)]
pub fn serve_one(listener: &UnixListener, expected_uid: u32, backend: &dyn Backend) {
    let Ok((stream, _)) = listener.accept() else {
        return;
    };
    let cred = match peer_cred(&stream) {
        Ok(cred) => cred,
        Err(_) => {
            backend.record(AuditEvent {
                uid: u32::MAX,
                pid: 0,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:peercred_failed".to_string(),
            });
            return;
        }
    };
    serve_connection(stream, cred, expected_uid, backend);
}

struct ActiveSlot(Arc<AtomicUsize>);

impl Drop for ActiveSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_slot(active: &Arc<AtomicUsize>) -> Option<ActiveSlot> {
    let mut cur = active.load(Ordering::Acquire);
    loop {
        if cur >= MAX_CONCURRENT_CONNECTIONS {
            return None;
        }
        match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(ActiveSlot(Arc::clone(active))),
            Err(next) => cur = next,
        }
    }
}

/// `crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH] [--fulcrum-socket PATH]`.
pub fn main(args: &[String]) -> Result<(), String> {
    let cfg = parse_args(args)?;
    let person = sys::require(
        sys::account_by_uid(cfg.person_uid),
        &format!("for person UID {}", cfg.person_uid),
    )?;
    let listener = sys::listen_as(&cfg.socket, sys::uid(), person.gid).map_err(|e| e.to_string())?;
    let backend: Arc<dyn Backend> = Arc::new(SystemBackend {
        cgroup_dir: cfg.cgroup_dir,
        lever_subtree: cfg.lever_subtree,
        fulcrum_socket: cfg.fulcrum_socket.clone(),
    });
    let active = Arc::new(AtomicUsize::new(0));
    println!(
        "ROOT_HELPER listening socket={} person_uid={} fulcrum_socket={}",
        cfg.socket.display(),
        cfg.person_uid,
        cfg.fulcrum_socket.display()
    );
    loop {
        let Ok((stream, _)) = listener.accept() else {
            // Brief pause avoids spinning a core on persistent errors such as EMFILE.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let cred = match peer_cred(&stream) {
            Ok(cred) => cred,
            Err(_) => {
                backend.record(AuditEvent {
                    uid: u32::MAX,
                    pid: 0,
                    caller: None,
                    op: "connect".to_string(),
                    outcome: "refused:peercred_failed".to_string(),
                });
                continue;
            }
        };
        // Reject wrong UIDs immediately on the accept loop without spawning a thread.
        if cred.uid != cfg.person_uid {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:wrong_uid".to_string(),
            });
            continue;
        }
        let Some(slot) = try_acquire_slot(&active) else {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:busy".to_string(),
            });
            continue;
        };
        let conn_backend = Arc::clone(&backend);
        let person_uid = cfg.person_uid;
        if std::thread::Builder::new()
            .name("root-helper-conn".into())
            .spawn(move || {
                let _slot = slot;
                serve_connection(stream, cred, person_uid, conn_backend.as_ref());
            })
            .is_err()
        {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "error:spawn_failed".to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::cgroup::caller_from_proc_cgroup;
    use crowbar_ipc::root_helper::MAX_REPLY_FRAME;
    use serde_json::json;
    use std::sync::Mutex;

    const SHELL_UID: u32 = 1001;
    const PERSON_UID: u32 = crate::PERSON_UID;
    const OTHER_UID: u32 = 1002;

    struct FakeBackend {
        cgroup_proc_text: String,
        threads_dir_exists: bool,
        snapshots_reply: Result<Value, (RootErrorCode, String)>,
        events: Mutex<Vec<AuditEvent>>,
        snapshots_calls: AtomicUsize,
        fulcrum_socket: Option<PathBuf>,
        ask_outcome: AskOutcome,
        needs_index: bool,
        executed: Mutex<Vec<ResolvedAct>>,
        fail_on_act: Option<usize>,
        /// How long each act takes to run.
        act_takes: Duration,
    }

    impl FakeBackend {
        fn new(cgroup_proc_text: &str) -> Self {
            Self {
                cgroup_proc_text: cgroup_proc_text.to_string(),
                threads_dir_exists: true,
                snapshots_reply: Ok(json!({
                    "snapshots": [
                        {
                            "label": "before-upgrade",
                            "created": "2026-12-04 10:00:00 +0000",
                            "exclusive_bytes": 4096
                        }
                    ],
                    "pending": null
                })),
                events: Mutex::new(Vec::new()),
                snapshots_calls: AtomicUsize::new(0),
                fulcrum_socket: None,
                ask_outcome: AskOutcome::Refused,
                needs_index: false,
                executed: Mutex::new(Vec::new()),
                fail_on_act: None,
                act_takes: Duration::ZERO,
            }
        }

        fn events(&self) -> Vec<AuditEvent> {
            self.events.lock().unwrap().clone()
        }

        fn executed(&self) -> Vec<ResolvedAct> {
            self.executed.lock().unwrap().clone()
        }
    }

    impl Backend for FakeBackend {
        fn peer_cgroup(&self, _socket: &UnixStream, _pid: u32) -> io::Result<CgroupCaller> {
            // Exercise #555's real `/proc/<pid>/cgroup` parser on the simulated cgroup text.
            Ok(caller_from_proc_cgroup(&self.cgroup_proc_text))
        }

        fn threads_dir_exists(&self) -> bool {
            self.threads_dir_exists
        }

        fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)> {
            self.snapshots_calls.fetch_add(1, Ordering::Relaxed);
            self.snapshots_reply.clone()
        }

        fn needs_xbps_index(&self) -> bool {
            self.needs_index
        }

        fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, canonical_act: &str) -> AskOutcome {
            if let Some(socket) = &self.fulcrum_socket {
                ask_fulcrum_on_socket(socket, caller_closed, canonical_act)
            } else {
                self.ask_outcome.clone()
            }
        }

        fn run_resolved_act(
            &self,
            act: &ResolvedAct,
            on_output: &mut dyn FnMut(OutputStream, &str),
        ) -> Result<Value, (RootErrorCode, String)> {
            let idx = {
                let mut list = self.executed.lock().unwrap();
                list.push(act.clone());
                list.len() - 1
            };
            on_output(OutputStream::Stdout, &format!("running {}\n", act.audit_label()));
            std::thread::sleep(self.act_takes);
            if self.fail_on_act == Some(idx) {
                on_output(OutputStream::Stderr, "ERROR: simulated failure\n");
                return Err((RootErrorCode::IoError, "simulated failure".into()));
            }
            Ok(json!({ "ok": true, "step": idx }))
        }

        fn record(&self, event: AuditEvent) {
            self.events.lock().unwrap().push(event);
        }
    }

    fn exchange_pair(
        cred: PeerCred,
        expected_uid: u32,
        backend: &FakeBackend,
        req: RootRequest,
    ) -> Result<RootReply, FrameError> {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client_handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            client.handshake_before(PROTOCOL_VERSION, deadline)?;
            client.write_frame_before(&req, deadline)?;
            client.read_frame_before::<RootReply>(deadline)
        });
        serve_connection(server_stream, cred, expected_uid, backend);
        client_handle.join().unwrap()
    }

    struct TempSocket(PathBuf);

    impl TempSocket {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp").join(format!("cb-rh-{}-{label}-{id}.sock", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }
    }

    impl Drop for TempSocket {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[test]
    fn refuses_crowbar_shell_root_and_other_accounts() {
        let backend = FakeBackend::new("0::/user.slice/user-1003.slice/session-1.scope\n");
        let list_req = RootRequest::Act {
            act: RootAct::Action {
                thing: "snapshots".into(),
                act: "list".into(),
                args: json!({}),
            },
            thread_id: None,
        };

        // crowbar-shell (UID 1001), root (UID 0), and another account (UID 1002, 2000)
        // are all refused immediately before completing the handshake.
        for wrong_uid in [SHELL_UID, 0, OTHER_UID, 2000] {
            let cred = PeerCred {
                pid: 4242,
                uid: wrong_uid,
                gid: wrong_uid,
            };
            let err = exchange_pair(cred, PERSON_UID, &backend, list_req.clone()).unwrap_err();
            assert!(
                matches!(err, FrameError::Closed | FrameError::Io(_)),
                "expected immediate refusal for uid {wrong_uid}, got {err:?}"
            );
        }
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
        let events = backend.events();
        assert_eq!(events.len(), 4);
        assert!(
            events
                .iter()
                .all(|e| e.outcome == "refused:wrong_uid" && e.caller.is_none())
        );

        // Over a real Unix socket with real SO_PEERCRED, a mismatched expected_uid
        // (simulating crowbar-shell or another account connecting to the person's socket)
        // is refused without touching the backend.
        let sock = TempSocket::new("refuse");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let req_clone = list_req.clone();
        let path_clone = sock.0.clone();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::connect_before(&path_clone, MAX_REPLY_FRAME, deadline)?;
            framed.handshake_before(PROTOCOL_VERSION, deadline)?;
            framed.write_frame_before(&req_clone, deadline)?;
            framed.read_frame_before::<RootReply>(deadline)
        });
        serve_one(&listener, sys::uid() + 1, &backend);
        let err = client.join().unwrap().unwrap_err();
        assert!(matches!(err, FrameError::Closed | FrameError::Io(_)), "{err:?}");
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn attributes_thread_cgroup_to_thread_and_non_thread_to_person() {
        let person_cred = PeerCred {
            pid: 1234,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };

        // 1. Process inside a thread's control group -> attributed to that thread,
        //    even with no tag or a disagreeing tag (control group always wins).
        let thread_backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab/worker\n");
        let reply = exchange_pair(
            person_cred,
            PERSON_UID,
            &thread_backend,
            RootRequest::Status { thread_id: None },
        )
        .unwrap();
        assert_eq!(
            reply,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into()
                },
            }
        );
        let reply_conflict_tag = exchange_pair(
            person_cred,
            PERSON_UID,
            &thread_backend,
            RootRequest::Status {
                thread_id: Some("t-ffffffffffff".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_conflict_tag,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into()
                },
            }
        );
        let recorded = thread_backend.events();
        assert_eq!(
            recorded[0].caller,
            Some(CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            })
        );
        assert_eq!(
            recorded[1].caller,
            Some(CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            })
        );

        // 2. Process outside Lever's control groups while threads/ exists -> always Person,
        //    even if a thread_id tag was supplied.
        let person_backend = FakeBackend::new("0::/user.slice/user-1003.slice/session-1.scope\n");
        let reply_person = exchange_pair(
            person_cred,
            PERSON_UID,
            &person_backend,
            RootRequest::Status {
                thread_id: Some("t-spoofed12345".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_person,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            }
        );
        assert_eq!(person_backend.events()[0].caller, Some(CallerIdentity::Person));

        // 3. Lever's own leaf honors a valid thread_id tag, and defaults to Person when untagged.
        let lever_backend = FakeBackend::new("0::/crowbar-lever/lever\n");
        let reply_lever_tagged = exchange_pair(
            person_cred,
            PERSON_UID,
            &lever_backend,
            RootRequest::Status {
                thread_id: Some("t-abcdef012345".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_lever_tagged,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-abcdef012345".into()
                },
            }
        );
        let reply_lever_untagged = exchange_pair(
            person_cred,
            PERSON_UID,
            &lever_backend,
            RootRequest::Status {
                thread_id: Some(String::new()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_lever_untagged,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            }
        );

        // 4. When thread control groups are unavailable (threads/ absent), a valid tag is honored.
        let mut fallback_backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        fallback_backend.threads_dir_exists = false;
        let reply_fallback = exchange_pair(
            person_cred,
            PERSON_UID,
            &fallback_backend,
            RootRequest::Status {
                thread_id: Some("t-fallback1234".into()),
            },
        )
        .unwrap();
        assert_eq!(
            reply_fallback,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-fallback1234".into()
                },
            }
        );

        // 5. Invalid thread_id tags are rejected when consulted (Lever leaf or fallback),
        //    while ignored when cgroup attribution already decides (thread cgroup or person outside Lever).
        let bad_tag = exchange_pair(
            person_cred,
            PERSON_UID,
            &lever_backend,
            RootRequest::Status {
                thread_id: Some("../escape".into()),
            },
        )
        .unwrap();
        assert!(matches!(
            bad_tag,
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ));
        let bad_tag_in_thread = exchange_pair(
            person_cred,
            PERSON_UID,
            &thread_backend,
            RootRequest::Status {
                thread_id: Some("../escape".into()),
            },
        )
        .unwrap();
        assert_eq!(
            bad_tag_in_thread,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Thread {
                    thread_id: "t-0123456789ab".into()
                },
            }
        );
        let bad_tag_as_person = exchange_pair(
            person_cred,
            PERSON_UID,
            &person_backend,
            RootRequest::Status {
                thread_id: Some("../escape".into()),
            },
        )
        .unwrap();
        assert_eq!(
            bad_tag_as_person,
            RootReply::Status {
                version: PROTOCOL_VERSION,
                caller: CallerIdentity::Person,
            }
        );
    }

    #[test]
    fn lists_snapshots_over_real_socket_and_records_caller() {
        let sock = TempSocket::new("list");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        let path_clone = sock.0.clone();

        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::connect_before(&path_clone, MAX_REPLY_FRAME, deadline).unwrap();
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootRequest::Act {
                        act: RootAct::Action {
                            thing: "snapshots".into(),
                            act: "list".into(),
                            args: json!({}),
                        },
                        thread_id: None,
                    },
                    deadline,
                )
                .unwrap();
            framed.read_frame_before::<RootReply>(deadline).unwrap()
        });

        serve_one(&listener, sys::uid(), &backend);
        let reply = client.join().unwrap();
        assert_eq!(
            reply,
            RootReply::Ok {
                result: json!({
                    "snapshots": [{
                        "label": "before-upgrade",
                        "created": "2026-12-04 10:00:00 +0000",
                        "exclusive_bytes": 4096
                    }],
                    "pending": null
                })
            }
        );
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 1);
        let events = backend.events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].caller, Some(CallerIdentity::Person));
        assert_eq!(events[0].op, "act:snapshots.list");
        assert_eq!(events[0].outcome, "ok");
    }

    #[test]
    fn refuses_system_changing_actions_explicit_commands_and_batches_with_reasons() {
        let person_cred = PeerCred {
            pid: 5555,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let backend = FakeBackend::new("0::/crowbar-lever/threads/t-112233445566\n");

        let refused_requests = [
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "create".into(),
                    args: json!({"label": "before"}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "rollback".into(),
                    args: json!({"label": "before"}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({"packages": ["ripgrep"]}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "power".into(),
                    act: "reboot".into(),
                    args: json!({}),
                },
                thread_id: None,
            },
            RootRequest::Act {
                act: RootAct::Command {
                    argv: vec!["/usr/bin/xbps-install".into(), "-Su".into()],
                    cwd: "/".into(),
                },
                thread_id: None,
            },
            RootRequest::Batch {
                acts: vec![
                    RootAct::Action {
                        thing: "snapshots".into(),
                        act: "list".into(),
                        args: json!({}),
                    },
                    RootAct::Command {
                        argv: vec!["/usr/bin/true".into()],
                        cwd: "/".into(),
                    },
                ],
                thread_id: None,
            },
        ];

        for req in refused_requests {
            let reply = exchange_pair(person_cred, PERSON_UID, &backend, req).unwrap();
            match reply {
                RootReply::Error { code, message } => {
                    assert_eq!(code, RootErrorCode::PermissionDenied);
                    assert!(
                        message.contains("only read-only root queries are allowed"),
                        "expected clear refusal reason, got: {message}"
                    );
                }
                other => panic!("expected PermissionDenied refusal, got {other:?}"),
            }
        }
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
        let events = backend.events();
        assert_eq!(events.len(), 6);
        assert!(events.iter().all(|e| {
            e.caller
                == Some(CallerIdentity::Thread {
                    thread_id: "t-112233445566".into(),
                })
                && e.outcome.starts_with("refused:")
        }));
    }

    #[test]
    fn rejects_extra_args_bad_json_and_wrong_protocol_version() {
        let person_cred = PeerCred {
            pid: 7777,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");

        let extra_args = exchange_pair(
            person_cred,
            PERSON_UID,
            &backend,
            RootRequest::Act {
                act: RootAct::Action {
                    thing: "snapshots".into(),
                    act: "list".into(),
                    args: json!({"extra": true}),
                },
                thread_id: None,
            },
        )
        .unwrap();
        assert!(matches!(
            extra_args,
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ));

        // Wrong protocol version closes without answering.
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(99, deadline)
        });
        serve_connection(server_stream, person_cred, PERSON_UID, &backend);
        assert!(client.join().unwrap().is_err());

        // Malformed request JSON returns InvalidInput error.
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&json!({"op": "unknown_op"}), deadline)
                .unwrap();
            framed.read_frame_before::<RootReply>(deadline).unwrap()
        });
        serve_connection(server_stream, person_cred, PERSON_UID, &backend);
        assert!(matches!(
            client.join().unwrap(),
            RootReply::Error {
                code: RootErrorCode::InvalidInput,
                ..
            }
        ));
    }

    #[test]
    fn cli_args_parse_defaults_and_overrides() {
        let def = parse_args(&[]).unwrap();
        assert_eq!(def.socket, PathBuf::from(DEFAULT_SOCKET_PATH));
        assert_eq!(def.person_uid, crate::PERSON_UID);
        assert_eq!(def.cgroup_dir, PathBuf::from(DEFAULT_LEVER_CGROUP_DIR));
        assert_eq!(def.lever_subtree, DEFAULT_LEVER_CGROUP_PATH);

        let args: Vec<String> = [
            "--socket",
            "/tmp/test-root.sock",
            "--person-uid",
            "1050",
            "--cgroup-dir",
            "/sys/fs/cgroup/test-lever",
            "--fulcrum-socket",
            "/tmp/test-fulcrum.sock",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let custom = parse_args(&args).unwrap();
        assert_eq!(custom.socket, PathBuf::from("/tmp/test-root.sock"));
        assert_eq!(custom.person_uid, 1050);
        assert_eq!(custom.cgroup_dir, PathBuf::from("/sys/fs/cgroup/test-lever"));
        assert_eq!(custom.lever_subtree, "/test-lever");
        assert_eq!(custom.fulcrum_socket, PathBuf::from("/tmp/test-fulcrum.sock"));

        assert!(parse_args(&["--bogus".into()]).is_err());
        assert!(parse_args(&["--cgroup-dir".into(), "/tmp/not-cgroup".into()]).is_err());
    }

    fn exchange_stream(
        cred: PeerCred,
        expected_uid: u32,
        backend: &FakeBackend,
        req: RootRequest,
    ) -> Result<(Vec<(OutputStream, String)>, RootReply), FrameError> {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client_handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut client = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            client.handshake_before(PROTOCOL_VERSION, deadline)?;
            client.write_frame_before(&req, deadline)?;
            let mut outputs = Vec::new();
            loop {
                match client.read_frame_before::<RootReply>(deadline)? {
                    RootReply::Output { stream, text } => outputs.push((stream, text)),
                    terminal => return Ok((outputs, terminal)),
                }
            }
        });
        serve_connection(server_stream, cred, expected_uid, backend);
        client_handle.join().unwrap()
    }

    fn spawn_mock_fulcrum<F>(handler: F) -> (TempSocket, std::thread::JoinHandle<()>)
    where
        F: FnOnce(FramedStream, FulcrumAskRequest) + Send + 'static,
    {
        let sock = TempSocket::new("fulcrum");
        let listener = UnixListener::bind(&sock.0).unwrap();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let req: FulcrumAskRequest = framed.read_frame_before(deadline).unwrap();
            handler(framed, req);
        });
        (sock, handle)
    }

    #[test]
    fn exact_fulcrum_yes_runs_software_install_and_streams_output() {
        let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, caller, act } = req else {
                panic!("expected ask request, got {req:?}");
            };
            assert_eq!(caller, "person");
            assert!(act.contains("action: software install"));
            assert!(act.contains("packages: ripgrep"));
            assert!(act.contains("/usr/bin/xbps-install -y -- ripgrep"));
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act,
                })
                .unwrap();
        });

        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        let cred = PeerCred {
            pid: 9001,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let req = RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": ["ripgrep"] }),
            },
            thread_id: None,
        };

        let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
        fulcrum.join().unwrap();
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
        assert_eq!(
            outputs,
            vec![(OutputStream::Stdout, "running act:software.install\n".to_string())]
        );
        assert_eq!(
            backend.executed(),
            vec![ResolvedAct::SoftwareInstall {
                packages: vec!["ripgrep".into()],
                sync: false,
            }]
        );
    }

    #[test]
    fn fulcrum_no_lost_connection_and_mismatched_act_each_run_nothing() {
        let cred = PeerCred {
            pid: 9002,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let req = RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "remove".into(),
                args: json!({ "packages": ["tree"] }),
            },
            thread_id: None,
        };

        // 1. Fulcrum says `no` -> runs nothing.
        let (sock_no, fulcrum_no) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, act, .. } = req else {
                panic!("expected ask");
            };
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::No,
                    reason: Some("refused".into()),
                    act,
                })
                .unwrap();
        });
        let mut backend_no = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend_no.fulcrum_socket = Some(sock_no.0.clone());
        let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_no, req.clone()).unwrap();
        fulcrum_no.join().unwrap();
        assert!(outputs.is_empty());
        assert!(matches!(
            reply,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                ..
            }
        ));
        assert!(backend_no.executed().is_empty(), "a no must run nothing");

        // 2. Lost Fulcrum connection (EOF after ask) -> runs nothing.
        let (sock_drop, fulcrum_drop) = spawn_mock_fulcrum(|framed, _req| {
            drop(framed);
        });
        let mut backend_drop = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend_drop.fulcrum_socket = Some(sock_drop.0.clone());
        let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_drop, req.clone()).unwrap();
        fulcrum_drop.join().unwrap();
        assert!(outputs.is_empty());
        assert!(matches!(
            reply,
            RootReply::Error {
                code: RootErrorCode::Unavailable,
                ..
            }
        ));
        assert!(
            backend_drop.executed().is_empty(),
            "a lost Fulcrum connection must run nothing"
        );

        // 3. Mismatched act bytes in Fulcrum's `yes` -> runs nothing.
        let (sock_mismatch, fulcrum_mismatch) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, .. } = req else {
                panic!("expected ask");
            };
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act: "action: software remove\npackages: something-else".into(),
                })
                .unwrap();
        });
        let mut backend_mismatch = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend_mismatch.fulcrum_socket = Some(sock_mismatch.0.clone());
        let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_mismatch, req.clone()).unwrap();
        fulcrum_mismatch.join().unwrap();
        assert!(outputs.is_empty());
        assert!(matches!(
            reply,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                ..
            }
        ));
        assert!(
            backend_mismatch.executed().is_empty(),
            "a mismatched act must run nothing"
        );

        // 4. Mismatched ask ID in Fulcrum's `yes` -> runs nothing.
        let (sock_id, fulcrum_id) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { act, .. } = req else {
                panic!("expected ask");
            };
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id: "wrong-id".into(),
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act,
                })
                .unwrap();
        });
        let mut backend_id = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend_id.fulcrum_socket = Some(sock_id.0.clone());
        let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_id, req).unwrap();
        fulcrum_id.join().unwrap();
        assert!(outputs.is_empty());
        assert!(matches!(
            reply,
            RootReply::Error {
                code: RootErrorCode::PermissionDenied,
                ..
            }
        ));
        assert!(backend_id.executed().is_empty(), "a mismatched id must run nothing");
    }

    #[test]
    fn caller_disconnect_cancels_waiting_ask_on_fulcrum_and_runs_nothing() {
        let (cancelled_tx, cancelled_rx) = std::sync::mpsc::channel();
        let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
            let FulcrumAskRequest::Ask { id, .. } = req else {
                panic!("expected ask");
            };
            let next: FulcrumAskRequest = framed
                .read_frame_before(Instant::now() + Duration::from_secs(5))
                .unwrap();
            assert_eq!(next, FulcrumAskRequest::Cancel { id });
            cancelled_tx.send(()).unwrap();
        });

        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        let cred = PeerCred {
            pid: 9003,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootRequest::Act {
                        act: RootAct::Action {
                            thing: "software".into(),
                            act: "install".into(),
                            args: json!({ "packages": ["jq"] }),
                        },
                        thread_id: None,
                    },
                    deadline,
                )
                .unwrap();
            std::thread::sleep(Duration::from_millis(80));
            drop(framed);
        });
        serve_connection(server_stream, cred, PERSON_UID, &backend);
        client.join().unwrap();
        cancelled_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        fulcrum.join().unwrap();
        assert!(backend.executed().is_empty());
        assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected");
    }

    #[test]
    fn batch_runs_in_order_behind_one_ask_and_stops_on_first_failure() {
        let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, act, .. } = req else {
                panic!("expected ask");
            };
            assert!(act.starts_with("batch (2 acts):"), "{act}");
            assert!(act.contains("1. action: software install"));
            assert!(act.contains("2. action: software remove"));
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act,
                })
                .unwrap();
        });

        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        backend.fail_on_act = Some(0);
        let cred = PeerCred {
            pid: 9004,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let req = RootRequest::Batch {
            acts: vec![
                RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({ "packages": ["ripgrep"] }),
                },
                RootAct::Action {
                    thing: "software".into(),
                    act: "remove".into(),
                    args: json!({ "packages": ["tree"] }),
                },
            ],
            thread_id: None,
        };
        let (_outputs, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
        fulcrum.join().unwrap();
        match reply {
            RootReply::Error { code, message } => {
                assert_eq!(code, RootErrorCode::IoError);
                assert!(message.contains("Batch failed at act 1 of 2"), "{message}");
            }
            other => panic!("expected batch failure error, got {other:?}"),
        }
        assert_eq!(backend.executed().len(), 1, "batch must stop at first failure");
    }

    #[test]
    fn no_other_callers_act_runs_between_two_acts_of_a_confirmed_batch() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        backend.act_takes = Duration::from_millis(120);
        let backend = &backend;
        let cred = |pid| PeerCred {
            pid,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let software = |act: &str, args: Value| RootAct::Action {
            thing: "software".into(),
            act: act.into(),
            args,
        };
        let batch = RootRequest::Batch {
            acts: vec![
                software("install", json!({ "packages": ["ripgrep"], "sync": false })),
                software("remove", json!({ "packages": ["tree"] })),
            ],
            thread_id: None,
        };
        let single = RootRequest::Act {
            act: software("update", json!({})),
            thread_id: None,
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(move || exchange_stream(cred(9101), PERSON_UID, backend, batch).unwrap());
            // The batch's first act is under way when the other caller's act is confirmed.
            while backend.executed().is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let second = scope.spawn(move || exchange_stream(cred(9102), PERSON_UID, backend, single).unwrap());
            assert!(matches!(first.join().unwrap().1, RootReply::Ok { .. }));
            assert!(matches!(second.join().unwrap().1, RootReply::Ok { .. }));
        });
        let order: Vec<&str> = backend.executed().iter().map(ResolvedAct::audit_label).collect();
        assert_eq!(
            order,
            ["act:software.install", "act:software.remove", "act:software.update"],
            "another caller's act ran inside a batch the person said yes to as one"
        );
    }

    #[test]
    fn invalid_package_names_are_rejected_before_asking_fulcrum() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        let cred = PeerCred {
            pid: 9005,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        for bad in ["-y", "--repository", "../evil", "a b", ""] {
            let req = RootRequest::Act {
                act: RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({ "packages": [bad] }),
                },
                thread_id: None,
            };
            let reply = exchange_pair(cred, PERSON_UID, &backend, req).unwrap();
            assert!(
                matches!(
                    reply,
                    RootReply::Error {
                        code: RootErrorCode::InvalidInput,
                        ..
                    }
                ),
                "expected InvalidInput for {bad:?}, got {reply:?}"
            );
        }
        assert!(backend.executed().is_empty());
    }

    /// The person's power and snapshot acts each reach Fulcrum as the exact
    /// act, and a yes carries out that act and no other (#567).
    #[test]
    fn power_and_snapshot_acts_run_only_on_fulcrums_yes_to_their_exact_act() {
        let cred = PeerCred {
            pid: 9010,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let cases = [
            (
                "power",
                "restart",
                json!({}),
                ResolvedAct::PowerRestart,
                "/usr/bin/reboot",
            ),
            ("power", "off", json!({}), ResolvedAct::PowerOff, "/usr/bin/poweroff"),
            ("power", "sleep", json!({}), ResolvedAct::PowerSleep, "/usr/bin/zzz"),
            (
                "snapshots",
                "create",
                json!({ "label": "before-update" }),
                ResolvedAct::SnapshotsCreate {
                    label: "before-update".into(),
                },
                "label: before-update",
            ),
            (
                "snapshots",
                "restore",
                json!({ "label": "before-update" }),
                ResolvedAct::SnapshotsRestore {
                    label: "before-update".into(),
                },
                "at the next boot",
            ),
        ];
        for (thing, act, args, expected, shown) in cases {
            let req = RootRequest::Act {
                act: RootAct::Action {
                    thing: thing.into(),
                    act: act.into(),
                    args,
                },
                thread_id: None,
            };
            for decision in [FulcrumAskDecision::No, FulcrumAskDecision::Yes] {
                let heading = format!("action: {thing} {act}");
                let shown = shown.to_string();
                let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
                    let FulcrumAskRequest::Ask { id, caller, act } = req else {
                        panic!("expected ask request, got {req:?}");
                    };
                    assert_eq!(caller, "person");
                    assert!(act.starts_with(&heading), "{act}");
                    assert!(act.contains(&shown), "{act}");
                    framed
                        .write_frame(&FulcrumAskReply::Ask {
                            id,
                            decision,
                            reason: None,
                            act,
                        })
                        .unwrap();
                });
                let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
                backend.fulcrum_socket = Some(sock.0.clone());
                let (_, reply) = exchange_stream(cred, PERSON_UID, &backend, req.clone()).unwrap();
                fulcrum.join().unwrap();
                if decision == FulcrumAskDecision::Yes {
                    assert!(matches!(reply, RootReply::Ok { .. }), "{thing} {act}: {reply:?}");
                    assert_eq!(backend.executed(), vec![expected.clone()], "{thing} {act}");
                } else {
                    assert!(
                        matches!(
                            reply,
                            RootReply::Error {
                                code: RootErrorCode::PermissionDenied,
                                ..
                            }
                        ),
                        "{thing} {act}: {reply:?}"
                    );
                    assert!(backend.executed().is_empty(), "{thing} {act}: a no must run nothing");
                }
            }
        }
    }

    #[test]
    fn bad_power_and_snapshot_arguments_are_rejected_before_asking_fulcrum() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        let cred = PeerCred {
            pid: 9011,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let bad = [
            ("power", "restart", json!({ "now": true })),
            ("power", "off", json!(["now"])),
            ("snapshots", "create", json!({})),
            ("snapshots", "create", json!({ "label": "../home" })),
            ("snapshots", "create", json!({ "label": "-r" })),
            ("snapshots", "restore", json!({ "label": "ok", "force": true })),
            ("snapshots", "restore", json!({ "label": 7 })),
        ];
        for (thing, act, args) in bad {
            let req = RootRequest::Act {
                act: RootAct::Action {
                    thing: thing.into(),
                    act: act.into(),
                    args: args.clone(),
                },
                thread_id: None,
            };
            let reply = exchange_pair(cred, PERSON_UID, &backend, req).unwrap();
            assert!(
                matches!(
                    reply,
                    RootReply::Error {
                        code: RootErrorCode::InvalidInput,
                        ..
                    }
                ),
                "expected InvalidInput for {thing} {act} {args}, got {reply:?}"
            );
        }
        assert!(backend.executed().is_empty());
    }

    #[test]
    fn power_and_snapshot_acts_show_what_they_do_and_power_runs_voids_own_commands() {
        assert_eq!(
            ResolvedAct::PowerRestart.command_spec(),
            Some(("/usr/bin/reboot", Vec::new()))
        );
        assert_eq!(
            ResolvedAct::PowerOff.command_spec(),
            Some(("/usr/bin/poweroff", Vec::new()))
        );
        assert_eq!(
            ResolvedAct::PowerSleep.command_spec(),
            Some(("/usr/bin/zzz", Vec::new()))
        );
        assert_eq!(
            ResolvedPlan::Single(ResolvedAct::PowerSleep).canonical_act_text(),
            "action: power sleep\neffect: the desktop locks and the machine sleeps\ncommand: /usr/bin/zzz"
        );
        let restore = ResolvedAct::SnapshotsRestore { label: "before".into() };
        assert_eq!(restore.command_spec(), None);
        assert_eq!(
            ResolvedPlan::Single(restore).canonical_act_text(),
            "action: snapshots restore\nlabel: before\neffect: the system files return to this snapshot at the next boot; home stays as it is"
        );
    }

    #[test]
    fn utf8_chunk_decoder_reassembles_split_multibyte_characters() {
        let sample = "Removing ‘tree’ — done ✓\n";
        let bytes = sample.as_bytes();
        let mut decoder = Utf8ChunkDecoder::default();
        let mut out = String::new();
        for chunk in bytes.chunks(2) {
            out.push_str(&decoder.push(chunk));
        }
        out.push_str(&decoder.finish());
        assert_eq!(out, sample);
    }

    #[test]
    fn stderr_scanner_detects_error_past_4kib_and_retains_tail() {
        let mut scanner = StderrScanner::default();
        let filler = "warning: benign notice line\n".repeat(250);
        assert!(filler.len() > MAX_STDERR_TAIL_BYTES);
        scanner.push(&filler);
        scanner.push("ERR");
        scanner.push("OR: package conflict at end\n");
        let (failed, tail) = scanner.finish();
        assert!(failed, "ERROR: after >4 KiB of warnings must still be detected");
        assert!(tail.len() <= MAX_STDERR_TAIL_BYTES);
        assert!(tail.contains("ERROR: package conflict at end"), "{tail}");
    }

    #[test]
    fn oversized_batch_canonical_act_returns_invalid_input_before_asking_fulcrum() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        let cred = PeerCred {
            pid: 9006,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let long_pkg = "a".repeat(120);
        let pkgs: Vec<String> = (0..MAX_PACKAGES_PER_ACT).map(|i| format!("{long_pkg}-{i}")).collect();
        let acts: Vec<RootAct> = (0..MAX_BATCH_ACTS)
            .map(|_| RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": pkgs, "sync": false }),
            })
            .collect();
        let reply = exchange_pair(cred, PERSON_UID, &backend, RootRequest::Batch { acts, thread_id: None }).unwrap();
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::InvalidInput,
                    ..
                }
            ),
            "expected InvalidInput for oversized batch act, got {reply:?}"
        );
        assert!(backend.executed().is_empty());
    }
}

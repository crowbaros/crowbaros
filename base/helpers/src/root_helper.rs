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
//! For system-changing acts (`software install`, `software remove`,
//! `software update`, `power restart`, `power off`, `power sleep`,
//! `snapshots create`, `snapshots restore`, an explicit root command of
//! `argv` and a working directory, and ordered lists of them), the helper
//! builds the exact canonical act, sends it to Fulcrum's root-only ask socket
//! marked as the person's or as a thread's, carries it out only on Fulcrum's
//! matching `yes` (exact ID and exact act bytes), and streams any output
//! directly back to the caller. A list stops at the first act that fails,
//! and says which.
//!
//! A thread's ask draws over the Agent's surface and waits for the person: if
//! Fulcrum is not there yet, or goes away while the ask waits, the helper
//! connects again and sends the ask again, for as long as the thread's caller
//! stays connected. A thread's act never falls back to a password.
//!
//! Off the desktop the person's own act takes their password instead
//! (`root_password`): when the caller came from a login, a text console or
//! SSH, as its login user ID says, or when Fulcrum is not there, the helper
//! asks the caller for the person's password and checks it with libcrypt
//! against `/etc/shadow`. No ask appears on the local display for it.

use crate::root_password::{self, PasswordWord, Taken, Taking};
use crate::snapshots::{self, Change};
use crate::sys;
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_DIR, DEFAULT_LEVER_CGROUP_PATH, THREADS_DIR_NAME, caller_for_peer_under,
    cgroup_path_from_dir, is_valid_thread_cgroup_name,
};
use crowbar_ipc::frames::{self, FrameError, FramedStream};
use crowbar_ipc::peer::{PeerCred, peer_cred};
use crowbar_ipc::root_helper::{
    CallerIdentity, DEFAULT_SOCKET_PATH, FulcrumAskDecision, FulcrumAskReply, FulcrumAskRequest, MAX_PASSWORD_FRAME,
    MAX_REPLY_FRAME, MAX_REQUEST_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    SERVICE_DIR, is_valid_service_name, is_valid_snapshot_label, is_valid_xbps_package_name, password_from_frame,
    resolve_fulcrum_ask_socket_path, service_act_refusal,
};
use serde_json::{Value, json};
use std::cell::RefCell;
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

/// How often a thread's waiting ask tries Fulcrum again while Fulcrum is away.
const FULCRUM_RETRY_INTERVAL: Duration = Duration::from_millis(250);
/// Most arguments in one explicit root command.
const MAX_COMMAND_ARGS: usize = 256;
/// Most bytes in one argument or working directory of an explicit root command.
const MAX_COMMAND_ARG_BYTES: usize = 4096;
/// Where a root command named without a `/` is looked for, in order. The ask
/// shows the path it was found at.
const ROOT_COMMAND_PATH: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];
/// How long the rest of an act's output is read once its program has exited.
const OUTPUT_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);
/// How long a service act may run. `sv` gives up on its own after seven
/// seconds, but first waits, with no limit, on a service's own `check`
/// program; one that hangs would hold the act lock, and every act as root
/// with it. Past this, `sv`'s process group is ended.
const SERVICE_ACT_DEADLINE: Duration = Duration::from_secs(30);
/// The `PATH` an explicit root command runs with.
const ROOT_COMMAND_ENV_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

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
    SoftwareInstall {
        packages: Vec<String>,
        sync: bool,
    },
    SoftwareRemove {
        packages: Vec<String>,
    },
    SoftwareUpdate,
    PowerRestart,
    PowerOff,
    PowerSleep,
    SnapshotsCreate {
        label: String,
    },
    SnapshotsRestore {
        label: String,
    },
    /// A runit service in [`SERVICE_DIR`] started, stopped, or restarted.
    Service {
        verb: ServiceVerb,
        name: String,
    },
    /// An explicit root command: the absolute program it runs, its arguments,
    /// and its working directory. Never a shell string.
    Command {
        program: String,
        args: Vec<String>,
        cwd: String,
    },
}

/// What a service act does: `sv`'s own word for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceVerb {
    Start,
    Stop,
    Restart,
}

impl ServiceVerb {
    /// The act's word, in its action name (`services start`) and to `sv`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    fn from_act(act: &str) -> Option<Self> {
        match act {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            _ => None,
        }
    }
}

impl ResolvedAct {
    /// Exact executable path and argv spawned as root on yes, or `None` for a
    /// snapshot change, which the root helper makes itself.
    pub fn command_spec(&self) -> Option<(String, Vec<String>)> {
        let (program, args) = match self {
            Self::SoftwareInstall { packages, sync } => {
                let mut args = Vec::with_capacity(packages.len() + 2);
                args.push(if *sync { "-Sy".into() } else { "-y".into() });
                args.push("--".into());
                args.extend(packages.iter().cloned());
                ("/usr/bin/xbps-install", args)
            }
            Self::Command { program, args, .. } => return Some((program.clone(), args.clone())),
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
            // `sv` waits for the service to reach its new state, up to its
            // own seven seconds, and fails if it does not.
            Self::Service { verb, name } => (
                "/usr/bin/sv",
                vec![verb.as_str().into(), format!("{SERVICE_DIR}/{name}")],
            ),
            Self::SnapshotsCreate { .. } | Self::SnapshotsRestore { .. } => return None,
        };
        Some((program.to_string(), args))
    }

    /// How long the act may run before its process group is ended: a
    /// service act's `sv` may hang on the service's own `check` program.
    fn deadline(&self) -> Option<Duration> {
        matches!(self, Self::Service { .. }).then_some(SERVICE_ACT_DEADLINE)
    }

    /// Whether the act's program leads a process group of its own: an
    /// explicit command, which a Stop ends with what it began in that group,
    /// and a service act, which its deadline ends with the `check` program
    /// under it. A Stop lets a service act finish.
    fn leads_own_group(&self) -> bool {
        matches!(self, Self::Command { .. } | Self::Service { .. })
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
            Self::Service { verb, .. } => match verb {
                ServiceVerb::Start => "act:services.start",
                ServiceVerb::Stop => "act:services.stop",
                ServiceVerb::Restart => "act:services.restart",
            },
            Self::Command { .. } => "act:command",
        }
    }

    /// Canonical, human-readable lines describing this exact act and its command.
    fn canonical_lines(&self) -> Vec<String> {
        let command = self
            .command_spec()
            .map(|(program, args)| {
                std::iter::once(program)
                    .chain(args)
                    .map(|word| quote_word(&word))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        match self {
            Self::Command { cwd, .. } => vec![format!("command: {command}"), format!("in: {}", quote_word(cwd))],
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
            Self::Service { verb, name } => vec![
                format!("action: services {}", verb.as_str()),
                format!("service: {name}"),
                match verb {
                    ServiceVerb::Start => "effect: runit starts the service".into(),
                    ServiceVerb::Stop => {
                        "effect: the service stops until it is started again or the machine restarts".into()
                    }
                    ServiceVerb::Restart => "effect: the service stops and starts again".into(),
                },
                format!("command: {command}"),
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
            RootAct::Action { thing, act, args }
                if thing == "power" && matches!(act.as_str(), "restart" | "off" | "sleep") =>
            {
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
            RootAct::Action { thing, act, args }
                if thing == "snapshots" && matches!(act.as_str(), "create" | "restore") =>
            {
                let label = parse_snapshot_label(args, act)?;
                Ok(if act == "create" {
                    Self::SnapshotsCreate { label }
                } else {
                    Self::SnapshotsRestore { label }
                })
            }
            RootAct::Action { thing, act, args } if thing == "services" && ServiceVerb::from_act(act).is_some() => {
                let verb = ServiceVerb::from_act(act).unwrap_or(ServiceVerb::Start);
                let name = parse_service_name(args, act)?;
                // A service Base keeps up is refused here, before any ask.
                if let Some(reason) = service_act_refusal(act, &name) {
                    return Err((RootErrorCode::PermissionDenied, reason));
                }
                Ok(Self::Service { verb, name })
            }
            RootAct::Action { thing, act, .. } => Err((
                RootErrorCode::PermissionDenied,
                format!(
                    "The root helper does not carry out system-changing or unsupported action '{thing} {act}' yet; only read-only root queries and the software, power, snapshot, and service actions are allowed."
                ),
            )),
            RootAct::Command { argv, cwd } => resolve_command(argv, cwd),
        }
    }
}

/// Quotes one word of a command for the ask so the person sees exactly where
/// each argument begins and ends: a word of only plain characters stands as
/// it is, and any other is put in single quotes. A word holding a control
/// character or a backslash is written `$'...'`, with each of them escaped,
/// so no argument can break a line of the ask, hide in white space, or pose
/// as another field of it.
fn quote_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b));
    if plain {
        return word.to_string();
    }
    if !word.chars().any(|c| c.is_control() || c == '\\') {
        return format!("'{}'", word.replace('\'', "'\\''"));
    }
    let mut out = String::from("$'");
    for c in word.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:04X}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Validates an explicit root command into a [`ResolvedAct::Command`]: one
/// to [`MAX_COMMAND_ARGS`] arguments with no NUL byte, a program that is an
/// absolute path or a name found on [`ROOT_COMMAND_PATH`], and an absolute
/// working directory. An absolute program or directory need not be there
/// yet: an earlier step of a list may make it, and the step that uses it
/// fails if it is not there when it runs.
fn resolve_command(argv: &[String], cwd: &str) -> Result<ResolvedAct, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let Some(first) = argv.first() else {
        return Err(invalid("A root command needs at least the program to run.".into()));
    };
    if argv.len() > MAX_COMMAND_ARGS {
        return Err(invalid(format!(
            "A root command takes at most {MAX_COMMAND_ARGS} arguments."
        )));
    }
    for word in argv.iter().map(String::as_str).chain(std::iter::once(cwd)) {
        if word.len() > MAX_COMMAND_ARG_BYTES {
            return Err(invalid(format!(
                "An argument or working directory of a root command is longer than {MAX_COMMAND_ARG_BYTES} bytes."
            )));
        }
        if word.contains('\0') {
            return Err(invalid("A root command's arguments must not hold a NUL byte.".into()));
        }
    }
    let program = if first.contains('/') {
        if !first.starts_with('/') {
            return Err(invalid(format!(
                "The program '{first}' must be an absolute path or a name with no '/'."
            )));
        }
        first.clone()
    } else if first.is_empty() || first == "." || first == ".." {
        return Err(invalid("A root command's program must be named.".into()));
    } else {
        ROOT_COMMAND_PATH
            .iter()
            .map(|dir| format!("{dir}/{first}"))
            .find(|candidate| is_executable_file(Path::new(candidate)))
            .ok_or_else(|| invalid(format!("No program named '{first}' was found to run as root.")))?
    };
    if !cwd.starts_with('/') {
        return Err(invalid(format!(
            "The working directory '{cwd}' of a root command must be an absolute path."
        )));
    }
    Ok(ResolvedAct::Command {
        program,
        args: argv[1..].to_vec(),
        cwd: cwd.to_string(),
    })
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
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

fn parse_service_name(args: &Value, act: &str) -> Result<String, (RootErrorCode, String)> {
    let invalid = |message: String| (RootErrorCode::InvalidInput, message);
    let obj = args
        .as_object()
        .ok_or_else(|| invalid(format!("Action 'services {act}' requires a JSON object of arguments.")))?;
    if let Some(key) = obj.keys().find(|key| *key != "name") {
        return Err(invalid(format!(
            "Action 'services {act}' does not accept argument '{key}'."
        )));
    }
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("Action 'services {act}' requires a 'name' string.")))?;
    if !is_valid_service_name(name) {
        return Err(invalid(format!(
            "Invalid service name '{}': use 1 to 64 letters, digits, dots, hyphens, underscores, or '@', starting with any of them but a dot or a hyphen.",
            name.escape_default()
        )));
    }
    Ok(name.to_string())
}

/// Refuses, before any ask, a service act on a service Base does not have.
fn check_service_is_there(act: &ResolvedAct, backend: &dyn Backend) -> Result<(), (RootErrorCode, String)> {
    match act {
        ResolvedAct::Service { name, .. } if !backend.service_exists(name) => Err((
            RootErrorCode::InvalidInput,
            format!("No service named '{name}' is enabled in {SERVICE_DIR}."),
        )),
        _ => Ok(()),
    }
}

/// The audit outcome of an act refused before its ask.
fn refused_before_ask(act: &RootAct, code: RootErrorCode, unsupported: &str) -> String {
    match act {
        RootAct::Action { thing, act, args }
            if code == RootErrorCode::PermissionDenied
                && thing == "services"
                && args
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| service_act_refusal(act, name).is_some()) =>
        {
            "refused:kept_up".to_string()
        }
        _ if code == RootErrorCode::PermissionDenied => unsupported.to_string(),
        _ => format!("error:{}", code.as_str()),
    }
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
    /// A Stop refused it at Fulcrum (`no` with the reason `stopped`).
    Stopped,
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
    caller: &CallerIdentity,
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
    let req = FulcrumAskRequest::ask_for(ask_id.clone(), caller, canonical_act.to_string());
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
            FulcrumAskReply::Ask {
                id,
                decision,
                act,
                reason,
            } => match decision {
                FulcrumAskDecision::No if reason.as_deref() == Some("stopped") => AskOutcome::Stopped,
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

/// Asks Fulcrum for `caller`'s act. The person's ask ends if Fulcrum is away
/// or goes away. A thread's ask waits through it: while the thread's caller
/// stays connected, the helper connects again every
/// [`FULCRUM_RETRY_INTERVAL`] and sends the ask again, which Fulcrum shows
/// afresh, with its half-second wait from the start (ADR 0054).
pub fn ask_fulcrum_waiting_for_thread(
    ask_once: &dyn Fn() -> AskOutcome,
    caller_closed: &dyn Fn() -> bool,
    caller: &CallerIdentity,
    mut on_retry: impl FnMut(&str),
) -> AskOutcome {
    loop {
        let outcome = ask_once();
        let AskOutcome::FulcrumUnavailable(detail) = &outcome else {
            return outcome;
        };
        if !matches!(caller, CallerIdentity::Thread { .. }) || is_protocol_refusal(detail) {
            return outcome;
        }
        on_retry(detail);
        let until = Instant::now() + FULCRUM_RETRY_INTERVAL;
        while Instant::now() < until {
            if caller_closed() {
                return AskOutcome::CallerDisconnected;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if caller_closed() {
            return AskOutcome::CallerDisconnected;
        }
    }
}

/// Whether Fulcrum answered the ask with an error of its own (it is there,
/// and said why it would not show the ask), as against being away.
fn is_protocol_refusal(detail: &str) -> bool {
    !(detail.starts_with("Fulcrum ask socket unavailable")
        || detail.starts_with("Fulcrum ask handshake failed")
        || detail.starts_with("Failed sending ask to Fulcrum")
        || detail.starts_with("Lost connection to Fulcrum while waiting"))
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
    /// Whether the peer process came from a login, a text console or SSH,
    /// by its login user ID: off the desktop.
    fn peer_logged_in(&self, socket: &UnixStream, pid: u32) -> io::Result<bool>;
    /// The person's account name, which the password prompt names.
    fn person_account(&self) -> String;
    /// Whether `password` is the person's, by `/etc/shadow`.
    fn person_password_matches(&self, password: &[u8]) -> bool;
    /// The wait after a wrong password.
    fn wrong_password_pause(&self);
    /// Whether `<cgroup-dir>/threads` exists on disk (thread cgroups active).
    fn threads_dir_exists(&self) -> bool;
    /// Lists read-only system snapshots as JSON.
    fn list_snapshots(&self) -> Result<Value, (RootErrorCode, String)>;
    /// Whether XBPS needs a repository index sync before installing.
    fn needs_xbps_index(&self) -> bool;
    /// Whether a service named `name` is enabled in [`SERVICE_DIR`].
    fn service_exists(&self, name: &str) -> bool;
    /// Consults Fulcrum's root-only ask socket once for `canonical_act`,
    /// marked as `caller`'s.
    fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, canonical_act: &str, caller: &CallerIdentity)
    -> AskOutcome;
    /// Executes one approved [`ResolvedAct`] as root, streaming output chunks
    /// directly via `on_output`. An explicit command ends when `caller_gone`
    /// says its caller went (a Stop); a software, power, or snapshot act
    /// finishes.
    fn run_resolved_act(
        &self,
        act: &ResolvedAct,
        caller_gone: &dyn Fn() -> bool,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<Value, (RootErrorCode, String)>;
    /// Records an audit event.
    fn record(&self, event: AuditEvent);
    /// How many threads' acts as root are under way, waiting on their asks
    /// or running: at most [`MAX_THREAD_ACTS`].
    fn thread_acts(&self) -> &AtomicUsize;
}

struct SystemBackend {
    thread_acts: AtomicUsize,
    person_account: String,
    cgroup_dir: PathBuf,
    lever_subtree: String,
    fulcrum_socket: PathBuf,
}

impl Backend for SystemBackend {
    fn peer_cgroup(&self, socket: &UnixStream, pid: u32) -> io::Result<CgroupCaller> {
        caller_for_peer_under(socket, pid, &self.lever_subtree)
    }

    fn peer_logged_in(&self, socket: &UnixStream, pid: u32) -> io::Result<bool> {
        crowbar_ipc::login::peer_login_uid(socket, pid).map(|uid| uid.is_some())
    }

    fn person_account(&self) -> String {
        self.person_account.clone()
    }

    fn person_password_matches(&self, password: &[u8]) -> bool {
        std::fs::read("/etc/shadow")
            .is_ok_and(|shadow| root_password::matches_shadow(&shadow, &self.person_account, password))
    }

    fn wrong_password_pause(&self) {
        std::thread::sleep(root_password::WRONG_PAUSE);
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

    fn service_exists(&self, name: &str) -> bool {
        is_valid_service_name(name) && Path::new(SERVICE_DIR).join(name).is_dir()
    }

    fn ask_fulcrum(
        &self,
        caller_closed: &dyn Fn() -> bool,
        canonical_act: &str,
        caller: &CallerIdentity,
    ) -> AskOutcome {
        ask_fulcrum_on_socket(&self.fulcrum_socket, caller_closed, canonical_act, caller)
    }

    fn run_resolved_act(
        &self,
        act: &ResolvedAct,
        caller_gone: &dyn Fn() -> bool,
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
            _ => run_root_act(act, caller_gone, on_output),
        }
    }

    fn thread_acts(&self) -> &AtomicUsize {
        &self.thread_acts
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

/// Runs a software, power, service, or explicit command act as root,
/// streaming its output. A service act is ended past
/// [`SERVICE_ACT_DEADLINE`].
fn run_root_act(
    act: &ResolvedAct,
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<Value, (RootErrorCode, String)> {
    run_root_act_within(act, caller_gone, on_output, act.deadline())
}

/// [`run_root_act`], ending the act's process group once it has run for
/// `deadline`.
fn run_root_act_within(
    act: &ResolvedAct,
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
    deadline: Option<Duration>,
) -> Result<Value, (RootErrorCode, String)> {
    let explicit = matches!(act, ResolvedAct::Command { .. });
    // What `sv` and an explicit command say when they fail may be on stdout
    // alone, and a caller in JSON mode never sees the output stream.
    let says_why_on_stdout = matches!(act, ResolvedAct::Command { .. } | ResolvedAct::Service { .. });
    let Some((program, args)) = act.command_spec() else {
        return Err((RootErrorCode::Internal, "This act runs no command.".into()));
    };
    let mut command = Command::new(&program);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if act.leads_own_group() {
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
    }
    match act {
        // An explicit command runs where it was asked to, with a plain root
        // environment: nothing of the root helper's own, or of the caller's.
        ResolvedAct::Command { cwd, .. } => {
            command
                .current_dir(cwd)
                .env_clear()
                .env("PATH", ROOT_COMMAND_ENV_PATH)
                .env("HOME", "/root")
                .env("LANG", "C.UTF-8");
        }
        _ => {
            command.env("LC_ALL", "C");
        }
    }
    // A caller gone since the last look (a Stop) starts nothing.
    if explicit && caller_gone() {
        return Err((
            RootErrorCode::Unavailable,
            format!("{program} did not start: its caller went (a Stop)."),
        ));
    }
    let mut child = command
        .spawn()
        .map_err(|e| (RootErrorCode::IoError, format!("Failed starting {program}: {e}")))?;
    let give_up_at = deadline.map(|d| Instant::now() + d);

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

    // The act's exit is waited on apart from its output: a program that
    // leaves a child holding its output open still ends, and the act lock
    // with it, once the rest of its output is read or the drain runs out.
    let mut stderr_scan = StderrScanner::default();
    let mut exited = None;
    let mut drain_until = None;
    let mut stopped = false;
    let mut timed_out = false;
    let mut readers_done = false;
    // The end of what it said on stdout, whole lines across reads.
    let mut stdout_tail = String::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok((stream, text)) => {
                if stream == OutputStream::Stderr {
                    stderr_scan.push(&text);
                } else if says_why_on_stdout {
                    stdout_tail.push_str(&text);
                    if stdout_tail.len() > MAX_STDERR_TAIL_BYTES {
                        let mut cut = stdout_tail.len() - MAX_STDERR_TAIL_BYTES;
                        while !stdout_tail.is_char_boundary(cut) {
                            cut += 1;
                        }
                        stdout_tail.drain(..cut);
                    }
                }
                on_output(stream, &text);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                // Its output is closed, but it may run on: keep watching for
                // its exit and for its caller going.
                readers_done = true;
                if exited.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if exited.is_none()
            && let Ok(Some(status)) = child.try_wait()
        {
            exited = Some(status);
            drain_until = Some(Instant::now() + OUTPUT_DRAIN_AFTER_EXIT);
        }
        if drain_until.is_some_and(|until| Instant::now() >= until) {
            break;
        }
        if explicit && !stopped && exited.is_none() && caller_gone() {
            // The child leads its own process group: it and all it began end.
            sys::kill_process_group(child.id());
            stopped = true;
        }
        if !timed_out && exited.is_none() && give_up_at.is_some_and(|at| Instant::now() >= at) {
            sys::kill_process_group(child.id());
            timed_out = true;
        }
    }
    // Readers still blocked when the drain ran out are left on purpose: a
    // process outside the group may hold the pipe for as long as it lives,
    // and joining them would hold the act lock with it.
    if readers_done {
        if let Some(h) = t_out {
            let _ = h.join();
        }
        if let Some(h) = t_err {
            let _ = h.join();
        }
    }
    let status = match exited {
        Some(status) => status,
        None => child
            .wait()
            .map_err(|e| (RootErrorCode::IoError, format!("Waiting for {program}: {e}")))?,
    };
    if stopped {
        return Err((
            RootErrorCode::Unavailable,
            format!("{program} was ended: its caller went (a Stop) before it finished."),
        ));
    }
    if timed_out {
        return Err((
            RootErrorCode::IoError,
            format!(
                "{program} did not finish within {} seconds, and its process group was ended; a process it began in a group of its own may still run. runit goes on bringing the service where it was told.",
                deadline.unwrap_or_default().as_secs()
            ),
        ));
    }
    let (stderr_failed, detail) = stderr_scan.finish();
    let last_stdout_line: String = stdout_tail
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(512)
        .collect();
    let detail = failure_detail(act, detail, &last_stdout_line);
    // XBPS can say it failed on stderr and still exit 0; another program's
    // stderr is its own business, and its exit status says how it went.
    let stderr_failed = stderr_failed && !matches!(act, ResolvedAct::Command { .. } | ResolvedAct::Service { .. });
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
        ResolvedAct::Service { verb, name } => {
            json!({ "action": verb.as_str(), "service": name, "exit_code": 0 })
        }
        ResolvedAct::SnapshotsCreate { .. } | ResolvedAct::SnapshotsRestore { .. } => {
            return Err((RootErrorCode::Internal, "This act runs no command.".into()));
        }
        ResolvedAct::Command { program, args, cwd } => {
            json!({ "command": std::iter::once(program).chain(args).collect::<Vec<_>>(), "cwd": cwd, "exit_code": 0 })
        }
    };
    Ok(result)
}

/// What a failed act's error says it said: `sv` says why on stdout, so for a
/// service act its last stdout line comes before what the service's `check`
/// program printed on stderr; for any other act stderr comes first, and its
/// last stdout line only when stderr is empty.
fn failure_detail<'a>(act: &ResolvedAct, stderr: &'a str, last_stdout_line: &'a str) -> &'a str {
    match act {
        ResolvedAct::Service { .. } if !last_stdout_line.is_empty() => last_stdout_line,
        _ if stderr.is_empty() => last_stdout_line,
        _ => stderr,
    }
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
        CgroupCaller::Other | CgroupCaller::UnderLever => {
            if !threads_dir_exists && let Some(tid) = parse_tag()? {
                return Ok(CallerIdentity::Thread {
                    thread_id: tid.to_string(),
                });
            }
            Ok(CallerIdentity::Person)
        }
    }
}

/// What the root helper knows of a caller beyond who it is, and how it takes
/// the person's password from it off the desktop.
pub struct CallerLink<'a> {
    /// Whether the caller came from a login, a text console or SSH.
    pub off_desktop: bool,
    /// Whether the caller is outside Lever's control group subtree
    /// altogether. Only such a caller is ever asked for the person's
    /// password: one inside it is the Agent's side, whatever it is
    /// attributed to.
    pub outside_lever: bool,
    /// Sends the caller [`RootReply::Password`] for this exact act, saying
    /// whether the last password was wrong, and takes its answer.
    pub take_password: &'a mut dyn FnMut(&str, bool) -> Taken,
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
    emit_output: &mut dyn FnMut(Option<OutputStream>, &str),
    link: &mut CallerLink,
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
                let resolved = match ResolvedAct::resolve(&other, &|| backend.needs_xbps_index())
                    .and_then(|resolved| check_service_is_there(&resolved, backend).map(|()| resolved))
                {
                    Ok(resolved) => resolved,
                    Err((code, message)) => {
                        let outcome = refused_before_ask(&other, code, "refused:mutating_or_unsupported");
                        return (RootReply::Error { code, message }, label, outcome);
                    }
                };
                execute_plan_behind_ask(
                    ResolvedPlan::Single(resolved),
                    &caller,
                    caller_closed,
                    backend,
                    emit_output,
                    link,
                )
            }
        },
        RootRequest::Batch { acts, .. } => {
            let label = format!("batch:{}", acts.len());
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
                match ResolvedAct::resolve(act, &needs_index)
                    .and_then(|r| check_service_is_there(&r, backend).map(|()| r))
                {
                    Ok(r) => resolved.push(r),
                    Err((code, message)) => {
                        let outcome = refused_before_ask(act, code, "refused:batch_unsupported_act");
                        return (RootReply::Error { code, message }, label, outcome);
                    }
                }
            }
            execute_plan_behind_ask(
                ResolvedPlan::Batch(resolved),
                &caller,
                caller_closed,
                backend,
                emit_output,
                link,
            )
        }
    }
}

/// How the word for an act came: Fulcrum's answer, or the person's password.
enum Word {
    Fulcrum(AskOutcome),
    Password(Taking),
}

/// Takes the person's password from the caller for `canonical`, checked
/// against `/etc/shadow`, a few tries at most.
fn take_password_word(canonical: &str, backend: &dyn Backend, link: &mut CallerLink) -> Taking {
    let take = &mut *link.take_password;
    root_password::take_word(
        &mut |wrong| take(canonical, wrong),
        &|password| backend.person_password_matches(password),
        &|| backend.wrong_password_pause(),
    )
}

/// The word for `canonical`. A thread's comes from Fulcrum alone, waiting
/// through its restart, and never from a password. The person's comes from
/// their password when they act from a login, a text console or SSH, and
/// from Fulcrum's ask on the desktop, or from their password when Fulcrum is
/// not there to ask (ADR 0054).
fn word_for(
    canonical: &str,
    op: &str,
    caller: &CallerIdentity,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    link: &mut CallerLink,
) -> Word {
    // A thread's act, and any act from inside Lever's subtree, never takes
    // a password.
    let person = matches!(caller, CallerIdentity::Person) && link.outside_lever;
    if person && link.off_desktop {
        return Word::Password(take_password_word(canonical, backend, link));
    }
    let ask_once = || backend.ask_fulcrum(caller_closed, canonical, caller);
    let on_retry = |detail: &str| {
        // Once a second at most, so a long wait leaves a trace and no flood.
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            *last = Some(Instant::now());
            println!(
                "ROOT_HELPER caller={} op={op} waiting=fulcrum detail={}",
                caller.audit_label(),
                sanitize_token(detail)
            );
        }
    };
    match ask_fulcrum_waiting_for_thread(&ask_once, caller_closed, caller, on_retry) {
        AskOutcome::FulcrumUnavailable(detail) if person && !is_protocol_refusal(&detail) => {
            Word::Password(take_password_word(canonical, backend, link))
        }
        outcome => Word::Fulcrum(outcome),
    }
}

fn execute_plan_behind_ask(
    plan: ResolvedPlan,
    caller: &CallerIdentity,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit_output: &mut dyn FnMut(Option<OutputStream>, &str),
    link: &mut CallerLink,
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
    let word = word_for(&canonical, &op, caller, caller_closed, backend, link);
    let taking = match &word {
        Word::Password(taking) => Some(*taking),
        Word::Fulcrum(_) => None,
    };
    let refusal = |code: RootErrorCode, message: &str, outcome: &str| {
        Some((
            RootReply::Error {
                code,
                message: message.into(),
            },
            outcome.to_string(),
        ))
    };
    let refused = match word {
        Word::Fulcrum(AskOutcome::Approved)
        | Word::Password(Taking {
            word: PasswordWord::Right,
            ..
        }) => None,
        Word::Password(taking) => {
            let (code, message) = match taking.word {
                PasswordWord::Wrong => (
                    RootErrorCode::PermissionDenied,
                    format!(
                        "Wrong password, {} times. Nothing ran.",
                        crowbar_ipc::root_helper::PASSWORD_TRIES
                    ),
                ),
                PasswordWord::Gone => (
                    RootErrorCode::Unavailable,
                    "Caller disconnected before giving the password; nothing ran.".to_string(),
                ),
                PasswordWord::TimedOut => (
                    RootErrorCode::Unavailable,
                    format!(
                        "No password came within {} minutes; nothing ran.",
                        root_password::PASSWORD_TIMEOUT.as_secs() / 60
                    ),
                ),
                PasswordWord::Malformed => (
                    RootErrorCode::InvalidInput,
                    "The caller answered with something other than a password frame; nothing ran.".to_string(),
                ),
                PasswordWord::Right => unreachable!("a right password runs the act"),
            };
            refusal(code, &message, &taking.outcome(false))
        }
        Word::Fulcrum(AskOutcome::Refused) => refusal(
            RootErrorCode::PermissionDenied,
            "Refused at Fulcrum's ask.",
            "refused:person_no",
        ),
        Word::Fulcrum(AskOutcome::Stopped) => refusal(
            RootErrorCode::PermissionDenied,
            "Stopped at Fulcrum's ask: the person stopped the Agent.",
            "refused:stopped",
        ),
        Word::Fulcrum(AskOutcome::CallerDisconnected) => refusal(
            RootErrorCode::Unavailable,
            "Caller disconnected before confirmation.",
            "cancelled:caller_disconnected",
        ),
        Word::Fulcrum(AskOutcome::MismatchedAct) => refusal(
            RootErrorCode::PermissionDenied,
            "Refused: Fulcrum's confirmation did not match the exact requested act.",
            "refused:act_mismatch",
        ),
        Word::Fulcrum(AskOutcome::FulcrumUnavailable(detail)) => refusal(
            RootErrorCode::Unavailable,
            &format!("Could not confirm act with Fulcrum: {detail}"),
            "refused:fulcrum_unavailable",
        ),
    };
    if let Some((reply, outcome)) = refused {
        return (reply, op, outcome);
    }
    let (reply, op, outcome) = run_approved_plan(plan, op, caller_closed, backend, emit_output);
    // The audit line says which word let it run, and the wrong passwords
    // before it, whether the act then went well or not.
    let outcome = match taking {
        Some(taking) if outcome == "ok" => taking.outcome(true),
        Some(taking) if taking.wrong > 0 => format!("{outcome}:password:wrong={}", taking.wrong),
        Some(_) => format!("{outcome}:password"),
        None => outcome,
    };
    (reply, op, outcome)
}

/// Carries out a plan the person said yes to, one act or batch at a time.
fn run_approved_plan(
    plan: ResolvedPlan,
    op: String,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit_output: &mut dyn FnMut(Option<OutputStream>, &str),
) -> (RootReply, String, String) {
    let _running = ACT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The caller learns the act no longer waits on the ask: Lever then keeps
    // it no more, so a restart never asks for it again.
    emit_output(None, "");
    // An act that waited for another to finish runs only if its caller is
    // still there, having been told it begins: one withdrawn meanwhile (a
    // Stop) was told nothing ran.
    if caller_closed() {
        return (
            RootReply::Error {
                code: RootErrorCode::Unavailable,
                message: "Caller disconnected before the act began; nothing ran.".into(),
            },
            op,
            "cancelled:caller_disconnected_before_run".to_string(),
        );
    }
    let mut emit_output = |stream: OutputStream, text: &str| emit_output(Some(stream), text);
    let emit_output: &mut dyn FnMut(OutputStream, &str) = &mut emit_output;
    match plan {
        ResolvedPlan::Single(act) => match backend.run_resolved_act(&act, caller_closed, emit_output) {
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
                // A Stop lets the act under way finish, and starts no more.
                if idx > 0 && caller_closed() {
                    return (
                        RootReply::Error {
                            code: RootErrorCode::Unavailable,
                            message: format!(
                                "Batch stopped before act {} of {total}: its caller went, and nothing more ran.",
                                idx + 1
                            ),
                        },
                        op,
                        format!("cancelled:batch_stopped_before_{}", idx + 1),
                    );
                }
                match backend.run_resolved_act(act, caller_closed, emit_output) {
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
    // Off the desktop: the caller came from a login, a text console or SSH.
    let off_desktop = match backend.peer_logged_in(&stream, cred.pid) {
        Ok(logged_in) => logged_in,
        Err(_) => {
            backend.record(AuditEvent {
                uid: cred.uid,
                pid: cred.pid,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:login_unreadable".to_string(),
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

    // Threads' acts may hold no more than half the connections, waiting on
    // their asks for as long as the person leaves the Agent's surface down:
    // the person's own asks always have room.
    let _thread_act = if matches!(caller, CallerIdentity::Thread { .. })
        && matches!(request, RootRequest::Act { .. } | RootRequest::Batch { .. })
    {
        match ThreadActSlot::take(backend.thread_acts()) {
            Some(slot) => Some(slot),
            None => {
                backend.record(AuditEvent {
                    uid: cred.uid,
                    pid: cred.pid,
                    caller: Some(caller),
                    op: "act".to_string(),
                    outcome: "refused:too_many_thread_acts".to_string(),
                });
                let reply = RootReply::Error {
                    code: RootErrorCode::Unavailable,
                    message: format!(
                        "{MAX_THREAD_ACTS} of the Agent's acts as root are under way already. Wait for the person's answers first."
                    ),
                };
                let _ = framed.write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
                return;
            }
        }
    } else {
        None
    };

    let caller_closed = || probe_stream.as_ref().is_some_and(FramedStream::is_peer_closed);
    // Output and the password prompt both go to the caller on this stream.
    let framed = RefCell::new(framed);
    let mut client_broken = false;
    let mut emit_output = |stream: Option<OutputStream>, text: &str| {
        if client_broken {
            return;
        }
        // `None` says the act begins; otherwise a chunk of its output.
        let frame = match stream {
            None => RootReply::Running,
            Some(_) if text.is_empty() => return,
            Some(stream) => RootReply::Output {
                stream,
                text: text.to_string(),
            },
        };
        if framed
            .borrow_mut()
            .write_frame_before(&frame, Instant::now() + REPLY_TIMEOUT)
            .is_err()
        {
            // Stop writing on the first error or timeout so a stalled caller
            // cannot corrupt subsequent framing or stall XBPS per 4 KiB chunk.
            client_broken = true;
        }
    };
    let account = backend.person_account();
    let mut take_password = |act: &str, wrong: bool| -> Taken {
        let mut framed = framed.borrow_mut();
        let ask = RootReply::Password {
            act: act.to_string(),
            account: account.clone(),
            wrong,
        };
        if framed.write_frame_before(&ask, Instant::now() + REPLY_TIMEOUT).is_err() {
            return Taken::Gone;
        }
        // The frame is read straight into a buffer zeroed when it drops, and
        // the password out of it into another: neither is ever logged.
        match framed.read_secret_frame_before(MAX_PASSWORD_FRAME, Instant::now() + root_password::PASSWORD_TIMEOUT) {
            Ok(frame) => password_from_frame(frame.as_bytes()).map_or(Taken::Malformed, Taken::Password),
            Err(FrameError::TimedOut) => Taken::TimedOut,
            Err(FrameError::TooLong { .. }) => Taken::Malformed,
            Err(FrameError::Io(e)) if e.kind() == io::ErrorKind::InvalidData => Taken::Malformed,
            Err(_) => Taken::Gone,
        }
    };
    let mut link = CallerLink {
        off_desktop,
        outside_lever: matches!(cgroup, CgroupCaller::Other),
        take_password: &mut take_password,
    };
    let (reply, op, outcome) = handle_request(
        request,
        caller.clone(),
        &caller_closed,
        backend,
        &mut emit_output,
        &mut link,
    );
    backend.record(AuditEvent {
        uid: cred.uid,
        pid: cred.pid,
        caller: Some(caller),
        op,
        outcome,
    });
    if !client_broken {
        let _ = framed
            .borrow_mut()
            .write_frame_before(&reply, Instant::now() + REPLY_TIMEOUT);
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

/// Most threads' acts as root under way at once: half the connections.
const MAX_THREAD_ACTS: usize = MAX_CONCURRENT_CONNECTIONS / 2;

/// One thread's act's place among [`MAX_THREAD_ACTS`], given back when it ends.
struct ThreadActSlot<'a>(&'a AtomicUsize);

impl<'a> ThreadActSlot<'a> {
    fn take(count: &'a AtomicUsize) -> Option<Self> {
        let mut cur = count.load(Ordering::Acquire);
        loop {
            if cur >= MAX_THREAD_ACTS {
                return None;
            }
            match count.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(count)),
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for ThreadActSlot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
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
        thread_acts: AtomicUsize::new(0),
        person_account: person.name.clone(),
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
        /// Who each ask to Fulcrum was marked as, in order.
        asked_as: Mutex<Vec<CallerIdentity>>,
        /// Each act's exact text as Fulcrum was asked it.
        asked_acts: Mutex<Vec<String>>,
        thread_acts: AtomicUsize,
        /// The services enabled in the stand-in's `/var/service`.
        services: Vec<&'static str>,
        /// Whether the caller came from a login: off the desktop.
        logged_in: bool,
        /// The person's password hash, as `/etc/shadow` would hold it.
        stored_hash: Vec<u8>,
        /// How many wrong passwords were paused after.
        password_pauses: AtomicUsize,
    }

    /// The person's password in these tests alone.
    const TEST_PASSWORD: &[u8] = b"test-only-pw";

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
                asked_as: Mutex::new(Vec::new()),
                asked_acts: Mutex::new(Vec::new()),
                thread_acts: AtomicUsize::new(0),
                services: crowbar_ipc::root_helper::KEPT_UP_SERVICES
                    .iter()
                    .map(|(name, _)| *name)
                    .chain(["crowbar-pipewire", "sshd", "dhcpcd"])
                    .collect(),
                logged_in: false,
                stored_hash: crate::crypt::hash(TEST_PASSWORD).unwrap(),
                password_pauses: AtomicUsize::new(0),
            }
        }

        fn asked_as(&self) -> Vec<CallerIdentity> {
            self.asked_as.lock().unwrap().clone()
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

        fn peer_logged_in(&self, _socket: &UnixStream, _pid: u32) -> io::Result<bool> {
            Ok(self.logged_in)
        }

        fn person_account(&self) -> String {
            "crowbar".into()
        }

        fn person_password_matches(&self, password: &[u8]) -> bool {
            crate::unlock::password_matches(password, Some(&self.stored_hash))
        }

        fn wrong_password_pause(&self) {
            self.password_pauses.fetch_add(1, Ordering::Relaxed);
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

        fn service_exists(&self, name: &str) -> bool {
            self.services.contains(&name)
        }

        fn ask_fulcrum(
            &self,
            caller_closed: &dyn Fn() -> bool,
            canonical_act: &str,
            caller: &CallerIdentity,
        ) -> AskOutcome {
            self.asked_as.lock().unwrap().push(caller.clone());
            self.asked_acts.lock().unwrap().push(canonical_act.to_string());
            if let Some(socket) = &self.fulcrum_socket {
                ask_fulcrum_on_socket(socket, caller_closed, canonical_act, caller)
            } else {
                self.ask_outcome.clone()
            }
        }

        fn run_resolved_act(
            &self,
            act: &ResolvedAct,
            _caller_gone: &dyn Fn() -> bool,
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

        fn thread_acts(&self) -> &AtomicUsize {
            &self.thread_acts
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
    fn refuses_root_actions_outside_this_slice_with_reasons_before_any_ask() {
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
                    act: "rollback".into(),
                    args: json!({"label": "before"}),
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
                        message.contains("does not carry out"),
                        "expected clear refusal reason, got: {message}"
                    );
                }
                other => panic!("expected PermissionDenied refusal, got {other:?}"),
            }
        }
        assert_eq!(backend.snapshots_calls.load(Ordering::Relaxed), 0);
        assert!(
            backend.asked_as().is_empty(),
            "nothing outside this slice reaches Fulcrum"
        );
        let events = backend.events();
        assert_eq!(events.len(), 3);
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
                    RootReply::Running => {}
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
            let FulcrumAskRequest::Ask {
                id,
                caller,
                thread,
                act,
                ..
            } = req
            else {
                panic!("expected ask request, got {req:?}");
            };
            assert_eq!(caller, "person");
            assert_eq!(thread, None);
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

        // 2. Lost Fulcrum connection (EOF after ask) -> runs nothing. Fulcrum
        // is gone, so the person's act takes their password instead, and a
        // caller that gives none runs nothing.
        let (sock_drop, fulcrum_drop) = spawn_mock_fulcrum(|framed, _req| {
            drop(framed);
        });
        let mut backend_drop = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend_drop.fulcrum_socket = Some(sock_drop.0.clone());
        let (outputs, reply) = exchange_stream(cred, PERSON_UID, &backend_drop, req.clone()).unwrap();
        fulcrum_drop.join().unwrap();
        assert!(outputs.is_empty());
        assert!(matches!(reply, RootReply::Password { .. }), "{reply:?}");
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
    fn a_confirmed_act_whose_caller_goes_while_it_waits_for_another_never_runs() {
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.ask_outcome = AskOutcome::Approved;
        backend.act_takes = Duration::from_millis(400);
        let backend = &backend;
        let cred = |pid| PeerCred {
            pid,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(move || {
                exchange_stream(cred(9201), PERSON_UID, backend, install_request("ripgrep", None)).unwrap()
            });
            while backend.executed().is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
            // The second is confirmed, waits for the first, and its caller
            // goes (as a Stop makes Lever's go) before the first ends.
            let (client_stream, server_stream) = UnixStream::pair().unwrap();
            let client = scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(3);
                let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
                framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
                framed
                    .write_frame_before(&install_request("jq", None), deadline)
                    .unwrap();
                std::thread::sleep(Duration::from_millis(100));
                drop(framed);
            });
            serve_connection(server_stream, cred(9202), PERSON_UID, backend);
            client.join().unwrap();
            assert!(matches!(first.join().unwrap().1, RootReply::Ok { .. }));
        });
        assert_eq!(backend.executed().len(), 1, "the withdrawn act ran");
        assert!(
            backend
                .events()
                .iter()
                .any(|e| e.outcome == "cancelled:caller_disconnected_before_run")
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

    fn thread_cred() -> PeerCred {
        PeerCred {
            pid: 7001,
            uid: PERSON_UID,
            gid: PERSON_UID,
        }
    }

    fn install_request(package: &str, tag: Option<&str>) -> RootRequest {
        RootRequest::Act {
            act: RootAct::Action {
                thing: "software".into(),
                act: "install".into(),
                args: json!({ "packages": [package] }),
            },
            thread_id: tag.map(str::to_string),
        }
    }

    /// Answers one ask on `listener` with yes, after checking it is marked
    /// as `thread`'s; returns the act it was shown.
    fn answer_yes_as_fulcrum(listener: &UnixListener, thread: &str) -> String {
        let (stream, _) = listener.accept().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
        let hello = framed.read_frame_bytes_before(deadline).unwrap();
        assert!(frames::states_version(&hello, PROTOCOL_VERSION));
        framed
            .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
            .unwrap();
        let req: FulcrumAskRequest = framed.read_frame_before(deadline).unwrap();
        let FulcrumAskRequest::Ask {
            id,
            caller,
            thread: asked_thread,
            act,
        } = req
        else {
            panic!("expected an ask, got {req:?}");
        };
        assert_eq!(caller, "thread");
        assert_eq!(asked_thread.as_deref(), Some(thread));
        framed
            .write_frame(&FulcrumAskReply::Ask {
                id,
                decision: FulcrumAskDecision::Yes,
                reason: None,
                act: act.clone(),
            })
            .unwrap();
        act
    }

    #[test]
    fn a_threads_act_reaches_fulcrum_as_that_threads_and_runs_on_yes() {
        // The control group names the thread; a disagreeing tag changes nothing.
        let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask {
                id,
                caller,
                thread,
                act,
            } = req
            else {
                panic!("expected ask, got {req:?}");
            };
            assert_eq!(caller, "thread");
            assert_eq!(thread.as_deref(), Some("t-0123456789ab"));
            assert!(act.contains("packages: ripgrep"), "{act}");
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act,
                })
                .unwrap();
        });
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        let (_, reply) = exchange_stream(
            thread_cred(),
            PERSON_UID,
            &backend,
            install_request("ripgrep", Some("t-ffffffffffff")),
        )
        .unwrap();
        fulcrum.join().unwrap();
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
        assert_eq!(backend.executed().len(), 1);
        let thread = CallerIdentity::Thread {
            thread_id: "t-0123456789ab".into(),
        };
        assert_eq!(backend.asked_as(), vec![thread.clone()]);
        assert_eq!(backend.events()[0].caller, Some(thread));

        // Lever's own leaf, calling on a thread's behalf, is attributed by its tag.
        let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, thread, act, .. } = req else {
                panic!("expected ask");
            };
            assert_eq!(thread.as_deref(), Some("t-aaaaaaaaaaaa"));
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::No,
                    reason: Some("refused".into()),
                    act,
                })
                .unwrap();
        });
        let mut lever = FakeBackend::new("0::/crowbar-lever/lever\n");
        lever.fulcrum_socket = Some(sock.0.clone());
        let (_, reply) = exchange_stream(
            thread_cred(),
            PERSON_UID,
            &lever,
            install_request("jq", Some("t-aaaaaaaaaaaa")),
        )
        .unwrap();
        fulcrum.join().unwrap();
        assert!(
            matches!(&reply, RootReply::Error { code: RootErrorCode::PermissionDenied, message } if message.contains("Refused")),
            "{reply:?}"
        );
        assert!(lever.executed().is_empty());
        assert_eq!(lever.events()[0].outcome, "refused:person_no");
    }

    /// Every frame a caller is sent for `req`, in order.
    fn frames_for(backend: &FakeBackend, req: RootRequest) -> Vec<RootReply> {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed.write_frame_before(&req, deadline).unwrap();
            let mut frames = Vec::new();
            while let Ok(frame) = framed.read_frame_before::<RootReply>(deadline) {
                frames.push(frame);
            }
            frames
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, backend);
        client.join().unwrap()
    }

    #[test]
    fn a_yes_says_the_act_runs_before_any_output_and_a_no_never_does() {
        let mut yes = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        yes.ask_outcome = AskOutcome::Approved;
        let frames = frames_for(&yes, install_request("ripgrep", None));
        assert_eq!(frames.first(), Some(&RootReply::Running), "{frames:?}");
        assert!(matches!(frames.get(1), Some(RootReply::Output { .. })), "{frames:?}");
        assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
        assert_eq!(frames.iter().filter(|f| **f == RootReply::Running).count(), 1);

        let no = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        let frames = frames_for(&no, install_request("ripgrep", None));
        assert!(!frames.contains(&RootReply::Running), "{frames:?}");
    }

    #[test]
    fn a_stop_at_fulcrum_is_told_apart_from_the_persons_no() {
        let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, act, .. } = req else {
                panic!("expected ask");
            };
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::No,
                    reason: Some("stopped".into()),
                    act,
                })
                .unwrap();
        });
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, install_request("jq", None)).unwrap();
        fulcrum.join().unwrap();
        assert!(
            matches!(&reply, RootReply::Error { code: RootErrorCode::PermissionDenied, message }
                if message.starts_with("Stopped at Fulcrum's ask")),
            "{reply:?}"
        );
        assert!(backend.executed().is_empty());
        assert_eq!(backend.events()[0].outcome, "refused:stopped");
    }

    #[test]
    fn a_threads_ask_waits_through_fulcrum_restarting_and_is_sent_again() {
        let sock = TempSocket::new("restart");
        let path = sock.0.clone();
        let fulcrum = std::thread::spawn(move || {
            // Fulcrum is not there when the thread asks. It comes up, takes the
            // ask, and goes away before the person answers.
            std::thread::sleep(Duration::from_millis(300));
            let listener = UnixListener::bind(&path).unwrap();
            {
                let (stream, _) = listener.accept().unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
                let _hello = framed.read_frame_bytes_before(deadline).unwrap();
                framed
                    .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                    .unwrap();
                let first: FulcrumAskRequest = framed.read_frame_before(deadline).unwrap();
                assert!(matches!(first, FulcrumAskRequest::Ask { .. }));
            }
            drop(listener);
            let _ = std::fs::remove_file(&path);
            // The new Fulcrum gets the same act again, as the same thread's.
            std::thread::sleep(Duration::from_millis(200));
            let listener = UnixListener::bind(&path).unwrap();
            answer_yes_as_fulcrum(&listener, "t-0123456789ab")
        });
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&install_request("ripgrep", None), deadline)
                .unwrap();
            loop {
                match framed.read_frame_before::<RootReply>(deadline).unwrap() {
                    RootReply::Output { .. } | RootReply::Running => {}
                    terminal => return terminal,
                }
            }
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, &backend);
        let reply = client.join().unwrap();
        let act = fulcrum.join().unwrap();
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
        assert!(act.contains("packages: ripgrep"));
        assert_eq!(backend.executed().len(), 1);
        assert!(backend.asked_as().len() >= 3, "asked while away, then twice more");
    }

    #[test]
    fn the_persons_ask_ends_when_fulcrum_is_away_and_a_threads_ends_when_its_caller_goes() {
        let sock = TempSocket::new("away");
        let mut person = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        person.fulcrum_socket = Some(sock.0.clone());
        // With Fulcrum away, the person's own act takes their password
        // instead; a caller with no terminal hangs up, and nothing runs.
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &person, install_request("jq", None)).unwrap();
        assert!(matches!(&reply, RootReply::Password { wrong: false, .. }), "{reply:?}");
        assert_eq!(person.asked_as(), vec![CallerIdentity::Person]);
        assert!(person.executed().is_empty());
        assert_eq!(person.events()[0].outcome, "cancelled:caller_disconnected_at_password");

        // A thread's ask waits for Fulcrum, never for a password, and ends
        // when the thread's caller goes (as a Stop makes it go).
        let mut thread = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        thread.fulcrum_socket = Some(sock.0.clone());
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&install_request("jq", None), deadline)
                .unwrap();
            std::thread::sleep(Duration::from_millis(600));
            drop(framed);
        });
        let started = Instant::now();
        serve_connection(server_stream, thread_cred(), PERSON_UID, &thread);
        client.join().unwrap();
        assert!(started.elapsed() >= Duration::from_millis(500));
        assert!(thread.executed().is_empty());
        assert_eq!(thread.events()[0].outcome, "cancelled:caller_disconnected");
    }

    /// What a caller answers when the root helper takes the password.
    enum Answer {
        Password(&'static [u8]),
        /// A frame that is not a password frame.
        Frame(&'static [u8]),
        HangUp,
    }

    /// Plays `crowbar` at a terminal: sends `req` as `cred`, answers each
    /// password prompt with the next of `answers`, and returns every frame
    /// the root helper sent it.
    fn at_terminal(backend: &FakeBackend, cred: PeerCred, req: RootRequest, answers: Vec<Answer>) -> Vec<RootReply> {
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed.write_frame_before(&req, deadline).unwrap();
            let mut answers = answers.into_iter();
            let mut frames = Vec::new();
            while let Ok(frame) = framed.read_frame_before::<RootReply>(deadline) {
                let prompt = matches!(frame, RootReply::Password { .. });
                frames.push(frame);
                if !prompt {
                    continue;
                }
                match answers.next() {
                    Some(Answer::Password(password)) => {
                        let frame = crowbar_ipc::root_helper::password_frame(password).unwrap();
                        framed.write_secret_frame_before(frame.as_bytes(), deadline).unwrap();
                    }
                    Some(Answer::Frame(bytes)) => framed.write_secret_frame_before(bytes, deadline).unwrap(),
                    Some(Answer::HangUp) | None => break,
                }
            }
            frames
        });
        serve_connection(server_stream, cred, PERSON_UID, backend);
        client.join().unwrap()
    }

    fn person_cred() -> PeerCred {
        PeerCred {
            pid: 7002,
            uid: PERSON_UID,
            gid: PERSON_UID,
        }
    }

    fn prompts(frames: &[RootReply]) -> Vec<bool> {
        frames
            .iter()
            .filter_map(|frame| match frame {
                RootReply::Password { wrong, .. } => Some(*wrong),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn off_the_desktop_the_persons_act_takes_their_password_and_raises_no_ask() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        // Fulcrum would say yes, were it asked: it must not be.
        backend.ask_outcome = AskOutcome::Approved;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(b"wrong-guess"), Answer::Password(TEST_PASSWORD)],
        );
        assert!(backend.asked_as().is_empty(), "no ask on the local display");
        assert_eq!(prompts(&frames), vec![false, true]);
        let RootReply::Password { act, account, .. } = &frames[0] else {
            panic!("{frames:?}");
        };
        assert_eq!(account, "crowbar");
        assert_eq!(
            act,
            "action: software install\npackages: tree\ncommand: /usr/bin/xbps-install -y -- tree"
        );
        assert_eq!(frames[2], RootReply::Running, "{frames:?}");
        assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
        assert_eq!(
            backend.executed(),
            vec![ResolvedAct::SoftwareInstall {
                packages: vec!["tree".into()],
                sync: false,
            }]
        );
        assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 1);
        assert_eq!(backend.events()[0].outcome, "ok:password:wrong=1");
    }

    #[test]
    fn an_act_that_fails_after_the_password_still_logs_the_password_and_the_wrong_tries() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        backend.fail_on_act = Some(0);
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(b"wrong-guess"), Answer::Password(TEST_PASSWORD)],
        );
        assert!(matches!(frames.last(), Some(RootReply::Error { .. })), "{frames:?}");
        assert_eq!(backend.executed().len(), 1);
        assert_eq!(backend.events()[0].outcome, "error:io-error:password:wrong=1");
    }

    #[test]
    fn three_wrong_passwords_refuse_the_act_and_nothing_runs() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![
                Answer::Password(b"guess-1"),
                Answer::Password(b"guess-2"),
                Answer::Password(b"guess-3"),
                Answer::Password(TEST_PASSWORD),
            ],
        );
        assert_eq!(prompts(&frames), vec![false, true, true], "three tries and no more");
        assert!(
            matches!(
                frames.last(),
                Some(RootReply::Error { code: RootErrorCode::PermissionDenied, message }) if message == "Wrong password, 3 times. Nothing ran."
            ),
            "{frames:?}"
        );
        assert!(backend.executed().is_empty());
        assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 3);
        assert_eq!(backend.events()[0].outcome, "refused:wrong_password");
    }

    #[test]
    fn a_caller_that_hangs_up_or_answers_with_no_password_frame_runs_nothing() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(b"guess-1"), Answer::HangUp],
        );
        assert_eq!(prompts(&frames), vec![false, true]);
        assert!(backend.executed().is_empty());
        assert_eq!(
            backend.events()[0].outcome,
            "cancelled:caller_disconnected_at_password:wrong=1",
            "a guess before a hang-up is counted"
        );

        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::HangUp],
        );
        assert_eq!(prompts(&frames), vec![false]);
        assert!(backend.executed().is_empty());
        assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 0);
        assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected_at_password");

        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Frame(br#"{"op":"password","password":"test-only-pw"}"#)],
        );
        assert!(
            matches!(
                frames.last(),
                Some(RootReply::Error {
                    code: RootErrorCode::InvalidInput,
                    ..
                })
            ),
            "{frames:?}"
        );
        assert!(backend.executed().is_empty());
        assert_eq!(backend.events()[0].outcome, "error:not_a_password_frame");
    }

    #[test]
    fn on_the_desktop_the_persons_act_raises_fulcrums_ask_and_takes_no_password() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(TEST_PASSWORD)],
        );
        assert!(prompts(&frames).is_empty(), "{frames:?}");
        assert_eq!(backend.asked_as(), vec![CallerIdentity::Person]);
        assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
        assert_eq!(backend.events()[0].outcome, "ok");

        // A no stays a no: it never turns into a password prompt.
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Refused;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(TEST_PASSWORD)],
        );
        assert!(prompts(&frames).is_empty(), "{frames:?}");
        assert!(backend.executed().is_empty());

        // Fulcrum there but refusing to show the ask is not Fulcrum away.
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::FulcrumUnavailable("No root-owned system font to draw the ask".into());
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(TEST_PASSWORD)],
        );
        assert!(prompts(&frames).is_empty(), "{frames:?}");
        assert!(backend.executed().is_empty());
    }

    #[test]
    fn with_fulcrum_away_the_persons_act_on_the_desktop_takes_their_password() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome =
            AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(TEST_PASSWORD)],
        );
        assert_eq!(backend.asked_as(), vec![CallerIdentity::Person]);
        assert_eq!(prompts(&frames), vec![false]);
        assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
        assert_eq!(backend.executed().len(), 1);
        assert_eq!(backend.events()[0].outcome, "ok:password");
    }

    #[test]
    fn a_threads_act_never_falls_back_to_a_password() {
        // Off the desktop, with Fulcrum away: the thread's ask waits for
        // Fulcrum and never asks for a password, whatever its caller answers.
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.logged_in = true;
        backend.ask_outcome =
            AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(&install_request("tree", None), deadline)
                .unwrap();
            let waited = framed.read_frame_before::<RootReply>(Instant::now() + Duration::from_millis(700));
            assert!(matches!(waited, Err(FrameError::TimedOut)), "{waited:?}");
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, &backend);
        client.join().unwrap();
        assert!(
            backend.asked_as().len() >= 2,
            "it asked Fulcrum again, and only Fulcrum"
        );
        assert!(
            backend
                .asked_as()
                .iter()
                .all(|caller| matches!(caller, CallerIdentity::Thread { .. }))
        );
        assert!(backend.executed().is_empty());
        assert_eq!(backend.password_pauses.load(Ordering::Relaxed), 0);
        assert_eq!(backend.events()[0].outcome, "cancelled:caller_disconnected");

        // Fulcrum's yes alone runs a thread's act, off the desktop too.
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.logged_in = true;
        backend.ask_outcome = AskOutcome::Approved;
        let frames = at_terminal(
            &backend,
            thread_cred(),
            install_request("tree", None),
            vec![Answer::Password(TEST_PASSWORD)],
        );
        assert!(prompts(&frames).is_empty(), "{frames:?}");
        assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
        assert_eq!(backend.events()[0].outcome, "ok");
    }

    #[test]
    fn a_caller_inside_levers_subtree_but_in_no_threads_group_never_takes_a_password() {
        // A group a thread made beside its own, and one whose name is no
        // thread's: attributed to the person for routing, as before, but
        // the Agent's side, so off the desktop and with Fulcrum away it
        // still never takes a password.
        for cgroup in [
            "0::/crowbar-lever/made-by-a-thread\n",
            "0::/crowbar-lever/threads/not.a.thread\n",
        ] {
            let mut backend = FakeBackend::new(cgroup);
            backend.logged_in = true;
            backend.ask_outcome =
                AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
            let frames = at_terminal(
                &backend,
                person_cred(),
                install_request("tree", None),
                vec![Answer::Password(TEST_PASSWORD)],
            );
            assert!(prompts(&frames).is_empty(), "{cgroup}: {frames:?}");
            assert_eq!(backend.asked_as(), vec![CallerIdentity::Person], "{cgroup}");
            assert!(backend.executed().is_empty(), "{cgroup}");
            assert!(
                matches!(
                    frames.last(),
                    Some(RootReply::Error {
                        code: RootErrorCode::Unavailable,
                        ..
                    })
                ),
                "{cgroup}: {frames:?}"
            );
        }
    }

    #[test]
    fn the_password_reaches_no_log_no_reply_and_not_fulcrum() {
        const MARKER: &[u8] = b"marker-pw-7f3a";
        let marker_hex: String = MARKER.iter().map(|b| format!("{b:02x}")).collect();
        let leaks = |backend: &FakeBackend, frames: &[RootReply]| {
            let mut seen = format!("{frames:?}{:?}", backend.events());
            for act in backend.asked_acts.lock().unwrap().iter() {
                seen.push_str(act);
            }
            for event in backend.events() {
                seen.push_str(&event.op);
                seen.push_str(&event.outcome);
            }
            seen.contains(std::str::from_utf8(MARKER).unwrap()) || seen.contains(&marker_hex)
        };

        // Wrong, then a frame that is no password frame, holding it as text.
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.logged_in = true;
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![
                Answer::Password(MARKER),
                Answer::Frame(br#"{"op":"password","password":"marker-pw-7f3a"}"#),
            ],
        );
        assert!(!frames.is_empty());
        assert!(!leaks(&backend, &frames), "{frames:?} {:?}", backend.events());

        // Fulcrum away, then the right password and a run: Fulcrum was asked
        // the act, and nothing of the password.
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.stored_hash = crate::crypt::hash(MARKER).unwrap();
        backend.ask_outcome =
            AskOutcome::FulcrumUnavailable("Fulcrum ask socket unavailable: No such file or directory".into());
        let frames = at_terminal(
            &backend,
            person_cred(),
            install_request("tree", None),
            vec![Answer::Password(b"wrong-guess"), Answer::Password(MARKER)],
        );
        assert!(matches!(frames.last(), Some(RootReply::Ok { .. })), "{frames:?}");
        assert!(!leaks(&backend, &frames), "{frames:?} {:?}", backend.events());
    }

    #[test]
    fn a_root_command_resolves_its_program_and_shows_each_argument_exactly() {
        let resolved = ResolvedAct::resolve(
            &RootAct::Command {
                argv: vec!["true".into(), "two words".into(), "it's".into(), "--flag=x".into()],
                cwd: "/".into(),
            },
            &|| false,
        )
        .unwrap();
        let ResolvedAct::Command { program, args, cwd } = &resolved else {
            panic!("expected a command, got {resolved:?}");
        };
        assert!(program.starts_with('/') && program.ends_with("/true"), "{program}");
        assert_eq!(args, &vec!["two words".to_string(), "it's".into(), "--flag=x".into()]);
        assert_eq!(cwd, "/");
        assert_eq!(
            ResolvedPlan::Single(resolved.clone()).canonical_act_text(),
            format!("command: {program} 'two words' 'it'\\''s' --flag=x\nin: /")
        );

        // A newline, tab, or backslash in a word cannot break or forge a line.
        let forged = ResolvedAct::resolve(
            &RootAct::Command {
                argv: vec![
                    "/usr/bin/true".into(),
                    "x\naction: software update".into(),
                    "a\tb\\n".into(),
                ],
                cwd: "/".into(),
            },
            &|| false,
        )
        .unwrap();
        let text = ResolvedPlan::Single(forged).canonical_act_text();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains("$'x\\naction: software update'"), "{text}");
        assert!(text.contains("$'a\\tb\\\\n'"), "{text}");
        assert!(!text.contains('\t'), "{text}");

        // An absolute program or directory an earlier step of a list makes
        // need not be there before the ask: the step fails if it is not.
        assert!(
            ResolvedAct::resolve(
                &RootAct::Command {
                    argv: vec!["/opt/tool-not-yet/bin/tool".into()],
                    cwd: "/opt/dir-not-yet".into(),
                },
                &|| false,
            )
            .is_ok()
        );
        let missing_dir = ResolvedAct::Command {
            program: "/usr/bin/true".into(),
            args: Vec::new(),
            cwd: "/no/such/dir-for-root-helper-test".into(),
        };
        assert!(run_root_act(&missing_dir, &|| false, &mut |_, _| {}).is_err());

        let bad = [
            (vec![], "/"),
            (vec!["bin/true".to_string()], "/"),
            (vec!["no-such-program-anywhere".to_string()], "/"),
            (vec!["/usr/bin/true".to_string()], "tmp"),
            (vec!["/usr/bin/true".to_string(), "a\0b".to_string()], "/"),
            (vec!["/usr/bin/true".to_string(); MAX_COMMAND_ARGS + 1], "/"),
        ];
        for (argv, cwd) in bad {
            let err = ResolvedAct::resolve(
                &RootAct::Command {
                    argv: argv.clone(),
                    cwd: cwd.into(),
                },
                &|| false,
            )
            .unwrap_err();
            assert_eq!(err.0, RootErrorCode::InvalidInput, "{argv:?} in {cwd}: {}", err.1);
        }
    }

    #[test]
    fn a_root_command_runs_in_its_directory_with_a_plain_environment_and_fails_on_its_exit_status() {
        let dir = std::env::temp_dir();
        let dir = dir.canonicalize().unwrap();
        let act = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "pwd; printf '%s' \"${CROWBAR_ROOT_HELPER_SOCKET:-none}\"".into(),
            ],
            cwd: dir.to_string_lossy().into_owned(),
        };
        let mut out = String::new();
        let result = run_root_act(&act, &|| false, &mut |_, text| out.push_str(text)).unwrap();
        assert_eq!(out, format!("{}\nnone", dir.display()));
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["cwd"], dir.to_string_lossy().as_ref());

        let failing = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo nope >&2; exit 3".into()],
            cwd: "/".into(),
        };
        let (code, message) = run_root_act(&failing, &|| false, &mut |_, _| {}).unwrap_err();
        assert_eq!(code, RootErrorCode::IoError);
        assert!(message.contains("nope"), "{message}");
        // A program's own stderr is no failure while it exits 0.
        let noisy = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo 'ERROR: only a word' >&2".into()],
            cwd: "/".into(),
        };
        assert!(run_root_act(&noisy, &|| false, &mut |_, _| {}).is_ok());
        // What a failing program says on stdout alone, as `sv` does on a
        // timeout, reaches the error a caller in JSON mode reads.
        let says_on_stdout = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "echo 'timeout: down: /var/service/x: 1s, normally up, want up'; exit 1".into(),
            ],
            cwd: "/".into(),
        };
        let (code, message) = run_root_act(&says_on_stdout, &|| false, &mut |_, _| {}).unwrap_err();
        assert_eq!(code, RootErrorCode::IoError);
        assert!(message.contains("timeout: down: /var/service/x"), "{message}");
    }

    /// A service act whose `sv` hangs, as on a service's own `check` program
    /// that never returns, is ended with its process group, so the act lock is
    /// never held for good (#587).
    #[test]
    fn an_act_past_its_deadline_is_ended_with_its_process_group() {
        // A service act has a deadline and leads its own group, so the
        // deadline reaches `sv` and the `check` program under it.
        let service = ResolvedAct::Service {
            verb: ServiceVerb::Start,
            name: "sshd".into(),
        };
        assert_eq!(service.deadline(), Some(SERVICE_ACT_DEADLINE));
        assert!(service.leads_own_group());
        for other in [ResolvedAct::SoftwareUpdate, ResolvedAct::PowerSleep] {
            assert_eq!(other.deadline(), None, "{other:?}");
        }

        // What the deadline does: the program and what it began in its group
        // both end.
        let dir = std::env::temp_dir().join(format!("cb-rh-deadline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("child.pid");
        let hung = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("sleep 30 & echo $! > {}; wait", pidfile.display())],
            cwd: "/".into(),
        };
        assert!(hung.leads_own_group());
        let started = Instant::now();
        let (code, message) =
            run_root_act_within(&hung, &|| false, &mut |_, _| {}, Some(Duration::from_millis(300))).unwrap_err();
        assert_eq!(code, RootErrorCode::IoError);
        assert!(message.contains("did not finish within"), "{message}");
        // The pidfile check below proves the group was ended; this bound only
        // says the act did not run on to the child's own end.
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        let child: u32 = std::fs::read_to_string(&pidfile)
            .expect("the shell wrote its background child's pid before the deadline")
            .trim()
            .parse()
            .expect("a pid");
        let gone = |pid: u32| {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
                stat.rsplit(')')
                    .next()
                    .is_some_and(|rest| rest.trim_start().starts_with('Z'))
            })
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while !gone(child) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(gone(child), "the background child {child} outlived the deadline");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_service_act_gives_svs_reason_before_its_check_programs_words() {
        let service = ResolvedAct::Service {
            verb: ServiceVerb::Stop,
            name: "sshd".into(),
        };
        let sv_said = "timeout: run: /var/service/sshd: (pid 9) 40s, want down";
        assert_eq!(failure_detail(&service, "not ready", sv_said), sv_said);
        assert_eq!(failure_detail(&service, "not ready", ""), "not ready");
        let command = ResolvedAct::Command {
            program: "/bin/true".into(),
            args: Vec::new(),
            cwd: "/".into(),
        };
        assert_eq!(failure_detail(&command, "nope", sv_said), "nope");
        assert_eq!(failure_detail(&command, "", sv_said), sv_said);
    }

    #[test]
    fn a_failing_commands_last_stdout_line_stays_whole_across_reads() {
        let act = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "printf 'timeout: '; sleep 0.1; echo 'down: /var/service/x: 1s, want up'; echo 'not ready' >&2; exit 1"
                    .into(),
            ],
            cwd: "/".into(),
        };
        let (_, message) = run_root_act(&act, &|| false, &mut |_, _| {}).unwrap_err();
        // An explicit command's own stderr comes first.
        assert!(message.contains("not ready"), "{message}");
        // Split across reads, the stdout line is still whole.
        let quiet = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "printf 'timeout: '; sleep 0.1; echo 'down: /var/service/x: 1s, want up'; exit 1".into(),
            ],
            cwd: "/".into(),
        };
        let (_, message) = run_root_act(&quiet, &|| false, &mut |_, _| {}).unwrap_err();
        assert!(message.contains("timeout: down: /var/service/x"), "{message}");
    }

    #[test]
    fn threads_acts_keep_room_for_the_persons_own() {
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.ask_outcome = AskOutcome::Approved;
        backend.thread_acts.store(MAX_THREAD_ACTS, Ordering::Release);
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, install_request("jq", None)).unwrap();
        assert!(
            matches!(&reply, RootReply::Error { code: RootErrorCode::Unavailable, message } if message.contains("under way already")),
            "{reply:?}"
        );
        assert!(backend.asked_as().is_empty(), "the thread's act reached Fulcrum");

        let mut person = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        person.ask_outcome = AskOutcome::Approved;
        person.thread_acts.store(MAX_THREAD_ACTS, Ordering::Release);
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &person, install_request("jq", None)).unwrap();
        assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
        assert_eq!(person.thread_acts.load(Ordering::Acquire), MAX_THREAD_ACTS);
    }

    #[test]
    fn a_stop_during_a_list_lets_the_act_under_way_finish_and_starts_no_more() {
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.ask_outcome = AskOutcome::Approved;
        backend.act_takes = Duration::from_millis(400);
        let (client_stream, server_stream) = UnixStream::pair().unwrap();
        let client = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(client_stream, MAX_REPLY_FRAME);
            framed.handshake_before(PROTOCOL_VERSION, deadline).unwrap();
            framed
                .write_frame_before(
                    &RootRequest::Batch {
                        acts: vec![
                            RootAct::Action {
                                thing: "software".into(),
                                act: "install".into(),
                                args: json!({ "packages": ["ripgrep"], "sync": false }),
                            },
                            RootAct::Action {
                                thing: "power".into(),
                                act: "restart".into(),
                                args: json!({}),
                            },
                        ],
                        thread_id: None,
                    },
                    deadline,
                )
                .unwrap();
            // The person stops the thread while the install runs: once it
            // has begun (the act lock is shared with other tests).
            while framed.read_frame_before::<RootReply>(deadline).unwrap() != RootReply::Running {}
            std::thread::sleep(Duration::from_millis(100));
            drop(framed);
        });
        serve_connection(server_stream, thread_cred(), PERSON_UID, &backend);
        client.join().unwrap();
        assert_eq!(
            backend.executed().len(),
            1,
            "a step after the Stop ran: {:?}",
            backend.executed()
        );
        assert_eq!(backend.events()[0].outcome, "cancelled:batch_stopped_before_2");
    }

    #[test]
    fn a_stop_ends_a_command_that_closed_its_output_and_runs_on() {
        let act = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "exec >&- 2>&-; sleep 30".into()],
            cwd: "/".into(),
        };
        let started = Instant::now();
        let gone_after = started + Duration::from_millis(300);
        let (code, message) = run_root_act(&act, &|| Instant::now() >= gone_after, &mut |_, _| {}).unwrap_err();
        assert_eq!(code, RootErrorCode::Unavailable);
        assert!(message.contains("ended"), "{message}");
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }

    #[test]
    fn a_command_that_leaves_a_child_holding_its_output_still_ends() {
        let act = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 30 & echo started".into()],
            cwd: "/".into(),
        };
        let started = Instant::now();
        let mut out = String::new();
        let result = run_root_act(&act, &|| false, &mut |_, text| out.push_str(text));
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(out, "started\n");
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }

    #[test]
    fn a_stop_ends_an_explicit_command_and_all_it_began() {
        let marker = std::env::temp_dir().join(format!("cb-rh-stop-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let act = ResolvedAct::Command {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("(sleep 2; touch {}) & sleep 30", marker.display())],
            cwd: "/".into(),
        };
        let started = Instant::now();
        let gone_after = started + Duration::from_millis(300);
        let result = run_root_act(&act, &|| Instant::now() >= gone_after, &mut |_, _| {});
        let (code, message) = result.unwrap_err();
        assert_eq!(code, RootErrorCode::Unavailable);
        assert!(message.contains("ended"), "{message}");
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!marker.exists(), "a child the command began went on after the Stop");
    }

    #[test]
    fn a_threads_list_of_a_command_and_an_action_names_the_act_that_failed() {
        let (sock, fulcrum) = spawn_mock_fulcrum(|mut framed, req| {
            let FulcrumAskRequest::Ask { id, act, thread, .. } = req else {
                panic!("expected ask");
            };
            assert_eq!(thread.as_deref(), Some("t-0123456789ab"));
            assert!(
                act.starts_with("batch (2 acts):\n1. command: /usr/bin/true\n   in: /\n2. action: software install"),
                "{act}"
            );
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act,
                })
                .unwrap();
        });
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        backend.fail_on_act = Some(1);
        let req = RootRequest::Batch {
            acts: vec![
                RootAct::Command {
                    argv: vec!["/usr/bin/true".into()],
                    cwd: "/".into(),
                },
                RootAct::Action {
                    thing: "software".into(),
                    act: "install".into(),
                    args: json!({ "packages": ["ripgrep"] }),
                },
            ],
            thread_id: None,
        };
        let (_, reply) = exchange_stream(thread_cred(), PERSON_UID, &backend, req).unwrap();
        fulcrum.join().unwrap();
        match reply {
            RootReply::Error { message, .. } => assert!(message.starts_with("Batch failed at act 2 of 2"), "{message}"),
            other => panic!("expected the list to stop, got {other:?}"),
        }
        assert_eq!(backend.executed().len(), 2);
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
                    let FulcrumAskRequest::Ask { id, caller, act, .. } = req else {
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
            Some(("/usr/bin/reboot".to_string(), Vec::new()))
        );
        assert_eq!(
            ResolvedAct::PowerOff.command_spec(),
            Some(("/usr/bin/poweroff".to_string(), Vec::new()))
        );
        assert_eq!(
            ResolvedAct::PowerSleep.command_spec(),
            Some(("/usr/bin/zzz".to_string(), Vec::new()))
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

    fn service_request(act: &str, args: Value) -> RootRequest {
        RootRequest::Act {
            act: RootAct::Action {
                thing: "services".into(),
                act: act.into(),
                args,
            },
            thread_id: None,
        }
    }

    /// A start, stop, or restart reaches Fulcrum as its exact act, `sv` and
    /// the service's path included, and runs only on a yes to those bytes
    /// (#587).
    #[test]
    fn a_service_act_runs_only_on_fulcrums_yes_to_its_exact_act() {
        let cred = PeerCred {
            pid: 9020,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        for (act, verb, effect) in [
            ("start", ServiceVerb::Start, "effect: runit starts the service"),
            (
                "stop",
                ServiceVerb::Stop,
                "effect: the service stops until it is started again or the machine restarts",
            ),
            (
                "restart",
                ServiceVerb::Restart,
                "effect: the service stops and starts again",
            ),
        ] {
            let expected_text = format!(
                "action: services {act}\nservice: crowbar-pipewire\n{effect}\ncommand: /usr/bin/sv {act} /var/service/crowbar-pipewire"
            );
            for decision in [FulcrumAskDecision::No, FulcrumAskDecision::Yes] {
                let expected = expected_text.clone();
                let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
                    let FulcrumAskRequest::Ask { id, caller, act, .. } = req else {
                        panic!("expected ask request, got {req:?}");
                    };
                    assert_eq!(caller, "person");
                    assert_eq!(act, expected);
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
                let req = service_request(act, json!({ "name": "crowbar-pipewire" }));
                let (_, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
                fulcrum.join().unwrap();
                if decision == FulcrumAskDecision::Yes {
                    assert!(matches!(reply, RootReply::Ok { .. }), "{act}: {reply:?}");
                    assert_eq!(
                        backend.executed(),
                        vec![ResolvedAct::Service {
                            verb,
                            name: "crowbar-pipewire".into()
                        }]
                    );
                } else {
                    assert!(
                        matches!(
                            reply,
                            RootReply::Error {
                                code: RootErrorCode::PermissionDenied,
                                ..
                            }
                        ),
                        "{act}: {reply:?}"
                    );
                    assert!(backend.executed().is_empty(), "{act}: a no must run nothing");
                }
            }
        }

        // A yes to another service's act is no yes to this one.
        let (sock, fulcrum) = spawn_mock_fulcrum(move |mut framed, req| {
            let FulcrumAskRequest::Ask { id, act, .. } = req else {
                panic!("expected ask request, got {req:?}");
            };
            framed
                .write_frame(&FulcrumAskReply::Ask {
                    id,
                    decision: FulcrumAskDecision::Yes,
                    reason: None,
                    act: act.replace("crowbar-pipewire", "sshd"),
                })
                .unwrap();
        });
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.fulcrum_socket = Some(sock.0.clone());
        let req = service_request("stop", json!({ "name": "crowbar-pipewire" }));
        let (_, reply) = exchange_stream(cred, PERSON_UID, &backend, req).unwrap();
        fulcrum.join().unwrap();
        assert!(
            matches!(
                reply,
                RootReply::Error {
                    code: RootErrorCode::PermissionDenied,
                    ..
                }
            ),
            "{reply:?}"
        );
        assert!(backend.executed().is_empty());
    }

    /// Stopping or restarting a service Base keeps up is refused with the
    /// reason before any ask, from the person, a thread, or a batch, and never
    /// runs. Starting one goes to the ask (#587).
    #[test]
    fn a_service_base_keeps_up_is_refused_before_the_ask_and_never_runs() {
        let person = PeerCred {
            pid: 9021,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        for cgroup in [
            "0::/user.slice/user-1003.slice\n",
            "0::/crowbar-lever/threads/t-0123456789ab\n",
        ] {
            let mut backend = FakeBackend::new(cgroup);
            backend.ask_outcome = AskOutcome::Approved;
            for (name, _) in crowbar_ipc::root_helper::KEPT_UP_SERVICES {
                for act in ["stop", "restart"] {
                    let reply = exchange_pair(
                        person,
                        PERSON_UID,
                        &backend,
                        service_request(act, json!({ "name": name })),
                    )
                    .unwrap();
                    let RootReply::Error { code, message } = reply else {
                        panic!("{act} {name} must be refused, got {reply:?}");
                    };
                    assert_eq!(code, RootErrorCode::PermissionDenied, "{act} {name}");
                    assert!(message.contains(&format!("Base keeps '{name}' up")), "{message}");
                }
            }
            let batch = RootRequest::Batch {
                acts: vec![
                    RootAct::Action {
                        thing: "services".into(),
                        act: "restart".into(),
                        args: json!({ "name": "crowbar-pipewire" }),
                    },
                    RootAct::Action {
                        thing: "services".into(),
                        act: "stop".into(),
                        args: json!({ "name": "crowbar-compositor" }),
                    },
                ],
                thread_id: None,
            };
            let reply = exchange_pair(person, PERSON_UID, &backend, batch).unwrap();
            assert!(
                matches!(
                    reply,
                    RootReply::Error {
                        code: RootErrorCode::PermissionDenied,
                        ..
                    }
                ),
                "{reply:?}"
            );
            assert!(backend.asked_as().is_empty(), "no refused act may reach Fulcrum");
            assert!(backend.executed().is_empty(), "no refused act may run");
            let events = backend.events();
            assert!(events.iter().any(|e| e.outcome == "refused:kept_up"), "{events:?}");

            // Starting one that is kept up still goes to the ask.
            let (_, reply) = exchange_stream(
                person,
                PERSON_UID,
                &backend,
                service_request("start", json!({ "name": "crowbar-lever" })),
            )
            .unwrap();
            assert!(matches!(reply, RootReply::Ok { .. }), "{reply:?}");
            assert_eq!(backend.asked_as().len(), 1);
            assert_eq!(
                backend.executed(),
                vec![ResolvedAct::Service {
                    verb: ServiceVerb::Start,
                    name: "crowbar-lever".into()
                }]
            );
        }
    }

    /// A thread's service act is asked for as that thread's, over the Agent's
    /// surface, and waits there like any other of its acts (#587).
    #[test]
    fn a_threads_service_act_is_asked_for_as_the_threads() {
        let mut backend = FakeBackend::new("0::/crowbar-lever/threads/t-0123456789ab\n");
        backend.ask_outcome = AskOutcome::Refused;
        let cred = PeerCred {
            pid: 9022,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        let reply = exchange_pair(
            cred,
            PERSON_UID,
            &backend,
            service_request("restart", json!({ "name": "sshd" })),
        )
        .unwrap();
        assert!(matches!(reply, RootReply::Error { .. }), "{reply:?}");
        assert_eq!(
            backend.asked_as(),
            vec![CallerIdentity::Thread {
                thread_id: "t-0123456789ab".into()
            }]
        );
        assert!(backend.executed().is_empty());
    }

    #[test]
    fn bad_or_missing_services_are_rejected_before_asking_fulcrum() {
        let mut backend = FakeBackend::new("0::/user.slice/user-1003.slice\n");
        backend.ask_outcome = AskOutcome::Approved;
        let cred = PeerCred {
            pid: 9023,
            uid: PERSON_UID,
            gid: PERSON_UID,
        };
        for (act, args) in [
            ("stop", json!({})),
            ("stop", json!({ "name": 7 })),
            ("stop", json!({ "name": "../sshd" })),
            ("stop", json!({ "name": "/var/service/sshd" })),
            ("stop", json!({ "name": "-r" })),
            ("start", json!({ "name": "sshd", "force": true })),
            ("restart", json!(["sshd"])),
            ("start", json!({ "name": "no-such-service" })),
        ] {
            let reply = exchange_pair(cred, PERSON_UID, &backend, service_request(act, args.clone())).unwrap();
            assert!(
                matches!(
                    reply,
                    RootReply::Error {
                        code: RootErrorCode::InvalidInput,
                        ..
                    }
                ),
                "{act} {args}: {reply:?}"
            );
        }
        assert!(backend.asked_as().is_empty());
        assert!(backend.executed().is_empty());
    }

    #[test]
    fn a_service_act_runs_sv_on_the_services_own_directory() {
        let act = ResolvedAct::Service {
            verb: ServiceVerb::Restart,
            name: "sshd".into(),
        };
        assert_eq!(
            act.command_spec(),
            Some((
                "/usr/bin/sv".to_string(),
                vec!["restart".to_string(), "/var/service/sshd".to_string()]
            ))
        );
        assert_eq!(act.audit_label(), "act:services.restart");
    }
}

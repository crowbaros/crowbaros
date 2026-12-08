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

mod acts;
mod exec;
mod fulcrum;
mod session;
#[cfg(test)]
mod tests;

use crate::root_password;
use crate::snapshots::{self, Change};
use crate::sys;
use acts::{ResolvedAct, SnapshotAct};
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_DIR, DEFAULT_LEVER_CGROUP_PATH, THREADS_DIR_NAME, caller_for_peer_under,
    cgroup_path_from_dir,
};
use crowbar_ipc::peer::peer_cred;
use crowbar_ipc::root_helper::{
    CallerIdentity, DEFAULT_SOCKET_PATH, OutputStream, RootErrorCode, SERVICE_DIR, is_valid_service_name,
    resolve_fulcrum_ask_socket_path,
};
use fulcrum::{AskOutcome, ask_fulcrum_on_socket};
use serde_json::{Value, json};
use std::io;
use std::ops::Deref;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const MAX_THREAD_ACTS: usize = MAX_CONCURRENT_CONNECTIONS / 2;
const MAX_BATCH_ACTS: usize = 32;
const MAX_FULCRUM_ACT_BYTES: usize = 128 * 1024;

/// Parsed CLI configuration for `crowbar-root-helper`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Config {
    socket: PathBuf,
    person_uid: u32,
    cgroup_dir: PathBuf,
    lever_subtree: String,
    fulcrum_socket: PathBuf,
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
fn parse_args(args: &[String]) -> Result<Config, String> {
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

/// One structured audit record written for every connection or request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AuditEvent {
    uid: u32,
    pid: u32,
    caller: Option<CallerIdentity>,
    op: String,
    outcome: String,
}

/// System operations the root helper delegates so tests can stand in cleanly.
trait Backend: Send + Sync {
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
            ResolvedAct::Snapshots(SnapshotAct::Create { label }) => {
                snapshots::change(Change::Create, label)?;
                Ok(json!({ "action": "create", "label": label }))
            }
            ResolvedAct::Snapshots(SnapshotAct::Restore { label }) => {
                snapshots::change(Change::Restore, label)?;
                Ok(json!({ "action": "restore", "label": label }))
            }
            _ => exec::run_root_act(act, caller_gone, on_output),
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

/// A bounded concurrency permit that decrements its counter when dropped.
struct AtomicSlot<C: Deref<Target = AtomicUsize>>(C);

impl<C: Deref<Target = AtomicUsize>> AtomicSlot<C> {
    fn try_acquire(counter: C, limit: usize) -> Option<Self> {
        let mut cur = counter.load(Ordering::Acquire);
        loop {
            if cur >= limit {
                return None;
            }
            match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(counter)),
                Err(next) => cur = next,
            }
        }
    }
}

impl<C: Deref<Target = AtomicUsize>> Drop for AtomicSlot<C> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// `crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH] [--fulcrum-socket PATH]`.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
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
        let Ok(cred) = peer_cred(&stream) else {
            backend.record(AuditEvent {
                uid: u32::MAX,
                pid: 0,
                caller: None,
                op: "connect".to_string(),
                outcome: "refused:peercred_failed".to_string(),
            });
            continue;
        };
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
        let Some(slot) = AtomicSlot::try_acquire(Arc::clone(&active), MAX_CONCURRENT_CONNECTIONS) else {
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
                session::serve_connection(stream, cred, person_uid, conn_backend.as_ref());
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

//! The root helper, `crowbar-root-helper`.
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
//! Read-only root queries (`snapshots list`, `system-copy applied`,
//! `system-files installed` and `status`) run with no ask.
//! For system-changing acts (`software install`, `software remove`,
//! `software update`, `power restart`, `power off`, `power sleep`,
//! `snapshots create`, `snapshots restore`, `services start`, `services stop`,
//! `services restart`, `services enable`, `services disable`, `diagnostics core`, `time-zone set`,
//! `system-files install`, `system-files remove`, an explicit root command of
//! `argv` and a working directory, and ordered lists of them, and `system-copy
//! apply`, `system-copy undo` and `software update-everything`, each by
//! itself), the helper
//! builds the exact act in the words its ask shows, sends it to
//! Fulcrum's root-only ask socket marked as the person's or as a thread's,
//! carries it out only on Fulcrum's matching `yes` (exact ID, and every word
//! of the act byte for byte), and streams any output
//! directly back to the caller. A list stops at the first act that fails,
//! and says which. An update goes on past a part that fails, and its answer
//! says how each part went.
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
//!
//! YOLO mode's record is a sudoers rule the root helper alone writes
//! ([`yolo`]). A link thread holds a connection open to Fulcrum's
//! ask socket and keeps Fulcrum and the record agreed ([`yolo_link`]). While
//! the record says YOLO mode is on, the person's own act that would take
//! their password takes none.
//!
//! One act takes no ask and no password: `time-zone set` from the person's own
//! program on the desktop. From anything inside Lever's control groups or the
//! buses' it raises Fulcrum's ask, and from a login it takes the password, as any act
//! does.

mod acts;
mod clean_up;
mod exec;
mod files;
mod fulcrum;
mod installed;
mod plan;
mod private_store;
mod quote;
mod services;
mod session;
mod system_files;
#[cfg(test)]
mod tests;
mod update;
mod yolo;
mod yolo_link;

use crate::boot_kernel;
use crate::restart;
use crate::root_password;
use crate::snapshots;
use crate::sys;
use acts::{ResolvedAct, ServiceAct, SoftwareAct, XBPS_INSTALL};
use clean_up::{CleanUp, Leftovers, Tools};
use crowbar_ipc::cgroup::{
    CgroupCaller, DEFAULT_LEVER_CGROUP_DIR, DEFAULT_LEVER_CGROUP_PATH, THREADS_DIR_NAME, caller_for_peer_under,
    cgroup_path_from_dir,
};
use crowbar_ipc::peer::peer_cred;
use crowbar_ipc::root_helper::{
    AskAct, CORES_DIR, CallerIdentity, CleanedUp, DEFAULT_FULCRUM_ASK_SOCKET, DEFAULT_SOCKET_PATH, MAX_BATCH_ACTS,
    OutputStream, RestartReason, RootErrorCode, SnapshotInventory, core_program,
};
use crowbar_ipc::time_zone;
use files::Files;
use fulcrum::{AskOutcome, ask_fulcrum_on_socket};
use installed::Installed;
use serde::Serialize;
use serde_json::Value;
use services::Services;
use std::collections::BTreeSet;
use std::io;
use std::ops::Deref;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use system_files::SystemFiles;
pub(crate) use system_files::is_beside;
use yolo::YoloRecord;
use yolo_link::YoloLink;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const MAX_THREAD_ACTS: usize = MAX_CONCURRENT_CONNECTIONS / 2;
const MAX_FULCRUM_ACT_BYTES: usize = 128 * 1024;
/// The longest frame Fulcrum's ask socket takes: an ask, its act written as
/// JSON, must fit.
const MAX_FULCRUM_FRAME: usize = 256 * 1024;
/// YOLO mode's record: the sudoers rule the root helper writes.
const DEFAULT_YOLO_RULE: &str = "/etc/sudoers.d/90-crowbaros-yolo";
const YOLO_LINK_RETRY: Duration = Duration::from_secs(1);

type Failure = (RootErrorCode, String);

fn result_value(result: &impl Serialize) -> Result<Value, Failure> {
    serde_json::to_value(result).map_err(|e| {
        (
            RootErrorCode::Internal,
            format!("The act's result could not be written: {e}"),
        )
    })
}

/// Parsed CLI configuration for `crowbar-root-helper`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Config {
    socket: PathBuf,
    person_uid: u32,
    cgroup_dir: PathBuf,
    lever_subtree: String,
    fulcrum_socket: PathBuf,
    yolo_rule: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            socket: PathBuf::from(DEFAULT_SOCKET_PATH),
            person_uid: crate::PERSON_UID,
            cgroup_dir: PathBuf::from(DEFAULT_LEVER_CGROUP_DIR),
            lever_subtree: DEFAULT_LEVER_CGROUP_PATH.to_string(),
            fulcrum_socket: PathBuf::from(DEFAULT_FULCRUM_ASK_SOCKET),
            yolo_rule: PathBuf::from(DEFAULT_YOLO_RULE),
        }
    }
}

/// Parses optional `--socket`, `--person-uid`, `--cgroup-dir`,
/// `--fulcrum-socket`, and `--yolo-rule` flags.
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
            "--yolo-rule" => {
                let val = next(&mut i)?;
                if val.is_empty() || Path::new(val).file_name().is_none() {
                    return Err("--yolo-rule must name a file".into());
                }
                cfg.yolo_rule = PathBuf::from(val);
            }
            other => {
                return Err(format!(
                    "unknown argument '{other}'; usage: crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH] [--fulcrum-socket PATH] [--yolo-rule PATH]"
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
    /// Whether YOLO mode's record says it is on now.
    fn yolo_on(&self) -> bool;
    /// Whether `<cgroup-dir>/threads` exists on disk (thread cgroups active).
    fn threads_dir_exists(&self) -> bool;
    /// Lists read-only system snapshots.
    fn list_snapshots(&self) -> Result<SnapshotInventory, (RootErrorCode, String)>;
    /// Whether XBPS needs a repository index sync before installing.
    fn needs_xbps_index(&self) -> bool;
    /// Whether the person has put the `xbps` package on hold.
    fn xbps_on_hold(&self) -> bool;
    fn installed(&self) -> Result<Installed, String>;
    /// Why `verb` cannot be carried out on the service named `name` as the
    /// services are now.
    fn check_service(&self, verb: ServiceAct, name: &str) -> Result<(), String>;
    /// The size of the core named `name` in [`CORES_DIR`], or `None` when
    /// there is no such core.
    fn core_bytes(&self, name: &str) -> Option<u64>;
    /// Whether the system has a time zone named `name`.
    fn time_zone_exists(&self, name: &str) -> bool;
    /// The person's home, where their copy of a core goes.
    fn person_home(&self) -> PathBuf;
    /// Consults Fulcrum's root-only ask socket once for `act`, marked as
    /// `caller`'s.
    fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, act: &AskAct, caller: &CallerIdentity) -> AskOutcome;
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
    /// The files `system-copy apply` and `system-copy undo` change, and the
    /// records of both.
    fn files(&self) -> &Files;
    fn system_files(&self) -> &SystemFiles;
    fn restore_waits(&self) -> bool;
    fn update_snapshots(&self) -> Result<Vec<String>, Failure>;
    fn snapshot_for_update(
        &self,
        label: &str,
        then_removes: &[String],
        made: &mut dyn FnMut(&str),
    ) -> Result<snapshots::Pruned, Failure>;
    fn leftovers(&self, keep: &BTreeSet<String>, asked: Option<&Leftovers>) -> Leftovers;
    fn clear_leftovers(&self, goes: &Leftovers, on_output: &mut dyn FnMut(OutputStream, &str)) -> CleanedUp;
    fn restart_reasons(&self) -> Vec<RestartReason>;
    fn unix_now(&self) -> u64;
    /// Records an audit event.
    fn record(&self, event: AuditEvent);
    /// How many threads' acts as root are under way, waiting on their asks
    /// or running: at most [`MAX_THREAD_ACTS`].
    fn thread_acts(&self) -> &AtomicUsize;
}

struct SystemBackend {
    thread_acts: AtomicUsize,
    person: sys::Account,
    person_account: String,
    cgroup_dir: PathBuf,
    lever_subtree: String,
    fulcrum_socket: PathBuf,
    yolo: Arc<YoloRecord>,
    files: Files,
    services: Services,
    system_files: SystemFiles,
}

struct SystemTools {
    root: PathBuf,
}

const XBPS_FOUND_NOTHING: i32 = 2;

fn printed(program: &str, output: io::Result<Output>) -> Result<Option<String>, String> {
    let output = output.map_err(|e| format!("{program} did not start: {e}"))?;
    if output.status.success() {
        return Ok(Some(String::from_utf8_lossy(&output.stdout).into_owned()));
    }
    let said = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(XBPS_FOUND_NOTHING) && said.trim().is_empty() {
        return Ok(None);
    }
    Err(format!("{program} ({}): {}", output.status, said.trim()))
}

impl SystemTools {
    fn in_root(&self, mut command: Command, args: &[&str]) -> io::Result<Output> {
        command
            .arg("-r")
            .arg(&self.root)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
    }
}

impl Tools for SystemTools {
    fn query(&self, args: &[&str]) -> Result<Option<String>, String> {
        printed("xbps-query", self.in_root(Command::new("/usr/bin/xbps-query"), args))
    }

    fn would_remove(&self, packages: &[&str]) -> Result<String, String> {
        let args = [&["-n", "--"], packages].concat();
        let printed = printed("xbps-remove", self.in_root(Command::new("/usr/bin/xbps-remove"), &args))?;
        printed.ok_or_else(|| "xbps-remove found none of them".to_string())
    }

    fn would_install(&self, packages: &[&str]) -> Result<String, String> {
        let root = self.root.to_string_lossy();
        let args = [&["-r", &*root, "-n", "--"], packages].concat();
        let mut rows = String::new();
        self.run(
            XBPS_INSTALL,
            args.into_iter().map(str::to_string).collect(),
            &mut |stream, text| {
                if stream == OutputStream::Stdout {
                    rows.push_str(text);
                }
            },
        )?;
        Ok(rows)
    }

    fn run(
        &self,
        program: &str,
        args: Vec<String>,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<(), String> {
        let act = ResolvedAct::Command {
            program: program.into(),
            args,
            cwd: "/".into(),
        };
        exec::run_root_act(&act, &|| false, on_output)
            .map(drop)
            .map_err(|(_, message)| message)
    }
}

impl SystemBackend {
    fn clean_up<T>(&self, act: impl FnOnce(CleanUp<'_>) -> T) -> T {
        let root = Path::new("/");
        act(CleanUp {
            root,
            tools: &SystemTools { root: root.into() },
        })
    }
}

fn xbps_query(args: &[&str]) -> Option<String> {
    let out = Command::new("/usr/bin/xbps-query")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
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

    fn yolo_on(&self) -> bool {
        self.yolo.is_on(yolo::unix_now())
    }

    fn threads_dir_exists(&self) -> bool {
        self.cgroup_dir.join(THREADS_DIR_NAME).is_dir()
    }

    fn list_snapshots(&self) -> Result<SnapshotInventory, (RootErrorCode, String)> {
        snapshots::list_inventory()
    }

    fn needs_xbps_index(&self) -> bool {
        xbps_query(&["-L"]).is_some_and(|repositories| {
            repositories
                .lines()
                .any(|line| line.split_whitespace().next() == Some("-1"))
        })
    }

    fn xbps_on_hold(&self) -> bool {
        xbps_query(&["-p", "hold", "xbps"]).is_some_and(|hold| hold.trim() == "yes")
    }

    fn installed(&self) -> Result<Installed, String> {
        Installed::read(&SystemTools { root: "/".into() })
    }

    fn check_service(&self, verb: ServiceAct, name: &str) -> Result<(), String> {
        self.services.check(verb, name)
    }

    fn core_bytes(&self, name: &str) -> Option<u64> {
        core_program(name)?;
        std::fs::symlink_metadata(Path::new(CORES_DIR).join(name))
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map(|meta| meta.len())
    }

    fn time_zone_exists(&self, name: &str) -> bool {
        time_zone::read_zone(Path::new(time_zone::ZONEINFO_DIR), name).is_some()
    }

    fn person_home(&self) -> PathBuf {
        self.person.dir.clone()
    }

    fn ask_fulcrum(&self, caller_closed: &dyn Fn() -> bool, act: &AskAct, caller: &CallerIdentity) -> AskOutcome {
        ask_fulcrum_on_socket(&self.fulcrum_socket, caller_closed, act, caller)
    }

    fn run_resolved_act(
        &self,
        act: &ResolvedAct,
        caller_gone: &dyn Fn() -> bool,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<Value, (RootErrorCode, String)> {
        match act {
            ResolvedAct::Snapshots(change) => {
                snapshots::change(change.change(), change.label())?;
                result_value(&change.result())
            }
            ResolvedAct::Core(core) => exec::copy_core(core, Path::new(CORES_DIR), &|command| {
                sys::run_as_alone(command, &self.person)
            }),
            ResolvedAct::TimeZone(zone) => exec::set_time_zone(zone, Path::new(time_zone::LOCALTIME)),
            ResolvedAct::Service {
                verb: ServiceAct::Enable,
                name,
            } => self
                .services
                .turn_on(name, || exec::run_root_act(act, caller_gone, on_output)),
            ResolvedAct::Service {
                verb: ServiceAct::Disable,
                name,
            } => self.services.turn_off(
                name,
                || exec::run_root_act(act, caller_gone, on_output),
                || exec::ran_result(act),
            ),
            ResolvedAct::Software(software) => {
                let ran = match software {
                    SoftwareAct::Install { .. } => {
                        let tools = SystemTools { root: "/".into() };
                        exec::run_install(act, &act.commands(), &tools, on_output)
                    }
                    _ => exec::run_root_act(act, caller_gone, on_output),
                };
                let held_fails = matches!(software, SoftwareAct::Update { .. });
                let boot = boot_kernel::after_packages(Path::new("/"), held_fails, &mut |text| {
                    on_output(OutputStream::Stdout, text);
                });
                exec::with_boot_check(ran, boot)
            }
            ResolvedAct::SystemFiles(act) => {
                let mut said = |text: String| on_output(OutputStream::Stdout, &format!("{text}\n"));
                result_value(&self.system_files.run(act, &mut said)?)
            }
            _ => exec::run_root_act(act, caller_gone, on_output),
        }
    }

    fn thread_acts(&self) -> &AtomicUsize {
        &self.thread_acts
    }

    fn files(&self) -> &Files {
        &self.files
    }

    fn system_files(&self) -> &SystemFiles {
        &self.system_files
    }

    fn restore_waits(&self) -> bool {
        snapshots::restore_waits()
    }

    fn update_snapshots(&self) -> Result<Vec<String>, Failure> {
        snapshots::of_updates()
    }

    fn snapshot_for_update(
        &self,
        label: &str,
        then_removes: &[String],
        made: &mut dyn FnMut(&str),
    ) -> Result<snapshots::Pruned, Failure> {
        snapshots::make_for_update(label, then_removes, made)
    }

    fn leftovers(&self, keep: &BTreeSet<String>, asked: Option<&Leftovers>) -> Leftovers {
        self.clean_up(|clean_up| clean_up.leftovers(keep, asked))
    }

    fn clear_leftovers(&self, goes: &Leftovers, on_output: &mut dyn FnMut(OutputStream, &str)) -> CleanedUp {
        self.clean_up(|clean_up| clean_up.clear(goes, on_output))
    }

    fn restart_reasons(&self) -> Vec<RestartReason> {
        restart::reasons(Path::new("/"))
    }

    fn unix_now(&self) -> u64 {
        yolo::unix_now()
    }

    fn record(&self, event: AuditEvent) {
        let caller = event
            .caller
            .as_ref()
            .map_or_else(|| "none".to_string(), CallerIdentity::audit_label);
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

fn log_yolo(line: &str) {
    println!("ROOT_HELPER caller=none {line}");
}

/// Starts the thread that keeps YOLO mode's link to Fulcrum for as long as
/// the root helper runs.
fn start_yolo_link(fulcrum_socket: PathBuf, record: Arc<YoloRecord>) -> Result<(), String> {
    let link = YoloLink {
        fulcrum_socket,
        record,
        now: Box::new(yolo::unix_now),
        poll: YOLO_LINK_RETRY,
        retry: YOLO_LINK_RETRY,
        log: Box::new(log_yolo),
    };
    static NEVER: AtomicBool = AtomicBool::new(false);
    std::thread::Builder::new()
        .name("root-helper-yolo".into())
        .spawn(move || link.keep(&NEVER))
        .map(drop)
        .map_err(|err| format!("could not start YOLO mode's link to Fulcrum: {err}"))
}

pub(crate) fn program_in_place(name: &str, program: &str) -> Result<std::fs::Metadata, String> {
    SystemFiles::of_the_system(crate::PERSON_UID).program_in_place(name, program)
}

/// `crowbar-root-helper [--socket PATH] [--person-uid UID] [--cgroup-dir PATH] [--fulcrum-socket PATH] [--yolo-rule PATH]`.
pub(crate) fn main(args: &[String]) -> Result<(), String> {
    let cfg = parse_args(args)?;
    let person = sys::require(
        sys::account_by_uid(cfg.person_uid),
        &format!("for person UID {}", cfg.person_uid),
    )?;
    let files = Files::of_the_system();
    files.recover();
    let system_files = SystemFiles::of_the_system(cfg.person_uid);
    system_files.recover();
    let listener = sys::listen_as(&cfg.socket, sys::uid(), person.gid).map_err(|e| e.to_string())?;
    let yolo = Arc::new(YoloRecord::new(
        cfg.yolo_rule.clone(),
        person.name.clone(),
        (0, 0),
        Box::new(yolo::visudo_check),
        Box::new(log_yolo),
    ));
    start_yolo_link(cfg.fulcrum_socket.clone(), Arc::clone(&yolo))?;
    let backend: Arc<dyn Backend> = Arc::new(SystemBackend {
        thread_acts: AtomicUsize::new(0),
        person: person.clone(),
        person_account: person.name.clone(),
        cgroup_dir: cfg.cgroup_dir,
        lever_subtree: cfg.lever_subtree,
        fulcrum_socket: cfg.fulcrum_socket.clone(),
        yolo,
        files,
        services: Services::of_the_system(),
        system_files,
    });
    let active = Arc::new(AtomicUsize::new(0));
    println!(
        "ROOT_HELPER listening socket={} person_uid={} fulcrum_socket={} yolo_rule={}",
        cfg.socket.display(),
        cfg.person_uid,
        cfg.fulcrum_socket.display(),
        cfg.yolo_rule.display()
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

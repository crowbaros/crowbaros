use super::acts::{CoreAct, ResolvedAct, SoftwareAct, XBPS_PKGDB, refuse_while_a_restore_waits};
use super::clean_up::Tools;
use super::installed::Installed;
use super::plan::ResolvedPlan;
use super::update::TakeTurn;
use super::{Backend, Failure, result_value};
use crate::sys;
use crowbar_ipc::root_helper::{
    CoreCopy, OutputStream, PowerActResult, RootAction, RootErrorCode, RootReply, ServiceActResult, SoftwareResult,
    SoftwareUpdateResult, TimeZoneChange, batch_failure, refusal_of_an_install,
};
use crowbar_ipc::time_zone::ZONEINFO_DIR;
use serde_json::{Value, json};
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const MAX_STDERR_TAIL_BYTES: usize = 4096;
/// How long the rest of an act's output is read once its program has exited.
const OUTPUT_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);
/// How long a core's copy may run, all its steps together, before what it
/// began is ended: the person's own programs could stop a step, and the copy
/// holds the act lock.
pub(super) const CORE_COPY_DEADLINE: Duration = Duration::from_secs(120);
/// How long clearing a copy's part after it failed may take.
const CORE_PART_CLEAR_DEADLINE: Duration = Duration::from_secs(5);
/// The `PATH` an explicit root command runs with.
const ROOT_COMMAND_ENV_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// How `xbps-install` exits when no repository it can read has a package it was
/// given by name, or when a repository's archive is missing.
const XBPS_FOUND_NO_PACKAGE: i32 = 2;
/// What follows XBPS's own refusal to update anything before a held `xbps`.
const XBPS_ON_HOLD: &str = "\nXBPS has an update and was on hold when this update was asked for, so nothing was updated. If it still is, release it with `sudo xbps-pkgdb -m unhold xbps`, then update again.";

/// Held for the whole of one confirmed act or batch, so two callers' package
/// transactions never meet on XBPS's package database lock, the machine never
/// restarts, powers off, or sleeps partway through one, and no other act runs
/// between two acts of a batch the person said yes to as one.
static ACT_LOCK: Mutex<()> = Mutex::new(());

pub(super) fn hold_acts() -> MutexGuard<'static, ()> {
    ACT_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Incrementally decodes UTF-8 byte chunks without splitting multi-byte
/// characters across arbitrary pipe read boundaries.
#[derive(Default)]
pub(super) struct Utf8ChunkDecoder {
    pending: Vec<u8>,
}

impl Utf8ChunkDecoder {
    pub(super) fn push(&mut self, bytes: &[u8]) -> String {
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
                            self.pending.drain(..valid_up_to);
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn finish(&mut self) -> String {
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
pub(super) struct StderrScanner {
    line_buf: String,
    failed: bool,
    tail: String,
}

impl StderrScanner {
    fn is_error_line(line: &str) -> bool {
        let is_there = line.starts_with("ERROR: Package ") && line.ends_with(" already installed.");
        !is_there && line.starts_with("ERROR:") || line.contains("failed to fetch")
    }

    pub(super) fn push(&mut self, text: &str) {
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

    pub(super) fn finish(&mut self) -> (bool, &str) {
        if !self.line_buf.is_empty() && Self::is_error_line(self.line_buf.trim_end_matches('\r')) {
            self.failed = true;
        }
        self.line_buf.clear();
        (self.failed, self.tail.trim())
    }
}

/// Runs a software, power, service, or explicit command act as root,
/// streaming its output. A service act is ended past
/// [`super::acts::SERVICE_ACT_DEADLINE`].
pub(super) fn run_root_act(
    act: &ResolvedAct,
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<Value, (RootErrorCode, String)> {
    run_root_act_within(act, &act.commands(), caller_gone, on_output, act.deadline()).flatten()
}

/// [`run_root_act`] with the act's `commands` run in order until one exits
/// with a failure, ending a command's process group once it has run for
/// `deadline`. An error XBPS printed while exiting with success, such as an
/// unreachable repository, lets the rest run and is the inner result. An
/// update goes on when no repository has XBPS itself, as XBPS's own does.
pub(super) fn run_root_act_within(
    act: &ResolvedAct,
    commands: &[(String, Vec<String>)],
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
    deadline: Option<Duration>,
) -> Result<Result<Value, Failure>, Failure> {
    if commands.is_empty() {
        return Err((RootErrorCode::Internal, "This act runs no command.".into()));
    }
    let mut said = Ok(());
    for (program, args) in commands {
        let printed = run_command(act, program, args, caller_gone, on_output, deadline)?;
        said = printed.and(said);
    }
    Ok(said.and_then(|()| ran_result(act)))
}

pub(super) fn run_install(
    act: &ResolvedAct,
    commands: &[(String, Vec<String>)],
    tools: &dyn Tools,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<Value, Failure> {
    let ResolvedAct::Software(SoftwareAct::Install {
        packages,
        sync,
        half_installed,
        ..
    }) = act
    else {
        return Err((RootErrorCode::Internal, "This act installs nothing.".into()));
    };
    let (lists, install) = commands.split_at(usize::from(*sync));
    let _ = run_root_act_within(act, lists, &|| false, on_output, None);
    refuse_a_change_of_what_is_there(packages, tools)?;
    let ran = run_root_act_within(act, install, &|| false, on_output, None)?;
    let Ok(installed) = Installed::read(tools) else {
        return ran;
    };
    let mut left = installed.not_set_up(packages);
    for dependency in installed.not_set_up(half_installed) {
        if !left.contains(&dependency) {
            left.push(dependency);
        }
    }
    if left.is_empty() {
        return ran_result(act);
    }
    ran.and(Err((
        RootErrorCode::IoError,
        format!(
            "Not fully installed: {}. Install it again to finish it.",
            left.join(", ")
        ),
    )))
}

fn refuse_a_change_of_what_is_there(packages: &[String], tools: &dyn Tools) -> Result<(), Failure> {
    let packages: Vec<&str> = packages.iter().map(String::as_str).collect();
    let would_change = tools.would_install(&packages);
    let installed = std::cell::OnceCell::new();
    let version = |name: &str| {
        installed
            .get_or_init(|| Installed::read(tools).ok())
            .as_ref()?
            .version(name)
    };
    match refusal_of_an_install(would_change.as_deref().map_err(String::as_str), version) {
        Some(refusal) => Err((RootErrorCode::Conflict, refusal)),
        None => would_change.map(drop).map_err(|e| (RootErrorCode::IoError, e)),
    }
}

fn run_command(
    act: &ResolvedAct,
    program: &str,
    args: &[String],
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
    deadline: Option<Duration>,
) -> Result<Result<(), Failure>, Failure> {
    let explicit = matches!(act, ResolvedAct::Command { .. });
    // sv and explicit commands may report failure reasons on stdout alone, which JSON callers otherwise miss.
    let says_why_on_stdout = matches!(act, ResolvedAct::Command { .. } | ResolvedAct::Service { .. });
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if act.leads_own_group() {
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
    }
    match act {
        // Strip helper/caller env so explicit commands run in a clean root environment.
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
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        })
    };

    let t_out = stdout.map(|s| spawn_reader(Box::new(s), OutputStream::Stdout, tx.clone()));
    let t_err = stderr.map(|s| spawn_reader(Box::new(s), OutputStream::Stderr, tx.clone()));
    drop(tx);

    // Poll exit separately from pipe EOF so a child holding stdout/stderr open cannot stall ACT_LOCK.
    let mut stderr_scan = StderrScanner::default();
    let mut exited = None;
    let mut drain_until = None;
    let mut stopped = false;
    let mut timed_out = false;
    let mut readers_done = false;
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
                // Closed pipes do not imply process exit; keep polling until exit or Stop.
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
            sys::kill_process_group(child.id());
            stopped = true;
        }
        if !timed_out && exited.is_none() && give_up_at.is_some_and(|at| Instant::now() >= at) {
            sys::kill_process_group(child.id());
            timed_out = true;
        }
    }
    // Skip joining readers still blocked after drain timeout so an open pipe outside the group cannot stall ACT_LOCK.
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
    // Only treat XBPS stderr markers as failures; explicit commands and sv report status via exit code.
    let stderr_failed = stderr_failed && !matches!(act, ResolvedAct::Command { .. } | ResolvedAct::Service { .. });
    let mut message = if detail.is_empty() {
        format!("{program} exited with {status}")
    } else {
        format!("{program} ({status}): {detail}")
    };
    if xbps_waits_for_its_release(act, detail) {
        message.push_str(XBPS_ON_HOLD);
    }
    if no_repository_has_xbps(act, args, status, detail) || marks_what_is_installed(act, program) {
        return Ok(Ok(()));
    }
    if !status.success() {
        return Err((RootErrorCode::IoError, message));
    }
    Ok(if stderr_failed {
        Err((RootErrorCode::IoError, message))
    } else {
        Ok(())
    })
}

fn no_repository_has_xbps(act: &ResolvedAct, args: &[String], status: ExitStatus, detail: &str) -> bool {
    matches!(act, ResolvedAct::Software(SoftwareAct::Update { .. }))
        && args.last().is_some_and(|package| package == "xbps")
        && status.code() == Some(XBPS_FOUND_NO_PACKAGE)
        && detail.contains("not found in repository pool")
}

fn marks_what_is_installed(act: &ResolvedAct, program: &str) -> bool {
    matches!(act, ResolvedAct::Software(SoftwareAct::Install { .. }))
        && Path::new(program).file_name() == Path::new(XBPS_PKGDB).file_name()
}

fn xbps_waits_for_its_release(act: &ResolvedAct, detail: &str) -> bool {
    matches!(act, ResolvedAct::Software(SoftwareAct::Update { xbps_on_hold: true }))
        && detail.contains("The 'xbps' package must be updated")
}

/// What the root helper answers for an act whose commands ran and exited
/// with success.
pub(super) fn ran_result(act: &ResolvedAct) -> Result<Value, (RootErrorCode, String)> {
    match act {
        ResolvedAct::Software(SoftwareAct::Install { packages, .. }) => result_value(&SoftwareResult {
            action: RootAction::SoftwareInstall.act().into(),
            packages: packages.clone(),
            exit_code: 0,
        }),
        ResolvedAct::Software(SoftwareAct::Remove { packages }) => result_value(&SoftwareResult {
            action: RootAction::SoftwareRemove.act().into(),
            packages: packages.clone(),
            exit_code: 0,
        }),
        ResolvedAct::Software(SoftwareAct::Update { .. }) => result_value(&SoftwareUpdateResult {
            action: RootAction::SoftwareUpdate.act().into(),
            exit_code: 0,
        }),
        ResolvedAct::Power(act) => result_value(&PowerActResult {
            action: act.name().into(),
            exit_code: 0,
        }),
        ResolvedAct::Service { verb, name } => result_value(&ServiceActResult {
            action: verb.name().into(),
            service: name.clone(),
            exit_code: 0,
        }),
        ResolvedAct::Snapshots(_) | ResolvedAct::Core(_) | ResolvedAct::TimeZone(_) | ResolvedAct::SystemFiles(_) => {
            Err((RootErrorCode::Internal, "This act runs no command.".into()))
        }
        ResolvedAct::Command { program, args, cwd } => Ok(
            json!({ "command": std::iter::once(program).chain(args).collect::<Vec<_>>(), "cwd": cwd, "exit_code": 0 }),
        ),
    }
}

/// A software act's result once the boot menu is settled after it: the
/// act's own error first, and a next boot that lacks something it needs
/// fails an act that succeeded.
pub(super) fn with_boot_check(
    ran: Result<Value, (RootErrorCode, String)>,
    boot: Result<(), String>,
) -> Result<Value, (RootErrorCode, String)> {
    match (ran, boot) {
        (ran, Ok(())) => ran,
        (Ok(_), Err(boot)) => Err((
            RootErrorCode::CorruptState,
            format!("The software act finished. {boot}"),
        )),
        (Err((code, message)), Err(boot)) => {
            let stop = if message.ends_with('.') { "" } else { "." };
            Err((code, format!("{message}{stop} {boot}")))
        }
    }
}

/// Points the link at `localtime` to `zone`. The new link is made beside it
/// and renamed over it, so a program that reads the time zone meanwhile finds
/// the old one or the new one.
pub(super) fn set_time_zone(zone: &str, localtime: &Path) -> Result<Value, (RootErrorCode, String)> {
    let failed = |e: io::Error| {
        (
            RootErrorCode::IoError,
            format!("The time zone was not changed to '{zone}': {e}"),
        )
    };
    let next = localtime.with_file_name(".localtime.crowbar-next");
    match std::fs::remove_file(&next) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(failed(e)),
        _ => {}
    }
    std::os::unix::fs::symlink(Path::new(ZONEINFO_DIR).join(zone), &next).map_err(failed)?;
    if let Err(e) = std::fs::rename(&next, localtime) {
        let _ = std::fs::remove_file(&next);
        return Err(failed(e));
    }
    if let Some(folder) = localtime.parent()
        && let Err(e) = std::fs::File::open(folder).and_then(|folder| folder.sync_all())
    {
        println!("ROOT_HELPER op=act:time-zone.set detail=not_synced_to_disk:{e}");
    }
    result_value(&TimeZoneChange { zone: zone.to_string() })
}

/// Copies a core from `cores` to the person: root reads it, never through a
/// link, and the person's own account, as `as_person` has a command run,
/// makes the folder (`install -d`), writes a new file beside the copy from
/// the core root opened, once it holds as many bytes as the ask showed (`dd`,
/// which makes the file afresh and follows no link to it), and puts it in the
/// copy's place (`mv`), so nothing is written in the person's home as root and no part
/// of a core is ever left at the copy's path. `as_person` gives the copy and
/// the folder to the person's account alone.
pub(super) fn copy_core(
    core: &CoreAct,
    cores: &Path,
    as_person: &dyn Fn(&mut Command) -> io::Result<()>,
) -> Result<Value, (RootErrorCode, String)> {
    let gone = |e: io::Error| {
        (
            RootErrorCode::InvalidInput,
            format!("The core '{}' could not be read: {e}", core.name),
        )
    };
    let source = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(cores.join(&core.name))
        .map_err(gone)?;
    let meta = source.metadata().map_err(gone)?;
    if !meta.is_file() {
        return Err((
            RootErrorCode::InvalidInput,
            format!("'{}' in the cores is not a core.", core.name),
        ));
    }
    if meta.len() != core.bytes {
        return Err((
            RootErrorCode::Conflict,
            format!(
                "The core was not copied: it holds {} bytes, and the ask showed {}.",
                meta.len(),
                core.bytes
            ),
        ));
    }
    let folder = Path::new(&core.copy)
        .parent()
        .ok_or_else(|| (RootErrorCode::Internal, "The copy has no folder.".to_string()))?;
    let part = folder.join(format!(".{}.part", core.name));
    let give_up_at = Instant::now() + CORE_COPY_DEADLINE;
    let left = || give_up_at.saturating_duration_since(Instant::now());
    let mut make_folder = Command::new("/usr/bin/install");
    make_folder.args(["-d", "-m", "0700"]).arg(folder);
    run_as_person(make_folder, None, as_person, left())?;
    let clear_part = |deadline: Duration| {
        let mut clear = Command::new("/usr/bin/rm");
        clear.arg("-f").arg("--").arg(&part);
        run_as_person(clear, None, as_person, deadline)
    };
    clear_part(left())?;
    let mut write_part = Command::new("/usr/bin/dd");
    write_part
        .arg(format!("of={}", part.display()))
        .args(["conv=excl,fsync", "bs=1M", "status=none"]);
    if let Err(err) = run_as_person(write_part, Some(source), as_person, left()) {
        let _ = clear_part(CORE_PART_CLEAR_DEADLINE);
        return Err(err);
    }
    let mut publish = Command::new("/usr/bin/mv");
    publish.arg("-fT").arg("--").arg(&part).arg(&core.copy);
    if let Err(err) = run_as_person(publish, None, as_person, left()) {
        let _ = clear_part(CORE_PART_CLEAR_DEADLINE);
        return Err(err);
    }
    result_value(&CoreCopy {
        core: core.name.clone(),
        program: core.program.clone(),
        path: core.copy.clone(),
        bytes: core.bytes,
    })
}

/// Runs `command` as the person, `as_person` says how, in a process group of
/// its own, with `input`, if any, as its standard input. Past `deadline` the
/// group is ended. No pipe of its own is left for the person's other
/// programs to hold open: its input is a file root opened, and its errors are
/// read on a thread of their own, waited for at most
/// [`OUTPUT_DRAIN_AFTER_EXIT`] once it has exited.
pub(super) fn run_as_person(
    mut command: Command,
    input: Option<std::fs::File>,
    as_person: &dyn Fn(&mut Command) -> io::Result<()>,
    deadline: Duration,
) -> Result<(), (RootErrorCode, String)> {
    let program = Path::new(command.get_program())
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    command
        .stdin(input.map_or_else(Stdio::null, Stdio::from))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .env_clear()
        .env("LC_ALL", "C");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    as_person(&mut command).map_err(|e| (RootErrorCode::Internal, format!("Could not act as the person: {e}")))?;
    let mut child = command
        .spawn()
        .map_err(|e| (RootErrorCode::IoError, format!("Failed starting {program}: {e}")))?;
    let (said_tx, said_rx) = std::sync::mpsc::channel::<String>();
    if let Some(mut stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = (&mut stderr).take(MAX_STDERR_TAIL_BYTES as u64).read_to_end(&mut bytes);
            let _ = said_tx.send(String::from_utf8_lossy(&bytes).trim().to_string());
        });
    }
    let give_up_at = Instant::now() + deadline;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= give_up_at => {
                sys::kill_process_group(child.id());
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err((RootErrorCode::IoError, format!("{program} did not finish: {e}"))),
        }
    };
    match status {
        None => Err((
            RootErrorCode::IoError,
            format!(
                "The core was not copied: {program} ran past {} seconds and was ended.",
                deadline.as_secs()
            ),
        )),
        Some(status) if !status.success() => {
            let said = said_rx.recv_timeout(OUTPUT_DRAIN_AFTER_EXIT).unwrap_or_default();
            Err((
                RootErrorCode::IoError,
                format!(
                    "The core was not copied: {}",
                    if said.is_empty() {
                        format!("{program} failed")
                    } else {
                        said
                    }
                ),
            ))
        }
        Some(_) => Ok(()),
    }
}

/// What a failed act's error says it said: `sv` says why on stdout, so for a
/// service act its last stdout line comes before what the service's `check`
/// program printed on stderr; for any other act stderr comes first, and its
/// last stdout line only when stderr is empty.
pub(super) fn failure_detail<'a>(act: &ResolvedAct, stderr: &'a str, last_stdout_line: &'a str) -> &'a str {
    match act {
        ResolvedAct::Service { .. } if !last_stdout_line.is_empty() => last_stdout_line,
        _ if stderr.is_empty() => last_stdout_line,
        _ => stderr,
    }
}

pub(super) fn run_approved_plan(
    mut plan: ResolvedPlan,
    op: String,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit: &mut dyn FnMut(RootReply),
    take_turn: TakeTurn<'_>,
    selection_current: &mut dyn FnMut(String) -> bool,
) -> (RootReply, String, String) {
    let mut running = Some(hold_acts());
    if let ResolvedPlan::Files(act) = &mut plan
        && let Err((code, message)) = backend.files().confirm_selection(act, selection_current)
    {
        return (
            RootReply::Error { code, message },
            op,
            "refused:selection_changed".into(),
        );
    }
    if plan.changes_software()
        && let Err((code, message)) = refuse_while_a_restore_waits(backend)
    {
        let outcome = format!("error:{}", code.as_str());
        return (RootReply::Error { code, message }, op, outcome);
    }
    // Emit Running once ACT_LOCK is held so Lever retires the pending ask before execution.
    emit(RootReply::Running);
    // Re-check caller_closed after acquiring ACT_LOCK so an act stopped while waiting never runs.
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
    let mut emit_output = |stream: OutputStream, text: &str| {
        emit(RootReply::Output {
            stream,
            text: text.to_string(),
        });
    };
    let emit_output: &mut dyn FnMut(OutputStream, &str) = &mut emit_output;
    match plan {
        ResolvedPlan::Update(plan) => {
            let mut take_turn = |restart, packages| {
                running = None;
                let keep = take_turn(restart, packages)?;
                running = Some(hold_acts());
                Ok(keep)
            };
            let (reply, outcome) = plan.run(caller_closed, backend, emit, &mut take_turn);
            (reply, op, outcome)
        }
        ResolvedPlan::Files(act) => match backend.files().run(&act).and_then(|changed| result_value(&changed)) {
            Ok(result) => (RootReply::Ok { result }, op, "ok".to_string()),
            Err((code, message)) => (
                RootReply::Error { code, message },
                op,
                format!("error:{}", code.as_str()),
            ),
        },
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
                match act.run(caller_closed, backend, emit_output) {
                    Ok(value) => results.push(value),
                    Err((code, message)) => {
                        return (
                            RootReply::Error {
                                code,
                                message: batch_failure(idx + 1, total, &message),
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

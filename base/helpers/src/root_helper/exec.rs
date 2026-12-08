use super::Backend;
use super::acts::{PowerAct, ResolvedAct, ResolvedPlan, SoftwareAct};
use crate::sys;
use crowbar_ipc::root_helper::{
    OutputStream, PowerActResult, RootErrorCode, RootReply, ServiceActResult, SoftwareResult, SoftwareUpdateResult,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{self, Read};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_STDERR_TAIL_BYTES: usize = 4096;
/// How long the rest of an act's output is read once its program has exited.
const OUTPUT_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);
/// The `PATH` an explicit root command runs with.
const ROOT_COMMAND_ENV_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Held for the whole of one confirmed act or batch, so two callers' package
/// transactions never meet on XBPS's package database lock, the machine never
/// restarts, powers off, or sleeps partway through one, and no other act runs
/// between two acts of a batch the person said yes to as one.
static ACT_LOCK: Mutex<()> = Mutex::new(());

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
        line.starts_with("ERROR:") || line.contains("failed to fetch")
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

/// A typed answer as the `result` of [`RootReply::Ok`].
pub(super) fn result_value(result: &impl Serialize) -> Result<Value, (RootErrorCode, String)> {
    serde_json::to_value(result).map_err(|e| {
        (
            RootErrorCode::Internal,
            format!("The act's result could not be written: {e}"),
        )
    })
}

/// Runs a software, power, service, or explicit command act as root,
/// streaming its output. A service act is ended past
/// [`super::acts::SERVICE_ACT_DEADLINE`].
pub(super) fn run_root_act(
    act: &ResolvedAct,
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<Value, (RootErrorCode, String)> {
    run_root_act_within(act, caller_gone, on_output, act.deadline())
}

/// [`run_root_act`], ending the act's process group once it has run for
/// `deadline`.
pub(super) fn run_root_act_within(
    act: &ResolvedAct,
    caller_gone: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
    deadline: Option<Duration>,
) -> Result<Value, (RootErrorCode, String)> {
    let explicit = matches!(act, ResolvedAct::Command { .. });
    // sv and explicit commands may report failure reasons on stdout alone, which JSON callers otherwise miss.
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
    if !status.success() || stderr_failed {
        let message = if detail.is_empty() {
            format!("{program} exited with {status}")
        } else {
            format!("{program} ({status}): {detail}")
        };
        return Err((RootErrorCode::IoError, message));
    }
    ran_result(act)
}

/// What the root helper answers for an act whose command ran and exited
/// with success.
pub(super) fn ran_result(act: &ResolvedAct) -> Result<Value, (RootErrorCode, String)> {
    match act {
        ResolvedAct::Software(SoftwareAct::Install { packages, .. }) => result_value(&SoftwareResult {
            action: "install".into(),
            packages: packages.clone(),
            exit_code: 0,
        }),
        ResolvedAct::Software(SoftwareAct::Remove { packages }) => result_value(&SoftwareResult {
            action: "remove".into(),
            packages: packages.clone(),
            exit_code: 0,
        }),
        ResolvedAct::Software(SoftwareAct::Update) => result_value(&SoftwareUpdateResult {
            action: "update".into(),
            exit_code: 0,
        }),
        ResolvedAct::Power(act) => result_value(&PowerActResult {
            action: match act {
                PowerAct::Restart => "restart".into(),
                PowerAct::Off => "off".into(),
                PowerAct::Sleep => "sleep".into(),
            },
            exit_code: 0,
        }),
        ResolvedAct::Service { verb, name } => result_value(&ServiceActResult {
            action: verb.as_str().into(),
            service: name.clone(),
            exit_code: 0,
        }),
        ResolvedAct::Snapshots(_) => Err((RootErrorCode::Internal, "This act runs no command.".into())),
        ResolvedAct::Command { program, args, cwd } => Ok(
            json!({ "command": std::iter::once(program).chain(args).collect::<Vec<_>>(), "cwd": cwd, "exit_code": 0 }),
        ),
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
    plan: ResolvedPlan,
    op: String,
    caller_closed: &dyn Fn() -> bool,
    backend: &dyn Backend,
    emit_output: &mut dyn FnMut(Option<OutputStream>, &str),
) -> (RootReply, String, String) {
    let _running = ACT_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Emit Running once ACT_LOCK is held so Lever retires the pending ask before execution.
    emit_output(None, "");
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

// SPDX-License-Identifier: MIT
//! Runs one command in a copy and collects what it wrote.

use super::isolation::{Ended, Isolated, Start};
use super::store::{Held, ROOT, failed};
use super::tree;
use crate::error::ActionError;
use crowbar_ipc::root_helper::OutputStream;
use crowbar_protocol::describe::ACTION_WAIT;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::io::Read;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

pub(super) const DEFAULT_SECONDS: u64 = 120;
pub(super) const MAX_SECONDS: u64 = 150;
const _: () = assert!(MAX_SECONDS + 15 <= ACTION_WAIT.as_secs());

pub(super) const MAX_WORDS: usize = 256;
const MAX_COMMAND_BYTES: usize = 64 << 10;
const MAX_STREAM: usize = 64 << 10;
const MAX_ENCODED: usize = 96 << 10;
const CHECK_EVERY: Duration = Duration::from_millis(25);

/// Typed arguments for `system-copy run`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemCopyRunArgs {
    pub id: String,
    /// The program and its arguments, never a shell string.
    pub argv: Vec<String>,
    /// The folder in the copy to run it in: `/` when left out.
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
}

/// Why a command in a copy ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemCopyEnding {
    Exited,
    TimedOut,
}

/// Typed answer returned by `system-copy run`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemCopyRan {
    pub ending: SystemCopyEnding,
    /// The command's own exit status, when it ended by itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_status: Option<i32>,
    /// The end of what it wrote.
    pub stdout: String,
    pub stderr: String,
    /// Bytes from the start of its output that are not given.
    pub stdout_left_out: u64,
    pub stderr_left_out: u64,
}

pub(super) fn validate(args: &SystemCopyRunArgs) -> Result<(&str, Duration), ActionError> {
    let invalid = |message: &str| Err(ActionError::invalid_input(message));
    if args.argv.first().is_none_or(String::is_empty) {
        return invalid("Give argv: the program and its arguments, as a list of strings.");
    }
    if args.argv.len() > MAX_WORDS || args.argv.iter().map(String::len).sum::<usize>() > MAX_COMMAND_BYTES {
        return invalid("The command is too long. Write a script into the copy and run that.");
    }
    let cwd = args.cwd.as_deref().unwrap_or("/");
    if !cwd.starts_with('/') || cwd.len() >= libc::PATH_MAX as usize {
        return invalid("cwd must be an absolute path in the copy.");
    }
    if args
        .argv
        .iter()
        .map(String::as_str)
        .chain([cwd])
        .any(|s| s.contains('\0'))
    {
        return invalid("A command cannot hold a NUL character.");
    }
    let seconds = args.timeout_seconds.unwrap_or(DEFAULT_SECONDS);
    if !(1..=MAX_SECONDS).contains(&seconds) {
        return Err(ActionError::invalid_input(format!(
            "timeout_seconds must be from 1 to {MAX_SECONDS}."
        )));
    }
    Ok((cwd, Duration::from_secs(seconds)))
}

#[derive(Default)]
pub(super) struct Tail {
    kept: VecDeque<u8>,
    written: u64,
    undecoded: Vec<u8>,
}

impl Tail {
    pub(super) fn take(&mut self, bytes: &[u8]) -> String {
        self.written += bytes.len() as u64;
        self.kept.extend(bytes);
        let over = self.kept.len().saturating_sub(MAX_STREAM);
        self.kept.drain(..over);
        self.undecoded.extend_from_slice(bytes);
        let whole = match std::str::from_utf8(&self.undecoded) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => self.undecoded.len(),
        };
        let rest = self.undecoded.split_off(whole);
        String::from_utf8_lossy(&std::mem::replace(&mut self.undecoded, rest)).into_owned()
    }

    pub(super) fn finish(mut self) -> (String, u64) {
        let kept = self.kept.make_contiguous();
        let mut start = 0;
        loop {
            let begins = |byte: &u8| byte & 0xc0 != 0x80;
            if start > 0 || self.written > kept.len() as u64 {
                start += kept[start..].iter().take(4).position(begins).unwrap_or(0);
            }
            let text = String::from_utf8_lossy(&kept[start..]).into_owned();
            let encoded = serde_json::to_string(&text).map_or(usize::MAX, |text| text.len());
            if encoded <= MAX_ENCODED || start >= kept.len() {
                return (text, self.written - (kept.len() - start) as u64);
            }
            start = kept.len().min(start + (kept.len() - start).div_ceil(4));
        }
    }
}

type Piece = (OutputStream, Vec<u8>);

fn forward(stream: OutputStream, from: Option<impl Read + Send + 'static>, to: SyncSender<Piece>) {
    if let Some(mut from) = from {
        std::thread::spawn(move || {
            let mut buffer = vec![0; 16 << 10];
            while let Ok(read @ 1..) = from.read(&mut buffer) {
                if to.send((stream, buffer[..read].to_vec())).is_err() {
                    break;
                }
            }
        });
    }
}

enum Stopped {
    Itself,
    Deadline,
    Cancelled,
}

fn follow(
    output: &Receiver<Piece>,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    mut take: impl FnMut(Piece),
) -> Stopped {
    loop {
        if cancelled() {
            return Stopped::Cancelled;
        }
        if Instant::now() >= deadline {
            return Stopped::Deadline;
        }
        match output.recv_timeout(CHECK_EVERY) {
            Ok(piece) => take(piece),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Stopped::Itself,
        }
    }
}

pub(super) fn run(
    held: &Held,
    bwrap: Start,
    args: &SystemCopyRunArgs,
    cancelled: &dyn Fn() -> bool,
    on_output: &mut dyn FnMut(OutputStream, &str),
) -> Result<SystemCopyRan, ActionError> {
    let (cwd, limit) = validate(args)?;
    let stopped = || ActionError::unavailable("The command in the system copy was stopped.");
    let root = tree::open_folder(&held.folder, OsStr::new(ROOT))
        .map_err(|error| failed("open the system copy's root", error))?;
    let mut isolated = Isolated::prepare(bwrap, (&root, &held.path.join(ROOT)), cwd, &args.argv)?;
    if cancelled() {
        return Err(stopped());
    }
    let deadline = Instant::now() + limit;
    isolated.release(&|| cancelled() || Instant::now() >= deadline)?;
    let (send, output) = sync_channel(16);
    forward(OutputStream::Stdout, isolated.child.stdout.take(), send.clone());
    forward(OutputStream::Stderr, isolated.child.stderr.take(), send);
    let (mut stdout, mut stderr) = (Tail::default(), Tail::default());
    let mut take = |(stream, bytes): Piece| {
        let tail = match stream {
            OutputStream::Stdout => &mut stdout,
            OutputStream::Stderr => &mut stderr,
        };
        on_output(stream, &tail.take(&bytes));
    };
    let mut ending = follow(&output, deadline, cancelled, &mut take);
    if matches!(ending, Stopped::Itself) {
        while isolated.child.try_wait().is_ok_and(|status| status.is_none()) {
            if cancelled() {
                ending = Stopped::Cancelled;
                break;
            }
            if Instant::now() >= deadline {
                ending = Stopped::Deadline;
                break;
            }
            std::thread::sleep(CHECK_EVERY.min(Duration::from_millis(5)));
        }
    }
    isolated.end();
    output.iter().for_each(&mut take);
    let ended = isolated.ended();
    let (stdout, stdout_left_out) = stdout.finish();
    let (stderr, stderr_left_out) = stderr.finish();
    let (ending, exit_status) = match (ending, ended) {
        (Stopped::Cancelled, _) => return Err(stopped()),
        (Stopped::Deadline, _) => (SystemCopyEnding::TimedOut, None),
        (Stopped::Itself, Ended::Exited(status)) => (SystemCopyEnding::Exited, Some(status)),
        (Stopped::Itself, Ended::NeverStarted) => {
            let why = stderr.lines().next_back().unwrap_or_default();
            return Err(ActionError::invalid_input(format!(
                "The command could not start in the system copy, so nothing ran: {}",
                why.strip_prefix("bwrap: ").unwrap_or(why)
            )));
        }
        (Stopped::Itself, Ended::Unknown) => {
            return Err(ActionError::io(
                "The command in the system copy ended unexpectedly. It may have run and changed the copy.",
            ));
        }
    };
    Ok(SystemCopyRan {
        ending,
        exit_status,
        stdout,
        stderr,
        stdout_left_out,
        stderr_left_out,
    })
}

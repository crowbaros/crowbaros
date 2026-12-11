//! A harness's child process and the two pipes Lever speaks to it over: the
//! non-blocking write loop, the JSON-line decoder, and the waits and signals
//! that end the process and everything it started. Each adapter builds its
//! own protocol's messages on top.

use crate::harness::HarnessSpawnError;
use crate::sys;
use serde_json::Value;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Child, ChildStdin, ChildStdout};
use std::time::{Duration, Instant};

/// Most bytes Lever reads from the harness in one wake. A harness that never
/// stops writing then holds back neither Lever's peers nor a stop signal, and
/// a peer that watches a thread is handed its events a part at a time, with
/// the chance to read them in between.
const READ_BUDGET: usize = 256 * 1024;
/// The longest line Lever takes from the harness. Every protocol Lever
/// speaks over these pipes is a message to a line, so a harness that writes
/// more than this with no line end is not speaking it, and Lever would
/// otherwise keep all of it in memory.
const MAX_LINE: usize = 16 * 1024 * 1024;
const LONG_LINE: &str = "wrote a line longer than 16 MiB";
/// How long a stopped harness has to end once its input closes, before Lever
/// sends it `SIGTERM`.
const CLOSE_PATIENCE: Duration = Duration::from_millis(200);
/// How long a stopped harness has to end after `SIGTERM`, before Lever kills it.
const TERM_PATIENCE: Duration = Duration::from_millis(500);

pub(crate) struct HarnessProcess {
    child: Child,
    /// When the harness started, so what it left behind is told from what
    /// an earlier one did.
    started: u64,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    write_buf: Vec<u8>,
    read_buf: Vec<u8>,
    /// How much of `read_buf` is known to hold no line end, so a long line
    /// is looked through once and not again at each read.
    scanned: usize,
    /// Why Lever is ending this harness, when the harness did not end itself.
    fault: Option<&'static str>,
    /// Whether `child` has already been reaped via `try_wait`.
    exited: bool,
}

impl HarnessProcess {
    /// Takes over a spawned harness whose stdin and stdout are pipes, and
    /// makes both non-blocking. A child it cannot use is killed and reaped.
    pub(crate) fn from_child(name: &str, mut child: Child) -> Result<Self, HarnessSpawnError> {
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
            fault: None,
            exited: false,
        })
    }

    /// Checks non-blockingly whether the harness child process itself has
    /// exited, even if a surviving descendant still holds its stdout pipe open.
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

    /// Queues one message as a line for the child's stdin. Nothing is
    /// written until [`Self::on_writable`].
    pub(crate) fn queue_line(&mut self, value: &Value) {
        let line = value.to_string();
        self.write_buf.extend_from_slice(line.as_bytes());
        self.write_buf.push(b'\n');
    }

    /// Flushes queued bytes to the child's stdin. Returns `false` if writing
    /// failed permanently.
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
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return false,
            }
        }
        true
    }

    /// Reads messages from stdout up to `READ_BUDGET`, invoking `on_message`
    /// for each line that parses as JSON. Returns `true` when the child
    /// exited or hit a fatal protocol fault.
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
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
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

    /// Kills the harness and every process it started but those in
    /// `keep_pids`, and reaps what exits, for up to a second.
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

    /// Closes the harness's stdin and hands back the process to be seen to
    /// its end on Lever's later wakes, or nothing when it has already ended.
    pub(crate) fn stop(mut self) -> Option<Departing> {
        self.stdin.take();
        if self.exited || matches!(self.child.try_wait(), Ok(Some(_)) | Err(_)) {
            return None;
        }
        Some(Departing {
            child: self.child,
            stdout: self.stdout,
            asked_to_end: false,
            deadline: Instant::now() + CLOSE_PATIENCE,
        })
    }
}

/// How a harness Lever stopped came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// It ended once its input closed.
    Closed,
    /// It ended once sent `SIGTERM`.
    Terminated,
    /// It was killed, having not ended after `SIGTERM`.
    Killed,
    /// Something else waited for it, so how it ended is not known.
    Unknown,
}

impl Ending {
    /// How the harness ended, as Lever's log tells it.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Closed => "ended once its input closed",
            Self::Terminated => "ended once sent SIGTERM",
            Self::Killed => "was killed, having not ended after SIGTERM",
            Self::Unknown => "is gone",
        }
    }
}

/// A harness whose input Lever has closed, and that Lever sees to its end
/// without waiting on it: each [`Departing::advance`] sends `SIGTERM` or
/// kills it once its time is up, and reaps it once it has ended.
pub struct Departing {
    child: Child,
    /// Read and thrown away, so a harness that writes as it ends is not held
    /// on a full pipe, and is not ended early by a closed one.
    stdout: ChildStdout,
    asked_to_end: bool,
    deadline: Instant,
}

impl Departing {
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    /// When Lever next has to act on this harness if it has not ended.
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Reaps the harness if it has ended, or signals it if its time is up.
    /// Returns how it ended once it has.
    pub(crate) fn advance(&mut self, now: Instant) -> Option<Ending> {
        self.discard_output();
        match self.child.try_wait() {
            Ok(Some(_)) => return Some(self.ending_so_far()),
            Err(_) => return Some(Ending::Unknown),
            Ok(None) => {}
        }
        if now < self.deadline {
            return None;
        }
        if !self.asked_to_end {
            sys::signal_pid(self.child.id(), libc::SIGTERM);
            self.asked_to_end = true;
            self.deadline = now + TERM_PATIENCE;
            return None;
        }
        let _ = self.child.kill();
        Some(match self.child.wait() {
            Ok(_) => Ending::Killed,
            Err(_) => Ending::Unknown,
        })
    }

    /// Kills the harness and reaps it.
    pub(crate) fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Waits for the harness to end, as Lever does on its own way out.
    pub(crate) fn finish(mut self) -> Ending {
        loop {
            let now = Instant::now();
            if let Some(ending) = self.advance(now) {
                return ending;
            }
            std::thread::sleep(
                self.deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(10)),
            );
        }
    }

    fn ending_so_far(&self) -> Ending {
        if self.asked_to_end {
            Ending::Terminated
        } else {
            Ending::Closed
        }
    }

    fn discard_output(&mut self) {
        let mut buf = [0u8; 16384];
        for _ in 0..READ_BUDGET / buf.len() {
            match self.stdout.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn stopped(script: &str) -> Departing {
        let child = Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        HarnessProcess::from_child("test", child)
            .ok()
            .unwrap()
            .stop()
            .expect("the harness is still running")
    }

    fn run_out(mut departing: Departing) -> (Ending, Duration) {
        let started = Instant::now();
        loop {
            if let Some(ending) = departing.advance(Instant::now()) {
                return (ending, started.elapsed());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_harness_that_ends_when_its_input_closes_is_told_so() {
        let (ending, _) = run_out(stopped("cat >/dev/null"));
        assert_eq!(ending, Ending::Closed);
    }

    #[test]
    fn stopping_returns_before_a_harness_that_lingers_has_ended() {
        let mut departing = stopped("trap '' TERM; while :; do sleep 0.05; done");
        let now = Instant::now();
        assert_eq!(departing.advance(now), None);
        assert!(departing.deadline() > now);
        let (ending, took) = run_out(departing);
        assert_eq!(ending, Ending::Killed);
        assert!(took < Duration::from_secs(2), "took {took:?}");
    }

    #[test]
    fn a_harness_that_ignores_its_input_closing_is_sent_sigterm() {
        let (ending, took) = run_out(stopped("while :; do sleep 0.05; done"));
        assert_eq!(ending, Ending::Terminated);
        assert!(took >= CLOSE_PATIENCE, "took {took:?}");
    }

    #[test]
    fn a_harness_that_writes_as_it_ends_is_not_held_on_a_full_pipe() {
        let (ending, _) = run_out(stopped("cat >/dev/null; head -c 1000000 /dev/zero"));
        assert_eq!(ending, Ending::Closed);
    }

    #[test]
    fn finishing_waits_for_the_harness_to_be_gone() {
        let departing = stopped("while :; do sleep 0.05; done");
        let pid = departing.pid();
        assert_eq!(departing.finish(), Ending::Terminated);
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    }
}

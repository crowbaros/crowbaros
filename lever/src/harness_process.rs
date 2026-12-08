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

    /// Closes the harness's stdin and waits for it to end on its own, then
    /// asks it to with `SIGTERM`, then kills it.
    pub(crate) fn stop(mut self) {
        self.stdin.take();
        if self.exited {
            return;
        }
        if self.wait_exit(Duration::from_millis(200)) {
            self.exited = true;
            return;
        }
        sys::signal_pid(self.child.id(), libc::SIGTERM);
        if self.wait_exit(Duration::from_millis(500)) {
            self.exited = true;
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.exited = true;
    }

    fn wait_exit(&mut self, patience: Duration) -> bool {
        let deadline = Instant::now() + patience;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return true,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                Ok(None) => return false,
                Err(_) => return true,
            }
        }
    }
}

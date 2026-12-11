//! A harness's child process and the two pipes Lever speaks to it over: the
//! non-blocking write loop, the JSON-line decoder, and the waits and signals
//! that end the process and everything it started. Each adapter builds its
//! own protocol's messages on top.

use crate::departing::Departing;
use crate::harness::{HarnessSpawnError, OffProtocol};
use crate::sys;
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex, PoisonError};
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
/// The most Lever keeps of what a harness wrote outside its protocol: the
/// end of its standard error and the lines on its standard output that are
/// not a message.
const SAID_TAIL: usize = 4 * 1024;
/// How long Lever waits, once a harness has ended, for the last of its
/// standard error.
const SAID_WAIT: Duration = Duration::from_millis(100);

/// The end of what a harness wrote outside its protocol, shared with the
/// thread that reads its standard error.
#[derive(Default)]
struct Said {
    tail: VecDeque<u8>,
    bytes: u64,
}

impl Said {
    fn push(&mut self, bytes: &[u8]) {
        self.bytes += bytes.len() as u64;
        let keep = &bytes[bytes.len().saturating_sub(SAID_TAIL)..];
        let over = (self.tail.len() + keep.len()).saturating_sub(SAID_TAIL);
        self.tail.drain(..over);
        self.tail.extend(keep);
    }
}

fn keep_said(said: &Arc<Mutex<Said>>, bytes: &[u8]) {
    said.lock().unwrap_or_else(PoisonError::into_inner).push(bytes);
}

fn read_stderr(mut stderr: ChildStderr, said: Arc<Mutex<Said>>) {
    let mut buf = [0u8; 4096];
    loop {
        match stderr.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => keep_said(&said, &buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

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
    said: Arc<Mutex<Said>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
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
        let said = Arc::new(Mutex::new(Said::default()));
        let mut stderr_reader = None;
        if let Some(stderr) = child.stderr.take() {
            let reader_said = Arc::clone(&said);
            match std::thread::Builder::new()
                .name("harness-stderr".to_string())
                .spawn(move || read_stderr(stderr, reader_said))
            {
                Ok(reader) => stderr_reader = Some(reader),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(HarnessSpawnError::Harness(format!(
                        "could not read the standard error of harness {name}: {e}"
                    )));
                }
            }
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
            said,
            stderr_reader,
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

    /// What the harness wrote on its standard error, and the lines on its
    /// standard output that were not a message, or nothing when it wrote
    /// none.
    pub(crate) fn off_protocol(&self) -> Option<OffProtocol> {
        if self.exited
            && let Some(reader) = &self.stderr_reader
        {
            let deadline = Instant::now() + SAID_WAIT;
            while !reader.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        let (front, back) = said.tail.as_slices();
        let tail = String::from_utf8_lossy(&[front, back].concat()).trim().to_string();
        (said.bytes > 0).then_some(OffProtocol {
            bytes: said.bytes,
            tail,
        })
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
            let message = std::str::from_utf8(&line)
                .ok()
                .map(str::trim)
                .map(|text| (text.is_empty(), serde_json::from_str::<Value>(text)));
            match message {
                Some((true, _)) => {}
                Some((false, Ok(value))) => on_message(value),
                _ => {
                    keep_said(&self.said, &line);
                    keep_said(&self.said, b"\n");
                }
            }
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
        if self.exited {
            return None;
        }
        Some(Departing::new(self.child, self.stdout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn harness(script: &str) -> HarnessProcess {
        let child = Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        HarnessProcess::from_child("test", child).ok().unwrap()
    }

    fn run_out(process: &mut HarnessProcess) -> Vec<Value> {
        let mut messages = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !process.read_messages(|msg| messages.push(msg)) {
            assert!(Instant::now() < deadline, "the harness never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        while !process.has_exited() {
            assert!(Instant::now() < deadline, "the harness never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        messages
    }

    #[test]
    fn what_a_harness_writes_outside_its_protocol_is_kept() {
        let mut process =
            harness(r#"echo 'Starting up'; echo '{"jsonrpc":"2.0"}'; echo 'no provider configured' >&2; exit 1"#);
        let messages = run_out(&mut process);
        assert_eq!(messages, vec![serde_json::json!({ "jsonrpc": "2.0" })]);
        let said = process.off_protocol().expect("the harness wrote outside its protocol");
        assert!(said.tail.contains("Starting up"), "{}", said.tail);
        assert!(said.tail.contains("no provider configured"), "{}", said.tail);
        assert!(!said.tail.contains("jsonrpc"), "{}", said.tail);
    }

    #[test]
    fn only_the_end_of_a_long_standard_error_is_kept() {
        let mut process = harness("head -c 100000 /dev/zero | tr '\\0' a >&2; echo ' the end' >&2");
        run_out(&mut process);
        let said = process.off_protocol().unwrap();
        assert_eq!(said.bytes, 100_009);
        assert!(said.tail.len() <= SAID_TAIL, "{}", said.tail.len());
        assert!(said.tail.ends_with("the end"), "{}", said.tail);
    }

    #[test]
    fn a_harness_that_writes_nothing_else_has_nothing_kept() {
        let mut process = harness(r#"echo '{"jsonrpc":"2.0"}'"#);
        run_out(&mut process);
        assert!(process.off_protocol().is_none());
    }
}

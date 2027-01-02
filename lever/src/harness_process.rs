//! A harness's child process and the two pipes Lever speaks to it over: the
//! non-blocking write loop, the JSON-line decoder, and the waits and signals
//! that end the process and everything it started. Each adapter builds its
//! own protocol's messages on top.

use crate::departing::Departing;
use crate::harness::{HarnessSpawnError, OffProtocolTail, Said};
use crate::{cgroup, sys};
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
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

fn keep_said(said: &Arc<Mutex<Said>>, bytes: &[u8]) {
    said.lock().unwrap_or_else(PoisonError::into_inner).push(bytes);
}

const STDERR_POLL_MS: libc::c_int = 100;

fn read_stderr(mut stderr: impl AsRawFd + Read, said: &Mutex<Said>) {
    let mut buf = [0u8; 4096];
    loop {
        if said.lock().unwrap_or_else(PoisonError::into_inner).stop {
            return;
        }
        let mut pfd = [libc::pollfd {
            fd: stderr.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let _ = sys::poll(&mut pfd, STDERR_POLL_MS);
        let mut tail = said.lock().unwrap_or_else(PoisonError::into_inner);
        if tail.stop {
            return;
        }
        match stderr.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => tail.push(&buf[..n]),
            Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => {}
            Err(_) => return,
        }
    }
}

/// Stops the thread that reads a harness's standard error when dropped.
pub(crate) struct StopReading(Arc<Mutex<Said>>);

impl Drop for StopReading {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).stop = true;
    }
}

fn start_stderr_reader(stderr: ChildStderr, said: &Arc<Mutex<Said>>) -> io::Result<OwnedFd> {
    let stderr = OwnedFd::from(stderr);
    sys::set_nonblocking(stderr.as_raw_fd())?;
    let kept = stderr.try_clone()?;
    let reader_said = Arc::clone(said);
    std::thread::Builder::new()
        .name("harness-stderr".to_string())
        .spawn(move || read_stderr(File::from(stderr), &reader_said))?;
    Ok(kept)
}

pub(crate) struct HarnessProcess {
    child: Child,
    /// When the harness started, so what it left behind is told from what
    /// an earlier one did.
    started: u64,
    pub(crate) group: Option<Arc<sys::GroupHandle>>,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    write_buf: Vec<u8>,
    read_buf: Vec<u8>,
    /// How much of `read_buf` is known to hold no line end, so a long line
    /// is looked through once and not again at each read.
    scanned: usize,
    strict_json: bool,
    /// Why Lever is ending this harness, when the harness did not end itself.
    fault: Option<&'static str>,
    exited_at: Option<Instant>,
    said: Arc<Mutex<Said>>,
    stderr: Option<OwnedFd>,
    stop_reading: StopReading,
}

pub(crate) fn launch_failure(err: &io::Error) -> String {
    if err.kind() == io::ErrorKind::ArgumentListTooLong {
        "The command or its environment exceeds the system limit. Shorten the arguments, inline settings or permission rules.".into()
    } else {
        err.to_string()
    }
}

pub(crate) fn start_failure(name: &str, err: &io::Error, folder: Option<&Path>) -> HarnessSpawnError {
    let message = format!("could not start harness {name}: {}", launch_failure(err));
    let refused = matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied);
    if refused && folder.is_none_or(|folder| folder.join(".").is_dir()) {
        HarnessSpawnError::Missing(message)
    } else {
        not_started(message, err)
    }
}

fn not_started(message: String, err: &io::Error) -> HarnessSpawnError {
    match err.raw_os_error() {
        Some(libc::EAGAIN | libc::ENOMEM | libc::EMFILE | libc::ENFILE) => HarnessSpawnError::Resources(message),
        _ => HarnessSpawnError::Harness(message),
    }
}

impl HarnessProcess {
    pub(crate) fn launch(name: &str, cmd: Command, cgroup_dir: Option<&Path>) -> Result<Self, HarnessSpawnError> {
        let procs = cgroup_dir
            .map(cgroup::open_procs_for_exec)
            .transpose()
            .map_err(HarnessSpawnError::Cgroup)?;
        let folder = cmd.get_current_dir().map(Path::to_path_buf);
        let child = sys::spawn_harness_command(cmd, procs).map_err(|e| match e {
            sys::SpawnHarnessError::Cgroup(err) => HarnessSpawnError::Cgroup(err),
            sys::SpawnHarnessError::Spawn(err) => start_failure(name, &err, folder.as_deref()),
        })?;
        Self::from_child(name, child)
    }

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
            return Err(not_started(
                format!("could not set the pipes of harness {name} nonblocking: {e}"),
                &e,
            ));
        }
        let said = Arc::new(Mutex::new(Said::default()));
        let stderr = match child.stderr.take().map(|stderr| start_stderr_reader(stderr, &said)) {
            Some(Ok(kept)) => Some(kept),
            Some(Err(e)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(not_started(
                    format!("could not read the standard error of harness {name}: {e}"),
                    &e,
                ));
            }
            None => None,
        };
        let stop_reading = StopReading(Arc::clone(&said));
        let started = sys::start_time(child.id()).unwrap_or(0);
        Ok(Self {
            group: sys::GroupHandle::capture(child.id(), started),
            child,
            started,
            stdin: Some(stdin),
            stdout,
            write_buf: Vec::new(),
            read_buf: Vec::new(),
            scanned: 0,
            strict_json: false,
            fault: None,
            exited_at: None,
            said,
            stderr,
            stop_reading,
        })
    }

    /// Checks non-blockingly whether the harness child process itself has
    /// exited, even if a surviving descendant still holds its stdout pipe open.
    pub(crate) fn has_exited(&mut self) -> bool {
        if self.exited_at.is_some() {
            return true;
        }
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            self.exited_at = Some(Instant::now());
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

    pub(crate) fn exited_after_output(&mut self) -> bool {
        self.has_exited()
            && (self.exited_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(1))
                || !sys::ready_now(&self.stdout, rustix::event::PollFlags::IN)
                    .is_ok_and(|ready| ready.contains(rustix::event::PollFlags::IN)))
    }

    pub(crate) fn output_drained(&self) -> bool {
        self.read_buf.is_empty()
            && sys::ready_now(&self.stdout, rustix::event::PollFlags::IN).is_ok_and(|ready| ready.is_empty())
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

    /// Keeps why Lever gives up on a harness that still runs, so that its end
    /// does not count as the harness's own.
    pub(crate) fn refuse(&mut self, why: &'static str) {
        self.fault.get_or_insert(why);
    }

    /// Where what the harness writes on its standard error, and the lines
    /// on its standard output that are not a message, are kept.
    pub(crate) fn off_protocol(&self) -> OffProtocolTail {
        OffProtocolTail {
            said: Arc::clone(&self.said),
            stderr: self.stderr.as_ref().and_then(|fd| fd.try_clone().ok()),
        }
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
                    if !self.read_buf.is_empty() {
                        keep_said(&self.said, &self.read_buf);
                        self.read_buf.clear();
                        self.scanned = 0;
                    }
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

    pub(crate) fn require_json(&mut self) {
        self.strict_json = true;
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
                _ if self.strict_json => {
                    self.fault = Some("returned invalid JSON");
                    return;
                }
                _ => keep_said(&self.said, &[line.as_slice(), b"\n"].concat()),
            }
        }
        self.scanned = self.read_buf.len();
    }

    /// Kills the harness and every process it started but those in
    /// `keep_pids`, and reaps what exits, for up to a second.
    pub(crate) fn kill_tree(mut self, keep_pids: &[u32]) {
        if !self.read_buf.is_empty() {
            keep_said(&self.said, &self.read_buf);
        }
        let pid = self.child.id();
        sys::kill_captured_harness(pid, self.started, keep_pids, self.group.as_deref());
        self.stdin.take();
        if self.exited_at.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited_at = Some(Instant::now());
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if sys::cleanup_started().is_none() {
                sys::reap_orphans(keep_pids);
            }
            if Instant::now() >= deadline
                || !sys::GroupHandle::current(self.group.as_deref(), (pid, self.started)).unwrap_or(false)
                || sys::live_of_harness(pid, self.started, keep_pids).is_empty()
            {
                break;
            }
            sys::kill_captured_harness(pid, self.started, keep_pids, self.group.as_deref());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub(crate) fn finish_kill(mut self) {
        if !self.read_buf.is_empty() {
            keep_said(&self.said, &self.read_buf);
        }
        if self.exited_at.is_none() {
            let _ = self.child.try_wait();
        }
    }

    /// Closes the child's stdin pipe without stopping the process yet.
    pub(crate) fn close_stdin(&mut self) {
        self.stdin.take();
    }

    /// Closes the harness's stdin and hands back the process to be seen to
    /// its end on Lever's later wakes, or nothing when it has already ended.
    pub(crate) fn stop(mut self) -> Option<Departing> {
        self.stdin.take();
        if self.exited_at.is_some() {
            return None;
        }
        Some(Departing::new(self.child, self.stdout).holding(Box::new(self.stop_reading)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    impl HarnessProcess {
        pub(crate) fn replay_after_read_budget(&mut self, message: &Value) {
            let mut output = tempfile::tempfile().unwrap();
            writeln!(output, "{}\n{message}", " ".repeat(READ_BUDGET * 2)).unwrap();
            std::io::Seek::rewind(&mut output).unwrap();
            self.stdout = ChildStdout::from(OwnedFd::from(output));
        }
    }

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
    fn only_a_program_that_cannot_be_executed_is_missing() {
        let launch = |mut cmd: Command, folder: Option<&str>| {
            if let Some(folder) = folder {
                cmd.current_dir(folder);
            }
            HarnessProcess::launch("test", cmd, None).err().unwrap()
        };
        let missing = "/nonexistent/program";
        for (program, folder) in [(missing, None), (missing, Some("/")), ("/dev/null", None)] {
            let err = launch(Command::new(program), folder);
            assert!(matches!(err, HarnessSpawnError::Missing(_)), "{program}: {err}");
        }
        let err = launch(Command::new("true"), Some("/nonexistent"));
        assert!(matches!(err, HarnessSpawnError::Harness(_)), "{err}");
        let mut long = Command::new("true");
        long.arg("x".repeat(4 << 20));
        let err = launch(long, None);
        assert!(matches!(err, HarnessSpawnError::Harness(_)), "{err}");
    }

    #[test]
    fn only_a_system_without_room_says_that_a_start_can_pass() {
        let roomless = [libc::EAGAIN, libc::ENOMEM, libc::EMFILE, libc::ENFILE];
        for code in 1..=133 {
            let err = start_failure("test", &io::Error::from_raw_os_error(code), None);
            let passing = crate::harness::Failure::from(err).passing;
            assert_eq!(passing.is_some(), roomless.contains(&code), "{code}");
        }
    }

    #[test]
    fn the_kernel_limit_on_the_whole_environment_names_the_remedy_without_settings() {
        let mut cmd = Command::new("true");
        let value = "fixture".repeat(14_000);
        for i in 0..70 {
            cmd.env(format!("PRIVATE_{i}"), &value);
        }
        let error = HarnessProcess::launch("test", cmd, None).err().unwrap().to_string();
        assert!(error.contains("environment"), "{error}");
        assert!(error.contains("Shorten"), "{error}");
        assert!(!error.contains("PRIVATE"));
        assert!(!error.contains("fixture"));
    }

    #[test]
    fn what_a_harness_writes_outside_its_protocol_is_kept() {
        let mut process = harness(
            r#"echo 'Starting up'; echo '{"jsonrpc":"2.0"}'; echo 'no provider configured' >&2; printf 'last words'; exit 1"#,
        );
        let messages = run_out(&mut process);
        assert_eq!(messages, vec![serde_json::json!({ "jsonrpc": "2.0" })]);
        let said = process
            .off_protocol()
            .collect()
            .expect("the harness wrote outside its protocol");
        assert!(said.tail.contains("Starting up"), "{}", said.tail);
        assert!(said.tail.contains("no provider configured"), "{}", said.tail);
        assert!(said.tail.contains("last words"), "{}", said.tail);
        assert!(!said.tail.contains("jsonrpc"), "{}", said.tail);
    }

    #[test]
    fn only_the_end_of_a_long_standard_error_is_kept() {
        let mut process = harness("head -c 100000 /dev/zero | tr '\\0' a >&2; echo ' the end' >&2");
        run_out(&mut process);
        let said = process.off_protocol().collect().unwrap();
        assert_eq!(said.bytes, 100_009);
        assert!(said.tail.len() <= crate::harness::SAID_TAIL, "{}", said.tail.len());
        assert!(said.tail.ends_with("the end"), "{}", said.tail);
    }

    #[test]
    fn kill_tree_does_not_rescan_an_unverified_group() {
        use std::os::unix::process::CommandExt;

        if !sys::in_reaper_test() {
            return;
        }
        let child = |group| {
            Command::new("cat")
                .process_group(group)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut process = HarnessProcess::from_child("test", child(0)).ok().unwrap();
        let mut worker = child(i32::try_from(process.pid()).unwrap());
        process.group = None;
        process.close_stdin();
        run_out(&mut process);
        assert!(sys::GroupHandle::current(None, (process.pid(), process.started)).is_err());
        sys::take_process_scans_for_test();
        process.kill_tree(&[]);
        let scans = sys::take_process_scans_for_test();
        assert!(worker.wait().unwrap().success());
        assert!(scans <= 1, "{scans} process scans");
    }

    #[test]
    fn a_last_line_a_child_holds_open_is_kept_when_the_harness_is_ended() {
        let mut process = harness("printf 'half a line'; sleep 30");
        let deadline = Instant::now() + Duration::from_secs(5);
        while process.read_buf.is_empty() {
            assert!(Instant::now() < deadline, "the harness wrote nothing");
            process.read_messages(|_| {});
            std::thread::sleep(Duration::from_millis(5));
        }
        let tail = process.off_protocol();
        process.kill_tree(&[]);
        assert_eq!(tail.collect().unwrap().tail, "half a line");
    }

    #[test]
    fn collection_cannot_pass_a_reader_between_taking_and_keeping_stderr() {
        use std::os::unix::net::UnixStream;

        struct ObservedPipe<'a> {
            pipe: UnixStream,
            said: &'a Mutex<Said>,
            polled: std::cell::Cell<bool>,
        }

        impl AsRawFd for ObservedPipe<'_> {
            fn as_raw_fd(&self) -> RawFd {
                assert!(self.said.try_lock().is_ok());
                self.polled.set(true);
                self.pipe.as_raw_fd()
            }
        }

        impl Read for ObservedPipe<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = self.pipe.read(&mut buf[..4])?;
                if n > 0 {
                    assert!(
                        self.polled.replace(false),
                        "the reader must poll unlocked between chunks"
                    );
                    assert!(
                        matches!(self.said.try_lock(), Err(std::sync::TryLockError::WouldBlock)),
                        "the collector can miss bytes already taken from the pipe"
                    );
                }
                Ok(n)
            }
        }

        let (pipe, mut writer) = UnixStream::pair().unwrap();
        pipe.set_nonblocking(true).unwrap();
        let tail = OffProtocolTail {
            said: Arc::new(Mutex::new(Said::default())),
            stderr: Some(pipe.try_clone().unwrap().into()),
        };
        writer.write_all(b"last message").unwrap();
        drop(writer);
        let reader = ObservedPipe {
            pipe,
            said: &tail.said,
            polled: std::cell::Cell::new(false),
        };
        read_stderr(reader, &tail.said);
        let saved = tail.collect().unwrap();
        assert_eq!(saved.bytes, 12);
        assert_eq!(saved.tail, "last message");
    }

    #[test]
    fn what_a_child_holds_open_is_read_without_waiting() {
        let mut process = harness("echo 'bye' >&2; sleep 60 >/dev/null & exit 0");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !process.has_exited() {
            assert!(Instant::now() < deadline, "the harness never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        let tail = process.off_protocol();
        let started = Instant::now();
        let said = tail.collect().expect("the harness wrote on standard error");
        assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
        assert_eq!(said.tail, "bye");
        process.kill_tree(&[]);
    }

    #[test]
    fn a_harness_that_writes_nothing_else_has_nothing_kept() {
        let mut process = harness(r#"echo '{"jsonrpc":"2.0"}'"#);
        run_out(&mut process);
        assert!(process.off_protocol().collect().is_none());
    }
}

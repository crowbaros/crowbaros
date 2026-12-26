// SPDX-License-Identifier: MIT
//! Starts a command in a copy with `bwrap`, as root of namespaces of its own.
//!
//! [`Isolated::prepare`] has `bwrap` set the namespaces up and hold there,
//! and checks from outside that the process that will become the command is in
//! them, with the copy as its root. Only [`Isolated::release`] lets the
//! command start.
//!
//! What it holds on is its system call [`filter`], which it loads last, from a
//! pipe. All but the end of the filter is written before it starts and the
//! rest by `release`. When this process ends in between, the last instruction
//! is cut short and `bwrap` refuses the filter. `--block-fd` would not do: it
//! takes the end of its pipe for a yes.
//!
//! The filter lets `bwrap` go on, and it starts the command before its own
//! first process is done, so a [`hold`](super::hold) keeps the command back
//! until that process is.
//!
//! The kernel starts what `kernel.core_pattern` names as the machine's root,
//! outside the copy. It does so even at a core limit of 0 and refuses only at
//! exactly 1 (the pipe case in its `fs/coredump.c`), so `prepare` holds the
//! process to 1. What the command starts inherits that, no capability of the
//! copy raises it, and the filter refuses every change to it. A pattern that
//! names a socket, which Base's does not, would not look at the limit.
//!
//! A process that outlived a killed caller is found by its root, which is the
//! copy, and [`end_leftovers`] ends it before the copy is used again. So is a
//! `bwrap` that was still setting the copy up, by the folder it was given.

use super::filter;
use super::hold::Hold;
use crate::error::ActionError;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{AtFlags, FileType, statat};
use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd, retry_on_intr};
use rustix::pipe::{PipeFlags, pipe_with};
use rustix::process::{Pid, PidfdFlags, Resource, Rlimit, Signal, pidfd_open, pidfd_send_signal, prlimit};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub(super) const COVERED: [&str; 6] = ["dev", "home", "proc", "root", "run", "tmp"];

const BWRAP: &str = "/usr/bin/bwrap";

pub(super) type Start = fn() -> Command;

pub(super) fn bwrap() -> Command {
    Command::new(BWRAP)
}

const SETUP_LIMIT: Duration = Duration::from_secs(10);
const NO_CORE: Rlimit = Rlimit {
    current: Some(1),
    maximum: Some(1),
};
pub(super) const HELD_BACK: usize = 4;
const NAMESPACES: [&str; 7] = ["user", "mnt", "pid", "net", "ipc", "uts", "cgroup"];
const UNSHARED: [&str; 6] = [
    "--unshare-user",
    "--unshare-ipc",
    "--unshare-pid",
    "--unshare-net",
    "--unshare-uts",
    "--unshare-cgroup",
];
const CAPABILITIES: [&str; 11] = [
    "CAP_CHOWN",
    "CAP_DAC_OVERRIDE",
    "CAP_DAC_READ_SEARCH",
    "CAP_FOWNER",
    "CAP_FSETID",
    "CAP_KILL",
    "CAP_SETFCAP",
    "CAP_SETGID",
    "CAP_SETPCAP",
    "CAP_SETUID",
    "CAP_SYS_CHROOT",
];
const ENVIRONMENT: [(&str, &str); 7] = [
    ("HOME", "/root"),
    ("LANG", "C.UTF-8"),
    ("LOGNAME", "root"),
    ("PATH", "/usr/local/bin:/usr/local/sbin:/usr/bin:/usr/sbin:/bin:/sbin"),
    ("SHELL", "/bin/sh"),
    ("TERM", "dumb"),
    ("USER", "root"),
];

static STARTING: Mutex<()> = Mutex::new(());

fn unavailable(why: impl std::fmt::Display) -> ActionError {
    ActionError::unavailable(format!(
        "Isolation is unavailable, so the command did not run anywhere: {why}"
    ))
}

pub(super) struct Isolated {
    pub(super) child: Child,
    init: OwnedFd,
    gate: Option<(Gate, Hold)>,
    status: File,
}

struct Gate {
    pipe: File,
    rest: Vec<u8>,
}

pub(super) enum Ended {
    Exited(i32),
    NeverStarted,
    Unknown,
}

fn inherited_files() -> Result<(), ActionError> {
    let listed = fs::read_dir("/proc/self/fdinfo").map_err(unavailable)?;
    for entry in listed {
        let name = entry.map_err(unavailable)?.file_name();
        let number = name.to_string_lossy().into_owned();
        if matches!(number.as_str(), "0" | "1" | "2") {
            continue;
        }
        let info = match fs::read_to_string(Path::new("/proc/self/fdinfo").join(&name)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            other => other.map_err(unavailable)?,
        };
        let flags = info
            .lines()
            .find_map(|line| line.strip_prefix("flags:"))
            .and_then(|flags| i32::from_str_radix(flags.trim(), 8).ok())
            .ok_or_else(|| unavailable("the open files could not be read."))?;
        if flags & libc::O_CLOEXEC == 0 {
            return Err(unavailable(format!(
                "this program was given an open file, number {number}, that the command would be given too."
            )));
        }
    }
    Ok(())
}

fn arguments(command: &mut Command, root: &Path, folder: &str, argv: &[String]) {
    command
        .args(UNSHARED)
        .args(["--disable-userns", "--die-with-parent", "--new-session"])
        .args(["--uid", "0", "--gid", "0", "--clearenv"]);
    for (name, value) in ENVIRONMENT {
        command.args(["--setenv", name, value]);
    }
    for capability in CAPABILITIES {
        command.args(["--cap-add", capability]);
    }
    command.arg("--bind").arg(root).arg("/");
    for name in COVERED {
        let over: &[&str] = match name {
            "dev" => &["--dev"],
            "proc" => &["--proc"],
            "tmp" => &["--perms", "1777", "--tmpfs"],
            _ => &["--tmpfs"],
        };
        command.args(over).arg(format!("/{name}"));
    }
    command.args(["--chdir", folder, "--"]).args(argv);
}

fn given(command: &mut Command, option: &str, file: &OwnedFd) {
    command.args([option, &file.as_raw_fd().to_string()]);
}

impl Isolated {
    pub(super) fn prepare(
        bwrap: Start,
        (copy, root): (&File, &Path),
        folder: &str,
        argv: &[String],
    ) -> Result<Self, ActionError> {
        for name in COVERED {
            let is_folder = statat(copy, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|stat| FileType::from_raw_mode(stat.st_mode).is_dir());
            if !is_folder {
                return Err(ActionError::corrupt_state(format!(
                    "This system copy lost its /{name} folder, so nothing can run in it. Discard it."
                )));
            }
        }
        let mut held =
            filter::program().ok_or_else(|| unavailable("it is not made for this processor's architecture."))?;
        let rest = held.split_off(held.len() - HELD_BACK);
        let alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        inherited_files()?;
        let pipe = || pipe_with(PipeFlags::CLOEXEC).map_err(unavailable);
        let (status, status_end) = pipe()?;
        let (gate_end, gate) = pipe()?;
        let mut pipe = File::from(gate);
        pipe.write_all(&held).map_err(unavailable)?;

        let mut command = bwrap();
        command
            .env_clear()
            .current_dir("/")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (option, file) in [("--json-status-fd", &status_end), ("--seccomp", &gate_end)] {
            let flags = fcntl_getfd(file).map_err(unavailable)?;
            fcntl_setfd(file, flags.difference(FdFlags::CLOEXEC)).map_err(unavailable)?;
            given(&mut command, option, file);
        }
        arguments(&mut command, root, folder, argv);
        let child = command
            .spawn()
            .map_err(|error| unavailable(format!("bubblewrap could not start: {error}.")))?;
        drop((status_end, gate_end));
        drop(alone);
        Self::prove(child, copy, status.into(), Gate { pipe, rest })
    }

    fn prove(mut child: Child, copy: &File, mut status: File, gate: Gate) -> Result<Self, ActionError> {
        let deadline = Instant::now() + SETUP_LIMIT;
        let proof = started(&mut child, &mut status, deadline).and_then(|number| {
            let held = Pid::from_raw(number)?;
            let init = pidfd_open(held, PidfdFlags::empty()).ok()?;
            let process = format!("/proc/{number}");
            loop {
                if apart(Path::new(&process), copy)
                    && let Some(hold) = Hold::new(Path::new(&process))
                {
                    return Some((held, init, hold));
                }
                if Instant::now() > deadline || child.try_wait().ok()?.is_some() {
                    let _ = pidfd_send_signal(&init, Signal::KILL);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        });
        match proof {
            Some((held, init, hold)) => {
                let isolated = Self {
                    child,
                    init,
                    gate: Some((gate, hold)),
                    status,
                };
                prlimit(Some(held), Resource::Core, NO_CORE)
                    .map_err(|error| unavailable(format!("a crash could leave a core on the system: {error}.")))?;
                Ok(isolated)
            }
            None => {
                let _ = child.kill();
                let _ = child.wait();
                drop(gate);
                Err(unavailable(said(&mut child)))
            }
        }
    }

    /// Lets the command start once its isolation is whole, or leaves it held when
    /// `stop` says so first.
    pub(super) fn release(&mut self, stop: &dyn Fn() -> bool) -> Result<(), ActionError> {
        let Some(hold) = self.open_gate()? else {
            return Ok(());
        };
        let deadline = Instant::now() + SETUP_LIMIT;
        loop {
            let settled = hold.settled();
            if stop() {
                return Ok(());
            }
            if let Some(status) = self.child.try_wait().map_err(unavailable)? {
                self.end();
                return match status.code() {
                    Some(code) if code != 0 => Ok(()),
                    _ => Err(unavailable("bubblewrap ended before it was done.")),
                };
            }
            if settled {
                return hold.let_go().map_err(|error| {
                    ActionError::io(format!(
                        "The command in the system copy could not be followed: {error}. \
                         It may have run and changed the copy."
                    ))
                });
            }
            if Instant::now() > deadline {
                return Err(unavailable("bubblewrap did not finish setting it up."));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(super) fn open_gate(&mut self) -> Result<Option<Hold>, ActionError> {
        let Some((mut gate, hold)) = self.gate.take() else {
            return Ok(None);
        };
        gate.pipe.write_all(&gate.rest).map_err(unavailable)?;
        Ok(Some(hold))
    }

    pub(super) fn end(&mut self) {
        let _ = pidfd_send_signal(&self.init, Signal::KILL);
        let _ = self.child.wait();
        let _ = retry_on_intr(|| poll(&mut [PollFd::new(&self.init, PollFlags::IN)], None));
    }

    pub(super) fn ended(&mut self) -> Ended {
        let mut text = String::new();
        let _ = rustix::io::ioctl_fionbio(&self.status, true);
        let _ = self.status.read_to_string(&mut text);
        if let Some(status) = text.lines().find_map(|line| number(line, "exit-code")) {
            return Ended::Exited(status);
        }
        match self.child.wait() {
            Ok(status) if status.code().is_some_and(|code| code != 0) => Ended::NeverStarted,
            _ => Ended::Unknown,
        }
    }
}

impl Drop for Isolated {
    fn drop(&mut self) {
        self.end();
    }
}

fn number(line: &str, name: &str) -> Option<i32> {
    let said: Value = serde_json::from_str(line).ok()?;
    i32::try_from(said.get(name)?.as_i64()?).ok()
}

fn started(child: &mut Child, status: &mut File, deadline: Instant) -> Option<i32> {
    loop {
        if let Some(number) = number(&next_line(child, status, deadline)?, "child-pid") {
            return Some(number);
        }
    }
}

fn next_line(child: &mut Child, status: &mut File, deadline: Instant) -> Option<String> {
    let _ = rustix::io::ioctl_fionbio(&*status, true);
    let mut line = Vec::new();
    loop {
        let mut byte = [0];
        match status.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => return String::from_utf8(line).ok(),
            Ok(1) if line.len() < 4096 => line.push(byte[0]),
            Ok(_) => return None,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline || child.try_wait().ok()?.is_some() {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
}

fn apart(process: &Path, copy: &File) -> bool {
    let namespace = |process: &Path, name: &str| fs::read_link(process.join("ns").join(name)).ok();
    let own = Path::new("/proc/self");
    let separate = NAMESPACES.iter().all(|name| {
        let (theirs, ours) = (namespace(process, name), namespace(own, name));
        theirs.is_some() && ours.is_some() && theirs != ours
    });
    separate && rooted_in(process, copy)
}

fn is_copy(path: &Path, copy: &File) -> bool {
    let place = |meta: fs::Metadata| (meta.dev(), meta.ino());
    let found = fs::metadata(path).map(place).ok();
    found.is_some() && found == copy.metadata().map(place).ok()
}

fn rooted_in(process: &Path, copy: &File) -> bool {
    is_copy(&process.join("root/."), copy)
}

fn setting_up(process: &Path, copy: &File) -> bool {
    let read = |name: &str| fs::read(process.join(name)).unwrap_or_default();
    let words = if read("comm") == b"bwrap\n" {
        read("cmdline")
    } else {
        Vec::new()
    };
    let words = words.split(|byte| *byte == 0).take_while(|word| *word != b"--");
    let words: Vec<_> = words.collect();
    words
        .windows(2)
        .any(|pair| pair[0] == b"--bind" && is_copy(Path::new(OsStr::from_bytes(pair[1])), copy))
}

pub(super) fn end_leftovers(copy: &File) -> Result<(), ActionError> {
    let io = |error| {
        ActionError::io(format!(
            "Could not look for what still runs in the system copy: {error}"
        ))
    };
    let mut ending = Vec::new();
    for entry in fs::read_dir("/proc").map_err(io)?.flatten() {
        let number = entry.file_name().to_str().and_then(|name| name.parse().ok());
        let Some(process) = number.and_then(Pid::from_raw) else {
            continue;
        };
        let uses_copy = || rooted_in(&entry.path(), copy) || setting_up(&entry.path(), copy);
        if uses_copy()
            && let Ok(process) = pidfd_open(process, PidfdFlags::empty())
            && uses_copy()
            && pidfd_send_signal(&process, Signal::KILL).is_ok()
        {
            ending.push(process);
        }
    }
    let limit = Timespec { tv_sec: 5, tv_nsec: 0 };
    for process in &ending {
        if retry_on_intr(|| poll(&mut [PollFd::new(process, PollFlags::IN)], Some(&limit))) != Ok(1) {
            return Err(ActionError::conflict(
                "A process in this system copy has not ended yet. Try again.",
            ));
        }
    }
    Ok(())
}

fn said(child: &mut Child) -> String {
    let mut text = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(2048).read_to_end(&mut text);
    }
    let text = String::from_utf8_lossy(&text);
    match text.lines().next_back().map(str::trim).filter(|line| !line.is_empty()) {
        Some(line) => line.strip_prefix("bwrap: ").unwrap_or(line).to_owned(),
        None => "bubblewrap did not set it up.".to_owned(),
    }
}

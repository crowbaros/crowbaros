//! Child process spawning into process groups / cgroups and bounded command execution.

use super::fds::{nonblocking_pipe, poll, set_nonblocking};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Error from spawning a child into a control group, distinguishing cgroup
/// placement failures (where Lever logs and falls back to spawning without a
/// cgroup) from errors starting the program itself.
#[derive(Debug)]
pub enum SpawnHarnessError {
    Cgroup(io::Error),
    Spawn(io::Error),
}

pub(crate) fn image_confinement_available() -> bool {
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0_usize,
            linux_raw_sys::landlock::LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    abi >= 3
}

pub(crate) fn confine_image_command(cmd: &mut Command, staging: &Path, writable: &[&Path]) -> io::Result<()> {
    use linux_raw_sys::landlock::*;
    use rustix::fs::{Mode, OFlags, open};
    use std::os::fd::FromRawFd;

    const READ: u32 = LANDLOCK_ACCESS_FS_READ_DIR | LANDLOCK_ACCESS_FS_READ_FILE;
    const WRITE: u32 = LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE;
    const RUNTIME: u32 = READ
        | WRITE
        | LANDLOCK_ACCESS_FS_MAKE_DIR
        | LANDLOCK_ACCESS_FS_MAKE_REG
        | LANDLOCK_ACCESS_FS_REMOVE_FILE
        | LANDLOCK_ACCESS_FS_REMOVE_DIR
        | LANDLOCK_ACCESS_FS_REFER;
    const EXECUTABLE: u32 = LANDLOCK_ACCESS_FS_EXECUTE | LANDLOCK_ACCESS_FS_READ_FILE;
    const HANDLED: u64 = (RUNTIME
        | LANDLOCK_ACCESS_FS_EXECUTE
        | LANDLOCK_ACCESS_FS_MAKE_CHAR
        | LANDLOCK_ACCESS_FS_MAKE_BLOCK
        | LANDLOCK_ACCESS_FS_MAKE_SOCK
        | LANDLOCK_ACCESS_FS_MAKE_FIFO
        | LANDLOCK_ACCESS_FS_MAKE_SYM) as u64;

    let fd = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &HANDLED, size_of::<u64>(), 0_u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let rules = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    let allow = |path: &Path, access: u32| -> io::Result<()> {
        let parent = open(path, OFlags::PATH | OFlags::CLOEXEC, Mode::empty())?;
        let rule = landlock_path_beneath_attr {
            allowed_access: u64::from(access),
            parent_fd: parent.as_raw_fd(),
        };
        if unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                rules.as_raw_fd(),
                landlock_rule_type::LANDLOCK_RULE_PATH_BENEATH as u32,
                &rule,
                0_u32,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    };
    allow(Path::new(cmd.get_program()), EXECUTABLE)?;
    allow(staging, READ)?;
    for dir in writable {
        allow(dir, RUNTIME)?;
    }
    for (path, access) in [
        ("/lib64/ld-linux-x86-64.so.2", EXECUTABLE),
        ("/lib/ld-linux-aarch64.so.1", EXECUTABLE),
        ("/usr/lib", READ),
        ("/usr/lib64", READ),
        ("/lib", READ),
        ("/lib64", READ),
        ("/etc/ld.so.cache", LANDLOCK_ACCESS_FS_READ_FILE),
        ("/etc/resolv.conf", LANDLOCK_ACCESS_FS_READ_FILE),
        ("/etc/nsswitch.conf", LANDLOCK_ACCESS_FS_READ_FILE),
        ("/etc/hosts", LANDLOCK_ACCESS_FS_READ_FILE),
        ("/etc/localtime", LANDLOCK_ACCESS_FS_READ_FILE),
        ("/etc/ssl/certs", READ),
        ("/etc/ca-certificates", READ),
        ("/usr/share/ca-certificates", READ),
        ("/usr/share/zoneinfo", READ),
        (
            "/dev/null",
            LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_WRITE_FILE,
        ),
        ("/dev/urandom", LANDLOCK_ACCESS_FS_READ_FILE),
    ] {
        if let Err(e) = allow(Path::new(path), access)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
    }
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) < 0
                || libc::syscall(libc::SYS_landlock_restrict_self, rules.as_raw_fd(), 0_u32) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(())
}

struct PreparedCgroup {
    procs: File,
    err_pipe: (OwnedFd, OwnedFd),
}

enum ChildOwner {
    Harness,
    Worker(Option<Instant>),
}

impl ChildOwner {
    fn spawn(self, start: impl FnOnce() -> io::Result<Child>) -> io::Result<Child> {
        let mut workers = worker_children();
        if let Self::Worker(Some(deadline)) = self
            && deadline <= Instant::now()
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let child = start()?;
        if matches!(self, Self::Worker(_)) {
            workers.push(child.id());
        }
        Ok(child)
    }
}

fn prepare_cgroup_exec(cgroup_procs: Option<File>) -> Result<Option<PreparedCgroup>, SpawnHarnessError> {
    let Some(procs) = cgroup_procs else {
        return Ok(None);
    };
    let err_pipe = nonblocking_pipe().map_err(SpawnHarnessError::Cgroup)?;
    Ok(Some(PreparedCgroup { procs, err_pipe }))
}

/// Spawns `cmd` as the leader of its own session and POSIX process group,
/// arranged so the kernel sends `SIGTERM` to the child if Lever dies
/// unexpectedly, and optionally placed into `cgroup` before `exec`.
fn spawn_command_with_cgroup(
    mut cmd: Command,
    cgroup: Option<PreparedCgroup>,
    owner: ChildOwner,
) -> Result<Child, SpawnHarnessError> {
    // SAFETY: `getpid` cannot fail.
    let parent_pid = unsafe { libc::getpid() };
    let procs_fd = cgroup.as_ref().map(|cg| cg.procs.as_raw_fd());
    let err_write_fd = cgroup.as_ref().map(|cg| cg.err_pipe.1.as_raw_fd());

    // SAFETY: `prctl`, `getppid`, `_exit`, `setsid`, `write`, and
    // `__errno_location` are async-signal-safe.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(io::Error::last_os_error());
            }
            // Exit directly if parent already died because Lever's SIGTERM handler only writes to a pipe.
            if libc::getppid() != parent_pid {
                libc::_exit(128 + libc::SIGTERM);
            }
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(fd) = procs_fd {
                let bytes = b"0\n";
                let mut written = 0usize;
                while written < bytes.len() {
                    let n = libc::write(fd, bytes[written..].as_ptr().cast(), bytes.len() - written);
                    if n < 0 {
                        let code = *libc::__errno_location();
                        if code == libc::EINTR {
                            continue;
                        }
                        if let Some(ew) = err_write_fd {
                            let raw = code.to_ne_bytes();
                            let _ = libc::write(ew, raw.as_ptr().cast(), raw.len());
                        }
                        return Err(io::Error::from_raw_os_error(code));
                    }
                    if n == 0 {
                        let code = libc::EIO;
                        if let Some(ew) = err_write_fd {
                            let raw = code.to_ne_bytes();
                            let _ = libc::write(ew, raw.as_ptr().cast(), raw.len());
                        }
                        return Err(io::Error::from_raw_os_error(code));
                    }
                    written += n as usize;
                }
            }
            Ok(())
        });
    }

    let spawn_result = owner.spawn(|| cmd.spawn());
    let err_pipe = cgroup.map(|cg| {
        drop(cg.procs);
        cg.err_pipe
    });
    match spawn_result {
        Ok(child) => Ok(child),
        Err(err) => {
            if let Some((err_read, err_write)) = err_pipe {
                drop(err_write);
                let mut buf = [0u8; 4];
                let n = loop {
                    // SAFETY: reading from an owned non-blocking pipe descriptor.
                    let rc = unsafe { libc::read(err_read.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                    if rc < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break rc;
                };
                if n == 4 {
                    let code = i32::from_ne_bytes(buf);
                    return Err(SpawnHarnessError::Cgroup(io::Error::from_raw_os_error(code)));
                }
            }
            Err(SpawnHarnessError::Spawn(err))
        }
    }
}

/// Spawns a harness child with piped stdin, stdout, and stderr, in its own
/// session and POSIX process group, optionally placed before `exec` in the control group
/// whose opened `cgroup.procs` is `cgroup_procs`, and arranged so the kernel
/// sends `SIGTERM` to the child if Lever dies unexpectedly.
pub fn spawn_harness_in_cgroup(
    program: &str,
    args: &[String],
    env_set: &[(String, String)],
    env_remove: &[&str],
    cgroup_procs: Option<File>,
) -> Result<Child, SpawnHarnessError> {
    spawn_harness_in_cgroup_cwd(program, args, env_set, env_remove, None, cgroup_procs)
}

/// Like [`spawn_harness_in_cgroup`], also setting the child's working
/// directory when `cwd` is `Some`.
pub fn spawn_harness_in_cgroup_cwd(
    program: &str,
    args: &[String],
    env_set: &[(String, String)],
    env_remove: &[&str],
    cwd: Option<&Path>,
    cgroup_procs: Option<File>,
) -> Result<Child, SpawnHarnessError> {
    let mut cmd = harness_command(program, args, env_set, env_remove);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    spawn_harness_command(cmd, cgroup_procs)
}

pub(crate) fn spawn_harness_command(mut cmd: Command, cgroup_procs: Option<File>) -> Result<Child, SpawnHarnessError> {
    cmd.stderr(Stdio::piped());
    spawn_command_with_cgroup(cmd, prepare_cgroup_exec(cgroup_procs)?, ChildOwner::Harness)
}

/// Spawns a harness child with piped stdin, stdout, and stderr, arranged
/// so the kernel sends `SIGTERM` to the child if Lever dies unexpectedly.
#[cfg(test)]
pub(crate) fn spawn_harness(
    program: &str,
    args: &[String],
    env_set: &[(String, String)],
    env_remove: &[&str],
) -> io::Result<Child> {
    spawn_harness_in_cgroup(program, args, env_set, env_remove, None).map_err(|err| match err {
        SpawnHarnessError::Cgroup(e) | SpawnHarnessError::Spawn(e) => e,
    })
}

/// A harness command with piped stdin and stdout and the given environment.
pub fn harness_command(program: &str, args: &[String], env_set: &[(String, String)], env_remove: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_remove(super::ENV_WAYLAND_DISPLAY)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for key in env_remove {
        cmd.env_remove(key);
    }
    for (key, value) in env_set {
        cmd.env(key, value);
    }
    cmd
}

/// Children a worker thread started and waits for itself. Lever's main loop
/// neither reaps them nor counts them as its harness's: they are not its to
/// wait for or to end.
static WORKER_CHILDREN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub(super) fn worker_children() -> std::sync::MutexGuard<'static, Vec<u32>> {
    WORKER_CHILDREN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A child a worker thread owns: started so Lever's reaper and harness stop
/// pass it by, and ended and waited for when dropped.
pub struct WorkerChild {
    child: Child,
    done: bool,
}

impl WorkerChild {
    /// Starts `cmd` as a worker's child that ends when Lever does. The
    /// registry is held while it starts, so the reaper never sees the child
    /// before it is known.
    pub fn spawn(cmd: Command) -> io::Result<Self> {
        Self::spawn_in_cgroup(cmd, None).map_err(|err| match err {
            SpawnHarnessError::Cgroup(e) | SpawnHarnessError::Spawn(e) => e,
        })
    }

    /// Starts `cmd` as a worker's child in its own session and process group,
    /// optionally placed before `exec` in the control group whose opened
    /// `cgroup.procs` is `cgroup_procs`, and arranged so the child ends when
    /// Lever does.
    pub fn spawn_in_cgroup(cmd: Command, cgroup_procs: Option<File>) -> Result<Self, SpawnHarnessError> {
        Self::spawn_in_cgroup_before(cmd, cgroup_procs, None)
    }

    pub(crate) fn spawn_in_cgroup_before(
        cmd: Command,
        cgroup_procs: Option<File>,
        deadline: Option<Instant>,
    ) -> Result<Self, SpawnHarnessError> {
        let cgroup = prepare_cgroup_exec(cgroup_procs)?;
        let child = spawn_command_with_cgroup(cmd, cgroup, ChildOwner::Worker(deadline))?;
        Ok(Self { child, done: false })
    }

    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Waits up to `grace` for the child to end, then ends it: `SIGTERM`,
    /// another `grace`, then `SIGKILL`. Returns how it ended.
    pub fn finish(&mut self, grace: Duration) -> Option<std::process::ExitStatus> {
        if self.done {
            return None;
        }
        self.done = true;
        let group = -(self.child.id() as libc::pid_t);
        if let Some(status) = wait_until(&mut self.child, Instant::now() + grace) {
            let deadline = Instant::now() + grace;
            // SAFETY: probing the child's own process group with no signal.
            let left = || unsafe { libc::kill(group, 0) } == 0;
            while left() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if left() {
                // SAFETY: signalling the child's own process group.
                unsafe { libc::kill(group, libc::SIGKILL) };
            }
            worker_children().retain(|&pid| pid != self.child.id());
            return Some(status);
        }
        // SAFETY: signalling the child's own process group.
        unsafe { libc::kill(group, libc::SIGTERM) };
        let status = wait_until(&mut self.child, Instant::now() + grace);
        // SIGKILL the whole process group after grace so SIGTERM-ignoring descendants do not survive.
        // SAFETY: signalling the child's own process group.
        unsafe { libc::kill(group, libc::SIGKILL) };
        let status = status.or_else(|| self.child.wait().ok());
        worker_children().retain(|&pid| pid != self.child.id());
        status
    }
}

impl Drop for WorkerChild {
    fn drop(&mut self) {
        self.finish(Duration::from_millis(300));
    }
}

fn wait_until(child: &mut Child, deadline: Instant) -> Option<std::process::ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => return None,
        }
    }
}

/// The error a bounded run gives when it runs out of time.
pub const TIMED_OUT: &str = "timed out";

/// What a bounded one-shot command printed.
#[derive(Debug)]
pub struct BoundedOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
}

/// Runs `cmd` as a worker's child with no stdin, reading its stdout until it
/// closes. The child is ended when `timeout` passes or it prints more than
/// `max_stdout` bytes, and the run is then an error.
pub fn bounded_output(cmd: Command, timeout: Duration, max_stdout: usize) -> Result<BoundedOutput, String> {
    bounded_output_until(cmd, timeout, max_stdout, None)
}

pub(crate) fn bounded_output_until(
    cmd: Command,
    timeout: Duration,
    max_stdout: usize,
    cancel: Option<std::os::fd::BorrowedFd<'_>>,
) -> Result<BoundedOutput, String> {
    bounded_exchange_until(cmd, None, timeout, max_stdout, cancel)
}

fn told(input: &[u8]) -> io::Result<std::fs::File> {
    let fd = rustix::fs::memfd_create("crowbar-lever-input", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut file = std::fs::File::from(fd);
    io::Write::write_all(&mut file, input)?;
    io::Seek::rewind(&mut file)?;
    Ok(file)
}

/// As [`bounded_output_until`], for a command told `input` on its stdin, which
/// is a file in memory, so that handing it over never waits on the command.
pub(crate) fn bounded_exchange_until(
    mut cmd: Command,
    input: Option<&[u8]>,
    timeout: Duration,
    max_stdout: usize,
    cancel: Option<std::os::fd::BorrowedFd<'_>>,
) -> Result<BoundedOutput, String> {
    let mut cancellation = libc::pollfd {
        fd: cancel.map_or(-1, |fd| fd.as_raw_fd()),
        events: libc::POLLIN,
        revents: 0,
    };
    if cancel.is_some()
        && poll(std::slice::from_mut(&mut cancellation), 0).map_err(|e| format!("poll failed: {e}"))? != 0
    {
        return Err("cancelled".into());
    }
    let stdin = match input {
        Some(input) => told(input).map_err(|e| format!("could not write: {e}"))?.into(),
        None => Stdio::null(),
    };
    cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = WorkerChild::spawn(cmd).map_err(|e| format!("could not start: {e}"))?;
    let mut stdout = child.child().stdout.take().ok_or("no stdout pipe")?;
    set_nonblocking(stdout.as_raw_fd()).map_err(|e| format!("could not set stdout nonblocking: {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(TIMED_OUT.to_string());
        };
        let mut pfd = [
            libc::pollfd {
                fd: stdout.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            cancellation,
        ];
        let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
        poll(&mut pfd, timeout_ms).map_err(|e| format!("poll failed: {e}"))?;
        if pfd[1].revents != 0 {
            child.finish(Duration::ZERO);
            return Err("cancelled".into());
        }
        match std::io::Read::read(&mut stdout, &mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&chunk[..n]);
                if out.len() > max_stdout {
                    return Err("printed too much".to_string());
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(format!("could not read: {e}")),
        }
    }
    drop(stdout);
    let grace = deadline
        .checked_duration_since(Instant::now())
        .unwrap_or_default()
        .min(Duration::from_millis(300));
    let status = child.finish(grace);
    Ok(BoundedOutput {
        success: status.is_some_and(|s| s.success()),
        stdout: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reaper_cannot_take_a_child_while_spawn_collects_a_failed_exec() {
        for owner in [ChildOwner::Harness, ChildOwner::Worker(None)] {
            let error = owner
                .spawn(|| {
                    assert!(matches!(
                        WORKER_CHILDREN.try_lock(),
                        Err(std::sync::TryLockError::WouldBlock)
                    ));
                    Err(io::ErrorKind::ArgumentListTooLong.into())
                })
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::ArgumentListTooLong);
        }
    }
}

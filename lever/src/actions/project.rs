use super::{INVOKE_TIMEOUT, SpawnHarnessError, WorkerChild, set_child_env};
use crate::cgroup::ProjectActionGroup;
use crate::project::copies;
use crate::sys;
use crowbar_protocol::lever::{CopyFolder, ProjectCopy, ProjectScriptRun, ProjectScriptStatus as Status};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const OUTPUT_LIMIT: usize = 32 * 1024;
const GROUP_FAILED: &str = "Could not start in the action’s control group. Check the thread and its permissions.";
const FOLDER_FAILED: &str =
    "The project folder or copy is missing or was replaced. Check the destination and try again.";

pub(crate) struct Script {
    pub(crate) run: ProjectScriptRun,
    pub(crate) source: CopyFolder,
    pub(crate) destination: CopyFolder,
    pub(crate) copy: Option<Box<ProjectCopy>>,
    pub(crate) group: PathBuf,
    pub(crate) wayland_display: Option<PathBuf>,
}

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    truncated: bool,
    closed: bool,
}

impl Output {
    fn read(&mut self, pipe: &mut impl Read) -> io::Result<()> {
        let mut buf = [0; 8192];
        for _ in 0..8 {
            match pipe.read(&mut buf) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(n) => {
                    let take = n.min(OUTPUT_LIMIT - self.bytes.len());
                    self.bytes.extend_from_slice(&buf[..take]);
                    self.truncated |= take < n;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    fn poll(&self, pipe: &impl AsRawFd) -> libc::pollfd {
        libc::pollfd {
            fd: if self.closed { -1 } else { pipe.as_raw_fd() },
            events: libc::POLLIN,
            revents: 0,
        }
    }

    fn snapshot(&self) -> (String, bool) {
        let mut text = String::from_utf8_lossy(&self.bytes).into_owned();
        let truncated = self.truncated || text.len() > OUTPUT_LIMIT;
        text.truncate(text.floor_char_boundary(OUTPUT_LIMIT));
        (text, truncated)
    }
}

fn elapsed(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn failed(run: &mut ProjectScriptRun, status: Status, diagnostic: impl Into<String>) {
    run.status = status;
    run.diagnostic = Some(diagnostic.into());
}

fn collect(
    worker: &mut WorkerChild,
    run: &mut ProjectScriptRun,
    start: Instant,
    timeout: Duration,
    cancel: &AtomicBool,
    mut report: impl FnMut(&ProjectScriptRun),
) -> io::Result<()> {
    let pipe_error = || io::Error::other("Missing command output.");
    let mut stdout = worker.child().stdout.take().ok_or_else(pipe_error)?;
    let mut stderr = worker.child().stderr.take().ok_or_else(pipe_error)?;
    sys::set_nonblocking(stdout.as_raw_fd())?;
    sys::set_nonblocking(stderr.as_raw_fd())?;
    let mut out = Output::default();
    let mut err = Output::default();
    let mut next = start;
    run.status = Status::Running;
    loop {
        out.read(&mut stdout)?;
        err.read(&mut stderr)?;
        if cancel.load(Ordering::Acquire) {
            failed(
                run,
                Status::Stopped,
                "The action was stopped. Check any files it wrote.",
            );
            break;
        }
        if let Some(status) = worker.child().try_wait()? {
            run.exit_code = status.code();
            run.signal = status.signal();
            if status.success() {
                run.status = Status::Succeeded;
            } else {
                failed(
                    run,
                    Status::Failed,
                    format!("The command failed ({status}). Check its output before retrying."),
                );
            }
            break;
        }
        if start.elapsed() >= timeout {
            failed(
                run,
                Status::TimedOut,
                "The action reached its time limit. Check the files and output before retrying.",
            );
            break;
        }
        if Instant::now() >= next {
            run.elapsed_ms = elapsed(start);
            (run.stdout, run.stdout_truncated) = out.snapshot();
            (run.stderr, run.stderr_truncated) = err.snapshot();
            report(run);
            next = Instant::now() + Duration::from_millis(250);
        }
        sys::poll(&mut [out.poll(&stdout), err.poll(&stderr)], 25)?;
    }
    worker.finish(Duration::ZERO);
    out.read(&mut stdout)?;
    err.read(&mut stderr)?;
    (run.stdout, run.stdout_truncated) = out.snapshot();
    (run.stderr, run.stderr_truncated) = err.snapshot();
    Ok(())
}

impl Script {
    pub(crate) fn run(self, cancel: &AtomicBool, report: impl FnMut(&ProjectScriptRun)) -> ProjectScriptRun {
        self.run_with_limit(INVOKE_TIMEOUT, cancel, report)
    }

    fn run_with_limit(
        mut self,
        timeout: Duration,
        cancel: &AtomicBool,
        report: impl FnMut(&ProjectScriptRun),
    ) -> ProjectScriptRun {
        let start = Instant::now();
        if let Err(reason) = self.execute(start, timeout, cancel, report) {
            failed(&mut self.run, Status::Failed, reason);
        }
        if self.run.setup
            && let Some(message) = &mut self.run.diagnostic
        {
            message.push_str(" Setup did not finish. The copy is kept. Review its contents and retry setup there.");
        }
        self.run.elapsed_ms = elapsed(start);
        self.run
    }

    fn execute(
        &mut self,
        start: Instant,
        timeout: Duration,
        cancel: &AtomicBool,
        report: impl FnMut(&ProjectScriptRun),
    ) -> Result<(), &'static str> {
        let (mut group, procs) =
            ProjectActionGroup::open(&self.group, self.run.thread_id.is_none()).map_err(|_| GROUP_FAILED)?;
        if let Some(copy) = &self.copy {
            copies::verify_launch(copy).map_err(|_| FOLDER_FAILED)?;
        } else {
            copies::verify(&self.source).map_err(|_| FOLDER_FAILED)?;
        }
        let cwd = copies::verify(&self.destination).map_err(|_| FOLDER_FAILED)?;
        if cancel.load(Ordering::Acquire) {
            failed(
                &mut self.run,
                Status::Stopped,
                "The action was stopped before it began.",
            );
            return Ok(());
        }
        if start.elapsed() >= timeout {
            failed(
                &mut self.run,
                Status::TimedOut,
                "The action timed out while checking the folder. Check the destination and try again.",
            );
            return Ok(());
        }
        let mut command = Command::new("/bin/sh");
        command.env_clear();
        for name in [
            "HOME",
            "USER",
            "LOGNAME",
            "PATH",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "TZ",
            "XDG_RUNTIME_DIR",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let owner = self.run.thread_id.as_deref().unwrap_or(&self.run.run_id);
        set_child_env(&mut command, Some(owner), self.wayland_display.as_deref());
        command
            .args(["-c", "--", &self.run.command, "project-action"])
            .current_dir(format!("/proc/self/fd/{}", cwd.as_raw_fd()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = WorkerChild::spawn_in_cgroup(command, Some(procs)).map_err(|err| match err {
            SpawnHarnessError::Cgroup(_) => GROUP_FAILED,
            SpawnHarnessError::Spawn(_) => {
                "Could not start the shell in the selected folder. Check the folder and command."
            }
        })?;
        let result = collect(&mut child, &mut self.run, start, timeout, cancel, report);
        child.finish(Duration::ZERO);
        group
            .finish()
            .map_err(|_| "Could not confirm that all action processes stopped. Check the thread before retrying.")?;
        result.map_err(|_| "Could not collect the action’s output and exit status. Check the files before retrying.")
    }
}

#[cfg(test)]
mod tests;

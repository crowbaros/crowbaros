//! Starting a program the command has just written. Linux refuses to run a
//! file that any process holds open for writing (`ETXTBSY`), and a fork in
//! another thread copies every open file into its child until that child
//! runs its own program. `O_CLOEXEC`, which std sets, closes the copy only
//! then. So a program written and closed a moment ago can still be busy,
//! for as long as that other start takes: it is tried again, for a while.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use rustix::process::{Pid, Signal};

/// How many times a busy program is tried, and the longest wait between.
const TRIES: u32 = 20;
const LONGEST_WAIT: Duration = Duration::from_millis(100);

/// `command.spawn()`, tried again while the program is busy being written.
pub(crate) fn spawn(command: &mut Command) -> std::io::Result<Child> {
    unless_busy(|| command.spawn(), std::thread::sleep)
}

fn unless_busy<T>(
    mut start: impl FnMut() -> std::io::Result<T>,
    mut pause: impl FnMut(Duration),
) -> std::io::Result<T> {
    let mut wait = Duration::from_millis(5);
    for _ in 1..TRIES {
        match start() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                pause(wait);
                wait = (wait * 2).min(LONGEST_WAIT);
            }
            other => return other,
        }
    }
    start()
}

/// Runs `command` with no input and its output read, in a process group of
/// its own, so that a process it leaves behind holding its output is
/// stopped with it at the end of `timeout`. `None` when it ran out of time.
pub(crate) fn output_within(command: &mut Command, timeout: Duration) -> std::io::Result<Option<Output>> {
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = spawn(command)?;
    let pid = child.id();
    let (send, receive) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let _ = send.send(child.wait_with_output());
    });
    match receive.recv_timeout(timeout) {
        Ok(output) => {
            let _ = waiter.join();
            output.map(Some)
        }
        Err(_) => {
            kill_group(pid as i32);
            // Detach waiter on timeout so a grandchild holding pipes open cannot hang this call.
            drop(waiter);
            Ok(None)
        }
    }
}

fn process(id: i32) -> Option<Pid> {
    (id > 0).then(|| Pid::from_raw(id)).flatten()
}

/// Kills every process in the group `group` leads.
pub(crate) fn kill_group(group: i32) {
    if let Some(group) = process(group) {
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
    }
}

/// Kills the process `pid`.
pub(crate) fn kill(pid: i32) {
    if let Some(pid) = process(pid) {
        let _ = rustix::process::kill_process(pid, Signal::KILL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;
    use tempfile::TempDir;

    #[test]
    fn a_program_still_open_for_writing_is_started_once_it_is_closed() {
        let dir = TempDir::new().unwrap();
        let program = dir.path().join("tool");
        let file = std::fs::File::create(&program).unwrap();
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = Command::new(&program).spawn().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY), "{error}");
        let began = Instant::now();
        let error = spawn(&mut Command::new(&program)).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY), "{error}");
        assert!(began.elapsed() >= LONGEST_WAIT * 10, "{:?}", began.elapsed());
        let mut file = Some(file);
        let mut child = unless_busy(
            || Command::new(&program).spawn(),
            |wait| {
                drop(file.take());
                std::thread::sleep(wait);
            },
        )
        .unwrap();
        assert!(child.wait().unwrap().success());
        assert!(file.is_none());
    }

    #[test]
    fn a_program_that_cannot_start_for_another_reason_fails_at_once() {
        let (mut starts, mut pauses) = (0, 0);
        let error = unless_busy(
            || {
                starts += 1;
                Command::new("/nonexistent/tool").spawn()
            },
            |_| pauses += 1,
        )
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!((starts, pauses), (1, 0));
    }
}

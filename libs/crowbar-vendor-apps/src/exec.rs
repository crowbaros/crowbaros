//! Starting a program the command has just written. Linux refuses to run a
//! file that any process holds open for writing (`ETXTBSY`), and a fork in
//! another thread copies every open file into its child until that child
//! runs its own program. `O_CLOEXEC`, which std sets, closes the copy only
//! then. So a program written and closed a moment ago can still be busy,
//! for as long as that other start takes: it is tried again, for a while.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};

/// How many times a busy program is tried, and the longest wait between.
const TRIES: u32 = 20;
const LONGEST_WAIT: Duration = Duration::from_millis(100);
const FAILS_WITHIN: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(10);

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

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NotFound {
    pub(crate) said: String,
    pub(crate) has_ended: bool,
}

pub(crate) fn read_until<T>(
    command: &mut Command,
    timeout: Duration,
    most: usize,
    find: impl Fn(&str, bool) -> Option<T>,
) -> std::io::Result<Result<T, NotFound>> {
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn(command)?;
    let outputs: Vec<Box<dyn Read + Send>> = [
        child.stdout.take().map(|out| Box::new(out) as Box<dyn Read + Send>),
        child.stderr.take().map(|err| Box::new(err) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut said = vec![Vec::new(); outputs.len()];
    let (send, receive) = mpsc::channel();
    for (which, mut output) in outputs.into_iter().enumerate() {
        let send = send.clone();
        std::thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(read @ 1..) = output.read(&mut chunk) {
                if send.send((which, Some(chunk[..read].to_vec()))).is_err() {
                    return;
                }
            }
            let _ = send.send((which, None));
        });
    }
    drop(send);
    let mut until = Instant::now() + timeout;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let mut has_ended = false;
    let mut answer = None;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match receive.recv_timeout(left) {
            Ok((which, chunk)) => {
                let is_all = chunk.is_none();
                let chunk = chunk.unwrap_or_default();
                let room = most.saturating_sub(said.iter().map(Vec::len).sum());
                said[which].extend_from_slice(&chunk[..chunk.len().min(room)]);
                if answer.is_none() {
                    answer = find(&text(&said[which]), is_all);
                    if answer.is_some() {
                        until = until.min(Instant::now() + FAILS_WITHIN);
                    }
                }
                if chunk.len() > room {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                answer = answer.or_else(|| said.iter().find_map(|said| find(&text(said), true)));
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                has_ended = true;
                break;
            }
        }
    }
    if answer.is_some() && fails_by(&mut child, until)? {
        has_ended = true;
        answer = None;
    }
    kill_group(child.id() as i32);
    child.wait()?;
    Ok(answer.ok_or_else(|| NotFound {
        said: said.iter().map(|said| text(said)).collect::<Vec<_>>().join("\n"),
        has_ended,
    }))
}

fn fails_by(child: &mut Child, until: Instant) -> std::io::Result<bool> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(!status.success());
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        std::thread::sleep(POLL);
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

    fn said_by(script: &str, within: Duration, most: usize) -> Result<String, NotFound> {
        let find = |said: &str, all: bool| {
            let (_, rest) = said.split_once("go:")?;
            let end = rest.find('\n').or_else(|| all.then_some(rest.len()))?;
            Some(rest[..end].to_string())
        };
        read_until(Command::new("/bin/sh").args(["-c", script]), within, most, find).unwrap()
    }

    #[test]
    fn what_a_program_says_is_read_as_it_comes_and_the_program_ends_once_it_said_it() {
        let ended = tempfile::NamedTempFile::new().unwrap();
        let goes_on = format!("; echo $$ > {}; sleep 300", ended.path().display());
        let long = Duration::from_secs(60);
        let began = Instant::now();
        for script in [
            "echo go:here",
            "echo go:here >&2",
            "echo one >&2; printf go:he; sleep 0.1; echo re",
        ] {
            assert_eq!(
                said_by(&format!("{script}{goes_on}"), long, 1000),
                Ok("here".into()),
                "{script}"
            );
        }
        assert!(began.elapsed() < long);
        assert_eq!(said_by("printf go:here", long, 1000), Ok("here".into()), "all of it");
        let slow = Duration::from_millis(300);
        assert_eq!(said_by("printf go:here; sleep 300", slow, 1000), Ok("here".into()));
        let not_found = |script, within| {
            let NotFound { said, has_ended } = said_by(script, within, 1000).unwrap_err();
            (said, has_ended)
        };
        assert_eq!(
            not_found("echo no >&2; exec sleep 300", slow),
            ("\nno\n".to_string(), false)
        );
        assert_eq!(
            not_found("echo out; echo err >&2; exit 1", long),
            ("out\n\nerr\n".to_string(), true)
        );
    }

    #[test]
    fn what_a_program_says_as_it_fails_is_no_answer() {
        let long = Duration::from_secs(60);
        for script in [
            "echo go:here; exit 1",
            "echo go:here; sleep 0.1; echo no; exit 1",
            "echo go:here; exec false",
        ] {
            let NotFound { said, has_ended } = said_by(script, long, 1000).unwrap_err();
            assert!(said.contains("go:here") && has_ended, "{script}: {said}");
        }
        assert_eq!(
            said_by("echo go:here; sleep 0.1; exit 0", long, 1000),
            Ok("here".into())
        );
    }

    #[test]
    fn a_program_that_says_too_much_is_ended_and_what_was_cut_is_no_answer() {
        let long = Duration::from_secs(60);
        assert_eq!(
            said_by("yes no | head -c 90; echo go:here; sleep 300", long, 200),
            Ok("here".into())
        );
        let cut = said_by("yes no | head -c 90; echo go:here; sleep 300", long, 95);
        assert_eq!(cut.unwrap_err().said.len(), 96);
        assert!(said_by("yes", long, 64 << 10).is_err());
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

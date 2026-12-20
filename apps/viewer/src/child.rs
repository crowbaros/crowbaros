// SPDX-License-Identifier: MIT

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SEARCH_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub(crate) memory: u64,
    pub(crate) cpu_seconds: u64,
    pub(crate) output: u64,
    pub(crate) wall: Duration,
}

#[derive(Debug)]
pub(crate) enum Failure {
    Start(std::io::Error),
    Exit,
    Timeout,
    Wait(std::io::Error),
    Io(std::io::Error),
    TooLarge,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Output<'a> {
    Stdout,
    File(&'a Path),
}

pub(crate) fn run_bounded(program: &str, args: &[OsString], limits: Limits) -> Result<Vec<u8>, Failure> {
    let scratch = tempfile::tempdir().map_err(Failure::Io)?;
    run_bounded_in(scratch.path(), program, args, limits, Output::Stdout)
}

pub(crate) fn run_bounded_in(
    scratch: &Path,
    program: &str,
    args: &[OsString],
    limits: Limits,
    output: Output<'_>,
) -> Result<Vec<u8>, Failure> {
    run_bounded_io(scratch, program, args, limits, output, None, &AtomicBool::new(false))
}

pub(crate) fn run_bounded_with_input(
    program: &str,
    args: &[OsString],
    limits: Limits,
    input: Option<&File>,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    let scratch = tempfile::tempdir().map_err(Failure::Io)?;
    run_bounded_io(scratch.path(), program, args, limits, Output::Stdout, input, cancelled)
}

#[expect(
    unsafe_code,
    reason = "the limits on a child that reads an untrusted file are set in a pre_exec hook, which is unsafe by signature"
)]
fn run_bounded_io(
    scratch: &Path,
    program: &str,
    args: &[OsString],
    limits: Limits,
    output: Output<'_>,
    input: Option<&File>,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    let mut stdout_file = tempfile::NamedTempFile::new_in(scratch).map_err(Failure::Io)?;
    let stdout = stdout_file.reopen().map_err(Failure::Io)?;
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("PATH", SEARCH_PATH)
        .env("LC_ALL", "C")
        .env("HOME", scratch)
        .env("TMPDIR", scratch)
        .current_dir(scratch)
        .stdin(match input {
            Some(file) => Stdio::from(file.try_clone().map_err(Failure::Io)?),
            None => Stdio::null(),
        })
        .stdout(stdout)
        .stderr(Stdio::null());
    let Limits {
        memory,
        cpu_seconds,
        output: output_limit,
        wall,
    } = limits;
    // SAFETY: The child hook uses only setrlimit and errno reads, with no
    // allocations, locking, or inherited runtime access after fork.
    unsafe {
        command.pre_exec(move || {
            for (resource, value) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_AS, memory),
                (libc::RLIMIT_CPU, cpu_seconds),
                (libc::RLIMIT_FSIZE, output_limit),
            ] {
                let limit = libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                };
                if libc::setrlimit(resource, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(Failure::Start)?;
    let deadline = Instant::now() + wall;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) if status.signal() == Some(libc::SIGXFSZ) => return Err(Failure::TooLarge),
            Ok(Some(_)) => return Err(Failure::Exit),
            Ok(None) if !cancelled.load(Ordering::Acquire) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            outcome => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match outcome {
                    Err(error) => Failure::Wait(error),
                    _ => Failure::Timeout,
                });
            }
        }
    }
    match output {
        Output::Stdout => read_limited(stdout_file.as_file_mut(), output_limit),
        Output::File(path) => match crowbar_fs::read_regular_bounded(path, output_limit.saturating_sub(1)) {
            Ok(bytes) => Ok(bytes),
            Err(crowbar_fs::ReadError::TooLarge { .. }) => Err(Failure::TooLarge),
            Err(crowbar_fs::ReadError::NotFound(_) | crowbar_fs::ReadError::NotRegularFile) => Err(Failure::Exit),
            Err(crowbar_fs::ReadError::PermissionDenied(error) | crowbar_fs::ReadError::Io(error)) => {
                Err(Failure::Io(error))
            }
        },
    }
}

fn read_limited(file: &mut std::fs::File, limit: u64) -> Result<Vec<u8>, Failure> {
    if file.metadata().map_err(Failure::Io)?.len() >= limit {
        return Err(Failure::TooLarge);
    }
    file.seek(SeekFrom::Start(0)).map_err(Failure::Io)?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(Failure::Io)?;
    if bytes.len() as u64 > limit {
        return Err(Failure::TooLarge);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(output: u64) -> Limits {
        Limits {
            memory: 1 << 30,
            cpu_seconds: 10,
            output,
            wall: Duration::from_secs(5),
        }
    }

    #[test]
    fn output_is_returned_within_its_limit_and_refused_beyond_it() {
        assert_eq!(run_bounded("printf", &["01234".into()], limits(64)).unwrap(), b"01234");
        assert!(matches!(
            run_bounded("printf", &["0123456789".into()], limits(5)),
            Err(Failure::TooLarge)
        ));
    }

    #[test]
    fn a_failed_missing_or_slow_child_is_reported_and_reaped() {
        assert!(matches!(run_bounded("false", &[], limits(64)), Err(Failure::Exit)));
        assert!(matches!(
            run_bounded("crowbaros-viewer-no-such-program", &[], limits(64)),
            Err(Failure::Start(_))
        ));
        let slow = Limits {
            wall: Duration::from_millis(50),
            ..limits(64)
        };
        let started = Instant::now();
        assert!(matches!(
            run_bounded("sleep", &["5".into()], slow),
            Err(Failure::Timeout)
        ));
        assert!(started.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn cancellation_reaps_the_reader_before_its_deadline() {
        let children = std::fs::canonicalize("/proc/thread-self").unwrap().join("children");
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let cancel = scope.spawn(|| {
                let start = Instant::now();
                loop {
                    let pids = std::fs::read_to_string(&children).unwrap();
                    if let Some(pid) = pids.split_whitespace().next() {
                        stop.store(true, Ordering::Release);
                        return (pid.to_owned(), Instant::now());
                    }
                    assert!(start.elapsed() < Duration::from_secs(3));
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            let result = run_bounded_with_input("sleep", &["30".into()], limits(64), None, &stop);
            let (pid, cancelled) = cancel.join().unwrap();
            assert!(matches!(result, Err(Failure::Timeout)));
            assert!(cancelled.elapsed() < Duration::from_secs(2));
            assert!(!Path::new("/proc").join(pid).exists());
        });
    }

    #[test]
    fn each_child_works_in_a_private_folder_with_a_cleared_environment_that_is_removed() {
        let output = run_bounded("env", &[], limits(4096)).unwrap();
        let text = String::from_utf8(output).unwrap();
        let mut names = text
            .lines()
            .map(|line| line.split_once('=').unwrap().0)
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(names, ["HOME", "LC_ALL", "PATH", "TMPDIR"]);
        let scratch = text
            .lines()
            .find_map(|line| line.strip_prefix("TMPDIR="))
            .map(std::path::PathBuf::from)
            .unwrap();
        assert!(text.contains(&format!("HOME={}", scratch.display())));
        assert!(!scratch.exists(), "the private folder is removed after the child ends");
        let cwd = run_bounded("pwd", &[], limits(4096)).unwrap();
        assert_ne!(
            String::from_utf8(cwd).unwrap().trim(),
            std::env::current_dir().unwrap().to_str().unwrap()
        );
    }

    #[test]
    fn a_written_file_is_read_within_its_limit_and_refused_beyond_it() {
        let scratch = tempfile::tempdir().unwrap();
        let out = scratch.path().join("out.bin");
        let write = |count: &str| -> Vec<OsString> {
            vec![
                "if=/dev/zero".into(),
                format!("of={}", out.display()).into(),
                "bs=1".into(),
                format!("count={count}").into(),
            ]
        };
        let bytes = run_bounded_in(scratch.path(), "dd", &write("10"), limits(64), Output::File(&out)).unwrap();
        assert_eq!(bytes, vec![0; 10]);
        assert!(matches!(
            run_bounded_in(scratch.path(), "dd", &write("100"), limits(64), Output::File(&out)),
            Err(Failure::TooLarge)
        ));
        let missing = scratch.path().join("never-written.png");
        assert!(matches!(
            run_bounded_in(scratch.path(), "true", &[], limits(64), Output::File(&missing)),
            Err(Failure::Exit)
        ));
    }
}

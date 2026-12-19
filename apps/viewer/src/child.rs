// SPDX-License-Identifier: MIT

use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::NamedTempFile;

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

#[expect(
    unsafe_code,
    reason = "the limits on a child that reads an untrusted file are set in a pre_exec hook, which is unsafe by signature"
)]
pub(crate) fn run_bounded(program: &str, args: &[OsString], limits: Limits) -> Result<Vec<u8>, Failure> {
    let mut output = NamedTempFile::new().map_err(Failure::Io)?;
    let stdout = output.reopen().map_err(Failure::Io)?;
    let mut command = Command::new(program);
    command
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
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
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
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
    if output.as_file().metadata().map_err(Failure::Io)?.len() >= output_limit {
        return Err(Failure::TooLarge);
    }
    output.seek(SeekFrom::Start(0)).map_err(Failure::Io)?;
    let mut bytes = Vec::new();
    output
        .take(output_limit + 1)
        .read_to_end(&mut bytes)
        .map_err(Failure::Io)?;
    if bytes.len() as u64 > output_limit {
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
}

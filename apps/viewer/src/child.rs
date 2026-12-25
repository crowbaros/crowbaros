// SPDX-License-Identifier: MIT

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(crate) const PROGRAMS: &str = "/usr/local/bin:/usr/bin:/bin";

/// Where a child works, and the folders its program is found in.
#[derive(Clone, Copy)]
pub(crate) struct Place<'a> {
    pub(crate) scratch: &'a Path,
    pub(crate) programs: &'a str,
}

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
    run_bounded_in(
        scratch.path(),
        program,
        args,
        limits,
        Output::Stdout,
        &AtomicBool::new(false),
    )
}

pub(crate) fn run_bounded_in(
    scratch: &Path,
    program: &str,
    args: &[OsString],
    limits: Limits,
    output: Output<'_>,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    collect_bounded(scratch, program, args, limits, output, None, cancelled)
}

pub(crate) fn run_bounded_with_input(
    program: &str,
    args: &[OsString],
    limits: Limits,
    input: Option<&File>,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    let scratch = tempfile::tempdir().map_err(Failure::Io)?;
    collect_bounded(scratch.path(), program, args, limits, Output::Stdout, input, cancelled)
}

pub(crate) fn run_bounded_to_file(
    program: &str,
    args: &[OsString],
    limits: Limits,
    input: Option<&File>,
    mut output: &File,
    cancelled: &AtomicBool,
) -> Result<(), Failure> {
    let metadata = output.metadata().map_err(Failure::Io)?;
    if !metadata.is_file() || metadata.len() != 0 {
        return Err(Failure::Io(std::io::Error::other(
            "Choose an empty regular output file.",
        )));
    }
    let scratch = tempfile::tempdir().map_err(Failure::Io)?;
    output.rewind().map_err(Failure::Io)?;
    let stdout = output.try_clone().map_err(Failure::Io)?;
    run_bounded_io(scratch.path(), program, args, limits, stdout, input, cancelled)?;
    if output.metadata().map_err(Failure::Io)?.len() >= limits.output {
        return Err(Failure::TooLarge);
    }
    output.rewind().map_err(Failure::Io)
}

pub(crate) struct Stall {
    last: Instant,
    wall: Duration,
}

impl Stall {
    pub(crate) fn new(now: Instant, wall: Duration) -> Self {
        Self { last: now, wall }
    }

    pub(crate) fn goes_on(&mut self, now: Instant, advanced: bool) -> bool {
        if advanced {
            self.last = now;
        }
        now.saturating_duration_since(self.last) < self.wall
    }
}

/// Writes to the empty `output` for as long as it takes. `limits.wall` bounds how
/// long the child may go without `advanced` finding that it has come further.
pub(crate) fn run_while_advancing(
    place: Place<'_>,
    program: &str,
    args: &[OsString],
    limits: Limits,
    (input, output): (&File, &File),
    cancelled: &AtomicBool,
    mut advanced: impl FnMut() -> bool,
) -> Result<(), Failure> {
    let mut stall = Stall::new(Instant::now(), limits.wall);
    let stdout = output.try_clone().map_err(Failure::Io)?;
    run_while(
        place,
        program,
        args,
        limits,
        (Some(input), stdout),
        cancelled,
        move || {
            let advanced = advanced();
            stall.goes_on(Instant::now(), advanced)
        },
    )?;
    if output.metadata().map_err(Failure::Io)?.len() >= limits.output {
        return Err(Failure::TooLarge);
    }
    Ok(())
}

pub(crate) fn stream_bounded<T, E>(
    program: &str,
    args: &[OsString],
    limits: Limits,
    input: &File,
    cancelled: &AtomicBool,
    read: impl FnOnce(&mut std::io::Take<File>) -> Result<T, E>,
) -> Result<Result<T, E>, Failure> {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let scratch = tempfile::tempdir().map_err(Failure::Io)?;
    let (reader, writer) = UnixStream::pair().map_err(Failure::Io)?;
    reader.set_read_timeout(Some(limits.wall)).map_err(Failure::Io)?;
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                let output = File::from(OwnedFd::from(writer));
                run_bounded_io(scratch.path(), program, args, limits, output, Some(input), cancelled)
            })
            .map_err(Failure::Io)?;
        let mut stream = File::from(OwnedFd::from(reader)).take(limits.output);
        let result = read(&mut stream);
        let exhausted = stream.limit() == 0;
        drop(stream);
        let status = worker.join().map_err(|_| Failure::Exit)?;
        if exhausted {
            return Err(Failure::TooLarge);
        }
        match (status, result) {
            (Ok(()), result) => Ok(result),
            (Err(Failure::Exit), Err(error)) => Ok(Err(error)),
            (Err(failure), _) => Err(failure),
        }
    })
}

fn collect_bounded(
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
    run_bounded_io(scratch, program, args, limits, stdout, input, cancelled)?;
    match output {
        Output::Stdout => read_limited(stdout_file.as_file_mut(), limits.output),
        Output::File(path) => match crowbar_fs::read_regular_bounded(path, limits.output.saturating_sub(1)) {
            Ok(bytes) => Ok(bytes),
            Err(crowbar_fs::ReadError::TooLarge { .. }) => Err(Failure::TooLarge),
            Err(crowbar_fs::ReadError::NotFound(_) | crowbar_fs::ReadError::NotRegularFile) => Err(Failure::Exit),
            Err(crowbar_fs::ReadError::PermissionDenied(error) | crowbar_fs::ReadError::Io(error)) => {
                Err(Failure::Io(error))
            }
        },
    }
}

fn run_bounded_io(
    scratch: &Path,
    program: &str,
    args: &[OsString],
    limits: Limits,
    stdout: File,
    input: Option<&File>,
    cancelled: &AtomicBool,
) -> Result<(), Failure> {
    let deadline = Instant::now() + limits.wall;
    let place = Place {
        scratch,
        programs: PROGRAMS,
    };
    run_while(place, program, args, limits, (input, stdout), cancelled, move || {
        Instant::now() < deadline
    })
}

#[expect(
    unsafe_code,
    reason = "the limits on a child that reads an untrusted file are set in a pre_exec hook, which is unsafe by signature"
)]
fn run_while(
    Place { scratch, programs }: Place<'_>,
    program: &str,
    args: &[OsString],
    limits: Limits,
    (input, stdout): (Option<&File>, File),
    cancelled: &AtomicBool,
    mut may_go_on: impl FnMut() -> bool,
) -> Result<(), Failure> {
    if cancelled.load(Ordering::Acquire) {
        return Err(Failure::Timeout);
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("PATH", programs)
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
        ..
    } = limits;
    let viewer = std::process::id().cast_signed();
    // SAFETY: The child hook uses only prctl, getppid, setrlimit and errno reads, with
    // no allocations, locking, or inherited runtime access after fork.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != viewer {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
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
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) if status.signal() == Some(libc::SIGXFSZ) => return Err(Failure::TooLarge),
            Ok(Some(_)) => return Err(Failure::Exit),
            Ok(None) if !cancelled.load(Ordering::Acquire) && may_go_on() => {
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
    Ok(())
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
    fn the_stream_stops_at_its_output_limit_and_reaps_a_stalled_reader() {
        use std::io::Write;
        let mut input = tempfile::tempfile().unwrap();
        input.write_all(b"12345").unwrap();
        let stop = AtomicBool::new(false);
        for limit in [4, 5, 6] {
            input.rewind().unwrap();
            let mut bytes = Vec::new();
            let result = stream_bounded("cat", &[], limits(limit), &input, &stop, |reader| {
                reader.read_to_end(&mut bytes)
            });
            assert_eq!(bytes, &b"12345"[..(limit as usize).min(5)]);
            if limit <= 5 {
                assert!(matches!(result, Err(Failure::TooLarge)));
            } else {
                assert_eq!(result.unwrap().unwrap(), 5);
            }
        }
        let slow = Limits {
            wall: Duration::from_millis(50),
            ..limits(64)
        };
        let start = Instant::now();
        let result = stream_bounded("sleep", &["60".into()], slow, &input, &stop, |reader| {
            reader.read(&mut [0])
        });
        assert!(matches!(result, Err(Failure::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(30));
        assert!(matches!(
            stream_bounded("false", &[], limits(64), &input, &stop, |_| Ok::<_, ()>(())),
            Err(Failure::Exit)
        ));
        stop.store(true, Ordering::Release);
        assert!(matches!(
            stream_bounded("cat", &[], limits(64), &input, &stop, |_| Err::<(), _>("stopped")),
            Err(Failure::Timeout)
        ));
    }

    #[test]
    fn direct_output_is_rewound_bounded_and_never_replaces_an_existing_file() {
        use std::io::Write;
        let mut input = tempfile::tempfile().unwrap();
        input.write_all(b"12345").unwrap();
        let stop = AtomicBool::new(false);
        for limit in [4, 5, 6] {
            let mut output = tempfile::tempfile().unwrap();
            input.rewind().unwrap();
            let result = run_bounded_to_file("cat", &[], limits(limit), Some(&input), &output, &stop);
            if limit <= 5 {
                assert!(matches!(result, Err(Failure::TooLarge)));
                assert!(output.metadata().unwrap().len() <= limit);
            } else {
                result.unwrap();
                assert!(matches!(
                    run_bounded_to_file("printf", &["bad".into()], limits(8), None, &output, &stop),
                    Err(Failure::Io(_))
                ));
                let mut bytes = Vec::new();
                output.read_to_end(&mut bytes).unwrap();
                assert_eq!(bytes, b"12345");
            }
        }
        let empty = tempfile::tempfile().unwrap();
        stop.store(true, Ordering::Release);
        assert!(matches!(
            run_bounded_to_file("printf", &["bad".into()], limits(8), None, &empty, &stop),
            Err(Failure::Timeout)
        ));
        assert_eq!(empty.metadata().unwrap().len(), 0);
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
            run_bounded("sleep", &["60".into()], slow),
            Err(Failure::Timeout)
        ));
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn a_child_that_advances_goes_on_until_it_stands_still_for_the_whole_limit() {
        let wall = Duration::from_millis(900);
        let step = wall * 4 / 5;
        let mut now = Instant::now();
        let mut stall = Stall::new(now, wall);
        for _ in 0..8 {
            now += step;
            assert!(stall.goes_on(now, true));
        }
        assert!(stall.goes_on(now + step, false));
        assert!(!stall.goes_on(now + wall, false));
    }

    #[test]
    fn a_child_outlives_its_limit_while_it_advances() {
        let scratch = tempfile::tempdir().unwrap();
        let go = scratch.path().join("go");
        let input = tempfile::tempfile().unwrap();
        let output = tempfile::tempfile().unwrap();
        let place = Place {
            scratch: scratch.path(),
            programs: PROGRAMS,
        };
        let short = Limits {
            wall: Duration::from_millis(100),
            ..limits(64)
        };
        let script = "n=0; until [ -e go ]; do [ $n -lt 1000 ] || exit 1; n=$((n+1)); sleep 0.05; done";
        let start = Instant::now();
        run_while_advancing(
            place,
            "sh",
            &["-c".into(), script.into()],
            short,
            (&input, &output),
            &AtomicBool::new(false),
            || {
                if start.elapsed() > short.wall * 2 {
                    std::fs::write(&go, b"").unwrap();
                }
                true
            },
        )
        .unwrap();
        assert!(go.exists());
    }

    #[test]
    fn cancellation_reaps_the_reader_before_its_deadline() {
        let children = std::fs::canonicalize("/proc/thread-self").unwrap().join("children");
        let stop = AtomicBool::new(false);
        let patient = Limits {
            wall: Duration::from_secs(60),
            ..limits(64)
        };
        std::thread::scope(|scope| {
            let cancel = scope.spawn(|| {
                let start = Instant::now();
                loop {
                    let pids = std::fs::read_to_string(&children).unwrap();
                    if let Some(pid) = pids.split_whitespace().next() {
                        stop.store(true, Ordering::Release);
                        return (pid.to_owned(), Instant::now());
                    }
                    assert!(start.elapsed() < Duration::from_secs(20));
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
            let result = run_bounded_with_input("sleep", &["120".into()], patient, None, &stop);
            let (pid, cancelled) = cancel.join().unwrap();
            assert!(matches!(result, Err(Failure::Timeout)));
            assert!(cancelled.elapsed() < Duration::from_secs(30));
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
        let stop = AtomicBool::new(false);
        let bytes = run_bounded_in(
            scratch.path(),
            "dd",
            &write("10"),
            limits(64),
            Output::File(&out),
            &stop,
        )
        .unwrap();
        assert_eq!(bytes, vec![0; 10]);
        assert!(matches!(
            run_bounded_in(
                scratch.path(),
                "dd",
                &write("100"),
                limits(64),
                Output::File(&out),
                &stop
            ),
            Err(Failure::TooLarge)
        ));
        let missing = scratch.path().join("never-written.png");
        assert!(matches!(
            run_bounded_in(scratch.path(), "true", &[], limits(64), Output::File(&missing), &stop),
            Err(Failure::Exit)
        ));
    }
}

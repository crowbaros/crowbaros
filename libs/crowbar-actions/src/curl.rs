// SPDX-License-Identifier: MIT
//! Bounded HTTPS reads through Base's `curl`: its place, its command line and
//! the reader of what it prints. A read takes no personal settings or proxy,
//! follows no redirect unless its caller knows the answer's digest, and ends
//! at its size, its time or its caller's word.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::Read,
    os::fd::AsFd,
    process::{Command, Stdio},
};

pub(crate) const PROGRAM_PATH: &str = "/usr/bin/curl";
const STALLED_SECS: &str = "20";

/// One address to read, and what the read may take.
#[derive(Clone, Copy)]
pub(crate) struct Request<'a> {
    pub(crate) url: &'a str,
    /// The whole `Accept` header.
    pub(crate) accept: &'a str,
    pub(crate) user_agent: &'a str,
    /// The most bytes of the answer's body.
    pub(crate) limit: u64,
    pub(crate) connect_secs: u32,
    pub(crate) total_secs: u32,
    pub(crate) ipv4_only: bool,
    pub(crate) redirects: bool,
}

/// Why a read gave no body.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure<E> {
    /// The caller's check said to stop.
    Stopped(E),
    TooLong,
    /// The server answered with this status.
    Refused(u16),
    Unavailable,
}

fn curl_command(program: &str, request: Request<'_>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .args([
            "-q",
            "--silent",
            "--fail",
            "--globoff",
            "--proto",
            "=https",
            "--connect-timeout",
            &request.connect_secs.to_string(),
            "--max-time",
            &request.total_secs.to_string(),
            "--max-filesize",
            &request.limit.to_string(),
            "--user-agent",
            request.user_agent,
            "--header",
            request.accept,
            "--write-out",
            "%{response_code}",
        ])
        .args(request.ipv4_only.then_some("--ipv4"))
        .args(
            request
                .redirects
                .then_some(["--location", "--max-redirs", "3", "--proto-redir", "=https"])
                .into_iter()
                .flatten(),
        )
        .args(["--speed-limit", "256", "--speed-time", STALLED_SECS])
        .args(["--", request.url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    command
}

/// The body `request` gets from `program`, which is `curl` or a test's
/// stand-in for it. `check` is told how much has come. It is asked before the
/// program starts and then every 50 ms at least, and an error from it ends the
/// read and the program.
pub(crate) fn read_https<E>(
    program: &str,
    request: Request<'_>,
    mut check: impl FnMut(u64) -> Result<(), E>,
) -> Result<Vec<u8>, Failure<E>> {
    check(0).map_err(Failure::Stopped)?;
    let mut child = curl_command(program, request)
        .spawn()
        .map_err(|_| Failure::Unavailable)?;
    let result = child
        .stdout
        .take()
        .ok_or(Failure::Unavailable)
        .and_then(|pipe| receive(pipe, request.limit, check));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| Failure::Unavailable)?;
    let body = result?;
    if !status.success() {
        return Err(Failure::Unavailable);
    }
    Ok(body)
}

fn receive<E>(
    mut pipe: impl Read + AsFd,
    limit: u64,
    mut check: impl FnMut(u64) -> Result<(), E>,
) -> Result<Vec<u8>, Failure<E>> {
    const STATUS: usize = 3;
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 50_000_000,
    };
    let mut body = Vec::new();
    let mut buffer = [0; 32768];
    loop {
        check(body.len() as u64).map_err(Failure::Stopped)?;
        let n = match poll(&mut [PollFd::new(&pipe, PollFlags::IN)], Some(&timeout)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            Ok(_) => pipe.read(&mut buffer).map_err(|_| Failure::Unavailable)?,
            Err(_) => return Err(Failure::Unavailable),
        };
        if n == 0 {
            break;
        }
        if (body.len() + n) as u64 > limit + STATUS as u64 {
            return Err(Failure::TooLong);
        }
        body.extend_from_slice(&buffer[..n]);
    }
    let at = body.len().checked_sub(STATUS).ok_or(Failure::Unavailable)?;
    let status = std::str::from_utf8(&body[at..]).ok().and_then(|text| text.parse().ok());
    match status {
        Some(200) => {
            body.truncate(at);
            Ok(body)
        }
        Some(status @ 100..=599) => Err(Failure::Refused(status)),
        _ => Err(Failure::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    #[test]
    fn only_complete_success_bodies_fit_the_requested_bound() {
        use std::io::Write;
        let read = |bytes: &[u8]| {
            let (reader, mut writer) = std::io::pipe().unwrap();
            writer.write_all(bytes).unwrap();
            drop(writer);
            receive(reader, 4, |_| Ok::<_, Infallible>(()))
        };
        assert_eq!(read(b"\0bin200").unwrap(), b"\0bin");
        for (bytes, failure) in [
            (b"403".as_slice(), Failure::Refused(403)),
            (b"429", Failure::Refused(429)),
            (b"bad301", Failure::Refused(301)),
            (b"", Failure::Unavailable),
            (b"20", Failure::Unavailable),
            (b"abc", Failure::Unavailable),
            (b"000", Failure::Unavailable),
            (b"part000", Failure::Unavailable),
            (b"abcdef200", Failure::TooLong),
        ] {
            assert_eq!(read(bytes).unwrap_err(), failure, "{bytes:?}");
        }
    }

    #[test]
    fn cancellation_interrupts_a_stalled_response_without_waiting_for_eof() {
        let (reader, _writer) = std::io::pipe().unwrap();
        let mut calls = 0;
        let interrupted = receive(reader, 4, |_| {
            calls += 1;
            if calls == 2 { Err("stopped") } else { Ok(()) }
        });
        assert_eq!(interrupted, Err(Failure::Stopped("stopped")));
        assert_eq!(calls, 2);
    }

    #[test]
    fn the_transport_ignores_personal_settings_and_never_follows_redirects() {
        let request = Request {
            url: "https://example.org/data",
            accept: "Accept: text/plain",
            user_agent: "curl",
            limit: 417,
            connect_secs: 10,
            total_secs: 30,
            ipv4_only: false,
            redirects: false,
        };
        let args = |request| {
            curl_command(PROGRAM_PATH, request)
                .get_args()
                .map(|arg| arg.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(curl_command(PROGRAM_PATH, request).get_program(), PROGRAM_PATH);
        assert_eq!(curl_command(PROGRAM_PATH, request).get_envs().count(), 0);
        let either = args(request);
        assert_eq!(either[0], "-q");
        for pair in [
            ["--proto", "=https"],
            ["--max-filesize", "417"],
            ["--max-time", "30"],
            ["--", "https://example.org/data"],
        ] {
            assert!(either.windows(2).any(|at| at == pair), "{pair:?}");
        }
        assert!(!either.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "-L" | "--location" | "--location-trusted" | "--netrc" | "--ipv4"
            )
        }));
        assert!(
            args(Request {
                ipv4_only: true,
                ..request
            })
            .contains(&"--ipv4".to_owned())
        );
        let followed = args(Request {
            redirects: true,
            ..request
        });
        for pair in [["--location", "--max-redirs"], ["--proto-redir", "=https"]] {
            assert!(followed.windows(2).any(|at| at == pair), "{pair:?}");
        }
    }
}

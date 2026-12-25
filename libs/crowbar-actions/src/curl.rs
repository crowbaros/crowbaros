// SPDX-License-Identifier: MIT
//! Bounded HTTPS reads through Base's `curl`: its place, its command line and
//! the reader of what it prints. A read takes no personal settings or proxy,
//! follows no redirect unless its caller knows the answer's digest, and ends
//! at its size, its time, its caller's word or 20 seconds of almost no data.

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::Read,
    os::fd::AsFd,
    process::{Command, Stdio},
};

pub(crate) const PROGRAM_PATH: &str = "/usr/bin/curl";
const STALLED_SECS: &str = "20";

/// Base's `curl`, or what stands in for it in a test.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Curl {
    #[cfg(any(test, feature = "test-support"))]
    stand_in: Option<String>,
}

impl Curl {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn standing_in(program: String) -> Self {
        Self {
            stand_in: Some(program),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn stand_in(curl: &Self) -> Option<Command> {
        curl.stand_in.as_ref().map(Command::new)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn stand_in(_: &Self) -> Option<Command> {
        None
    }

    fn command(&self) -> Command {
        Self::stand_in(self).unwrap_or_else(|| Command::new(PROGRAM_PATH))
    }
}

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
    /// Ask for a compressed answer. `limit` counts its bytes once unpacked.
    pub(crate) compressed: bool,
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

/// What a conditional read found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Newer {
    /// The server still has the version the caller named.
    Same,
    Changed {
        body: Vec<u8>,
        etag: Option<String>,
    },
}

/// How `curl` ends when an answer is announced as larger than its limit.
const FILE_TOO_LARGE: i32 = 63;
const STATUS_ONLY: &str = "%{response_code}";
const ETAG_AND_STATUS: &str = "\n%header{etag}\n%{response_code}";
const ETAG_LIMIT: usize = 256;

/// Whether this is one plain entity tag, safe to keep and to send back.
pub(crate) fn is_etag(text: &str) -> bool {
    let tag = text.strip_prefix("W/").unwrap_or(text);
    text.len() <= ETAG_LIMIT
        && tag
            .strip_prefix('"')
            .and_then(|tag| tag.strip_suffix('"'))
            .is_some_and(|tag| tag.bytes().all(|b| b.is_ascii_graphic() && b != b'"'))
}

fn curl_command(curl: &Curl, request: Request<'_>, known: Option<&str>, written: &str) -> Command {
    let mut command = curl.command();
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
            written,
        ])
        .args(request.compressed.then_some("--compressed"))
        .args(request.ipv4_only.then_some("--ipv4"))
        .args(
            request
                .redirects
                .then_some(["--location", "--max-redirs", "3", "--proto-redir", "=https"])
                .into_iter()
                .flatten(),
        )
        .args(
            known
                .map(|etag| ["--header".to_owned(), format!("If-None-Match: {etag}")])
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

/// The body `request` gets. `check` hears how many bytes have come, before the
/// program starts and then every 50 ms at least, and an error from it ends the
/// read and the program.
pub(crate) fn read_https<E>(
    curl: &Curl,
    request: Request<'_>,
    check: impl FnMut(u64) -> Result<(), E>,
) -> Result<Vec<u8>, Failure<E>> {
    match answer(curl, request, None, STATUS_ONLY, check)? {
        (200, body) => Ok(body),
        (status, _) => Err(Failure::Refused(status)),
    }
}

/// The body `request` gets unless the server still has the version named by
/// the entity tag `known`. Otherwise it is [`read_https`].
pub(crate) fn read_newer<E>(
    curl: &Curl,
    request: Request<'_>,
    known: Option<&str>,
    check: impl FnMut(u64) -> Result<(), E>,
) -> Result<Newer, Failure<E>> {
    let known = known.filter(|etag| is_etag(etag));
    match answer(curl, request, known, ETAG_AND_STATUS, check)? {
        (200, mut body) => {
            let mut etag = None;
            for _ in 0..2 {
                let line = body.iter().rposition(|&b| b == b'\n').ok_or(Failure::Unavailable)?;
                let text = body.split_off(line);
                etag = etag.or_else(|| {
                    let text = std::str::from_utf8(&text[1..]).ok()?;
                    is_etag(text).then(|| text.to_owned())
                });
            }
            if body.len() as u64 > request.limit {
                return Err(Failure::TooLong);
            }
            Ok(Newer::Changed { body, etag })
        }
        (304, _) if known.is_some() => Ok(Newer::Same),
        (status, _) => Err(Failure::Refused(status)),
    }
}

fn answer<E>(
    curl: &Curl,
    request: Request<'_>,
    known: Option<&str>,
    written: &str,
    mut check: impl FnMut(u64) -> Result<(), E>,
) -> Result<(u16, Vec<u8>), Failure<E>> {
    let trailer = if written == STATUS_ONLY { 0 } else { ETAG_LIMIT + 2 };
    check(0).map_err(Failure::Stopped)?;
    let mut child = curl_command(curl, request, known, written)
        .spawn()
        .map_err(|_| Failure::Unavailable)?;
    let result = child
        .stdout
        .take()
        .ok_or(Failure::Unavailable)
        .and_then(|pipe| receive(pipe, request.limit + trailer as u64, check));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| Failure::Unavailable)?;
    let answer = result?;
    match status.code() {
        Some(FILE_TOO_LARGE) if answer.0 == 200 => Err(Failure::TooLong),
        Some(0) => Ok(answer),
        _ if matches!(answer.0, 200 | 304) => Err(Failure::Unavailable),
        _ => Ok(answer),
    }
}

fn receive<E>(
    mut pipe: impl Read + AsFd,
    limit: u64,
    mut check: impl FnMut(u64) -> Result<(), E>,
) -> Result<(u16, Vec<u8>), Failure<E>> {
    const STATUS: usize = 3;
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 50_000_000,
    };
    let mut body = Vec::new();
    let mut buffer = [0; 32768];
    loop {
        check((body.len() as u64).min(limit)).map_err(Failure::Stopped)?;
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
    body.truncate(at);
    match status {
        Some(status @ 100..=599) => Ok((status, body)),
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
        assert_eq!(read(b"\0bin200").unwrap(), (200, b"\0bin".to_vec()));
        for (bytes, status) in [(b"403".as_slice(), 403), (b"429", 429), (b"bad301", 301)] {
            assert_eq!(read(bytes).unwrap().0, status);
        }
        for (bytes, failure) in [
            (b"".as_slice(), Failure::Unavailable),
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
            compressed: false,
        };
        let command = |request| curl_command(&Curl::default(), request, None, STATUS_ONLY);
        let args = |request| {
            command(request)
                .get_args()
                .map(|arg| arg.to_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(command(request).get_program(), PROGRAM_PATH);
        assert_eq!(command(request).get_envs().count(), 0);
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

    fn bench(script: &str) -> (tempfile::TempDir, Curl) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("curl");
        crate::test_scripts::write_script(&program, script);
        let curl = Curl::standing_in(program.to_str().unwrap().to_owned());
        (dir, curl)
    }

    fn newer(script: &str, limit: u64, known: Option<&str>) -> Result<Newer, Failure<Infallible>> {
        let (_dir, curl) = bench(script);
        let request = Request {
            url: "https://example.org/list",
            accept: "Accept: application/json",
            user_agent: "curl",
            limit,
            connect_secs: 1,
            total_secs: 5,
            ipv4_only: false,
            redirects: false,
            compressed: true,
        };
        read_newer(&curl, request, known, |_| Ok(()))
    }

    #[test]
    fn a_conditional_read_gives_the_body_with_its_tag_or_says_that_nothing_changed() {
        let changed = |body: &[u8], etag: Option<&str>| {
            Ok(Newer::Changed {
                body: body.to_vec(),
                etag: etag.map(str::to_owned),
            })
        };
        let answer = |text: &str| format!("#!/bin/sh\nprintf '{text}'");
        for (text, expected) in [
            (r#"a\n\nb\n\nW/"7f"\n200"#, changed(b"a\n\nb\n", Some("W/\"7f\""))),
            (r#"four\n"x"\n200"#, changed(b"four", Some("\"x\""))),
            (r"four\n\n200", changed(b"four", None)),
            (r"four\nnot a tag\n200", changed(b"four", None)),
            (r#"\n"x"\n304"#, Ok(Newer::Same)),
            (r"\n\n404", Err(Failure::Refused(404))),
            (r"\n\n302", Err(Failure::Refused(302))),
            (r"\n\n000", Err(Failure::Unavailable)),
            (r"200", Err(Failure::Unavailable)),
        ] {
            assert_eq!(newer(&answer(text), 8, Some("\"x\"")), expected, "{text}");
        }
        assert_eq!(newer(&answer(r"123456789\n\n200"), 8, None), Err(Failure::TooLong));
        assert_eq!(newer(&answer(r"\n\n304"), 8, None), Err(Failure::Refused(304)));
        let announced = |code: &str| newer(&format!("#!/bin/sh\nprintf '\\n\\n200'; exit {code}"), 8, None);
        assert_eq!(announced("63"), Err(Failure::TooLong));
        assert_eq!(announced("28"), Err(Failure::Unavailable));
        let moved = newer("#!/bin/sh\nprintf '\\n\\n301'; exit 63", 8, None);
        assert_eq!(moved, Err(Failure::Refused(301)));
    }

    #[test]
    fn only_a_plain_entity_tag_is_sent_back() {
        let script = "#!/bin/sh\nfor word; do case $word in If-None-Match*) printf '%s' \"$word\";; esac; done; printf '\\n\\n200'";
        for (tag, sent) in [
            ("W/\"7f3a\"", true),
            ("\"\"", true),
            ("7f3a", false),
            ("\"a\"b\"", false),
            ("\"a\\r\\nX: y\"\r\n", false),
            ("\"a b\"", false),
        ] {
            let Newer::Changed { body, .. } = newer(script, 400, Some(tag)).unwrap() else {
                panic!("{tag}")
            };
            let expected = if sent {
                format!("If-None-Match: {tag}")
            } else {
                String::new()
            };
            assert_eq!(String::from_utf8(body).unwrap(), expected);
        }
    }
}

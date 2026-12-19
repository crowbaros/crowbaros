// SPDX-License-Identifier: MIT

use super::{ActionError, unavailable};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::Read,
    os::fd::AsFd,
    process::{Command, Stdio},
};

fn request(url: &str, accept: &str, limit: u64) -> Command {
    let mut command = Command::new("/usr/bin/curl");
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
            "10",
            "--max-time",
            "30",
            "--max-filesize",
            &limit.to_string(),
            "--user-agent",
            "CrowbarOS",
            "--header",
            accept,
            "--write-out",
            "%{response_code}",
            "--",
            url,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    command
}

pub(super) fn get(
    url: &str,
    accept: &str,
    limit: u64,
    check: &dyn Fn() -> Result<(), ActionError>,
) -> Result<Vec<u8>, ActionError> {
    let mut child = request(url, accept, limit).spawn().map_err(|_| unavailable())?;
    let result = child
        .stdout
        .take()
        .ok_or_else(unavailable)
        .and_then(|pipe| receive(pipe, limit, check));
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| unavailable())?;
    let body = result?;
    if !status.success() {
        return Err(unavailable());
    }
    Ok(body)
}

fn receive(
    mut pipe: impl Read + AsFd,
    limit: u64,
    mut check: impl FnMut() -> Result<(), ActionError>,
) -> Result<Vec<u8>, ActionError> {
    let timeout = Timespec {
        tv_sec: 0,
        tv_nsec: 50_000_000,
    };
    let mut body = Vec::new();
    let mut buffer = [0; 32768];
    loop {
        check()?;
        let n = match poll(&mut [PollFd::new(&pipe, PollFlags::IN)], Some(&timeout)) {
            Ok(0) | Err(rustix::io::Errno::INTR) => continue,
            Ok(_) => pipe.read(&mut buffer).map_err(|_| unavailable())?,
            Err(_) => return Err(unavailable()),
        };
        if n == 0 {
            break;
        }
        if (body.len() + n) as u64 > limit + 3 {
            return Err(ActionError::unavailable(
                "GitHub returned more data than expected. Check the repository and revision.",
            ));
        }
        body.extend_from_slice(&buffer[..n]);
    }
    if body.ends_with(b"403") || body.ends_with(b"429") {
        return Err(ActionError::unavailable(
            "GitHub refused the request. Check that the repository is public or try again later if you hit a rate limit.",
        ));
    }
    if !body.ends_with(b"200") {
        return Err(unavailable());
    }
    body.truncate(body.len() - 3);
    Ok(body)
}

#[test]
fn only_complete_success_bodies_fit_the_requested_bound() {
    use std::io::Write;
    let read = |bytes: &[u8]| {
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(bytes).unwrap();
        drop(writer);
        receive(reader, 4, || Ok(()))
    };
    assert_eq!(read(b"\0bin200").unwrap(), b"\0bin");
    for status in [b"403", b"429"] {
        let error = read(status).unwrap_err();
        assert_eq!(error.kind, crate::ErrorKind::Unavailable);
        assert!(error.message.contains("rate limit"));
    }
    for response in [
        b"".as_slice(),
        b"2002",
        b"bad301",
        b"moved301",
        b"bad403",
        b"abcde200",
        b"abcde",
    ] {
        assert_eq!(read(response).unwrap_err().kind, crate::ErrorKind::Unavailable);
    }
}

#[test]
fn cancellation_interrupts_a_stalled_response_without_waiting_for_eof() {
    let (reader, _writer) = std::io::pipe().unwrap();
    let mut calls = 0;
    let interrupted = receive(reader, 4, || {
        calls += 1;
        if calls == 2 {
            return Err(ActionError::conflict("Stopped"));
        }
        Ok(())
    });
    assert_eq!(interrupted.unwrap_err().kind, crate::ErrorKind::Conflict);
    assert_eq!(calls, 2);
}

#[test]
fn the_transport_ignores_personal_settings_and_never_follows_redirects() {
    let request = request("https://example.org/data", super::RAW, 417);
    assert_eq!(request.get_program(), "/usr/bin/curl");
    let args = request.get_args().map(|v| v.to_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(args[0], "-q");
    assert!(args.windows(2).any(|pair| pair == ["--proto", "=https"]));
    assert!(args.windows(2).any(|pair| pair == ["--max-filesize", "417"]));
    assert!(args.windows(2).any(|pair| pair == ["--max-time", "30"]));
    assert!(
        !args
            .iter()
            .any(|arg| matches!(*arg, "-L" | "--location" | "--location-trusted" | "--netrc"))
    );
}

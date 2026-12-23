// SPDX-License-Identifier: MIT

use super::QuoteRequest;
use crowbar_ipc::frames::{FrameError, FramedStream, VERSION_1};
use crowbar_protocol::quote::{MAX_FRAME, QuoteReply, SOCKET_ENV};
use std::{
    io,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    process::Command,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const CHILD: &str = "CROWBAR_QUOTE_TEST";
const PATIENCE: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(300);

/// Stands in for the shell's Quote window. It accepts each request and declines the picture a request offers.
pub struct Intake {
    requests: Receiver<QuoteRequest>,
}

impl Intake {
    /// Run the calling test again in a process whose quotes come here, with `folder` for its home
    /// and `env` added to a bare environment.
    /// `None` in the process that started it, once the test has passed there.
    pub fn isolated(folder: &Path, env: &[(&str, &str)]) -> Option<Self> {
        let thread = std::thread::current();
        let Some(test) = thread.name() else {
            panic!("Call this from a named test")
        };
        let started = if std::env::var(CHILD).as_deref() == Ok(test) {
            Self::listen(&super::quote::socket_path()).map(Some)
        } else {
            run_again(test, folder, env).map(|()| None)
        };
        match started {
            Ok(intake) => intake,
            Err(error) => panic!("Could not isolate {test}: {error}"),
        }
    }

    fn listen(path: &Path) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        let (seen, requests) = mpsc::channel();
        std::thread::spawn(move || {
            for request in listener.incoming().flatten().map(accept) {
                if request.is_ok_and(|request| seen.send(request).is_err()) {
                    return;
                }
            }
        });
        Ok(Self { requests })
    }

    /// The one request that arrives. Fails if none does, or if another follows it.
    pub fn only(&self) -> QuoteRequest {
        let Ok(request) = self.requests.recv_timeout(PATIENCE) else {
            panic!("No quote arrived")
        };
        self.assert_quiet();
        request
    }

    pub fn assert_quiet(&self) {
        assert!(
            self.requests.recv_timeout(QUIET).is_err(),
            "A quote was sent without being asked for"
        );
    }
}

fn run_again(test: &str, folder: &Path, env: &[(&str, &str)]) -> io::Result<()> {
    let result = Command::new(std::env::current_exe()?)
        .args(["--exact", test])
        .env_clear()
        .env(CHILD, test)
        .env(SOCKET_ENV, folder.join("quote"))
        .env("LANG", "en_US.UTF-8")
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", folder)
        .env("XDG_RUNTIME_DIR", folder)
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .envs(env.iter().copied())
        .output()?;
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && stdout.contains("test result: ok. 1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

fn accept(stream: UnixStream) -> Result<QuoteRequest, FrameError> {
    let deadline = Instant::now() + PATIENCE;
    let mut peer = FramedStream::from_stream(stream, MAX_FRAME);
    peer.read_frame_bytes_before(deadline)?;
    peer.write_version_before(VERSION_1, deadline)?;
    let request = peer.read_frame_before(deadline)?;
    peer.write_frame_before(&QuoteReply::Ok, deadline)?;
    Ok(request)
}

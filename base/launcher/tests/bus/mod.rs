// SPDX-License-Identifier: MIT

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DAEMON: &str = "/usr/bin/dbus-daemon";
pub(super) const OPT_IN: &str = "CROWBAR_HOST_BUS_TESTS";
const PATIENCE: Duration = Duration::from_secs(10);

pub(super) struct Bus {
    dir: tempfile::TempDir,
    daemon: Child,
}

impl Bus {
    pub(super) fn start() -> io::Result<Self> {
        assert!(Path::new(DAEMON).exists(), "{OPT_IN}=1, and there is no {DAEMON} here");
        let dir = tempfile::tempdir()?;
        let config = dir.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                "<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\"/><allow eavesdrop=\"true\"/><allow own=\"*\"/></policy>\
                 </busconfig>",
                dir.path().join("bus").display()
            ),
        )?;
        let daemon = Command::new(DAEMON)
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--nopidfile"])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .stdout(Stdio::null())
            .spawn()?;
        let bus = Self { dir, daemon };
        let deadline = Instant::now() + PATIENCE;
        while std::os::unix::net::UnixStream::connect(bus.dir.path().join("bus")).is_err() {
            assert!(Instant::now() < deadline, "the test bus did not answer");
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(bus)
    }

    pub(super) fn address(&self) -> String {
        format!("unix:path={}", self.dir.path().join("bus").display())
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

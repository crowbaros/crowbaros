// SPDX-License-Identifier: MIT
//! `crowbar-launcher pick-files`, started from a process whose `/proc`
//! entries the kernel gives to root, against a stand-in for the desktop
//! portal that refuses such a caller, as xdg-desktop-portal does when it
//! cannot open the caller's `/proc/<pid>/root`.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use zbus::message::Header;
use zvariant::{OwnedObjectPath, OwnedValue, Value};

const DAEMON: &str = "/usr/bin/dbus-daemon";
const OPT_IN: &str = "CROWBAR_HOST_BUS_TESTS";
const PATIENCE: Duration = Duration::from_secs(10);
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
const PICKED: &str = "/home/alex/Pictures/shot.png";

struct Bus {
    dir: tempfile::TempDir,
    daemon: Child,
}

impl Bus {
    fn start() -> io::Result<Self> {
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

    fn address(&self) -> String {
        format!("unix:path={}", self.dir.path().join("bus").display())
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

struct StandInPortal;

#[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
impl StandInPortal {
    async fn open_file(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
        _parent_window: &str,
        _title: &str,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let sender = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::Failed("no sender".into()))?
            .to_owned();
        let dbus = zbus::fdo::DBusProxy::new(connection).await?;
        let pid = dbus.get_connection_unix_process_id(sender.clone().into()).await?;
        let uid = dbus.get_connection_unix_user(sender.clone().into()).await?;
        let owner = std::fs::metadata(format!("/proc/{pid}/status")).map(|m| m.uid());
        if owner.ok() != Some(uid) {
            return Err(zbus::fdo::Error::AccessDenied(format!(
                "Portal operation not allowed: Unable to open /proc/{pid}/root"
            )));
        }
        let token = options
            .get("handle_token")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .unwrap_or_default();
        let request = format!(
            "{PORTAL_PATH}/request/{}/{token}",
            sender.trim_start_matches(':').replace('.', "_")
        );
        let results = HashMap::from([("uris", Value::from(vec![format!("file://{PICKED}")]))]);
        connection
            .emit_signal(
                None::<()>,
                request.as_str(),
                "org.freedesktop.portal.Request",
                "Response",
                &(0u32, results),
            )
            .await?;
        OwnedObjectPath::try_from(request).map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
    }
}

#[test]
fn pick_files_is_answered_by_a_portal_that_refuses_the_launcher_itself() {
    if std::env::var(OPT_IN).as_deref() != Ok("1") {
        eprintln!("skipped: this test starts a dbus-daemon; set {OPT_IN}=1 to run it");
        return;
    }
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: the kernel gives root's processes the same /proc entries either way");
        return;
    }
    let bus = Bus::start().unwrap();
    let _portal = zbus::blocking::connection::Builder::address(bus.address().as_str())
        .unwrap()
        .name(PORTAL)
        .unwrap()
        .serve_at(PORTAL_PATH, StandInPortal)
        .unwrap()
        .build()
        .unwrap();
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable).unwrap();

    let launcher = zbus::blocking::connection::Builder::address(bus.address().as_str())
        .unwrap()
        .build()
        .unwrap();
    let options: HashMap<&str, Value<'_>> = HashMap::from([("handle_token", Value::from("t"))]);
    let refused = launcher
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some(FILE_CHOOSER),
            "OpenFile",
            &("", "Attach files", options),
        )
        .unwrap_err();
    assert!(
        refused.to_string().contains("Portal operation not allowed"),
        "{refused}"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_crowbar-launcher"))
        .args(["pick-files", &bus.address(), "multiple"])
        .env_clear()
        .current_dir("/")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let paths: Vec<String> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(paths, [PICKED]);
}

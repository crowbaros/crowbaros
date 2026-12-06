//! The person's accessibility bus (ADR 0046, ADR 0047). The launcher starts
//! it beside the session bus, as the person, and starts it again whenever it
//! ends, so an app finds it, and so Lever's bridge can read the tree of a
//! window a share lets a thread see.
//!
//! The bus is AT-SPI's own: `at-spi-bus-launcher` takes the name
//! `org.a11y.Bus` on the session bus and runs a second `dbus-daemon` at
//! `at-spi/bus` in the person's runtime directory, which takes the person's
//! user ID alone. GTK and Qt ask the session bus for its address, and so
//! would start it on demand through D-Bus activation. The launcher starts it
//! first so that it is there for the bridge, and for the boot check, before
//! any app asks.
//!
//! An app reads from its environment whether to offer a tree: see
//! [`ENVIRONMENT`].

use super::{app, session_bus};
use crate::sys::{self, Account};
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// AT-SPI's bus launcher, from `at-spi2-core`.
pub const LAUNCHER: &str = "/usr/libexec/at-spi-bus-launcher";
/// GLib's D-Bus CLI, used to set `org.a11y.Status.IsEnabled` on the session bus.
pub const GDBUS: &str = "/usr/bin/gdbus";

/// What GTK, Qt, and Chromium read to offer the tree of their controls on
/// the accessibility bus, as found on Base with GTK 4.22, Qt 6.11, and Chromium 158:
///
/// - GTK 4 offers its tree with nothing set.
/// - Qt 6 offers its tree only with `QT_LINUX_ACCESSIBILITY_ALWAYS_ON`, or
///   when `org.a11y.Status` says a screen reader runs, which no app should be
///   told when none does.
/// - Chromium joins the bus with `ACCESSIBILITY_ENABLED`, and gives its
///   window's frame and nothing inside it. It gives its controls and its
///   pages only with `--force-renderer-accessibility`, which slows every
///   page, and which the person's own Chromium is not given (ADR 0047).
///   Base's Chromium wrapper gives it to a Chromium a thread starts, with a
///   profile of the thread's own (ADR 0061).
/// - AccessKit on Linux (`accesskit_unix`, which GPUI uses) wakes only while
///   `org.a11y.Status.IsEnabled` on the session bus is true. Setting
///   `IsEnabled` alone leaves `ScreenReaderEnabled` false.
pub const ENVIRONMENT: [(&str, &str); 2] = [
    ("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1"),
    ("ACCESSIBILITY_ENABLED", "1"),
];

/// How long the launcher waits for a bus to answer, how often it asks
/// whether one still does, and how long it pauses after one ends.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub answer: Duration,
    pub check: Duration,
    pub pause: Duration,
}

pub const TIMING: Timing = Timing {
    answer: Duration::from_secs(10),
    check: Duration::from_secs(2),
    pause: Duration::from_secs(1),
};

/// The accessibility bus's socket, in the person's runtime directory, where
/// AT-SPI's configuration puts it.
pub fn socket(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/at-spi/bus"))
}

/// `at-spi-bus-launcher --launch-immediately`, in the apps' environment and
/// the person's home, so it finds the session bus. It ends when the thread
/// that starts it does, so when the launcher does.
pub fn launcher_command(person: &Account, locale: &str) -> Command {
    let mut command = app::app_command(LAUNCHER, person, locale);
    command
        .arg("--launch-immediately")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    sys::end_with_parent(&mut command);
    command
}

/// Sets `org.a11y.Status.IsEnabled` to true on the person's session bus so
/// AccessKit apps (including GPUI) wake and publish their trees, without
/// turning `ScreenReaderEnabled` on.
pub fn enable_command(person: &Account, locale: &str) -> Command {
    let mut command = app::app_command(GDBUS, person, locale);
    command
        .args([
            "call",
            "--address",
            &session_bus::address(person.uid),
            "--dest",
            "org.a11y.Bus",
            "--object-path",
            "/org/a11y/bus",
            "--method",
            "org.freedesktop.DBus.Properties.Set",
            "org.a11y.Status",
            "IsEnabled",
            "<true>",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    sys::end_with_parent(&mut command);
    command
}

/// Runs [`enable_command`] and reports any failure from `gdbus`.
pub fn enable_status(person: &Account, locale: &str) -> Result<(), String> {
    let output = enable_command(person, locale)
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        Err(format!("gdbus exited with {}", output.status))
    } else {
        Err(stderr.to_string())
    }
}

/// Whether a bus answers at `socket`.
fn answers(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

/// Waits until a bus answers at `socket`, while `child` still runs.
fn wait_until_it_answers(child: &mut Child, socket: &Path, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("The accessibility bus exited before it answered: {status}"));
        }
        if answers(socket) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "The accessibility bus did not answer at {} within {} seconds",
                socket.display(),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Keeps an accessibility bus answering at `socket`, `rounds` times, or for
/// good when that is None. While one answers, whoever started it, it starts
/// none: D-Bus activation may have started one when an app asked first. When
/// none does, it starts one with `spawn` and waits for it to answer, and
/// then watches it until it ends, as it does when the session bus it is on
/// ends. Whenever a bus comes up, `enable` sets `org.a11y.Status.IsEnabled`
/// so AccessKit apps wake.
pub fn keep_running(
    spawn: &mut dyn FnMut() -> io::Result<Child>,
    enable: &mut dyn FnMut() -> Result<(), String>,
    socket: &Path,
    timing: Timing,
    log: &mut dyn FnMut(&str),
    rounds: Option<usize>,
) {
    let mut round = 0;
    let mut enabled = false;
    while rounds.is_none_or(|most| round < most) {
        round += 1;
        if answers(socket) {
            if !enabled {
                match enable() {
                    Ok(()) => {
                        enabled = true;
                        log("Enabled org.a11y.Status.IsEnabled on the accessibility bus");
                    }
                    Err(error) => {
                        log(&format!("Could not enable org.a11y.Status.IsEnabled: {error}"));
                    }
                }
            }
            std::thread::sleep(timing.check);
            continue;
        }
        enabled = false;
        let mut child = match spawn() {
            Ok(child) => child,
            Err(error) => {
                log(&format!("The accessibility bus could not start: {error}"));
                std::thread::sleep(timing.pause);
                continue;
            }
        };
        let pid = child.id();
        match wait_until_it_answers(&mut child, socket, timing.answer) {
            Ok(()) => log(&format!(
                "The accessibility bus answers at {}, as process {pid}",
                socket.display()
            )),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                log(&error);
                std::thread::sleep(timing.pause);
                continue;
            }
        }
        match enable() {
            Ok(()) => {
                enabled = true;
                log("Enabled org.a11y.Status.IsEnabled on the accessibility bus");
            }
            Err(error) => {
                log(&format!("Could not enable org.a11y.Status.IsEnabled: {error}"));
            }
        }
        let status = loop {
            std::thread::sleep(timing.check);
            match child.try_wait() {
                Ok(Some(status)) => break status.to_string(),
                Ok(None) => {
                    if !enabled {
                        match enable() {
                            Ok(()) => {
                                enabled = true;
                                log("Enabled org.a11y.Status.IsEnabled on the accessibility bus");
                            }
                            Err(error) => {
                                log(&format!("Could not enable org.a11y.Status.IsEnabled: {error}"));
                            }
                        }
                    }
                    continue;
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break error.to_string();
                }
            }
        };
        enabled = false;
        log(&format!("The accessibility bus, process {pid}, exited: {status}"));
        std::thread::sleep(timing.pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::tests::TempDir;
    use std::os::unix::net::UnixListener;

    const QUICK: Timing = Timing {
        answer: Duration::from_secs(5),
        check: Duration::from_millis(20),
        pause: Duration::from_millis(10),
    };

    fn person(home: &Path) -> Account {
        Account {
            name: "alex".into(),
            uid: 1003,
            gid: 1003,
            dir: home.into(),
            shell: "/bin/bash".into(),
        }
    }

    #[test]
    fn the_bus_is_where_at_spi_puts_it_in_the_persons_runtime_directory() {
        assert_eq!(socket(1003), Path::new("/run/user/1003/at-spi/bus"));
    }

    #[test]
    fn the_bus_launcher_runs_at_once_in_the_apps_environment_and_the_persons_home() {
        let alex = person(Path::new("/home/alex"));
        let command = launcher_command(&alex, "en_GB.UTF-8");
        assert_eq!(command.get_program(), LAUNCHER);
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args, ["--launch-immediately"]);
        let mut env: Vec<(String, String)> = command
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap().into(), v.unwrap().to_str().unwrap().into()))
            .collect();
        let mut apps = app::app_environment(&alex, "en_GB.UTF-8");
        env.sort();
        apps.sort();
        assert_eq!(env, apps);
        assert_eq!(command.get_current_dir(), Some(Path::new("/home/alex")));
    }

    #[test]
    fn every_app_is_told_to_offer_its_tree() {
        let apps = app::app_environment(&person(Path::new("/home/alex")), "C.UTF-8");
        for (name, value) in ENVIRONMENT {
            assert!(
                apps.contains(&(name.to_string(), value.to_string())),
                "{name}={value} is missing from {apps:?}"
            );
        }
        // Nothing turns GTK's or AT-SPI's own bridge off.
        assert!(
            !apps
                .iter()
                .any(|(name, _)| name == "NO_AT_BRIDGE" || name == "GTK_A11Y")
        );
    }

    /// A stand-in bus launcher: this test binary again, running
    /// `a_stand_in_bus_launcher` alone, which listens at `socket` for
    /// `seconds` and then exits.
    fn stand_in(socket: &Path, seconds: f64) -> io::Result<Child> {
        Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "launcher::accessibility_bus::tests::a_stand_in_bus_launcher",
                "--ignored",
                "--test-threads=1",
            ])
            .env("CROWBAR_STAND_IN_A11Y_BUS", socket)
            .env("CROWBAR_STAND_IN_FOR", seconds.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }

    #[test]
    #[ignore = "a stand-in bus launcher, which other tests start"]
    fn a_stand_in_bus_launcher() {
        let Some(socket) = std::env::var_os("CROWBAR_STAND_IN_A11Y_BUS") else {
            return;
        };
        let seconds: f64 = std::env::var("CROWBAR_STAND_IN_FOR").unwrap().parse().unwrap();
        let _ = std::fs::remove_file(&socket);
        let _listener = UnixListener::bind(&socket).unwrap();
        std::thread::sleep(Duration::from_secs_f64(seconds));
        let _ = std::fs::remove_file(&socket);
        std::process::exit(0);
    }

    #[test]
    fn the_enable_command_sets_is_enabled_on_the_persons_session_bus() {
        let alex = person(Path::new("/home/alex"));
        let command = enable_command(&alex, "en_GB.UTF-8");
        assert_eq!(command.get_program(), GDBUS);
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "call",
                "--address",
                "unix:path=/run/user/1003/bus",
                "--dest",
                "org.a11y.Bus",
                "--object-path",
                "/org/a11y/bus",
                "--method",
                "org.freedesktop.DBus.Properties.Set",
                "org.a11y.Status",
                "IsEnabled",
                "<true>",
            ]
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/home/alex")));
    }

    #[test]
    fn a_bus_is_started_when_none_answers_and_again_when_it_ends() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        let mut started = 0;
        let mut enabled = 0;
        let mut spawn = || {
            started += 1;
            stand_in(&path, 0.3)
        };
        let mut enable = || {
            enabled += 1;
            Ok(())
        };
        let mut lines = Vec::new();
        keep_running(
            &mut spawn,
            &mut enable,
            &path,
            QUICK,
            &mut |line| lines.push(line.to_string()),
            Some(2),
        );
        assert_eq!(started, 2, "{lines:?}");
        assert_eq!(enabled, 2, "{lines:?}");
        assert_eq!(
            lines.iter().filter(|l| l.contains("answers at")).count(),
            2,
            "{lines:?}"
        );
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.contains("Enabled org.a11y.Status.IsEnabled"))
                .count(),
            2,
            "{lines:?}"
        );
        assert_eq!(lines.iter().filter(|l| l.contains("exited")).count(), 2, "{lines:?}");
    }

    #[test]
    fn no_bus_is_started_while_one_answers_and_status_is_enabled_once() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        // One that D-Bus activation started when an app asked first.
        let _activated = UnixListener::bind(&path).unwrap();
        let mut started = 0;
        let mut enabled = 0;
        let mut spawn = || {
            started += 1;
            stand_in(&path, 0.3)
        };
        let mut enable = || {
            enabled += 1;
            Ok(())
        };
        keep_running(&mut spawn, &mut enable, &path, QUICK, &mut |_| {}, Some(3));
        assert_eq!(started, 0);
        assert_eq!(enabled, 1);
    }

    #[test]
    fn enabling_is_retried_until_the_session_bus_answers() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        let mut attempts = 0;
        let mut spawn = || stand_in(&path, 0.2);
        let mut enable = || {
            attempts += 1;
            if attempts == 1 {
                Err("org.a11y.Bus not ready yet".into())
            } else {
                Ok(())
            }
        };
        let mut lines = Vec::new();
        keep_running(
            &mut spawn,
            &mut enable,
            &path,
            QUICK,
            &mut |line| lines.push(line.to_string()),
            Some(1),
        );
        assert_eq!(attempts, 2, "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("Could not enable")), "{lines:?}");
        assert!(
            lines.iter().any(|l| l.contains("Enabled org.a11y.Status.IsEnabled")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_bus_that_never_answers_is_stopped_and_said_so() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        let mut spawn = || Command::new("/bin/false").spawn();
        let mut enable = || Ok(());
        let mut lines = Vec::new();
        keep_running(
            &mut spawn,
            &mut enable,
            &path,
            QUICK,
            &mut |line| lines.push(line.to_string()),
            Some(1),
        );
        assert!(lines[0].contains("exited before it answered"), "{lines:?}");
        let mut missing = || Command::new("/nonexistent/at-spi-bus-launcher").spawn();
        let mut lines = Vec::new();
        keep_running(
            &mut missing,
            &mut enable,
            &path,
            QUICK,
            &mut |line| lines.push(line.to_string()),
            Some(1),
        );
        assert!(lines[0].contains("could not start"), "{lines:?}");
    }
}

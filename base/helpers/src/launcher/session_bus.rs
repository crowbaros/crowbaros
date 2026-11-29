//! The person's session bus (ADR 0041). The launcher starts it as the
//! person, at the standard place in their runtime directory, before it serves
//! the shell, and starts it again whenever it exits or stops answering.
//!
//! The bus runs in the apps' environment, so a service it starts on demand,
//! as D-Bus activation does, finds the compositor, the desktop's name, and
//! the person's locale, as an app the launcher starts does. Its own
//! configuration, Void's `session.conf`, takes only the person's user ID
//! (EXTERNAL), and the runtime directory is the person's alone.

use super::app;
use crate::sys::{self, Account};
use std::io;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Void's D-Bus daemon.
pub const DAEMON: &str = "/usr/bin/dbus-daemon";

/// How long the launcher waits for a bus to answer, how often it asks a
/// running one whether it still does, and how long it pauses after one ends
/// before it starts the next.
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

/// The bus's socket, in the person's runtime directory.
pub fn socket(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/bus"))
}

/// The address of a bus at this socket.
pub fn address_at(socket: &Path) -> String {
    format!("unix:path={}", socket.display())
}

/// The address every app and login is given.
pub fn address(uid: u32) -> String {
    address_at(&socket(uid))
}

/// `dbus-daemon --session` at `socket`, in the apps' environment and the
/// person's home. It ends when the thread that starts it does, so when the
/// launcher does.
pub fn daemon_command(socket: &Path, person: &Account, locale: &str) -> Command {
    let mut command = app::app_command(DAEMON, person, locale);
    command
        .args(["--session", "--nofork", "--nopidfile"])
        .arg(format!("--address={}", address_at(socket)))
        .stdin(Stdio::null());
    sys::end_with_parent(&mut command);
    command
}

fn answers(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

/// Waits until `socket` takes a connection, while `child` still runs.
pub fn wait_until_it_answers(child: &mut Child, socket: &Path, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if answers(socket) {
            return Ok(());
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("The session bus exited before it answered: {status}"));
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "The session bus did not answer at {} within {} seconds",
                socket.display(),
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Starts a bus with `spawn` and waits until it answers. One that does not
/// is stopped.
pub fn start(spawn: &mut dyn FnMut() -> io::Result<Child>, socket: &Path, timing: Timing) -> Result<Child, String> {
    let mut child = spawn().map_err(|e| format!("The session bus could not start: {e}"))?;
    if let Err(error) = wait_until_it_answers(&mut child, socket, timing.answer) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

/// Waits until a running bus exits, or stops answering at `socket`, and then
/// stops it, and says which. A bus whose socket was taken from it, as an
/// older bus that is shutting down deletes its own, would otherwise run on
/// where no app can reach it.
fn watch(child: &mut Child, socket: &Path, timing: Timing) -> String {
    let pid = child.id();
    loop {
        std::thread::sleep(timing.check);
        match child.try_wait() {
            Ok(Some(status)) => return format!("The session bus, process {pid}, exited: {status}"),
            Ok(None) if answers(socket) => continue,
            Ok(None) => {
                let _ = child.kill();
                let status = child.wait().map_or_else(|e| e.to_string(), |s| s.to_string());
                return format!(
                    "The session bus, process {pid}, no longer answered at {}, and was stopped: {status}",
                    socket.display()
                );
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return format!("The session bus, process {pid}, could not be watched: {error}");
            }
        }
    }
}

/// Keeps a bus running: watches `current` until it ends, says so, and starts
/// the next, `restarts` times, or for good when that is None. Gives back the
/// bus that is running when it stops.
pub fn keep_running(
    mut current: Option<Child>,
    spawn: &mut dyn FnMut() -> io::Result<Child>,
    socket: &Path,
    timing: Timing,
    log: &mut dyn FnMut(&str),
    restarts: Option<usize>,
) -> Option<Child> {
    let mut started = 0;
    while restarts.is_none_or(|most| started < most) {
        if let Some(mut child) = current.take() {
            log(&watch(&mut child, socket, timing));
        }
        std::thread::sleep(timing.pause);
        started += 1;
        match start(spawn, socket, timing) {
            Ok(child) => {
                log(&format!("The session bus started again, as process {}", child.id()));
                current = Some(child);
            }
            Err(error) => log(&error),
        }
    }
    current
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
    fn the_bus_is_at_the_standard_place_in_the_persons_runtime_directory() {
        assert_eq!(socket(1003), Path::new("/run/user/1003/bus"));
        assert_eq!(address(1003), "unix:path=/run/user/1003/bus");
        assert_eq!(address_at(Path::new("/tmp/x/bus")), "unix:path=/tmp/x/bus");
    }

    #[test]
    fn the_bus_runs_in_the_apps_environment_alone_and_in_the_persons_home() {
        let alex = person(Path::new("/home/alex"));
        let command = daemon_command(&socket(1003), &alex, "en_GB.UTF-8");
        assert_eq!(command.get_program(), DAEMON);
        let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "--session",
                "--nofork",
                "--nopidfile",
                "--address=unix:path=/run/user/1003/bus"
            ]
        );
        let mut env: Vec<(String, String)> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_str().unwrap().to_string(),
                    v.unwrap().to_str().unwrap().to_string(),
                )
            })
            .collect();
        let mut apps = app::app_environment(&alex, "en_GB.UTF-8");
        env.sort();
        apps.sort();
        assert_eq!(env, apps);
        assert!(env.contains(&("DBUS_SESSION_BUS_ADDRESS".into(), "unix:path=/run/user/1003/bus".into())));
        assert_eq!(command.get_current_dir(), Some(Path::new("/home/alex")));
    }

    #[test]
    fn a_bus_is_ready_once_its_socket_takes_a_connection() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let waiting = {
            let path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(100));
                UnixListener::bind(&path).unwrap()
            })
        };
        assert_eq!(wait_until_it_answers(&mut child, &path, QUICK.answer), Ok(()));
        drop(waiting.join().unwrap());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn a_stale_socket_left_by_a_killed_bus_is_not_taken_for_an_answer() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        // Another test's fork may hold the listener for a moment, until it
        // runs its program.
        let refused = Instant::now() + Duration::from_secs(2);
        while UnixStream::connect(&path).is_ok() && Instant::now() < refused {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let short = Duration::from_millis(200);
        assert!(wait_until_it_answers(&mut child, &path, short).is_err());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn a_bus_that_exits_or_never_answers_is_reported_and_stopped() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        let exits = start(&mut || Command::new("/bin/false").spawn(), &path, QUICK).unwrap_err();
        assert!(exits.contains("exited before it answered"), "{exits}");
        let silent = Timing {
            answer: Duration::from_millis(200),
            ..QUICK
        };
        let mut pid = None;
        let never = start(
            &mut || {
                let child = Command::new("/bin/sleep").arg("30").spawn()?;
                pid = Some(child.id());
                Ok(child)
            },
            &path,
            silent,
        )
        .unwrap_err();
        assert!(never.contains("did not answer"), "{never}");
        // Stopped, and reaped: the process is gone.
        assert!(!Path::new(&format!("/proc/{}", pid.unwrap())).exists());
        let missing = start(&mut || Command::new("/nonexistent/dbus-daemon").spawn(), &path, QUICK).unwrap_err();
        assert!(missing.starts_with("The session bus could not start"), "{missing}");
    }

    #[test]
    fn a_bus_that_exits_is_started_again_and_each_restart_is_logged() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        // A stand-in bus: it answers at once, as its socket is already
        // bound, and exits a moment later.
        let _listener = UnixListener::bind(&path).unwrap();
        let mut starts = 0;
        let mut start_bus = || {
            starts += 1;
            Command::new("/bin/sleep").arg("0.05").spawn()
        };
        let first = start(&mut start_bus, &path, QUICK).unwrap();
        let mut logged = Vec::new();
        let last = keep_running(
            Some(first),
            &mut start_bus,
            &path,
            QUICK,
            &mut |line| logged.push(line.to_string()),
            Some(2),
        );
        let _ = last.unwrap().wait();
        assert_eq!(starts, 3);
        let exits = logged.iter().filter(|l| l.contains("exited: exit status: 0")).count();
        let again = logged
            .iter()
            .filter(|l| l.contains("started again, as process"))
            .count();
        assert_eq!((exits, again), (2, 2), "{logged:?}");
    }

    #[test]
    fn a_bus_whose_socket_is_taken_from_it_is_stopped_and_started_again() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        // Stand-in buses that run until stopped; the test plays each one's
        // socket.
        let mut listener = Some(UnixListener::bind(&path).unwrap());
        let mut spawn = || Command::new("/bin/sleep").arg("30").spawn();
        let first = start(&mut spawn, &path, QUICK).unwrap();
        let pid = first.id();
        // An older bus, shutting down, deletes the socket the new one bound.
        drop(listener.take());
        std::fs::remove_file(&path).unwrap();
        let mut logged = Vec::new();
        let mut spawn_and_bind = || {
            listener = Some(UnixListener::bind(&path)?);
            Command::new("/bin/sleep").arg("30").spawn()
        };
        let mut last = keep_running(
            Some(first),
            &mut spawn_and_bind,
            &path,
            QUICK,
            &mut |line| logged.push(line.to_string()),
            Some(1),
        )
        .unwrap();
        assert!(
            logged[0].starts_with(&format!("The session bus, process {pid}, no longer answered at")),
            "{logged:?}"
        );
        assert!(logged[0].contains("was stopped: signal: 9"), "{logged:?}");
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert!(logged[1].contains("started again"), "{logged:?}");
        last.kill().unwrap();
        last.wait().unwrap();
    }

    #[test]
    fn a_bus_that_cannot_start_is_tried_again() {
        let dir = TempDir::new();
        let path = dir.0.join("bus");
        let mut tries = 0;
        let mut logged = Vec::new();
        let last = keep_running(
            None,
            &mut || {
                tries += 1;
                Command::new("/nonexistent/dbus-daemon").spawn()
            },
            &path,
            QUICK,
            &mut |line| logged.push(line.to_string()),
            Some(3),
        );
        assert!(last.is_none());
        assert_eq!(tries, 3);
        assert_eq!(logged.len(), 3, "{logged:?}");
        assert!(logged.iter().all(|l| l.starts_with("The session bus could not start")));
    }

    /// With Void's (or the host's) own daemon, where there is one: the bus
    /// answers, and a killed one is replaced by one that answers.
    #[test]
    fn the_real_daemon_answers_and_is_started_again_after_a_kill() {
        if !Path::new(DAEMON).exists() || !Path::new("/usr/share/dbus-1/session.conf").exists() {
            eprintln!("no {DAEMON} with a session configuration here; skipped");
            return;
        }
        let home = TempDir::new();
        let path = home.0.join("bus");
        let mut alex = person(&home.0);
        alex.uid = sys::uid();
        let mut start_bus = || daemon_command(&path, &alex, "C.UTF-8").spawn();
        let mut first = start(&mut start_bus, &path, QUICK).unwrap();
        let pid = first.id();
        first.kill().unwrap();
        let mut logged = Vec::new();
        let mut second = keep_running(
            Some(first),
            &mut start_bus,
            &path,
            QUICK,
            &mut |line| logged.push(line.to_string()),
            Some(1),
        )
        .unwrap();
        assert!(logged[0].contains(&format!("process {pid}, exited")), "{logged:?}");
        assert!(logged[1].contains("started again"), "{logged:?}");
        assert!(UnixStream::connect(&path).is_ok());
        if Path::new("/usr/bin/dbus-send").exists() {
            let out = Command::new("/usr/bin/dbus-send")
                .arg(format!("--bus=unix:path={}", path.display()))
                .args([
                    "--print-reply",
                    "--dest=org.freedesktop.DBus",
                    "/",
                    "org.freedesktop.DBus.ListNames",
                ])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stdout).contains("org.freedesktop.DBus"));
        }
        assert_ne!(second.id(), pid);
        second.kill().unwrap();
        second.wait().unwrap();
    }
}

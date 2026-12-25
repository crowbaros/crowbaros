//! The person's session bus. The launcher starts it as the
//! person, at the standard place in their runtime directory, before it serves
//! the shell, and starts it again whenever it exits or stops answering.
//!
//! The bus runs in the apps' environment, so a service it starts on demand,
//! as D-Bus activation does, finds the compositor, the desktop's name, and
//! the person's locale, as an app the launcher starts does. Its own
//! configuration, Void's `session.conf`, takes only the person's user ID
//! (EXTERNAL), and the runtime directory is the person's alone.

use super::{BusTiming, app};
use crate::sys::{self, Account};
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FrameError, FramedStream};
use crowbar_person::app_environment::bus_address_at as address_at;
pub(super) use crowbar_person::app_environment::{session_bus_address as address, session_bus_socket as socket};
use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Void's D-Bus daemon.
const DAEMON: &str = "/usr/bin/dbus-daemon";

/// `dbus-daemon --session` at `socket`, in the apps' environment and the
/// person's home. It ends when the thread that starts it does, so when the
/// launcher does.
pub(super) fn daemon_command(socket: &Path, person: &Account, locale: &str) -> Command {
    let mut command = app::app_command(DAEMON, person, locale);
    command
        .args(["--session", "--nofork", "--nopidfile"])
        .arg(format!("--address={}", address_at(socket)))
        .stdin(Stdio::null());
    sys::end_with_parent(&mut command);
    command
}

fn connect_before(socket: &Path, deadline: Instant) -> Result<UnixStream, FrameError> {
    FramedStream::connect_before(socket, DEFAULT_MAX_FRAME, deadline).map(FramedStream::into_inner)
}

/// Whether `pid` answers at `socket` by `deadline`: it takes a connection,
/// and the process that listens there is `pid`, not an older bus that has
/// not gone yet.
fn answers(socket: &Path, pid: u32, deadline: Instant) -> bool {
    connect_before(socket, deadline)
        .ok()
        .and_then(|stream| crowbar_ipc::peer_cred(&stream).ok())
        .is_some_and(|cred| cred.pid == pid)
}

const PROBE: Duration = Duration::from_millis(100);

/// Waits until `child` answers at `socket`, while it still runs.
fn wait_until_it_answers(child: &mut Child, socket: &Path, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let pid = child.id();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("The session bus exited before it answered: {status}"));
        }
        if answers(socket, pid, deadline.min(Instant::now() + PROBE)) {
            return Ok(());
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

/// Waits, up to `timeout`, until an older bus that still answers at
/// `socket`, as one does for a moment while the launcher restarts and the
/// old bus shuts down, has gone and taken its socket with it. On its way out
/// it deletes its socket, so a new bus that bound there first would lose its
/// own. A socket nothing answers at is a gone bus's, and a new one replaces
/// it at once, and one that takes no connection within `timeout` is replaced
/// once that is up.
fn wait_for_an_older_bus_to_go(socket: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    if connect_before(socket, deadline).is_err() {
        return;
    }
    while socket.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Starts a bus with `spawn`, once an older one has gone, and waits until it
/// answers. One that does not is stopped.
pub(super) fn start(
    spawn: &mut dyn FnMut() -> io::Result<Child>,
    socket: &Path,
    timing: BusTiming,
) -> Result<Child, String> {
    wait_for_an_older_bus_to_go(socket, timing.answer);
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
fn watch(child: &mut Child, socket: &Path, timing: BusTiming) -> String {
    let pid = child.id();
    loop {
        std::thread::sleep(timing.check);
        match child.try_wait() {
            Ok(Some(status)) => return format!("The session bus, process {pid}, exited: {status}"),
            Ok(None) if answers(socket, pid, Instant::now() + timing.answer) => {}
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
pub(super) fn keep_running(
    mut current: Option<Child>,
    spawn: &mut dyn FnMut() -> io::Result<Child>,
    socket: &Path,
    timing: BusTiming,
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
    use rustix::io::Errno;
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixListener;
    use tempfile::TempDir;

    const QUICK: BusTiming = BusTiming {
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

    /// A stand-in bus: this test binary again, running `a_stand_in_bus`
    /// alone, which listens at `socket` itself, as dbus-daemon does, for
    /// `seconds`, or, when that is 0, until it takes a connection, for 20
    /// seconds at most, and then exits.
    fn stand_in(socket: &Path, seconds: f64) -> io::Result<Child> {
        Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "session_bus::tests::a_stand_in_bus",
                "--ignored",
                "--test-threads=1",
            ])
            .env("CROWBAR_STAND_IN_BUS", socket)
            .env("CROWBAR_STAND_IN_FOR", seconds.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    }

    #[test]
    #[ignore = "a stand-in bus, which other tests start"]
    fn a_stand_in_bus() {
        let Some(socket) = std::env::var_os("CROWBAR_STAND_IN_BUS") else {
            return;
        };
        let seconds: f64 = std::env::var("CROWBAR_STAND_IN_FOR").unwrap().parse().unwrap();
        // As dbus-daemon does, it replaces a socket left at its path.
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        if seconds > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(seconds));
        } else {
            listener.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_secs(20);
            while listener.accept().is_err() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Exit while still listening like a real bus, before the test harness drops the socket.
        #[expect(
            clippy::disallowed_methods,
            reason = "stand-in bus process exits before test harness teardown"
        )]
        std::process::exit(0);
    }

    #[test]
    fn a_bus_is_ready_once_it_answers_at_its_socket() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let mut child = stand_in(&path, 5.0).unwrap();
        assert_eq!(wait_until_it_answers(&mut child, &path, QUICK.answer), Ok(()));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn an_older_bus_that_still_answers_is_not_taken_for_the_new_one() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let _older = UnixListener::bind(&path).unwrap();
        let short = Duration::from_millis(200);
        let mut silent = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let never = wait_until_it_answers(&mut silent, &path, short).unwrap_err();
        assert!(never.contains("did not answer"), "{never}");
        let _ = silent.kill();
        let _ = silent.wait();
        let mut failed = Command::new("/bin/false").spawn().unwrap();
        // Wait until /bin/false becomes a zombie so try_wait observes its exit without racing.
        let stat = format!("/proc/{}/stat", failed.id());
        while !std::fs::read_to_string(&stat).is_ok_and(|s| s.rsplit(") ").next().is_some_and(|f| f.starts_with('Z'))) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let exited = wait_until_it_answers(&mut failed, &path, short).unwrap_err();
        assert!(exited.contains("exited before it answered"), "{exited}");
    }

    #[test]
    fn a_new_bus_starts_once_an_older_one_that_still_answers_has_gone() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let older = UnixListener::bind(&path).unwrap();
        let going = {
            let path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                drop(older);
                std::fs::remove_file(&path).unwrap();
            })
        };
        let mut socket_at_start = None;
        let mut spawn = || {
            socket_at_start = Some(path.exists());
            stand_in(&path, 5.0)
        };
        let started = start(&mut spawn, &path, QUICK);
        going.join().unwrap();
        assert_eq!(
            socket_at_start,
            Some(false),
            "the new bus started while the older one answered"
        );
        let mut bus = started.unwrap();
        assert!(answers(&path, bus.id(), Instant::now() + QUICK.answer));
        let _ = bus.kill();
        let _ = bus.wait();
    }

    #[test]
    fn a_stale_socket_left_by_a_killed_bus_is_not_taken_for_an_answer() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        drop(UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        // Wait out any parallel test's fork holding the inherited socket fd before exec closes it.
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
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let exits = start(&mut || Command::new("/bin/false").spawn(), &path, QUICK).unwrap_err();
        assert!(exits.contains("exited before it answered"), "{exits}");
        let silent = BusTiming {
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
        assert!(!Path::new(&format!("/proc/{}", pid.unwrap())).exists());
        let missing = start(&mut || Command::new("/nonexistent/dbus-daemon").spawn(), &path, QUICK).unwrap_err();
        assert!(missing.starts_with("The session bus could not start"), "{missing}");
    }

    #[test]
    fn a_bus_that_exits_is_started_again_and_each_restart_is_logged() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let mut starts = 0;
        let mut start_bus = || {
            starts += 1;
            stand_in(&path, 0.0)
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
        // An exiting bus closes its socket before reaping, so watch may log exit or silent-stop; both end with exit status: 0.
        let exits = logged.iter().filter(|l| l.ends_with(": exit status: 0")).count();
        let again = logged
            .iter()
            .filter(|l| l.contains("started again, as process"))
            .count();
        assert_eq!((exits, again), (2, 2), "{logged:?}");
    }

    #[test]
    fn a_bus_whose_socket_is_taken_from_it_is_stopped_and_started_again() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let mut spawn = || stand_in(&path, 30.0);
        let first = start(&mut spawn, &path, QUICK).unwrap();
        let pid = first.id();
        std::fs::remove_file(&path).unwrap();
        let mut logged = Vec::new();
        let mut last = keep_running(
            Some(first),
            &mut spawn,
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

    fn a_wedged_bus(path: &Path) -> (UnixListener, Vec<OwnedFd>) {
        let listener = UnixListener::bind(path).unwrap();
        rustix::net::listen(&listener, 0).unwrap();
        let address = SocketAddrUnix::new(path).unwrap();
        let mut queued = Vec::new();
        for _ in 0..64 {
            let flags = SocketFlags::NONBLOCK | SocketFlags::CLOEXEC;
            let socket = rustix::net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None).unwrap();
            match rustix::net::connect(&socket, &address) {
                Ok(()) => queued.push(socket),
                Err(Errno::AGAIN) if !queued.is_empty() => return (listener, queued),
                Err(other) => panic!("{other:?}"),
            }
        }
        panic!("the stand-in's backlog never filled");
    }

    fn within<T: Send + 'static>(limit: Duration, work: impl FnOnce() -> T + Send + 'static) -> T {
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(work());
        });
        match result.recv_timeout(limit) {
            Ok(value) => value,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("blocked past {limit:?} on a bus that accepts no connection")
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("the work panicked"),
        }
    }

    #[test]
    fn a_bus_is_started_and_given_up_on_in_time_while_a_wedged_older_one_keeps_its_socket() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let _wedged = a_wedged_bus(&path);
        let timing = BusTiming {
            answer: Duration::from_millis(300),
            ..QUICK
        };
        let spawned = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let result = within(Duration::from_secs(20), {
            let spawned = spawned.clone();
            move || {
                start(
                    &mut || {
                        spawned.store(true, std::sync::atomic::Ordering::SeqCst);
                        Command::new("/bin/sleep").arg("30").spawn()
                    },
                    &path,
                    timing,
                )
            }
        });
        assert!(spawned.load(std::sync::atomic::Ordering::SeqCst));
        let error = result.unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
    }

    #[test]
    fn a_bus_that_exits_while_a_wedged_older_one_keeps_its_socket_is_reported_as_exited() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let _wedged = a_wedged_bus(&path);
        let mut child = Command::new("/bin/sleep").arg("0.3").spawn().unwrap();
        let error = within(Duration::from_secs(20), move || {
            wait_until_it_answers(&mut child, &path, Duration::from_secs(60))
        })
        .unwrap_err();
        assert!(error.contains("exited before it answered"), "{error}");
    }

    #[test]
    fn a_running_bus_whose_socket_accepts_no_connection_is_stopped_in_time() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
        let _wedged = a_wedged_bus(&path);
        let timing = BusTiming {
            answer: Duration::from_millis(300),
            ..QUICK
        };
        let running = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = running.id();
        let logged = within(Duration::from_secs(20), move || {
            let mut logged = Vec::new();
            keep_running(
                Some(running),
                &mut || Command::new("/nonexistent/dbus-daemon").spawn(),
                &path,
                timing,
                &mut |line| logged.push(line.to_string()),
                Some(1),
            );
            logged
        });
        assert!(
            logged[0].starts_with(&format!("The session bus, process {pid}, no longer answered at")),
            "{logged:?}"
        );
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn a_bus_that_cannot_start_is_tried_again() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bus");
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

    /// With the machine's own daemon: the bus answers, and a killed one is
    /// replaced by one that answers. It starts a real bus, so it runs only
    /// where `CROWBAR_HOST_BUS_TESTS=1` asks for it, as CI does, and never on
    /// a person's desktop by chance. Even then the bus is cut off from the
    /// machine's: a configuration of its own that activates nothing, and a
    /// runtime directory, home, and data in a temporary directory.
    #[test]
    fn the_real_daemon_answers_and_is_started_again_after_a_kill() {
        if std::env::var_os("CROWBAR_HOST_BUS_TESTS").is_none_or(|v| v != "1") {
            eprintln!("skipped: it starts this machine's {DAEMON}; CROWBAR_HOST_BUS_TESTS=1 runs it");
            return;
        }
        assert!(
            Path::new(DAEMON).exists(),
            "CROWBAR_HOST_BUS_TESTS=1, but there is no {DAEMON}"
        );
        let home = TempDir::new().unwrap();
        let path = home.path().join("bus");
        let config = home.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                "<busconfig><type>session</type><listen>{}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\"/><allow eavesdrop=\"true\"/>\
                 <allow own=\"*\"/></policy></busconfig>",
                address_at(&path)
            ),
        )
        .unwrap();
        let mut alex = person(home.path());
        alex.uid = sys::uid();
        let mut start_bus = || {
            let mut command = app::app_command(DAEMON, &alex, "C.UTF-8");
            command
                .arg(format!("--config-file={}", config.display()))
                .args(["--nofork", "--nopidfile"])
                .arg(format!("--address={}", address_at(&path)))
                .env("XDG_RUNTIME_DIR", home.path())
                .env("XDG_DATA_HOME", home.path().join("data"))
                .env("XDG_CONFIG_HOME", home.path().join("config"))
                .env("DBUS_SESSION_BUS_ADDRESS", address_at(&path))
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            sys::end_with_parent(&mut command);
            command.spawn()
        };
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

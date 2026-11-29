//! The person's secret store (ADR 0041): gnome-keyring's login keyring, on
//! their session bus, which the unlock helper unlocks with the password the
//! person types at the lock screen, so they meet no second prompt.
//!
//! The helper asks the bus whether the login keyring is unlocked. When it
//! is, as after the desktop was locked, which leaves the keyring as it was,
//! nothing more is done. Otherwise it runs `gnome-keyring-daemon --replace
//! --unlock` as the person, with the password on its standard input alone:
//! that daemon unlocks the login keyring, or makes it with the password the
//! first time, and takes the place of any daemon the bus started on demand,
//! which a password sent to it does not unlock. The helper then asks the bus
//! again, so a keyring whose password is not the login's is found still
//! locked.

use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Void's keyring daemon, and the program that asks the session bus.
pub const DAEMON: &str = "/usr/bin/gnome-keyring-daemon";
pub const DBUS_SEND: &str = "/usr/bin/dbus-send";
/// What the daemon is asked to do: take the place of any daemon running, and
/// unlock the login keyring with the password on its standard input, as the
/// person's secret store and nothing else.
pub const DAEMON_ARGS: [&str; 3] = ["--replace", "--unlock", "--components=secrets"];
/// The login keyring, on the session bus.
const LOGIN: &str = "/org/freedesktop/secrets/collection/login";
/// How long each program may take before it is stopped.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What `dbus-send` is given to ask the session bus whether the login keyring
/// is locked. The bus starts the keyring's daemon on demand to answer.
pub fn locked_query() -> Vec<String> {
    [
        "--session",
        "--print-reply",
        "--reply-timeout=5000",
        "--dest=org.freedesktop.secrets",
        LOGIN,
        "org.freedesktop.DBus.Properties.Get",
        "string:org.freedesktop.Secret.Collection",
        "string:Locked",
    ]
    .map(String::from)
    .to_vec()
}

/// Whether `dbus-send`'s reply to [`locked_query`] says the login keyring is
/// unlocked: a reply that ends `boolean false`. An error, or no keyring,
/// says it is not.
pub fn says_unlocked(reply: &str) -> bool {
    reply
        .split_whitespace()
        .collect::<Vec<_>>()
        .ends_with(&["variant", "boolean", "false"])
}

/// Runs `command` to its end, with `input`, if any, on its standard input
/// and nothing after it, within `timeout`, and returns how it ended and what
/// it wrote. One that takes longer is stopped.
fn run(mut command: Command, input: Option<&[u8]>, timeout: Duration) -> Result<(ExitStatus, String), String> {
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // A child that ends without reading it is found by its status below.
        let _ = stdin.write_all(input);
    }
    let status = wait(&mut child, timeout)?;
    let mut output = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut output);
    }
    Ok((status, output))
}

fn wait(child: &mut Child, timeout: Duration) -> Result<ExitStatus, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("it did not finish within {} seconds", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the session bus says the login keyring is unlocked.
fn is_unlocked(as_person: &dyn Fn(&str) -> Result<Command, String>) -> Result<bool, String> {
    let mut command = as_person(DBUS_SEND)?;
    command.args(locked_query());
    let (_, reply) = run(command, None, TIMEOUT).map_err(|e| format!("The session bus did not answer: {e}"))?;
    Ok(says_unlocked(&reply))
}

/// Unlocks the person's login keyring with `password`, or makes it with that
/// password if there is none. `as_person` gives a command for a program, to
/// run as the person, in their environment.
pub fn unlock(as_person: &dyn Fn(&str) -> Result<Command, String>, password: &[u8]) -> Result<(), String> {
    if is_unlocked(as_person)? {
        return Ok(());
    }
    let mut command = as_person(DAEMON)?;
    command.args(DAEMON_ARGS);
    let (status, _) = run(command, Some(password), TIMEOUT).map_err(|e| format!("The keyring's daemon failed: {e}"))?;
    if !status.success() {
        return Err(format!("The keyring's daemon failed: {status}"));
    }
    if is_unlocked(as_person)? {
        Ok(())
    } else {
        Err("its password is not the login's".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::tests::TempDir;
    use std::path::Path;

    #[test]
    fn only_a_reply_that_the_keyring_is_not_locked_says_unlocked() {
        let reply = |value: &str| {
            format!(
                "method return time=1.5 sender=:1.3 -> destination=:1.9 serial=7 reply_serial=2\n   variant       boolean {value}\n"
            )
        };
        assert!(says_unlocked(&reply("false")));
        assert!(!says_unlocked(&reply("true")));
        assert!(!says_unlocked(""));
        assert!(!says_unlocked(
            "Error org.freedesktop.DBus.Error.UnknownMethod: Object does not exist at path “/org/freedesktop/secrets/collection/login”"
        ));
        assert!(!says_unlocked("   variant       string \"boolean false\"\n"));
    }

    #[test]
    fn the_daemon_takes_the_password_on_its_standard_input_and_not_its_arguments() {
        assert_eq!(DAEMON_ARGS, ["--replace", "--unlock", "--components=secrets"]);
        let query = locked_query();
        assert!(query.contains(&"--session".to_string()));
        assert!(query.contains(&LOGIN.to_string()));
        assert_eq!(query.last().map(String::as_str), Some("string:Locked"));
    }

    #[test]
    fn a_program_is_given_its_input_and_one_that_takes_too_long_is_stopped() {
        let mut cat = Command::new("/bin/sh");
        cat.args(["-c", "cat; echo ."]);
        let (status, output) = run(cat, Some(b"secret"), TIMEOUT).unwrap();
        assert!(status.success());
        assert_eq!(output, "secret.\n");
        let mut slow = Command::new("/bin/sh");
        slow.args(["-c", "sleep 5"]);
        let start = Instant::now();
        assert!(run(slow, None, Duration::from_millis(200)).is_err());
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    /// A session bus of its own, in a temporary directory, which ends when
    /// dropped, and the keyring daemon with it.
    struct Bus {
        bus: Child,
        dir: TempDir,
    }

    /// The environment of the test's bus and of what it runs: every
    /// directory is the test's own, so the host's keyring is never reached.
    fn environment(dir: &Path) -> Vec<(String, String)> {
        [
            ("HOME", dir.join("home").display().to_string()),
            ("XDG_RUNTIME_DIR", dir.join("run").display().to_string()),
            (
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", dir.join("run/bus").display()),
            ),
            ("PATH", "/usr/bin:/bin".into()),
            ("LANG", "C.UTF-8".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
    }

    impl Bus {
        fn command(&self, program: &str) -> Command {
            let mut command = Command::new(program);
            command.env_clear().envs(environment(&self.dir.0));
            command
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.bus.kill();
            let _ = self.bus.wait();
        }
    }

    /// Starts a bus of its own, where the host has a bus and gnome-keyring.
    fn private_bus() -> Option<Bus> {
        if ![DAEMON, DBUS_SEND, "/usr/bin/dbus-daemon"]
            .iter()
            .all(|p| Path::new(p).exists())
        {
            return None;
        }
        let dir = TempDir::new();
        for sub in ["home", "run"] {
            std::fs::create_dir(dir.0.join(sub)).unwrap();
            std::fs::set_permissions(dir.0.join(sub), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        }
        let socket = dir.0.join("run/bus");
        let bus = Command::new("/usr/bin/dbus-daemon")
            .env_clear()
            .envs(environment(&dir.0))
            .args(["--session", "--nofork", "--nopidfile"])
            .arg(format!("--address=unix:path={}", socket.display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let bus = Bus { bus, dir };
        let deadline = Instant::now() + Duration::from_secs(5);
        while std::os::unix::net::UnixStream::connect(&socket).is_err() {
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Some(bus)
    }

    /// The process that holds the secret store's name on the bus.
    fn owner(bus: &Bus) -> String {
        let mut command = bus.command(DBUS_SEND);
        command.args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus.GetConnectionUnixProcessID",
            "string:org.freedesktop.secrets",
        ]);
        run(command, None, TIMEOUT)
            .unwrap()
            .1
            .split_whitespace()
            .last()
            .unwrap_or("")
            .to_string()
    }

    /// Ends the daemon that holds the secret store's name, as a crash would.
    fn kill_daemon(bus: &Bus) {
        let pid = owner(bus);
        assert!(pid.parse::<u32>().is_ok(), "{pid}");
        Command::new("/bin/kill").arg(&pid).status().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Path::new(&format!("/proc/{pid}")).exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Against a real gnome-keyring, where the host has one: the password
    /// makes the login keyring the first time, an unlocked keyring is left
    /// as it is, and a daemon the bus started again is unlocked by the
    /// password and not by another.
    #[test]
    fn the_password_makes_and_unlocks_the_login_keyring_of_a_real_daemon() {
        let Some(bus) = private_bus() else {
            eprintln!("No gnome-keyring and session bus on this host; skipped");
            return;
        };
        let as_person = |program: &str| Ok(bus.command(program));
        assert_eq!(is_unlocked(&as_person), Ok(false));
        assert_eq!(unlock(&as_person, b"crowbar"), Ok(()));
        assert!(bus.dir.0.join("home/.local/share/keyrings/login.keyring").exists());
        let daemon = owner(&bus);
        assert_eq!(unlock(&as_person, b"crowbar"), Ok(()));
        assert_eq!(owner(&bus), daemon, "an unlocked keyring is left as it is");
        kill_daemon(&bus);
        assert_eq!(is_unlocked(&as_person), Ok(false));
        assert_eq!(
            unlock(&as_person, b"another"),
            Err("its password is not the login's".to_string())
        );
        assert_eq!(unlock(&as_person, b"crowbar"), Ok(()));
        assert_eq!(is_unlocked(&as_person), Ok(true));
    }
}

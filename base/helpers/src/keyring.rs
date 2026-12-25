//! The person's secret store: gnome-keyring's login keyring, on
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

use crowbar_ipc::secret_service::{BUS_NAME, COLLECTION_INTERFACE, LOCKED_PROPERTY, LOGIN_COLLECTION_PATH};
use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Void's keyring daemon.
const DAEMON: &str = "/usr/bin/gnome-keyring-daemon";
/// The program that asks the session bus.
const DBUS_SEND: &str = "/usr/bin/dbus-send";
/// What the daemon is asked to do: take the place of any daemon running, and
/// unlock the login keyring with the password on its standard input, as the
/// person's secret store and nothing else.
const DAEMON_ARGS: [&str; 3] = ["--replace", "--unlock", "--components=secrets"];
/// How long each program may take before it is stopped.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What `dbus-send` is given to ask the session bus whether the login keyring
/// is locked. The bus starts the keyring's daemon on demand to answer.
fn locked_query() -> [String; 8] {
    [
        "--session".to_owned(),
        "--print-reply".to_owned(),
        "--reply-timeout=5000".to_owned(),
        format!("--dest={BUS_NAME}"),
        LOGIN_COLLECTION_PATH.to_owned(),
        "org.freedesktop.DBus.Properties.Get".to_owned(),
        format!("string:{COLLECTION_INTERFACE}"),
        format!("string:{LOCKED_PROPERTY}"),
    ]
}

/// The login keyring, as the session bus tells of it.
#[derive(Debug, PartialEq)]
enum Login {
    Unlocked,
    /// Locked, or not made yet.
    Locked,
}

/// What `dbus-send`'s answer to [`locked_query`], everything it wrote, says
/// of the login keyring. A daemon with no login keyring answers that there
/// is no such object; any other error is the bus's, or the daemon's.
fn login_from(answered: bool, output: &str) -> Result<Login, String> {
    let words: Vec<_> = output.split_whitespace().collect();
    if answered && words.ends_with(&["variant", "boolean", "false"]) {
        return Ok(Login::Unlocked);
    }
    if answered && words.ends_with(&["variant", "boolean", "true"]) {
        return Ok(Login::Locked);
    }
    let no_such_object = ["UnknownMethod", "UnknownObject", "NoSuchObject"]
        .iter()
        .any(|error| output.contains(&format!("Error.{error}")));
    if !answered && no_such_object {
        return Ok(Login::Locked);
    }
    Err(format!(
        "The session bus did not say whether the keyring is locked: {}",
        output.lines().next().unwrap_or("no answer")
    ))
}

/// Runs `command` to its end, with `input`, if any, on its standard input
/// and nothing after it, within `timeout`, and returns how it ended and,
/// when `output` is set, what it wrote. One that takes longer is stopped. A
/// program whose output is not wanted writes to nothing, so a daemon it
/// leaves holds no pipe of ours.
fn run(
    mut command: Command,
    input: Option<&[u8]>,
    output: bool,
    timeout: Duration,
) -> Result<(ExitStatus, String), String> {
    let out = || if output { Stdio::piped() } else { Stdio::null() };
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(out())
        .stderr(out());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // A child that ends without reading it is found by its status below.
        let _ = stdin.write_all(input);
    }
    let status = wait(&mut child, timeout)?;
    let mut written = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut written);
    }
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut written);
    }
    Ok((status, written))
}

/// Waits for `child` to end, for at most `timeout`, and stops it after.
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

/// The login keyring, as the session bus tells of it.
fn login(as_person: &dyn Fn(&str) -> Result<Command, String>) -> Result<Login, String> {
    let deadline = Instant::now() + TIMEOUT;
    let query = || {
        let mut command = as_person(DBUS_SEND)?;
        command.args(locked_query());
        let remaining = deadline.saturating_duration_since(Instant::now());
        run(command, None, true, remaining).map_err(|e| format!("The session bus did not answer: {e}"))
    };
    let (mut status, mut output) = query()?;
    let no_reply = !status.success() && output.starts_with("Error org.freedesktop.DBus.Error.NoReply:");
    if no_reply && Instant::now() < deadline {
        (status, output) = query()?;
    }
    login_from(status.success(), &output)
}

/// Unlocks the person's login keyring with `password`, or makes it with that
/// password if there is none. `as_person` gives a command for a program, to
/// run as the person, in their environment.
pub(crate) fn unlock(as_person: &dyn Fn(&str) -> Result<Command, String>, password: &[u8]) -> Result<(), String> {
    if login(as_person)? == Login::Unlocked {
        return Ok(());
    }
    let mut command = as_person(DAEMON)?;
    command.args(DAEMON_ARGS);
    let (status, _) =
        run(command, Some(password), false, TIMEOUT).map_err(|e| format!("The keyring's daemon failed: {e}"))?;
    match login(as_person)? {
        Login::Unlocked => Ok(()),
        Login::Locked if status.success() => Err("its password is not the login's".into()),
        Login::Locked => Err(format!(
            "its password is not the login's, or its daemon failed: {status}"
        )),
    }
}

// Real daemon runs in guest boot checks; these unit tests must never start a keyring or host bus.
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const DISCONNECTED: &str = "echo 'Error org.freedesktop.DBus.Error.NoReply: Message recipient disconnected from message bus without replying' >&2; exit 1";
    const LOCKED: &str = "echo 'variant boolean true'";
    const UNLOCKED: &str = "echo 'variant boolean false'";

    fn scripted_unlock(steps: &[(&str, &str)]) -> Result<(), String> {
        let calls = Cell::new(0);
        let result = unlock(
            &|program| {
                let (expected, script) = steps[calls.get()];
                assert_eq!(program, expected);
                calls.set(calls.get() + 1);
                let mut command = Command::new("/bin/sh");
                command.args(["-c", script]);
                Ok(command)
            },
            b"",
        );
        assert_eq!(calls.get(), steps.len(), "{result:?}");
        result
    }

    #[test]
    fn a_disconnected_keyring_is_queried_again_without_repeating_the_unlock() {
        scripted_unlock(&[
            (DBUS_SEND, DISCONNECTED),
            (DBUS_SEND, LOCKED),
            (DAEMON, "cat >/dev/null"),
            (DBUS_SEND, DISCONNECTED),
            (DBUS_SEND, UNLOCKED),
        ])
        .unwrap();
    }

    #[test]
    fn a_keyring_that_stays_unreachable_or_refuses_the_query_is_left_alone() {
        let error = scripted_unlock(&[(DBUS_SEND, DISCONNECTED), (DBUS_SEND, DISCONNECTED)]).unwrap_err();
        assert!(error.contains("NoReply"));
        let refused = "echo 'Error org.freedesktop.DBus.Error.AccessDenied: denied' >&2; exit 1";
        let error = scripted_unlock(&[(DBUS_SEND, refused)]).unwrap_err();
        assert!(error.contains("AccessDenied"));
    }

    #[test]
    fn a_keyring_that_reports_locked_after_a_disconnect_stays_locked() {
        let error = scripted_unlock(&[
            (DBUS_SEND, LOCKED),
            (DAEMON, "cat >/dev/null"),
            (DBUS_SEND, DISCONNECTED),
            (DBUS_SEND, LOCKED),
        ])
        .unwrap_err();
        assert_eq!(error, "its password is not the login's");
    }

    fn reply(value: &str) -> String {
        format!(
            "method return time=1.5 sender=:1.3 -> destination=:1.9 serial=7 reply_serial=2\n   variant       boolean {value}\n"
        )
    }

    #[test]
    fn the_bus_answer_says_whether_the_login_keyring_is_unlocked() {
        assert_eq!(login_from(true, &reply("false")), Ok(Login::Unlocked));
        assert_eq!(login_from(true, &reply("true")), Ok(Login::Locked));
        for error in ["UnknownMethod", "UnknownObject"] {
            let output = format!(
                "Error org.freedesktop.DBus.Error.{error}: Object does not exist at path “{LOGIN_COLLECTION_PATH}”\n"
            );
            assert_eq!(login_from(false, &output), Ok(Login::Locked), "{error}");
        }
        assert_eq!(
            login_from(false, "Error org.freedesktop.Secret.Error.NoSuchObject: no such\n"),
            Ok(Login::Locked)
        );
        assert!(login_from(true, "   variant       string \"boolean false\"\n").is_err());
        assert!(login_from(false, &reply("false")).is_err());
        let bus_down = login_from(
            false,
            "Failed to open connection to \"session\" message bus: No such file\n",
        );
        assert!(
            bus_down
                .unwrap_err()
                .contains("did not say whether the keyring is locked: Failed to open")
        );
        assert!(login_from(false, "").unwrap_err().ends_with("no answer"));
    }

    #[test]
    fn the_daemon_replaces_any_running_and_unlocks_the_secret_store() {
        assert_eq!(DAEMON_ARGS, ["--replace", "--unlock", "--components=secrets"]);
        assert_eq!(
            locked_query(),
            [
                "--session",
                "--print-reply",
                "--reply-timeout=5000",
                "--dest=org.freedesktop.secrets",
                "/org/freedesktop/secrets/collection/login",
                "org.freedesktop.DBus.Properties.Get",
                "string:org.freedesktop.Secret.Collection",
                "string:Locked",
            ]
        );
    }

    /// The password goes on the daemon's standard input, never in its
    /// arguments, and nothing it leaves running holds a pipe of ours.
    #[test]
    fn a_program_is_given_its_input_and_one_that_takes_too_long_is_stopped() {
        let mut cat = Command::new("/bin/sh");
        cat.args(["-c", "cat; echo .; echo said >&2"]);
        let (status, output) = run(cat, Some(b"secret"), true, TIMEOUT).unwrap();
        assert!(status.success());
        assert_eq!(output, "secret.\nsaid\n");
        let mut leaves = Command::new("/bin/sh");
        leaves.args(["-c", "cat >/dev/null; sleep 30 & exit 0"]);
        let start = Instant::now();
        let (status, output) = run(leaves, Some(b"secret"), false, TIMEOUT).unwrap();
        assert!(status.success() && output.is_empty());
        assert!(start.elapsed() < Duration::from_secs(10));
        let mut slow = Command::new("/bin/sh");
        slow.args(["-c", "sleep 30"]);
        let start = Instant::now();
        assert!(run(slow, None, true, Duration::from_millis(200)).is_err());
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}

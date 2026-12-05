//! App launch helpers: desktop entry validation, app environment, `as-app`,
//! and process launching in a new session.

use super::{accessibility_bus, session_bus};
use crate::sys::{self, Account};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const APPS_LOG: &str = "/var/log/crowbar-apps.log";
/// Maximum bytes scanned from the apps log to extract a launch failure reason.
const MAX_DIAGNOSTIC_SCAN_BYTES: u64 = 4096;
/// Maximum byte length of the launch failure diagnostic returned to callers.
const MAX_DIAGNOSTIC_BYTES: usize = 256;
/// The compositor's socket for apps, as Base links it into the person's
/// runtime directory.
const WAYLAND_DISPLAY: &str = "wayland-0";
/// Where Void keeps the system's `LANG`.
pub(crate) const LOCALE: &str = "/etc/locale.conf";
/// How long `gio launch` may take to start an app.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);
/// Most file or link arguments one launch request may pass to `gio launch`.
pub(crate) const MAX_LAUNCH_ARGS: usize = 64;
/// Longest single file or link argument passed to `gio launch`, in bytes.
pub(crate) const MAX_LAUNCH_ARG_BYTES: usize = 4096;

/// The desktop entry at this full path, if it is a file.
pub fn desktop_path(value: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute() || path.extension().is_none_or(|e| e != "desktop") {
        return Err("Only a desktop entry, by its full path, can be launched".into());
    }
    if !std::fs::metadata(&path).map_err(|e| e.to_string())?.is_file() {
        return Err("A desktop entry must be a file".into());
    }
    Ok(path)
}

/// Validates optional file or URI arguments forwarded to `gio launch`.
pub fn validate_launch_args(args: &[String]) -> Result<(), String> {
    if args.len() > MAX_LAUNCH_ARGS {
        return Err(format!(
            "At most {MAX_LAUNCH_ARGS} file or link arguments may be passed"
        ));
    }
    for arg in args {
        if arg.is_empty() {
            return Err("A file or link argument must not be empty".into());
        }
        if arg.len() > MAX_LAUNCH_ARG_BYTES {
            return Err("A file or link argument is too long".into());
        }
        if arg.contains('\0') {
            return Err("A file or link argument must not contain a NUL byte".into());
        }
    }
    Ok(())
}

/// The system's `LANG`, as Void's locale.conf sets it, or C.UTF-8.
pub fn system_locale(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(name, value)| name.trim() == "LANG" && !value.trim().is_empty())
        .map(|(_, value)| value.trim().trim_matches('"').to_string())
        .unwrap_or_else(|| "C.UTF-8".into())
}

/// The `PATH` an app gets: the person's own programs first.
pub fn app_path(person: &Account) -> String {
    format!(
        "{}/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin",
        person.dir.display()
    )
}

/// What a login gives the person, and what the desktop adds, with the
/// session bus the launcher keeps for them, and what tells an app to offer
/// the tree of its controls on the accessibility bus.
pub fn app_environment(person: &Account, locale: &str) -> Vec<(String, String)> {
    let home = person.dir.display();
    let shell = if person.shell.is_empty() {
        "/bin/sh"
    } else {
        &person.shell
    };
    [
        ("HOME", home.to_string()),
        ("USER", person.name.clone()),
        ("LOGNAME", person.name.clone()),
        ("SHELL", shell.into()),
        ("PATH", app_path(person)),
        ("LANG", locale.into()),
        ("XDG_RUNTIME_DIR", format!("/run/user/{}", person.uid)),
        ("DBUS_SESSION_BUS_ADDRESS", session_bus::address(person.uid)),
        ("XDG_CURRENT_DESKTOP", "CrowbarOS".into()),
        ("XDG_SESSION_TYPE", "wayland".into()),
        ("WAYLAND_DISPLAY", WAYLAND_DISPLAY.into()),
        ("BROWSER", "chromium".into()),
        ("XCURSOR_THEME", "Vanilla-DMZ".into()),
        ("XCURSOR_SIZE", "24".into()),
        ("CROWBAR_DISPLAY_SOCKET", "/run/crowbar-displays/socket".into()),
        ("CROWBAR_SESSION", "crowbaros".into()),
        ("RUST_LOG", "info".into()),
    ]
    .into_iter()
    .chain(
        accessibility_bus::ENVIRONMENT
            .into_iter()
            .map(|(name, value)| (name, value.to_string())),
    )
    .map(|(name, value)| (name.to_string(), value))
    .collect()
}

/// A program as the launcher starts an app: with the person's environment
/// and nothing of this process's, starting in the person's home.
pub(crate) fn app_command(program: &str, person: &Account, locale: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(app_environment(person, locale))
        .current_dir(&person.dir);
    command
}

/// `gio launch` for this entry and optional file/link arguments, as the
/// launcher itself, so as the person, with the person's environment and
/// nothing of the launcher's.
pub(super) fn launch_command(entry: &Path, args: &[String], person: &Account) -> Command {
    let mut command = app_command("/usr/bin/gio", person, &system_locale(Path::new(LOCALE)));
    command.arg("launch");
    if !args.is_empty() {
        command.arg("--");
    }
    command.arg(entry).args(args).stdin(Stdio::null());
    command
}

/// `crowbar-launcher as-app PROGRAM [ARGS]`: the program, as the launcher
/// starts an app. It changes no account, so only a process that is already
/// the person's, with user ID `runner`, gets one.
pub fn as_app(command: &[String], runner: u32, person: &Account, locale: &str) -> Result<Command, String> {
    let Some((program, args)) = command.split_first() else {
        return Err("usage: crowbar-launcher as-app PROGRAM [ARGS]".into());
    };
    if runner != person.uid {
        return Err("Only the person's account runs a program as an app".into());
    }
    let mut command = app_command(program, person, locale);
    command.args(args);
    Ok(command)
}

/// A short-lived tool command run as the person with a minimal, clean environment.
pub(super) fn person_tool(program: &str, person: &Account) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("HOME", &person.dir)
        .env("USER", &person.name)
        .env("LOGNAME", &person.name)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("XDG_RUNTIME_DIR", format!("/run/user/{}", person.uid))
        .stdin(Stdio::null());
    command
}

/// Reads the bounded line `gio` itself wrote to `log_path` at or after
/// `start_offset`. Running apps write to the same log, so no other line counts.
fn read_launch_diagnostic(log_path: &Path, start_offset: u64) -> Option<String> {
    let mut file = std::fs::File::open(log_path).ok()?;
    file.seek(SeekFrom::Start(start_offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_DIAGNOSTIC_SCAN_BYTES).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let chosen = text.lines().map(str::trim).find(|line| line.starts_with("gio:"))?;
    let cleaned: String = chosen.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(MAX_DIAGNOSTIC_BYTES);
    while !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_string())
}

/// Runs a launch in a session of its own, its output to the apps' log, and
/// waits for it to finish, as `gio launch` does once the app has started.
pub(super) fn run_launch(command: &mut Command) -> Result<(), String> {
    run_launch_with_log(command, Path::new(APPS_LOG))
}

pub(super) fn run_launch_with_log(command: &mut Command, log_path: &Path) -> Result<(), String> {
    let log = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(log_path)
        .map_err(|e| e.to_string())?;
    let start_offset = log.metadata().map(|m| m.len()).unwrap_or(0);
    command.stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
    sys::new_session(command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + LAUNCH_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return if status.success() {
                Ok(())
            } else if let Some(detail) = read_launch_diagnostic(log_path, start_offset) {
                Err(format!("The application failed to launch: {detail}"))
            } else {
                Err("The application failed to launch".into())
            };
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "The launch took longer than {} seconds",
                LAUNCH_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

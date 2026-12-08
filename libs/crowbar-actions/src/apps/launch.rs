use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crowbar_ipc::line::{LineError, MAX_LAUNCH_REQUEST_BYTES, line_exchange_with_timeouts};
use crowbar_protocol::launcher::{self, PersonRequest};
use serde_json::Value;

use super::catalog::{current_locale, discover_personal_and_system, personal_application_dir, system_application_dirs};
use super::desktop_entry::{is_executable, validate_args_for_desktop_file};
use super::types::{AppStartResult, AppsStartArgs, Caller, DesktopEntry, Launch, StartFor};
use crate::error::ActionError;
use crate::windows::{self, WindowOp};

/// Environment variable overriding Base's launcher service socket path.
///
/// The shell sets this to `/run/crowbar-launch/socket`; tests use it to inject
/// a temporary socket. When unset, callers running as the person's account
/// connect to `$XDG_RUNTIME_DIR/crowbar-launcher/socket` (or
/// `/run/user/<euid>/crowbar-launcher/socket`).
pub const ENV_LAUNCH_SOCKET: &str = launcher::SOCKET_ENV;

/// Maximum number of file or link arguments accepted by `apps start`.
pub const MAX_START_ARGS: usize = launcher::MAX_LAUNCH_ARGS;

/// Maximum byte length of a single file path or link passed to `apps start`.
pub const MAX_START_ARG_BYTES: usize = launcher::MAX_LAUNCH_ARG_BYTES;

/// Where an app's output goes: Base's launcher service sends the person's
/// apps' there, and `apps start` a thread's. The person owns it on Base.
pub const APPS_LOG: &str = "/var/log/crowbar-apps.log";
/// How long `gio launch` may take to start a thread's app, as Base's launcher
/// service allows for the person's.
const THREAD_LAUNCH_TIMEOUT: Duration = launcher::LAUNCH_TIMEOUT;
/// Most bytes of the apps' log read back for `gio`'s reason a launch failed.
const MAX_DIAGNOSTIC_SCAN_BYTES: u64 = 4096;
/// Longest reason a failed launch reports.
const MAX_DIAGNOSTIC_BYTES: usize = 256;
/// Slightly below Lever's 10 s OS action timeout while above `crowbar-launcher`'s
/// 8 s `gio launch` timeout so launcher timeouts return a structured refusal.
const LAUNCH_READ_TIMEOUT: Duration = Duration::from_secs(9);
const LAUNCH_WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const _: () = assert!(LAUNCH_READ_TIMEOUT.as_secs() > THREAD_LAUNCH_TIMEOUT.as_secs());

/// Resolves Base's launcher service socket path for the current process:
/// `$CROWBAR_LAUNCH_SOCKET` when set and non-empty, otherwise
/// `$XDG_RUNTIME_DIR/crowbar-launcher/socket`, otherwise
/// `/run/user/<euid>/crowbar-launcher/socket`.
pub fn default_launcher_socket_path() -> PathBuf {
    launcher::socket_for_caller(
        env::var_os(ENV_LAUNCH_SOCKET),
        env::var_os("XDG_RUNTIME_DIR"),
        crowbar_ipc::peer::current_euid(),
    )
}

/// Returns `true` if `value` is a syntactically valid URI (`scheme:rest` per
/// RFC 3986, non-empty rest, no ASCII whitespace or control characters).
pub fn is_valid_uri(value: &str) -> bool {
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    if scheme.is_empty() || rest.is_empty() {
        return false;
    }
    let mut bytes = scheme.bytes();
    if !bytes.next().is_some_and(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    if !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
        return false;
    }
    !value.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
}

/// Heuristic used by CLI positional arguments to distinguish a link (such as
/// `https://example.org` or `mailto:person@example.org`) from a local file path.
pub fn looks_like_cli_link(value: &str) -> bool {
    if value.starts_with('/') || value.starts_with("./") || value.starts_with("../") || value.starts_with("~/") {
        return false;
    }
    if !is_valid_uri(value) {
        return false;
    }
    if let Some((scheme, rest)) = value.split_once(':') {
        rest.starts_with("//") || scheme.eq_ignore_ascii_case("mailto")
    } else {
        false
    }
}

fn map_line_error(err: LineError, socket: &Path) -> ActionError {
    match err {
        LineError::Connect(e) => match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => ActionError::unavailable(format!(
                "Base's launcher service is unavailable at {}: {e}",
                socket.display()
            )),
            io::ErrorKind::PermissionDenied => ActionError::permission_denied(format!(
                "Permission denied connecting to Base's launcher service at {}: {e}",
                socket.display()
            )),
            _ => ActionError::io(format!(
                "Failed to connect to Base's launcher service at {}: {e}",
                socket.display()
            )),
        },
        LineError::Io(e) => match e.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                ActionError::unavailable("Timed out waiting for Base's launcher service.")
            }
            io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe => {
                ActionError::unavailable(format!("Base's launcher service disconnected: {e}"))
            }
            _ => ActionError::io(format!("Launcher service I/O error: {e}")),
        },
        LineError::Oversized { limit } => ActionError::corrupt_state(format!(
            "Base's launcher service reply exceeded the {limit}-byte limit."
        )),
        LineError::Incomplete => {
            ActionError::unavailable("Base's launcher service closed the connection before replying.")
        }
        LineError::Json(e) => ActionError::corrupt_state(format!("Invalid JSON from Base's launcher service: {e}")),
    }
}

/// Sends a `launch` request for an already-resolved `.desktop` path (with
/// optional file or link arguments) to Base's launcher service at `socket`.
///
/// Shared by `apps start` (over the person's launcher socket) and the shell's
/// launcher (over `CROWBAR_LAUNCH_SOCKET`).
pub fn launch_desktop_at(socket: &Path, desktop: &Path, args: &[String]) -> Result<(), ActionError> {
    let desktop_str = desktop
        .to_str()
        .ok_or_else(|| ActionError::invalid_input("Desktop entry path is not valid UTF-8."))?;
    let request = PersonRequest::Launch {
        desktop: desktop_str.to_owned(),
        args: args.to_vec(),
    };
    let encoded_len = serde_json::to_vec(&request)
        .map_err(|e| ActionError::internal(e.to_string()))?
        .len()
        + 1;
    if encoded_len > MAX_LAUNCH_REQUEST_BYTES {
        return Err(ActionError::invalid_input(format!(
            "Launch request exceeds the {MAX_LAUNCH_REQUEST_BYTES}-byte launcher limit."
        )));
    }
    let reply: Value = line_exchange_with_timeouts(
        socket,
        &request,
        launcher::MAX_REPLY_BYTES,
        LAUNCH_READ_TIMEOUT,
        LAUNCH_WRITE_TIMEOUT,
    )
    .map_err(|err| map_line_error(err, socket))?;

    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    let message = reply
        .get("error")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("Base's launcher service refused the launch.");
    if message.starts_with("Only the person") || message.starts_with("Only the shell") {
        Err(ActionError::permission_denied(message))
    } else if message.starts_with("The launch took longer than") {
        Err(ActionError::unavailable(message))
    } else {
        Err(ActionError::io(message))
    }
}

/// Starts an app by its desktop entry ID as the caller in the environment
/// ([`Caller::from_env`]) asks, using the caller's XDG directories and
/// current working directory.
pub fn start(args: &AppsStartArgs) -> Result<AppStartResult, ActionError> {
    let cwd = env::current_dir().map_err(|e| ActionError::io(format!("Could not read current directory: {e}")))?;
    let caller = Caller::from_env(|name| env::var_os(name))?;
    let windows = windows::SocketWindows::from_env();
    start_as(
        args,
        &caller,
        personal_application_dir().as_deref(),
        &system_application_dirs(),
        &current_locale(),
        &cwd,
        &Launch {
            launcher_socket: &default_launcher_socket_path(),
            windows: &windows,
            gio: Path::new("gio"),
            apps_log: Path::new(APPS_LOG),
        },
    )
}

#[cfg(test)]
pub(crate) fn start_with(
    args: &AppsStartArgs,
    personal_dir: Option<&Path>,
    system_dirs: &[PathBuf],
    locale: &str,
    cwd: &Path,
    socket: &Path,
) -> Result<AppStartResult, ActionError> {
    let windows = windows::SocketWindows::disabled();
    start_as(
        args,
        &Caller::Person,
        personal_dir,
        system_dirs,
        locale,
        cwd,
        &Launch {
            launcher_socket: socket,
            windows: &windows,
            gio: Path::new("gio"),
            apps_log: Path::new(APPS_LOG),
        },
    )
}

/// Starts an app by its desktop entry ID for `caller`.
///
/// A thread starts its own app by default, with `gio launch` on its own
/// socket, and the person's with `for: "person"`, through the launcher. Either
/// way it first tells Fulcrum, and starts nothing if Fulcrum does not answer.
/// The person always starts their own, through the launcher.
pub fn start_as(
    args: &AppsStartArgs,
    caller: &Caller,
    personal_dir: Option<&Path>,
    system_dirs: &[PathBuf],
    locale: &str,
    cwd: &Path,
    launch: &Launch<'_>,
) -> Result<AppStartResult, ActionError> {
    let started_for = match (caller, args.start_for) {
        (Caller::Thread { .. }, None) => StartFor::Agent,
        (_, Some(start_for)) => start_for,
        (Caller::Person, None) => StartFor::Person,
    };
    if *caller == Caller::Person && started_for == StartFor::Agent {
        return Err(ActionError::invalid_input(
            "Only a thread has an Agent's workspace to start an app in. Leave out 'for' to start your own app.",
        ));
    }
    let (entry, launch_args) = resolve_start(args, personal_dir, system_dirs, locale, cwd)?;

    if let Caller::Thread { .. } = caller {
        match launch.windows.perform(&WindowOp::StartingApp)? {
            windows::Answer::Done(()) => {}
            windows::Answer::Refused(refusal) => return Err(windows::refusal_error(refusal)),
        }
    }
    match (caller, started_for) {
        (Caller::Thread { id, socket }, StartFor::Agent) => {
            launch_for_thread(launch, &entry.path, &launch_args, id, socket)?;
        }
        _ => launch_desktop_at(launch.launcher_socket, &entry.path, &launch_args)?,
    }
    Ok(AppStartResult {
        id: entry.id.clone(),
        name: entry.name.clone(),
        started: true,
        started_for,
    })
}

/// Checks `apps start`'s arguments and finds the desktop entry, returning it
/// with the file or link arguments to launch it with.
fn resolve_start(
    args: &AppsStartArgs,
    personal_dir: Option<&Path>,
    system_dirs: &[PathBuf],
    locale: &str,
    cwd: &Path,
) -> Result<(DesktopEntry, Vec<String>), ActionError> {
    if args.id.is_empty() || args.id.trim() != args.id || args.id.contains('/') || args.id.contains('\0') {
        return Err(ActionError::invalid_input(format!(
            "Invalid app ID '{}'. Run 'crowbar apps list' to see available app IDs.",
            args.id
        )));
    }
    if !args.files.is_empty() && args.link.is_some() {
        return Err(ActionError::invalid_input("Pass either 'files' or 'link', not both."));
    }
    if args.files.len() > MAX_START_ARGS {
        return Err(ActionError::invalid_input(format!(
            "At most {MAX_START_ARGS} files may be opened at once."
        )));
    }

    let mut launch_args = Vec::with_capacity(args.files.len() + usize::from(args.link.is_some()));
    for file in &args.files {
        if file.is_empty() || file.contains('\0') {
            return Err(ActionError::invalid_input(
                "File path must not be empty or contain NUL.",
            ));
        }
        let resolved = if Path::new(file).is_absolute() {
            file.clone()
        } else {
            cwd.join(file)
                .to_str()
                .ok_or_else(|| ActionError::invalid_input("Resolved file path is not valid UTF-8."))?
                .to_string()
        };
        if resolved.len() > MAX_START_ARG_BYTES {
            return Err(ActionError::invalid_input("File path exceeds the 4096-byte limit."));
        }
        launch_args.push(resolved);
    }
    if let Some(link) = &args.link {
        if link.len() > MAX_START_ARG_BYTES {
            return Err(ActionError::invalid_input("Link exceeds the 4096-byte limit."));
        }
        if !is_valid_uri(link) {
            return Err(ActionError::invalid_input(format!(
                "Invalid link '{link}'. Expected a URI with a scheme (for example 'https://example.org')."
            )));
        }
        launch_args.push(link.clone());
    }

    let entries = discover_personal_and_system(personal_dir, system_dirs, locale, is_executable);
    let Some(entry) = entries.iter().find(|e| e.id == args.id) else {
        let desktop_hint = format!("{}.desktop", args.id);
        let hint = if !args.id.ends_with(".desktop") && entries.iter().any(|e| e.id == desktop_hint) {
            format!(" Did you mean '{desktop_hint}'?")
        } else {
            String::new()
        };
        return Err(ActionError::invalid_input(format!(
            "Unknown app ID '{}'.{hint} Run 'crowbar apps list' to see available apps.",
            args.id
        )));
    };

    validate_args_for_desktop_file(&entry.path, &launch_args).map_err(ActionError::invalid_input)?;

    Ok((entry.clone(), launch_args))
}

/// Starts a thread's app: `gio launch` for the entry, with the thread's ID and
/// its own Wayland socket, in a process group of its own so it outlives this
/// call, and in this process's control group, which is the thread's. Its
/// output goes to the apps' log, or nowhere where that cannot be opened.
/// Waits for `gio` to finish, as it does once the app has started.
fn launch_for_thread(
    launch: &Launch<'_>,
    desktop: &Path,
    args: &[String],
    thread: &str,
    socket: &Path,
) -> Result<(), ActionError> {
    let Launch { gio, apps_log, .. } = *launch;
    let mut command = Command::new(gio);
    command.arg("launch");
    if !args.is_empty() {
        command.arg("--");
    }
    command
        .arg(desktop)
        .args(args)
        .env(crate::root_helper::ENV_THREAD_ID, thread)
        .env("WAYLAND_DISPLAY", socket)
        .stdin(Stdio::null())
        .process_group(0);
    if let Some(home) = env::var_os("HOME").filter(|home| Path::new(home).is_absolute()) {
        command.current_dir(home);
    }
    let log = fs::OpenOptions::new().append(true).open(apps_log).ok();
    let start_offset = log
        .as_ref()
        .and_then(|log| log.metadata().ok())
        .map_or(0, |meta| meta.len());
    if let Some(err_file) = log
        && let Ok(out) = err_file.try_clone()
    {
        command.stdout(out).stderr(err_file);
    } else {
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let mut child = command
        .spawn()
        .map_err(|e| ActionError::unavailable(format!("Could not run {} to start the app: {e}", gio.display())))?;
    match wait_for_launch(&mut child, THREAD_LAUNCH_TIMEOUT)
        .map_err(|e| ActionError::io(format!("Failed waiting for {}: {e}", gio.display())))?
    {
        LaunchEnd::Exited(status) if status.success() => Ok(()),
        LaunchEnd::Exited(_) => Err(ActionError::io(match read_launch_diagnostic(apps_log, start_offset) {
            Some(detail) => format!("The application failed to launch: {detail}"),
            None => "The application failed to launch.".to_string(),
        })),
        LaunchEnd::TimedOut => Err(ActionError::unavailable(format!(
            "The launch took longer than {} seconds.",
            THREAD_LAUNCH_TIMEOUT.as_secs()
        ))),
    }
}

/// How a launch that was waited for ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchEnd {
    /// It exited, with this status.
    Exited(ExitStatus),
    /// It was still running when the wait ran out, and was killed and reaped.
    TimedOut,
}

/// Waits at most `timeout` for a spawned launch to exit, looking every 20 ms.
/// One still running then is killed and reaped. Base's launcher service waits
/// for the person's launches the same way.
///
/// An error is the one `try_wait` gave, and leaves the launch as it was.
pub fn wait_for_launch(child: &mut Child, timeout: Duration) -> io::Result<LaunchEnd> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(LaunchEnd::Exited(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(LaunchEnd::TimedOut);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The bounded line `gio` itself wrote to the apps' log at or after
/// `start_offset`. Running apps write to the same log, so no other line
/// counts. Base's launcher service reads it the same way.
pub fn read_launch_diagnostic(log_path: &Path, start_offset: u64) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(log_path).ok()?;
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

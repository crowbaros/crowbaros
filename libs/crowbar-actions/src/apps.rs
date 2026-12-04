// SPDX-License-Identifier: MIT
//! Application catalog and launching OS actions (`apps list`, `apps start`,
//! ADR 0049, ADR 0050).
//!
//! Reads startable `.desktop` entries from the person's own applications
//! directory (`$XDG_DATA_HOME/applications` or `~/.local/share/applications`)
//! and the system's (`$XDG_DATA_DIRS`, defaulting to
//! `/usr/local/share:/usr/share`) using the same XDG precedence, masking,
//! visibility, locale, and `TryExec` rules as the shell's launcher.
//!
//! `apps start` starts an application by its desktop entry ID through Base's
//! launcher service (`crowbar-launcher`), so the launched app runs as the
//! person's app in Base's desktop environment and outside any Lever thread's
//! control group.

use crate::error::ActionError;
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Environment variable overriding Base's launcher service socket path.
///
/// The shell sets this to `/run/crowbar-launch/socket`; tests use it to inject
/// a temporary socket. When unset, callers running as the person's account
/// connect to `$XDG_RUNTIME_DIR/crowbar-launcher/socket` (or
/// `/run/user/<euid>/crowbar-launcher/socket`).
pub const ENV_LAUNCH_SOCKET: &str = "CROWBAR_LAUNCH_SOCKET";

/// Maximum desktop entry file size read, matching the shell's catalog and
/// Base's launcher service.
pub const MAX_DESKTOP_ENTRY_BYTES: u64 = 65_536;

/// Maximum number of file or link arguments accepted by `apps start`.
pub const MAX_START_ARGS: usize = 64;

/// Maximum byte length of a single file path or link passed to `apps start`.
pub const MAX_START_ARG_BYTES: usize = 4096;

const DESKTOP_NAME: &str = "CrowbarOS";
const MAX_SCAN_DEPTH: usize = 8;
const MAX_SCAN_ENTRIES: usize = 10_000;
const MAX_LAUNCH_REPLY_BYTES: usize = 65_537;
/// Slightly below Lever's 10 s OS action timeout while above `crowbar-launcher`'s
/// 8 s `gio launch` timeout so launcher timeouts return a structured refusal.
const LAUNCH_READ_TIMEOUT: Duration = Duration::from_secs(9);
const LAUNCH_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Full parsed launcher entry shared between `crowbar-actions` and the shell's
/// launcher.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub wm_class: String,
    pub keywords: String,
    pub icon_name: String,
    pub mime_types: Vec<String>,
}

/// One of the person's launcher entries delivered over IPC (used by the shell
/// when merging person entries read by `crowbar-launcher` with system entries).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonDesktopEntry {
    pub id: String,
    #[serde(default)]
    pub path: PathBuf,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub hidden: bool,
}

/// Public summary of one startable application returned by `apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub mime_types: Vec<String>,
}

impl From<&DesktopEntry> for AppInfo {
    fn from(entry: &DesktopEntry) -> Self {
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            description: entry.description.clone(),
            mime_types: entry.mime_types.clone(),
        }
    }
}

/// Empty arguments object for `apps list` (rejects unknown fields).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsListArgs {}

/// Typed answer returned by `apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppList {
    pub apps: Vec<AppInfo>,
}

/// Typed arguments accepted by `apps start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppsStartArgs {
    pub id: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub link: Option<String>,
}

/// Typed answer returned by `apps start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStartResult {
    pub id: String,
    pub name: String,
    pub started: bool,
}

/// Resolves Base's launcher service socket path for the current process:
/// `$CROWBAR_LAUNCH_SOCKET` when set and non-empty, otherwise
/// `$XDG_RUNTIME_DIR/crowbar-launcher/socket`, otherwise
/// `/run/user/<euid>/crowbar-launcher/socket`.
pub fn default_launcher_socket_path() -> PathBuf {
    if let Some(explicit) = env::var_os(ENV_LAUNCH_SOCKET).filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    let runtime = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // SAFETY: `geteuid` has no preconditions and returns the effective UID.
            let uid = unsafe { libc::geteuid() };
            PathBuf::from(format!("/run/user/{uid}"))
        });
    runtime.join("crowbar-launcher/socket")
}

/// Returns the caller's message locale without encoding or modifier suffixes
/// (for example `"en_US"` or `"fr_CA"`).
pub fn current_locale() -> String {
    let raw = env::var("LC_MESSAGES")
        .or_else(|_| env::var("LANG"))
        .unwrap_or_default();
    raw.split(['.', '@']).next().unwrap_or("en_US").to_string()
}

/// System XDG `applications` directories (`$XDG_DATA_DIRS`, defaulting to
/// `/usr/local/share:/usr/share`).
pub fn system_application_dirs() -> Vec<PathBuf> {
    env::split_paths(&env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()))
        .filter(|p| p.is_absolute())
        .map(|p| p.join("applications"))
        .collect()
}

/// All XDG `applications` directories in precedence order: personal first
/// (`$XDG_DATA_HOME/applications` or `~/.local/share/applications`), then
/// system directories (`$XDG_DATA_DIRS`).
pub fn default_application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let personal_data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|home| home.join(".local/share"))
        });
    if let Some(data) = personal_data {
        dirs.push(data.join("applications"));
    }
    dirs.extend(system_application_dirs());
    dirs
}

fn unescape(s: &str) -> String {
    let mut chars = s.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') | Some('r') | Some('t') => out.push(' '),
            Some('\\') => out.push('\\'),
            Some(c) => {
                out.push('\\');
                out.push(c);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Whether `value` resolves to an executable regular file either by explicit
/// path or on `PATH`.
pub fn is_executable(value: &str) -> bool {
    let valid = |p: &Path| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if value.contains('/') {
        return valid(Path::new(value));
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|p| valid(&p.join(value)))
}

/// Parses a single `.desktop` entry using a caller-supplied `TryExec` check.
pub fn parse_desktop_entry_with(
    id: String,
    path: PathBuf,
    text: &str,
    locale: &str,
    runs_try_exec: impl Fn(&str) -> bool,
) -> Option<DesktopEntry> {
    let mut main = false;
    let mut fields = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        if main
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            fields.insert(key.trim(), value.trim());
        }
    }
    let get = |key: &str| fields.get(key).copied().unwrap_or("");
    if get("Type") != "Application" || get("Hidden") == "true" || get("NoDisplay") == "true" {
        return None;
    }
    if !get("OnlyShowIn").is_empty() && !get("OnlyShowIn").split(';').any(|x| x == DESKTOP_NAME) {
        return None;
    }
    if get("NotShowIn").split(';').any(|x| x == DESKTOP_NAME) {
        return None;
    }
    if !get("TryExec").is_empty() && !runs_try_exec(get("TryExec")) {
        return None;
    }
    if get("Exec").is_empty() && get("DBusActivatable") != "true" {
        return None;
    }
    let localized = |key: &str| {
        let lang = locale.split('_').next().unwrap_or(locale);
        [format!("{key}[{locale}]"), format!("{key}[{lang}]"), key.to_string()]
            .iter()
            .find_map(|k| fields.get(k.as_str()).map(|s| unescape(s)))
            .unwrap_or_default()
    };
    let name = localized("Name");
    if name.is_empty() {
        return None;
    }
    let mut seen_mimes = HashSet::new();
    let mime_types = get("MimeType")
        .split(';')
        .map(str::trim)
        .filter(|m| !m.is_empty() && seen_mimes.insert(*m))
        .map(str::to_string)
        .collect();
    Some(DesktopEntry {
        id,
        path,
        name,
        description: localized("Comment"),
        wm_class: unescape(get("StartupWMClass")),
        keywords: localized("Keywords"),
        icon_name: get("Icon").to_string(),
        mime_types,
    })
}

/// Parses a single `.desktop` entry using [`is_executable`] for `TryExec`.
pub fn parse_desktop_entry(id: String, path: PathBuf, text: &str, locale: &str) -> Option<DesktopEntry> {
    parse_desktop_entry_with(id, path, text, locale, is_executable)
}

fn collect_desktop_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > MAX_SCAN_DEPTH || out.len() > MAX_SCAN_ENTRIES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect_desktop_files(root, &p, depth + 1, out);
        } else if p.extension().is_some_and(|e| e == "desktop")
            && !p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
            && let Ok(rel) = p.strip_prefix(root)
        {
            out.push((rel.to_string_lossy().replace('/', "-"), p));
        }
    }
}

/// Discovers startable desktop entries across `app_dirs` in XDG precedence
/// order. Higher-precedence entries (including hidden or `NoDisplay` ones) mask
/// lower-precedence entries of the same ID.
pub fn discover_in(app_dirs: &[PathBuf], locale: &str, runs_try_exec: impl Fn(&str) -> bool) -> Vec<DesktopEntry> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for root in app_dirs {
        let mut entries = Vec::new();
        collect_desktop_files(root, root, 0, &mut entries);
        entries.sort();
        for (id, path) in entries {
            // A higher-precedence Hidden=true or NoDisplay=true entry masks any
            // lower-precedence entry with the same ID.
            if !seen.insert(id.clone()) {
                continue;
            }
            if !fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_DESKTOP_ENTRY_BYTES) {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path)
                && let Some(app) = parse_desktop_entry_with(id, path, &text, locale, &runs_try_exec)
            {
                apps.push(app);
            }
        }
    }
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    apps
}

/// Discovers startable desktop entries from the caller's XDG personal and
/// system directories.
pub fn discover() -> Vec<DesktopEntry> {
    discover_in(&default_application_dirs(), &current_locale(), is_executable)
}

/// Merges personal entries fetched from `crowbar-launcher` with system entries.
/// Any personal entry (including hidden ones) masks a system entry of the same
/// ID.
pub fn merge_entries(person: &[PersonDesktopEntry], system: Vec<DesktopEntry>, locale: &str) -> Vec<DesktopEntry> {
    let ids: HashSet<&str> = person.iter().map(|e| e.id.as_str()).collect();
    let mut apps: Vec<DesktopEntry> = person
        .iter()
        .filter(|e| !e.hidden)
        // `crowbar-launcher` already checked `TryExec` on the person's PATH.
        .filter_map(|e| parse_desktop_entry_with(e.id.clone(), e.path.clone(), &e.text, locale, |_| true))
        .chain(system.into_iter().filter(|a| !ids.contains(a.id.as_str())))
        .collect();
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    apps
}

/// Lists startable apps from the caller's personal and system launcher entries.
pub fn list() -> AppList {
    list_in(&default_application_dirs(), &current_locale())
}

/// Lists startable apps from explicit `applications` directories and locale.
pub fn list_in(app_dirs: &[PathBuf], locale: &str) -> AppList {
    let apps = discover_in(app_dirs, locale, is_executable)
        .iter()
        .map(AppInfo::from)
        .collect();
    AppList { apps }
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
    let request = if args.is_empty() {
        json!({ "op": "launch", "desktop": desktop_str })
    } else {
        json!({ "op": "launch", "desktop": desktop_str, "args": args })
    };
    let reply: Value = line_exchange_with_timeouts(
        socket,
        &request,
        MAX_LAUNCH_REPLY_BYTES,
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
    if message.contains("Only the person") || message.contains("Only the shell") {
        Err(ActionError::permission_denied(message))
    } else if message.contains("took longer than") {
        Err(ActionError::unavailable(message))
    } else {
        Err(ActionError::io(message))
    }
}

/// Starts an app by its desktop entry ID through Base's launcher service using
/// the caller's XDG directories, current working directory, and default
/// launcher socket.
pub fn start(args: &AppsStartArgs) -> Result<AppStartResult, ActionError> {
    let cwd = env::current_dir().map_err(|e| ActionError::io(format!("Could not read current directory: {e}")))?;
    start_with(
        args,
        &default_application_dirs(),
        &current_locale(),
        &cwd,
        &default_launcher_socket_path(),
    )
}

/// Starts an app by its desktop entry ID using explicit `applications`
/// directories, locale, working directory (for resolving relative file paths),
/// and launcher socket path.
pub fn start_with(
    args: &AppsStartArgs,
    app_dirs: &[PathBuf],
    locale: &str,
    cwd: &Path,
    socket: &Path,
) -> Result<AppStartResult, ActionError> {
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

    let entries = discover_in(app_dirs, locale, is_executable);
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

    launch_desktop_at(socket, &entry.path, &launch_args)?;
    Ok(AppStartResult {
        id: entry.id.clone(),
        name: entry.name.clone(),
        started: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = PathBuf::from("/tmp").join(format!("cb-apps-{}-{label}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn catalog_reads_system_and_personal_entries_respects_masking_locale_visibility_and_mimes() {
        let tmp = TempDir::new("catalog");
        let personal = tmp.0.join("personal/applications");
        let system = tmp.0.join("system/applications");
        fs::create_dir_all(&personal).unwrap();
        fs::create_dir_all(&system).unwrap();

        // System entries: Editor (with MimeType), Foot (will be overridden), HiddenByUser (will be masked),
        // NoDisplayApp (filtered), GnomeOnly (OnlyShowIn filtered), NotCrowbar (NotShowIn filtered),
        // MissingTryExec (TryExec filtered).
        fs::write(
            system.join("com.crowbaros.Editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Editor\nName[fr]=Éditeur\\sCrowbar\n\
             Comment=Edit files\nExec=crowbaros-editor %F\n\
             MimeType=text/plain; text/markdown;text/plain;;application/json;\n\
             [Desktop Action New]\nName=Wrong Name\nMimeType=ignored/type;\n",
        )
        .unwrap();
        fs::write(
            system.join("foot.desktop"),
            "[Desktop Entry]\nType=Application\nName=System Foot\nExec=foot\n",
        )
        .unwrap();
        fs::write(
            system.join("masked.desktop"),
            "[Desktop Entry]\nType=Application\nName=Masked App\nExec=masked\n",
        )
        .unwrap();
        fs::write(
            system.join("nodisplay.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden Helper\nExec=helper\nNoDisplay=true\n",
        )
        .unwrap();
        fs::write(
            system.join("gnome-only.desktop"),
            "[Desktop Entry]\nType=Application\nName=GNOME Tool\nExec=tool\nOnlyShowIn=GNOME;\n",
        )
        .unwrap();
        fs::write(
            system.join("not-crowbar.desktop"),
            "[Desktop Entry]\nType=Application\nName=Excluded\nExec=ex\nNotShowIn=CrowbarOS;\n",
        )
        .unwrap();
        fs::write(
            system.join("missing-try.desktop"),
            "[Desktop Entry]\nType=Application\nName=Missing Binary\nExec=foo\nTryExec=/no/such/crowbar-binary\n",
        )
        .unwrap();

        // Personal entries: override foot.desktop, mask masked.desktop, add personal web app.
        fs::write(
            personal.join("foot.desktop"),
            "[Desktop Entry]\nType=Application\nName=My Foot\nComment=Personal terminal\nExec=foot\nOnlyShowIn=CrowbarOS;\n",
        )
        .unwrap();
        fs::write(
            personal.join("masked.desktop"),
            "[Desktop Entry]\nType=Application\nName=Masked App\nExec=masked\nHidden=true\n",
        )
        .unwrap();
        fs::write(
            personal.join("browser.desktop"),
            "[Desktop Entry]\nType=Application\nName=My Browser\nExec=browser %U\n\
             MimeType=x-scheme-handler/http;x-scheme-handler/https;\n",
        )
        .unwrap();

        let dirs = vec![personal.clone(), system.clone()];
        let list = list_in(&dirs, "fr_CA");
        let ids: Vec<&str> = list.apps.iter().map(|a| a.id.as_str()).collect();
        // Sorted by lowercase name: "my browser", "my foot", "éditeur crowbar" (U+00E9 > ASCII).
        assert_eq!(ids, ["browser.desktop", "foot.desktop", "com.crowbaros.Editor.desktop"]);

        let browser = &list.apps[0];
        assert_eq!(browser.mime_types, ["x-scheme-handler/http", "x-scheme-handler/https"]);

        let foot = &list.apps[1];
        assert_eq!(foot.name, "My Foot");
        assert_eq!(foot.description, "Personal terminal");

        let editor = &list.apps[2];
        assert_eq!(editor.name, "Éditeur Crowbar");
        assert_eq!(editor.description, "Edit files");
        assert_eq!(editor.mime_types, ["text/plain", "text/markdown", "application/json"]);
    }

    #[test]
    fn start_resolves_relative_files_validates_links_and_handles_errors() {
        let tmp = TempDir::new("start");
        let apps_dir = tmp.0.join("applications");
        let work_dir = tmp.0.join("project");
        fs::create_dir_all(&apps_dir).unwrap();
        fs::create_dir_all(&work_dir).unwrap();
        let entry_path = apps_dir.join("com.crowbaros.Editor.desktop");
        fs::write(
            &entry_path,
            "[Desktop Entry]\nType=Application\nName=Editor\nExec=crowbaros-editor %F\n",
        )
        .unwrap();

        let sock = tmp.0.join("launcher.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in [
                json!({"ok": true}),
                json!({"ok": true}),
                json!({"ok": false, "error": "The application failed to launch"}),
            ] {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                requests.push(serde_json::from_str::<Value>(&line).unwrap());
                let mut raw = serde_json::to_vec(&reply).unwrap();
                raw.push(b'\n');
                (&stream).write_all(&raw).unwrap();
            }
            requests
        });

        // 1. Start with relative and absolute files.
        let started = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: vec!["notes.md".into(), "/etc/hosts".into()],
                link: None,
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap();
        assert_eq!(
            started,
            AppStartResult {
                id: "com.crowbaros.Editor.desktop".into(),
                name: "Editor".into(),
                started: true,
            }
        );

        // 2. Start with a link.
        let started_link = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: Some("https://example.org/docs".into()),
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap();
        assert!(started_link.started);

        // 3. Launcher refusal propagates the refusal reason.
        let refused = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: None,
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(refused.kind, ErrorKind::IoError);
        assert!(refused.message.contains("failed to launch"), "{}", refused.message);

        let requests = server.join().unwrap();
        assert_eq!(
            requests[0],
            json!({
                "op": "launch",
                "desktop": entry_path.to_str().unwrap(),
                "args": [work_dir.join("notes.md").to_str().unwrap(), "/etc/hosts"]
            })
        );
        assert_eq!(
            requests[1],
            json!({
                "op": "launch",
                "desktop": entry_path.to_str().unwrap(),
                "args": ["https://example.org/docs"]
            })
        );
        assert_eq!(
            requests[2],
            json!({
                "op": "launch",
                "desktop": entry_path.to_str().unwrap()
            })
        );

        // 4. Unknown ID (with helpful .desktop hint) -> InvalidInput.
        let unknown = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor".into(),
                files: Vec::new(),
                link: None,
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(unknown.kind, ErrorKind::InvalidInput);
        assert!(
            unknown.message.contains("com.crowbaros.Editor.desktop"),
            "{}",
            unknown.message
        );

        // 5. Bad link and mixing files + link -> InvalidInput.
        let bad_link = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: Some("not-a-uri".into()),
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(bad_link.kind, ErrorKind::InvalidInput);

        let both = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: vec!["notes.md".into()],
                link: Some("https://example.org".into()),
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(both.kind, ErrorKind::InvalidInput);

        // 6. Missing launcher socket -> Unavailable.
        let missing = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: None,
            },
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &tmp.0.join("missing.sock"),
        )
        .unwrap_err();
        assert_eq!(missing.kind, ErrorKind::Unavailable);
        assert!(missing.message.contains("launcher service"), "{}", missing.message);
    }

    #[test]
    fn cli_link_detection_distinguishes_uris_from_local_paths() {
        assert!(looks_like_cli_link("https://example.org"));
        assert!(looks_like_cli_link("http://example.org/a?b=1"));
        assert!(looks_like_cli_link("file:///tmp/a.txt"));
        assert!(looks_like_cli_link("mailto:person@example.org"));
        assert!(!looks_like_cli_link("/home/person/file.txt"));
        assert!(!looks_like_cli_link("./notes.md"));
        assert!(!looks_like_cli_link("../notes.md"));
        assert!(!looks_like_cli_link("~/notes.md"));
        assert!(!looks_like_cli_link("notes.md"));
        assert!(!looks_like_cli_link("foo:bar.txt"));
    }
}

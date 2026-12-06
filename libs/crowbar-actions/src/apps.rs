// SPDX-License-Identifier: MIT
//! Application catalog and launching OS actions (`apps list`, `apps start`,
//! ADR 0049, ADR 0050).
//!
//! Reads startable `.desktop` entries from the person's own applications
//! directory (`~/.local/share/applications`, where Base's launcher service
//! reads them for the shell) and the system's (`$XDG_DATA_DIRS`, defaulting to
//! `/usr/local/share:/usr/share`) using the same XDG precedence, masking,
//! visibility, locale, and `TryExec` rules as the shell's launcher.
//!
//! `apps start` starts an application by its desktop entry ID (#612):
//!
//! - **Called by a thread**, it starts the app as the thread's own: `gio
//!   launch` on the thread's Wayland socket, in the thread's control group,
//!   so its windows open in the thread's Agent's workspace and never take the
//!   person's keyboard (ADR 0053).
//! - **Called by a thread with `for: "person"`**, or **called by the person**,
//!   it starts the person's app through Base's launcher service
//!   (`crowbar-launcher`), on the person's workspace and outside any thread's
//!   control group.
//!
//! Before a thread starts any app, it tells Fulcrum on its own socket
//! (`starting_app`), so that a window of the person's apps that opens while
//! the person types never takes their keyboard (ADR 0057). That covers a
//! person's app the thread started for them, and an app that hands a
//! thread's start to a copy of it the person already runs.

use crate::error::ActionError;
use crate::windows::{self, Door, WindowOp, WindowsPort};
pub use crowbar_ipc::line::MAX_LAUNCH_REQUEST_BYTES;
use crowbar_ipc::line::{LineError, line_exchange_with_timeouts};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::env;
use std::ffi::{CString, OsStr};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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
const MAX_PERSONAL_SCANNED: usize = 65_536;
const MAX_PERSONAL_LISTED: usize = 4096;
const MAX_LAUNCH_REPLY_BYTES: usize = 65_537;
/// Where an app's output goes, as Base's launcher service sends the person's
/// apps' output. The person owns it on Base.
pub const APPS_LOG: &str = "/var/log/crowbar-apps.log";
/// How long `gio launch` may take to start a thread's app, as Base's launcher
/// service allows for the person's.
const THREAD_LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);
/// Most bytes of the apps' log read back for `gio`'s reason a launch failed.
const MAX_DIAGNOSTIC_SCAN_BYTES: u64 = 4096;
/// Longest reason a failed launch reports.
const MAX_DIAGNOSTIC_BYTES: usize = 256;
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

/// Whose app `apps start` starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartFor {
    /// The calling thread's own app, in its Agent's workspace. A thread's
    /// start is this unless it says otherwise.
    Agent,
    /// The person's app, on the person's workspace, through Base's launcher
    /// service. The person's own start is always this.
    Person,
}

impl StartFor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Person => "person",
        }
    }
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
    /// Whose app to start. Absent, a thread starts its own and the person
    /// theirs.
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub start_for: Option<StartFor>,
}

/// Typed answer returned by `apps start`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppStartResult {
    pub id: String,
    pub name: String,
    pub started: bool,
    /// Whose app it started.
    #[serde(rename = "for")]
    pub started_for: StartFor,
}

/// Who calls `apps start`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// The person, at a terminal, a console, or over SSH.
    Person,
    /// A thread, by its ID, with its own Wayland socket.
    Thread { id: String, socket: PathBuf },
}

impl Caller {
    /// The caller, from the environment read through `var`: a thread when
    /// `CROWBAR_THREAD_ID` is non-empty, with the socket in `WAYLAND_DISPLAY`
    /// ([`windows::resolve_door`]). A thread with no socket of its own is an
    /// error, never the person.
    pub fn from_env(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<Self, ActionError> {
        let thread = var(crate::root_helper::ENV_THREAD_ID)
            .filter(|id| !id.is_empty())
            .map(|id| id.to_string_lossy().into_owned());
        let Some(id) = thread else {
            return Ok(Self::Person);
        };
        match windows::resolve_door(var)? {
            Door::Thread(socket) => Ok(Self::Thread { id, socket }),
            Door::Person(_) => Err(ActionError::internal("A thread's call resolved to the person's door.")),
        }
    }
}

/// What `apps start` reaches: Base's launcher service for the person's apps,
/// Fulcrum's `crowbar_windows_v1` on the thread's socket, the `gio` that
/// starts a thread's app, and the log its output goes to.
pub struct Launch<'a> {
    pub launcher_socket: &'a Path,
    pub windows: &'a dyn WindowsPort,
    pub gio: &'a Path,
    pub apps_log: &'a Path,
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

/// The person's `applications` directory, `~/.local/share/applications`, if
/// `HOME` is an absolute path. `XDG_DATA_HOME` is not read: Base's launcher
/// service reads the person's entries for the shell from this folder alone.
pub fn personal_application_dir() -> Option<PathBuf> {
    personal_home_dir().map(|home| home.join(".local/share/applications"))
}

/// System XDG `applications` directories (`$XDG_DATA_DIRS`, defaulting to
/// `/usr/local/share:/usr/share`).
pub fn system_application_dirs() -> Vec<PathBuf> {
    env::split_paths(&env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()))
        .filter(|p| p.is_absolute())
        .map(|p| p.join("applications"))
        .collect()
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

fn personal_home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

fn current_euid() -> u32 {
    // SAFETY: `geteuid` has no preconditions and returns the effective UID.
    unsafe { libc::geteuid() }
}

/// Whether a path ends in `/` or `/.`, which only a folder answers to.
fn names_a_folder(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    bytes.ends_with(b"/") || bytes.ends_with(b"/.") || bytes == b"."
}

/// Resolves a symlink's relative target from `folder` (every part of which was
/// already verified not to be a symlink), allowing leading `..` components only.
fn beside(folder: &Path, target: &Path) -> Option<PathBuf> {
    let mut path = folder.to_path_buf();
    let mut named = false;
    for part in target.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if !named => {
                if !path.pop() {
                    return None;
                }
            }
            Component::Normal(name) => {
                named = true;
                path.push(name);
            }
            _ => return None,
        }
    }
    Some(path)
}

#[derive(Debug, PartialEq, Eq)]
enum TryExecFound {
    Runs,
    Missing,
    NotKnown,
}

fn quick_to_look_at(program: &Path, home: Option<&Path>) -> bool {
    let plain = program.is_absolute()
        && program
            .components()
            .skip(1)
            .all(|part| matches!(part, Component::Normal(_)));
    plain
        && (home.is_some_and(|h| program.starts_with(h))
            || ["/usr", "/bin", "/sbin"]
                .iter()
                .any(|folder| program.starts_with(folder)))
}

fn look_for_executable(
    program: &Path,
    home: Option<&Path>,
    lstat: fn(&Path) -> io::Result<fs::Metadata>,
    links_left: u8,
) -> TryExecFound {
    if names_a_folder(program) {
        return TryExecFound::Missing;
    }
    if !quick_to_look_at(program, home) {
        return TryExecFound::NotKnown;
    }
    let parts: Vec<_> = program.components().skip(1).collect();
    let mut prefix = PathBuf::from("/");
    for (index, part) in parts.iter().enumerate() {
        prefix.push(part);
        let info = match lstat(&prefix) {
            Ok(info) => info,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                return TryExecFound::Missing;
            }
            Err(_) => return TryExecFound::NotKnown,
        };
        let last = index + 1 == parts.len();
        if info.file_type().is_symlink() {
            if !last || links_left == 0 {
                return TryExecFound::NotKnown;
            }
            let Ok(target) = fs::read_link(&prefix) else {
                return TryExecFound::NotKnown;
            };
            if names_a_folder(&target) {
                return TryExecFound::Missing;
            }
            let target = match prefix.parent() {
                Some(folder) if target.is_relative() => match beside(folder, &target) {
                    Some(target) => target,
                    None => return TryExecFound::NotKnown,
                },
                _ => target,
            };
            return look_for_executable(&target, home, lstat, links_left - 1);
        }
        if last {
            return if info.is_file() && info.permissions().mode() & 0o111 != 0 {
                TryExecFound::Runs
            } else {
                TryExecFound::Missing
            };
        }
    }
    TryExecFound::Missing
}

/// Shared `TryExec` evaluation rule used by `crowbar-actions`, the shell's
/// catalog, and `crowbar-launcher`'s personal-entry reader.
///
/// Only plain paths beneath `home`, `/usr`, `/bin`, and `/sbin` are probed
/// (following at most one symlink at the leaf) so hanging mounts outside those
/// trees never stall discovery. An absolute path outside those trees is
/// treated as present; a relative path containing `/` never matches; a bare
/// command name must resolve to an executable file on `path`.
pub fn try_exec_runs_with_lstat(
    program: &str,
    path: &OsStr,
    home: Option<&Path>,
    lstat: fn(&Path) -> io::Result<fs::Metadata>,
) -> bool {
    if program.contains('/') {
        let program = Path::new(program);
        return program.is_absolute() && look_for_executable(program, home, lstat, 1) != TryExecFound::Missing;
    }
    env::split_paths(path).any(|dir| look_for_executable(&dir.join(program), home, lstat, 1) == TryExecFound::Runs)
}

/// Evaluates `TryExec` using `fs::symlink_metadata`, `path`, and `home`.
pub fn try_exec_runs(program: &str, path: &OsStr, home: Option<&Path>) -> bool {
    try_exec_runs_with_lstat(program, path, home, |p| fs::symlink_metadata(p))
}

/// Whether `value` satisfies the shared `TryExec` rule against the caller's
/// `PATH` and `HOME`.
pub fn is_executable(value: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    try_exec_runs(value, &path, personal_home_dir().as_deref())
}

/// Whether a `.desktop` file's `[Desktop Entry]` group takes links: its
/// `Exec=` has a `%u` or `%U` field code, or it is `DBusActivatable=true`.
fn accepts_links(text: &str) -> bool {
    let mut main = false;
    let mut exec = "";
    let mut dbus_activatable = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        if main
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            match key.trim() {
                "Exec" => exec = value.trim(),
                "DBusActivatable" => dbus_activatable = value.trim() == "true",
                _ => {}
            }
        }
    }
    if dbus_activatable {
        return true;
    }
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '%' && matches!(chars.next(), Some('u' | 'U')) {
            return true;
        }
    }
    false
}

fn is_file_uri(value: &str) -> bool {
    value
        .split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("file"))
}

/// Refuses a link that `gio launch` would silently discard: one that is not a
/// `file:` URI, for a `desktop` entry that takes no links. Local files always
/// pass, since `gio launch` hands them to an `Exec=` with no field code as `%f`.
pub fn validate_args_for_desktop_file(desktop: &Path, args: &[String]) -> Result<(), String> {
    if !args.iter().any(|arg| is_valid_uri(arg) && !is_file_uri(arg)) {
        return Ok(());
    }
    let file = File::open(desktop).map_err(|e| format!("Could not read desktop entry: {e}"))?;
    let mut data = Vec::new();
    file.take(MAX_DESKTOP_ENTRY_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("Could not read desktop entry: {e}"))?;
    if data.len() as u64 > MAX_DESKTOP_ENTRY_BYTES {
        return Err("Desktop entry exceeds the 64 KiB limit".into());
    }
    let text = String::from_utf8(data).map_err(|_| "Desktop entry is not valid UTF-8".to_string())?;
    if accepts_links(&text) {
        Ok(())
    } else {
        Err("The application does not accept links (its Exec command has no %u or %U field code)".into())
    }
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
    let dbus_activatable = get("DBusActivatable") == "true";
    if get("Exec").is_empty() && !dbus_activatable {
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

fn open_at_no_follow(dir_fd: libc::c_int, path: &str, flags: libc::c_int) -> io::Result<OwnedFd> {
    let c_path = CString::new(path).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    // SAFETY: `c_path` is a valid NUL-terminated string; `openat` returns a new fd or -1.
    let fd = unsafe { libc::openat(dir_fd, c_path.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is an open, owned file descriptor returned by `openat`.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Opens `relative` beneath `root`, refusing symbolic links at every step and
/// opening the leaf with `O_NONBLOCK` so a FIFO never blocks.
fn open_no_follow_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    let root = root
        .to_str()
        .ok_or_else(|| io::Error::other("The folder is not UTF-8"))?;
    let mut directory = open_at_no_follow(libc::AT_FDCWD, root, libc::O_RDONLY | libc::O_DIRECTORY)?;
    let parts: Vec<&str> = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str().ok_or_else(|| io::Error::other("A name is not UTF-8")),
            _ => Err(io::Error::other("Only plain names are opened")),
        })
        .collect::<io::Result<_>>()?;
    let Some((leaf, folders)) = parts.split_last() else {
        return Err(io::Error::other("No path to open"));
    };
    for name in folders {
        directory = open_at_no_follow(directory.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    Ok(File::from(open_at_no_follow(
        directory.as_raw_fd(),
        leaf,
        libc::O_RDONLY | libc::O_NONBLOCK,
    )?))
}

/// Reads the sorted top-level `.desktop` filenames from `relative_dir` beneath
/// `root` using `crowbar-launcher`'s personal-directory rules: no symbolic
/// links along `relative_dir`, directory owned by `owner_uid`, ignoring hidden
/// dotfiles, bounded by `MAX_PERSONAL_SCANNED` / `MAX_PERSONAL_LISTED`.
pub fn read_personal_entry_names(root: &Path, relative_dir: &Path, owner_uid: u32) -> io::Result<Vec<String>> {
    let folder = match open_no_follow_beneath(root, relative_dir) {
        Ok(folder) => folder,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let info = folder.metadata()?;
    if !info.is_dir() || info.uid() != owner_uid {
        return Err(io::Error::other("not a folder of the person's own"));
    }
    let listing = fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd()))?;
    let mut names: Vec<String> = listing
        .take(MAX_PERSONAL_SCANNED)
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".desktop") && !name.starts_with('.'))
        .take(MAX_PERSONAL_LISTED)
        .collect();
    names.sort();
    Ok(names)
}

/// Reads one personal `.desktop` entry at `relative_path` beneath `root` if
/// and only if it is a regular file owned by `owner_uid` with one hard link,
/// no symbolic links along `relative_path`, at most 64 KiB, and valid UTF-8.
pub fn read_personal_entry_text(root: &Path, relative_path: &Path, owner_uid: u32) -> Option<String> {
    let mut file = open_no_follow_beneath(root, relative_path).ok()?;
    let info = file.metadata().ok()?;
    if !info.file_type().is_file()
        || info.uid() != owner_uid
        || info.nlink() != 1
        || info.len() > MAX_DESKTOP_ENTRY_BYTES
    {
        return None;
    }
    let mut data = Vec::new();
    (&mut file)
        .take(MAX_DESKTOP_ENTRY_BYTES + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() as u64 > MAX_DESKTOP_ENTRY_BYTES {
        return None;
    }
    String::from_utf8(data).ok()
}

fn split_personal_dir(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    // When `dir` is `<home>/.local/share/applications`, peel all three trailing
    // segments so symlinks on `.local`, `share`, or `applications` are refused,
    // matching `crowbar-launcher`'s `open_beneath(&home, ".local/share/applications")`.
    let rel_std = Path::new(".local/share/applications");
    if dir.ends_with(rel_std)
        && let Some(home) = dir.parent().and_then(Path::parent).and_then(Path::parent)
        && !home.as_os_str().is_empty()
    {
        return Some((home.to_path_buf(), rel_std.to_path_buf()));
    }
    let parent = dir.parent()?;
    let leaf = dir.file_name()?;
    Some((parent.to_path_buf(), PathBuf::from(leaf)))
}

/// Reads the person's desktop entries from `relative_dir` beneath `root` using
/// the shared personal-entry selection and `TryExec` rules.
///
/// Entries that cannot be read as regular personal files (symlinks, hard
/// links, other owners, FIFOs, oversized, non-UTF-8) are skipped without
/// masking system entries. Valid personal files that are hidden, `NoDisplay`,
/// invalid, or fail `TryExec` are returned with `hidden: true` so they mask
/// any system entry of the same ID.
pub fn read_personal_entries_in(
    root: &Path,
    relative_dir: &Path,
    owner_uid: u32,
    locale: &str,
    runs_try_exec: impl Fn(&str) -> bool,
) -> Vec<PersonDesktopEntry> {
    let Ok(names) = read_personal_entry_names(root, relative_dir, owner_uid) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for id in names {
        let rel = relative_dir.join(&id);
        let Some(text) = read_personal_entry_text(root, &rel, owner_uid) else {
            continue;
        };
        let full_path = root.join(&rel);
        if parse_desktop_entry_with(id.clone(), full_path.clone(), &text, locale, &runs_try_exec).is_some() {
            entries.push(PersonDesktopEntry {
                id,
                path: full_path,
                text,
                hidden: false,
            });
        } else {
            entries.push(PersonDesktopEntry {
                id,
                path: PathBuf::new(),
                text: String::new(),
                hidden: true,
            });
        }
    }
    entries
}

/// Discovers startable desktop entries from explicit system `applications`
/// directories only.
pub fn discover_system_in(
    system_dirs: &[PathBuf],
    locale: &str,
    runs_try_exec: impl Fn(&str) -> bool,
) -> Vec<DesktopEntry> {
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for root in system_dirs {
        let mut entries = Vec::new();
        collect_desktop_files(root, root, 0, &mut entries);
        entries.sort();
        for (id, path) in entries {
            if seen.contains(&id) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_DESKTOP_ENTRY_BYTES {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            seen.insert(id.clone());
            if let Some(app) = parse_desktop_entry_with(id, path, &text, locale, &runs_try_exec) {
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

/// Discovers startable desktop entries across the person's applications
/// directory (if any) and system `applications` directories in XDG precedence
/// order, sharing the same personal-entry selection, `TryExec`, and merge
/// rules as Base's launcher service and the shell's launcher.
pub fn discover_personal_and_system(
    personal_dir: Option<&Path>,
    system_dirs: &[PathBuf],
    locale: &str,
    runs_try_exec: impl Fn(&str) -> bool,
) -> Vec<DesktopEntry> {
    let person_entries = personal_dir
        .and_then(split_personal_dir)
        .map(|(root, rel)| read_personal_entries_in(&root, &rel, current_euid(), locale, &runs_try_exec))
        .unwrap_or_default();
    let system_entries = discover_system_in(system_dirs, locale, &runs_try_exec);
    merge_entries(&person_entries, system_entries, locale)
}

/// Merges personal entries fetched from `crowbar-launcher` with system entries.
/// Any personal entry (including hidden ones) masks a system entry of the same
/// ID.
pub fn merge_entries(person: &[PersonDesktopEntry], system: Vec<DesktopEntry>, locale: &str) -> Vec<DesktopEntry> {
    let ids: HashSet<&str> = person.iter().map(|e| e.id.as_str()).collect();
    let mut apps: Vec<DesktopEntry> = person
        .iter()
        .filter(|e| !e.hidden)
        // `crowbar-launcher` (or `read_personal_entries_in`) already checked
        // `TryExec` on the person's PATH.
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
    list_in(
        personal_application_dir().as_deref(),
        &system_application_dirs(),
        &current_locale(),
    )
}

/// Lists startable apps from explicit personal and system `applications`
/// directories and locale.
pub fn list_in(personal_dir: Option<&Path>, system_dirs: &[PathBuf], locale: &str) -> AppList {
    let apps = discover_personal_and_system(personal_dir, system_dirs, locale, is_executable)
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

/// Starts the person's app by its desktop entry ID through Base's launcher
/// service at `socket`, using explicit personal and system `applications`
/// directories, locale, and working directory (for resolving relative file
/// paths).
pub fn start_with(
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
            launch_for_thread(launch.gio, &entry.path, &launch_args, id, socket, launch.apps_log)?;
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
    gio: &Path,
    desktop: &Path,
    args: &[String],
    thread: &str,
    socket: &Path,
    apps_log: &Path,
) -> Result<(), ActionError> {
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
    match log.as_ref().map(File::try_clone) {
        Some(Ok(out)) => {
            command.stdout(out).stderr(log.expect("opened above"));
        }
        _ => {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    let mut child = command
        .spawn()
        .map_err(|e| ActionError::unavailable(format!("Could not run {} to start the app: {e}", gio.display())))?;
    let deadline = Instant::now() + THREAD_LAUNCH_TIMEOUT;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| ActionError::io(format!("Failed waiting for {}: {e}", gio.display())))?
        {
            if status.success() {
                return Ok(());
            }
            return Err(ActionError::io(match read_launch_diagnostic(apps_log, start_offset) {
                Some(detail) => format!("The application failed to launch: {detail}"),
                None => "The application failed to launch.".to_string(),
            }));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ActionError::unavailable(format!(
                "The launch took longer than {} seconds.",
                THREAD_LAUNCH_TIMEOUT.as_secs()
            )));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The bounded line `gio` itself wrote to the apps' log at or after
/// `start_offset`. Running apps write to the same log, so no other line
/// counts.
fn read_launch_diagnostic(log_path: &Path, start_offset: u64) -> Option<String> {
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
        let personal = tmp.0.join("personal/.local/share/applications");
        let system = tmp.0.join("system/applications");
        fs::create_dir_all(&personal).unwrap();
        fs::create_dir_all(&system).unwrap();

        // System entries: Editor (with MimeType), Foot (will be overridden), Masked (will be masked),
        // NoDisplayApp (filtered), GnomeOnly (OnlyShowIn filtered), NotCrowbar (NotShowIn filtered),
        // MissingTryExec (TryExec filtered), RelativeTryExec (relative TryExec with slash filtered).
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
            "[Desktop Entry]\nType=Application\nName=Missing Binary\nExec=foo\nTryExec=/usr/bin/no-such-crowbar-binary\n",
        )
        .unwrap();
        fs::write(
            system.join("relative-try.desktop"),
            "[Desktop Entry]\nType=Application\nName=Relative Try\nExec=foo\nTryExec=bin/tool\n",
        )
        .unwrap();

        // Personal entries: override foot.desktop, mask masked.desktop, add personal browser.
        // Also add a personal symlink for com.crowbaros.Editor.desktop and a hard-linked entry:
        // matching `crowbar-launcher`, both are skipped and never mask system entries.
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
        let outside = tmp.0.join("outside.desktop");
        fs::write(
            &outside,
            "[Desktop Entry]\nType=Application\nName=Symlinked Editor\nExec=fake\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, personal.join("com.crowbaros.Editor.desktop")).unwrap();
        let linked = personal.join("hardlinked.desktop");
        fs::write(
            &linked,
            "[Desktop Entry]\nType=Application\nName=Hardlinked\nExec=fake\n",
        )
        .unwrap();
        fs::hard_link(&linked, tmp.0.join("hardlinked-second")).unwrap();

        let list = list_in(Some(&personal), std::slice::from_ref(&system), "fr_CA");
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
        let editor_path = apps_dir.join("com.crowbaros.Editor.desktop");
        fs::write(
            &editor_path,
            "[Desktop Entry]\nType=Application\nName=Editor\nExec=crowbaros-editor %F\n",
        )
        .unwrap();
        let browser_path = apps_dir.join("browser.desktop");
        fs::write(
            &browser_path,
            "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser %U\n",
        )
        .unwrap();
        let foot_path = apps_dir.join("foot.desktop");
        fs::write(&foot_path, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\n").unwrap();
        let escaped_path = apps_dir.join("escaped.desktop");
        fs::write(
            &escaped_path,
            "[Desktop Entry]\nType=Application\nName=Escaped\nExec=app %%u\n",
        )
        .unwrap();
        let dbus_path = apps_dir.join("dbus.desktop");
        fs::write(
            &dbus_path,
            "[Desktop Entry]\nType=Application\nName=DBus App\nDBusActivatable=true\n",
        )
        .unwrap();

        let sock = tmp.0.join("launcher.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for reply in [
                json!({"ok": true}),
                json!({"ok": true}),
                json!({"ok": true}),
                json!({"ok": true}),
                json!({"ok": false, "error": "The application failed to launch: gio: Only the person took longer than"}),
                json!({"ok": true}),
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

        // 1. Start with relative and absolute files on a %F entry.
        let started = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: vec!["notes.md".into(), "/etc/hosts".into()],
                link: None,
                start_for: None,
            },
            None,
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
                started_for: StartFor::Person,
            }
        );

        // 2. Start with an HTTPS link on a %U entry; URI reaches launcher unchanged.
        let started_link = start_with(
            &AppsStartArgs {
                id: "browser.desktop".into(),
                files: Vec::new(),
                link: Some("https://example.org/docs".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap();
        assert!(started_link.started);

        // 3. file:// URI is allowed on a %F entry, and DBusActivatable accepts links.
        assert!(
            start_with(
                &AppsStartArgs {
                    id: "com.crowbaros.Editor.desktop".into(),
                    files: Vec::new(),
                    link: Some("file:///tmp/notes.md".into()),
                    start_for: None,
                },
                None,
                std::slice::from_ref(&apps_dir),
                "en_US",
                &work_dir,
                &sock,
            )
            .unwrap()
            .started
        );
        assert!(
            start_with(
                &AppsStartArgs {
                    id: "dbus.desktop".into(),
                    files: Vec::new(),
                    link: Some("https://example.org/dbus".into()),
                    start_for: None,
                },
                None,
                std::slice::from_ref(&apps_dir),
                "en_US",
                &work_dir,
                &sock,
            )
            .unwrap()
            .started
        );

        // 4. Launcher refusal propagates the bounded launch diagnostic.
        let refused = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: None,
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(refused.kind, ErrorKind::IoError);
        assert!(
            refused.message.contains("gio: Only the person took longer than"),
            "{}",
            refused.message
        );

        // 5. A file reaches an entry whose Exec= has no field code, as `gio launch` passes it.
        start_with(
            &AppsStartArgs {
                id: "foot.desktop".into(),
                files: vec!["notes.md".into()],
                link: None,
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap();

        let requests = server.join().unwrap();
        assert_eq!(
            requests[0],
            json!({
                "op": "launch",
                "desktop": editor_path.to_str().unwrap(),
                "args": [work_dir.join("notes.md").to_str().unwrap(), "/etc/hosts"]
            })
        );
        assert_eq!(
            requests[1],
            json!({
                "op": "launch",
                "desktop": browser_path.to_str().unwrap(),
                "args": ["https://example.org/docs"]
            })
        );
        assert_eq!(
            requests[2],
            json!({
                "op": "launch",
                "desktop": editor_path.to_str().unwrap(),
                "args": ["file:///tmp/notes.md"]
            })
        );
        assert_eq!(
            requests[3],
            json!({
                "op": "launch",
                "desktop": dbus_path.to_str().unwrap(),
                "args": ["https://example.org/dbus"]
            })
        );
        assert_eq!(
            requests[4],
            json!({
                "op": "launch",
                "desktop": editor_path.to_str().unwrap()
            })
        );
        assert_eq!(
            requests[5],
            json!({
                "op": "launch",
                "desktop": foot_path.to_str().unwrap(),
                "args": [work_dir.join("notes.md").to_str().unwrap()]
            })
        );

        // 6. Links an entry's Exec= field codes would drop are refused.
        let link_on_file_only = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: Some("https://example.org/docs".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(link_on_file_only.kind, ErrorKind::InvalidInput);
        assert!(
            link_on_file_only.message.contains("does not accept links"),
            "{}",
            link_on_file_only.message
        );

        for id in ["foot.desktop", "escaped.desktop"] {
            let err = start_with(
                &AppsStartArgs {
                    id: id.into(),
                    files: Vec::new(),
                    link: Some("https://example.org".into()),
                    start_for: None,
                },
                None,
                std::slice::from_ref(&apps_dir),
                "en_US",
                &work_dir,
                &sock,
            )
            .unwrap_err();
            assert_eq!(err.kind, ErrorKind::InvalidInput, "{id}");
        }

        // 7. Encoded request exceeding MAX_LAUNCH_REQUEST_BYTES is refused as InvalidInput
        // before touching the socket, even when count and per-arg bounds pass.
        let big_files: Vec<String> = (0..24).map(|i| format!("/tmp/{i:02}-{}", "a".repeat(3000))).collect();
        let oversized_req = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: big_files,
                link: None,
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &tmp.0.join("never-contacted.sock"),
        )
        .unwrap_err();
        assert_eq!(oversized_req.kind, ErrorKind::InvalidInput);
        assert!(
            oversized_req.message.contains("launcher limit"),
            "{}",
            oversized_req.message
        );

        // 8. Unknown ID (with helpful .desktop hint) -> InvalidInput.
        let unknown = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor".into(),
                files: Vec::new(),
                link: None,
                start_for: None,
            },
            None,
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

        // 9. Bad link and mixing files + link -> InvalidInput.
        let bad_link = start_with(
            &AppsStartArgs {
                id: "browser.desktop".into(),
                files: Vec::new(),
                link: Some("not-a-uri".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(bad_link.kind, ErrorKind::InvalidInput);

        let both = start_with(
            &AppsStartArgs {
                id: "browser.desktop".into(),
                files: vec!["notes.md".into()],
                link: Some("https://example.org".into()),
                start_for: None,
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &work_dir,
            &sock,
        )
        .unwrap_err();
        assert_eq!(both.kind, ErrorKind::InvalidInput);

        // 10. Missing launcher socket -> Unavailable.
        let missing = start_with(
            &AppsStartArgs {
                id: "com.crowbaros.Editor.desktop".into(),
                files: Vec::new(),
                link: None,
                start_for: None,
            },
            None,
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

    #[test]
    fn try_exec_path_helpers_enforce_folder_and_relative_target_rules() {
        assert_eq!(
            beside(Path::new("/usr/bin"), Path::new("../lib/foo/foo")),
            Some("/usr/lib/foo/foo".into())
        );
        assert_eq!(beside(Path::new("/usr/bin"), Path::new("../../../etc")), None);
        assert_eq!(beside(Path::new("/usr/bin"), Path::new("x/../y")), None);
        assert!(names_a_folder(Path::new("../lib/app/")));
        assert!(names_a_folder(Path::new("/usr/lib/app/.")));
        assert!(!names_a_folder(Path::new("../lib/app/app")));
    }

    struct Answering;

    impl crate::windows::WindowsPort for Answering {
        fn list(&self) -> Result<crate::windows::Answer<crate::windows::WindowList>, ActionError> {
            Err(ActionError::internal("not listed here"))
        }

        fn perform(&self, op: &WindowOp) -> Result<crate::windows::Answer<()>, ActionError> {
            assert_eq!(*op, WindowOp::StartingApp);
            Ok(crate::windows::Answer::Done(()))
        }
    }

    #[test]
    fn a_threads_failed_launch_says_what_gio_said_in_the_apps_log() {
        let tmp = TempDir::new("thread-gio-fails");
        let apps_dir = tmp.0.join("applications");
        fs::create_dir_all(&apps_dir).unwrap();
        fs::write(
            apps_dir.join("gone.desktop"),
            "[Desktop Entry]\nType=Application\nName=Gone\nExec=gone\n",
        )
        .unwrap();
        let gio = tmp.0.join("gio");
        fs::write(
            &gio,
            "#!/bin/sh\necho 'an app writing as it runs'\necho 'gio: Failed to execute child process \u{201c}gone\u{201d}' >&2\nexit 2\n",
        )
        .unwrap();
        fs::set_permissions(&gio, fs::Permissions::from_mode(0o755)).unwrap();
        let log = tmp.0.join("apps.log");
        fs::write(&log, "gio: an earlier failure that is not this one\n").unwrap();

        let err = start_as(
            &AppsStartArgs {
                id: "gone.desktop".into(),
                files: Vec::new(),
                link: None,
                start_for: None,
            },
            &Caller::Thread {
                id: "t-1".into(),
                socket: tmp.0.join("thread"),
            },
            None,
            std::slice::from_ref(&apps_dir),
            "en_US",
            &tmp.0,
            &Launch {
                launcher_socket: &tmp.0.join("no-launcher"),
                windows: &Answering,
                gio: &gio,
                apps_log: &log,
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::IoError);
        assert_eq!(
            err.message,
            "The application failed to launch: gio: Failed to execute child process \u{201c}gone\u{201d}"
        );
    }
}

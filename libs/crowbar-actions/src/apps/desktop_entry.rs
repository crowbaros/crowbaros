use std::collections::{BTreeMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use super::types::{DesktopEntry, personal_home_dir};
use super::uri::is_valid_uri;

/// The largest launcher entry read, in bytes: 64 KiB. The catalog here,
/// Base's launcher service, and the installer of vendor apps all hold an
/// entry to it.
pub const MAX_DESKTOP_ENTRY_BYTES: u64 = 65_536;

const DESKTOP_NAME: &str = "CrowbarOS";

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
            Some('n' | 'r' | 't') => out.push(' '),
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

/// Whether a path ends in `/` or `/.`, which only a folder answers to.
pub(super) fn names_a_folder(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    bytes.ends_with(b"/") || bytes.ends_with(b"/.") || bytes == b"."
}

/// Resolves a symlink's relative target from `folder` (every part of which was
/// already verified not to be a symlink), allowing leading `..` components only.
pub(super) fn beside(folder: &Path, target: &Path) -> Option<PathBuf> {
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

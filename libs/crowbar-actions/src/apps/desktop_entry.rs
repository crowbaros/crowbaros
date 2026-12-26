use std::collections::{BTreeMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use super::types::{DesktopAction, DesktopEntry, personal_home_dir};
use super::uri::is_valid_uri;

/// The largest launcher entry read, in bytes: 64 KiB. The catalog here,
/// Base's launcher service, and the installer of vendor apps all hold an
/// entry to it.
pub const MAX_DESKTOP_ENTRY_BYTES: u64 = 65_536;

/// The edges, in pixels and smallest first, of the PNG sizes the hicolor
/// theme has folders for. Base's launcher service looks for an entry's icon
/// in these folders, and the installer of vendor apps puts icons in them.
pub const HICOLOR_PNG_SIZES: &[u32] = &[16, 22, 24, 32, 36, 48, 64, 72, 96, 128, 192, 256, 512, 1024];

const DESKTOP_NAME: &str = "CrowbarOS";
const MAIN_GROUP: &str = "[Desktop Entry]";

/// Whether a Wayland app ID matches the desktop file name or a known alias.
/// For a web app, the browser and the profile it opened in make no difference.
pub fn matches_app_id(desktop_id: &str, wm_class: &str, app_id: &str) -> bool {
    !app_id.is_empty()
        && (desktop_id
            .strip_suffix(".desktop")
            .unwrap_or(desktop_id)
            .eq_ignore_ascii_case(app_id)
            || wm_class.eq_ignore_ascii_case(app_id)
            || super::web::is_same_web_app(wm_class, app_id)
            || (desktop_id.eq_ignore_ascii_case("chromium.desktop") && app_id.eq_ignore_ascii_case("chromium-browser")))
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

pub fn could_be_desktop_entry(prefix: &[u8], truncated: bool) -> bool {
    let mut lines = prefix.split_inclusive(|&byte| byte == b'\n');
    let Some(line) = lines.find(|line| {
        let line = line.trim_ascii();
        !line.is_empty() && !line.starts_with(b"#")
    }) else {
        return truncated;
    };
    let partial = truncated && !line.ends_with(b"\n");
    let line = line.trim_ascii();
    const ACTION: &[u8] = b"[Desktop Action ";
    [MAIN_GROUP.as_bytes(), b"[KDE Desktop Entry]", ACTION]
        .into_iter()
        .any(|group| {
            group.eq_ignore_ascii_case(line)
                || (group == ACTION
                    && line
                        .get(..group.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(group)))
                || (partial
                    && group
                        .get(..line.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(line)))
        })
}

/// The `key=value` pairs of a `.desktop` file's `[Desktop Entry]` group, in
/// file order, the key and the value each without the space around it.
///
/// A line that starts with `[` opens a group, and `[Desktop Entry]` alone
/// opens this one. In the group, a line that starts with `#` or has no `=`
/// gives no pair, and a key that is repeated comes once for each of its lines.
pub fn main_group_pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut main = false;
    text.lines().map(str::trim).filter_map(move |line| {
        if line.starts_with('[') {
            main = line == MAIN_GROUP;
            return None;
        }
        if !main || line.starts_with('#') {
            return None;
        }
        let (key, value) = line.split_once('=')?;
        Some((key.trim(), value.trim()))
    })
}

fn localized(fields: &BTreeMap<&str, &str>, key: &str, locale: &str) -> String {
    let lang = locale.split('_').next().unwrap_or(locale);
    [format!("{key}[{locale}]"), format!("{key}[{lang}]"), key.to_string()]
        .iter()
        .find_map(|key| fields.get(key.as_str()).map(|value| unescape(value)))
        .unwrap_or_default()
}

fn action_exec(exec: &str, path: &Path) -> Option<String> {
    let mut expanded = String::with_capacity(exec.len());
    let mut location = None;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            expanded.push(c);
            continue;
        }
        match chars.next()? {
            'k' => {
                let uri = location.get_or_insert_with(|| {
                    format!("file://{}", crowbar_fs::percent_encode_path(path).replace('%', "%%"))
                });
                expanded.push_str(uri);
                if expanded.len() as u64 > MAX_DESKTOP_ENTRY_BYTES {
                    return None;
                }
            }
            code => {
                expanded.push('%');
                expanded.push(code);
            }
        }
    }
    (expanded.len() as u64 <= MAX_DESKTOP_ENTRY_BYTES).then_some(expanded)
}

/// A single-action application entry for GIO, using the parent application's
/// field codes and launch settings. Only a declared action of a visible app
/// can supply its command.
pub fn action_entry(
    path: &Path,
    text: &str,
    id: &str,
    locale: &str,
    runs_try_exec: impl Fn(&str) -> bool,
) -> Option<String> {
    let locale = locale.split(['.', '@']).next().unwrap_or_default();
    let app = parse_desktop_entry_with(String::new(), path.to_owned(), text, locale, runs_try_exec)?;
    let action = app.actions.iter().find(|a| a.id == id)?;
    let exec = action_exec(&action.exec, path)?;
    let mut entry = format!("[Desktop Entry]\nType=Application\nExec={exec}\n");
    for (key, value) in main_group_pairs(text) {
        if matches!(
            key,
            "Name" | "Icon" | "Terminal" | "Path" | "StartupNotify" | "StartupWMClass"
        ) || key.starts_with("Name[")
        {
            entry.push_str(key);
            entry.push('=');
            entry.push_str(value);
            entry.push('\n');
        }
    }
    (entry.len() as u64 <= MAX_DESKTOP_ENTRY_BYTES).then_some(entry)
}

/// Icon names of visible, declared actions, for the launcher's bounded icon lookup.
pub fn action_icons(text: &str, locale: &str) -> impl Iterator<Item = String> {
    let declared = main_group_pairs(text)
        .filter(|(key, _)| *key == "Actions")
        .last()
        .map_or("", |(_, value)| value);
    desktop_actions(text, declared, locale)
        .into_iter()
        .map(|action| action.icon_name)
        .filter(|icon| !icon.is_empty())
}

fn desktop_actions(text: &str, declared: &str, locale: &str) -> Vec<DesktopAction> {
    if declared.is_empty() {
        return Vec::new();
    }
    let mut groups = BTreeMap::new();
    let mut current = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            current = line
                .strip_prefix("[Desktop Action ")
                .and_then(|id| id.strip_suffix(']'))
                .map(|id| groups.entry(id).or_insert_with(BTreeMap::new));
        } else if let Some(fields) = &mut current
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            fields.insert(key.trim(), value.trim());
        }
    }
    declared
        .split(';')
        .filter_map(|id| {
            if id.is_empty()
                || id
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '[' | ']' | '/'))
            {
                return None;
            }
            let fields = groups.remove(id)?;
            let name = localized(&fields, "Name", locale);
            let exec = *fields.get("Exec")?;
            if name.trim().is_empty()
                || exec.is_empty()
                || exec.contains(['\0', '\r'])
                || fields.get("Hidden") == Some(&"true")
                || fields.get("NoDisplay") == Some(&"true")
            {
                return None;
            }
            Some(DesktopAction {
                id: id.to_owned(),
                name,
                icon_name: localized(&fields, "Icon", locale),
                exec: exec.to_owned(),
            })
        })
        .collect()
}

/// Whether a `.desktop` file's `[Desktop Entry]` group takes links: its
/// `Exec=` has a `%u` or `%U` field code, or it is `DBusActivatable=true`.
fn accepts_links(text: &str) -> bool {
    let mut exec = "";
    let mut dbus_activatable = false;
    for (key, value) in main_group_pairs(text) {
        match key {
            "Exec" => exec = value,
            "DBusActivatable" => dbus_activatable = value == "true",
            _ => {}
        }
    }
    if dbus_activatable {
        return true;
    }
    has_field_code(exec, ['u', 'U'])
}

fn has_field_code(exec: &str, codes: [char; 2]) -> bool {
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '%' && chars.next().is_some_and(|code| codes.contains(&code)) {
            return true;
        }
    }
    false
}

fn is_file_type(mime: &str) -> bool {
    !["x-scheme-handler/", "inode/", "x-content/"]
        .iter()
        .any(|other| mime.starts_with(other))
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
    let fields: BTreeMap<&str, &str> = main_group_pairs(text).collect();
    let get = |key: &str| fields.get(key).copied().unwrap_or("");
    if get("Hidden") == "true" || get("NoDisplay") == "true" {
        return None;
    }
    if !get("OnlyShowIn").is_empty() && !get("OnlyShowIn").split(';').any(|x| x == DESKTOP_NAME) {
        return None;
    }
    if get("NotShowIn").split(';').any(|x| x == DESKTOP_NAME) {
        return None;
    }
    parse_installed_entry(id, path, text, locale, runs_try_exec)
}

/// Reads an installed app's entry, including one marked to stay off the
/// launcher's list. GIO still opens such an app as a default.
pub(crate) fn parse_installed_entry(
    id: String,
    path: PathBuf,
    text: &str,
    locale: &str,
    runs_try_exec: impl Fn(&str) -> bool,
) -> Option<DesktopEntry> {
    let fields: BTreeMap<&str, &str> = main_group_pairs(text).collect();
    let get = |key: &str| fields.get(key).copied().unwrap_or("");
    if get("Type") != "Application" {
        return None;
    }
    if !get("TryExec").is_empty() && !runs_try_exec(get("TryExec")) {
        return None;
    }
    let dbus_activatable = get("DBusActivatable") == "true";
    if get("Exec").is_empty() && !dbus_activatable {
        return None;
    }
    let name = localized(&fields, "Name", locale);
    if name.is_empty() {
        return None;
    }
    let list = |key| -> Vec<String> {
        let mut seen = HashSet::new();
        get(key)
            .split(';')
            .map(str::trim)
            .filter(|item| !item.is_empty() && seen.insert(*item))
            .map(str::to_string)
            .collect()
    };
    let mime_types = list("MimeType");
    Some(DesktopEntry {
        id,
        path,
        name,
        description: localized(&fields, "Comment", locale),
        wm_class: unescape(get("StartupWMClass")),
        keywords: localized(&fields, "Keywords", locale),
        icon_name: get("Icon").to_string(),
        takes_files: has_field_code(get("Exec"), ['f', 'F']) || mime_types.iter().any(|mime| is_file_type(mime)),
        mime_types,
        categories: list("Categories"),
        actions: desktop_actions(text, get("Actions"), locale),
    })
}

/// Parses a single `.desktop` entry using [`is_executable`] for `TryExec`.
pub fn parse_desktop_entry(id: String, path: PathBuf, text: &str, locale: &str) -> Option<DesktopEntry> {
    parse_desktop_entry_with(id, path, text, locale, is_executable)
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #[test]
        fn a_desktop_header_cannot_hide_behind_comments_or_a_bounded_read(
            comments in "( *#[a-zA-Z0-9 ]{0,32}\\r?\\n|[ \\t]*\\n){0,5}",
            group in proptest::sample::select(vec!["[Desktop Entry]", "[KDE Desktop Entry]", "[Desktop Action Read]"]),
        ) {
            let entry = format!("{comments}  {group}\r\nType=Application\nExec=example");
            let bytes = entry.as_bytes();
            for end in 0..=bytes.len() {
                proptest::prop_assert!(could_be_desktop_entry(&bytes[..end], end < bytes.len()));
            }
            proptest::prop_assert!(!could_be_desktop_entry(comments.as_bytes(), false));
            let notes = format!("{comments}Notes\n{group}");
            proptest::prop_assert!(!could_be_desktop_entry(notes.as_bytes(), false));
        }
    }

    type Pairs = &'static [(&'static str, &'static str)];

    const AWKWARD_FILES: &[(&str, &str, Pairs, bool)] = &[
        (
            "a repeated key",
            "[Desktop Entry]\nExec=a %u\nExec=b\nName=One\nName=Two\n",
            &[("Exec", "a %u"), ("Exec", "b"), ("Name", "One"), ("Name", "Two")],
            false,
        ),
        (
            "keys before the group",
            "Name=Before\nExec=x %u\n[Desktop Entry]\nName=A\n",
            &[("Name", "A")],
            false,
        ),
        (
            "a second group",
            "[Desktop Entry]\nName=A\n[Desktop Action n]\nName=B\nExec=b %U\n",
            &[("Name", "A")],
            false,
        ),
        (
            "the group opened twice",
            "[Desktop Entry]\nName=A\n[Other]\nName=B\n[Desktop Entry]\nExec=c %u\n",
            &[("Name", "A"), ("Exec", "c %u")],
            true,
        ),
        (
            "comments",
            "[Desktop Entry]\n#Name=No\n  # Exec=no %u\nName=A\n",
            &[("Name", "A")],
            false,
        ),
        (
            "blank lines",
            "\n\n[Desktop Entry]\n\n   \nName=A\n\n",
            &[("Name", "A")],
            false,
        ),
        (
            "lines that end in a carriage return",
            "[Desktop Entry]\r\nName=A\r\nExec=a %U\r\n",
            &[("Name", "A"), ("Exec", "a %U")],
            true,
        ),
        (
            "space around the group, a key, and a value",
            "  [Desktop Entry]  \n\tName\t=\tA B\t\n Exec = a  %u \n",
            &[("Name", "A B"), ("Exec", "a  %u")],
            true,
        ),
        (
            "a line with no equals sign",
            "[Desktop Entry]\nName\nExec=a\n",
            &[("Exec", "a")],
            false,
        ),
        (
            "a bracket that is never closed",
            "[Desktop Entry]\nName=A\n[oops\nExec=a %u\n",
            &[("Name", "A")],
            false,
        ),
        (
            "an unclosed bracket that holds a key",
            "[Desktop Entry]\n[Exec=a %u\nName=A\n",
            &[],
            false,
        ),
        (
            "text after the group's name",
            "[Desktop Entry] again\nName=A\nExec=a %u\n",
            &[],
            false,
        ),
        (
            "empty values and an empty key",
            "[Desktop Entry]\nName=\nExec=\n=x\n",
            &[("Name", ""), ("Exec", ""), ("", "x")],
            false,
        ),
        (
            "a name in another language",
            "[Desktop Entry]\nName[fr]=Un\nName=A\nName[en_US]=B\n",
            &[("Name[fr]", "Un"), ("Name", "A"), ("Name[en_US]", "B")],
            false,
        ),
        (
            "an equals sign in a value",
            "[Desktop Entry]\nExec=env A=b app %u\n",
            &[("Exec", "env A=b app %u")],
            true,
        ),
        (
            "a repeated key with space around it",
            "[Desktop Entry]\nDBusActivatable=false\nDBusActivatable = true \n",
            &[("DBusActivatable", "false"), ("DBusActivatable", "true")],
            true,
        ),
        (
            "no newline at the end",
            "[Desktop Entry]\nName=A",
            &[("Name", "A")],
            false,
        ),
        ("an empty file", "", &[], false),
    ];

    #[test]
    fn the_main_group_gives_its_pairs_in_file_order_and_links_are_taken_by_the_last_of_a_repeated_key() {
        for (class, text, pairs, takes_links) in AWKWARD_FILES {
            assert_eq!(main_group_pairs(text).collect::<Vec<_>>(), *pairs, "{class}: {text:?}");
            assert_eq!(accepts_links(text), *takes_links, "{class}: {text:?}");
        }
    }

    #[test]
    fn action_locations_are_bounded_and_only_expand_unescaped_field_codes() {
        let path = Path::new("/apps/100% new.desktop");
        assert_eq!(
            action_exec("app %%k %%%%k %%%k %i %c", path).unwrap(),
            "app %%k %%%%k %%file:///apps/100%%25%%20new.desktop %i %c"
        );
        assert!(action_exec(&"%k".repeat(8192), path).is_none());
    }

    #[test]
    fn a_generated_action_keeps_the_window_class_and_fits_the_entry_limit() {
        let path = Path::new("/apps/long location.desktop");
        let entry = |name: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nStartupWMClass=org.example.App\nExec=app\nActions=open;\n[Desktop Action open]\nName=Open\nExec=app {}\n",
                "%k ".repeat(200)
            )
        };
        let expanded = action_entry(path, &entry("Viewer"), "open", "en_US", |_| true).unwrap();
        assert!(expanded.lines().any(|line| line == "StartupWMClass=org.example.App"));
        let large = entry(&"v".repeat(MAX_DESKTOP_ENTRY_BYTES as usize - 1024));
        assert!((large.len() as u64) < MAX_DESKTOP_ENTRY_BYTES);
        assert!(action_entry(path, &large, "open", "en_US", |_| true).is_none());
    }

    #[test]
    fn desktop_actions_follow_declared_order_and_localized_names() {
        let text = "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser\nActions=incognito;new-window;missing;\n[Desktop Action new-window]\nName=New Window\nExec=browser --new-window\nIcon=window\n[Desktop Action incognito]\nName=Window\nName[fr]=Fenêtre privée\nExec=browser --incognito\n[Desktop Action missing]\nName=No command\n";
        let actions = parse_desktop_entry("a.desktop".into(), "/a.desktop".into(), text, "fr_CA")
            .unwrap()
            .actions;
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].id, "incognito");
        assert_eq!(actions[0].name, "Fenêtre privée");
        assert_eq!(actions[1].id, "new-window");
        assert_eq!(actions[1].icon_name, "window");
    }

    #[test]
    fn a_localized_action_visible_in_the_catalog_remains_available_to_base() {
        let text = "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser\nActions=preview;\n[Desktop Action preview]\nName[fr_CA]=Aperçu\nExec=browser --preview\n";
        for locale in ["fr_CA", "fr_CA.UTF-8", "fr_CA@variant", "fr_CA.UTF-8@variant"] {
            assert!(
                action_entry(Path::new("/a.desktop"), text, "preview", locale, |_| true).is_some(),
                "{locale}"
            );
        }
    }

    #[test]
    fn desktop_actions_ignore_unlisted_hidden_and_malformed_sections() {
        let text = "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser\nActions=shown;hidden;shown;bad;\n[Desktop Action shown]\nName=Shown\nExec=browser --shown\n[Desktop Action hidden]\nName=Hidden\nExec=browser --hidden\nHidden=true\n[Desktop Action unlisted]\nName=Unlisted\nExec=browser --unlisted\n[Desktop Action bad]\nName=Bad\n";
        let actions = parse_desktop_entry("a.desktop".into(), "/a.desktop".into(), text, "en_US")
            .unwrap()
            .actions;
        assert_eq!(
            actions.iter().map(|action| action.id.as_str()).collect::<Vec<_>>(),
            ["shown"]
        );
        assert_eq!(actions[0].exec, "browser --shown");
    }

    #[test]
    fn a_very_long_line_is_one_pair() {
        let long = "x".repeat(100_000);
        let text = format!("[Desktop Entry]\nName={long}\nExec=a %u\n");
        assert_eq!(
            main_group_pairs(&text).collect::<Vec<_>>(),
            [("Name", long.as_str()), ("Exec", "a %u")]
        );
        assert!(accepts_links(&text));
    }

    #[test]
    fn an_entry_is_parsed_from_the_last_of_each_repeated_key() {
        let text = "[Desktop Entry]\nType=Link\nType=Application\nName=One\nName=Two\nExec=a\nIcon=x\nIcon=y\n\
                    Categories=WebBrowser;\nCategories=System; TerminalEmulator;System;;\n\
                    MimeType=text/html;\nMimeType=text/plain; text/markdown;text/plain;;\n\
                    [Other]\nName=Three\nIcon=z\nCategories=Utility;\nMimeType=image/png;\n";
        let entry = parse_desktop_entry_with("a.desktop".into(), "/a.desktop".into(), text, "en_US", |_| true).unwrap();
        assert_eq!((entry.name.as_str(), entry.icon_name.as_str()), ("Two", "y"));
        assert_eq!(entry.categories, ["System", "TerminalEmulator"]);
        assert_eq!(entry.mime_types, ["text/plain", "text/markdown"]);
    }
}

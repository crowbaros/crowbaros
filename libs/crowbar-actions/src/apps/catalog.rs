use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crowbar_protocol::launcher::PersonEntry;

use super::desktop_entry::{MAX_DESKTOP_ENTRY_BYTES, is_executable, parse_desktop_entry_with};
use super::types::{AppInfo, AppList, DesktopEntry, personal_home_dir};

const MAX_SCAN_DEPTH: usize = 8;
const MAX_SCAN_ENTRIES: usize = 10_000;
const MAX_SCAN_FOLDERS: usize = 256;
const MAX_PERSONAL_SCANNED: usize = 65_536;
const MAX_PERSONAL_LISTED: usize = 4096;

/// Returns the caller's message locale without encoding or modifier suffixes
/// (for example `"en_US"` or `"fr_CA"`).
pub fn current_locale() -> String {
    let raw = env::var("LC_MESSAGES")
        .or_else(|_| env::var("LANG"))
        .unwrap_or_default();
    raw.split(['.', '@']).next().unwrap_or("en_US").to_string()
}

/// The person's folder of launcher entries, as a path below their home.
pub const PERSONAL_APPLICATIONS: &str = ".local/share/applications";

/// The person's folder of personal commands, as a path below their home.
pub const PERSONAL_BIN: &str = ".local/bin";

/// The person's folder of app icons, as a path below their home.
pub const PERSONAL_ICONS: &str = ".local/share/icons";

/// The person's folder of launcher entries in the home `home`.
pub fn personal_application_dir_in(home: &Path) -> PathBuf {
    home.join(PERSONAL_APPLICATIONS)
}

/// The person's `applications` directory, `~/.local/share/applications`, if
/// `HOME` is an absolute path. `XDG_DATA_HOME` is not read: Base's launcher
/// service reads the person's entries for the shell from this folder alone.
pub fn personal_application_dir() -> Option<PathBuf> {
    personal_home_dir().map(|home| personal_application_dir_in(&home))
}

/// System XDG `applications` directories (`$XDG_DATA_DIRS`, defaulting to
/// `/usr/local/share:/usr/share`).
pub fn system_application_dirs() -> Vec<PathBuf> {
    env::split_paths(&env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()))
        .filter(|p| p.is_absolute())
        .map(|p| p.join("applications"))
        .collect()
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

/// The file that gives a system `applications` directory the entry `id`, by the
/// same rule that names it for the launcher: a folder's name and `-` stand before
/// that of a file in it.
pub fn system_entry(applications: &Path, id: &str) -> Option<PathBuf> {
    let mut entries = Vec::new();
    collect_desktop_files(applications, applications, 0, &mut entries);
    entries
        .into_iter()
        .find_map(|(name, file)| (name == id).then_some(file))
}

pub(crate) fn entry_folders(dir: PathBuf, out: &mut Vec<PathBuf>) {
    let mut waiting = vec![(dir, 0)];
    while let Some((dir, depth)) = waiting.pop() {
        if depth < MAX_SCAN_DEPTH
            && let Ok(entries) = fs::read_dir(&dir)
        {
            waiting.extend(
                entries
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| (entry.path(), depth + 1)),
            );
        }
        out.push(dir);
        if out.len() >= MAX_SCAN_FOLDERS {
            return;
        }
    }
}

/// Reads the sorted top-level `.desktop` filenames from `relative_dir` beneath
/// `root` using `crowbar-launcher`'s personal-directory rules: no symbolic
/// links along `relative_dir`, directory owned by `owner_uid`, ignoring hidden
/// dotfiles, bounded by `MAX_PERSONAL_SCANNED` / `MAX_PERSONAL_LISTED`.
pub fn read_personal_entry_names(root: &Path, relative_dir: &Path, owner_uid: u32) -> io::Result<Vec<String>> {
    if relative_dir.as_os_str().is_empty() {
        return Err(io::Error::other("No path to open"));
    }
    let folder = match crowbar_fs::open_dir_beneath_nofollow(root, relative_dir) {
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
    read_personal_text(root, relative_path, owner_uid).ok()
}

pub(super) fn read_personal_text(
    root: &Path,
    relative_path: &Path,
    owner_uid: u32,
) -> Result<String, crowbar_fs::ReadError> {
    let (mut file, info) =
        crowbar_fs::open_regular_beneath_nofollow(root, relative_path, Some(MAX_DESKTOP_ENTRY_BYTES))?;
    if info.uid() != owner_uid || info.nlink() != 1 {
        return Err(crowbar_fs::ReadError::NotRegularFile);
    }
    let mut data = Vec::new();
    (&mut file).take(MAX_DESKTOP_ENTRY_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_DESKTOP_ENTRY_BYTES {
        return Err(crowbar_fs::ReadError::TooLarge {
            max_bytes: MAX_DESKTOP_ENTRY_BYTES,
        });
    }
    String::from_utf8(data).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error).into())
}

fn split_personal_dir(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    // Peel all 3 segments under <home> so symlinks on .local/share/applications are all refused (matching crowbar-launcher).
    let rel_std = Path::new(PERSONAL_APPLICATIONS);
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
) -> Vec<PersonEntry> {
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
            entries.push(PersonEntry::listed(id, full_path, text));
        } else {
            entries.push(PersonEntry::unlisted(id));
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

pub(crate) fn valid_id(id: &str) -> bool {
    id.ends_with(".desktop")
        && !id.starts_with('.')
        && id.trim() == id
        && !id.contains([';', '/'])
        && !id.chars().any(char::is_control)
}

/// The files that can supply an app ID, in the order they are tried: the
/// person's own, then each system directory's.
pub(crate) fn entry_texts(
    home: &Path,
    system_dirs: &[PathBuf],
    owner_uid: u32,
    id: &str,
) -> impl Iterator<Item = (PathBuf, String)> {
    let file = Path::new(PERSONAL_APPLICATIONS).join(id);
    let personal = read_personal_entry_text(home, &file, owner_uid).map(|text| (home.join(file), text));
    personal.into_iter().chain(system_dirs.iter().flat_map(move |root| {
        let mut entries = Vec::new();
        collect_desktop_files(root, root, 0, &mut entries);
        entries.retain(|(name, _)| name == id);
        entries.sort();
        entries.into_iter().filter_map(|(_, file)| {
            let text = crowbar_fs::read_regular_bounded(&file, MAX_DESKTOP_ENTRY_BYTES).ok()?;
            Some((file, String::from_utf8(text).ok()?))
        })
    }))
}

/// The files that supply the launcher entry `id` to this person, each with
/// its text, in the order they are tried: their own, then the system's.
pub fn entry_files(id: &str) -> Vec<(PathBuf, String)> {
    let Some(home) = personal_home_dir().filter(|_| valid_id(id)) else {
        return Vec::new();
    };
    entry_texts(&home, &system_application_dirs(), crowbar_ipc::peer::current_euid(), id).collect()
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
    let uid = crowbar_ipc::peer::current_euid();
    let person_entries = personal_dir
        .and_then(split_personal_dir)
        .map_or_default(|(root, rel)| read_personal_entries_in(&root, &rel, uid, locale, &runs_try_exec));
    let system_entries = discover_system_in(system_dirs, locale, &runs_try_exec);
    merge_entries(&person_entries, system_entries, locale)
}

/// Merges personal entries fetched from `crowbar-launcher` with system entries.
/// Any personal entry (including hidden ones) masks a system entry of the same
/// ID.
pub fn merge_entries(person: &[PersonEntry], system: Vec<DesktopEntry>, locale: &str) -> Vec<DesktopEntry> {
    let ids: HashSet<&str> = person.iter().map(|e| e.id.as_str()).collect();
    let mut apps: Vec<DesktopEntry> = person
        .iter()
        .filter(|e| !e.hidden)
        // TryExec was already checked on the person's PATH by crowbar-launcher or read_personal_entries_in.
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

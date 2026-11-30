//! The person's own launcher entries, and the icon every launcher entry names,
//! for the shell (ADR 0040).
//!
//! The shell runs as its own account and never reads the person's home (ADR
//! 0032), so the launcher service, which runs as the person, reads the entries in
//! `~/.local/share/applications` for it. It also looks up the icon each entry
//! names, the person's and the system's, and draws it into a small square of
//! pixels, so no image decoder runs in the shell's account. The request takes
//! no argument: what is read is fixed here, and bounded in number, size, and
//! the time spent drawing, so it never holds the launcher service for long.

use crate::sys::{self, Account};
use base64::Engine;
use resvg::{tiny_skia, usvg};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most of the person's entries the launcher would list that one reply
/// carries.
pub const MAX_ENTRIES: usize = 64;
/// How many of the person's entries one request reads, at most, whether the
/// launcher would list them or not.
pub const MAX_ENTRY_READS: usize = 1024;
/// The largest entry read, in bytes.
pub const MAX_ENTRY_BYTES: u64 = 64 << 10;
/// The most icons one reply carries, the person's entries' first.
pub const MAX_ICONS: usize = 128;
/// How many icon names one request looks up, at most. A name already known
/// to be in none of the icon folders costs no lookup.
pub const MAX_ICON_LOOKUPS: usize = 512;
/// The largest PNG icon file read, in bytes.
pub const MAX_PNG_BYTES: u64 = 1 << 20;
/// The largest SVG icon file read, in bytes.
pub const MAX_SVG_BYTES: u64 = 256 << 10;
/// The largest PNG icon decoded, on either side.
const MAX_ICON_SOURCE_EDGE: u32 = 1024;
/// Each icon is drawn into a square this many pixels on a side.
pub const ICON_EDGE: u32 = 48;
/// How long one reply waits for icons to be drawn, in all. An icon not drawn
/// by then is left out, and drawn for a later reply.
pub const DRAW_BUDGET: Duration = Duration::from_millis(300);
/// How many icons may still be drawing after the replies that asked for them
/// stopped waiting. Past it, no more are started until one ends.
const MAX_LATE: usize = 4;
/// The longest reply, newline included. The shell reads no more.
pub const MAX_REPLY_BYTES: usize = 4 << 20;
/// The longest `Icon=` value looked up.
const MAX_ICON_NAME: usize = 1024;
/// How many entries of a folder are looked at, at most.
const MAX_SCANNED: usize = 65536;
/// How many launcher entries of a folder are listed, at most, before sorting.
const MAX_LISTED: usize = 4096;
/// The hicolor theme's PNG sizes, in the order they are looked for: the
/// drawn size and up, then larger, then smaller.
const PNG_SIZES: [u32; 14] = [48, 64, 72, 96, 128, 192, 256, 512, 1024, 36, 32, 24, 22, 16];
/// How many icon files, and how many names in no icon folder, are
/// remembered before the memory of them is cleared.
const MAX_REMEMBERED: usize = 1024;

/// Draws a PNG, or an SVG when the flag says so, into the icon square.
pub type Draw = fn(&[u8], bool) -> Option<Vec<u8>>;
/// What a path is, following no link at its end, as `lstat` says.
pub type Lstat = fn(&Path) -> io::Result<std::fs::Metadata>;
/// Reads an icon file, as `read_owned` does.
pub type ReadIcon = fn(File, Owners, Owner, u64) -> Result<Vec<u8>, String>;

/// Who owns what is read: the person, and the system.
#[derive(Clone, Copy)]
pub struct Owners {
    /// The person's user ID.
    pub person: u32,
    /// The system's: root's.
    pub system: u32,
}

/// The folders the launcher service reads, and how it draws. Tests give
/// their own.
pub struct Places {
    /// The person's home.
    pub home: PathBuf,
    /// The person's user ID, who must own what is read in the home.
    pub uid: u32,
    /// Who owns the system's files: root.
    pub system_uid: u32,
    /// The system's folders of launcher entries, read only for the icons they name.
    pub system_applications: Vec<PathBuf>,
    /// The system's icon folders, each holding `hicolor/`.
    pub system_icons: Vec<PathBuf>,
    /// The system's folder of unthemed icons.
    pub pixmaps: PathBuf,
    /// How long one reply waits for icons to be drawn, in all.
    pub draw_budget: Duration,
    /// How many icons are still drawing after the replies that asked for
    /// them stopped waiting: `LATE`, counted across every reply.
    pub late: &'static AtomicUsize,
    /// What looks at one part of a `TryExec` program's path.
    pub lstat: Lstat,
    /// What reads an icon file.
    pub read: ReadIcon,
    /// What draws an icon.
    pub draw: Draw,
}

impl Places {
    /// Base's folders, as the shell's catalog reads them, for this person.
    pub fn for_person(person: &Account) -> Places {
        Places {
            home: person.dir.clone(),
            uid: person.uid,
            system_uid: 0,
            system_applications: vec!["/usr/local/share/applications".into(), "/usr/share/applications".into()],
            system_icons: vec!["/usr/local/share/icons".into(), "/usr/share/icons".into()],
            pixmaps: "/usr/share/pixmaps".into(),
            draw_budget: DRAW_BUDGET,
            late: &LATE,
            lstat,
            read: read_owned,
            draw,
        }
    }

    /// Whether a program's path is in the person's home or the system's own
    /// folders of programs, which answer at once, by its plain names alone:
    /// a path with `..` or `.` in it may lead anywhere, as to a mount that
    /// hangs, and is never looked at.
    fn quick_to_look_at(&self, program: &Path) -> bool {
        let plain = program.is_absolute()
            && program
                .components()
                .skip(1)
                .all(|part| matches!(part, Component::Normal(_)));
        plain
            && (program.starts_with(&self.home)
                || ["/usr", "/bin", "/sbin"]
                    .iter()
                    .any(|folder| program.starts_with(folder)))
    }

    /// Looks for a program one part of its path at a time, following no
    /// link, so no look leaves the folders that answer at once. A link at its
    /// end is read, not followed, and the program it names is looked for the
    /// same way, once. Anything else that would lead elsewhere is not known.
    fn look_for(&self, program: &Path, links_left: u8) -> Found {
        // A path only a folder answers to is never a program, wherever it
        // is, and saying so takes no look.
        if names_a_folder(program) {
            return Found::Missing;
        }
        if !self.quick_to_look_at(program) {
            return Found::NotKnown;
        }
        let parts: Vec<_> = program.components().skip(1).collect();
        let mut prefix = PathBuf::from("/");
        for (index, part) in parts.iter().enumerate() {
            prefix.push(part);
            let info = match (self.lstat)(&prefix) {
                Ok(info) => info,
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                    return Found::Missing;
                }
                Err(_) => return Found::NotKnown,
            };
            let last = index + 1 == parts.len();
            if info.file_type().is_symlink() {
                if !last || links_left == 0 {
                    return Found::NotKnown;
                }
                let Ok(target) = std::fs::read_link(&prefix) else {
                    return Found::NotKnown;
                };
                if names_a_folder(&target) {
                    return Found::Missing;
                }
                let target = match prefix.parent() {
                    Some(folder) if target.is_relative() => match beside(folder, &target) {
                        Some(target) => target,
                        None => return Found::NotKnown,
                    },
                    _ => target,
                };
                return self.look_for(&target, links_left - 1);
            }
            if last {
                return if info.is_file() && info.permissions().mode() & 0o111 != 0 {
                    Found::Runs
                } else {
                    Found::Missing
                };
            }
        }
        Found::Missing
    }

    fn owners(&self) -> Owners {
        Owners {
            person: self.uid,
            system: self.system_uid,
        }
    }

    /// Whether a full path an `Icon=` gives is in the person's home or one
    /// of the system's icon folders, the only places one is read from.
    fn may_hold_icons(&self, path: &Path) -> bool {
        std::iter::once(&self.home)
            .chain(&self.system_icons)
            .chain([&self.pixmaps])
            .any(|folder| path.starts_with(folder))
    }

    /// The icon folders, each with whether only root may change it.
    fn icon_folders(&self) -> Vec<(PathBuf, bool)> {
        std::iter::once((self.home.join(".local/share/icons"), false))
            .chain(self.system_icons.iter().map(|folder| (folder.clone(), true)))
            .collect()
    }
}

/// The reply to `launcher_entries`: the person's entries the launcher would
/// list, each with its text and its full path; the IDs alone of those it
/// would not, which still take the place of a system entry of the same ID;
/// and the icons the listed entries and the system's name, by the `Icon=`
/// value that names each. `omitted` counts the entries left out for the
/// reply's bounds, and `deferred` the icons left to draw for a later reply.
pub fn reply(places: &Places, path: &str) -> Result<Value, String> {
    let mut budget = MAX_REPLY_BYTES - 256;
    let mut omitted = 0;
    let mut entries = Vec::new();
    let mut listed = 0;
    let mut reads = 0;
    let mut names = Vec::new();
    for id in person_entry_names(places) {
        if reads == MAX_ENTRY_READS {
            omitted += 1;
            continue;
        }
        reads += 1;
        let Some(text) = person_entry(places, &id) else {
            continue;
        };
        let keys = desktop_keys(&text);
        let shown = keys.listed(path, places);
        if shown && listed == MAX_ENTRIES {
            omitted += 1;
            continue;
        }
        let entry = if shown {
            json!({"id": id, "path": places.home.join(APPLICATIONS).join(&id), "text": text})
        } else {
            json!({"id": id, "hidden": true})
        };
        let cost = entry.to_string().len() + 1;
        if cost > budget {
            omitted += 1;
            continue;
        }
        budget -= cost;
        entries.push(entry);
        if shown {
            listed += 1;
            names.extend(keys.icon.map(str::to_string));
        }
    }
    names.extend(system_icon_names(places));
    let mut lookup = Lookup::new(places);
    let mut icons = serde_json::Map::new();
    let mut seen = BTreeSet::new();
    for name in names {
        if icons.len() == MAX_ICONS || !seen.insert(name.clone()) {
            continue;
        }
        let Some(rgba) = lookup.icon(&name) else {
            continue;
        };
        let icon = json!({
            "width": ICON_EDGE,
            "height": ICON_EDGE,
            "rgba": base64::engine::general_purpose::STANDARD.encode(rgba),
        });
        let cost = icon.to_string().len() + name.len() * 6 + 4;
        if cost > budget {
            continue;
        }
        budget -= cost;
        icons.insert(name, icon);
    }
    Ok(json!({
        "ok": true, "entries": entries, "icons": icons, "omitted": omitted, "deferred": lookup.deferred,
    }))
}

/// What the launcher needs of an entry's `[Desktop Entry]` group.
#[derive(Debug, Default, PartialEq)]
struct Keys<'a> {
    kind: Option<&'a str>,
    name: Option<&'a str>,
    exec: Option<&'a str>,
    dbus_activatable: bool,
    hidden: bool,
    no_display: bool,
    icon: Option<&'a str>,
    try_exec: Option<&'a str>,
}

impl Keys<'_> {
    /// Whether the launcher would list the entry: an application, neither
    /// hidden nor kept from display, with a name and a way to start it, and
    /// its `TryExec` program on the person's `PATH`.
    fn listed(&self, path: &str, places: &Places) -> bool {
        self.kind == Some("Application")
            && !self.hidden
            && !self.no_display
            && self.name.is_some()
            && (self.exec.is_some() || self.dbus_activatable)
            && self.try_exec.is_none_or(|program| executable(program, path, places))
    }
}

fn desktop_keys(text: &str) -> Keys<'_> {
    let mut keys = Keys::default();
    let mut main = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| main && !line.starts_with('#')) else {
            continue;
        };
        let value = Some(value.trim()).filter(|v| !v.is_empty());
        match key.trim() {
            "Type" => keys.kind = value,
            "Name" => keys.name = value,
            "Exec" => keys.exec = value,
            "DBusActivatable" => keys.dbus_activatable = value == Some("true"),
            "Hidden" => keys.hidden = value == Some("true"),
            "NoDisplay" => keys.no_display = value == Some("true"),
            "Icon" => keys.icon = value,
            "TryExec" => keys.try_exec = value,
            _ => {}
        }
    }
    keys
}

/// Whether a path ends in `/` or `/.`, which only a folder answers to. Its
/// parts drop that ending, so it is checked on the path as written.
fn names_a_folder(path: &Path) -> bool {
    let bytes = path.as_os_str().as_bytes();
    bytes.ends_with(b"/") || bytes.ends_with(b"/.") || bytes == b"."
}

/// A link's relative target, as a path from the link's own folder, every
/// part of which has been looked at and is no link: each `..` it starts with
/// takes off one of that folder's parts, as the folder holds no link for it
/// to go through. A `..` after a name, which might be a link, or one past
/// `/`, gives no path.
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

/// What a look for a program found.
#[derive(Debug, PartialEq)]
enum Found {
    /// An executable file.
    Runs,
    /// Nothing, or no executable file.
    Missing,
    /// Not known: the look would have led out of the folders that answer at once.
    NotKnown,
}

/// Whether `program` is an executable file, by its full path or on the
/// person's `PATH`, as the launcher sees it. Only the person's home and the
/// system's own folders of programs are looked in, following no link out of
/// them (`Places::look_for`). A full path whose look is not known is taken
/// to be there, so a mount that hangs holds nothing up. On the `PATH`, only
/// a program found counts.
fn executable(program: &str, path: &str, places: &Places) -> bool {
    if program.contains('/') {
        let program = Path::new(program);
        return program.is_absolute() && places.look_for(program, 1) != Found::Missing;
    }
    std::env::split_paths(path).any(|dir| places.look_for(&dir.join(program), 1) == Found::Runs)
}

/// What a path is, following no link at its end.
pub fn lstat(path: &Path) -> io::Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
}

/// Opens a directory, then each part of `relative` beneath it with no
/// symbolic link followed, the last as a file that may be a FIFO without
/// waiting for its writer.
fn open_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    let root = root
        .to_str()
        .ok_or_else(|| io::Error::other("The folder is not UTF-8"))?;
    let mut directory: OwnedFd = sys::open_at(libc::AT_FDCWD, root, libc::O_RDONLY | libc::O_DIRECTORY)?;
    let parts: Vec<&str> = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str().ok_or_else(|| io::Error::other("A name is not UTF-8")),
            _ => Err(io::Error::other("Only plain names are opened")),
        })
        .collect::<io::Result<_>>()?;
    let Some((file, folders)) = parts.split_last() else {
        return Err(io::Error::other("No file to open"));
    };
    for name in folders {
        directory = sys::open_at(directory.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    Ok(File::from(sys::open_at(
        directory.as_raw_fd(),
        file,
        libc::O_RDONLY | libc::O_NONBLOCK,
    )?))
}

/// Opens a file in one of root's folders, following a link, without waiting
/// on a FIFO's writer.
fn open_systems(path: &Path) -> io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

/// Who may own a file that is read.
#[derive(Clone, Copy)]
pub enum Owner {
    /// The person, with the file's one link.
    Person,
    /// The system.
    System,
    /// Either.
    Either,
}

/// Reads at most `max` bytes of a regular file the `owner` owns.
pub fn read_owned(mut file: File, owners: Owners, owner: Owner, max: u64) -> Result<Vec<u8>, String> {
    let info = file.metadata().map_err(|e| e.to_string())?;
    let persons = info.uid() == owners.person && info.nlink() == 1;
    let systems = info.uid() == owners.system;
    let owned = match owner {
        Owner::Person => persons,
        Owner::System => systems,
        Owner::Either => persons || systems,
    };
    if !info.file_type().is_file() || !owned {
        return Err("Not a regular file of the person's own or the system's".into());
    }
    if info.len() > max {
        return Err("The file is too large".into());
    }
    let mut data = Vec::new();
    (&mut file)
        .take(max + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > max {
        return Err("The file is too large".into());
    }
    Ok(data)
}

/// The file names of the person's entries, sorted. A folder that is not
/// there, or is not the person's own, holds none, and the system's icons
/// are still drawn.
fn person_entry_names(places: &Places) -> Vec<String> {
    let names = (|| -> Result<Vec<String>, String> {
        let folder = match open_beneath(&places.home, Path::new(APPLICATIONS)) {
            Ok(folder) => folder,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.to_string()),
        };
        let info = folder.metadata().map_err(|e| e.to_string())?;
        if !info.is_dir() || info.uid() != places.uid {
            return Err("not a folder of the person's own".into());
        }
        // The folder's own descriptor, so its listing is of the folder just opened.
        let listing = std::fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd())).map_err(|e| e.to_string())?;
        Ok(listing
            .take(MAX_SCANNED)
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(".desktop") && !name.starts_with('.'))
            .take(MAX_LISTED)
            .collect())
    })();
    let mut names = names.unwrap_or_else(|error| {
        eprintln!("crowbar-launcher: The person's launcher entries cannot be read: {error}");
        Vec::new()
    });
    names.sort();
    names
}

/// The person's entry of this file name, if it is a regular file of theirs,
/// with one link, of at most 64 KiB of UTF-8.
fn person_entry(places: &Places, name: &str) -> Option<String> {
    let file = open_beneath(&places.home, &Path::new(APPLICATIONS).join(name)).ok()?;
    String::from_utf8(read_owned(file, places.owners(), Owner::Person, MAX_ENTRY_BYTES).ok()?).ok()
}

/// The person's folder of launcher entries, in their home.
const APPLICATIONS: &str = ".local/share/applications";

/// The `Icon=` values the system's entries name, sorted, from the folders and
/// one level of folders beneath them, but for entries that are hidden or kept
/// from display. At most `MAX_ENTRY_READS` entries are read.
fn system_icon_names(places: &Places) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut files = Vec::new();
    for folder in &places.system_applications {
        let mut queue = vec![(folder.clone(), 0)];
        while let Some((dir, depth)) = queue.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.take(MAX_LISTED).flatten() {
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() && depth == 0 => queue.push((path, 1)),
                    // Root's own folder: an entry may be a link to another of root's files.
                    Ok(kind)
                        if (kind.is_file() || kind.is_symlink() && path.is_file())
                            && path.extension().is_some_and(|e| e == "desktop") =>
                    {
                        files.push(path)
                    }
                    _ => {}
                }
            }
        }
    }
    for path in files.into_iter().take(MAX_ENTRY_READS) {
        let Ok(file) = open_systems(&path) else {
            continue;
        };
        let Ok(data) = read_owned(file, places.owners(), Owner::System, MAX_ENTRY_BYTES) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&data) else {
            continue;
        };
        let keys = desktop_keys(text);
        if let Some(name) = keys.icon.filter(|_| !keys.hidden && !keys.no_display) {
            names.insert(name.to_string());
        }
    }
    names
}

/// Where an icon named by `Icon=` may be, in the order it is looked for, as
/// `(folder, path beneath it, whether only root may change the folder)`. A
/// full path is the one file it names, if it is in the person's home or one
/// of the system's icon folders. A name is looked for in the person's
/// icon folder, then the system's, in the hicolor theme, then as a file of
/// its own, then among the system's unthemed icons.
fn icon_candidates(places: &Places, value: &str) -> Vec<(PathBuf, PathBuf, bool)> {
    let image = |name: &str| {
        Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("svg"))
    };
    if value.len() > MAX_ICON_NAME || value.contains('\0') {
        return Vec::new();
    }
    if let Some(relative) = value.strip_prefix('/') {
        // Not from anywhere a full path might lead, as a mount that hangs.
        if !image(value) || !places.may_hold_icons(Path::new(value)) {
            return Vec::new();
        }
        return vec![("/".into(), relative.into(), false)];
    }
    if value.contains('/') || value.is_empty() || value.starts_with('.') {
        return Vec::new();
    }
    let folders = places.icon_folders();
    let pixmaps = (places.pixmaps.clone(), true);
    let mut found = Vec::new();
    if image(value) {
        for (folder, system) in folders.into_iter().chain([pixmaps]) {
            found.push((folder, value.into(), system));
        }
        return found;
    }
    for (folder, system) in &folders {
        found.push((
            folder.clone(),
            format!("hicolor/scalable/apps/{value}.svg").into(),
            *system,
        ));
        for size in PNG_SIZES {
            found.push((
                folder.clone(),
                format!("hicolor/{size}x{size}/apps/{value}.png").into(),
                *system,
            ));
        }
    }
    for (folder, system) in folders.into_iter().chain([pixmaps]) {
        for extension in ["svg", "png"] {
            found.push((folder.clone(), format!("{value}.{extension}").into(), system));
        }
    }
    found
}

/// A version of the icon folders as a whole: it changes whenever a file is
/// added to or removed from any folder an icon name is looked for in.
fn folders_version(places: &Places) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut folders: Vec<PathBuf> = Vec::new();
    for (root, _) in places
        .icon_folders()
        .into_iter()
        .chain([(places.pixmaps.clone(), true)])
    {
        folders.push(root.join("hicolor/scalable/apps"));
        folders.extend(
            PNG_SIZES
                .iter()
                .map(|size| root.join(format!("hicolor/{size}x{size}/apps"))),
        );
        folders.push(root);
    }
    for folder in folders {
        folder.hash(&mut hasher);
        match std::fs::symlink_metadata(&folder) {
            Ok(info) => (
                info.ino(),
                info.mtime(),
                info.mtime_nsec(),
                info.ctime(),
                info.ctime_nsec(),
            )
                .hash(&mut hasher),
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// What identifies one version of a file, so an icon is drawn again only
/// when its file changes.
#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    length: u64,
}

impl Stamp {
    fn of(info: &std::fs::Metadata) -> Stamp {
        Stamp {
            device: info.dev(),
            inode: info.ino(),
            modified: (info.mtime(), info.mtime_nsec()),
            changed: (info.ctime(), info.ctime_nsec()),
            length: info.len(),
        }
    }
}

/// Icon files drawing, drawn, or found not to draw, by the file and its
/// version.
static DRAWN: Mutex<Option<HashMap<PathBuf, (Stamp, Known)>>> = Mutex::new(None);

/// What is known of one version of an icon file.
#[derive(Clone)]
enum Known {
    /// A drawing of it runs on a thread of its own, which records what it
    /// drew when it ends.
    Drawing,
    /// Its pixels, or nothing if it cannot be drawn, or took longer to draw
    /// than one reply waits in all.
    Drawn(Option<Vec<u8>>),
}

/// Records what is known of a version of an icon file, unless a newer
/// version of it is known already.
fn record(key: PathBuf, stamp: Stamp, known: Known) {
    if let Ok(mut memory) = DRAWN.lock() {
        let memory = memory.get_or_insert_default();
        if memory.get(&key).is_some_and(|(seen, _)| *seen != stamp) && matches!(known, Known::Drawn(_)) {
            return;
        }
        if memory.len() >= MAX_REMEMBERED {
            memory.clear();
        }
        memory.insert(key, (stamp, known));
    }
}
/// Icon names in none of the icon folders, with the folders' version then.
static MISSING: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);
/// Icons still drawing, on threads of their own, after the replies that
/// asked for them stopped waiting.
pub static LATE: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
thread_local! {
    /// How many icon files this thread has tried to open.
    static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Remembers, keeping the memory bounded.
fn remember<K: Eq + Hash, V>(memory: &Mutex<Option<HashMap<K, V>>>, key: K, value: V) {
    if let Ok(mut memory) = memory.lock() {
        let memory = memory.get_or_insert_default();
        if memory.len() >= MAX_REMEMBERED {
            memory.clear();
        }
        memory.insert(key, value);
    }
}

/// How a drawing went, as far as one reply waited for it.
enum Drawing {
    /// It finished: the pixels, or nothing if the file cannot be drawn.
    Done(Option<Vec<u8>>),
    /// It goes on past the reply's time for drawing, and records what it
    /// draws for a later reply.
    Late,
    /// It was not started: the reply's time is spent, or too many drawings
    /// that ran late have not yet ended.
    NotStarted,
}

/// One reply's icon lookups: how many it may make, and until when it waits
/// for drawings.
struct Lookup<'a> {
    places: &'a Places,
    version: u64,
    deadline: Instant,
    lookups: usize,
    deferred: usize,
}

impl<'a> Lookup<'a> {
    fn new(places: &'a Places) -> Lookup<'a> {
        Lookup {
            places,
            version: folders_version(places),
            deadline: Instant::now() + places.draw_budget,
            lookups: MAX_ICON_LOOKUPS,
            deferred: 0,
        }
    }

    /// The icon `Icon=` names, drawn into a square `ICON_EDGE` pixels on a
    /// side, as straight RGBA, from the first file that is there and can be
    /// drawn. In the system's folders, which only root may change, a link is
    /// followed to a file of root's. Elsewhere no link is followed, and the
    /// file must be the system's or the person's alone.
    fn icon(&mut self, value: &str) -> Option<Vec<u8>> {
        let named = !value.starts_with('/');
        if named && MISSING.lock().ok()?.get_or_insert_default().get(value) == Some(&self.version) {
            return None;
        }
        if self.lookups == 0 {
            return None;
        }
        self.lookups -= 1;
        let mut found = false;
        for (folder, relative, system) in icon_candidates(self.places, value) {
            #[cfg(test)]
            PROBES.with(|probes| probes.set(probes.get() + 1));
            let opened = if system {
                open_systems(&folder.join(&relative))
            } else {
                open_beneath(&folder, &relative)
            };
            let Ok(file) = opened else {
                continue;
            };
            found = true;
            let Ok(info) = file.metadata() else {
                continue;
            };
            let stamp = Stamp::of(&info);
            let key = folder.join(&relative);
            let known = DRAWN.lock().ok()?.get_or_insert_default().get(&key).cloned();
            match known {
                Some((seen, Known::Drawn(Some(pixels)))) if seen == stamp => return Some(pixels),
                Some((seen, Known::Drawn(None))) if seen == stamp => continue,
                // Drawing for an earlier reply: it is not started again.
                Some((seen, Known::Drawing)) if seen == stamp => {
                    self.deferred += 1;
                    return None;
                }
                _ => {}
            }
            let svg = relative.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
            let owner = if system { Owner::System } else { Owner::Either };
            match self.draw(key, stamp, file, owner, svg) {
                Drawing::Done(Some(pixels)) => return Some(pixels),
                Drawing::Done(None) => continue,
                Drawing::Late | Drawing::NotStarted => {
                    self.deferred += 1;
                    return None;
                }
            }
        }
        if named && !found {
            remember(&MISSING, value.to_string(), self.version);
        }
        None
    }

    /// Reads the file and draws it on a thread of its own, and waits for it
    /// only as long as the reply's time for drawing lasts, so a read that
    /// stalls costs that thread and not the launcher service. The thread
    /// records what it drew for this version of the file, however long it
    /// takes: pixels, or nothing if the file cannot be read or drawn, took
    /// longer than one reply waits in all, or the thread ended in a panic.
    fn draw(&mut self, key: PathBuf, stamp: Stamp, file: File, owner: Owner, svg: bool) -> Drawing {
        let left = self.deadline.saturating_duration_since(Instant::now());
        let late = self.places.late;
        if left.is_zero() || late.load(Ordering::Acquire) >= MAX_LATE {
            return Drawing::NotStarted;
        }
        // Waiting, given up on, or finished: whichever of the reply and the
        // drawing's thread comes second knows a late drawing has ended.
        const WAITING: u8 = 0;
        const GIVEN_UP: u8 = 1;
        const FINISHED: u8 = 2;
        /// However the drawing's thread ends: records the file as one that
        /// does not draw if nothing was recorded, marks the drawing
        /// finished, and counts a late one ended.
        struct Ends {
            state: Arc<AtomicU8>,
            late: &'static AtomicUsize,
            key: PathBuf,
            stamp: Stamp,
            recorded: bool,
        }
        impl Drop for Ends {
            fn drop(&mut self) {
                if !self.recorded {
                    record(std::mem::take(&mut self.key), self.stamp, Known::Drawn(None));
                }
                if self.state.swap(FINISHED, Ordering::AcqRel) == GIVEN_UP {
                    self.late.fetch_sub(1, Ordering::AcqRel);
                }
            }
        }
        let state = Arc::new(AtomicU8::new(WAITING));
        let mut ends = Ends {
            state: state.clone(),
            late,
            key: key.clone(),
            stamp,
            recorded: false,
        };
        let (tx, rx) = mpsc::channel();
        let (read, draw, owners) = (self.places.read, self.places.draw, self.places.owners());
        let budget = self.places.draw_budget;
        let max = if svg { MAX_SVG_BYTES } else { MAX_PNG_BYTES };
        // Marked before the thread starts, so the thread's own record comes after it.
        record(key.clone(), stamp, Known::Drawing);
        let started = std::thread::Builder::new().name("icon".into()).spawn(move || {
            let began = Instant::now();
            let drawn = read(file, owners, owner, max)
                .ok()
                .and_then(|bytes| draw(&bytes, svg))
                .filter(|_| began.elapsed() <= budget);
            record(ends.key.clone(), stamp, Known::Drawn(drawn.clone()));
            ends.recorded = true;
            let _ = tx.send(drawn);
            drop(ends);
        });
        if started.is_err() {
            if let Ok(mut memory) = DRAWN.lock() {
                memory.get_or_insert_default().remove(&key);
            }
            return Drawing::NotStarted;
        }
        match rx.recv_timeout(left) {
            Ok(drawn) => Drawing::Done(drawn),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Counted before it is marked, so the thread never counts it ended first.
                late.fetch_add(1, Ordering::AcqRel);
                if state
                    .compare_exchange(WAITING, GIVEN_UP, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    // It was drawn just now, after all.
                    late.fetch_sub(1, Ordering::AcqRel);
                    return rx.try_recv().map_or(Drawing::Done(None), Drawing::Done);
                }
                self.deadline = Instant::now();
                Drawing::Late
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Drawing::Done(None),
        }
    }
}

/// Draws a PNG or an SVG into the icon square, centred, keeping its shape.
pub fn draw(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
    if svg { draw_svg(bytes) } else { draw_png(bytes) }
}

fn draw_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_image_height = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    let source = reader.decode().ok()?.into_rgba8();
    let (width, height) = source.dimensions();
    let scale = ICON_EDGE as f32 / width.max(height) as f32;
    let (w, h) = (
        ((width as f32 * scale).round() as u32).clamp(1, ICON_EDGE),
        ((height as f32 * scale).round() as u32).clamp(1, ICON_EDGE),
    );
    let scaled = image::imageops::resize(&source, w, h, image::imageops::FilterType::Lanczos3);
    let mut square = image::RgbaImage::new(ICON_EDGE, ICON_EDGE);
    image::imageops::overlay(
        &mut square,
        &scaled,
        i64::from((ICON_EDGE - w) / 2),
        i64::from((ICON_EDGE - h) / 2),
    );
    Some(square.into_raw())
}

fn draw_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    // Text only, so no compressed SVG unpacks to more than was read.
    let text = std::str::from_utf8(bytes).ok()?;
    let options = usvg::Options {
        resources_dir: None,
        // An icon draws itself alone: no file, and no image, it links to.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let size = tree.size();
    let scale = ICON_EDGE as f32 / size.width().max(size.height());
    let offset = |side: f32| (ICON_EDGE as f32 - side * scale) / 2.;
    let mut pixmap = tiny_skia::Pixmap::new(ICON_EDGE, ICON_EDGE)?;
    let transform =
        tiny_skia::Transform::from_scale(scale, scale).post_translate(offset(size.width()), offset(size.height()));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let c = pixel.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::tests::TempDir;

    const PATH: &str = "/usr/bin:/bin";
    const RED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##;

    struct Fixture {
        dir: TempDir,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = TempDir::new();
            for folder in [
                "home/.local/share/applications",
                "system/applications",
                "system/icons",
                "pixmaps",
            ] {
                std::fs::create_dir_all(dir.0.join(folder)).unwrap();
            }
            Fixture { dir }
        }
        fn home(&self) -> PathBuf {
            self.dir.0.join("home")
        }
        fn places(&self) -> Places {
            Places {
                home: self.home(),
                uid: sys::uid(),
                system_uid: sys::uid(),
                system_applications: vec![self.dir.0.join("system/applications")],
                system_icons: vec![self.dir.0.join("system/icons")],
                pixmaps: self.dir.0.join("pixmaps"),
                // Long enough that no test but the one about time runs out of it.
                draw_budget: Duration::from_secs(60),
                // Each fixture its own, so one test's late drawings hold up no other's.
                late: Box::leak(Box::new(AtomicUsize::new(0))),
                lstat,
                read: read_owned,
                draw,
            }
        }
        fn write(&self, relative: &str, data: impl AsRef<[u8]>) -> PathBuf {
            let path = self.dir.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, data).unwrap();
            path
        }
        fn entry(&self, name: &str, extra: &str) -> PathBuf {
            self.write(
                &format!("home/.local/share/applications/{name}"),
                format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\n{extra}"),
            )
        }
        fn reply(&self) -> Value {
            reply(&self.places(), PATH).unwrap()
        }
    }

    fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
            .write_to(&mut io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn pixels(reply: &Value, name: &str) -> Vec<u8> {
        let icon = &reply["icons"][name];
        assert_eq!(
            (icon["width"].as_u64(), icon["height"].as_u64()),
            (Some(48), Some(48)),
            "{name}"
        );
        base64::engine::general_purpose::STANDARD
            .decode(icon["rgba"].as_str().unwrap())
            .unwrap()
    }

    fn centre(rgba: &[u8]) -> [u8; 4] {
        let at = ((ICON_EDGE / 2) * ICON_EDGE + ICON_EDGE / 2) as usize * 4;
        rgba[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn an_entry_in_the_persons_folder_comes_back_with_its_text_path_and_icon() {
        let home = Fixture::new();
        let entry = home.entry("mine.desktop", "Icon=mine\n");
        home.write(
            "home/.local/share/icons/hicolor/64x64/apps/mine.png",
            png(64, 64, [0, 0, 255, 255]),
        );
        let reply = home.reply();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["omitted"], 0);
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["id"], "mine.desktop");
        assert_eq!(entries[0]["path"], entry.to_str().unwrap());
        assert_eq!(entries[0]["text"], std::fs::read_to_string(&entry).unwrap());
        assert_eq!(entries[0].get("hidden"), None);
        let rgba = pixels(&reply, "mine");
        assert_eq!(rgba.len(), 48 * 48 * 4);
        assert_eq!(centre(&rgba), [0, 0, 255, 255]);
    }

    #[test]
    fn no_folder_of_entries_is_no_entries() {
        let home = Fixture::new();
        std::fs::remove_dir(home.home().join(".local/share/applications")).unwrap();
        assert_eq!(
            home.reply(),
            json!({"ok": true, "entries": [], "icons": {}, "omitted": 0, "deferred": 0})
        );
    }

    #[test]
    fn an_svg_is_drawn_into_the_square_keeping_its_shape() {
        let home = Fixture::new();
        home.entry("wide.desktop", "Icon=wide\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/wide.svg",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="#00ff00"/></svg>"##,
        );
        let rgba = pixels(&home.reply(), "wide");
        assert_eq!(centre(&rgba), [0, 255, 0, 255]);
        // A wide icon leaves the top row clear.
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn an_icon_is_found_by_full_path_in_the_systems_folders_and_among_pixmaps() {
        let home = Fixture::new();
        let full = home.write("home/pictures/full.svg", RED_SVG);
        let elsewhere = home.write("elsewhere/outside.svg", RED_SVG);
        home.write(
            "system/icons/hicolor/48x48/apps/system.png",
            png(48, 48, [1, 2, 3, 255]),
        );
        home.write("pixmaps/legacy.png", png(32, 32, [4, 5, 6, 255]));
        home.write("pixmaps/named.svg", RED_SVG);
        home.entry("a.desktop", &format!("Icon={}\n", full.display()));
        home.entry("b.desktop", "Icon=system\n");
        home.entry("c.desktop", "Icon=legacy\n");
        home.entry("d.desktop", "Icon=named.svg\n");
        home.entry("e.desktop", &format!("Icon={}\n", elsewhere.display()));
        let reply = home.reply();
        assert_eq!(centre(&pixels(&reply, full.to_str().unwrap())), [255, 0, 0, 255]);
        assert_eq!(centre(&pixels(&reply, "system")), [1, 2, 3, 255]);
        assert_eq!(centre(&pixels(&reply, "legacy")), [4, 5, 6, 255]);
        assert_eq!(centre(&pixels(&reply, "named.svg")), [255, 0, 0, 255]);
        // A full path outside the person's home and the system's icon folders is not read.
        assert_eq!(reply["icons"].get(elsewhere.to_str().unwrap()), None);
    }

    #[test]
    fn the_persons_icon_comes_before_the_systems_and_scalable_before_png() {
        let home = Fixture::new();
        home.entry("x.desktop", "Icon=x\n");
        home.write("system/icons/hicolor/scalable/apps/x.svg", RED_SVG);
        home.write(
            "home/.local/share/icons/hicolor/128x128/apps/x.png",
            png(128, 128, [9, 9, 9, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "x")), [9, 9, 9, 255]);
        home.write("home/.local/share/icons/hicolor/scalable/apps/x.svg", RED_SVG);
        assert_eq!(centre(&pixels(&home.reply(), "x")), [255, 0, 0, 255]);
    }

    #[test]
    fn a_system_entrys_icon_comes_back_but_not_the_entry() {
        let home = Fixture::new();
        home.write(
            "system/applications/sub/viewer.desktop",
            "[Desktop Entry]\nType=Application\nName=Viewer\nExec=v\nIcon=viewer\n",
        );
        home.write("system/icons/hicolor/scalable/apps/viewer.svg", RED_SVG);
        let reply = home.reply();
        assert_eq!(reply["entries"], json!([]));
        assert_eq!(centre(&pixels(&reply, "viewer")), [255, 0, 0, 255]);
    }

    #[test]
    fn an_icon_that_is_missing_or_cannot_be_drawn_is_left_out() {
        let home = Fixture::new();
        home.entry("none.desktop", "");
        home.entry("missing.desktop", "Icon=missing\n");
        home.entry("broken.desktop", "Icon=broken\n");
        home.entry("fake.desktop", "Icon=fake\n");
        home.entry("relative.desktop", "Icon=../../etc/passwd.png\n");
        home.entry(
            "text.desktop",
            &format!("Icon={}\n", home.write("notes.txt", "hello").display()),
        );
        home.write("home/.local/share/icons/hicolor/scalable/apps/broken.svg", "<svg");
        home.write("home/.local/share/icons/hicolor/64x64/apps/fake.png", "not a png");
        let reply = home.reply();
        assert_eq!(reply["entries"].as_array().unwrap().len(), 6);
        assert_eq!(reply["icons"], json!({}));
    }

    #[test]
    fn an_svg_draws_no_file_or_image_it_links_to() {
        let home = Fixture::new();
        let red = home.write("red.png", png(16, 16, [255, 0, 0, 255]));
        home.entry("link.desktop", "Icon=link\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/link.svg",
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="16" height="16"><image width="16" height="16" xlink:href="{}"/></svg>"##,
                red.display()
            ),
        );
        assert_eq!(centre(&pixels(&home.reply(), "link")), [0, 0, 0, 0]);
    }

    #[test]
    fn a_compressed_svg_is_not_unpacked() {
        let home = Fixture::new();
        home.entry("z.desktop", "Icon=z\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/z.svg",
            [0x1f, 0x8b, 8, 0, 0, 0, 0, 0],
        );
        assert_eq!(home.reply()["icons"], json!({}));
    }

    #[test]
    fn a_symlink_fifo_folder_hard_link_or_another_owners_entry_is_left_out() {
        let home = Fixture::new();
        let folder = home.home().join(".local/share/applications");
        let outside = home.write(
            "outside.desktop",
            "[Desktop Entry]\nType=Application\nName=Out\nExec=x\n",
        );
        std::os::unix::fs::symlink(&outside, folder.join("link.desktop")).unwrap();
        crate::sys::tests::mkfifo(&folder.join("pipe.desktop"));
        std::fs::create_dir(folder.join("dir.desktop")).unwrap();
        let linked = home.entry("linked.desktop", "");
        std::fs::hard_link(&linked, home.dir.0.join("second")).unwrap();
        home.write(
            "home/.local/share/applications/latin1.desktop",
            b"[Desktop Entry]\nName=\xe9\n",
        );
        home.write("home/.local/share/applications/notes.txt", "x");
        home.write("home/.local/share/applications/.hidden.desktop", "x");
        home.entry("good.desktop", "");
        let reply = home.reply();
        let ids: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect();
        assert_eq!(ids, [json!("good.desktop")]);
        // A folder that is not the person's own holds none of their entries.
        let mut places = home.places();
        places.uid += 1;
        assert_eq!(super::reply(&places, PATH).unwrap()["entries"], json!([]));
    }

    #[test]
    fn a_symlinked_folder_of_entries_or_icons_is_not_followed_and_the_systems_icons_still_come() {
        let home = Fixture::new();
        home.write(
            "system/applications/viewer.desktop",
            "[Desktop Entry]\nType=Application\nName=Viewer\nExec=v\nIcon=viewer\n",
        );
        home.write("system/icons/hicolor/scalable/apps/viewer.svg", RED_SVG);
        let share = home.home().join(".local/share");
        home.write(
            "moved/apps/mine.desktop",
            "[Desktop Entry]\nType=Application\nName=M\nExec=x\nIcon=mine\n",
        );
        std::fs::remove_dir(share.join("applications")).unwrap();
        std::os::unix::fs::symlink(home.dir.0.join("moved/apps"), share.join("applications")).unwrap();
        let reply = home.reply();
        assert_eq!(reply["entries"], json!([]));
        assert_eq!(centre(&pixels(&reply, "viewer")), [255, 0, 0, 255]);
        std::fs::remove_file(share.join("applications")).unwrap();
        home.entry("mine.desktop", "Icon=mine\n");
        home.write("moved/icons/hicolor/scalable/apps/mine.svg", RED_SVG);
        std::os::unix::fs::symlink(home.dir.0.join("moved/icons"), share.join("icons")).unwrap();
        assert_eq!(home.reply()["icons"].get("mine"), None);
        // Nor is a link to an icon file in the person's folder.
        std::fs::remove_file(share.join("icons")).unwrap();
        std::fs::create_dir_all(share.join("icons/hicolor/scalable/apps")).unwrap();
        std::os::unix::fs::symlink(
            home.dir.0.join("moved/icons/hicolor/scalable/apps/mine.svg"),
            share.join("icons/hicolor/scalable/apps/mine.svg"),
        )
        .unwrap();
        assert_eq!(home.reply()["icons"].get("mine"), None);
    }

    #[test]
    fn a_link_in_the_systems_folders_is_followed_to_a_file_of_the_systems() {
        let home = Fixture::new();
        home.write("system/icons/hicolor/scalable/apps/real.svg", RED_SVG);
        let apps = home.dir.0.join("system/icons/hicolor/scalable/apps");
        std::os::unix::fs::symlink("real.svg", apps.join("linked.svg")).unwrap();
        std::os::unix::fs::symlink(apps.join("real.svg"), home.dir.0.join("pixmaps/pix.svg")).unwrap();
        let entry = home.write(
            "system/applications/real.desktop",
            "[Desktop Entry]\nType=Application\nName=R\nExec=r\nIcon=linked\n",
        );
        std::os::unix::fs::symlink(&entry, home.dir.0.join("system/applications/alias.desktop")).unwrap();
        home.write(
            "system/applications/sub/real.desktop",
            "[Desktop Entry]\nType=Application\nName=P\nExec=p\nIcon=pix\n",
        );
        let reply = home.reply();
        assert_eq!(centre(&pixels(&reply, "linked")), [255, 0, 0, 255]);
        assert_eq!(centre(&pixels(&reply, "pix")), [255, 0, 0, 255]);
        // A link there to a file that is not the system's is not drawn.
        let mut places = home.places();
        places.system_uid += 1;
        assert_eq!(reply_icons(&places), json!({}));
    }

    fn reply_icons(places: &Places) -> Value {
        reply(places, PATH).unwrap()["icons"].clone()
    }

    #[test]
    fn an_oversized_entry_or_icon_is_left_out() {
        let home = Fixture::new();
        home.entry("big.desktop", &"#".repeat(MAX_ENTRY_BYTES as usize));
        home.entry("small.desktop", "Icon=big\n");
        let mut svg = RED_SVG.to_string();
        svg.insert_str(svg.len() - 6, &" ".repeat(MAX_SVG_BYTES as usize));
        home.write("home/.local/share/icons/hicolor/scalable/apps/big.svg", svg);
        let reply = home.reply();
        let ids: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect();
        assert_eq!(ids, [json!("small.desktop")]);
        assert_eq!(reply["icons"], json!({}));
        home.write(
            "home/.local/share/icons/hicolor/64x64/apps/huge.png",
            png(MAX_ICON_SOURCE_EDGE + 1, 1, [0; 4]),
        );
        home.entry("huge.desktop", "Icon=huge\n");
        assert_eq!(home.reply()["icons"], json!({}));
    }

    #[test]
    fn the_reply_holds_at_most_its_number_of_entries_and_icons() {
        let home = Fixture::new();
        for n in 0..MAX_ENTRIES + 3 {
            home.entry(&format!("e{n:03}.desktop"), &format!("Icon=i{n:03}\n"));
            home.write(&format!("pixmaps/i{n:03}.svg"), RED_SVG);
        }
        for n in 0..MAX_ICONS {
            home.write(
                &format!("system/applications/s{n:03}.desktop"),
                format!("[Desktop Entry]\nIcon=s{n:03}\n"),
            );
            home.write(&format!("pixmaps/s{n:03}.svg"), RED_SVG);
        }
        let reply = home.reply();
        assert_eq!(reply["entries"].as_array().unwrap().len(), MAX_ENTRIES);
        assert_eq!(reply["omitted"], 3);
        let icons = reply["icons"].as_object().unwrap();
        assert_eq!(icons.len(), MAX_ICONS);
        // The person's entries' icons come first.
        assert!(icons.contains_key("i063") && !icons.contains_key("i064"));
        assert!(reply.to_string().len() < MAX_REPLY_BYTES);
    }

    #[test]
    fn the_largest_reply_fits_its_bound() {
        let home = Fixture::new();
        // Each entry as large as may be, of characters JSON spells as six.
        let text = "\u{1}".repeat(MAX_ENTRY_BYTES as usize - 100);
        for n in 0..MAX_ENTRIES {
            home.entry(&format!("e{n:03}.desktop"), &text);
        }
        for n in 0..MAX_ICONS {
            let name = format!("{n:03}{}", "\u{1}".repeat(200));
            home.write(
                &format!("system/applications/s{n:03}.desktop"),
                format!("[Desktop Entry]\nIcon={name}\n"),
            );
            home.write(&format!("pixmaps/{name}.svg"), RED_SVG);
        }
        let reply = home.reply();
        assert!(reply["omitted"].as_u64().unwrap() > 0);
        assert!(!reply["icons"].as_object().unwrap().is_empty());
        assert!(reply.to_string().len() < MAX_REPLY_BYTES);
    }

    #[test]
    fn an_entry_whose_try_exec_program_is_missing_comes_back_as_hidden() {
        let home = Fixture::new();
        let program = home.write("home/bin/tool", "#!/bin/sh\n");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        home.entry("a.desktop", &format!("TryExec={}\n", program.display()));
        home.entry("b.desktop", "TryExec=tool\n");
        home.entry("c.desktop", "TryExec=no-such-crowbar-tool\n");
        home.entry("d.desktop", "TryExec=bin/tool\n");
        let path = format!("{}:/usr/bin", home.home().join("bin").display());
        let reply = reply(&home.places(), &path).unwrap();
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(entries[0]["id"], "a.desktop");
        assert_eq!(entries[1]["id"], "b.desktop");
        assert!(entries[0]["text"].is_string() && entries[1]["text"].is_string());
        assert_eq!(entries[2], json!({"id": "c.desktop", "hidden": true}));
        assert_eq!(entries[3], json!({"id": "d.desktop", "hidden": true}));
    }

    #[test]
    fn only_the_main_groups_keys_count() {
        assert_eq!(
            desktop_keys(
                "[Desktop Entry]\nType=Application\nName=A\nExec=a\nIcon = app \n# Icon=no\nTryExec=run\n\
                 NoDisplay=true\nHidden=false\n[Desktop Action x]\nIcon=other\nHidden=true\n"
            ),
            Keys {
                kind: Some("Application"),
                name: Some("A"),
                exec: Some("a"),
                dbus_activatable: false,
                hidden: false,
                no_display: true,
                icon: Some("app"),
                try_exec: Some("run"),
            }
        );
        assert_eq!(desktop_keys("Icon=outside\n[Desktop Entry]\nIcon=\n"), Keys::default());
    }

    #[test]
    fn an_entry_the_launcher_would_not_list_comes_back_as_its_id_alone() {
        let home = Fixture::new();
        for (name, extra) in [
            ("hidden.desktop", "Hidden=true\n"),
            ("nodisplay.desktop", "NoDisplay=true\n"),
            ("link.desktop", "Type=Link\n"),
        ] {
            home.entry(name, extra);
        }
        home.write(
            "home/.local/share/applications/nameless.desktop",
            "[Desktop Entry]\nType=Application\nExec=x\n",
        );
        home.write(
            "home/.local/share/applications/noexec.desktop",
            "[Desktop Entry]\nType=Application\nName=N\n",
        );
        home.write(
            "home/.local/share/applications/dbus.desktop",
            "[Desktop Entry]\nType=Application\nName=D\nDBusActivatable=true\n",
        );
        let reply = home.reply();
        let hidden: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["hidden"] == true)
            .map(|e| e["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            hidden,
            [
                "hidden.desktop",
                "link.desktop",
                "nameless.desktop",
                "nodisplay.desktop",
                "noexec.desktop"
            ]
        );
        assert_eq!(reply["entries"][0]["id"], "dbus.desktop");
        assert!(reply["entries"][0]["text"].is_string());
    }

    #[test]
    fn hidden_entries_do_not_take_the_places_of_listed_ones() {
        let home = Fixture::new();
        for n in 0..MAX_ENTRIES + 6 {
            home.entry(&format!("a{n:03}.desktop"), "NoDisplay=true\nIcon=nothing\n");
        }
        home.entry("zz-new.desktop", "Icon=new\n");
        home.write("pixmaps/new.svg", RED_SVG);
        let reply = home.reply();
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(entries.len(), MAX_ENTRIES + 7);
        assert_eq!(entries.last().unwrap()["id"], "zz-new.desktop");
        assert!(entries.last().unwrap()["text"].is_string());
        assert_eq!(reply["omitted"], 0);
        assert_eq!(centre(&pixels(&reply, "new")), [255, 0, 0, 255]);
        // A hidden entry's icon is not looked up.
        assert_eq!(reply["icons"].get("nothing"), None);
    }

    #[test]
    fn at_most_its_number_of_entries_are_read_listed_or_not() {
        let home = Fixture::new();
        for n in 0..MAX_ENTRY_READS {
            home.write(&format!("home/.local/share/applications/a{n:04}.desktop"), b"\xff");
        }
        home.entry("zz.desktop", "");
        let reply = home.reply();
        assert_eq!(reply["entries"], json!([]));
        assert_eq!(reply["omitted"], 1);
    }

    #[test]
    fn a_hidden_system_entrys_icon_is_not_looked_up() {
        let home = Fixture::new();
        for (name, extra) in [
            ("shown", ""),
            ("hidden", "Hidden=true\n"),
            ("nodisplay", "NoDisplay=true\n"),
        ] {
            home.write(
                &format!("system/applications/{name}.desktop"),
                format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\nIcon={name}\n{extra}"),
            );
            home.write(&format!("pixmaps/{name}.svg"), RED_SVG);
        }
        let icons = home.reply()["icons"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(icons, ["shown"]);
    }

    #[test]
    fn an_icon_is_found_at_every_hicolor_size_and_nearest_the_drawn_size_first() {
        let home = Fixture::new();
        home.entry("big.desktop", "Icon=big\n");
        home.write(
            "home/.local/share/icons/hicolor/1024x1024/apps/big.png",
            png(1024, 1024, [7, 7, 7, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "big")), [7, 7, 7, 255]);
        for (size, shade) in [(16, 1), (192, 2), (64, 3), (48, 4)] {
            home.entry("sized.desktop", "Icon=sized\n");
            home.write(
                &format!("system/icons/hicolor/{size}x{size}/apps/sized.png"),
                png(size, size, [shade, shade, shade, 255]),
            );
            let expected = match size {
                16 => 1,
                192 => 2,
                64 => 3,
                _ => 4,
            };
            assert_eq!(centre(&pixels(&home.reply(), "sized"))[0], expected, "{size}");
        }
        // A bare file in the person's icon folder is still found.
        home.entry("bare.desktop", "Icon=bare\n");
        home.write("home/.local/share/icons/bare.png", png(8, 8, [5, 5, 5, 255]));
        assert_eq!(centre(&pixels(&home.reply(), "bare")), [5, 5, 5, 255]);
    }

    fn probes() -> usize {
        PROBES.with(|probes| probes.get())
    }

    #[test]
    fn a_name_in_no_icon_folder_is_looked_for_once_until_the_folders_change() {
        let home = Fixture::new();
        home.entry("m.desktop", "Icon=crowbar-missing-icon\n");
        let before = probes();
        assert_eq!(home.reply()["icons"], json!({}));
        let first = probes() - before;
        assert!(first > 30, "{first}");
        let before = probes();
        assert_eq!(home.reply()["icons"], json!({}));
        assert_eq!(probes() - before, 0);
        // An icon put in place is found by the next reply.
        home.write(
            "home/.local/share/icons/hicolor/48x48/apps/crowbar-missing-icon.png",
            png(8, 8, [3, 3, 3, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "crowbar-missing-icon")), [3, 3, 3, 255]);
    }

    #[test]
    fn at_most_its_number_of_icon_names_are_looked_up_in_one_request() {
        let home = Fixture::new();
        for n in 0..MAX_ICON_LOOKUPS {
            home.write(
                &format!("system/applications/a{n:04}.desktop"),
                format!("[Desktop Entry]\nIcon=crowbar-absent-{n:04}\n"),
            );
        }
        home.write("system/applications/zz.desktop", "[Desktop Entry]\nIcon=zz-present\n");
        home.write("pixmaps/zz-present.svg", RED_SVG);
        let per_name = icon_candidates(&home.places(), "x").len();
        let before = probes();
        let first = home.reply();
        assert!(probes() - before <= MAX_ICON_LOOKUPS * per_name);
        assert_eq!(first["icons"], json!({}));
        // The names found in no folder cost nothing the next time.
        let second = home.reply();
        assert_eq!(centre(&pixels(&second, "zz-present")), [255, 0, 0, 255]);
    }

    /// How many times `slow` was asked to draw an icon marked slow.
    static SLOW_DRAWINGS: AtomicUsize = AtomicUsize::new(0);

    /// Draws as usual, but takes two seconds over an icon marked slow.
    fn slow(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
        if bytes.windows(4).any(|w| w == b"SLOW") {
            SLOW_DRAWINGS.fetch_add(1, Ordering::AcqRel);
            std::thread::sleep(Duration::from_secs(2));
        }
        draw(bytes, svg)
    }

    fn quick_reply(places: &Places) -> Value {
        quick_reply_with(places, PATH)
    }

    fn quick_reply_with(places: &Places, path: &str) -> Value {
        let started = Instant::now();
        let reply = reply(places, path).unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(1000),
            "{:?}",
            started.elapsed()
        );
        reply
    }

    #[test]
    fn a_slow_icon_holds_no_reply_past_its_time_and_is_tried_once() {
        let home = Fixture::new();
        home.entry("a.desktop", "Icon=a-slow\n");
        home.entry("b.desktop", "Icon=b-fast\n");
        home.write("pixmaps/a-slow.svg", RED_SVG.replace("<rect", "<!-- SLOW --><rect"));
        home.write("pixmaps/b-fast.svg", RED_SVG);
        let mut places = home.places();
        places.draw_budget = Duration::from_millis(200);
        places.draw = slow;
        // The slow one runs on past the reply, and the fast one is left for later.
        let first = quick_reply(&places);
        assert_eq!(first["icons"], json!({}));
        assert_eq!(first["deferred"], 2);
        // The slow one, still drawing, is not started again.
        let second = quick_reply(&places);
        assert_eq!(second["icons"].get("a-slow"), None);
        assert_eq!(centre(&pixels(&second, "b-fast")), [255, 0, 0, 255]);
        assert_eq!(second["deferred"], 1);
        // Once it ends, having taken longer than a reply waits in all, it is
        // known not to draw, and is not tried again.
        std::thread::sleep(Duration::from_millis(2300));
        let third = quick_reply(&places);
        assert_eq!(third["icons"].get("a-slow"), None);
        assert_eq!(centre(&pixels(&third, "b-fast")), [255, 0, 0, 255]);
        assert_eq!(third["deferred"], 0);
        assert_eq!(SLOW_DRAWINGS.load(Ordering::Acquire), 1);
    }

    /// Draws as usual, after as many milliseconds as the icon is marked with.
    fn timed(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
        let text = String::from_utf8_lossy(bytes);
        if let Some(ms) = text.split("MS=").nth(1).and_then(|rest| rest.split(' ').next()) {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
        }
        draw(bytes, svg)
    }

    #[test]
    fn an_icon_that_misses_one_replys_time_comes_in_a_later_reply() {
        let home = Fixture::new();
        home.entry("a.desktop", "Icon=a-300\n");
        home.entry("b.desktop", "Icon=b-300\n");
        home.write("pixmaps/a-300.svg", RED_SVG.replace("<rect", "<!-- MS=300 --><rect"));
        home.write("pixmaps/b-300.svg", RED_SVG.replace("<rect", "<!-- MS=300 --><rect"));
        let mut places = home.places();
        places.draw_budget = Duration::from_millis(500);
        places.draw = timed;
        // The first takes 300 ms of the 500; the second, started with 200 left,
        // runs on past the reply.
        let first = quick_reply(&places);
        assert_eq!(centre(&pixels(&first, "a-300")), [255, 0, 0, 255]);
        assert_eq!(first["icons"].get("b-300"), None);
        assert_eq!(first["deferred"], 1);
        std::thread::sleep(Duration::from_millis(500));
        // It recorded what it drew, and both come back.
        let second = quick_reply(&places);
        assert_eq!(centre(&pixels(&second, "a-300")), [255, 0, 0, 255]);
        assert_eq!(centre(&pixels(&second, "b-300")), [255, 0, 0, 255]);
        assert_eq!(second["deferred"], 0);
    }

    #[test]
    fn an_icon_is_drawn_again_only_when_its_file_changes() {
        let home = Fixture::new();
        home.entry("c.desktop", "Icon=c\n");
        let file = home.write(
            "home/.local/share/icons/hicolor/64x64/apps/c.png",
            png(8, 8, [1, 1, 1, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "c")), [1, 1, 1, 255]);
        std::fs::remove_file(&file).unwrap();
        home.write(
            "home/.local/share/icons/hicolor/64x64/apps/c.png",
            png(8, 8, [2, 2, 2, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "c")), [2, 2, 2, 255]);
    }

    /// Draws as usual, but panics over an icon marked so.
    fn panics(bytes: &[u8], svg: bool) -> Option<Vec<u8>> {
        if bytes.windows(5).any(|w| w == b"PANIC") {
            panic!("a drawing that panics, for a test");
        }
        draw(bytes, svg)
    }

    #[test]
    fn a_drawing_that_panics_is_recorded_as_one_that_does_not_draw() {
        let home = Fixture::new();
        home.entry("a.desktop", "Icon=breaks\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/breaks.svg",
            RED_SVG.replace("<rect", "<!-- PANIC --><rect"),
        );
        // A second file of the same name, which a failed one falls back to.
        home.write("pixmaps/breaks.png", png(8, 8, [6, 6, 6, 255]));
        let mut places = home.places();
        places.draw = panics;
        let first = reply(&places, PATH).unwrap();
        assert_eq!(centre(&pixels(&first, "breaks")), [6, 6, 6, 255]);
        let key = home.home().join(".local/share/icons/hicolor/scalable/apps/breaks.svg");
        let known = DRAWN.lock().unwrap().get_or_insert_default().get(&key).cloned();
        assert!(matches!(known, Some((_, Known::Drawn(None)))), "not recorded as failed");
        // Not in flight: nothing is deferred, and the fallback still comes.
        let second = reply(&places, PATH).unwrap();
        assert_eq!(second["deferred"], 0);
        assert_eq!(centre(&pixels(&second, "breaks")), [6, 6, 6, 255]);
    }

    /// Reads as usual, but first stalls for two seconds over a file whose
    /// name says so, as a read from a mount that hangs would.
    fn stalls(file: File, owners: Owners, owner: Owner, max: u64) -> Result<Vec<u8>, String> {
        let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap_or_default();
        if path.to_string_lossy().contains("stalls") {
            std::thread::sleep(Duration::from_secs(2));
        }
        read_owned(file, owners, owner, max)
    }

    #[test]
    fn an_icon_whose_read_stalls_holds_no_reply_past_its_time() {
        let home = Fixture::new();
        let stalled = home.write("home/mount/stalls.svg", RED_SVG);
        home.entry("a.desktop", &format!("Icon={}\n", stalled.display()));
        home.entry("b.desktop", "Icon=fine\n");
        home.write("pixmaps/fine.svg", RED_SVG);
        let mut places = home.places();
        places.draw_budget = Duration::from_millis(200);
        places.read = stalls;
        let first = quick_reply(&places);
        assert_eq!(first["icons"], json!({}));
        assert_eq!(first["deferred"], 2);
        // The next request is answered at once, and the stalled read is not started again.
        let second = quick_reply(&places);
        assert_eq!(second["icons"].get(stalled.to_str().unwrap()), None);
        assert_eq!(centre(&pixels(&second, "fine")), [255, 0, 0, 255]);
        assert_eq!(second["deferred"], 1);
    }

    /// How many times `stalled_lstat` was asked to look where a look hangs.
    static STALLED_LOOKS: AtomicUsize = AtomicUsize::new(0);

    /// Looks as usual, but first stalls for two seconds over a path that says
    /// so, as a look at a mount that hangs would.
    fn stalled_lstat(path: &Path) -> io::Result<std::fs::Metadata> {
        if path.to_string_lossy().contains("stalls") {
            STALLED_LOOKS.fetch_add(1, Ordering::AcqRel);
            std::thread::sleep(Duration::from_secs(2));
        }
        lstat(path)
    }

    fn listed_ids(reply: &Value) -> Vec<String> {
        reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["text"].is_string())
            .map(|e| e["id"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn a_try_exec_program_where_a_look_may_hang_holds_no_reply_and_is_taken_to_be_there() {
        let home = Fixture::new();
        home.entry("mounted.desktop", "TryExec=/mnt/crowbar-stalls/tool\n");
        // A way out of the quick folders by `..`.
        home.entry("dotdot.desktop", "TryExec=/usr/../mnt/crowbar-stalls/tool\n");
        let inside = home.home().join("bin/../../mnt/crowbar-stalls/tool");
        home.entry("homedotdot.desktop", &format!("TryExec={}\n", inside.display()));
        // In the home a program is looked for, and missing, hides its entry.
        home.entry(
            "missing.desktop",
            &format!("TryExec={}\n", home.home().join("bin/none").display()),
        );
        let mut places = home.places();
        places.lstat = stalled_lstat;
        for _ in 0..2 {
            let reply = quick_reply(&places);
            assert_eq!(
                listed_ids(&reply),
                ["dotdot.desktop", "homedotdot.desktop", "mounted.desktop"]
            );
            assert!(
                reply["entries"]
                    .as_array()
                    .unwrap()
                    .contains(&json!({"id": "missing.desktop", "hidden": true}))
            );
        }
        // A folder on the PATH elsewhere, or with `..` in it, is passed over.
        home.entry("bare.desktop", "TryExec=tool\n");
        let reply = quick_reply_with(&places, "/mnt/crowbar-stalls/bin:/usr/../mnt/crowbar-stalls/bin");
        assert_eq!(reply["entries"][0], json!({"id": "bare.desktop", "hidden": true}));
        assert_eq!(STALLED_LOOKS.load(Ordering::Acquire), 0);
    }

    #[test]
    fn a_link_in_the_home_to_where_a_look_may_hang_is_read_not_followed() {
        let home = Fixture::new();
        let bin = home.home().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        // A link to a program on a mount that hangs: taken to be there.
        std::os::unix::fs::symlink("/mnt/crowbar-stalls/tool", bin.join("away")).unwrap();
        // A link onward, by a name with `..` in it: not followed either.
        std::os::unix::fs::symlink("../../../../mnt/crowbar-stalls/tool", bin.join("up")).unwrap();
        // A link to a program in the home is looked for there, once.
        let real = home.write("home/apps/tool", "#!/bin/sh\n");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&real, bin.join("here")).unwrap();
        std::os::unix::fs::symlink(home.home().join("apps/gone"), bin.join("gone")).unwrap();
        // A link to a link is not followed twice.
        std::os::unix::fs::symlink(bin.join("away"), bin.join("twice")).unwrap();
        for name in ["away", "up", "here", "gone", "twice"] {
            home.entry(
                &format!("{name}.desktop"),
                &format!("TryExec={}\n", bin.join(name).display()),
            );
        }
        home.entry("bare-away.desktop", "TryExec=away\n");
        home.entry("bare-here.desktop", "TryExec=here\n");
        let mut places = home.places();
        places.lstat = stalled_lstat;
        let reply = quick_reply_with(&places, &bin.display().to_string());
        // On the PATH only a program found counts; by full path, one not known is taken to be there.
        assert_eq!(
            listed_ids(&reply),
            [
                "away.desktop",
                "bare-here.desktop",
                "here.desktop",
                "twice.desktop",
                "up.desktop"
            ]
        );
        let hidden: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["hidden"] == true)
            .map(|e| e["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(hidden, ["bare-away.desktop", "gone.desktop"]);
        assert_eq!(STALLED_LOOKS.load(Ordering::Acquire), 0);
    }

    #[test]
    fn a_link_to_a_folder_beside_its_own_is_followed_by_name_and_no_further() {
        let home = Fixture::new();
        let bin = home.home().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        // As /usr/bin/foo -> ../lib/foo/foo: a program found through it counts on the PATH.
        let real = home.write("home/.local/lib/app/app", "#!/bin/sh\n");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("../lib/app/app", bin.join("app")).unwrap();
        std::os::unix::fs::symlink("../lib/app/gone", bin.join("gone")).unwrap();
        // Out of the quick folders by `..`: never looked at, and not found.
        // Up to `/`, then down to /mnt: a path out of the quick folders.
        let ups = "../".repeat(bin.components().count() - 1);
        assert_eq!(
            beside(&bin, Path::new(&format!("{ups}mnt/crowbar-stalls/tool"))),
            Some("/mnt/crowbar-stalls/tool".into())
        );
        std::os::unix::fs::symlink(format!("{ups}mnt/crowbar-stalls/tool"), bin.join("out")).unwrap();
        // A `..` after a name, which might itself be a link, is not resolved.
        std::os::unix::fs::symlink("../lib/../lib/app/app", bin.join("twisty")).unwrap();
        // A target ending in `/` or `/.` names a folder, so the program does not run through it.
        std::os::unix::fs::symlink("../lib/app/app/", bin.join("slash")).unwrap();
        std::os::unix::fs::symlink("../lib/app/app/.", bin.join("dot")).unwrap();
        for name in ["app", "gone", "out", "twisty", "slash", "dot"] {
            home.entry(&format!("bare-{name}.desktop"), &format!("TryExec={name}\n"));
        }
        // The same by full path: only a path to a program counts, and one only a
        // folder answers to is hidden, wherever it is, with no look.
        let full = |name: &str, try_exec: String| {
            home.entry(&format!("full-{name}.desktop"), &format!("TryExec={try_exec}\n"))
        };
        full("app", bin.join("app").display().to_string());
        full("slash", bin.join("slash").display().to_string());
        full("dot", bin.join("dot").display().to_string());
        full("bin", format!("{}/", bin.display()));
        full("app-slash", format!("{}/", bin.join("app").display()));
        full("out-slash", "/mnt/crowbar-stalls/tool/".to_string());
        let mut places = home.places();
        places.lstat = stalled_lstat;
        let reply = quick_reply_with(&places, &bin.display().to_string());
        assert_eq!(listed_ids(&reply), ["bare-app.desktop", "full-app.desktop"]);
        assert_eq!(STALLED_LOOKS.load(Ordering::Acquire), 0);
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
}

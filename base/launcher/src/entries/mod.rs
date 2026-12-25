//! The person's own launcher entries, the icon every launcher entry names, and
//! what Software can add or remove, for the shell.
//!
//! The shell runs as its own account and never reads the person's home, so the launcher service,
//! which runs as the person, reads the entries in
//! `~/.local/share/applications` for it. It also looks up the icon each entry
//! names, the person's and the system's, and draws it into a small square of
//! pixels, so no image decoder runs in the shell's account. The request takes
//! no argument: what is read is fixed here, and bounded in number, size, and
//! the time spent drawing, so it never holds the launcher service for long.

mod icon_cache;
mod offers;
#[cfg(test)]
mod tests;

use crate::feed::Feed;
use crate::person_state::{read_appearance, theme_store};
use crate::sys::Account;
use base64::Engine;
use crowbar_actions::{
    apps::{self as actions_apps, IconFolders, draw_icon},
    vendor_apps::recipe::SHIPPED_RECIPES_DIR,
    watch::LauncherEntriesWatcher,
};
use crowbar_fs::open_regular_nonblock;
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{
    Done, ICON_EDGE, LauncherEntries, MAX_ENTRIES_REPLY_BYTES, PersonEntry, Reply, WireIcon,
};
use icon_cache::{DRAW_BUDGET, LATE, Lookup};
use offers::{BASE_APPS, Installed, offers, removable};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::{fs::MetadataExt, net::UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

/// The most of the person's entries the launcher would list that one reply
/// carries.
const MAX_ENTRIES: usize = 64;
/// How many of the person's entries one request reads, at most, whether the
/// launcher would list them or not.
const MAX_ENTRY_READS: usize = 1024;
/// The largest entry read, in bytes.
const MAX_ENTRY_BYTES: u64 = actions_apps::MAX_DESKTOP_ENTRY_BYTES;
/// The most icons of entries one reply carries, the person's entries' first.
const MAX_ICONS: usize = 128;
/// How many icon names one request looks up, at most. A name already known
/// to be in none of the icon folders costs no lookup.
const MAX_ICON_LOOKUPS: usize = 512;
/// How many launcher entries of a folder are listed, at most, before sorting.
const MAX_LISTED: usize = 4096;
/// The person's folder of launcher entries, in their home.
const APPLICATIONS: &str = actions_apps::PERSONAL_APPLICATIONS;
const PACKAGE_APPLICATIONS: &str = "/usr/share/applications";

/// Draws a PNG, or an SVG when the flag says so, into the icon square.
type Draw = fn(&[u8], bool) -> Option<Vec<u8>>;
/// What a path is, following no link at its end, as `lstat` says.
type Lstat = fn(&Path) -> io::Result<std::fs::Metadata>;
/// Reads an icon file, as `read_owned` does.
type ReadIcon = fn(File, Owners, Owner, u64) -> Result<Vec<u8>, String>;

/// Who owns what is read: the person, and the system.
#[derive(Clone, Copy)]
pub(super) struct Owners {
    /// The person's user ID.
    person: u32,
    /// The system's: root's.
    system: u32,
}

/// The folders the launcher service reads, and how it draws. Tests give
/// their own.
pub(super) struct Places {
    /// The person's home.
    home: PathBuf,
    /// The person's user ID, who must own what is read in the home.
    uid: u32,
    /// Who owns the system's files: root.
    system_uid: u32,
    /// The system's folders of launcher entries, read only for the icons they name.
    system_applications: Vec<PathBuf>,
    package_applications: PathBuf,
    /// The folders the icons the entries name are in.
    icons: IconFolders,
    recipes: PathBuf,
    base_apps: PathBuf,
    system: PathBuf,
    /// How long one reply waits for icons to be drawn, in all.
    draw_budget: Duration,
    /// How many icons are still drawing after the replies that asked for
    /// them stopped waiting: `LATE`, counted across every reply.
    late: &'static AtomicUsize,
    /// What looks at one part of a `TryExec` program's path.
    lstat: Lstat,
    /// What reads an icon file.
    read: ReadIcon,
    /// What draws an icon.
    draw: Draw,
}

impl Places {
    /// Base's folders, as the shell's catalog reads them, for this person,
    /// with the icon pack the person saved for the apps that are not
    /// CrowbarOS's.
    pub(super) fn for_person(person: &Account) -> Self {
        let saved = read_appearance(&theme_store(&person.dir), person.uid).ok();
        let pack = saved.and_then(|saved| saved.preferences().icons.apps.pack());
        let mut places = Self::without_pack(person);
        places.icons = places.icons.with_pack(pack);
        places
    }

    /// Base's folders for this person, without those of an icon pack.
    pub(super) fn without_pack(person: &Account) -> Self {
        Self {
            home: person.dir.clone(),
            uid: person.uid,
            system_uid: 0,
            system_applications: vec!["/usr/local/share/applications".into(), PACKAGE_APPLICATIONS.into()],
            package_applications: PACKAGE_APPLICATIONS.into(),
            icons: IconFolders::for_person(person.dir.clone()),
            recipes: SHIPPED_RECIPES_DIR.into(),
            base_apps: BASE_APPS.into(),
            system: "/".into(),
            draw_budget: DRAW_BUDGET,
            late: &LATE,
            lstat,
            read: read_owned,
            draw: draw_icon,
        }
    }

    fn owners(&self) -> Owners {
        Owners {
            person: self.uid,
            system: self.system_uid,
        }
    }
}

/// The reply to `launcher_entries`: the person's entries the launcher would
/// list, each with its text and its full path; the IDs alone of those it
/// would not, which still take the place of a system entry of the same ID;
/// the icons the listed entries and the system's name, by the `Icon=` value
/// that names each; the apps of the catalog that are not installed, with their
/// icons; and the entries whose app Software can remove. `omitted` counts the
/// entries left out for the reply's bounds, and `deferred` the icons left to
/// draw for a later reply.
pub(super) fn reply(places: &Places, path: &str) -> Value {
    match entries(places, path) {
        Ok(entries) => Reply::Accepted(entries).to_value(),
        Err(error) => Reply::<LauncherEntries>::refused(error).to_value(),
    }
}

pub(super) fn watch(places: &Places, mut stream: UnixStream) {
    let (Ok(output), Ok(())) = (stream.try_clone(), stream.set_read_timeout(None)) else {
        return;
    };
    let mut feed = Feed(output);
    let system = places.system_applications.clone();
    let Ok(_watch) = LauncherEntriesWatcher::spawn_with(&places.home, system, &places.icons, move || {
        write_json_line(&mut feed.0, &Reply::Accepted(Done {})).is_ok()
    }) else {
        return;
    };
    let _ = stream.read(&mut [0]);
}

fn entries(places: &Places, path: &str) -> Result<LauncherEntries, serde_json::Error> {
    let mut budget = Budget(MAX_ENTRIES_REPLY_BYTES - 256);
    let mut omitted = 0;
    let mut entries = Vec::new();
    let mut listed = 0;
    let mut reads = 0;
    let mut names = Vec::new();
    let mut actions = BTreeSet::new();
    let mut installed = Installed::default();
    let locale = actions_apps::current_locale();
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
        if keys.is_an_app(path, places) {
            installed.add_persons(&id, &keys);
        }
        let shown = keys.listed(path, places);
        if !shown {
            installed.mask(&id);
        }
        if shown && listed == MAX_ENTRIES {
            omitted += 1;
            continue;
        }
        let icon = keys.icon.map(str::to_string);
        let entry = if shown {
            let file = places.home.join(APPLICATIONS).join(&id);
            PersonEntry::listed(id, file, text)
        } else {
            PersonEntry::unlisted(id)
        };
        if !budget.takes(length(&entry)?) {
            omitted += 1;
            continue;
        }
        if shown {
            listed += 1;
            names.extend(icon);
            actions.extend(actions_apps::action_icons(&entry.text, &locale));
        }
        entries.push(entry);
    }
    names.extend(system_icon_names(places, path, &mut actions, &mut installed));
    names.extend(actions);
    let mut offered = Vec::new();
    for (offer, file) in offers(places, &installed) {
        if budget.takes(length(&offer)?) {
            offered.push((offer, file));
        }
    }
    let mut can_go = Vec::new();
    for id in removable(places, &installed) {
        if budget.takes(length(&id)?) {
            can_go.push(id);
        }
    }
    let mut lookup = Lookup::new(places, MAX_ICON_LOOKUPS);
    let mut icons = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for name in names {
        if icons.len() == MAX_ICONS || !seen.insert(name.clone()) {
            continue;
        }
        let Some(rgba) = lookup.icon(&name) else {
            continue;
        };
        let icon = wire_icon(&rgba);
        if budget.takes(icon_length(&name, &icon)) {
            icons.insert(name, icon);
        }
    }
    let mut offers = Vec::new();
    for (mut offer, file) in offered {
        if let Some(file) = file {
            offers::draw(&mut offer, &file, &mut lookup, &mut budget, &mut icons);
        }
        offers.push(offer);
    }
    Ok(LauncherEntries {
        entries,
        icons,
        offers,
        removable: can_go,
        omitted,
        deferred: lookup.deferred,
    })
}

fn wire_icon(rgba: &[u8]) -> WireIcon {
    WireIcon {
        width: ICON_EDGE as usize,
        height: ICON_EDGE as usize,
        rgba: base64::engine::general_purpose::STANDARD.encode(rgba),
    }
}

fn length(value: &impl Serialize) -> Result<usize, serde_json::Error> {
    Ok(serde_json::to_string(value)?.len() + 1)
}

fn icon_length(name: &str, icon: &WireIcon) -> usize {
    const AROUND_THE_PIXELS: usize = r#"{"width":4294967295,"height":4294967295,"rgba":""}"#.len();
    AROUND_THE_PIXELS + icon.rgba.len() + name.len() * 6 + 4
}

struct Budget(usize);

impl Budget {
    fn takes(&mut self, length: usize) -> bool {
        let left = self.0.checked_sub(length);
        self.0 = left.unwrap_or(self.0);
        left.is_some()
    }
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
    /// Whether the entry is of an app that is there: an application that is
    /// not hidden, with a name and a way to start it, and its `TryExec`
    /// program on the person's `PATH`.
    fn is_an_app(&self, path: &str, places: &Places) -> bool {
        self.kind == Some("Application")
            && !self.hidden
            && self.name.is_some()
            && (self.exec.is_some() || self.dbus_activatable)
            && self.try_exec.is_none_or(|program| executable(program, path, places))
    }

    /// Whether the launcher would list the entry: one of an app that is
    /// there, not kept from display.
    fn listed(&self, path: &str, places: &Places) -> bool {
        !self.no_display && self.is_an_app(path, places)
    }
}

fn desktop_keys(text: &str) -> Keys<'_> {
    let mut keys = Keys::default();
    for (key, value) in actions_apps::main_group_pairs(text) {
        let value = Some(value).filter(|v| !v.is_empty());
        match key {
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

/// Whether `program` is an executable file, by its full path or on the
/// person's `PATH`, using the shared `TryExec` rule in `crowbar-actions`.
fn executable(program: &str, path: &str, places: &Places) -> bool {
    actions_apps::try_exec_runs_with_lstat(program, OsStr::new(path), Some(&places.home), places.lstat)
}

/// What a path is, following no link at its end.
fn lstat(path: &Path) -> io::Result<std::fs::Metadata> {
    std::fs::symlink_metadata(path)
}

/// Who may own a file that is read.
#[derive(Clone, Copy)]
pub(super) enum Owner {
    /// The system.
    System,
    /// Either the person (with the file's one link) or the system.
    Either,
}

/// Reads at most `max` bytes of a regular file the `owner` owns.
fn read_owned(mut file: File, owners: Owners, owner: Owner, max: u64) -> Result<Vec<u8>, String> {
    let info = file.metadata().map_err(|e| e.to_string())?;
    let persons = info.uid() == owners.person && info.nlink() == 1;
    let systems = info.uid() == owners.system;
    let owned = match owner {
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

/// The file names of the person's entries, sorted, using the shared
/// personal-directory selection rule in `crowbar-actions`. A folder that is
/// not there, or is not the person's own, holds none, and the system's icons
/// are still drawn.
fn person_entry_names(places: &Places) -> Vec<String> {
    actions_apps::read_personal_entry_names(&places.home, Path::new(APPLICATIONS), places.uid).unwrap_or_else(|error| {
        eprintln!("crowbar-launcher: The person's launcher entries cannot be read: {error}");
        Vec::new()
    })
}

/// The person's entry of this file name, if it is a regular file of theirs,
/// with one link, of at most 64 KiB of UTF-8, using the shared reader in
/// `crowbar-actions`.
fn person_entry(places: &Places, name: &str) -> Option<String> {
    actions_apps::read_personal_entry_text(&places.home, &Path::new(APPLICATIONS).join(name), places.uid)
}

/// The `Icon=` values the system's entries name, sorted, from the folders and
/// one level of folders beneath them, but for entries that are hidden or kept
/// from display, and their apps in `installed`. At most `MAX_ENTRY_READS`
/// entries are read.
fn system_icon_names(
    places: &Places,
    path: &str,
    actions: &mut BTreeSet<String>,
    installed: &mut Installed,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut files = Vec::new();
    let locale = actions_apps::current_locale();
    for folder in &places.system_applications {
        let mut queue = vec![(folder.clone(), 0)];
        while let Some((dir, depth)) = queue.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.take(MAX_LISTED).flatten() {
                let file = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() && depth == 0 => queue.push((file, 1)),
                    // Root's own folder: an entry may be a link to another of root's files.
                    Ok(kind)
                        if (kind.is_file() || kind.is_symlink() && file.is_file())
                            && file.extension().is_some_and(|e| e == "desktop") =>
                    {
                        let id = file.strip_prefix(folder).unwrap_or(&file).to_string_lossy();
                        files.push((id.replace('/', "-"), file));
                    }
                    _ => {}
                }
            }
        }
    }
    for (id, entry_file) in files.into_iter().take(MAX_ENTRY_READS) {
        let Ok((file, _)) = open_regular_nonblock(&entry_file, None) else {
            continue;
        };
        let Ok(data) = read_owned(file, places.owners(), Owner::System, MAX_ENTRY_BYTES) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&data) else {
            continue;
        };
        let keys = desktop_keys(text);
        if !keys.hidden && !keys.no_display {
            names.extend(keys.icon.map(str::to_owned));
            actions.extend(actions_apps::action_icons(text, &locale));
        }
        if keys.is_an_app(path, places) {
            installed.add_systems(id, &keys, entry_file.starts_with(&places.package_applications));
        }
    }
    names
}

#[cfg(test)]
mod desktop_keys_tests {
    use super::*;

    #[test]
    fn the_last_of_a_repeated_key_in_the_main_group_counts_and_an_empty_value_is_none() {
        let awkward_files = [
            (
                "a repeated key",
                "[Desktop Entry]\nExec=a %u\nExec=b\nName=One\nName=Two\n",
                Keys {
                    name: Some("Two"),
                    exec: Some("b"),
                    ..Keys::default()
                },
            ),
            (
                "keys before the group",
                "Name=Before\nExec=x %u\n[Desktop Entry]\nName=A\n",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            (
                "a second group",
                "[Desktop Entry]\nName=A\n[Desktop Action n]\nName=B\nExec=b %U\n",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            (
                "the group opened twice",
                "[Desktop Entry]\nName=A\n[Other]\nName=B\n[Desktop Entry]\nExec=c %u\n",
                Keys {
                    name: Some("A"),
                    exec: Some("c %u"),
                    ..Keys::default()
                },
            ),
            (
                "comments",
                "[Desktop Entry]\n#Name=No\n  # Exec=no %u\nName=A\n",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            (
                "blank lines",
                "\n\n[Desktop Entry]\n\n   \nName=A\n\n",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            (
                "lines that end in a carriage return",
                "[Desktop Entry]\r\nName=A\r\nExec=a %U\r\n",
                Keys {
                    name: Some("A"),
                    exec: Some("a %U"),
                    ..Keys::default()
                },
            ),
            (
                "space around the group, a key, and a value",
                "  [Desktop Entry]  \n\tName\t=\tA B\t\n Exec = a  %u \n",
                Keys {
                    name: Some("A B"),
                    exec: Some("a  %u"),
                    ..Keys::default()
                },
            ),
            (
                "a line with no equals sign",
                "[Desktop Entry]\nName\nExec=a\n",
                Keys {
                    exec: Some("a"),
                    ..Keys::default()
                },
            ),
            (
                "a bracket that is never closed",
                "[Desktop Entry]\nName=A\n[oops\nExec=a %u\n",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            (
                "an unclosed bracket that holds a key",
                "[Desktop Entry]\n[Exec=a %u\nName=A\n",
                Keys::default(),
            ),
            (
                "text after the group's name",
                "[Desktop Entry] again\nName=A\nExec=a %u\n",
                Keys::default(),
            ),
            (
                "empty values and an empty key",
                "[Desktop Entry]\nName=\nExec=\n=x\n",
                Keys::default(),
            ),
            (
                "a name in another language",
                "[Desktop Entry]\nName[fr]=Un\nName=A\nName[en_US]=B\n",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            (
                "an equals sign in a value",
                "[Desktop Entry]\nExec=env A=b app %u\n",
                Keys {
                    exec: Some("env A=b app %u"),
                    ..Keys::default()
                },
            ),
            (
                "a repeated key with space around it",
                "[Desktop Entry]\nDBusActivatable=false\nDBusActivatable = true \n",
                Keys {
                    dbus_activatable: true,
                    ..Keys::default()
                },
            ),
            (
                "no newline at the end",
                "[Desktop Entry]\nName=A",
                Keys {
                    name: Some("A"),
                    ..Keys::default()
                },
            ),
            ("an empty file", "", Keys::default()),
        ];
        for (class, text, keys) in awkward_files {
            assert_eq!(desktop_keys(text), keys, "{class}: {text:?}");
        }
        let long = "x".repeat(100_000);
        let text = format!("[Desktop Entry]\nName={long}\nExec=a %u\n");
        let keys = Keys {
            name: Some(&long),
            exec: Some("a %u"),
            ..Keys::default()
        };
        assert_eq!(desktop_keys(&text), keys);
    }
}

// SPDX-License-Identifier: MIT
//! Desktop-file discovery and ranking. Execution belongs to GIO, never a shell.
//!
//! The system's entries are read here. The person's, in a home the shell's
//! account cannot read, come from Base's launcher service with the icons
//! entries name, already drawn into pixels (ADR 0040), and take the place of
//! a system entry of the same ID.
use serde::Serialize;
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::events::{Event, Sender};
use crate::launcher_client::{LauncherClient, PersonEntry};

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub wm_class: String,
    pub keywords: String,
    /// What the entry's `Icon=` names, or nothing.
    pub icon_name: String,
}

impl AppEntry {
    /// The shell's own icon for one of Base's apps, which keeps it whatever
    /// its entry names, or none.
    pub fn builtin_icon(&self) -> Option<&'static str> {
        // By the exact IDs of Base's own entries, so no other app's entry
        // takes one of these by its name.
        Some(match self.id.as_str() {
            "com.crowbaros.StudioSettings.desktop" => "settings",
            "com.crowbaros.Files.desktop" => "files",
            "chromium.desktop" => "browser",
            "foot.desktop" | "footclient.desktop" | "foot-server.desktop" => "terminal",
            _ => return None,
        })
    }
    pub fn matches_class(&self, class: &str) -> bool {
        !class.is_empty()
            && ((!self.wm_class.is_empty() && self.wm_class.eq_ignore_ascii_case(class))
                || self
                    .id
                    .trim_end_matches(".desktop")
                    .eq_ignore_ascii_case(class)
                || (self.id.eq_ignore_ascii_case("chromium.desktop")
                    && class.eq_ignore_ascii_case("chromium-browser")))
    }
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

fn executable(value: &str) -> bool {
    let valid = |p: &Path| {
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if value.contains('/') {
        return valid(Path::new(value));
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|p| valid(&p.join(value)))
}

fn parse(id: String, path: PathBuf, text: &str, locale: &str) -> Option<AppEntry> {
    parse_with(id, path, text, locale, executable)
}

/// An entry, with `runs` saying whether its `TryExec` program is there.
fn parse_with(id: String, path: PathBuf, text: &str, locale: &str, runs: impl Fn(&str) -> bool) -> Option<AppEntry> {
    let mut main = false;
    let mut fields = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        if main && !line.starts_with('#') {
            if let Some((key, value)) = line.split_once('=') {
                fields.insert(key.trim(), value.trim());
            }
        }
    }
    let get = |key: &str| fields.get(key).copied().unwrap_or("");
    if get("Type") != "Application" || get("Hidden") == "true" || get("NoDisplay") == "true" {
        return None;
    }
    if !get("OnlyShowIn").is_empty() && !get("OnlyShowIn").split(';').any(|x| x == "Hyprland") {
        return None;
    }
    if get("NotShowIn").split(';').any(|x| x == "Hyprland") {
        return None;
    }
    if !get("TryExec").is_empty() && !runs(get("TryExec")) {
        return None;
    }
    if get("Exec").is_empty() && get("DBusActivatable") != "true" {
        return None;
    }
    let localized = |key: &str| {
        let lang = locale.split('_').next().unwrap_or(locale);
        [
            format!("{key}[{locale}]"),
            format!("{key}[{lang}]"),
            key.to_string(),
        ]
        .iter()
        .find_map(|key| fields.get(key.as_str()).map(|s| unescape(s)))
        .unwrap_or_default()
    };
    let name = localized("Name");
    if name.is_empty() {
        return None;
    }
    Some(AppEntry {
        id,
        path,
        name,
        description: localized("Comment"),
        wm_class: unescape(get("StartupWMClass")),
        keywords: localized("Keywords"),
        icon_name: get("Icon").to_string(),
    })
}

fn files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > 8 || out.len() > 10000 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            files(root, &p, depth + 1, out);
        } else if p.extension().is_some_and(|e| e == "desktop") {
            if let Ok(rel) = p.strip_prefix(root) {
                out.push((rel.to_string_lossy().replace('/', "-"), p));
            }
        }
    }
}

fn locale() -> String {
    let locale = env::var("LC_MESSAGES")
        .or_else(|_| env::var("LANG"))
        .unwrap_or_default();
    locale.split('.').next().unwrap_or("en_US").to_string()
}

pub fn discover() -> Vec<AppEntry> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    let mut roots = vec![data];
    roots.extend(
        env::split_paths(
            &env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
        )
        .filter(|p| p.is_absolute()),
    );
    let locale = locale();
    let mut apps = Vec::new();
    let mut seen = HashSet::new();
    for root in roots {
        let root = root.join("applications");
        let mut entries = Vec::new();
        files(&root, &root, 0, &mut entries);
        entries.sort();
        for (id, path) in entries {
            // A user Hidden=true entry also masks the system entry with this ID.
            if !seen.insert(id.clone()) {
                continue;
            }
            if !fs::metadata(&path).is_ok_and(|m| m.len() <= 65536) {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&path) {
                if let Some(app) = parse(id, path, &text, &locale) {
                    apps.push(app);
                }
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// The person's entries, then the system's whose ID none of the person's
/// has, by name. A person's entry the launcher service says is hidden still
/// hides the system's of its ID.
pub fn merge(person: &[PersonEntry], system: Vec<AppEntry>, locale: &str) -> Vec<AppEntry> {
    let ids: HashSet<&str> = person.iter().map(|e| e.id.as_str()).collect();
    let mut apps: Vec<AppEntry> = person
        .iter()
        .filter(|e| !e.hidden)
        // The launcher service looked for its `TryExec` program, as the person.
        .filter_map(|e| parse_with(e.id.clone(), e.path.clone(), &e.text, locale, |_| true))
        .chain(system.into_iter().filter(|a| !ids.contains(a.id.as_str())))
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// The launcher's entries and the icons they name, read away from the
/// interface.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub apps: Vec<AppEntry>,
    /// Each icon's straight RGBA pixels, by the `Icon=` value that names it.
    pub icons: HashMap<String, Arc<Vec<u8>>>,
}

/// Whether a read of the launcher's entries runs, and whether another was
/// asked for since it last began one.
#[derive(Debug, Default, PartialEq)]
struct Reads {
    reading: bool,
    again: bool,
}

impl Reads {
    /// A read is asked for. True if the caller is to start the reading
    /// thread; otherwise the thread that runs reads once more.
    fn ask(&mut self) -> bool {
        self.again = true;
        !std::mem::replace(&mut self.reading, true)
    }

    /// The reading thread, before each read: true to read, or false, and
    /// no read runs, when none was asked for since it last began one.
    fn next(&mut self) -> bool {
        if std::mem::take(&mut self.again) {
            return true;
        }
        self.reading = false;
        false
    }
}

/// The one state of the launcher's reads, behind one lock, so a read asked
/// for is never missed between them.
static READS: Mutex<Reads> = Mutex::new(Reads {
    reading: false,
    again: false,
});

fn reads() -> std::sync::MutexGuard<'static, Reads> {
    READS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads the system's entries and asks the launcher service for the
/// person's, on a thread of its own, and sends what it found as
/// `Event::Apps`. A call while a read runs has that thread read once more
/// when it is done, so what is sent last is never older than the last call.
/// When the launcher service cannot answer, nothing is sent, and the shell
/// keeps the list it has.
pub fn refresh(client: LauncherClient, tx: Sender) {
    if !reads().ask() {
        return;
    }
    /// Lets the next call read if the thread ends in a panic.
    struct Reading;
    impl Drop for Reading {
        fn drop(&mut self) {
            if std::thread::panicking() {
                *reads() = Reads::default();
            }
        }
    }
    std::thread::spawn(move || {
        let _reading = Reading;
        while reads().next() {
            let system = discover();
            let person = match client.launcher_entries() {
                Ok(person) => person,
                Err(error) => {
                    log::warn!("SHELL person-entries error={error}");
                    continue;
                }
            };
            let apps = merge(&person.entries, system, &locale());
            log::info!(
                "SHELL apps total={} person={} icons={}",
                apps.len(),
                person.entries.len(),
                person.icons.len()
            );
            let catalog = Catalog {
                apps,
                icons: person.icons,
            };
            if tx.send(Event::Apps(catalog)).is_err() {
                return;
            }
        }
    });
}

pub fn ranked(apps: &[AppEntry], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let terms: Vec<_> = q.split_whitespace().collect();
    let mut matches: Vec<_> = apps
        .iter()
        .enumerate()
        .filter_map(|(i, a)| {
            let name = a.name.to_lowercase();
            let hay = format!("{} {} {} {}", name, a.description, a.keywords, a.id).to_lowercase();
            if !terms.iter().all(|t| hay.contains(t)) {
                return None;
            }
            Some((
                if name == q {
                    0
                } else if name.starts_with(&q) {
                    1
                } else {
                    2
                },
                name,
                i,
            ))
        })
        .collect();
    matches.sort();
    matches.into_iter().map(|(_, _, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: &str = "[Desktop Entry]\nType=Application\nName=Studio Settings\nExec=studio\n";
    #[test]
    fn respects_visibility_and_sections() {
        for extra in [
            "Hidden=true",
            "NoDisplay=true",
            "OnlyShowIn=GNOME;",
            "NotShowIn=Hyprland;",
        ] {
            assert!(parse("a".into(), "a".into(), &format!("{BASE}{extra}\n"), "en_US").is_none());
        }
        let a = parse(
            "a".into(),
            "a".into(),
            &format!("{BASE}[Desktop Action Evil]\nName=Wrong\n"),
            "en_US",
        )
        .unwrap();
        assert_eq!(a.name, "Studio Settings");
    }
    #[test]
    fn localized_names_and_unicode_search() {
        let a = parse(
            "a".into(),
            "a".into(),
            &format!("{BASE}Name[fr]=Réglages\\sStudio\n"),
            "fr_CA",
        )
        .unwrap();
        assert_eq!(a.name, "Réglages Studio");
        assert_eq!(ranked(&[a], "réglages"), vec![0]);
    }
    #[test]
    fn prioritizes_names_and_matches_all_words() {
        let a = parse("a".into(), "a".into(), BASE, "en_US").unwrap();
        let mut b = a.clone();
        b.name = "Other".into();
        b.description = "studio settings".into();
        assert_eq!(ranked(&[b, a], "studio settings"), vec![1, 0]);
        assert!(ranked(&[], "missing").is_empty());
    }
    #[test]
    fn chromium_uses_browser_icon_and_matches_wayland_app_ids() {
        let entry = parse(
            "chromium.desktop".into(),
            "/usr/share/applications/chromium.desktop".into(),
            "[Desktop Entry]\nType=Application\nName=Chromium\nExec=chromium %U\nStartupWMClass=chromium\n",
            "en_US",
        )
        .unwrap();
        assert_eq!(entry.builtin_icon(), Some("browser"));
        assert!(entry.matches_class("chromium"));
        assert!(entry.matches_class("Chromium"));
        assert!(entry.matches_class("chromium-browser"));
        assert!(!entry.matches_class("foot"));
    }
    #[test]
    fn files_uses_files_icon_and_matches_wayland_app_id() {
        let entry = parse(
            "com.crowbaros.Files.desktop".into(),
            "/usr/share/applications/com.crowbaros.Files.desktop".into(),
            "[Desktop Entry]\nType=Application\nName=Files\nExec=crowbaros-files %u\nStartupWMClass=com.crowbaros.Files\n",
            "en_US",
        )
        .unwrap();
        assert_eq!(entry.builtin_icon(), Some("files"));
        assert!(entry.matches_class("com.crowbaros.Files"));
        assert!(!entry.matches_class("foot"));
    }

    fn person(id: &str, text: &str, hidden: bool) -> PersonEntry {
        PersonEntry {
            id: id.into(),
            path: format!("/home/alex/.local/share/applications/{id}").into(),
            text: text.into(),
            hidden,
        }
    }

    fn system(id: &str, name: &str) -> AppEntry {
        parse(
            id.into(),
            format!("/usr/share/applications/{id}").into(),
            &format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n"),
            "en_US",
        )
        .unwrap()
    }

    #[test]
    fn a_persons_entry_takes_the_place_of_the_systems_of_its_id() {
        let apps = merge(
            &[person(
                "mpv.desktop",
                "[Desktop Entry]\nType=Application\nName=My Player\nExec=mpv\nIcon=my-player\n",
                false,
            )],
            vec![system("mpv.desktop", "mpv"), system("foot.desktop", "Foot")],
            "en_US",
        );
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Foot", "My Player"]);
        let mine = &apps[1];
        assert_eq!(mine.path, Path::new("/home/alex/.local/share/applications/mpv.desktop"));
        assert_eq!(mine.icon_name, "my-player");
        assert_eq!(mine.builtin_icon(), None);
    }

    #[test]
    fn a_hidden_persons_entry_hides_the_systems_too() {
        // As the launcher service sends one it would not list: its ID alone.
        let hidden = PersonEntry {
            id: "foot.desktop".into(),
            hidden: true,
            ..Default::default()
        };
        // And one whose own text hides it.
        let own = person(
            "mpv.desktop",
            "[Desktop Entry]\nType=Application\nName=M\nExec=m\nHidden=true\n",
            false,
        );
        let apps = merge(
            &[hidden, own],
            vec![
                system("mpv.desktop", "mpv"),
                system("foot.desktop", "Foot"),
                system("a.desktop", "A"),
            ],
            "en_US",
        );
        let ids: Vec<_> = apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["a.desktop"]);
    }

    #[test]
    fn only_base_apps_by_their_exact_ids_keep_the_built_in_icons() {
        let entry = |id: &str| {
            parse(
                id.into(),
                format!("/home/alex/.local/share/applications/{id}").into(),
                "[Desktop Entry]\nType=Application\nName=App\nExec=app\nIcon=vendor-icon\n",
                "en_US",
            )
            .unwrap()
        };
        for (id, icon) in [
            ("com.crowbaros.StudioSettings.desktop", "settings"),
            ("com.crowbaros.Files.desktop", "files"),
            ("chromium.desktop", "browser"),
            ("foot.desktop", "terminal"),
            ("footclient.desktop", "terminal"),
        ] {
            assert_eq!(entry(id).builtin_icon(), Some(icon), "{id}");
        }
        // A vendor's entry whose ID holds one of those words draws its own icon.
        for id in [
            "org.example.browser.desktop",
            "org.example.chromium-tool.desktop",
            "org.example.StudioSettings.desktop",
            "org.example.football.desktop",
            "kitty.desktop",
        ] {
            let app = entry(id);
            assert_eq!(app.builtin_icon(), None, "{id}");
            assert_eq!(app.icon_name, "vendor-icon");
        }
    }

    #[test]
    fn an_entry_names_its_icon_and_base_apps_keep_their_own() {
        let entry = parse(
            "foot.desktop".into(),
            "/home/alex/.local/share/applications/foot.desktop".into(),
            "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\nIcon=foot\n[Desktop Action n]\nIcon=x\n",
            "en_US",
        )
        .unwrap();
        assert_eq!(entry.icon_name, "foot");
        assert_eq!(entry.builtin_icon(), Some("terminal"));
        assert_eq!(system("gimp.desktop", "GIMP").icon_name, "");
    }

    #[test]
    fn a_read_asked_for_while_one_runs_is_never_missed() {
        let mut reads = Reads::default();
        // The first call starts the thread, which reads.
        assert!(reads.ask());
        assert!(reads.next());
        // A call during that read starts no thread, and the thread reads again.
        assert!(!reads.ask());
        assert!(!reads.ask());
        assert!(reads.next());
        // With none asked for since, the thread stops, and no read runs.
        assert!(!reads.next());
        assert_eq!(reads, Reads::default());
        // The next call starts a thread again.
        assert!(reads.ask());
    }
}

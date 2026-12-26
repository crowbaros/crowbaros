// SPDX-License-Identifier: MIT
//! Desktop-file discovery. Execution belongs to GIO, never a shell.
//!
//! Desktop-entry parsing, discovery, and merging live in `crowbar-actions`
//! (`crowbar_actions::apps`) so the shell's launcher and `crowbar
//! apps list|start` agree on every entry. The system's entries are read here;
//! the person's, in a home the shell's account cannot read, come from Base's
//! launcher service with the icons entries name, already drawn into pixels, and take the place of a
//! system entry of the same ID.
use crowbar_actions::apps as actions_apps;
use crowbar_protocol::launcher::AppOffer;
use crowbar_ui::Icon;
use gpui::{App, Global};
use serde::Serialize;
use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::channel::Sender;
use crate::launcher_client::{LauncherClient, PersonEntry, Software, entries};

#[derive(Clone, Debug, Serialize, PartialEq)]
pub(crate) struct AppEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) path: PathBuf,
    pub(crate) wm_class: String,
    pub(crate) keywords: String,
    /// What the entry's `Icon=` names, or nothing.
    pub(crate) icon_name: String,
    pub(crate) actions: Vec<actions_apps::DesktopAction>,
}

impl From<actions_apps::DesktopEntry> for AppEntry {
    fn from(entry: actions_apps::DesktopEntry) -> Self {
        Self {
            id: entry.id,
            name: entry.name,
            description: entry.description,
            path: entry.path,
            wm_class: entry.wm_class,
            keywords: entry.keywords,
            icon_name: entry.icon_name,
            actions: entry.actions,
        }
    }
}

/// The app ID of a Google Chrome window that uses one of the Agent's
/// profiles, as Base's start program gives it. No launcher entry has it, so
/// the window is never taken for the person's Google Chrome.
pub(crate) const AGENT_CHROME: &str = "google-chrome-agent";

/// What the shell calls a window that no launcher entry names.
pub(crate) fn unlisted_name(class: &str) -> &str {
    match class.trim() {
        AGENT_CHROME => "Google Chrome for the Agent",
        class => class,
    }
}

/// The entry whose icon a window draws: its own app's, or Google Chrome's
/// for the Agent's.
pub(crate) fn icon_entry<'a>(apps: &'a [AppEntry], class: &str) -> Option<&'a AppEntry> {
    let class = if class == AGENT_CHROME { "google-chrome" } else { class };
    apps.iter().find(|app| app.matches_class(class))
}

pub(crate) fn project_icon(icon: &crowbar_protocol::lever::ProjectIcon) -> Icon {
    use crowbar_protocol::lever::ProjectIcon;
    match icon {
        ProjectIcon::Folder | ProjectIcon::Other(_) => Icon::Folder,
        ProjectIcon::Pencil => Icon::Pencil,
        ProjectIcon::Image => Icon::Image,
        ProjectIcon::Terminal => Icon::Terminal,
        ProjectIcon::File => Icon::File,
    }
}

pub(crate) fn symbol_named(icon: &str) -> Icon {
    match icon {
        actions_apps::WEBSITE_ICON => Icon::Browser,
        _ => Icon::Application,
    }
}

impl AppEntry {
    /// The shell's own icon for one of Base's apps, which keeps it whatever
    /// its entry names, or none.
    pub(crate) fn builtin_icon(&self) -> Option<Icon> {
        Icon::base_app(&self.id)
    }

    /// The symbol drawn when no picture stands for the app.
    pub(crate) fn symbol(&self) -> Icon {
        self.builtin_icon().unwrap_or_else(|| symbol_named(&self.icon_name))
    }

    pub(crate) fn is_of(&self, offer: &AppOffer) -> bool {
        self.id.strip_suffix(".desktop") == Some(offer.name.as_str())
            || self.name.to_lowercase() == offer.title.to_lowercase()
    }

    pub(crate) fn matches_class(&self, class: &str) -> bool {
        actions_apps::matches_app_id(&self.id, &self.wm_class, class)
    }
}

#[cfg(test)]
fn parse(id: String, path: PathBuf, text: &str, locale: &str) -> Option<AppEntry> {
    actions_apps::parse_desktop_entry(id, path, text, locale).map(AppEntry::from)
}

fn locale() -> String {
    actions_apps::current_locale()
}

/// The system's entries and this account's own. On Base the shell's account
/// has none, and the person's come from the launcher service ([`merge`]).
pub(crate) fn discover() -> Vec<AppEntry> {
    discover_in(
        actions_apps::personal_application_dir().as_deref(),
        &actions_apps::system_application_dirs(),
        &locale(),
    )
}

fn discover_in(personal: Option<&Path>, system: &[PathBuf], locale: &str) -> Vec<AppEntry> {
    actions_apps::discover_personal_and_system(personal, system, locale, actions_apps::is_executable)
        .into_iter()
        .map(AppEntry::from)
        .collect()
}

/// The person's entries, then the system's whose ID none of the person's
/// has, by name. A person's entry the launcher service says is hidden still
/// hides the system's of its ID.
pub(crate) fn merge(person: &[PersonEntry], system: Vec<AppEntry>, locale: &str) -> Vec<AppEntry> {
    let system_entries: Vec<actions_apps::DesktopEntry> = system
        .into_iter()
        .map(|a| actions_apps::DesktopEntry {
            id: a.id,
            name: a.name,
            description: a.description,
            path: a.path,
            wm_class: a.wm_class,
            keywords: a.keywords,
            icon_name: a.icon_name,
            mime_types: Vec::new(),
            takes_files: false,
            categories: Vec::new(),
            actions: a.actions,
        })
        .collect();
    actions_apps::merge_entries(person, system_entries, locale)
        .into_iter()
        .map(AppEntry::from)
        .collect()
}

/// The launcher's entries and the icons they name, read away from the
/// interface.
#[derive(Clone, Debug, Default)]
pub(crate) struct Catalog {
    pub(crate) apps: Vec<AppEntry>,
    pub(crate) software: Software,
    /// Each icon's straight RGBA pixels, by the `Icon=` value that names it.
    pub(crate) icons: HashMap<String, Arc<Vec<u8>>>,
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

const RETRY_AFTER: Duration = Duration::from_millis(500);
const RETRIES: usize = 5;

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Complete,
    Incomplete,
    Unwanted,
}

fn read_until_complete(reads: &Mutex<Reads>, pause: impl Fn(Duration), mut read: impl FnMut() -> Outcome) {
    let state = || reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut retries = RETRIES;
    while state().next() {
        match read() {
            Outcome::Complete => retries = RETRIES,
            Outcome::Incomplete if retries > 0 => {
                retries -= 1;
                pause(RETRY_AFTER);
                state().ask();
            }
            Outcome::Incomplete => {}
            Outcome::Unwanted => return,
        }
    }
}

/// The one state of the launcher's reads, behind one lock, so a read asked
/// for is never missed between them.
static READS: Mutex<Reads> = Mutex::new(Reads {
    reading: false,
    again: false,
});

fn reads() -> std::sync::MutexGuard<'static, Reads> {
    READS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Reads the system's entries and asks the launcher service for the
/// person's, on a thread of its own, and sends what it found. A call while a read runs has that thread read once more
/// when it is done, so what is sent last is never older than the last call.
/// When the launcher service cannot answer, nothing is sent, and the shell
/// keeps the list it has. It asks again a few times, and also while icons
/// are left to draw.
pub(crate) fn refresh(client: LauncherClient, tx: Sender<Catalog>) {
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
        read_until_complete(&READS, std::thread::sleep, || {
            let system = discover();
            let person = match client.launcher_entries() {
                Ok(person) => person,
                Err(error) => {
                    log::warn!("SHELL person-entries error={error}");
                    return if client.is_configured() {
                        Outcome::Incomplete
                    } else {
                        Outcome::Complete
                    };
                }
            };
            let apps = merge(&person.entries, system, &locale());
            log::info!(
                "SHELL apps total={} person={} icons={} offers={}",
                apps.len(),
                person.entries.len(),
                person.icons.len(),
                person.software.offers.len()
            );
            let catalog = Catalog {
                apps,
                software: person.software,
                icons: person.icons,
            };
            if tx.send(catalog).is_err() {
                Outcome::Unwanted
            } else if person.deferred > 0 {
                Outcome::Incomplete
            } else {
                Outcome::Complete
            }
        });
    });
}

struct Watch {
    _stop: UnixStream,
}

impl Global for Watch {}

pub(crate) fn follow(client: LauncherClient, tx: Sender<Catalog>, cx: &mut App) {
    refresh(client.clone(), tx.clone());
    if !client.is_configured() {
        return;
    }
    let reader = client.clone();
    match entries::subscribe(client, move || refresh(reader.clone(), tx.clone())) {
        Ok(stop) => cx.set_global(Watch { _stop: stop }),
        Err(error) => log::warn!("SHELL entries-watch error={error}"),
    }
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
            "NotShowIn=CrowbarOS;",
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
    fn localized_names() {
        let a = parse(
            "a".into(),
            "a".into(),
            &format!("{BASE}Name[fr]=Réglages\\sStudio\n"),
            "fr_CA",
        )
        .unwrap();
        assert_eq!(a.name, "Réglages Studio");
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
        assert_eq!(entry.builtin_icon(), Some(Icon::Browser));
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
        assert_eq!(entry.builtin_icon(), Some(Icon::Folder));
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
        // Mimics launcher IPC for masked entries: ID alone with hidden=true.
        let hidden = PersonEntry {
            id: "foot.desktop".into(),
            hidden: true,
            ..Default::default()
        };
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
        let written: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
            "../../../compositor/tests/fixtures/app-ids/window-icons.json"
        ))
        .unwrap();
        for (app_id, name) in written {
            let app = entry(&format!("{app_id}.desktop"));
            assert_eq!(app.builtin_icon().map(Icon::name), Some(name.as_str()), "{app_id}");
        }
        for id in [
            "org.example.browser.desktop",
            "org.example.chromium-tool.desktop",
            "org.example.StudioSettings.desktop",
            "com.crowbaros.Files-beta.desktop",
            "org.example.Files.desktop",
            "com.crowbaros.Monitor.desktop.desktop",
            "com.crowbaros.Calculator.desktop",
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
        assert_eq!(entry.builtin_icon(), Some(Icon::Terminal));
        let gimp = system("gimp.desktop", "GIMP");
        assert_eq!((gimp.icon_name.as_str(), gimp.symbol()), ("", Icon::Application));
        let website = AppEntry {
            icon_name: actions_apps::WEBSITE_ICON.into(),
            ..gimp
        };
        assert_eq!((website.builtin_icon(), website.symbol()), (None, Icon::Browser));
    }

    #[test]
    fn a_read_asked_for_while_one_runs_is_never_missed() {
        let mut reads = Reads::default();
        assert!(reads.ask());
        assert!(reads.next());
        assert!(!reads.ask());
        assert!(!reads.ask());
        assert!(reads.next());
        assert!(!reads.next());
        assert_eq!(reads, Reads::default());
        assert!(reads.ask());
    }

    #[test]
    fn a_read_that_misses_something_is_repeated_a_few_times() {
        for missing in [0, 1, RETRIES, RETRIES + 1, usize::MAX] {
            let reads = Mutex::new(Reads::default());
            assert!(reads.lock().unwrap().ask());
            let pauses = std::cell::Cell::new(0);
            let mut count = 0;
            read_until_complete(
                &reads,
                |_| pauses.set(pauses.get() + 1),
                || {
                    count += 1;
                    if count <= missing {
                        Outcome::Incomplete
                    } else {
                        Outcome::Complete
                    }
                },
            );
            assert_eq!(count, 1 + missing.min(RETRIES));
            assert_eq!(pauses.get(), count - 1);
            assert_eq!(*reads.lock().unwrap(), Reads::default());
        }
    }

    #[test]
    fn with_no_launcher_service_the_accounts_own_entries_are_read_and_take_the_systems_place() {
        let root = PathBuf::from("/tmp").join(format!("cb-shell-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let own = root.join("home/.local/share/applications");
        let system = root.join("system/applications");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&system).unwrap();
        let entry = |name: &str| format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n");
        std::fs::write(system.join("foot.desktop"), entry("System Foot")).unwrap();
        std::fs::write(system.join("masked.desktop"), entry("Masked")).unwrap();
        std::fs::write(own.join("foot.desktop"), entry("My Foot")).unwrap();
        std::fs::write(own.join("mine.desktop"), entry("Mine")).unwrap();
        std::fs::write(own.join("masked.desktop"), entry("Masked") + "Hidden=true\n").unwrap();

        let apps = discover_in(Some(&own), std::slice::from_ref(&system), "en_US");
        let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Mine", "My Foot"]);
        assert_eq!(apps[1].path, own.join("foot.desktop"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shell_merge_matches_crowbar_actions_catalog_on_shared_fixtures() {
        use std::ffi::OsStr;
        use std::os::unix::fs::PermissionsExt;

        let root = PathBuf::from("/tmp").join(format!("cb-shell-parity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let personal = home.join(".local/share/applications");
        let bin = home.join(".local/bin");
        let system_dir = root.join("system/applications");
        std::fs::create_dir_all(&personal).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&system_dir).unwrap();

        let tool = bin.join("my-tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

        for (id, body) in [
            (
                "foot.desktop",
                "[Desktop Entry]\nType=Application\nName=System Foot\nExec=foot\n",
            ),
            (
                "editor.desktop",
                "[Desktop Entry]\nType=Application\nName=System Editor\nExec=editor %F\n",
            ),
            (
                "masked.desktop",
                "[Desktop Entry]\nType=Application\nName=System Masked\nExec=masked\n",
            ),
            (
                "nodisp.desktop",
                "[Desktop Entry]\nType=Application\nName=System NoDisp\nExec=nodisp\n",
            ),
            (
                "system-only.desktop",
                "[Desktop Entry]\nType=Application\nName=System Only\nExec=sys\n",
            ),
        ] {
            std::fs::write(system_dir.join(id), body).unwrap();
        }

        let outside = root.join("outside.desktop");
        std::fs::write(
            &outside,
            "[Desktop Entry]\nType=Application\nName=Symlink Foot\nExec=fake\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, personal.join("foot.desktop")).unwrap();

        std::fs::write(
            personal.join("editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=Personal Editor\nExec=my-editor %F\nActions=new;\n[Desktop Action new]\nName=New\nName[en]=New window\nExec=my-editor --new\n",
        )
        .unwrap();
        std::fs::write(
            personal.join("masked.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=masked\nHidden=true\n",
        )
        .unwrap();
        std::fs::write(
            personal.join("nodisp.desktop"),
            "[Desktop Entry]\nType=Application\nName=NoDisp\nExec=nodisp\nNoDisplay=true\n",
        )
        .unwrap();
        std::fs::write(
            personal.join("tool-ok.desktop"),
            "[Desktop Entry]\nType=Application\nName=Local Tool\nExec=my-tool\nTryExec=my-tool\n",
        )
        .unwrap();
        std::fs::write(
            personal.join("tool-missing.desktop"),
            "[Desktop Entry]\nType=Application\nName=Missing Tool\nExec=missing\nTryExec=no-such-tool\n",
        )
        .unwrap();

        let path = format!("{}:/usr/bin", bin.display());
        let try_exec = |p: &str| actions_apps::try_exec_runs(p, OsStr::new(&path), Some(&home));
        let uid = crowbar_ipc::peer::current_euid();

        let shell_system: Vec<AppEntry> =
            actions_apps::discover_system_in(std::slice::from_ref(&system_dir), "en_US", try_exec)
                .into_iter()
                .map(AppEntry::from)
                .collect();
        let person_entries: Vec<PersonEntry> = actions_apps::read_personal_entries_in(
            &home,
            Path::new(".local/share/applications"),
            uid,
            "en_US",
            try_exec,
        );
        let shell_apps = merge(&person_entries, shell_system, "en_US");

        let cli_apps = actions_apps::discover_personal_and_system(
            Some(&personal),
            std::slice::from_ref(&system_dir),
            "en_US",
            try_exec,
        );

        let shell_proj: Vec<_> = shell_apps
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str(), a.path.as_path(), &a.actions))
            .collect();
        let cli_proj: Vec<_> = cli_apps
            .iter()
            .map(|a| (a.id.as_str(), a.name.as_str(), a.path.as_path(), &a.actions))
            .collect();
        assert_eq!(shell_proj, cli_proj);
        assert_eq!(shell_apps[1].actions[0].name, "New window");
        assert_eq!(
            shell_apps.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            [
                "tool-ok.desktop",
                "editor.desktop",
                "foot.desktop",
                "system-only.desktop"
            ]
        );
        assert_eq!(
            shell_apps.iter().find(|a| a.id == "foot.desktop").unwrap().path,
            system_dir.join("foot.desktop")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

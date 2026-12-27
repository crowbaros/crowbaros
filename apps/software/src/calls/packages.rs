// SPDX-License-Identifier: MIT
//! What is known of Void's packages, installed or not.

use super::database::{self, Kept};
use super::{Said, in_words};
use crate::model::item::{AppItem, IconRef, ItemId, Picture, State, Symbol};
use crate::model::links::OWNER_IS_UNKNOWN;
use crate::model::page::PackageDetails;
use crate::model::shelf::{InstalledPackages, Loaded, Reading, VoidRow};
use crate::model::system::{self, InstalledPackage, SystemRow, Why};
use crowbar_actions::apps::{self, DesktopEntry};
use crowbar_actions::error::{ActionError, ErrorKind};
use crowbar_actions::software::{self, InventoryPackage, PackageState, PendingPackage, SoftwareSearchHit};
use crowbar_actions::vendor_apps::catalog::void_apps::{self, PackagedApp, VoidApps};
use crowbar_actions::watch::{FileWatcher, WatchHandle};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const CANNOT_LIST: &str = "The installed packages can't be read right now.";
const CANNOT_SEARCH: &str = "Void's packages can't be searched right now.";
const CANNOT_SHOW: &str = "This package can't be looked up right now.";
const ENTRIES: &str = "/usr/share/applications/";

fn log(what: &str, why: &dyn std::fmt::Display) -> String {
    eprintln!("crowbaros-software: {what} {why}");
    what.to_owned()
}

pub(super) fn installed() -> Said<InstalledPackages> {
    let read = || -> Result<InstalledPackages, ActionError> {
        let there = software::inventory()?;
        let base = software::base_packages()?;
        let database = Path::new(software::PACKAGE_DATABASE);
        let kept = read_list(database).and_then(|text| database::packages(&text));
        let mut kept = kept.map_err(|why| ActionError::corrupt_state(format!("{}: {why}", database.display())))?;
        let in_use = crowbar_vendor_apps::packages_in_use()?;
        let joined = there.into_iter().map(|package| {
            let kept = kept.remove(&package.name).unwrap_or_default();
            joined(package, kept)
        });
        let rows = system::rows(joined.collect(), &base, &in_use);
        let names = void_apps::shipped();
        Ok(InstalledPackages {
            apps: added_apps(&rows, &names, database),
            named: named(&rows, &names),
            rows,
        })
    };
    read().map_err(|error| log(CANNOT_LIST, &error))
}

fn read_list(file: &Path) -> Result<String, String> {
    fs::read_to_string(file).map_err(|error| error.to_string())
}

fn joined(package: InventoryPackage, kept: Kept) -> InstalledPackage {
    InstalledPackage {
        name: package.name,
        version: package.version,
        line: package.description,
        by_hand: package.manual,
        unfinished: match package.state {
            PackageState::Installed => None,
            PackageState::Unconfigured => Some("Not set up"),
            PackageState::HalfRemoved => Some("Half removed"),
            PackageState::Unknown => Some("In an unknown state"),
        },
        bytes: kept.bytes,
        needs: kept.needs,
        provides: kept.provides,
    }
}

fn named(rows: &[SystemRow], names: &VoidApps) -> HashMap<String, VoidRow> {
    let rows = rows.iter().map(|row| as_in_void(row, names.known_by(&row.name)));
    let with_apps = rows.filter(VoidRow::has_apps);
    with_apps.map(|row| (row.name.clone(), row)).collect()
}

fn as_in_void(row: &SystemRow, (known, others): (Option<&PackagedApp>, &[PackagedApp])) -> VoidRow {
    let others = others.iter().map(|app| app.name.clone()).collect();
    VoidRow::new(row.name.clone(), row.version.clone(), row.line.clone())
        .with_apps(known.cloned().map(Box::new), others)
}

fn added_apps(rows: &[SystemRow], names: &VoidApps, database: &Path) -> Vec<AppItem> {
    let mut added = rows.iter().filter(|row| row.why == Why::Added).peekable();
    if added.peek().is_none() {
        return Vec::new();
    }
    let entries = entries();
    let app = |row: &SystemRow| {
        let own = own_entries(&row.name, database);
        added_app(row, names.known_by(&row.name), &own, &entries)
    };
    added.filter_map(app).collect()
}

fn own_entries(package: &str, database: &Path) -> Vec<String> {
    let list = read_list(&database.with_file_name(format!(".{package}-files.plist")));
    let files = list
        .and_then(|list| database::files_in(ENTRIES, &list))
        .unwrap_or_default();
    let ids = files.into_iter().map(|file| file.replace('/', "-"));
    ids.filter(|id| id.ends_with(".desktop")).collect()
}

fn entries() -> HashMap<String, DesktopEntry> {
    let entries = apps::discover_personal_and_system(
        apps::personal_application_dir().as_deref(),
        &apps::system_application_dirs(),
        &apps::current_locale(),
        apps::is_executable,
    );
    entries.into_iter().map(|entry| (entry.id.clone(), entry)).collect()
}

fn entry_of<'a>(
    package: &str,
    own: &[String],
    others: &[PackagedApp],
    entries: &'a HashMap<String, DesktopEntry>,
) -> Option<&'a DesktopEntry> {
    let has_another_name = |entry: &&DesktopEntry| !entry.id.trim_end_matches(".desktop").eq_ignore_ascii_case(package);
    let is_of_another = |id: &&String| others.iter().any(|app| app.entry == **id);
    let own = own.iter().filter(|id| !is_of_another(id));
    own.filter_map(|id| entries.get(id))
        .min_by_key(|entry| (has_another_name(entry), entry.id.len(), &entry.id))
}

fn added_app(
    row: &SystemRow,
    (known, others): (Option<&PackagedApp>, &[PackagedApp]),
    own: &[String],
    entries: &HashMap<String, DesktopEntry>,
) -> Option<AppItem> {
    if own.is_empty() {
        return None;
    }
    let of_void = as_in_void(row, (known, others));
    let package = AppItem {
        words: vec![row.name.to_lowercase()],
        state: State::Installed,
        bytes: row.bytes,
        ..of_void.item()
    };
    let entry = match known.filter(|app| own.contains(&app.entry)) {
        Some(app) => entries.get(&app.entry),
        None if package.is_technical() && of_void.has_apps() => None,
        None => entry_of(&row.name, own, others, entries),
    };
    let Some(entry) = entry else {
        return of_void.has_apps().then_some(package);
    };
    Some(AppItem {
        name: entry.name.clone(),
        icon: IconRef {
            picture: Some(Picture::Entry(entry.id.clone())),
            or_else: package.icon.picture.clone(),
            symbol: Symbol::App,
        },
        opens: Some(entry.id.clone()),
        ..package
    })
}

pub(super) fn all_of_void() -> Reading {
    let found = match software::search("", None) {
        Ok(found) => found,
        Err(error) => return Reading::Void(Loaded::Failed(log(CANNOT_SEARCH, &error))),
    };
    let rows = found.packages.into_iter().map(row).collect();
    if found.incomplete {
        Reading::PartialVoid(rows)
    } else {
        Reading::Void(Loaded::Ready(rows))
    }
}

fn row(hit: SoftwareSearchHit) -> VoidRow {
    VoidRow::new(hit.name, hit.version, hit.description).with_apps(hit.app, hit.other_apps)
}

/// What the package's page says. What an install would bring in takes a dry
/// run of XBPS's, which `with_plan` asks for.
pub(super) fn show(name: &str, with_plan: bool) -> Said<PackageDetails> {
    let package = software::show(name).map_err(|error| match error.kind {
        ErrorKind::InvalidInput => in_words(&error, CANNOT_SHOW),
        _ => log(CANNOT_SHOW, &error),
    })?;
    let plan = if with_plan && !package.installed {
        let plan = software::pending_install(std::slice::from_ref(&package.name));
        plan.map_err(|error| log("What it adds isn't known:", &error)).ok()
    } else {
        None
    };
    let (download, also) = plan.map_or((None, Vec::new()), |plan| brings_in(&package.name, &plan));
    let apps: Vec<&PackagedApp> = package.app.as_deref().into_iter().chain(&package.other_apps).collect();
    let opens = if package.installed && !apps.is_empty() {
        let own = own_entries(&package.name, Path::new(software::PACKAGE_DATABASE));
        there(&apps, &own, &entries())
    } else {
        Vec::new()
    };
    Ok(PackageDetails {
        package,
        download,
        also,
        opens,
    })
}

fn there(apps: &[&PackagedApp], own: &[String], entries: &HashMap<String, DesktopEntry>) -> Vec<String> {
    let ids = apps.iter().map(|app| &app.entry);
    ids.filter(|id| own.contains(id) && entries.contains_key(*id))
        .cloned()
        .collect()
}

fn brings_in(name: &str, plan: &[PendingPackage]) -> (Option<u64>, Vec<String>) {
    let others = plan
        .iter()
        .filter(|package| package.name != name && package.from.is_none());
    (
        Some(plan.iter().map(|package| package.download).fold(0, u64::saturating_add)),
        others.map(|package| package.name.clone()).collect(),
    )
}

/// The package that brought the launcher entry of this ID.
pub(super) fn owner_of_entry(id: &str) -> Said<Option<ItemId>> {
    let personal = apps::personal_application_dir();
    let is_the_systems = |file: &Path| personal.as_ref().is_none_or(|folder| !file.starts_with(folder));
    let files = apps::entry_files(id).into_iter().map(|(file, _)| file);
    let Some(file) = files.into_iter().find(|file| is_the_systems(file)) else {
        return Ok(None);
    };
    let owner = software::owner_of(&file).map_err(|error| log(OWNER_IS_UNKNOWN, &error))?;
    Ok(owner.map(ItemId::Package))
}

pub(super) fn watch(on_change: impl FnMut() -> bool + Send + 'static) -> Result<WatchHandle, ActionError> {
    FileWatcher::spawn(software::PACKAGE_DATABASE.into(), on_change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn entry(id: &str) -> (String, DesktopEntry) {
        let text = format!("[Desktop Entry]\nType=Application\nName={id}\nExec=x\nIcon={id}\n");
        let entry = apps::parse_desktop_entry(id.into(), id.into(), &text, "en_US").unwrap();
        (id.into(), entry)
    }

    #[test]
    fn a_package_with_several_entries_is_the_app_named_for_it_else_the_plainest() {
        let entries = HashMap::from(
            [
                "gimp.desktop",
                "gimp-3.desktop",
                "kde4-old.desktop",
                "org.kde.krita.desktop",
            ]
            .map(entry),
        );
        let chosen = |package: &str, files: &[&str]| {
            let own: Vec<String> = files.iter().map(|file| (*file).to_owned()).collect();
            entry_of(package, &own, &[], &entries).map(|entry| entry.id.as_str())
        };
        assert_eq!(
            chosen("gimp", &["gimp-3.desktop", "gimp.desktop"]),
            Some("gimp.desktop")
        );
        assert_eq!(
            chosen("krita", &["org.kde.krita.desktop", "kde4-old.desktop"]),
            Some("kde4-old.desktop")
        );
        assert_eq!(chosen("mesa", &["hidden.desktop"]), None);
        assert_eq!(chosen("mesa", &[]), None);
    }

    fn packaged(entry: &str, name: &str) -> PackagedApp {
        PackagedApp {
            entry: entry.into(),
            name: name.into(),
            line: "What the app is".into(),
            categories: Vec::new(),
            icon: None,
        }
    }

    fn calibre() -> SystemRow {
        SystemRow {
            name: "calibre".into(),
            version: "9.14.0_2".into(),
            line: "Ebook management application".into(),
            why: Why::Added,
            needed_by: Vec::new(),
            unfinished: None,
            bytes: Some(3),
        }
    }

    #[test]
    fn what_the_person_added_is_known_by_the_same_app_as_in_void_and_by_void_s_line() {
        let entries = HashMap::from(["edit.desktop", "calibre-gui.desktop", "cube.desktop"].map(entry));
        let row = calibre();
        let own = ["edit.desktop", "calibre-gui.desktop"].map(String::from);
        let (known, other) = (
            packaged("calibre-gui.desktop", "Calibre"),
            packaged("edit.desktop", "Editor"),
        );
        let added = |known, others: &[PackagedApp]| added_app(&row, (known, others), &own, &entries).unwrap();

        let calibre = added(Some(&known), std::slice::from_ref(&other));
        assert_eq!(calibre.opens.as_deref(), Some("calibre-gui.desktop"));
        assert_eq!(
            (calibre.package(), calibre.line.as_str()),
            (Some("calibre"), "Ebook management application")
        );
        let collection = added(None, &[known.clone(), other.clone()]);
        assert_eq!((collection.name.as_str(), &collection.opens), ("calibre", &None));
        assert!(collection.is_technical());
        let newer_than_the_names = added(None, &[]);
        assert_eq!(newer_than_the_names.opens.as_deref(), Some("edit.desktop"));
        assert_eq!(added_app(&row, (None, &[]), &[], &entries), None);
    }

    #[test]
    fn a_package_whose_own_entry_is_hidden_keeps_its_name_and_never_opens_another_app_of_it() {
        let row = calibre();
        let icon = PathBuf::from("/icons/calibre.png");
        let known = PackagedApp {
            icon: Some(icon.clone()),
            ..packaged("calibre-gui.desktop", "Calibre")
        };
        let other = packaged("edit.desktop", "Editor");
        let added = |own: &[&str], there: &[&str]| {
            let own: Vec<String> = own.iter().map(|id| (*id).into()).collect();
            let entries = there.iter().map(|id| entry(id)).collect();
            let others = std::slice::from_ref(&other);
            let app = added_app(&row, (Some(&known), others), &own, &entries).unwrap();
            (app.name, app.icon.picture, app.opens, app.icon.or_else)
        };
        let shipped = Some(Picture::File {
            path: icon,
            plate: false,
        });
        let (own, new) = (["calibre-gui.desktop", "edit.desktop"], "org.calibre.desktop");
        assert_eq!(
            added(&own, &["edit.desktop"]),
            ("Calibre".into(), shipped.clone(), None, None)
        );
        assert_eq!(added(&own, &[]), ("Calibre".into(), shipped.clone(), None, None));
        let id = own[0].to_owned();
        assert_eq!(
            added(&own, &own),
            (id.clone(), Some(Picture::Entry(id.clone())), Some(id), shipped.clone())
        );
        assert_eq!(
            added(&["edit.desktop"], &own),
            ("Calibre".into(), shipped, None, None),
            "an entry of that ID which the package did not bring"
        );
        let renamed = added(&["edit.desktop", new], &["edit.desktop", new]);
        assert_eq!((renamed.0.as_str(), renamed.2.as_deref()), (new, Some(new)));
    }

    #[test]
    fn each_installed_package_with_an_app_is_known_by_it_whatever_brought_it() {
        let folder = tempfile::tempdir().unwrap();
        let list = r#"{"schema": 1, "apps": [{"package": "calibre", "entry": "calibre-gui.desktop",
            "name": "Calibre", "line": "", "categories": [], "icon": "calibre.png"}]}"#;
        fs::write(folder.path().join("apps.json"), list).unwrap();
        let rows = [Why::PartOfCrowbar, Why::NeededByOthers, Why::Added].map(|why| SystemRow { why, ..calibre() });
        let mesa = SystemRow {
            name: "mesa".into(),
            ..calibre()
        };
        for row in rows {
            let named = named(&[mesa.clone(), row], &void_apps::read(folder.path()));
            assert_eq!(named.keys().collect::<Vec<_>>(), ["calibre"]);
            let item = named["calibre"].item();
            assert_eq!((item.name.as_str(), item.package()), ("Calibre", Some("calibre")));
            assert!(item.icon.picture.is_some());
        }
    }

    #[test]
    fn the_entries_of_a_package_are_those_its_own_list_of_files_has() {
        let folder = tempfile::tempdir().unwrap();
        let file = |path: &str| format!("<dict><key>file</key><string>{path}</string></dict>");
        let files = [
            "/usr/bin/foo",
            "/usr/share/applications/foo.desktop",
            "/usr/share/applications/kde4/old.desktop",
            "/usr/share/applications/mimeinfo.cache",
        ]
        .map(file);
        let list = format!(
            "<plist><dict><key>files</key><array>{}</array><key>links</key><array><dict>
                <key>file</key><string>/usr/share/applications/writer.desktop</string>
                <key>target</key><string>/usr/lib/office/writer.desktop</string></dict></array></dict></plist>",
            files.concat()
        );
        fs::write(folder.path().join(".foo-files.plist"), list).unwrap();
        let database = folder.path().join("pkgdb-0.38.plist");
        let own = own_entries("foo", &database);
        assert_eq!(own, ["foo.desktop", "kde4-old.desktop", "writer.desktop"]);
        assert_eq!(own_entries("unread", &database), Vec::<String>::new());
    }

    #[test]
    fn only_an_app_whose_entry_the_package_brought_and_that_is_there_can_be_opened() {
        let entries = HashMap::from(["puzzles-cube.desktop", "another.desktop"].map(entry));
        let apps = [
            packaged("puzzles-cube.desktop", "Cube"),
            packaged("puzzles-gone.desktop", "Gone"),
            packaged("another.desktop", "Moved to another package"),
        ];
        let apps: Vec<&PackagedApp> = apps.iter().collect();
        let own = ["puzzles-cube.desktop", "puzzles-gone.desktop"].map(String::from);
        assert_eq!(there(&apps, &own, &entries), ["puzzles-cube.desktop"]);
        assert_eq!(there(&apps, &[], &entries), Vec::<String>::new());
    }

    #[test]
    fn a_match_of_a_search_keeps_its_app_and_the_names_of_the_others() {
        let hit = SoftwareSearchHit {
            name: "calibre".into(),
            version: "9.14.0_2".into(),
            description: "Ebook management application".into(),
            installed: false,
            installed_version: None,
            app: Some(Box::new(packaged("calibre-gui.desktop", "Calibre"))),
            other_apps: vec!["E-book viewer".into()],
        };
        let row = row(hit);
        assert_eq!(row.item().full_name(), "Calibre (calibre)");
        assert_eq!(
            row.line_with_apps("calibre"),
            "Ebook management application · With E-book viewer"
        );
    }

    #[test]
    fn a_plan_is_the_whole_download_and_what_it_adds_besides_the_package() {
        let package = |name: &str, from: Option<&str>, download| PendingPackage {
            name: name.into(),
            action: "install".into(),
            from: from.map(str::to_owned),
            to: Some("2_1".into()),
            download,
            size: 1,
        };
        let plan = [
            package("lib", None, 3),
            package("krita", None, 40),
            package("old", Some("1_1"), 5),
        ];
        assert_eq!(brings_in("krita", &plan), (Some(48), vec!["lib".into()]));
    }
}

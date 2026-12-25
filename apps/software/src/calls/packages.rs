// SPDX-License-Identifier: MIT
//! What is known of Void's packages, installed or not.

use super::database::{self, Kept};
use super::{Said, in_words};
use crate::model::item::{AppItem, From, IconRef, ItemId, Mine, Picture, State, Symbol};
use crate::model::links::OWNER_IS_UNKNOWN;
use crate::model::page::PackageDetails;
use crate::model::shelf::{InstalledPackages, VoidRow};
use crate::model::system::{self, InstalledPackage, SystemRow, Why};
use crowbar_actions::apps::{self, DesktopEntry};
use crowbar_actions::error::{ActionError, ErrorKind};
use crowbar_actions::software::{self, InventoryPackage, PackageState, PendingPackage};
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
        Ok(InstalledPackages {
            apps: added_apps(&rows, database),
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

fn added_apps(rows: &[SystemRow], database: &Path) -> Vec<AppItem> {
    let mut added = rows.iter().filter(|row| row.why == Why::Added).peekable();
    if added.peek().is_none() {
        return Vec::new();
    }
    let entries: HashMap<String, DesktopEntry> = apps::discover_personal_and_system(
        apps::personal_application_dir().as_deref(),
        &apps::system_application_dirs(),
        &apps::current_locale(),
        apps::is_executable,
    )
    .into_iter()
    .map(|entry| (entry.id.clone(), entry))
    .collect();
    let app = |row: &SystemRow| {
        let list = database.with_file_name(format!(".{}-files.plist", row.name));
        let files = database::files_in(ENTRIES, &read_list(&list).ok()?).ok()?;
        Some(added_app(row, entry_of(&row.name, files, &entries)?))
    };
    added.filter_map(app).collect()
}

fn entry_of<'a>(
    package: &str,
    files: Vec<String>,
    entries: &'a HashMap<String, DesktopEntry>,
) -> Option<&'a DesktopEntry> {
    let has_another_name = |entry: &&DesktopEntry| !entry.id.trim_end_matches(".desktop").eq_ignore_ascii_case(package);
    let listed = files
        .into_iter()
        .filter_map(|file| entries.get(&file.replace('/', "-")));
    listed.min_by_key(|entry| (has_another_name(entry), entry.id.len(), &entry.id))
}

fn added_app(row: &SystemRow, entry: &DesktopEntry) -> AppItem {
    let line = Some(entry.description.clone()).filter(|line| !line.is_empty());
    AppItem {
        id: ItemId::Package(row.name.clone()),
        name: entry.name.clone(),
        line: line.unwrap_or_else(|| row.line.clone()),
        from: From::Void,
        group: None,
        words: vec![row.name.to_lowercase()],
        icon: IconRef {
            picture: Some(Picture::Entry(entry.id.clone())),
            symbol: Symbol::App,
        },
        mine: Mine::No,
        state: State::Installed,
        needed_by: Vec::new(),
        version: Some(row.version.clone()),
        bytes: row.bytes,
        opens: Some(entry.id.clone()),
        revision: None,
        packages: Vec::new(),
    }
}

pub(super) fn all_of_void() -> Said<Vec<VoidRow>> {
    let found = software::search("", None).map_err(|error| log(CANNOT_SEARCH, &error))?;
    let row = |hit: software::SoftwareSearchHit| VoidRow::new(hit.name, hit.version, hit.description);
    Ok(found.packages.into_iter().map(row).collect())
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
    Ok(PackageDetails {
        package,
        download,
        also,
    })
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
            let files = files.iter().map(|file| (*file).to_owned()).collect();
            entry_of(package, files, &entries).map(|entry| entry.id.as_str())
        };
        assert_eq!(
            chosen("gimp", &["gimp-3.desktop", "gimp.desktop"]),
            Some("gimp.desktop")
        );
        assert_eq!(
            chosen("krita", &["org.kde.krita.desktop", "kde4/old.desktop"]),
            Some("kde4-old.desktop")
        );
        assert_eq!(chosen("mesa", &["hidden.desktop"]), None);
        assert_eq!(chosen("mesa", &[]), None);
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

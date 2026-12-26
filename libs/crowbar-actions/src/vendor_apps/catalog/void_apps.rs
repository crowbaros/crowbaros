//! The names, icons and categories of the apps in Void's packages, from the
//! files Base ships. Void's own index has only a package's name and one line.

#[cfg(test)]
mod tests;

use crate::apps::valid_id;
use crowbar_ipc::root_helper::{is_valid_xbps_package_name, misleads};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Where Base keeps `apps.json` and the icons it names.
pub const VOID_APPS: &str = "/usr/share/crowbaros/void-apps";

const LIST: &str = "apps.json";
const ICONS: &str = "icons";
const SCHEMA: u32 = 1;
const MOST_BYTES: u64 = 1 << 20;
const MOST_NAME: usize = 60;
const MOST_LINE: usize = 120;

/// An app that a Void package installs, as its launcher entry has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackagedApp {
    /// The ID of its launcher entry.
    pub entry: String,
    pub name: String,
    /// What it is, in one line. It may be empty.
    pub line: String,
    pub categories: Vec<String>,
    /// The file of its icon, a PNG of 96 pixels a side.
    pub icon: Option<PathBuf>,
}

/// The apps of Void's packages, by package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoidApps(HashMap<String, Vec<PackagedApp>>);

impl VoidApps {
    /// The apps in `package`.
    pub fn of(&self, package: &str) -> &[PackagedApp] {
        self.0.get(package).map_or(&[], Vec::as_slice)
    }

    /// The app that a person knows `package` by, and the others in it. That
    /// is its only app, or the one it is named for. A collection, which is
    /// named for none of its apps, has only others.
    pub fn known_by(&self, package: &str) -> (Option<&PackagedApp>, &[PackagedApp]) {
        let apps = self.of(package);
        match apps.split_first() {
            Some((app, others)) if others.is_empty() || likeness(package, app) != Likeness::Other => {
                (Some(app), others)
            }
            _ => (None, apps),
        }
    }

    /// The packages with an app whose name holds `query`, whatever the case
    /// of its letters. An empty query finds none.
    pub fn named(&self, query: &str) -> BTreeSet<&str> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return BTreeSet::new();
        }
        let has_it = |app: &PackagedApp| app.name.to_lowercase().contains(&query);
        let found = self.0.iter().filter(|(_, apps)| apps.iter().any(has_it));
        found.map(|(package, _)| package.as_str()).collect()
    }
}

#[derive(Deserialize)]
struct List {
    schema: u32,
    apps: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    package: String,
    entry: String,
    name: String,
    line: String,
    categories: Vec<String>,
    icon: Option<String>,
}

impl Row {
    fn is_sound(&self) -> bool {
        is_valid_xbps_package_name(&self.package)
            && valid_id(&self.entry)
            && !self.entry.contains(misleads)
            && !self.name.trim().is_empty()
            && is_plain(&self.name, MOST_NAME)
            && is_plain(&self.line, MOST_LINE)
            && self.categories.iter().all(|category| is_plain(category, MOST_NAME))
    }
}

fn is_plain(text: &str, most: usize) -> bool {
    text.chars().count() <= most && !text.contains(misleads)
}

fn is_icon(file: &str) -> bool {
    file.ends_with(".png") && !file.starts_with('.') && !file.contains('/') && !file.contains(misleads)
}

/// The apps that `folder` lists. One that is missing or cannot be read lists
/// none, and a row that is not as it should be is passed over.
pub fn read(folder: &Path) -> VoidApps {
    list(folder).map_or_else(VoidApps::default, |list| {
        let mut apps: HashMap<String, Vec<PackagedApp>> = HashMap::new();
        for row in list.apps.into_iter().filter(Row::is_sound) {
            let icon = row.icon.filter(|icon| is_icon(icon));
            apps.entry(row.package).or_default().push(PackagedApp {
                entry: row.entry,
                name: row.name,
                line: row.line,
                categories: row.categories,
                icon: icon.map(|icon| folder.join(ICONS).join(icon)),
            });
        }
        for (package, apps) in &mut apps {
            apps.sort_by_cached_key(|app| {
                let length = app.name.chars().count();
                (Reverse(likeness(package, app)), length, app.entry.clone())
            });
        }
        VoidApps(apps)
    })
}

fn list(folder: &Path) -> Option<List> {
    let (file, _) = crowbar_fs::open_regular_beneath_nofollow(folder, Path::new(LIST), Some(MOST_BYTES)).ok()?;
    let mut text = Vec::new();
    file.take(MOST_BYTES).read_to_end(&mut text).ok()?;
    let list: List = serde_json::from_slice(&text).ok()?;
    (list.schema == SCHEMA).then_some(list)
}

/// The apps that Base ships the names of.
pub fn shipped() -> VoidApps {
    read(&folder())
}

pub(super) fn folder() -> PathBuf {
    #[cfg(feature = "test-support")]
    if let Some(stand_in) = std::env::var_os("CROWBAR_TEST_VOID_APPS") {
        return stand_in.into();
    }
    VOID_APPS.into()
}

pub(super) fn icon_file(folder: &Path, package: &str) -> PathBuf {
    folder.join(ICONS).join(format!("{package}.png"))
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Likeness {
    Other,
    Part,
    Same,
}

fn likeness(package: &str, app: &PackagedApp) -> Likeness {
    let package = letters(package);
    let entry = app.entry.trim_end_matches(".desktop");
    let names = [app.name.as_str(), entry.rsplit('.').next().unwrap_or(entry)].map(letters);
    if names.contains(&package) {
        Likeness::Same
    } else if names.iter().any(|name| !name.is_empty() && package.starts_with(name)) {
        Likeness::Part
    } else {
        Likeness::Other
    }
}

fn letters(name: &str) -> String {
    name.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

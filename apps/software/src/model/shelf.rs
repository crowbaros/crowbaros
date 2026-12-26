// SPDX-License-Identifier: MIT

use super::item::{AppItem, IconRef, ItemId, State, Symbol};
use super::job::{JobView, Underway};
use super::matching::{Lowered, Query};
use super::system::{SystemRow, Why, each_once, some_of};
use super::version::version_in;
use super::{item, item::Mine};
use crowbar_actions::software::updates::ReadyUpdates;
use crowbar_actions::vendor_apps::catalog::void_apps::PackagedApp;
use std::collections::HashMap;

/// What needs a package that is part of the system, in [`AppItem::needed_by`].
pub const CROWBAR: &str = "CrowbarOS";

pub const OFFLINE: &str = "You're offline. You can look around. Installs and updates wait for the network.";

/// Everything the pages are drawn from. It begins with nothing read, and
/// [`Shelf::take`] fills it, one [`Reading`] at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shelf {
    /// Every app a recipe describes, CrowbarOS's and the person's own, by name.
    pub catalog: Vec<AppItem>,
    /// A line for each recipe that cannot be used.
    pub warnings: Vec<String>,
    /// The packages the person added that have a launcher entry, as apps.
    pub added: Vec<AppItem>,
    pub packages: Loaded<Vec<SystemRow>>,
    pub void: Loaded<Vec<VoidRow>>,
    pub updates: ReadyUpdates,
    /// The job for one app that runs, or the last one until its result is left.
    pub job: Option<JobView>,
    /// The removal the person confirmed or the website they added, until its
    /// job is there.
    pub asked: Option<JobView>,
    /// How far an update of everything is, while one runs.
    pub updating: Option<Underway>,
    pub online: bool,
    measured: Vec<InstalledApp>,
    rows: HashMap<String, usize>,
    of_void: HashMap<String, usize>,
    named: HashMap<String, VoidRow>,
    not_in_void: Vec<VoidRow>,
    instead: HashMap<String, AppItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loaded<T> {
    Loading,
    Ready(T),
    /// Why not, in words for the person.
    Failed(String),
}

impl<T> Loaded<T> {
    pub const fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Loading | Self::Failed(_) => None,
        }
    }
}

impl<T> From<Result<T, String>> for Loaded<T> {
    fn from(read: Result<T, String>) -> Self {
        match read {
            Ok(value) => Self::Ready(value),
            Err(why) => Self::Failed(why),
        }
    }
}

/// A package of Void's, installed or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoidRow {
    pub name: String,
    pub version: String,
    pub line: String,
    app: Option<Box<PackagedApp>>,
    other_apps: Vec<String>,
    lowered: Lowered,
}

impl VoidRow {
    pub fn new(name: String, version: String, line: String) -> Self {
        Self {
            lowered: Lowered::of(&name, &line),
            name,
            version,
            line,
            app: None,
            other_apps: Vec::new(),
        }
    }

    /// The same package with the app it is known by and the names of the others
    /// in it, each once. One with only others is a collection and keeps its own
    /// name.
    #[must_use]
    pub fn with_apps(self, app: Option<Box<PackagedApp>>, other_apps: Vec<String>) -> Self {
        let name = app.as_ref().map(|app| app.name.as_str());
        let mut other_apps = each_once(other_apps);
        other_apps.retain(|other| name != Some(other));
        Self {
            lowered: Lowered::of_a_package(&self.name, &self.line, name, &other_apps),
            app,
            other_apps,
            ..self
        }
    }

    pub(super) const fn lowered(&self) -> &Lowered {
        &self.lowered
    }

    pub(crate) const fn has_apps(&self) -> bool {
        self.app.is_some() || !self.other_apps.is_empty()
    }

    fn is_known_as(&self, name: &str) -> bool {
        self.app.is_some() && self.lowered.name == name.to_lowercase()
    }

    pub(super) fn apps(&self) -> impl Iterator<Item = &str> {
        let known_by = self.app.iter().map(|app| app.name.as_str());
        known_by.chain(self.other_apps.iter().map(String::as_str))
    }

    /// What a search for `query` says of it: its line, with the other apps in
    /// it, those that match first.
    pub fn line_with_apps(&self, query: &str) -> String {
        if self.other_apps.is_empty() {
            return self.line.clone();
        }
        let others = Query::new(query).others_first(&self.other_apps, &self.lowered);
        format!("{} · With {}", self.line, some_of(&others))
    }

    /// The package as an item, before it is known whether it is installed. Its
    /// line is Void's own, which says what the package is and not its app.
    pub fn item(&self) -> AppItem {
        let app = self.app.as_deref();
        AppItem {
            id: ItemId::Package(self.name.clone()),
            name: app.map_or(&self.name, |app| &app.name).clone(),
            line: self.line.clone(),
            from: item::From::Void,
            group: None,
            words: Vec::new(),
            icon: app.map_or_else(|| IconRef::symbol(Symbol::Package), IconRef::of_a_packaged),
            mine: Mine::No,
            state: State::NotKnown,
            needed_by: Vec::new(),
            version: Some(self.version.clone()),
            bytes: None,
            opens: None,
            revision: None,
            packages: Vec::new(),
        }
    }
}

/// A part of the [`Shelf`] that is read on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// The recipes, and which of their apps are there: files alone, fast
    /// enough for the first frame.
    Catalog,
    /// The versions and sizes of the installed apps.
    Installed,
    /// The installed packages.
    Packages,
    /// Void's index.
    Void,
    /// The updates that are ready.
    Updates,
    Job,
    Network,
}

impl Part {
    /// All of them, in the order a new window reads them.
    pub const ALL: [Self; 7] = [
        Self::Catalog,
        Self::Job,
        Self::Updates,
        Self::Network,
        Self::Packages,
        Self::Installed,
        Self::Void,
    ];
}

/// What reading one [`Part`] gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Catalog {
        apps: Vec<AppItem>,
        warnings: Vec<String>,
    },
    Installed(Loaded<Vec<InstalledApp>>),
    Packages(Loaded<InstalledPackages>),
    Void(Loaded<Vec<VoidRow>>),
    Updates(ReadyUpdates),
    Job {
        app: Option<JobView>,
        updating: Option<Underway>,
    },
    Network {
        online: bool,
    },
}

/// What is known of an installed app only by asking it or measuring it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    pub version: Option<String>,
    pub bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstalledPackages {
    pub rows: Vec<SystemRow>,
    /// Those the person added that have a launcher entry, as apps.
    pub apps: Vec<AppItem>,
    /// Those with an app in them, by name, as Void's index would list them.
    pub named: HashMap<String, VoidRow>,
}

impl Default for Shelf {
    fn default() -> Self {
        Self {
            catalog: Vec::new(),
            warnings: Vec::new(),
            added: Vec::new(),
            packages: Loaded::Loading,
            void: Loaded::Loading,
            updates: ReadyUpdates::default(),
            job: None,
            asked: None,
            updating: None,
            online: true,
            measured: Vec::new(),
            rows: HashMap::new(),
            of_void: HashMap::new(),
            named: HashMap::new(),
            not_in_void: Vec::new(),
            instead: HashMap::new(),
        }
    }
}

impl Shelf {
    /// Takes in what was read, and names the parts that have to be read again
    /// because of it.
    pub fn take(&mut self, reading: Reading) -> Vec<Part> {
        let mut again = Vec::new();
        let changes_the_packages = matches!(reading, Reading::Packages(_) | Reading::Void(_));
        match reading {
            Reading::Catalog { apps, warnings } => {
                self.catalog = apps;
                self.warnings = warnings;
            }
            Reading::Installed(Loaded::Ready(apps)) => self.measured = apps,
            Reading::Installed(_) => {}
            Reading::Packages(Loaded::Ready(InstalledPackages { rows, apps, named })) => {
                self.rows = places(rows.iter().map(|row| &row.name));
                self.packages = Loaded::Ready(rows);
                self.added = apps;
                self.named = named;
            }
            Reading::Packages(Loaded::Failed(why)) => self.packages = Loaded::Failed(why),
            Reading::Packages(Loaded::Loading) => self.packages = Loaded::Loading,
            Reading::Void(read) => {
                self.of_void = places(read.ready().into_iter().flatten().map(|row| &row.name));
                self.void = read;
            }
            Reading::Updates(ready) => self.updates = ready,
            Reading::Job { app, updating } => {
                let ran = self.is_busy();
                self.job = app;
                self.updating = updating;
                if ran && !self.is_busy() {
                    again = vec![Part::Catalog, Part::Installed, Part::Packages, Part::Updates];
                }
            }
            Reading::Network { online } => self.online = online,
        }
        if changes_the_packages {
            self.tell_apart();
        }
        self.settle();
        self.know_the_same();
        again
    }

    /// Notes that `part` is about to be read again, so that a failure to read
    /// it gives way to its being read.
    pub fn try_again(&mut self, part: Part) {
        match part {
            Part::Packages if matches!(self.packages, Loaded::Failed(_)) => self.packages = Loaded::Loading,
            Part::Void if matches!(self.void, Loaded::Failed(_)) => self.void = Loaded::Loading,
            _ => {}
        }
    }

    fn tell_apart(&mut self) {
        let installed = self.packages.ready().into_iter().flatten();
        let plain = |row: &SystemRow| VoidRow::new(row.name.clone(), row.version.clone(), row.line.clone());
        self.not_in_void = installed
            .filter(|row| !self.of_void.contains_key(&row.name))
            .map(|row| self.named.get(&row.name).cloned().unwrap_or_else(|| plain(row)))
            .collect();
    }

    /// Every package there is a row for, each once: Void's, and the installed
    /// ones that Void's index does not name or that it could not be read for.
    pub fn all_packages(&self) -> impl Iterator<Item = &VoidRow> {
        self.void.ready().into_iter().flatten().chain(&self.not_in_void)
    }

    fn settle(&mut self) {
        let Self {
            catalog,
            added,
            measured,
            updates,
            ..
        } = self;
        for app in catalog.iter_mut().filter(|app| app.is_installed()) {
            let name = app.id.name();
            let found = measured.iter().find(|found| found.name == *name);
            let version = found.and_then(|found| found.version.as_deref());
            app.version = version.map(|version| version_in(version).to_owned());
            app.bytes = found.and_then(|found| found.bytes);
            let is_ready = !app.has_no_recipe() && updates.apps.iter().any(|ready| ready.name == *name);
            app.state = if is_ready { State::UpdateReady } else { State::Installed };
        }
        for app in added {
            app.state = package_state(updates, app.id.name());
        }
    }

    fn know_the_same(&mut self) {
        let mut instead = HashMap::new();
        for at in 0..self.catalog.len() {
            let app = &self.catalog[at];
            if !app.is_a_shipped_download() {
                continue;
            }
            let name = app.id.name();
            let row = self.row(name).or_else(|| self.named.get(name));
            let same = row.filter(|row| row.is_known_as(&app.name)).map(|row| row.name.clone());
            let is_there = same.as_ref().is_some_and(|name| self.rows.contains_key(name));
            if is_there && !app.can_be_removed() {
                let package = self.item(&ItemId::Package(name.into()));
                instead.extend(package.map(|package| (name.to_owned(), package)));
            }
            self.catalog[at].packages = same.filter(|_| !is_there).into_iter().collect();
        }
        self.instead = instead;
    }

    /// An app of the catalog as a list shows it: by its package of Void's while
    /// only that is installed.
    pub fn as_listed<'a>(&'a self, app: &'a AppItem) -> &'a AppItem {
        self.instead.get(app.id.name()).unwrap_or(app)
    }

    /// Whether anything is being installed, updated or removed, so that
    /// nothing else can begin.
    pub fn is_busy(&self) -> bool {
        self.updating.is_some() || self.job.as_ref().is_some_and(|job| job.ended.is_none())
    }

    /// The job for one app that runs, or the one that is about to.
    pub fn under_way(&self) -> Option<&JobView> {
        let runs = self.job.as_ref().filter(|job| job.ended.is_none());
        runs.or(self.asked.as_ref())
    }

    /// Every app there is a row for: the catalog's, the person's own and those
    /// they added from Void, each once. One of the catalog gives way to its
    /// package of Void's while only that is installed.
    pub fn apps(&self) -> impl Iterator<Item = &AppItem> {
        let is_in_the_catalog = |package: &AppItem| {
            let name = package.id.name();
            self.catalog
                .iter()
                .any(|app| app.packages.iter().any(|of_it| of_it == name))
        };
        let is_listed = |app: &&AppItem| !self.instead.contains_key(app.id.name());
        self.catalog
            .iter()
            .filter(is_listed)
            .chain(self.added.iter().filter(move |package| !is_in_the_catalog(package)))
    }

    /// The installed package of this name.
    pub fn package(&self, name: &str) -> Option<&SystemRow> {
        self.packages.ready()?.get(*self.rows.get(name)?)
    }

    pub(super) fn row(&self, name: &str) -> Option<&VoidRow> {
        let of_void = self.of_void.get(name).and_then(|at| self.void.ready()?.get(*at));
        of_void.or_else(|| self.not_in_void.iter().find(|row| row.name == name))
    }

    /// What a search for `query` says of an app: its line, with the other apps
    /// in its Void package, those that match first.
    pub fn line_with_apps(&self, app: &AppItem, query: &str) -> String {
        let row = match &app.id {
            ItemId::Package(name) => self.row(name),
            ItemId::App(_) | ItemId::Website(_) => None,
        };
        row.map_or_else(|| app.line.clone(), |row| row.line_with_apps(query))
    }

    /// Whether no app and no package answers to `id`, once all that could say
    /// so is read.
    pub fn is_gone(&self, id: &ItemId) -> bool {
        let is_read = match id {
            ItemId::App(_) | ItemId::Website(_) => true,
            ItemId::Package(_) => self.packages.ready().is_some() && self.void.ready().is_some(),
        };
        is_read && self.item(id).is_none()
    }

    /// The app or package a page is about.
    pub fn item(&self, id: &ItemId) -> Option<AppItem> {
        if let Some(app) = self.catalog.iter().chain(&self.added).find(|app| app.id == *id) {
            return Some(app.clone());
        }
        let ItemId::Package(name) = id else {
            return None;
        };
        let row = self.row(name)?;
        let state = match &self.packages {
            Loaded::Ready(_) => State::NotInstalled,
            Loaded::Loading | Loaded::Failed(_) => State::NotKnown,
        };
        let Some(installed) = self.package(name) else {
            return Some(AppItem { state, ..row.item() });
        };
        Some(AppItem {
            line: installed.line.clone(),
            state: package_state(&self.updates, name),
            needed_by: match installed.why {
                Why::PartOfCrowbar => vec![CROWBAR.into()],
                Why::NeededByOthers => installed.needed_by.clone(),
                Why::Added | Why::NotNeeded => Vec::new(),
            },
            version: Some(installed.version.clone()),
            bytes: installed.bytes,
            ..row.item()
        })
    }
}

fn places<'a>(names: impl Iterator<Item = &'a String>) -> HashMap<String, usize> {
    names.enumerate().map(|(at, name)| (name.clone(), at)).collect()
}

fn package_state(updates: &ReadyUpdates, name: &str) -> State {
    let is_ready = updates
        .packages
        .iter()
        .any(|pending| pending.name == name && pending.from.is_some() && pending.to.is_some());
    if is_ready { State::UpdateReady } else { State::Installed }
}

// SPDX-License-Identifier: MIT

use super::item::{AppItem, IconRef, ItemId, State, Symbol};
use super::job::{JobView, Underway};
use super::matching::Lowered;
use super::system::{SystemRow, Why};
use super::version::version_in;
use super::{item, item::Mine};
use crowbar_actions::software::updates::ReadyUpdates;
use std::collections::{HashMap, HashSet};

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
    /// The removal the person confirmed, until its job is there.
    pub asked: Option<JobView>,
    /// How far an update of everything is, while one runs.
    pub updating: Option<Underway>,
    pub online: bool,
    measured: Vec<InstalledApp>,
    rows: HashMap<String, usize>,
    not_in_void: Vec<VoidRow>,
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
    lowered: Lowered,
}

impl VoidRow {
    pub fn new(name: String, version: String, line: String) -> Self {
        Self {
            lowered: Lowered::of(&name, &line),
            name,
            version,
            line,
        }
    }

    pub(super) const fn lowered(&self) -> &Lowered {
        &self.lowered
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
            not_in_void: Vec::new(),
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
            Reading::Packages(Loaded::Ready(InstalledPackages { rows, apps })) => {
                self.rows = rows
                    .iter()
                    .enumerate()
                    .map(|(at, row)| (row.name.clone(), at))
                    .collect();
                self.packages = Loaded::Ready(rows);
                self.added = apps;
            }
            Reading::Packages(Loaded::Failed(why)) => self.packages = Loaded::Failed(why),
            Reading::Packages(Loaded::Loading) => self.packages = Loaded::Loading,
            Reading::Void(read) => self.void = read,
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
        let of_void = self.void.ready().into_iter().flatten();
        let of_void: HashSet<&str> = of_void.map(|row| row.name.as_str()).collect();
        let installed = self.packages.ready().into_iter().flatten();
        self.not_in_void = installed
            .filter(|row| !of_void.contains(row.name.as_str()))
            .map(|row| VoidRow::new(row.name.clone(), row.version.clone(), row.line.clone()))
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

    /// Whether anything is being installed, updated or removed, so that
    /// nothing else can begin.
    pub fn is_busy(&self) -> bool {
        self.updating.is_some() || self.job.as_ref().is_some_and(|job| job.ended.is_none())
    }

    /// The job for one app that runs, or the removal that is about to.
    pub fn under_way(&self) -> Option<&JobView> {
        let runs = self.job.as_ref().filter(|job| job.ended.is_none());
        runs.or(self.asked.as_ref())
    }

    /// Every app there is a row for: the catalog's, the person's own and those
    /// they added from Void, each once.
    pub fn apps(&self) -> impl Iterator<Item = &AppItem> {
        let is_in_the_catalog = |package: &AppItem| {
            let name = package.id.name();
            self.catalog
                .iter()
                .any(|app| app.packages.iter().any(|of_it| of_it == name))
        };
        self.catalog
            .iter()
            .chain(self.added.iter().filter(move |package| !is_in_the_catalog(package)))
    }

    /// The installed package of this name.
    pub fn package(&self, name: &str) -> Option<&SystemRow> {
        self.packages.ready()?.get(*self.rows.get(name)?)
    }

    /// Whether no app and no package answers to `id`, once all that could say
    /// so is read.
    pub fn is_gone(&self, id: &ItemId) -> bool {
        let is_read = match id {
            ItemId::App(_) => true,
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
        let installed = self.package(name);
        let offered = || {
            let row = self.void.ready()?.iter().find(|row| row.name == *name)?;
            Some((&row.version, &row.line))
        };
        let (version, line) = installed.map(|row| (&row.version, &row.line)).or_else(offered)?;
        Some(AppItem {
            id: id.clone(),
            name: name.clone(),
            line: line.clone(),
            from: item::From::Void,
            group: None,
            words: Vec::new(),
            icon: IconRef::symbol(Symbol::Package),
            mine: Mine::No,
            state: match (installed, &self.packages) {
                (Some(_), _) => package_state(&self.updates, name),
                (None, Loaded::Ready(_)) => State::NotInstalled,
                (None, Loaded::Loading | Loaded::Failed(_)) => State::NotKnown,
            },
            needed_by: installed.map_or_else(Vec::new, |row| match row.why {
                Why::PartOfCrowbar => vec![CROWBAR.into()],
                Why::NeededByOthers => row.needed_by.clone(),
                Why::Added | Why::NotNeeded => Vec::new(),
            }),
            version: Some(version.clone()),
            bytes: installed.and_then(|row| row.bytes),
            opens: None,
            revision: None,
            packages: Vec::new(),
        })
    }
}

fn package_state(updates: &ReadyUpdates, name: &str) -> State {
    let is_ready = updates
        .packages
        .iter()
        .any(|pending| pending.name == name && pending.from.is_some() && pending.to.is_some());
    if is_ready { State::UpdateReady } else { State::Installed }
}

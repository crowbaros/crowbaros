// SPDX-License-Identifier: MIT

use super::address::host;
use crowbar_actions::job::NextStep;
use crowbar_actions::vendor_apps::catalog::void_apps::PackagedApp;
use crowbar_actions::vendor_apps::recipe::Group;
use std::path::PathBuf;
use std::sync::Arc;

/// Names an app of the catalog, a Void package, or a website that is being
/// added, for as long as it is on a page.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemId {
    App(String),
    Package(String),
    /// The website at this address, until its app is there.
    Website(String),
}

impl ItemId {
    pub fn name(&self) -> &str {
        match self {
            Self::App(name) | Self::Package(name) | Self::Website(name) => name,
        }
    }

    /// Its name with its kind, which no other app or package has.
    pub fn key(&self) -> String {
        match self {
            Self::App(name) => format!("app-{name}"),
            Self::Package(name) => format!("package-{name}"),
            Self::Website(address) => format!("website-{address}"),
        }
    }
}

/// One app or package, as a row and the head of its page show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppItem {
    pub id: ItemId,
    pub name: String,
    /// What it is, in one line without its name.
    pub line: String,
    pub from: From,
    pub group: Option<Group>,
    /// Lowercase words that find it besides its name.
    pub words: Vec<String>,
    pub icon: IconRef,
    pub mine: Mine,
    pub state: State,
    /// What keeps it from being removed: the packages that need it, or
    /// `CrowbarOS`.
    pub needed_by: Vec<String>,
    /// The installed version, or the one that would be installed where that is
    /// known without the network.
    pub version: Option<String>,
    /// The room it takes once installed.
    pub bytes: Option<u64>,
    /// The ID of the launcher entry **Open** starts.
    pub opens: Option<String>,
    /// Identifies the recipe this was read from. An install names it, so that
    /// a recipe that has changed since is refused.
    pub revision: Option<String>,
    /// The step it leaves to the person once it is installed, such as signing in.
    pub next: Option<NextStep>,
    /// The Void packages an app of the catalog is made of, and one that is the
    /// same app until it is installed by itself, so that no list shows it a
    /// second time under a package's name.
    pub packages: Vec<String>,
    /// The Void packages that its maker's release needs. An install adds those
    /// that are missing.
    pub needs: Vec<String>,
    /// Whether an install has root put files of the app in place, or run commands
    /// of its recipe.
    pub has_root_change_files: bool,
    /// The thread that a recipe of the person's own says saved it.
    pub thread: Option<String>,
}

impl AppItem {
    pub const fn is_installed(&self) -> bool {
        matches!(self.state, State::Installed | State::UpdateReady)
    }

    pub const fn can_be_installed(&self) -> bool {
        match self.state {
            State::NotInstalled => true,
            State::FilesMissing => !self.has_no_recipe(),
            State::NotKnown | State::Installed | State::UpdateReady => false,
        }
    }

    pub const fn can_be_removed(&self) -> bool {
        self.is_installed() || matches!(self.state, State::FilesMissing)
    }

    /// Whether it is an installed app whose recipe is gone or refused, so that
    /// nothing can update it.
    pub const fn has_no_recipe(&self) -> bool {
        matches!(self.id, ItemId::App(_)) && self.revision.is_none()
    }

    /// Whether its page has to say where it comes from before it is installed.
    pub fn is_for_the_person_to_check(&self) -> bool {
        self.mine != Mine::No && !self.is_web()
    }

    /// The Void packages this row stands for. An app of the catalog that is not
    /// installed stands for its own package alone, the first: the others may be
    /// there without it.
    pub fn stands_for(&self) -> impl Iterator<Item = &str> {
        let itself = match &self.id {
            ItemId::Package(name) => Some(name),
            ItemId::App(_) | ItemId::Website(_) => None,
        };
        let count = if self.is_installed() { usize::MAX } else { 1 };
        let of_it = self.packages.iter().take(count);
        itself.into_iter().chain(of_it).map(String::as_str)
    }

    /// Whether CrowbarOS ships a recipe for it that downloads its maker's release.
    pub fn is_a_shipped_download(&self) -> bool {
        self.mine == Mine::No && !self.has_no_recipe() && matches!(self.from, From::Maker(_) | From::Place(_))
    }

    /// Whether it is an app of the catalog that is made of Void's packages.
    pub fn is_made_of_packages(&self) -> bool {
        matches!(self.id, ItemId::App(_)) && self.from == From::Void
    }

    /// Whether it is a website in a window of its own.
    pub const fn is_web(&self) -> bool {
        matches!(self.from, From::Web(_))
    }

    /// Whether its line names the host of its website, whose end says whose it
    /// is and is never cut off.
    pub const fn names_its_host(&self) -> bool {
        self.is_web() && (self.has_no_recipe() || !matches!(self.mine, Mine::No))
    }

    /// The host of its website where its line names that.
    pub fn named_host(&self) -> Option<String> {
        match &self.from {
            From::Web(site) if self.names_its_host() => Some(host(site)),
            _ => None,
        }
    }

    /// The words that tell the person's own recipe from one that CrowbarOS
    /// ships under the same name. The line of a website of their own does.
    pub const fn whose(&self) -> Option<&'static str> {
        match self.mine {
            Mine::Own { replaces_shipped: true } => Some("Your recipe, in place of CrowbarOS's"),
            Mine::Own {
                replaces_shipped: false,
            } if !self.is_web() => Some("Your recipe"),
            Mine::Own { .. } | Mine::No => None,
        }
    }

    /// The word beside its name in a row: whose recipe it has, or that it is a
    /// web app.
    pub fn tag(&self) -> Option<&'static str> {
        self.whose().or(self.is_web().then_some(WEB_APP))
    }

    /// The name of its Void package, where it is shown by that of an app in it.
    pub fn package(&self) -> Option<&str> {
        match &self.id {
            ItemId::Package(package) if *package != self.name => Some(package),
            ItemId::Package(_) | ItemId::App(_) | ItemId::Website(_) => None,
        }
    }

    /// Whether its name is a Void package's own, and not that of an app in it.
    pub fn is_technical(&self) -> bool {
        matches!(self.id, ItemId::Package(_)) && self.icon.symbol == Symbol::Package
    }

    /// What an install or a removal is of. For an app of the catalog that is its
    /// name, with its recipe's file name where the recipe is not one CrowbarOS
    /// ships, since that can give any name. For a Void package it is the package,
    /// which can be far more than its app.
    pub fn label(&self) -> String {
        let ItemId::App(app) = &self.id else {
            return self.id.name().into();
        };
        crowbar_actions::vendor_apps::label(&self.name, app, self.mine == Mine::No)
    }

    /// Its name, with its package's or its recipe's file name where those have
    /// to be told: `NVIDIA X Server Settings (nvidia)`.
    pub fn full_name(&self) -> String {
        match self.package() {
            Some(package) => crowbar_actions::vendor_apps::label(&self.name, package, false),
            None => self.label(),
        }
    }

    /// Its whole row in words, for a screen reader.
    pub fn spoken(&self) -> String {
        let state = match self.state {
            State::Installed | State::UpdateReady => Some("installed"),
            State::FilesMissing => Some(FILES_MISSING),
            State::NotKnown | State::NotInstalled => None,
        };
        let parts = [
            Some(self.name.as_str()),
            self.package(),
            Some(self.line.as_str()),
            self.tag(),
            state,
        ];
        let said: Vec<&str> = parts.into_iter().flatten().filter(|part| !part.is_empty()).collect();
        said.join(", ")
    }
}

pub const WEB_APP: &str = "Web app";
pub const FILES_MISSING: &str = "Its files are missing";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum From {
    /// Its maker's own release.
    Maker(String),
    /// Where the release of a recipe that names no maker is, such as
    /// `github.com/localsend/localsend`.
    Place(String),
    Void,
    /// The website a web app opens: its host, or the whole address of one that
    /// CrowbarOS does not ship.
    Web(String),
}

impl From {
    /// The website at `address`, as one that CrowbarOS does not ship is shown:
    /// no two addresses alike.
    pub fn address(address: &str) -> Self {
        let rest = address.strip_prefix("https://").unwrap_or(address);
        let host = rest.strip_suffix('/').filter(|host| !host.contains('/'));
        Self::Web(host.unwrap_or(rest).to_owned())
    }

    pub fn words(&self) -> String {
        match self {
            Self::Maker(name) | Self::Place(name) => format!("From {name}"),
            Self::Void => "From Void".into(),
            Self::Web(_) => WEB_APP.into(),
        }
    }
}

/// An address as people read it, whole but for `https://` and a slash at its
/// end.
pub fn place(address: &str) -> String {
    let rest = address.strip_prefix("https://").unwrap_or(address);
    rest.strip_suffix('/').unwrap_or(rest).to_owned()
}

/// Whose recipe an app has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mine {
    /// CrowbarOS ships it, or it is a package of Void's.
    No,
    /// The person's own.
    Own { replaces_shipped: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The installed packages are not read, or could not be.
    NotKnown,
    NotInstalled,
    Installed,
    UpdateReady,
    /// Its record is in the home, and root has none of its files in place.
    FilesMissing,
}

/// What an app is shown by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconRef {
    pub picture: Option<Picture>,
    /// What is drawn where `picture` can't be, and until it is loaded.
    pub or_else: Option<Picture>,
    /// What stands in where there is no picture, or none that can be drawn.
    pub symbol: Symbol,
}

impl IconRef {
    pub const fn symbol(symbol: Symbol) -> Self {
        Self {
            picture: None,
            or_else: None,
            symbol,
        }
    }

    pub(crate) fn of_a_packaged(app: &PackagedApp) -> Self {
        Self {
            picture: app.icon.clone().map(|path| Picture::File { path, plate: false }),
            ..Self::symbol(Symbol::App)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    /// A file beside a recipe, or one that Base ships for an app in a Void
    /// package. `plate` puts a light plate behind it on a dark theme.
    File { path: PathBuf, plate: bool },
    /// The icon the launcher entry of this ID names.
    Entry(String),
    /// A PNG that is in no file yet.
    Read(Arc<[u8]>),
}

/// A symbol in place of an app's own icon, which the window draws as one of
/// CrowbarOS's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    App,
    Website,
    Package,
}

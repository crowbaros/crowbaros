// SPDX-License-Identifier: MIT

use crowbar_actions::vendor_apps::recipe::Group;
use std::path::PathBuf;

/// Names an app of the catalog, or a Void package, for as long as it is on a
/// page.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemId {
    App(String),
    Package(String),
}

impl ItemId {
    pub fn name(&self) -> &str {
        match self {
            Self::App(name) | Self::Package(name) => name,
        }
    }

    /// Its name with its kind, which no other app or package has.
    pub fn key(&self) -> String {
        match self {
            Self::App(name) => format!("app-{name}"),
            Self::Package(name) => format!("package-{name}"),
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
    /// The Void packages an app of the catalog is made of, so that no list
    /// shows it a second time under a package's name.
    pub packages: Vec<String>,
}

impl AppItem {
    pub const fn is_installed(&self) -> bool {
        matches!(self.state, State::Installed | State::UpdateReady)
    }

    /// Whether it is an installed app whose recipe is gone or refused, so that
    /// nothing can update it.
    pub const fn has_no_recipe(&self) -> bool {
        matches!(self.id, ItemId::App(_)) && self.revision.is_none()
    }

    /// The Void packages this row stands for.
    pub fn stands_for(&self) -> impl Iterator<Item = &str> {
        let itself = match &self.id {
            ItemId::Package(name) => Some(name),
            ItemId::App(_) => None,
        };
        itself.into_iter().chain(&self.packages).map(String::as_str)
    }

    /// The word beside its name in a row, which tells the person's own recipe
    /// from one that CrowbarOS ships under the same name.
    pub const fn tag(&self) -> Option<&'static str> {
        match self.mine {
            Mine::No => None,
            Mine::Own {
                replaces_shipped: false,
            } => Some("Your recipe"),
            Mine::Own { replaces_shipped: true } => Some("Your recipe, in place of CrowbarOS's"),
        }
    }

    /// Its name where no tag stands beside it, with its recipe's file name
    /// unless CrowbarOS ships that recipe.
    pub fn label(&self) -> String {
        let is_known = self.mine == Mine::No && !self.has_no_recipe();
        crowbar_actions::vendor_apps::label(&self.name, self.id.name(), is_known)
    }

    /// Its whole row in words, for a screen reader.
    pub fn spoken(&self) -> String {
        let installed = self.is_installed().then_some("installed");
        let parts = [
            Some(self.name.as_str()),
            Some(self.line.as_str()),
            self.tag(),
            installed,
        ];
        let said: Vec<&str> = parts.into_iter().flatten().filter(|part| !part.is_empty()).collect();
        said.join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum From {
    /// Its maker's own release.
    Maker(String),
    /// Where the release of a recipe that names no maker is, such as
    /// `github.com/localsend/localsend`.
    Place(String),
    Void,
}

impl From {
    pub fn words(&self) -> String {
        match self {
            Self::Maker(name) | Self::Place(name) => format!("From {name}"),
            Self::Void => "From Void".into(),
        }
    }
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
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconRef {
    /// A file beside a recipe. `plate` puts a light plate behind it on a dark
    /// theme.
    File {
        path: PathBuf,
        plate: bool,
    },
    /// The icon the launcher entry of this ID names.
    Entry(String),
    Symbol(Symbol),
}

/// A symbol in place of an app's own icon, which the window draws as one of
/// CrowbarOS's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Symbol {
    App,
    Package,
}

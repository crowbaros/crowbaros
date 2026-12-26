// SPDX-License-Identifier: MIT

use super::item::ItemId;
use super::shelf::Part;
use crowbar_actions::vendor_apps::recipe::Group;

/// A page of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// The catalog, all of it or what one tab shows.
    Discover(Option<Tab>),
    /// What the search field finds.
    Search,
    Installed,
    Updates,
    System(Listed),
    /// The page of an app or a package.
    Item(ItemId),
    /// The question that removes it, on the same page.
    Remove(ItemId),
    /// The form that adds a website, and that website while it is added.
    Website,
}

impl Route {
    /// The page that shows `item`, and the job for it.
    pub fn of(item: &ItemId) -> Self {
        match item {
            ItemId::App(_) | ItemId::Package(_) => Self::Item(item.clone()),
            ItemId::Website(_) => Self::Website,
        }
    }
}

/// A tab of Discover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Group(Group),
    /// The websites the person added, those of the catalog, and the way to add
    /// another.
    WebApps,
}

impl Tab {
    pub fn all() -> impl Iterator<Item = Self> {
        Group::ALL.into_iter().map(Self::Group).chain([Self::WebApps])
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Group(group) => group.label(),
            Self::WebApps => "Web apps",
        }
    }
}

/// Which packages System packages lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    Installed,
    AllOfVoid,
}

/// What a control does. A page hands it to the window, which carries it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Go(Route),
    Back,
    Install {
        id: ItemId,
        /// The release that its page shows, for a recipe of the person's own.
        release: Option<String>,
    },
    Update(ItemId),
    /// Begins the step that an installed app leaves to the person. Asked for on
    /// another page, it opens the app's.
    BeginStep(ItemId),
    /// Starts the app that has the launcher entry of this ID.
    Open(String),
    Remove {
        id: ItemId,
        trash: bool,
    },
    /// Discards the person's own recipe of an app that is not installed.
    Discard(String),
    /// Adds the website at `address` as an app, with this PNG for its icon or
    /// with none.
    AddWebsite {
        address: String,
        name: String,
        icon: Option<Vec<u8>>,
    },
    /// What the controls of the form that adds a website do.
    Form(FormAct),
    /// Calls off the job under way.
    Cancel,
    /// Leaves the result of the last job.
    Seen,
    TickTrash(bool),
    Fold(Fold),
    Retry(Part),
    /// Asks the Agent to find an app of this name and save its recipe.
    AskAgent(String),
    /// Opens the Agent's surface on this thread.
    OpenThread(String),
    /// Asks again what brought the launcher entry of this ID, to remove it.
    RemoveOwnerOf(String),
    ShowMore,
}

impl Act {
    /// Whether it changes what is installed, or the person's own recipes. One
    /// begins at a time.
    pub const fn changes_the_machine(&self) -> bool {
        matches!(
            self,
            Self::Install { .. } | Self::Update(_) | Self::Remove { .. } | Self::Discard(_) | Self::AddWebsite { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormAct {
    /// Opens the form with this address in it, and looks it up.
    Begin(String),
    LookUp,
    /// Calls off the look-up.
    Stop,
    /// Asks for a file to have as the icon.
    ChooseIcon,
    /// Goes back to the icon the site gives.
    UseSitesIcon,
    /// Empties the form and leaves it.
    Cancel,
}

/// What a page keeps closed until it is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    /// The pages, in a window too narrow for the sidebar.
    Pages,
    Recipe,
    /// What the job that failed printed. Asked for on another page, it opens
    /// the page of what the job was for.
    Details,
}

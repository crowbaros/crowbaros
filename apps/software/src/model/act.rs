// SPDX-License-Identifier: MIT

use super::item::ItemId;
use super::shelf::Part;
use crowbar_actions::vendor_apps::recipe::Group;

/// A page of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// The catalog, all of it or one group.
    Discover(Option<Group>),
    /// What the search field finds.
    Search,
    Installed,
    Updates,
    System(Listed),
    /// The page of an app or a package.
    Item(ItemId),
    /// The question that removes it, on the same page.
    Remove(ItemId),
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
    Install(ItemId),
    Update(ItemId),
    /// Starts the app that has the launcher entry of this ID.
    Open(String),
    Remove {
        id: ItemId,
        trash: bool,
    },
    /// Discards the person's own recipe of an app that is not installed.
    Discard(String),
    /// Calls off the job under way.
    Cancel,
    /// Leaves the result of the last job.
    Seen,
    TickTrash(bool),
    Fold(Fold),
    Retry(Part),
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
            Self::Install(_) | Self::Update(_) | Self::Remove { .. } | Self::Discard(_)
        )
    }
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

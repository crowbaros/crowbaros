// SPDX-License-Identifier: MIT

use super::act::{Listed, Route};
use super::item::ItemId;
use crowbar_actions::software::links::SoftwareLink;

pub const LEADS_NOWHERE: &str = "That link doesn't lead anywhere in Software.";

pub const OWNER_IS_UNKNOWN: &str = "The app of that launcher entry can't be looked up right now.";

/// Where a link opens the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opening {
    /// Wherever something waits for the person: at Updates while an update
    /// runs and until its result is left, else at Discover.
    WhereNeeded,
    At(Route),
    /// At the question that removes what owns the launcher entry of this ID.
    RemoveOwnerOf(String),
    /// At Discover, with [`LEADS_NOWHERE`] said.
    Nowhere,
}

/// Reads the link Software was started with, or none.
pub fn opening(link: Option<&str>) -> Opening {
    let Some(link) = link else {
        return Opening::WhereNeeded;
    };
    match SoftwareLink::parse(link) {
        Some(SoftwareLink::Discover) => Opening::At(Route::Discover(None)),
        Some(SoftwareLink::Installed) => Opening::At(Route::Installed),
        Some(SoftwareLink::Updates) => Opening::At(Route::Updates),
        Some(SoftwareLink::System) => Opening::At(Route::System(Listed::Installed)),
        Some(SoftwareLink::AddWebsite) => Opening::At(Route::Website),
        Some(SoftwareLink::App(name)) => Opening::At(Route::Item(ItemId::App(name))),
        Some(SoftwareLink::RemoveApp(name)) => Opening::At(Route::Remove(ItemId::App(name))),
        Some(SoftwareLink::Package(name)) => Opening::At(Route::Item(ItemId::Package(name))),
        Some(SoftwareLink::RemoveEntry(id)) => Opening::RemoveOwnerOf(id),
        None => Opening::Nowhere,
    }
}

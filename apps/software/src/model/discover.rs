// SPDX-License-Identifier: MIT

use super::item::{AppItem, Mine};
use super::shelf::Shelf;
use crowbar_actions::vendor_apps::recipe::Group;
use crowbar_vendor_apps::is_named_for_a_website;

pub const EMPTY: &str = "No apps here yet.";

pub const ANY_WEBSITE: &str = "Any website can be an app";
pub const WHAT_IT_GETS: &str = "It gets its own window and a place in the launcher.";

/// The groups Discover shows, or the one asked for, each with its apps. The
/// person's own recipes are not in it: search finds them. An app that is
/// installed as a package of Void's is that package.
pub fn groups(shelf: &Shelf, only: Option<Group>) -> Vec<(Group, Vec<&AppItem>)> {
    Group::ALL
        .into_iter()
        .filter(|group| only.is_none_or(|only| only == *group))
        .filter_map(|group| {
            let of_group = |app: &&AppItem| app.group == Some(group) && app.mine == Mine::No;
            let apps: Vec<_> = shelf
                .catalog
                .iter()
                .filter(of_group)
                .map(|app| shelf.as_listed(app))
                .collect();
            (!apps.is_empty()).then_some((group, apps))
        })
        .collect()
}

/// The websites the person added, whether or not their recipe is still there.
pub fn own_websites(shelf: &Shelf) -> Vec<&AppItem> {
    let is_there = |app: &&AppItem| app.is_web() && app.is_installed() && is_added(app);
    shelf.catalog.iter().filter(is_there).collect()
}

/// The web apps CrowbarOS ships, and those it no longer does that are still
/// installed.
pub fn web_apps(shelf: &Shelf) -> Vec<&AppItem> {
    let is_shipped = |app: &&AppItem| app.is_web() && !is_added(app);
    shelf.catalog.iter().filter(is_shipped).collect()
}

fn is_added(app: &AppItem) -> bool {
    app.mine != Mine::No || (app.has_no_recipe() && is_named_for_a_website(app.id.name()))
}

// SPDX-License-Identifier: MIT

use super::item::{AppItem, Mine};
use super::shelf::Shelf;
use crowbar_actions::vendor_apps::recipe::Group;

pub const EMPTY: &str = "No apps here yet.";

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

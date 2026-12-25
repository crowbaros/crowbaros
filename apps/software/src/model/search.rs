// SPDX-License-Identifier: MIT

use super::item::{AppItem, ItemId};
use super::matching::{Lowered, Query, Rank};
use super::shelf::{Loaded, Shelf, VoidRow};
use std::collections::HashMap;

/// How many packages are listed before **Show more**, and how many it adds.
pub const PACKAGES_AT_ONCE: usize = 50;
pub const NOT_TESTED: &str = "Not tested by CrowbarOS.";
pub const NOT_FOUND: &str = "It isn't in the catalog or in Void.";
pub const LOOKING: &str = "Looking in Void…";

const PARTS_OF_OTHERS: [&str; 4] = ["-devel", "-dbg", "-32bit", "-doc"];

/// What the search field found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Results<'a> {
    /// The catalog's apps, the person's own and the installed ones.
    pub apps: Vec<&'a AppItem>,
    /// The other packages, Void's and the installed ones, as many as are shown.
    pub packages: Vec<PackageHit<'a>>,
    /// How many more packages there are.
    pub more: usize,
    /// Whether Void's packages were searched too.
    pub void: Loaded<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageHit<'a> {
    pub row: &'a VoidRow,
}

impl Results<'_> {
    pub const fn is_empty(&self) -> bool {
        self.apps.is_empty() && self.packages.is_empty()
    }
}

/// Finds `query` in every name, and in the lines and words of the apps. A
/// package that an app stands for finds that app. At most `shown` packages are
/// listed.
pub fn search<'a>(shelf: &'a Shelf, query: &str, shown: usize) -> Results<'a> {
    let query = Query::new(query);
    let mut stands_for: HashMap<&str, Vec<&ItemId>> = HashMap::new();
    for app in shelf.apps() {
        for package in app.stands_for() {
            stands_for.entry(package).or_default().push(&app.id);
        }
    }
    let mut by_package: HashMap<&ItemId, Rank> = HashMap::new();
    let mut packages: Vec<Placed<'_>> = Vec::new();
    for row in shelf.all_packages() {
        let Some(rank) = query.rank(row.lowered(), &[]) else {
            continue;
        };
        if let Some(apps) = stands_for.get(row.name.as_str()) {
            let rank = rank.max(Rank::SearchWord);
            for app in apps {
                by_package
                    .entry(app)
                    .and_modify(|best| *best = rank.min(*best))
                    .or_insert(rank);
            }
        } else {
            let is_part = rank != Rank::WholeName && is_part_of_another(&row.name);
            packages.push((is_part, rank, row));
        }
    }
    let mut apps: Vec<_> = shelf
        .apps()
        .filter_map(|app| {
            let there = Lowered::of(&app.name, &app.line);
            let ranks = [query.rank(&there, &app.words), by_package.get(&app.id).copied()];
            Some((ranks.into_iter().flatten().min()?, there.name, &app.id, app))
        })
        .collect();
    apps.sort_by(|a, b| (a.0, &a.1, a.2).cmp(&(b.0, &b.1, b.2)));
    let in_order = |a: &Placed<'a>, b: &Placed<'a>| key(*a).cmp(&key(*b));
    let more = packages.len().saturating_sub(shown);
    if more > 0 {
        packages.select_nth_unstable_by(shown, in_order);
        packages.truncate(shown);
    }
    packages.sort_unstable_by(in_order);
    Results {
        apps: apps.into_iter().map(|(.., app)| app).collect(),
        packages: packages.into_iter().map(|(.., row)| PackageHit { row }).collect(),
        more,
        void: match &shelf.void {
            Loaded::Loading => Loaded::Loading,
            Loaded::Ready(_) => Loaded::Ready(()),
            Loaded::Failed(why) => Loaded::Failed(why.clone()),
        },
    }
}

type Placed<'a> = (bool, Rank, &'a VoidRow);

fn key((is_part, rank, row): Placed<'_>) -> (bool, Rank, &str, &str) {
    (is_part, rank, &row.lowered().name, &row.name)
}

fn is_part_of_another(package: &str) -> bool {
    PARTS_OF_OTHERS.iter().any(|end| package.ends_with(end))
}

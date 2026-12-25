// SPDX-License-Identifier: MIT

use super::{app, package, shelf};
use crate::model::item::{AppItem, ItemId, Mine};
use crate::model::page::{RowEnd, package_end};
use crate::model::search::search;
use crate::model::shelf::{InstalledPackages, Loaded, Reading, Shelf, VoidRow};
use crate::model::system::{SystemRow, Why};
use crate::sample;
use proptest::prelude::*;
use std::collections::BTreeSet;

fn found(shelf: &Shelf, query: &str) -> (Vec<String>, Vec<String>) {
    let found = search(shelf, query, 50);
    (
        found.apps.iter().map(|app| app.name.clone()).collect(),
        found.packages.iter().map(|hit| hit.row.name.clone()).collect(),
    )
}

#[test]
fn a_search_puts_names_before_lines_and_apps_before_packages() {
    let shelf = shelf();
    let names = |query| found(&shelf, query);
    assert_eq!(names("notion"), (vec!["Notion".into()], vec!["notion".into()]));
    assert_eq!(names(" Spotify ").0, ["Spotify"]);
    assert_eq!(names("spotify").1, ["spotify-player", "spotifyd", "ncspot"]);
    assert_eq!(names("zen").0, ["Zen"]);
    assert_eq!(names("web browser").0, ["Firefox", "Google Chrome", "Microsoft Edge"]);
    assert_eq!(names("code").0, ["Visual Studio Code", "Zed"]);
    assert_eq!(names("google chr").0, ["Google Chrome"]);
    assert_eq!(names("localsend"), (vec![], vec![]));
    assert_eq!(names("signal"), (vec!["Signal".into()], vec![]));
    assert_eq!(names("private messenger"), (vec!["Signal".into()], vec![]));
    assert_eq!(names("  "), (vec![], vec![]));
    let many = search(&shelf, "zz-library", 50);
    assert_eq!((many.packages.len(), many.more), (50, 14_893 - 50));
}

#[test]
fn a_package_has_an_install_until_it_is_there() {
    let shelf = shelf();
    assert!(matches!(package_end("notion", &shelf), RowEnd::Button(install) if install.name == "Install notion"));
    assert_eq!(package_end("krita", &shelf), RowEnd::Installed);
}

const LETTERS: &str = "[a-c]{1,3}";

fn catalog_app() -> impl Strategy<Value = AppItem> {
    let packages = prop::collection::vec("[a-c]{1,3}", 0..3);
    let name = prop::collection::vec(LETTERS, 1..3).prop_map(|words| words.join(" "));
    (
        "[a-f]{1,4}",
        name,
        "[a-c ]{0,6}",
        prop::collection::vec("[a-c]{2,3}", 0..2),
        packages,
    )
        .prop_map(|(id, name, line, words, packages)| AppItem {
            id: app(&id),
            name: name.to_uppercase(),
            line,
            words,
            packages,
            mine: Mine::No,
            ..sample::own_recipe()
        })
}

fn any_shelf() -> impl Strategy<Value = Shelf> {
    let catalog = prop::collection::vec(catalog_app(), 0..6);
    let ends = prop::sample::select(vec!["", "-devel", "-dbg", "-32bit", "-doc"]);
    let void = prop::collection::btree_map((LETTERS, ends), "[a-c ]{0,6}", 0..20);
    let added = prop::collection::btree_set(LETTERS, 0..3);
    let installed = prop::collection::btree_map(LETTERS, "[a-c ]{0,6}", 0..6);
    let is_read = any::<bool>();
    (catalog, void, added, installed, is_read).prop_map(|(mut catalog, void, added, installed, is_read)| {
        let mut seen = BTreeSet::new();
        catalog.retain(|app| seen.insert(app.id.clone()));
        let mut shelf = Shelf::default();
        shelf.take(Reading::Catalog {
            apps: catalog,
            warnings: Vec::new(),
        });
        let row = |((name, end), line): ((String, &str), String)| VoidRow::new(name + end, "1_1".into(), line);
        shelf.take(Reading::Void(if is_read {
            Loaded::Ready(void.into_iter().map(row).collect())
        } else {
            Loaded::Failed("Void's packages can't be searched right now.".into())
        }));
        let there = installed.into_iter().map(|(name, line)| SystemRow {
            name,
            version: "1_1".into(),
            line,
            why: Why::Added,
            needed_by: Vec::new(),
            unfinished: None,
            bytes: None,
        });
        let added = added.into_iter().map(|name| AppItem {
            id: package(&name),
            name,
            ..sample::own_recipe()
        });
        shelf.take(Reading::Packages(Loaded::Ready(InstalledPackages {
            rows: there.collect(),
            apps: added.collect(),
        })));
        shelf
    })
}

fn is_in_the_name(query: &str, name: &str) -> bool {
    query.split_whitespace().all(|part| name.to_lowercase().contains(part))
}

fn places<'a>(query: &str, names: impl Iterator<Item = &'a str>) -> Vec<u8> {
    names
        .map(|name| match name.to_lowercase() {
            name if name == query => 0,
            name if name.starts_with(query) => 1,
            name if is_in_the_name(query, &name) => 2,
            _ => 3,
        })
        .collect()
}

proptest! {
    #[test]
    fn names_come_first_and_each_app_has_one_row_with_its_own_packages_left_out(
        shelf in any_shelf(),
        query in prop::collection::vec("[a-c]{1,3}", 1..3).prop_map(|words| words.join(" ")),
        shown in 0_usize..12,
    ) {
        let found = search(&shelf, &query, shown);
        let whole = search(&shelf, &query, usize::MAX);
        prop_assert_eq!(&found.apps, &whole.apps);
        prop_assert_eq!(&found.packages[..], &whole.packages[..shown.min(whole.packages.len())]);
        prop_assert_eq!(found.packages.len() + found.more, whole.packages.len());

        let apps = places(&query, whole.apps.iter().map(|app| app.name.as_str()));
        prop_assert!(apps.is_sorted(), "{:?}", whole.apps);
        let is_side = |name: &str| ["-devel", "-dbg", "-32bit", "-doc"].iter().any(|end| name.ends_with(end));
        let (sides, plain): (Vec<&str>, Vec<&str>) =
            whole.packages.iter().map(|hit| hit.row.name.as_str()).partition(|name| is_side(name) && *name != query);
        prop_assert!(places(&query, plain.iter().copied()).is_sorted(), "{:?}", plain);
        prop_assert!(places(&query, sides.iter().copied()).is_sorted(), "{:?}", sides);
        let ends_with_the_sides = whole.packages.iter().rev().take(sides.len()).all(|hit| sides.contains(&hit.row.name.as_str()));
        prop_assert!(ends_with_the_sides, "{:?}", whole.packages);

        let mut rows: Vec<ItemId> = whole.apps.iter().map(|app| app.id.clone()).collect();
        rows.extend(whole.packages.iter().map(|hit| package(&hit.row.name)));
        let each: BTreeSet<&ItemId> = rows.iter().collect();
        prop_assert_eq!(each.len(), rows.len());
        for app in &shelf.catalog {
            for of_it in &app.packages {
                prop_assert!(!rows.contains(&package(of_it)), "{} is {}", of_it, app.name);
            }
        }
        let of_void = shelf.void.ready().into_iter().flatten().map(|row| (&row.name, &row.line));
        let installed = shelf.packages.ready().unwrap().iter().map(|row| (&row.name, &row.line));
        let is_of_void = |name: &String| shelf.void.ready().into_iter().flatten().any(|row| row.name == *name);
        for (name, line) in of_void.chain(installed.filter(|(name, _)| !is_of_void(name))) {
            let its_apps: Vec<_> = shelf.apps().filter(|app| app.stands_for().any(|package| package == name)).collect();
            let is_found = if its_apps.is_empty() {
                whole.packages.iter().any(|hit| hit.row.name == *name)
            } else {
                its_apps.iter().all(|app| whole.apps.contains(app))
            };
            let matches = is_in_the_name(&query, name) || line.contains(&query);
            prop_assert!(!matches || is_found, "{:?} is not found by {:?}", name, query);
        }
        for app in shelf.apps() {
            prop_assert!(!is_in_the_name(&query, &app.name) || whole.apps.contains(&app), "{:?}", app);
        }
    }
}

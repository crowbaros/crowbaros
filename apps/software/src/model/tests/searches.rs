// SPDX-License-Identifier: MIT

use super::{app, package, packaged, shelf, to_install};
use crate::model::act::{Act, Route};
use crate::model::item::{AppItem, From, ItemId, Mine, State};
use crate::model::page::{LOOK_OVER, RowEnd, package_end, remove_button, remove_package_button, row_end};
use crate::model::search::{Results, search};
use crate::model::shelf::{InstalledPackages, Loaded, Reading, Shelf, VoidRow};
use crate::model::system::{SystemRow, Why};
use crate::model::{discover, installed};
use crate::sample;
use crowbar_actions::vendor_apps::recipe::Group;
use proptest::prelude::*;
use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn a_retry_keeps_partial_results_visible_while_it_looks_again() {
    use crate::model::shelf::Part;
    let mut shelf = shelf();
    shelf.take(Reading::PartialVoid(sample::void()));
    let rows = found(&shelf, "calibre");
    assert!(!rows.1.is_empty());
    shelf.try_again(Part::Void);
    assert_eq!(shelf.full_index(), Loaded::Loading);
    assert_eq!(found(&shelf, "calibre"), rows);
    shelf.take(Reading::Void(Loaded::Failed("Offline".into())));
    assert!(matches!(shelf.full_index(), Loaded::Failed(_)));
    assert_eq!(found(&shelf, "calibre"), rows);
    shelf.try_again(Part::Void);
    shelf.take(Reading::PartialVoid(sample::void()));
    assert!(matches!(shelf.full_index(), Loaded::Failed(_)));
    shelf.try_again(Part::Void);
    shelf.take(Reading::Void(Loaded::Ready(sample::void())));
    assert_eq!(shelf.full_index(), Loaded::Ready(()));
}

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
    assert_eq!((many.packages.len(), many.more), (50, 14_889 - 50));
}

#[test]
fn void_s_notion_is_found_as_the_window_manager_it_is_below_the_notes_app() {
    let shelf = shelf();
    let result = search(&shelf, "Notion", 50);
    let [notes] = &result.apps[..] else {
        panic!("one app is Notion: {:?}", result.apps);
    };
    assert_eq!((&notes.id, notes.is_web()), (&app("notion"), true));
    let [other] = &result.packages[..] else {
        panic!("one package is notion: {:?}", result.packages);
    };
    assert_eq!(other.row.line, "Tabbed, tiling window manager");
    assert_eq!(found(&shelf, "notes").1, [""; 0]);
}

#[test]
fn a_package_has_an_install_until_it_is_there() {
    let shelf = shelf();
    assert!(matches!(package_end("notion", &shelf), RowEnd::Button(install) if install.name == "Install notion"));
    assert_eq!(package_end("krita", &shelf), RowEnd::Installed);
}

#[test]
fn a_void_package_is_found_by_the_names_of_its_apps_and_shown_with_its_own() {
    let shelf = shelf();
    for (query, package, name, line) in [
        ("krita", "krita", "Krita", "Painting and image editing program"),
        (
            "nvidia x server settings",
            "nvidia",
            "NVIDIA X Server Settings",
            "NVIDIA drivers for linux",
        ),
        (
            "x server",
            "nvidia",
            "NVIDIA X Server Settings",
            "NVIDIA drivers for linux",
        ),
        (
            "Manage Printing",
            "cups",
            "Manage Printing",
            "Common Unix Printing System",
        ),
        ("cups", "cups", "Manage Printing", "Common Unix Printing System"),
        (
            "budgie screenshot",
            "budgie-desktop",
            "Budgie Screenshot",
            "Modern desktop environment from the Solus Project",
        ),
        (
            "e-book viewer",
            "calibre",
            "Calibre",
            "Ebook management application · With E-book viewer, E-book editor and LRF viewer",
        ),
        (
            "calibre viewer",
            "calibre",
            "Calibre",
            "Ebook management application · With E-book viewer, LRF viewer and E-book editor",
        ),
        (
            "calibre",
            "calibre",
            "Calibre",
            "Ebook management application · With E-book editor, E-book viewer and LRF viewer",
        ),
        (
            "black box",
            "puzzles",
            "puzzles",
            "Simon Tatham's Portable Puzzle Collection · With Black Box, Bridges, Cube and 9 others",
        ),
    ] {
        let found = search(&shelf, query, 50);
        let row = found.packages[0].row;
        let item = row.item();
        assert_eq!((row.name.as_str(), item.name.as_str()), (package, name), "{query}");
        assert_eq!(row.line_with_apps(query), line, "{query}");
        assert_eq!(item.is_technical(), package == "puzzles");
        assert_eq!(item.package(), (package != "puzzles").then_some(package));
    }
}

#[test]
fn an_installed_package_still_says_which_app_it_was_found_by() {
    let mut shelf = shelf();
    let there = sample::packages_with(&["puzzles"], Path::new(""));
    shelf.take(Reading::Packages(Loaded::Ready(there)));
    let found = search(&shelf, "black box", 50);
    assert_eq!(
        shelf.line_with_apps(found.apps[0], "black box"),
        "Simon Tatham's Portable Puzzle Collection · With Black Box, Bridges, Cube and 9 others"
    );
    let spotify = shelf.item(&app("spotify")).unwrap();
    assert_eq!(shelf.line_with_apps(&spotify, "spotify"), spotify.line);
}

#[test]
fn an_app_with_two_launcher_entries_is_said_once() {
    let row = VoidRow::new("gns3-gui".into(), "1_1".into(), "Network simulator".into());
    let two = row.clone().with_apps(Some(packaged("GNS3")), vec!["GNS3".into()]);
    assert_eq!(two.line_with_apps(""), "Network simulator");
    let others = ["Viewer", "GNS3", "Viewer"].map(String::from).to_vec();
    let more = row.with_apps(Some(packaged("GNS3")), others);
    assert_eq!(more.line_with_apps(""), "Network simulator · With Viewer");
}

#[test]
fn a_part_of_another_app_s_name_finds_the_package_after_names_and_before_lines() {
    let row = |name: &str, line: &str, others: &[&str]| {
        let others = others.iter().map(|&name| name.into()).collect();
        VoidRow::new(name.into(), "1_1".into(), line.into()).with_apps(None, others)
    };
    let mut shelf = Shelf::default();
    shelf.take(Reading::Void(Loaded::Ready(vec![
        row("a-tool", "A mixer", &[]),
        row("alsa-tools", "Sound tools", &["Echomixer", "HDSPConf"]),
        row("pulsemixer", "Volume", &[]),
    ])));
    assert_eq!(found(&shelf, "mixer").1, ["pulsemixer", "alsa-tools", "a-tool"]);
}

#[test]
fn an_app_of_the_catalog_keeps_its_own_name_whatever_its_package_has() {
    let mut shelf = shelf();
    let signal = VoidRow::new("Signal-Desktop".into(), "8.39.1_1".into(), "Messenger".into());
    let signal = signal.with_apps(Some(packaged("Another Name")), vec!["Sticker Maker".into()]);
    shelf.take(Reading::Void(Loaded::Ready(vec![signal])));
    let of_the_catalog = shelf.item(&app("signal")).unwrap();
    for query in ["signal", "another name", "sticker maker"] {
        let found = search(&shelf, query, 50);
        assert_eq!(found.apps, [&of_the_catalog], "{query}");
        assert_eq!(found.packages, [], "{query}");
    }
}

#[test]
fn an_installed_package_has_its_apps_whether_or_not_void_s_index_names_it() {
    for index in [
        Loaded::Ready(Vec::new()),
        Loaded::Failed("Away.".into()),
        Loaded::Loading,
    ] {
        let mut shelf = Shelf::default();
        shelf.take(Reading::Packages(Loaded::Ready(sample::packages())));
        shelf.take(Reading::Void(index));
        for query in ["nvidia", "x server"] {
            let found = search(&shelf, query, 50);
            let item = found.packages[0].row.item();
            assert_eq!(item.full_name(), "NVIDIA X Server Settings (nvidia)", "{query}");
            assert!(!item.is_technical());
        }
        assert_eq!(shelf.item(&package("nvidia")).unwrap().name, "NVIDIA X Server Settings");
        assert_eq!(found(&shelf, "mesa").1, ["mesa"]);
    }
}

fn ghostty(from: From, mine: Mine, state: State) -> AppItem {
    AppItem {
        id: app("ghostty"),
        name: "Ghostty".into(),
        line: "Fast terminal".into(),
        group: Some(Group::Develop),
        state,
        from,
        mine,
        ..sample::own_recipe()
    }
}

#[test]
fn an_app_and_the_package_of_void_s_that_is_the_same_app_have_a_row_for_each_that_is_installed_or_one() {
    let maker = || From::Maker("pkgforge".into());
    let own = Mine::Own { replaces_shipped: true };
    let (app_id, of_void) = (app("ghostty"), package("ghostty"));
    for (from, mine, title, is_the_same) in [
        (maker(), Mine::No, Some("Ghostty"), true),
        (maker(), Mine::No, Some("Ghost Writer"), false),
        (maker(), Mine::No, None, false),
        (maker(), own, Some("Ghostty"), false),
        (From::Web("ghostty.org".into()), Mine::No, Some("Ghostty"), false),
    ] {
        let later = [None, Some(Loaded::Failed("Busy.".to_owned())), Some(Loaded::Loading)];
        let states = [State::NotInstalled, State::Installed, State::FilesMissing];
        let cases = states
            .into_iter()
            .flat_map(|state| (0..8).map(move |bits| (state, bits)));
        for ((state, bits), later) in cases.flat_map(|case| later.clone().map(|later| (case, later))) {
            let has_app = state != State::NotInstalled;
            let [has_package, is_added, is_read] = [1, 2, 4].map(|bit| bits & bit != 0);
            let case = format!("{from:?} {mine:?} {title:?} {state:?} {has_package} {is_added} {is_read} {later:?}");
            let row = VoidRow::new("ghostty".into(), "1.1.3_1".into(), "Terminal emulator".into());
            let row = row.with_apps(title.map(packaged), Vec::new());
            let installed = has_package.then(|| SystemRow {
                name: "ghostty".into(),
                version: "1.1.3_1".into(),
                line: "Terminal emulator".into(),
                why: if is_added { Why::Added } else { Why::NeededByOthers },
                needed_by: if is_added { Vec::new() } else { vec!["more".into()] },
                unfinished: None,
                bytes: None,
            });
            let added = AppItem {
                state: State::Installed,
                opens: Some("com.mitchellh.ghostty.desktop".into()),
                ..row.item()
            };
            let mut shelf = Shelf::default();
            shelf.take(Reading::Catalog {
                apps: vec![ghostty(from.clone(), mine, state)],
                warnings: Vec::new(),
            });
            shelf.take(Reading::Packages(Loaded::Ready(InstalledPackages {
                rows: installed.iter().cloned().collect(),
                apps: (has_package && is_added).then_some(added).into_iter().collect(),
                named: installed
                    .iter()
                    .filter(|_| title.is_some())
                    .map(|there| (there.name.clone(), row.clone()))
                    .collect(),
            })));
            shelf.take(Reading::Void(if is_read {
                Loaded::Ready(vec![row])
            } else {
                Loaded::Failed("Away.".into())
            }));
            let of_the_app = shelf.item(&app_id).unwrap();
            let is_own = mine != Mine::No;
            assert_eq!(of_the_app.whose().is_some(), is_own, "{case}");
            if is_own && !has_app {
                let RowEnd::Button(leads) = row_end(&of_the_app, &shelf) else {
                    panic!("{case}");
                };
                assert_eq!(
                    (leads.label.as_str(), leads.act),
                    (LOOK_OVER, Act::Go(Route::Item(app_id.clone())))
                );
            }
            let is_still_known = has_package && (later.is_none() || is_added || is_read);
            if let Some(later) = later {
                shelf.take(Reading::Packages(later));
            }

            let only_the_package = is_the_same && is_still_known && !has_app;
            let has_a_row = is_still_known || (is_read && !is_the_same);
            let expected: Vec<&ItemId> = [(&app_id, !only_the_package), (&of_void, has_a_row)]
                .into_iter()
                .filter_map(|(id, is_shown)| is_shown.then_some(id))
                .collect();
            let hits = search(&shelf, "terminal", 50);
            let packages: Vec<ItemId> = hits.packages.iter().map(|hit| package(&hit.row.name)).collect();
            let mut shown: Vec<&ItemId> = hits.apps.iter().map(|app| &app.id).chain(&packages).collect();
            shown.sort();
            assert_eq!(shown, expected, "{case}");

            let listed: BTreeSet<&ItemId> = installed::apps(&shelf).into_iter().map(|app| &app.id).collect();
            let there = [(&app_id, has_app), (&of_void, has_package && is_added)];
            let there = there.into_iter().filter_map(|(id, is_there)| is_there.then_some(id));
            assert_eq!(listed, there.collect(), "{case}");
            for item in installed::apps(&shelf) {
                let remove = remove_button(item, &shelf).unwrap();
                assert_eq!(remove.act, Act::Go(Route::Remove(item.id.clone())), "{case}");
            }

            if mine == Mine::No {
                let groups = discover::groups(&shelf, None);
                let [(_, apps)] = &groups[..] else {
                    panic!("there is one group: {case}");
                };
                let in_its_place = if only_the_package { &of_void } else { &app_id };
                assert_eq!(
                    apps.iter().map(|app| &app.id).collect::<Vec<_>>(),
                    [in_its_place],
                    "{case}"
                );
            }
            let removes = installed
                .filter(|_| is_added)
                .and_then(|row| remove_package_button(&row, &shelf));
            let removes = removes.map(|remove| remove.act);
            let question = (has_package && is_added).then(|| Act::Go(Route::Remove(of_void.clone())));
            assert_eq!(removes, question, "{case}");
            assert_eq!(shelf.stand_in(&of_void), of_void, "each is installed by itself: {case}");
            if let RowEnd::Button(install) = package_end("ghostty", &shelf) {
                assert_eq!(
                    (install.name.as_str(), install.act),
                    ("Install ghostty", to_install(&of_void, None)),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn the_package_of_that_very_name_comes_first_and_those_with_an_app_before_the_rest_of_their_rank() {
    let row = |name: &str, app: Option<&str>| {
        VoidRow::new(name.into(), "1_1".into(), "A browser".into()).with_apps(app.map(packaged), Vec::new())
    };
    let mut shelf = Shelf::default();
    shelf.take(Reading::Void(Loaded::Ready(vec![
        row("aurora", Some("Firefox")),
        row("firebird", None),
        row("firefox", Some("Firefox")),
        row("firefox-devel", Some("Firefox Tools")),
        row("firefox-esr", Some("Firefox")),
        row("firefox-i18n-de", None),
        row("firetools", Some("Firetools")),
        row("mail", None),
    ])));
    let names = |query| found(&shelf, query).1;
    assert_eq!(
        names("firefox"),
        ["firefox", "aurora", "firefox-esr", "firefox-i18n-de", "firefox-devel"]
    );
    assert_eq!(
        names("fire"),
        [
            "aurora",
            "firefox",
            "firefox-esr",
            "firetools",
            "firebird",
            "firefox-i18n-de",
            "firefox-devel"
        ]
    );
    assert_eq!(names("mail"), ["mail"]);
    let games = VoidRow::new("games".into(), "1_1".into(), "A collection".into());
    let many = (0..60).map(|at| row(&format!("net{at}"), Some("Net Tool")));
    shelf.take(Reading::Void(Loaded::Ready(
        many.chain([games.with_apps(None, vec!["Net".into()])]).collect(),
    )));
    assert_eq!(found(&shelf, "net").1[0], "games", "it has an app of that very name");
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
        prop::sample::select(vec![State::NotInstalled, State::Installed]),
    )
        .prop_map(|(id, name, line, words, packages, state)| AppItem {
            id: app(&id),
            name: name.to_uppercase(),
            line,
            words,
            packages,
            state,
            mine: Mine::No,
            from: From::Void,
            ..sample::own_recipe()
        })
}

fn any_shelf() -> impl Strategy<Value = Shelf> {
    let catalog = prop::collection::vec(catalog_app(), 0..6);
    let ends = prop::sample::select(vec!["", "-devel", "-dbg", "-32bit", "-doc"]);
    let app_name = "[A-Ca-c]{1,3}([ -][a-c]{1,3})?";
    let of_a_row = (
        "[a-c ]{0,6}",
        prop::option::of(app_name),
        prop::collection::vec(app_name, 0..3),
    );
    let void = prop::collection::btree_map((LETTERS, ends), of_a_row, 0..20);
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
        let void = void.into_iter().map(|((name, end), (line, app, others))| {
            VoidRow::new(name + end, "1_1".into(), line).with_apps(app.as_deref().map(packaged), others)
        });
        shelf.take(Reading::Void(if is_read {
            Loaded::Ready(void.collect())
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
            ..InstalledPackages::default()
        })));
        shelf
    })
}

fn are_in_the_names(query: &str, names: &[String]) -> bool {
    query
        .split_whitespace()
        .all(|part| names.iter().any(|name| name.contains(part)))
}

fn place(query: &str, names: &[&str]) -> u8 {
    let names: Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
    if names.iter().any(|name| name == query) {
        0
    } else if names.iter().any(|name| name.starts_with(query)) {
        1
    } else if are_in_the_names(query, &names) {
        2
    } else {
        3
    }
}

fn place_of(query: &str, row: &VoidRow) -> (bool, u8) {
    let has_it = row.apps().any(|app| app.to_lowercase() == query);
    let place = place(query, &[&row.item().name, &row.name]);
    (row.name != query, if has_it { 0 } else { place })
}

fn finds(found: &Results<'_>, shelf: &Shelf, row: &VoidRow) -> bool {
    let is_of_it = |app: &&AppItem| match &app.id {
        ItemId::App(_) if app.is_installed() => app.packages.contains(&row.name),
        ItemId::App(_) => app.packages.first() == Some(&row.name),
        id => id.name() == row.name,
    };
    let its_apps: Vec<_> = shelf.apps().filter(is_of_it).collect();
    if its_apps.is_empty() {
        found.packages.iter().any(|hit| hit.row == row)
    } else {
        its_apps.iter().all(|app| found.apps.contains(app))
    }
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

        let apps: Vec<u8> = whole.apps.iter().map(|app| place(&query, &[&app.name])).collect();
        prop_assert!(apps.is_sorted(), "{:?}", whole.apps);
        let is_side = |row: &VoidRow| {
            let ends = ["-devel", "-dbg", "-32bit", "-doc"];
            ends.iter().any(|end| row.name.ends_with(end)) && place_of(&query, row).1 != 0
        };
        let rows: Vec<&VoidRow> = whole.packages.iter().map(|hit| hit.row).collect();
        prop_assert!(rows.iter().map(|row| (is_side(row), place_of(&query, row))).is_sorted(), "{:?}", rows);
        for (before, after) in rows.iter().zip(&rows[rows.len().min(1)..]) {
            let of_one_rank = is_side(before) == is_side(after)
                && place_of(&query, before) == place_of(&query, after)
                && place_of(&query, after).1 < 2;
            prop_assert!(!of_one_rank || before.has_apps() || !after.has_apps(), "{:?}", rows);
        }

        let mut rows: Vec<ItemId> = whole.apps.iter().map(|app| app.id.clone()).collect();
        rows.extend(whole.packages.iter().map(|hit| package(&hit.row.name)));
        let each: BTreeSet<&ItemId> = rows.iter().collect();
        prop_assert_eq!(each.len(), rows.len());
        for app in &shelf.catalog {
            let its_rows = if app.is_installed() { app.packages.len() } else { 1 };
            for of_it in app.packages.iter().take(its_rows) {
                prop_assert!(!rows.contains(&package(of_it)), "{} is {}", of_it, app.name);
            }
        }
        for name in shelf.packages.ready().unwrap().iter().map(|row| &row.name) {
            prop_assert_eq!(shelf.all_packages().filter(|row| row.name == *name).count(), 1);
        }
        for row in shelf.all_packages() {
            let matches = place_of(&query, row).1 < 3 || row.line.contains(&query);
            prop_assert!(!matches || finds(&whole, &shelf, row), "{:?} is not found by {:?}", row, query);
        }
        for app in shelf.apps() {
            prop_assert!(place(&query, &[&app.name]) == 3 || whole.apps.contains(&app), "{:?}", app);
        }
    }

    #[test]
    fn every_package_is_found_by_any_part_of_its_own_name_and_of_that_of_each_app_in_it(
        shelf in any_shelf(),
        from in 0_usize..7,
        long in 1_usize..8,
    ) {
        for row in shelf.all_packages() {
            for name in row.apps().chain([row.name.as_str()]) {
                let part: String = name.chars().skip(from).take(long).collect();
                for typed in [name.to_owned(), name.to_uppercase(), part] {
                    if typed.trim().is_empty() {
                        continue;
                    }
                    let found = search(&shelf, &typed, usize::MAX);
                    prop_assert!(finds(&found, &shelf, row), "{:?} is not found by {:?}", row, typed);
                    let typed = typed.trim().to_lowercase();
                    let has_it = |app: &str| app.to_lowercase().contains(&typed);
                    let known_by = row.item().name;
                    let matched = row.apps().filter(|app| *app != known_by).any(has_it);
                    let line = row.line_with_apps(&typed);
                    let first = line.rsplit_once(" · With ").and_then(|(_, apps)| apps.split([',']).next());
                    let first = first.and_then(|names| names.split(" and ").next());
                    prop_assert!(!matched || first.is_some_and(has_it), "{:?} for {:?}", line, typed);
                }
            }
        }
    }
}

// SPDX-License-Identifier: MIT

use super::*;
use crowbaros_software::model::item::State;
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::shelf::{InstalledPackages, VoidRow};
use crowbaros_software::model::system::{SystemRow, Why};
use crowbaros_software::sample::{self, app, catalog, updates};

const STOPS_TRIED: usize = 7;

type Change = (&'static str, Vec<(Part, Reading)>);

fn package(name: &str) -> ItemId {
    ItemId::Package(name.into())
}

fn a_few_of_void() -> Reading {
    let few = ["krita", "notion", "spotifyd"].map(|name| VoidRow::new(name.into(), "1.0_1".into(), "A package".into()));
    Reading::Void(Loaded::Ready(few.into()))
}

fn a_few_installed() -> InstalledPackages {
    let mut there = sample::packages();
    let few = ["krita", "git", "mesa"];
    there.rows.retain(|row| few.contains(&row.name.as_str()));
    there
}

fn apps(is_there: impl Fn(&ItemId) -> bool) -> Reading {
    let mut apps = catalog(Path::new(""));
    let few = ["google-chrome", "spotify", "discord", "zed"].map(app);
    apps.retain(|app| few.contains(&app.id));
    for app in &mut apps {
        let there = is_there(&app.id);
        app.state = if there { State::Installed } else { State::NotInstalled };
        app.opens.take_if(|_| !there);
    }
    let warnings = Vec::new();
    Reading::Catalog { apps, warnings }
}

fn job(item: ItemId, name: &str, doing: Doing, how: Option<How>) -> JobView {
    JobView {
        item,
        name: name.into(),
        doing,
        ended: how.map(|how| Ended {
            how,
            why: (how == How::Failed).then(|| "No.".into()),
            notes: Vec::new(),
            printed: (how == How::Failed).then(|| "ERROR: no".into()),
        }),
        ..sample::installing()
    }
}

fn of_the_job(app: Option<JobView>) -> (Part, Reading) {
    (Part::Job, Reading::Job { app, updating: None })
}

fn as_it_was() -> Vec<(Part, Reading)> {
    let chrome = app("google-chrome");
    vec![
        (Part::Catalog, apps(|id| *id == chrome)),
        (Part::Packages, Reading::Packages(Loaded::Ready(a_few_installed()))),
        (Part::Void, a_few_of_void()),
        (Part::Updates, Reading::Updates(updates::ready(0))),
        (Part::Network, Reading::Network { online: true }),
        of_the_job(None),
    ]
}

fn changes() -> Vec<Change> {
    let nothing = |part, reading| vec![(part, reading)];
    let failed = || "It can't be read right now.".to_owned();
    let none = InstalledPackages::default();
    let warnings = Vec::new();
    vec![
        (
            "nothing is there any more",
            vec![
                (
                    Part::Catalog,
                    Reading::Catalog {
                        apps: Vec::new(),
                        warnings,
                    },
                ),
                (Part::Packages, Reading::Packages(Loaded::Ready(none.clone()))),
                (Part::Void, Reading::Void(Loaded::Ready(Vec::new()))),
                (Part::Updates, Reading::Updates(Default::default())),
            ],
        ),
        (
            "nothing is installed",
            vec![
                (Part::Catalog, apps(|_| false)),
                (Part::Packages, Reading::Packages(Loaded::Ready(none))),
            ],
        ),
        ("everything is installed", nothing(Part::Catalog, apps(|_| true))),
        (
            "the packages can't be read",
            nothing(Part::Packages, Reading::Packages(Loaded::Failed(failed()))),
        ),
        (
            "Void can't be read",
            nothing(Part::Void, Reading::Void(Loaded::Failed(failed()))),
        ),
        (
            "the network is gone",
            nothing(Part::Network, Reading::Network { online: false }),
        ),
        (
            "an install runs",
            vec![of_the_job(Some(job(app("spotify"), "Spotify", Doing::Install, None)))],
        ),
        (
            "an install failed",
            vec![of_the_job(Some(job(
                package("notion"),
                "notion",
                Doing::Install,
                Some(How::Failed),
            )))],
        ),
    ]
}

fn set(page: &mut Shown<'_>, readings: Vec<(Part, Reading)>) {
    for (part, reading) in readings {
        page.machine.set(part, reading);
    }
    page.win.run_until_parked();
}

fn go(page: &mut Shown<'_>, route: Route) {
    page.app.update_in(page.win, |app, w, cx| app.go(route, w, cx));
    page.win.run_until_parked();
}

fn stops(page: &mut Shown<'_>) -> Vec<(String, FocusHandle)> {
    page.keys("ctrl-l");
    let mut stops: Vec<(String, FocusHandle)> = Vec::new();
    loop {
        page.keys("tab");
        let focus = page.win.update(|w, cx| w.focused(cx)).unwrap();
        if stops.len() == STOPS_TRIED || stops.iter().any(|(_, seen)| *seen == focus) {
            return stops;
        }
        stops.push((page.focused(), focus));
    }
}

fn assert_it_is_somewhere(page: &mut Shown<'_>, before: &FocusHandle, at: &str) {
    let tree = page.tree();
    let focused = tree.controls.iter().find(|control| control.focused);
    let focused = focused.unwrap_or_else(|| panic!("{at}: the focus is nowhere"));
    assert!(!focused.name.is_empty(), "{at}: {:?} has no name", focused.role);
    let has_moved = page.win.update(|w, _| !before.is_focused(w));
    assert!(!(has_moved && focused.hidden), "{at}: {} cannot be seen", focused.name);
}

fn assert_the_focus_outlives_every_change(width: f32, cx: &mut TestAppContext) {
    for route in [
        Route::Discover(None),
        Route::Search,
        Route::Installed,
        Route::Updates,
        Route::System(Listed::Installed),
        Route::System(Listed::AllOfVoid),
        Route::Item(app("google-chrome")),
        Route::Item(app("spotify")),
        Route::Item(package("krita")),
        Route::Item(package("notion")),
        Route::Remove(app("google-chrome")),
        Route::Remove(package("krita")),
    ] {
        let mut page = shown(Opening::At(Route::Discover(None)), cx);
        page.resize(width, 660.);
        let (before, changes) = (as_it_was(), changes());
        let ready = |page: &mut Shown<'_>| {
            set(page, before.clone());
            if route == Route::Search && page.route() != Route::Search {
                page.keys("ctrl-l");
                page.win.simulate_input("spotify");
            }
            go(page, route.clone());
        };
        ready(&mut page);
        for (name, focus) in stops(&mut page) {
            for (what, readings) in &changes {
                ready(&mut page);
                page.win.update(|w, cx| {
                    w.focus(&focus, cx);
                    w.refresh();
                });
                page.win.run_until_parked();
                let at = format!("{route:?} at {width}, on {name:?}, when {what}");
                set(&mut page, readings.clone());
                assert_it_is_somewhere(&mut page, &focus, &at);
            }
        }
    }
}

#[gpui::test]
fn whatever_goes_the_focus_is_on_something_with_a_name_that_can_be_seen(cx: &mut TestAppContext) {
    assert_the_focus_outlives_every_change(940., cx);
}

#[gpui::test]
fn whatever_goes_in_a_narrow_window_the_focus_is_on_something_that_can_be_seen(cx: &mut TestAppContext) {
    assert_the_focus_outlives_every_change(460., cx);
}

#[gpui::test]
fn what_a_key_opens_leaves_the_focus_on_something_with_a_name(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.tab_to("Spotify");
    page.keys("enter");
    assert_eq!(page.focused(), "Spotify");
    assert_eq!(page.route(), Route::Item(app("spotify")));
    page.keys("tab");
    assert_eq!(page.focused(), "Install Spotify");
    page.keys("ctrl-1");
    assert_eq!(page.focused(), "Discover");
    page.keys("ctrl-4");
    page.tab_to("krita");
    page.keys("enter");
    assert_eq!(page.focused(), "krita");
    page.keys("shift-tab");
    assert_eq!(page.focused(), "Back to System packages");
    page.keys("enter");
    assert_eq!(page.focused(), "krita");
}

fn installed_by_hand(name: &str) -> SystemRow {
    SystemRow {
        name: name.into(),
        version: "4.0.4_1".into(),
        line: "Tabbed, tiling window manager".into(),
        why: Why::Added,
        needed_by: Vec::new(),
        unfinished: None,
        bytes: None,
    }
}

#[gpui::test]
fn what_is_installed_and_has_nothing_to_open_leaves_the_focus_on_its_name(cx: &mut TestAppContext) {
    let mut there = sample::packages();
    there.rows.push(installed_by_hand("notion"));
    let packages = (Part::Packages, Reading::Packages(Loaded::Ready(there)));
    let mut apps = catalog(Path::new(""));
    apps.iter_mut().find(|item| item.id == app("spotify")).unwrap().state = State::Installed;
    let warnings = Vec::new();
    let catalog = (Part::Catalog, Reading::Catalog { apps, warnings });
    for (id, name, after) in [
        (package("notion"), "notion", packages),
        (app("spotify"), "Spotify", catalog),
    ] {
        let mut page = shown(Opening::At(Route::Item(id.clone())), cx);
        page.tab_to(&format!("Install {name}"));
        page.keys("enter");
        page.job(Some(job(id.clone(), name, Doing::Install, None)));
        assert_eq!(page.focused(), format!("Cancel Installing {name}"));
        let over = of_the_job(Some(job(id, name, Doing::Install, Some(How::Done))));
        set(&mut page, vec![after, over]);
        assert_eq!(page.focused(), name);
        page.keys("tab");
        assert_eq!(page.focused(), format!("Remove {name}…"));
    }
}

#[gpui::test]
fn the_last_app_that_goes_leaves_the_focus_on_what_the_empty_page_offers(cx: &mut TestAppContext) {
    let chrome = app("google-chrome");
    let mut page = shown(Opening::At(Route::Installed), cx);
    let none = Reading::Packages(Loaded::Ready(InstalledPackages::default()));
    set(
        &mut page,
        vec![(Part::Packages, none), (Part::Catalog, apps(|id| *id == chrome))],
    );
    page.tab_to("Remove Google Chrome…");
    page.keys("enter tab enter");
    page.job(Some(job(chrome.clone(), "Google Chrome", Doing::Remove, None)));
    let over = of_the_job(Some(job(chrome, "Google Chrome", Doing::Remove, Some(How::Done))));
    set(&mut page, vec![(Part::Catalog, apps(|_| false)), over]);
    assert_eq!(page.focused(), "Browse apps");
}

#[gpui::test]
fn a_question_that_opens_before_its_package_is_known_has_the_focus_on_cancel_once_it_is_there(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let loading = vec![
        (Part::Void, Reading::Void(Loaded::Loading)),
        (Part::Packages, Reading::Packages(Loaded::Loading)),
    ];
    for by_key in [false, true] {
        go(&mut page, Route::Discover(None));
        set(&mut page, loading.clone());
        if by_key {
            page.keys("ctrl-l");
        }
        go(&mut page, Route::Remove(package("krita")));
        if by_key {
            assert_eq!(page.focused(), "Back to Discover");
        }
        page.reads(Part::Packages, Reading::Packages(Loaded::Ready(sample::packages())));
        page.tree().assert_visible(Role::Heading, "Remove krita?");
        assert_eq!(page.focused(), "Cancel", "{by_key}");
    }
}

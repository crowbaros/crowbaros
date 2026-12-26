// SPDX-License-Identifier: MIT

use super::*;
use crowbaros_software::model::act::Tab;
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
        Route::Discover(Some(Tab::WebApps)),
        Route::Website,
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
    assert_eq!(page.focused(), "Krita");
    page.keys("shift-tab");
    assert_eq!(page.focused(), "Back to System packages");
    page.keys("enter");
    assert_eq!(page.focused(), "krita");
}

#[gpui::test]
fn a_page_s_own_keys_leave_the_focus_on_something_with_a_name(cx: &mut TestAppContext) {
    let pages = [
        ("ctrl-1", Route::Discover(None), "Discover"),
        ("ctrl-2", Route::Installed, "Installed"),
        ("ctrl-3", Route::Updates, "Check again"),
        ("ctrl-4", Route::System(Listed::Installed), "System packages"),
    ];
    for width in [940., 460.] {
        let named = |name: &str| match name {
            "Check again" => name.to_owned(),
            _ if width < 704. => format!("Pages: {name}"),
            _ => name.to_owned(),
        };
        for (_, from, _) in &pages {
            for (keys, to, name) in &pages {
                let mut page = shown(Opening::At(from.clone()), cx);
                page.resize(width, 660.);
                assert_eq!(page.focused(), "");
                page.keys(keys);
                assert_eq!(page.route(), *to);
                assert_eq!(page.focused(), named(name), "{keys} from {from:?} at {width}");
            }
        }
    }
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    for (keys, _, name) in &pages {
        page.click(Role::Tab, "Installed");
        page.click(Role::Tab, "Discover");
        assert_eq!(page.focused(), "");
        page.keys(keys);
        assert_eq!(page.focused(), *name, "{keys} after a click");
    }
}

fn confirm_the_removal(page: &mut Shown<'_>, name: &str) {
    page.tab_to(&format!("Remove {name}…"));
    page.keys("enter tab enter");
}

#[gpui::test]
fn a_removal_confirmed_from_an_item_s_page_hands_the_focus_to_its_cancel(cx: &mut TestAppContext) {
    let mut own = catalog(Path::new(""));
    let discord = own.iter_mut().find(|item| item.id == app("discord")).unwrap();
    discord.state = State::Installed;
    discord.opens = None;
    let warnings = Vec::new();
    let own = Reading::Catalog { apps: own, warnings };
    for (id, name) in [
        (package("krita"), "krita"),
        (app("discord"), "Discord"),
        (app("google-chrome"), "Google Chrome"),
    ] {
        for keys in ["", "tab", "shift-tab"] {
            let mut page = shown(Opening::At(Route::Item(id.clone())), cx);
            page.reads(Part::Catalog, own.clone());
            confirm_the_removal(&mut page, name);
            assert_eq!(page.route(), Route::Item(id.clone()));
            page.keys(keys);
            let before = page.focused();
            assert!(!before.is_empty());
            page.job(Some(job(id.clone(), name, Doing::Remove, None)));
            let stays = before.starts_with("Back to");
            let cancel = format!("Cancel Removing {name}");
            assert_eq!(page.focused(), if stays { before } else { cancel }, "{name}, {keys:?}");
        }
    }
}

#[gpui::test]
fn nothing_starts_from_the_yes_to_a_removal_until_its_job_is_there(cx: &mut TestAppContext) {
    for (name, id) in [("Google Chrome", app("google-chrome")), ("Signal", app("signal"))] {
        let (open, removing) = (format!("Open {name}"), format!("Removing {name}"));
        for (route, rests_on) in [(Route::Item(id.clone()), name), (Route::Installed, removing.as_str())] {
            let mut page = shown(Opening::At(route.clone()), cx);
            confirm_the_removal(&mut page, name);
            assert_eq!((page.route(), page.focused().as_str()), (route.clone(), rests_on));
            page.machine.asked();
            for keys in ["enter", "space", "tab enter", "shift-tab shift-tab enter"] {
                page.keys(keys);
                let asked = page.machine.asked();
                let starts = |asked: &Asked| matches!(asked, Asked::Open(_) | Asked::Start(_));
                assert!(!asked.iter().any(starts), "{keys}: {asked:?}");
            }
            go(&mut page, route.clone());
            assert!(page.tree().find(Role::Button, &open).is_none());
            page.job(Some(job(id.clone(), name, Doing::Remove, None)));
            page.job(Some(job(id.clone(), name, Doing::Remove, Some(How::CalledOff))));
            page.tree().assert_visible(Role::Button, &open);

            let mut page = shown(Opening::At(route), cx);
            page.machine.refuse("Spotify is being installed.");
            confirm_the_removal(&mut page, name);
            page.tree().assert_visible(Role::Button, &open);
        }
    }
}

#[gpui::test]
fn only_the_removal_that_was_confirmed_takes_the_focus(cx: &mut TestAppContext) {
    let krita = package("krita");
    let mut other = job(krita.clone(), "krita", Doing::Remove, None);
    other.job = "1798211100-8".into();
    let mut page = shown(Opening::At(Route::Item(krita.clone())), cx);
    confirm_the_removal(&mut page, "krita");
    page.job(Some(job(krita.clone(), "krita", Doing::Remove, Some(How::CalledOff))));
    page.job(Some(other.clone()));
    assert_eq!(page.focused(), "Krita");

    let mut page = shown(Opening::At(Route::Item(krita)), cx);
    page.machine.refuse("Spotify is being installed.");
    confirm_the_removal(&mut page, "krita");
    assert_eq!(page.focused(), "Krita");
    page.job(Some(other));
    assert_eq!(page.focused(), "Krita");
}

#[gpui::test]
fn back_has_the_row_that_led_away_however_far_it_was_scrolled(cx: &mut TestAppContext) {
    for (name, leaves, back) in [
        ("krita", "enter", "alt-left"),
        ("krita", "ctrl-1", "alt-left"),
        ("Remove krita…", "enter", "escape"),
    ] {
        let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
        page.tab_to(name);
        page.app.update_in(page.win, |app, _, cx| {
            app.scroll.set_offset(gpui::point(px(0.), px(-9000.)));
            cx.notify();
        });
        page.win.run_until_parked();
        page.keys(leaves);
        assert_ne!(page.route(), Route::System(Listed::Installed));
        page.keys(back);
        assert_eq!(page.route(), Route::System(Listed::Installed));
        assert_eq!(page.focused(), name, "{leaves}");
        page.tree().assert_visible(Role::Link, "krita");
    }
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

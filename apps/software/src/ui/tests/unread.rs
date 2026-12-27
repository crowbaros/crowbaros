// SPDX-License-Identifier: MIT

use super::*;
use crowbar_actions::software::INCOMPLETE_RESULTS;
use crowbar_ui::crowbar_theme::typography::TextSize;
use crowbaros_software::model::item::{Mine, State};
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::system::READING;
use crowbaros_software::sample::updates::{left, ready};
use crowbaros_software::sample::{self, app, catalog, own_recipe};

const CANNOT: &str = "The installed packages can't be read right now.";

pub(super) fn catalog_and(own: Option<crowbaros_software::model::item::AppItem>) -> Reading {
    let mut apps = catalog(Path::new(""));
    apps.extend(own);
    Reading::Catalog {
        apps,
        warnings: Vec::new(),
    }
}

fn go(page: &mut Shown<'_>, route: Route) {
    page.app.update_in(page.win, |app, w, cx| app.go(route, w, cx));
    page.win.run_until_parked();
}

fn failed(why: &str) -> JobView {
    JobView {
        ended: Some(Ended {
            how: How::Failed,
            why: Some(why.into()),
            notes: Vec::new(),
            printed: None,
        }),
        ..sample::installing()
    }
}

#[gpui::test]
fn a_failure_that_an_update_cures_leads_to_updates_from_every_page_but_that_one(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.job(Some(failed(
        "The system has to be updated first. Open Updates to do that, then try again.",
    )));
    for from in [Route::Installed, Route::Item(app("spotify"))] {
        go(&mut page, from);
        page.tab_to("See updates");
        page.keys("enter");
        assert_eq!(page.route(), Route::Updates);
        let tree = page.tree();
        tree.assert_visible(Role::Button, "Dismiss Spotify wasn't installed");
        assert!(tree.find(Role::Button, "See updates").is_none());
    }
}

#[gpui::test]
fn one_button_leads_to_updates_where_a_failure_and_the_way_back_to_a_snapshot_both_do(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    let krita = ItemId::Package("krita".into());
    page.job(Some(JobView {
        item: krita.clone(),
        name: "krita".into(),
        ..failed("The system has to be updated first. Open Updates to do that, then try again.")
    }));
    let mut leading = |goes_back: bool| {
        page.app.update_in(page.win, |app, _, cx| {
            app.shelf.goes_back = goes_back;
            cx.notify();
        });
        [
            Route::Installed,
            Route::Item(krita.clone()),
            Route::Item(app("spotify")),
            Route::Updates,
        ]
        .map(|route| {
            go(&mut page, route);
            let tree = page.tree();
            let leads = |control: &&crowbar_ui::TreeControl| control.name == "See updates";
            tree.controls.iter().filter(leads).count()
        })
    };
    assert_eq!(leading(false), [1, 1, 1, 0]);
    assert_eq!(leading(true), [1, 1, 1, 0]);
}

#[gpui::test]
fn nothing_is_offered_for_install_until_it_is_known_what_is_there(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let no_install = |page: &mut Shown<'_>, name: &str| {
        let install = format!("Install {name}");
        assert!(page.tree().find(Role::Button, &install).is_none(), "{install}");
    };
    for (reading, role, words) in [
        (Loaded::Loading, Role::Status, READING),
        (Loaded::Failed(CANNOT.into()), Role::Alert, CANNOT),
    ] {
        page.reads(Part::Packages, Reading::Packages(reading));
        for name in ["git", "notion"] {
            go(&mut page, Route::Item(ItemId::Package(name.into())));
            page.tree().assert_visible(role, words);
            no_install(&mut page, name);
            let tested = crowbaros_software::model::search::NOT_TESTED;
            assert!(page.tree().find(Role::Label, tested).is_none());
        }
        go(&mut page, Route::Remove(ItemId::Package("krita".into())));
        let tree = page.tree();
        tree.assert_visible(Role::Status, words);
        assert!(tree.assert_visible(Role::Button, "Remove krita").disabled);
        go(&mut page, Route::System(Listed::AllOfVoid));
        page.tree().assert_visible(role, words);
        no_install(&mut page, "krita");
        go(&mut page, Route::Installed);
        page.tree().assert_visible(role, words);
        page.keys("ctrl-l");
        page.win.simulate_input("krita");
        page.win.run_until_parked();
        page.tree().assert_visible(role, words);
        no_install(&mut page, "krita");
        page.keys("escape");
    }
    go(&mut page, Route::Item(ItemId::Package("git".into())));
    page.machine
        .set(Part::Void, Reading::Void(Loaded::Ready(sample::void())));
    page.click(Role::Button, "Try again");
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(sample::packages())));
    no_install(&mut page, "git");
    go(&mut page, Route::Item(ItemId::Package("notion".into())));
    page.tree().assert_visible(Role::Button, "Install notion");
}

#[gpui::test]
fn a_partial_list_keeps_the_packages_that_answered_and_never_proves_one_is_absent(cx: &mut TestAppContext) {
    use crowbaros_software::model::search::NOT_FOUND;

    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.app.update_in(page.win, |app, w, cx| {
        app.take(Reading::PartialVoid(sample::void()), w, cx);
    });
    page.keys("ctrl-l");
    page.win.simulate_input("calibre");
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Alert, INCOMPLETE_RESULTS);
    page.tab_to("Calibre (calibre)");
    page.keys("enter");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "Calibre");
    tree.assert_visible(Role::Status, INCOMPLETE_RESULTS);
    tree.assert_visible(Role::Button, "Install calibre");

    let absent = ItemId::Package("absent".into());
    go(&mut page, Route::Item(absent));
    page.tree().assert_visible(Role::Alert, INCOMPLETE_RESULTS);
    page.keys("ctrl-l");
    page.win.simulate_input("nothing-has-this-name");
    page.win.run_until_parked();
    let tree = page.tree();
    tree.assert_visible(Role::Alert, INCOMPLETE_RESULTS);
    assert!(tree.find(Role::Status, NOT_FOUND).is_none());
    tree.assert_visible(Role::Button, "Ask the Agent to find it");
    page.click(Role::Button, "Try again");
    let tree = page.tree();
    tree.assert_visible(Role::Status, NOT_FOUND);
    assert!(tree.find(Role::Alert, INCOMPLETE_RESULTS).is_none());
}

#[gpui::test]
fn all_of_void_explains_both_missing_repositories_and_unread_installations(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::AllOfVoid)), cx);
    page.reads(Part::Void, Reading::PartialVoid(sample::void()));
    page.reads(Part::Packages, Reading::Packages(Loaded::Failed(CANNOT.into())));
    let tree = page.tree();
    tree.assert_visible(Role::Alert, INCOMPLETE_RESULTS);
    tree.assert_visible(Role::Alert, CANNOT);
    go(&mut page, Route::Item(ItemId::Package("local-only".into())));
    let tree = page.tree();
    tree.assert_visible(Role::Alert, INCOMPLETE_RESULTS);
    tree.assert_visible(Role::Alert, CANNOT);
    page.app.update_in(page.win, |app, w, cx| {
        app.act(Act::Retry(Part::Void), w, cx);
        assert_eq!(app.shelf.full_index(), Loaded::Loading);
        assert!(app.shelf.void.ready().is_some());
    });
}

#[gpui::test]
fn a_repository_can_stop_answering_after_the_search(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let id = ItemId::Package("notion".into());
    let Some(Details::Package(mut details)) = sample::details(&id) else {
        panic!("expected a package");
    };
    details.package.incomplete = true;
    page.machine.say(id.clone(), Ok(Details::Package(details)));
    go(&mut page, Route::Item(id));
    let tree = page.tree();
    tree.assert_visible(Role::Status, INCOMPLETE_RESULTS);
    tree.assert_visible(Role::Button, "Install notion");
    tree.assert_visible(Role::Group, "Download: 4.0 MB");
}

#[gpui::test]
fn what_an_install_brings_is_looked_up_once_it_is_known_that_it_is_not_there(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let id = ItemId::Package("notion".into());
    page.reads(Part::Void, Reading::Void(Loaded::Loading));
    page.machine.say(id.clone(), Err("There is no such package.".into()));
    go(&mut page, Route::Item(id.clone()));
    page.machine.asked();
    page.machine
        .say(id.clone(), sample::details(&id).ok_or_else(String::new));
    page.reads(Part::Void, Reading::Void(Loaded::Ready(sample::void())));
    let show = |release| Asked::Show {
        id: id.clone(),
        release,
    };
    assert_eq!(page.machine.asked(), [show(false), show(true)]);
    let tree = page.tree();
    tree.assert_visible(Role::Group, "Download: 4.0 MB");
    assert!(tree.find(Role::Alert, "There is no such package.").is_none());
}

#[gpui::test]
fn an_app_whose_recipe_comes_later_no_longer_says_that_there_is_none(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let id = own_recipe().id;
    let why = "There is no such app.";
    page.machine.say(id.clone(), Err(why.into()));
    go(&mut page, Route::Item(id.clone()));
    page.machine
        .say(id.clone(), sample::details(&id).ok_or_else(String::new));
    page.reads(Part::Catalog, catalog_and(Some(own_recipe())));
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "LocalSend");
    assert!(tree.find(Role::Alert, why).is_none());
}

#[gpui::test]
fn the_question_names_an_own_recipe_apart_from_a_shipped_one(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let there = crowbaros_software::model::item::AppItem {
        state: State::Installed,
        ..own_recipe()
    };
    page.reads(Part::Catalog, catalog_and(Some(there)));
    go(&mut page, Route::Remove(app("localsend")));
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "Remove LocalSend (localsend)?");
    tree.assert_visible(Role::Button, "Remove LocalSend (localsend)");
}

#[gpui::test]
fn a_discarded_recipe_goes_to_the_trash_and_leads_back(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.reads(Part::Catalog, catalog_and(Some(own_recipe())));
    go(&mut page, Route::Item(app("localsend")));
    page.tab_to("Discard recipe LocalSend (localsend)");
    page.machine.asked();
    page.keys("enter");
    assert_eq!(page.machine.asked(), [Asked::Discard("localsend".into())]);
    page.reads(Part::Catalog, catalog_and(None));
    assert_eq!(page.route(), Route::Installed);
    page.tree()
        .assert_visible(Role::Status, "localsend.toml is in the Trash.");
}

#[gpui::test]
fn a_shipped_recipe_stands_where_the_discarded_one_did(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let mut apps = catalog(Path::new(""));
    let zed = apps.iter_mut().find(|item| item.id == app("zed")).unwrap();
    zed.mine = Mine::Own { replaces_shipped: true };
    let warnings = Vec::new();
    page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
    go(&mut page, Route::Item(app("zed")));
    page.tab_to("Discard recipe Zed (zed)");
    page.keys("enter");
    page.reads(Part::Catalog, catalog_and(None));
    assert_eq!(page.route(), Route::Item(app("zed")));
    page.tree().assert_visible(Role::Button, "Install Zed");
    page.tree().assert_visible(Role::Status, "zed.toml is in the Trash.");
    assert_eq!(page.focused(), "Back to Discover");
}

#[gpui::test]
fn what_is_gone_leads_back_and_the_result_of_its_removal_is_still_said(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    let there = crowbaros_software::model::item::AppItem {
        mine: Mine::No,
        state: State::Installed,
        revision: None,
        ..own_recipe()
    };
    page.reads(Part::Catalog, catalog_and(Some(there)));
    go(&mut page, Route::Item(app("localsend")));
    let note = "Slack needs x, which went with localsend.";
    page.machine.asked();
    page.job(Some(JobView {
        item: app("localsend"),
        name: "LocalSend".into(),
        doing: Doing::Remove,
        ended: Some(Ended {
            how: How::Done,
            why: None,
            notes: vec![note.into()],
            printed: None,
        }),
        ..sample::installing()
    }));
    page.reads(Part::Catalog, catalog_and(None));
    assert_eq!(page.route(), Route::Installed);
    page.tree()
        .assert_visible(Role::Alert, &format!("LocalSend is removed. {note}"));
    let asked = page.machine.asked();
    assert!(!asked.iter().any(|asked| matches!(asked, Asked::Seen(_))), "{asked:?}");

    go(&mut page, Route::Item(app("localsend")));
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "localsend isn't here");
    tree.assert_visible(Role::Alert, &format!("LocalSend is removed. {note}"));
    page.click(Role::Button, "Back to Installed");
    assert_eq!(page.route(), Route::Installed);
}

#[gpui::test]
fn updates_shows_what_the_sidebar_counts_and_waits_for_the_network(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Updates), cx);
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    page.reads(Part::Updates, Reading::Updates(ready(now)));
    page.tree().assert_visible(Role::Link, "Google Chrome");
    page.reads(Part::Updates, Reading::Updates(left(now)));
    let tree = page.tree();
    tree.assert_visible(Role::Tab, "Updates, 1 ready");
    tree.assert_visible(Role::Link, "Ghostty");
    assert!(tree.find(Role::Link, "Google Chrome").is_none());
    for online in [false, true] {
        page.reads(Part::Network, Reading::Network { online });
        let tree = page.tree();
        for button in ["Update everything", "Check again"] {
            assert_eq!(tree.assert_visible(Role::Button, button).disabled, !online, "{button}");
        }
    }
}

#[gpui::test]
fn a_page_has_room_whatever_is_said_above_it(cx: &mut TestAppContext) {
    let why = "The download of spotify-client_1.3.4.258.gc60b10b0946a_amd64.deb did not match the checksum that Spotify publishes for it, so it was not installed.";
    for route in [Route::Installed, Route::Updates] {
        let mut page = shown(Opening::At(route.clone()), cx);
        page.job(Some(failed(why)));
        page.reads(Part::Network, Reading::Network { online: false });
        for text in [13, 20] {
            page.win.update(|_, cx| {
                page.app.update(cx, |app, cx| {
                    app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                    let palette = app.pen.p;
                    app.updates.update(cx, |updates, _| updates.wear(palette));
                    cx.notify();
                });
            });
            for (width, height) in [(1120., 760.), (1120., 440.), (460., 760.), (440., 440.), (440., 340.)] {
                page.resize(width, height);
                let at = format!("{route:?} {text}px {width}x{height}");
                let seen = page.win.update(|_, cx| {
                    let app = page.app.read(cx);
                    app.scroll_shown(cx).bounds().size.height
                });
                assert!(seen >= px(140.), "{at}: {seen:?}");
                page.keys("ctrl-l");
                page.tab_to("Dismiss Spotify wasn't installed");
                page.tree()
                    .assert_visible(Role::Button, "Dismiss Spotify wasn't installed");
            }
        }
    }
}

#[gpui::test]
fn whatever_blocks_an_install_is_shown_beside_every_page(cx: &mut TestAppContext) {
    use crowbaros_software::model::job::Underway;
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let updating = Underway {
        stage: "Downloading",
        percent: Some(53),
    };
    page.reads(
        Part::Job,
        Reading::Job {
            app: None,
            updating: Some(updating),
        },
    );
    assert!(page.tree().assert_visible(Role::Button, "Install Brave").disabled);
    page.click(Role::Button, "Updating everything, Downloading · 53%");
    assert_eq!(page.route(), Route::Updates);
    let tree = page.tree();
    let name = "Updating everything, Downloading · 53%";
    assert!(tree.find(Role::Button, name).is_none(), "the page itself says so");
    page.keys("ctrl-1");
    page.resize(440., 760.);
    page.tree()
        .assert_visible(Role::Button, "Pages: Discover. Updating everything · 53%");
    page.job(Some(sample::installing()));
    page.tree()
        .assert_visible(Role::Button, "Pages: Discover. Installing Spotify · 62%");
}

#[gpui::test]
fn the_latest_release_is_looked_up_only_for_an_app_that_can_be_installed(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    for (route, looks_up) in [
        (Route::Item(app("spotify")), &[false, true][..]),
        (Route::Item(app("google-chrome")), &[false]),
        (Route::Remove(app("google-chrome")), &[false]),
        (Route::Item(ItemId::Package("notion".into())), &[false, true]),
        (Route::Item(ItemId::Package("krita".into())), &[false]),
    ] {
        page.machine.asked();
        go(&mut page, route.clone());
        let asked: Vec<bool> = page
            .machine
            .asked()
            .iter()
            .map(|asked| matches!(asked, Asked::Show { release: true, .. }))
            .collect();
        assert_eq!(asked, looks_up, "{route:?}");
    }
}

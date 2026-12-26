// SPDX-License-Identifier: MIT
//! Apps from Void's packages: from the install to the step that is the person's
//! own, by keyboard.

use super::*;
use crowbar_actions::job::NextStep;
use crowbaros_software::model::item::State;
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::setup::{READY, SET_UP_FIRST};
use crowbaros_software::model::shelf::InstalledApp;
use crowbaros_software::sample::{self, app, catalog};

const SAYS: &str = "One step left. Sign in to add this machine to your network.";
const IN_THE_BROWSER: &str = "It goes on in your browser. Come back here once you are done.";
const IS_RUNNING: &str = "Tailscale is installed and running";
const SIGN_IN: &str = "Sign in, Tailscale";
const FINISH: &str = "Finish setup of Tailscale";

fn tailscale() -> ItemId {
    app("tailscale")
}

fn there(is_there: bool) -> Reading {
    let mut apps = catalog(Path::new(""));
    let tailscale = apps.iter_mut().find(|item| item.id == tailscale()).unwrap();
    tailscale.state = if is_there {
        State::Installed
    } else {
        State::NotInstalled
    };
    let warnings = Vec::new();
    Reading::Catalog { apps, warnings }
}

fn listed(setup_unfinished: bool) -> Reading {
    Reading::Installed(Loaded::Ready(vec![InstalledApp {
        name: "tailscale".into(),
        version: Some("1.106.4_1".into()),
        bytes: None,
        setup_unfinished,
    }]))
}

fn told(is_unfinished: bool) -> Said<Details> {
    let Some(Details::App(mut app)) = sample::details(&tailscale()) else {
        panic!("Tailscale is an app of the catalog");
    };
    app.installed = true;
    app.missing_packages.clear();
    let setup = app.setup.as_mut().unwrap();
    setup.unfinished = is_unfinished;
    if is_unfinished {
        setup.services_off = setup.services.clone();
    }
    Ok(Details::App(app))
}

fn installing(how: Option<How>) -> JobView {
    let why = |how: How| (how != How::Done).then(|| "The service did not start.".into());
    JobView {
        item: tailscale(),
        name: "Tailscale".into(),
        ended: how.map(|how| Ended {
            how,
            why: why(how),
            notes: Vec::new(),
            printed: None,
        }),
        next: (how == Some(How::Done)).then(|| NextStep {
            label: "Sign in".into(),
            says: SAYS.into(),
        }),
        ..sample::installing()
    }
}

fn installed(cx: &mut TestAppContext, is_unfinished: bool) -> Shown<'_> {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.machine.say(tailscale(), told(is_unfinished));
    page.reads(Part::Catalog, there(true));
    page.machine.asked();
    open(&mut page, Route::Item(tailscale()));
    page
}

fn open(page: &mut Shown<'_>, route: Route) {
    page.app.update_in(page.win, |app, w, cx| app.go(route, w, cx));
    page.win.run_until_parked();
}

fn comes_back(page: &mut Shown<'_>) {
    page.win.deactivate_window();
    page.win.run_until_parked();
    page.win.update(|w, _| w.activate_window());
    page.win.run_until_parked();
}

fn ends(page: &mut Shown<'_>, how: How, is_unfinished: bool) {
    page.machine.say(tailscale(), told(is_unfinished));
    page.machine.set(Part::Catalog, there(true));
    page.job(Some(installing(Some(how))));
}

fn has(page: &mut Shown<'_>, role: Role, name: &str) -> bool {
    page.tree().find(role, name).is_some()
}

fn show() -> Asked {
    Asked::Show {
        id: tailscale(),
        release: false,
    }
}

#[gpui::test]
fn one_yes_leads_to_the_sign_in_and_the_page_sees_that_it_is_done_all_by_keyboard(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(tailscale())), cx);
    let tree = page.tree();
    tree.assert_visible(
        Role::Group,
        "Also does: Turns on the tailscaled service, so it runs from startup",
    );
    tree.assert_visible(
        Role::Group,
        "Needs: Your yes once, for the install and the service together",
    );
    page.tab_to("Install Tailscale");
    page.keys("enter");
    page.job(Some(installing(None)));
    assert_eq!(page.focused(), "Cancel Installing Tailscale");
    ends(&mut page, How::Done, false);
    assert_eq!(page.focused(), SIGN_IN, "it has the place of Install");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, IS_RUNNING);
    tree.assert_visible(Role::Status, SAYS);

    page.machine.asked();
    page.keys("enter");
    let begin = Asked::BeginStep("tailscale".into());
    assert_eq!(page.machine.asked(), [begin, show()]);
    page.tree().assert_visible(Role::Status, IN_THE_BROWSER);
    assert_eq!(page.focused(), SIGN_IN, "the page can be asked for again");

    comes_back(&mut page);
    let is_done = Asked::IsStepDone("tailscale".into());
    assert_eq!(page.machine.asked(), [is_done.clone(), show()]);
    page.tree().assert_visible(Role::Status, IN_THE_BROWSER);

    page.machine.step("tailscale", Ok(true));
    comes_back(&mut page);
    let seen = Asked::Seen(sample::installing().job);
    assert_eq!(page.machine.asked(), [is_done, show(), seen]);
    page.tree().assert_visible(Role::Status, READY);
    assert!(!has(&mut page, Role::Button, SIGN_IN) && !has(&mut page, Role::Heading, IS_RUNNING));
    assert_eq!(page.focused(), "Tailscale");
    page.keys("tab");
    assert_eq!(page.focused(), "Remove Tailscale…");
}

#[gpui::test]
fn the_sign_in_has_the_focus_in_whatever_order_the_app_is_read_again(cx: &mut TestAppContext) {
    for catalog_is_last in [false, true] {
        let mut page = shown(Opening::At(Route::Item(tailscale())), cx);
        page.tab_to("Install Tailscale");
        page.keys("enter");
        page.job(Some(installing(None)));
        page.machine.say(tailscale(), told(false));
        if !catalog_is_last {
            page.reads(Part::Catalog, there(true));
        }
        page.job(Some(installing(Some(How::Done))));
        page.reads(Part::Catalog, there(true));
        assert_eq!(page.focused(), SIGN_IN, "the catalog is last: {catalog_is_last}");
    }
}

#[gpui::test]
fn a_step_that_is_done_already_is_not_mentioned_and_one_that_cannot_be_told_is_offered(cx: &mut TestAppContext) {
    for (answer, is_offered) in [(Ok(true), false), (Ok(false), true), (Err("No.".into()), true)] {
        let mut page = shown(Opening::At(Route::Discover(None)), cx);
        page.machine.step("tailscale", answer);
        page.machine.say(tailscale(), told(false));
        page.reads(Part::Catalog, there(true));
        page.machine.asked();
        open(&mut page, Route::Item(tailscale()));
        let is_done = Asked::IsStepDone("tailscale".into());
        assert_eq!(page.machine.asked(), [show(), is_done, show()]);
        assert_eq!(has(&mut page, Role::Button, SIGN_IN), is_offered);
        assert!(!has(&mut page, Role::Status, READY), "the person did nothing here");
        open(&mut page, Route::Item(app("google-chrome")));
        page.machine.asked();
        comes_back(&mut page);
        assert_eq!(page.machine.asked(), [], "no other app has a step");
    }
}

#[gpui::test]
fn a_step_that_is_done_ends_a_setup_that_was_unfinished(cx: &mut TestAppContext) {
    let mut page = installed(cx, true);
    assert!(has(&mut page, Role::Button, FINISH));
    page.machine.step("tailscale", Ok(true));
    page.machine.say(tailscale(), told(false));
    comes_back(&mut page);
    assert!(!has(&mut page, Role::Button, FINISH) && !has(&mut page, Role::Button, SIGN_IN));
}

#[gpui::test]
fn a_step_that_cannot_begin_says_so_and_a_setup_that_no_longer_holds_comes_first(cx: &mut TestAppContext) {
    let why = "Tailscale gave no page to go on at. Try again in a while.";
    for (is_unfinished, says, focused) in [(false, why, SIGN_IN), (true, SET_UP_FIRST, FINISH)] {
        let mut page = installed(cx, false);
        page.tab_to(SIGN_IN);
        page.machine.step("tailscale", Err(why.into()));
        page.machine.say(tailscale(), told(is_unfinished));
        page.keys("enter");
        page.tree().assert_visible(Role::Alert, says);
        assert_eq!(page.focused(), focused);
        page.machine.asked();
        page.keys("enter");
        let asked = page.machine.asked();
        let begins = matches!(asked[0], Asked::BeginStep(_));
        let finishes = matches!(&asked[0], Asked::Start(JobRequest::Install { name, .. }) if name == "tailscale");
        assert_eq!((begins, finishes), (!is_unfinished, is_unfinished), "{asked:?}");
    }
}

#[gpui::test]
fn a_setup_that_failed_says_what_is_left_and_finishing_it_leads_on_to_the_sign_in(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(tailscale())), cx);
    page.tab_to("Install Tailscale");
    for how in [How::Failed, How::CutShort, How::CalledOff] {
        page.keys("enter");
        page.job(Some(installing(None)));
        assert_eq!(page.focused(), "Cancel Installing Tailscale");
        ends(&mut page, how, true);
        let tree = page.tree();
        tree.assert_visible(Role::Heading, "Tailscale isn't fully set up");
        let role = if how == How::CalledOff {
            Role::Label
        } else {
            Role::Alert
        };
        tree.assert_visible(role, "The service did not start. Its service is off.");
        assert!(tree.find(Role::Button, SIGN_IN).is_none());
        assert_eq!(page.focused(), FINISH, "{how:?}");
    }
    page.keys("enter");
    page.job(Some(installing(None)));
    ends(&mut page, How::Done, false);
    assert_eq!(page.focused(), SIGN_IN);
}

#[gpui::test]
fn an_install_from_a_list_leads_to_the_sign_in_from_wherever_the_person_is(cx: &mut TestAppContext) {
    let words = format!("Tailscale is installed. {SAYS}");
    for (width, dismisses) in [(940., false), (460., false), (940., true)] {
        let mut page = shown(Opening::At(Route::Discover(None)), cx);
        page.resize(width, 660.);
        page.tab_to("Install Tailscale");
        page.keys("enter");
        page.job(Some(installing(None)));
        assert_eq!(page.focused(), "Installing Tailscale");
        assert!(!has(&mut page, Role::Status, &words));
        ends(&mut page, How::Done, false);
        assert_eq!(page.focused(), "Tailscale", "its name in the list");
        page.keys("ctrl-2");
        page.tree().assert_visible(Role::Status, &words);
        page.machine.asked();
        if dismisses {
            page.tab_to("Dismiss Tailscale is installed");
            page.keys("enter");
            assert_eq!(page.machine.asked(), [Asked::Seen(sample::installing().job)]);
            continue;
        }
        page.tab_to(SIGN_IN);
        page.keys("enter");
        assert_eq!(page.route(), Route::Item(tailscale()));
        let begins = page
            .machine
            .asked()
            .into_iter()
            .filter(|asked| matches!(asked, Asked::BeginStep(_)));
        assert_eq!(begins.count(), 1);
        page.tree().assert_visible(Role::Status, IN_THE_BROWSER);
        assert!(!has(&mut page, Role::Status, &words), "its own page says it");
        assert_eq!(page.focused(), SIGN_IN);
    }
}

#[gpui::test]
fn no_page_leads_to_a_step_that_the_app_says_is_done(cx: &mut TestAppContext) {
    let words = format!("Tailscale is installed. {SAYS}");
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.machine.step("tailscale", Ok(true));
    page.machine.asked();
    ends(&mut page, How::Done, false);
    assert!(!has(&mut page, Role::Status, &words), "a new window reads the last job");
    let seen = Asked::Seen(sample::installing().job);
    assert!(page.machine.asked().contains(&seen));

    for route in [Route::Discover(None), Route::Installed, Route::Updates] {
        let mut page = shown(Opening::At(route.clone()), cx);
        ends(&mut page, How::Done, false);
        assert!(has(&mut page, Role::Status, &words), "{route:?}");
        comes_back(&mut page);
        assert!(has(&mut page, Role::Status, &words), "{route:?}, it is left still");
        page.machine.asked();
        page.machine.step("tailscale", Ok(true));
        comes_back(&mut page);
        assert!(!has(&mut page, Role::Status, &words), "{route:?}, it is done elsewhere");
        assert!(page.machine.asked().contains(&seen), "{route:?}");
    }
}

#[gpui::test]
fn a_step_that_is_done_on_the_app_s_page_ends_its_job_for_the_next_window(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(tailscale())), cx);
    ends(&mut page, How::Done, false);
    let seen = Asked::Seen(sample::installing().job);
    assert!(!page.machine.asked().contains(&seen), "it is left still");
    page.machine.step("tailscale", Ok(true));
    comes_back(&mut page);
    assert!(page.machine.asked().contains(&seen));
}

#[gpui::test]
fn a_setup_that_failed_leads_to_finishing_it_from_wherever_the_person_is(cx: &mut TestAppContext) {
    let words = "Tailscale isn't fully set up. The service did not start.";
    for (route, width) in [
        (Route::Discover(None), 940.),
        (Route::Updates, 940.),
        (Route::Installed, 460.),
    ] {
        let mut page = shown(Opening::At(route.clone()), cx);
        page.resize(width, 660.);
        page.machine.set(Part::Installed, listed(true));
        ends(&mut page, How::Failed, true);
        page.tree().assert_visible(Role::Alert, words);
        page.tab_to(FINISH);
        page.machine.asked();
        page.machine.begins(installing(None));
        page.keys("enter");
        let started = page.machine.asked().into_iter().find_map(|asked| match asked {
            Asked::Start(JobRequest::Install { name, .. }) => Some(name),
            _ => None,
        });
        assert_eq!(started.as_deref(), Some("tailscale"), "{route:?}");
        assert_eq!(page.route(), Route::Item(tailscale()), "{route:?}");
        assert_eq!(page.focused(), "Cancel Installing Tailscale", "{route:?}");
        page.machine.set(Part::Installed, listed(false));
        ends(&mut page, How::Done, false);
        assert_eq!(page.focused(), SIGN_IN, "{route:?}");
    }
}

#[gpui::test]
fn another_app_s_job_takes_neither_the_button_nor_the_focus_away(cx: &mut TestAppContext) {
    for (is_unfinished, name) in [(false, SIGN_IN), (true, FINISH)] {
        let mut page = installed(cx, is_unfinished);
        page.tab_to(name);
        for (how, sees) in [(None, "runs"), (Some(How::Done), "ended")] {
            let other = JobView {
                ended: how.map(|how| Ended {
                    how,
                    why: None,
                    notes: Vec::new(),
                    printed: None,
                }),
                ..sample::installing()
            };
            let reading = Reading::Job {
                app: Some(other),
                updating: None,
            };
            page.machine.set(Part::Job, reading.clone());
            page.app.update_in(page.win, |app, w, cx| app.take(reading, w, cx));
            assert_eq!(page.focused(), name, "{sees}, before anything is read again");
            page.win.run_until_parked();
            assert_eq!(page.focused(), name, "{sees}");
        }
    }
}

#[gpui::test]
fn the_installed_apps_say_which_one_is_not_fully_set_up_once_its_page_found_out(cx: &mut TestAppContext) {
    let mut page = installed(cx, false);
    page.reads(Part::Installed, listed(false));
    page.machine.say(tailscale(), told(true));
    let known = page.machine.clone();
    page.app
        .update_in(page.win, |app, _, _| app.reads.remove(&Part::Installed));
    known.set(Part::Installed, listed(true));
    comes_back(&mut page);
    page.keys("ctrl-2");
    page.tree().assert_visible(
        Role::Group,
        "Tailscale, From Void · 1.106.4 · Not fully set up, installed",
    );
}

#[gpui::test]
fn every_way_to_the_package_of_a_void_app_leads_to_the_app(cx: &mut TestAppContext) {
    use crowbaros_software::model::links::opening;
    let signal = app("signal");
    let of_the_package = ItemId::Package("Signal-Desktop".into());
    let mut page = shown(opening(Some("crowbar-packages://package/Signal-Desktop")), cx);
    assert_eq!(page.route(), Route::Item(signal.clone()));
    page.tree().assert_visible(Role::Button, "Open Signal");
    page.keys("ctrl-4");
    page.tab_to("Signal-Desktop");
    page.keys("enter");
    assert_eq!(page.route(), Route::Item(signal.clone()));
    page.tree().assert_visible(Role::Button, "Back to System packages");
    page.machine.owns("signal-desktop.desktop", of_the_package);
    page.app.update_in(page.win, |app, w, cx| {
        app.open(Opening::RemoveOwnerOf("signal-desktop.desktop".into()), w, cx);
    });
    page.win.run_until_parked();
    assert_eq!(page.route(), Route::Remove(signal));
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "Remove Signal?");
    tree.assert_visible(Role::Label, "Removes the Void package Signal-Desktop.");
    page.machine.asked();
    page.keys("tab enter");
    let request = JobRequest::Remove {
        name: "signal".into(),
        trash: false,
    };
    assert!(page.machine.asked().contains(&Asked::Start(request)), "with its setup");
}

#[gpui::test]
fn the_page_of_a_package_becomes_the_page_of_the_app_that_comes_to_stand_for_it(cx: &mut TestAppContext) {
    let krita = ItemId::Package("krita".into());
    let mut page = shown(Opening::At(Route::Item(krita.clone())), cx);
    assert_eq!(page.route(), Route::Item(krita));
    let mut apps = catalog(Path::new(""));
    let blender = apps.iter_mut().find(|item| item.id == app("blender")).unwrap();
    blender.packages = vec!["krita".into()];
    let warnings = Vec::new();
    page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
    assert_eq!(page.route(), Route::Item(app("blender")));
    page.tree().assert_visible(Role::Heading, "Blender");
}

#[gpui::test]
fn a_void_app_added_and_removed_among_the_packages_keeps_the_keyboard_in_its_row(cx: &mut TestAppContext) {
    let row = |name: &str| {
        let there = sample::packages();
        let mut row = there.rows.into_iter().find(|row| row.name == "krita").unwrap();
        row.name = name.into();
        row
    };
    let packages = |names: &[&str]| {
        let rows = names.iter().map(|name| row(name)).collect();
        Reading::Packages(Loaded::Ready(crowbaros_software::model::shelf::InstalledPackages {
            rows,
            ..Default::default()
        }))
    };
    let mut page = shown(Opening::At(Route::System(Listed::AllOfVoid)), cx);
    let void = ["krita", "tailscale"]
        .map(|name| crowbaros_software::model::shelf::VoidRow::new(name.into(), "1.0_1".into(), "A package".into()));
    page.reads(Part::Void, Reading::Void(Loaded::Ready(void.into())));
    page.tab_to("Install Tailscale");
    page.machine.asked();
    page.keys("enter");
    let request = JobRequest::Install {
        name: "tailscale".into(),
        revision: "0".repeat(64),
    };
    assert_eq!(page.machine.asked(), [Asked::Start(request)]);
    page.job(Some(installing(None)));
    assert_eq!(page.focused(), "Installing Tailscale");
    page.machine.set(Part::Packages, packages(&["krita", "tailscale"]));
    ends(&mut page, How::Done, false);
    assert_eq!(page.focused(), "tailscale");

    page.reads(Part::Packages, packages(&["krita", "tailscale", "zsh"]));
    page.keys("ctrl-4");
    open(&mut page, Route::System(Listed::Installed));
    page.tab_to("Remove Tailscale…");
    page.keys("enter tab enter");
    let removing = |how: Option<How>| JobView {
        doing: Doing::Remove,
        next: None,
        ..installing(how)
    };
    page.job(Some(removing(None)));
    page.machine.set(Part::Catalog, there(false));
    page.machine.set(Part::Packages, packages(&["krita", "zsh"]));
    page.job(Some(removing(Some(How::Done))));
    assert_eq!(page.focused(), "zsh");
}

#[gpui::test]
fn what_the_last_job_left_or_failed_at_fits_beside_a_page_at_every_size(cx: &mut TestAppContext) {
    let website = super::website::adding(Some(How::Failed));
    let of_the_website = format!("{} wasn't added. The disk is full.", website.name);
    let ways_on = format!("Details: {} wasn't added", website.name);
    let left = format!("Tailscale is installed. {SAYS}");
    let failed = "Tailscale isn't fully set up. The service did not start.".to_owned();
    for (job, role, words, way_on) in [
        (website, Role::Alert, of_the_website, ways_on.as_str()),
        (installing(Some(How::Done)), Role::Status, left, SIGN_IN),
        (installing(Some(How::Failed)), Role::Alert, failed, FINISH),
    ] {
        let mut page = shown(Opening::At(Route::Installed), cx);
        page.reads(Part::Catalog, there(true));
        page.reads(Part::Installed, listed(role == Role::Alert));
        page.job(Some(job));
        for text in [13, 20] {
            super::website::has_text_of(&mut page, text);
            for width in [1120., 720., 460., 440.] {
                page.resize(width, 760.);
                let at = format!("{words} {text}px {width}");
                let tree = page.tree();
                tree.assert_visible(role, &words);
                tree.assert_visible(Role::Button, way_on);
                super::navigation::assert_nothing_leaves(&mut page, width, &at);
            }
        }
    }
}

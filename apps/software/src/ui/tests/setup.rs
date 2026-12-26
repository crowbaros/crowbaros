// SPDX-License-Identifier: MIT
//! Apps from Void's packages: from the install to the step that is the person's
//! own, by keyboard.

use super::*;
use crowbar_actions::job::NextStep;
use crowbaros_software::model::item::State;
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::setup::{SET_UP_FIRST, STEP_IS_DONE};
use crowbaros_software::model::shelf::{InstalledApp, InstalledPackages};
use crowbaros_software::model::step::Step;
use crowbaros_software::sample::{self, app, catalog};

const SAYS: &str = "One step left. Sign in to add this machine to your network.";
const IN_THE_BROWSER: &str =
    "Tailscale is installed and running. It goes on in your browser. Come back here once you are done.";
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

fn without_it() -> Reading {
    Reading::Installed(Loaded::Ready(Vec::new()))
}

fn told_that_it_is_gone() -> Said<Details> {
    let Ok(Details::App(mut app)) = told(false) else {
        panic!("Tailscale is an app of the catalog");
    };
    app.installed = false;
    Ok(Details::App(app))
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

fn removing(how: Option<How>) -> Reading {
    let app = Some(JobView {
        doing: Doing::Remove,
        next: None,
        ..installing(how)
    });
    Reading::Job { app, updating: None }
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
    page.machine.set(Part::Installed, listed(is_unfinished));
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
    tree.assert_visible(Role::Status, &format!("{IS_RUNNING}. {SAYS}"));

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
    page.tree().assert_visible(Role::Status, STEP_IS_DONE);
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
        assert_eq!(page.machine.asked(), [show(), is_done], "it is shown once");
        assert_eq!(has(&mut page, Role::Button, SIGN_IN), is_offered);
        assert!(
            !has(&mut page, Role::Status, STEP_IS_DONE),
            "the person did nothing here"
        );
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
        let words = "The service did not start. Its service is off.";
        let title = "Tailscale isn't fully set up";
        let words = if role == Role::Alert {
            format!("{title}. {words}")
        } else {
            words.into()
        };
        tree.assert_visible(role, &words);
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
    (blender.state, blender.revision) = (State::Installed, None);
    let warnings = Vec::new();
    page.machine.asked();
    page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
    assert_eq!(page.route(), Route::Item(app("blender")));
    let id = app("blender");
    assert_eq!(page.machine.asked(), [Asked::Show { id, release: false }]);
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
        Reading::Packages(Loaded::Ready(InstalledPackages {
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
        release: None,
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
    page.reads(Part::Job, removing(None));
    page.machine.set(Part::Catalog, there(false));
    page.machine.set(Part::Packages, packages(&["krita", "zsh"]));
    page.reads(Part::Job, removing(Some(How::Done)));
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
                let button = tree.assert_visible(Role::Button, way_on).bounds.unwrap();
                let told = tree.assert_visible(role, &words).bounds.unwrap();
                let room = (told.x1 - told.x0) / 2.;
                assert!(room >= 240., "{room} px for the words: {at}");
                let beside = (told.x1 <= button.x0, told.y1 <= button.y0);
                assert!(beside.0 != beside.1, "beside or below: {at}");
                super::navigation::assert_nothing_leaves(&mut page, width, &at);
            }
        }
    }
}

#[gpui::test]
fn a_question_is_left_once_what_it_names_is_part_of_another_app_or_gone(cx: &mut TestAppContext) {
    let krita = ItemId::Package("krita".into());
    for (becomes, void) in [
        (true, None),
        (false, None),
        (false, Some(Loaded::Loading)),
        (false, Some(Loaded::Failed("Void's list can't be read.".into()))),
    ] {
        let mut page = shown(Opening::At(Route::Installed), cx);
        if let Some(void) = void {
            page.reads(Part::Void, Reading::Void(void));
        }
        open(&mut page, Route::Remove(krita.clone()));
        page.tab_to("Remove krita");
        let turn = page.win.update(|_, cx| page.app.read(cx).turn);
        let why = if becomes {
            let mut apps = catalog(Path::new(""));
            let it = apps.iter_mut().find(|item| item.id == tailscale()).unwrap();
            it.state = State::Installed;
            it.packages = vec!["tailscale".into(), "krita".into()];
            page.machine.say(tailscale(), told(false));
            let warnings = Vec::new();
            page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
            "krita is part of Tailscale now."
        } else {
            let mut there = sample::packages();
            there.rows.retain(|row| row.name != "krita");
            there.apps.retain(|app| app.id != krita);
            page.reads(Part::Packages, Reading::Packages(Loaded::Ready(there)));
            "krita isn't installed any more."
        };
        assert_eq!(page.route(), Route::Installed);
        page.tree().assert_visible(Role::Alert, why);
        assert!(
            page.win.update(|_, cx| page.app.read(cx).turn) > turn,
            "a second click is stopped"
        );
        page.machine.asked();
        page.keys("enter");
        let asked = page.machine.asked();
        assert!(!asked.iter().any(|asked| matches!(asked, Asked::Start(_))), "{asked:?}");
    }
}

#[gpui::test]
fn a_question_about_what_leaves_the_catalog_altogether_is_left_with_the_reason_too(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    for own in [sample::own_recipe(), sample::own_website()] {
        for state in [State::Installed, State::NotInstalled] {
            let was = crowbaros_software::model::item::AppItem { state, ..own.clone() };
            let why = format!("{} isn't installed any more.", was.label());
            let id = was.id.clone();
            page.reads(Part::Catalog, super::unread::catalog_and(Some(was)));
            open(&mut page, Route::Remove(id.clone()));
            assert_eq!(page.route(), Route::Remove(id));
            page.reads(Part::Catalog, super::unread::catalog_and(None));
            assert_eq!(page.route(), Route::Installed);
            assert_eq!(has(&mut page, Role::Alert, &why), state == State::Installed, "{why}");
        }
    }

    let krita = ItemId::Package("krita".into());
    page.reads(Part::Void, Reading::Void(Loaded::Ready(Vec::new())));
    open(&mut page, Route::Remove(krita.clone()));
    page.reads(Part::Packages, Reading::Packages(Loaded::Loading));
    assert_eq!(page.route(), Route::Remove(krita), "it isn't known that it went");
}

#[gpui::test]
fn a_job_that_has_ended_when_it_is_first_seen_leaves_the_page_of_its_app_with_its_step(cx: &mut TestAppContext) {
    for how in [How::Done, How::Failed] {
        let mut page = installed(cx, false);
        page.machine.asked();
        page.job(Some(installing(Some(how))));
        let is_done = Asked::IsStepDone("tailscale".into());
        assert_eq!(page.machine.asked(), [show(), is_done], "{how:?}, once");
        assert!(has(&mut page, Role::Button, SIGN_IN), "{how:?}");
    }

    let mut page = installed(cx, false);
    open(&mut page, Route::Remove(tailscale()));
    page.app.update_in(page.win, |app, w, cx| {
        let remove = Act::Remove {
            id: tailscale(),
            trash: false,
        };
        app.act(remove, w, cx);
        assert_eq!(app.route, Route::Item(tailscale()));
        app.take(removing(Some(How::Failed)), w, cx);
    });
    page.machine.set(Part::Job, removing(Some(How::Failed)));
    page.win.run_until_parked();
    assert!(
        has(&mut page, Role::Button, SIGN_IN),
        "it ended before it was said to begin"
    );
}

#[gpui::test(iterations = 20)]
fn a_page_that_is_still_being_read_is_not_read_twice_and_a_step_is_missed_on_none(cx: &mut TestAppContext) {
    let mut page = installed(cx, false);
    page.reads(Part::Catalog, there(false));
    open(&mut page, Route::Installed);
    page.reads(Part::Catalog, there(true));
    page.machine.asked();
    page.app.update_in(page.win, |app, w, cx| {
        app.go(Route::Item(tailscale()), w, cx);
        app.take(Reading::Network { online: true }, w, cx);
    });
    page.win.run_until_parked();
    let is_done = Asked::IsStepDone("tailscale".into());
    assert_eq!(page.machine.asked(), [show(), is_done]);

    open(&mut page, Route::Installed);
    page.app.update_in(page.win, |app, w, cx| {
        app.go(Route::Item(tailscale()), w, cx);
        app.look_again(w, cx);
    });
    page.win.run_until_parked();
    page.job(Some(installing(Some(How::Failed))));
    assert!(has(&mut page, Role::Button, SIGN_IN));
}

#[gpui::test]
fn the_page_of_an_app_that_is_there_always_comes_to_know_its_step(cx: &mut TestAppContext) {
    let job = |id: &str, how| {
        let app = Some(JobView {
            job: id.into(),
            ..installing(how)
        });
        Reading::Job { app, updating: None }
    };
    let changes = || {
        let none = Reading::Job {
            app: None,
            updating: None,
        };
        [
            (Part::Job, none),
            (Part::Job, job("older", None)),
            (Part::Job, job("older", Some(How::Done))),
            (Part::Job, job("newer", Some(How::Failed))),
            (Part::Job, removing(Some(How::Failed))),
            (Part::Catalog, there(false)),
            (Part::Catalog, there(true)),
            (Part::Installed, listed(true)),
            (Part::Installed, listed(false)),
        ]
    };
    let page = installed(cx, false);
    let mut known = 0;
    for (first, reading) in changes() {
        for (second, next) in changes() {
            for is_at_once in [false, true] {
                page.machine.set(first, reading.clone());
                if !is_at_once {
                    page.win.run_until_parked();
                }
                page.machine.set(second, next.clone());
                page.win.run_until_parked();
                page.app.update_in(page.win, |app, _, _| {
                    let is_there = app.shelf.item(&tailscale()).unwrap().is_installed();
                    let is_known = is_there && app.shelf.under_way().is_none();
                    let step = app.shelf.step(&tailscale());
                    let wanted = is_known.then_some(Step::Left);
                    assert_eq!(step, wanted, "{first:?} {reading:?}, {second:?} {next:?}, {is_at_once}");
                    known += usize::from(is_known);
                });
            }
        }
    }
    assert!(known > 50, "{known}");
}

#[gpui::test]
fn every_other_page_waits_for_the_network_too_and_finishes_a_setup_that_no_longer_holds_first(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    ends(&mut page, How::Done, false);
    page.reads(Part::Network, Reading::Network { online: false });
    assert!(page.tree().find(Role::Button, SIGN_IN).unwrap().disabled);
    page.reads(Part::Network, Reading::Network { online: true });
    assert!(!page.tree().find(Role::Button, SIGN_IN).unwrap().disabled);
    page.machine.say(tailscale(), told(true));
    comes_back(&mut page);
    let tree = page.tree();
    let words = "Tailscale isn't fully set up. A setup step didn't finish, or no longer holds.";
    tree.assert_visible(Role::Status, words);
    assert!(tree.find(Role::Button, SIGN_IN).is_none());
    page.click(Role::Button, FINISH);
    let asked = page.machine.asked();
    assert!(asked.iter().any(|asked| matches!(asked, Asked::Start(_))), "{asked:?}");
}

#[gpui::test]
fn an_app_is_asked_once_at_a_time_and_once_more_when_the_person_came_back_meanwhile(cx: &mut TestAppContext) {
    let page = installed(cx, false);
    page.machine.asked();
    page.app.update_in(page.win, |app, w, cx| {
        for _ in 0..5 {
            app.look_again(w, cx);
        }
    });
    page.win.run_until_parked();
    let is_done = Asked::IsStepDone("tailscale".into());
    assert_eq!(page.machine.asked(), [is_done.clone(), show(), is_done, show()]);
}

#[gpui::test]
fn what_an_app_said_of_its_step_ends_with_that_install_of_it(cx: &mut TestAppContext) {
    let mut page = installed(cx, false);
    page.tab_to(SIGN_IN);
    page.keys("enter");
    page.tree().assert_visible(Role::Status, IN_THE_BROWSER);
    page.machine.asked();
    page.reads(Part::Catalog, there(false));
    assert!(
        !page.machine.asked().contains(&Asked::IsStepDone("tailscale".into())),
        "it is not there"
    );
    page.reads(Part::Catalog, there(true));
    let tree = page.tree();
    tree.assert_visible(Role::Status, &format!("{IS_RUNNING}. {SAYS}"));
    assert!(page.machine.asked().contains(&Asked::IsStepDone("tailscale".into())));

    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.machine.step("tailscale", Ok(true));
    ends(&mut page, How::Done, false);
    page.machine.step("tailscale", Ok(false));
    page.machine.asked();
    let newer = JobView {
        job: "newer".into(),
        ..installing(Some(How::Done))
    };
    page.job(Some(newer));
    assert!(page.machine.asked().contains(&Asked::IsStepDone("tailscale".into())));
    assert!(has(&mut page, Role::Status, &format!("Tailscale is installed. {SAYS}")));
}

#[gpui::test]
fn an_answer_about_an_app_that_went_or_an_older_job_is_not_heard(cx: &mut TestAppContext) {
    let job = |id: &str| Reading::Job {
        app: Some(JobView {
            job: id.into(),
            ..installing(Some(How::Done))
        }),
        updating: None,
    };
    for is_removed in [true, false] {
        let mut page = shown(Opening::At(Route::Discover(None)), cx);
        page.machine.step("tailscale", Ok(true));
        page.machine.say(tailscale(), told(false));
        page.machine.set(Part::Installed, listed(false));
        page.reads(Part::Catalog, there(true));
        page.machine.asked();
        page.app.update_in(page.win, |app, w, cx| {
            app.take(job("older"), w, cx);
            assert_eq!(app.shelf.step(&tailscale()), Some(Step::NotKnown));
            if is_removed {
                app.take(there(false), w, cx);
            } else {
                app.shelf.take(job("newer"));
            }
        });
        page.win.run_until_parked();
        let asked = page.machine.asked();
        assert!(asked.contains(&Asked::IsStepDone("tailscale".into())));
        assert!(!asked.iter().any(|asked| matches!(asked, Asked::Seen(_))), "{asked:?}");
        let step = page.app.update_in(page.win, |app, _, _| app.shelf.step(&tailscale()));
        assert_eq!(step, None, "removed: {is_removed}");
    }
}

#[gpui::test]
fn the_page_of_an_app_with_a_service_is_read_again_once_its_window_is_in_front(cx: &mut TestAppContext) {
    let signal = app("signal");
    let told = |is_unfinished: bool| {
        let Some(Details::App(mut app)) = sample::details(&signal) else {
            panic!("Signal is an app of the catalog");
        };
        app.setup.as_mut().unwrap().unfinished = is_unfinished;
        Ok(Details::App(app))
    };
    let mut page = shown(Opening::At(Route::Item(signal.clone())), cx);
    assert!(!has(&mut page, Role::Button, "Finish setup of Signal"));
    page.machine.say(signal.clone(), told(true));
    comes_back(&mut page);
    page.tree().assert_visible(Role::Button, "Finish setup of Signal");
}

#[gpui::test]
fn a_page_shown_while_another_program_sets_the_app_up_says_so_once_that_is_done(cx: &mut TestAppContext) {
    let mut page = installed(cx, true);
    page.reads(Part::Installed, listed(true));
    page.machine.asked();
    page.reads(Part::Installed, listed(true));
    assert_eq!(page.machine.asked(), [], "nothing is new");
    page.tree().assert_visible(Role::Button, FINISH);
    page.machine.say(tailscale(), told(false));
    page.reads(Part::Installed, listed(false));
    page.tree().assert_visible(Role::Button, SIGN_IN);
    assert!(!has(&mut page, Role::Button, FINISH));
}

#[gpui::test]
fn a_page_is_read_again_once_a_list_says_another_thing_than_it_was_told(cx: &mut TestAppContext) {
    let mut page = installed(cx, true);
    for list in [listed(true), without_it()] {
        page.machine.asked();
        page.reads(Part::Installed, list);
        assert_eq!(page.machine.asked(), [], "nothing else is known of it");
        page.tree().assert_visible(Role::Button, FINISH);
    }
    page.machine.say(tailscale(), told(false));
    page.reads(Part::Installed, listed(false));
    assert!(page.machine.asked().contains(&show()));
    page.tree().assert_visible(Role::Button, SIGN_IN);
    assert!(!has(&mut page, Role::Button, FINISH));

    for (is_unfinished, leads_to) in [(true, FINISH), (false, SIGN_IN)] {
        page.machine.say(tailscale(), told_that_it_is_gone());
        comes_back(&mut page);
        page.machine.asked();
        page.reads(Part::Installed, without_it());
        assert_eq!(page.machine.asked(), [], "the list says that it is gone too");
        for button in [FINISH, SIGN_IN] {
            assert!(!has(&mut page, Role::Button, button));
        }
        page.machine.say(tailscale(), told(is_unfinished));
        page.reads(Part::Installed, listed(is_unfinished));
        assert!(page.machine.asked().contains(&show()));
        page.tree().assert_visible(Role::Button, leads_to);
    }
}

#[gpui::test]
fn a_page_that_is_being_read_is_read_anew_only_for_a_setup_that_is_another_since(cx: &mut TestAppContext) {
    let mut page = installed(cx, true);
    page.reads(Part::Installed, listed(true));
    page.machine.asked();
    page.machine.say(tailscale(), told(false));
    let mut reads = |readings: Vec<Reading>| {
        page.app.update_in(page.win, |app, w, cx| {
            let visit = app.visit;
            for reading in readings {
                app.take(reading, w, cx);
            }
            app.visit - visit
        })
    };
    let online = || Reading::Network { online: true };
    assert_eq!(reads(vec![online(), listed(true), online()]), 0);
    assert_eq!(reads(vec![listed(false), online(), listed(false)]), 1);
    assert_eq!(reads(vec![online(), listed(true), online()]), 1);
    assert_eq!(reads(vec![without_it(), online(), without_it()]), 0);
    assert_eq!(
        reads(vec![listed(false), online()]),
        1,
        "it was told of the older setup"
    );
}

#[gpui::test]
fn what_is_said_of_a_step_stays_while_a_list_does_not_have_the_app(cx: &mut TestAppContext) {
    let mut page = installed(cx, false);
    page.tab_to(SIGN_IN);
    page.machine.step("tailscale", Err("No.".into()));
    page.machine.say(tailscale(), told(true));
    page.keys("enter");
    page.reads(Part::Installed, without_it());
    page.tree().assert_visible(Role::Alert, SET_UP_FIRST);
    page.machine.say(tailscale(), told(false));
    page.reads(Part::Installed, listed(false));
    assert!(!has(&mut page, Role::Alert, SET_UP_FIRST));

    page.keys("enter");
    page.tree().assert_visible(Role::Alert, "No.");
    page.machine.say(tailscale(), told_that_it_is_gone());
    comes_back(&mut page);
    assert!(!has(&mut page, Role::Alert, "No."));
}

#[gpui::test]
fn what_is_said_of_a_step_goes_once_the_step_or_the_setup_is_another(cx: &mut TestAppContext) {
    let why = "Tailscale gave no page to go on at. Try again in a while.";
    let failed = || Err(why.to_owned());
    for (begins, says, then, leads_to) in [
        (
            (Ok(true), false),
            (Role::Status, STEP_IS_DONE),
            (Ok(false), false),
            Some(SIGN_IN),
        ),
        ((failed(), false), (Role::Alert, why), (Ok(true), false), None),
        (
            (failed(), true),
            (Role::Alert, SET_UP_FIRST),
            (failed(), false),
            Some(SIGN_IN),
        ),
    ] {
        let mut page = installed(cx, false);
        page.tab_to(SIGN_IN);
        page.machine.step("tailscale", begins.0);
        page.machine.say(tailscale(), told(begins.1));
        page.keys("enter");
        assert!(has(&mut page, says.0, says.1), "{says:?}");
        comes_back(&mut page);
        assert!(has(&mut page, says.0, says.1), "{says:?}, and nothing changed");
        page.machine.step("tailscale", then.0);
        page.machine.say(tailscale(), told(then.1));
        comes_back(&mut page);
        assert!(!has(&mut page, says.0, says.1), "{says:?}");
        for button in [SIGN_IN, FINISH] {
            assert_eq!(
                has(&mut page, Role::Button, button),
                leads_to == Some(button),
                "{says:?}"
            );
        }
    }
}

#[gpui::test]
fn what_is_said_of_a_step_goes_with_the_app_and_once_the_lists_know_that_its_setup_is_done(cx: &mut TestAppContext) {
    let mut page = installed(cx, false);
    page.reads(Part::Installed, listed(true));
    page.tab_to(SIGN_IN);
    page.machine.step("tailscale", Err("No.".into()));
    page.machine.say(tailscale(), told(true));
    page.keys("enter");
    page.tree().assert_visible(Role::Alert, SET_UP_FIRST);
    page.machine.say(tailscale(), told(false));
    page.reads(Part::Installed, listed(false));
    assert!(!has(&mut page, Role::Alert, SET_UP_FIRST));

    page.machine.step("tailscale", Ok(true));
    page.keys("enter");
    page.tree().assert_visible(Role::Status, STEP_IS_DONE);
    page.reads(Part::Catalog, there(false));
    page.tree().assert_visible(Role::Button, "Install Tailscale");
    assert!(!has(&mut page, Role::Status, STEP_IS_DONE));
}

#[gpui::test]
fn a_question_about_a_void_app_says_what_goes_now_and_remove_waits_until_it_does(cx: &mut TestAppContext) {
    let with = |going: &[&str]| {
        let Ok(Details::App(mut app)) = told(false) else {
            panic!("Tailscale is an app of the catalog");
        };
        app.removes_packages = going.iter().map(|name| (*name).into()).collect();
        Ok(Details::App(app))
    };
    let mut page = shown(Opening::At(Route::Installed), cx);
    let mut apps = catalog(Path::new(""));
    let it = apps.iter_mut().find(|item| item.id == tailscale()).unwrap();
    it.state = State::Installed;
    it.packages = vec!["tailscale".into(), "krita".into()];
    let warnings = Vec::new();
    page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
    let mut there = sample::packages();
    let mut row = there.rows.iter().find(|row| row.name == "krita").unwrap().clone();
    row.name = "tailscale".into();
    there.rows.push(row);
    let packages = |there: &InstalledPackages| Reading::Packages(Loaded::Ready(there.clone()));
    page.reads(Part::Packages, packages(&there));
    page.machine.say(tailscale(), with(&["tailscale"]));
    open(&mut page, Route::Remove(tailscale()));
    page.tab_to("Remove Tailscale");
    let stays = "krita stays. It was there before, or something else needs it.";
    page.tree().assert_visible(Role::Label, stays);
    page.machine.asked();
    page.reads(Part::Packages, packages(&there));
    assert_eq!(page.machine.asked(), [], "nothing is new");

    let at = there.rows.iter().position(|row| row.name == "git").unwrap();
    there.rows.remove(at);
    page.machine.say(tailscale(), with(&["tailscale", "krita"]));
    page.win.update(|w, cx| {
        page.app.update(cx, |app, cx| app.take(packages(&there), w, cx));
        w.draw(cx).clear(cx);
        w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
    });
    page.win.run_until_parked();
    assert_eq!(page.machine.asked(), [show()], "it is not known what goes");
    let tree = page.tree();
    tree.assert_visible(Role::Label, "Removes the Void packages tailscale and krita.");
    assert!(tree.find(Role::Label, stays).is_none());
    assert_eq!(page.focused(), "Remove Tailscale");
    page.keys("enter");
    let request = JobRequest::Remove {
        name: "tailscale".into(),
        trash: false,
    };
    assert!(page.machine.asked().contains(&Asked::Start(request)));
}

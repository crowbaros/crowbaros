// SPDX-License-Identifier: MIT

use super::navigation::assert_nothing_leaves;
use super::*;
use crowbar_ui::crowbar_theme::typography::TextSize;
use crowbaros_software::model::item::State;
use crowbaros_software::model::job::{Ended, How};
use crowbaros_software::sample;
use std::path::Path;

const ASK: &str = "Ask the Agent to find it";
const SENT: &str =
    "The Agent was asked, in a thread of its own. What it saves is shown here, and you decide whether to install it.";
const NOTHING: &str = "Nothing called “localsend”";

fn nothing_found(cx: &mut TestAppContext) -> Shown<'_> {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.keys("ctrl-l");
    page.win.simulate_input("localsend");
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Heading, NOTHING);
    page.machine.asked();
    page
}

fn agents(page: &Shown<'_>) -> Vec<Asked> {
    let asked = page.machine.asked().into_iter();
    asked
        .filter(|asked| matches!(asked, Asked::Agent(_) | Asked::Thread(_)))
        .collect()
}

fn found(page: &mut Shown<'_>) {
    let mut apps = sample::catalog(Path::new(""));
    apps.push(sample::found_by_the_agent());
    let warnings = Vec::new();
    page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
}

#[gpui::test]
fn an_empty_search_asks_the_agent_once_and_shows_what_it_saves_with_the_choice_still_open(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    page.tab_to(ASK);
    page.keys("enter");
    assert_eq!(agents(&page), [Asked::Agent("localsend".into())]);
    let tree = page.tree();
    tree.assert_visible(Role::Status, SENT);
    assert!(tree.find(Role::Button, ASK).is_none());
    assert_eq!(page.focused(), NOTHING);

    found(&mut page);
    let row = "LocalSend, Send files to nearby devices, Your recipe";
    page.tree().assert_visible(Role::Group, row);
    page.click(Role::Link, "LocalSend (localsend)");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "The Agent found this for you");
    tree.assert_visible(
        Role::Group,
        "From: github.com/localsend/localsend. Releases of this repository on GitHub.",
    );
    tree.assert_visible(
        Role::Group,
        "Checked by: GitHub's checksum for the file. Looked up just now, and it is there.",
    );
    tree.assert_visible(Role::Button, "Discard recipe LocalSend (localsend)");
    let started = |page: &Shown<'_>| {
        let asked = page.machine.asked();
        asked.into_iter().find(|asked| matches!(asked, Asked::Start(_)))
    };
    assert_eq!(started(&page), None);
    page.click(Role::Button, "Install LocalSend (localsend)");
    let request = JobRequest::Install {
        name: "localsend".into(),
        revision: "1".repeat(64),
        release: Some("2".repeat(64)),
    };
    assert_eq!(started(&page), Some(Asked::Start(request)));
}

#[gpui::test]
fn an_address_that_nothing_has_can_be_asked_for_or_added_as_a_website(cx: &mut TestAppContext) {
    const ADD: &str = "Add it as a website";
    for width in [940., 460.] {
        let mut page = nothing_found(cx);
        assert!(page.tree().find(Role::Button, ADD).is_none());
        page.resize(width, 660.);
        page.keys("ctrl-l");
        page.win.simulate_input(".example.org");
        page.win.run_until_parked();
        assert_nothing_leaves(&mut page, width, "an address");
        page.tab_to(ASK);
        page.keys("tab");
        assert_eq!(page.focused(), ADD);
        page.keys("enter");
        assert_eq!((page.route(), agents(&page)), (Route::Website, vec![]));
        page.keys("alt-left");
        page.tab_to(ASK);
        page.keys("enter");
        assert_eq!(agents(&page), [Asked::Agent("localsend.example.org".into())]);
        page.tree().assert_visible(Role::Button, ADD);
    }
}

#[gpui::test]
fn what_the_agent_was_asked_is_remembered_and_can_be_asked_again(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    page.tab_to(ASK);
    page.keys("enter enter");
    assert_eq!(agents(&page), [Asked::Agent("localsend".into())]);

    page.keys("ctrl-2");
    assert_eq!(page.route(), Route::Installed);
    page.keys("alt-left");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, NOTHING);
    tree.assert_visible(Role::Status, SENT);
    assert!(tree.find(Role::Button, ASK).is_none());

    page.keys("ctrl-l");
    page.win.simulate_input("s");
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Button, ASK);
    page.keys("backspace");
    page.tree().assert_visible(Role::Status, SENT);
    page.tab_to("Ask again");
    page.keys("enter");
    assert_eq!(agents(&page), [Asked::Agent("localsend".into())]);
}

#[gpui::test]
fn two_presses_before_a_frame_ask_once_and_asking_again_keeps_the_button_and_the_line(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    let ask = |page: &mut Shown<'_>, times: usize| {
        page.app.update_in(page.win, |app, w, cx| {
            for _ in 0..times {
                app.act(Act::AskAgent("localsend".into()), w, cx);
            }
        });
    };
    ask(&mut page, 2);
    page.win.run_until_parked();
    assert_eq!(agents(&page), [Asked::Agent("localsend".into())]);
    ask(&mut page, 2);
    let offered = page.app.update_in(page.win, |app, _, _| {
        let asked = app.opened.asked.get("localsend");
        crowbaros_software::model::agent::offer("localsend", asked, &app.shelf)
    });
    assert_eq!(offered.button.label, "Ask again");
    assert!(offered.button.blocked.is_some());
    assert_eq!(offered.said, Some((SENT.into(), false)));
    page.win.run_until_parked();
    assert_eq!(agents(&page), [Asked::Agent("localsend".into())]);
}

#[gpui::test]
fn a_recipe_that_changes_while_its_page_is_open_is_read_again_before_it_can_be_installed(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    found(&mut page);
    let id = sample::found_by_the_agent().id;
    page.app
        .update_in(page.win, |app, w, cx| app.go(Route::Item(id.clone()), w, cx));
    page.win.run_until_parked();
    page.machine.say(id, Ok(sample::from_a_shared_site()));
    page.app.update_in(page.win, |app, w, cx| {
        let mut apps = app.shelf.catalog.clone();
        for app in apps.iter_mut().filter(|app| app.id.name() == "localsend") {
            app.revision = Some("2".repeat(64));
        }
        let warnings = Vec::new();
        app.take(Reading::Catalog { apps, warnings }, w, cx);
        assert!(matches!(app.opened.details, Loaded::Loading));
    });
    page.win.run_until_parked();
    let from = "From: gitlab.example.org/another-person/";
    let tree = page.tree();
    assert!(tree.controls.iter().any(|control| control.name.starts_with(from)));
}

#[gpui::test]
fn where_a_changed_recipe_takes_the_file_from_is_looked_up_before_it_can_be_installed_again(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let mut own = sample::found_by_the_agent();
    own.state = State::Installed;
    let id = own.id.clone();
    let mut apps = sample::catalog(Path::new(""));
    apps.push(own);
    let warnings = Vec::new();
    page.reads(Part::Catalog, Reading::Catalog { apps, warnings });
    let again = |page: &mut Shown<'_>| {
        let route = Route::Item(id.clone());
        page.app.update_in(page.win, |app, w, cx| {
            app.go(Route::Discover(None), w, cx);
            app.go(route, w, cx);
        });
        page.win.run_until_parked();
        let tree = page.tree();
        !tree
            .assert_visible(Role::Button, "Install LocalSend (localsend) again")
            .disabled
    };
    page.machine.say(id.clone(), Ok(sample::with_a_changed_recipe()));
    page.machine.asked();
    assert!(again(&mut page));
    let show = |release| Asked::Show {
        id: id.clone(),
        release,
    };
    assert_eq!(page.machine.asked(), [show(false), show(true)]);
    let elsewhere = "The file itself is at files.example.net/localsend/1.18.0/localsend.tar.gz.";
    assert!(
        page.tree()
            .controls
            .iter()
            .any(|control| control.name.contains(elsewhere))
    );

    let Details::App(mut as_it_was) = sample::with_a_moved_release() else {
        panic!("LocalSend is a download");
    };
    as_it_was.held = None;
    page.machine.say(id.clone(), Ok(Details::App(as_it_was)));
    let route = Route::Item(id.clone());
    page.app.update_in(page.win, |app, w, cx| {
        app.go(Route::Discover(None), w, cx);
        app.go(route, w, cx);
    });
    page.win.run_until_parked();
    assert_eq!(
        page.machine.asked(),
        [show(false), show(true)],
        "only its release says whether its files moved"
    );

    let Details::App(mut lost) = sample::with_a_changed_recipe() else {
        panic!("LocalSend is a download");
    };
    (lost.latest, lost.latest_error) = (None, Some("It can't be reached.".into()));
    page.machine.say(id.clone(), Ok(Details::App(lost)));
    assert!(!again(&mut page));
    page.tree()
        .assert_visible(Role::Group, "Checked by: It can't be reached.");
}

#[gpui::test]
fn a_page_whose_release_is_another_one_by_now_is_read_again_by_itself_and_installs_what_it_then_shows(
    cx: &mut TestAppContext,
) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    found(&mut page);
    let id = sample::found_by_the_agent().id;
    page.app
        .update_in(page.win, |app, w, cx| app.go(Route::Item(id.clone()), w, cx));
    page.win.run_until_parked();
    let Details::App(mut moved) = sample::from_a_shared_site() else {
        panic!("LocalSend is a download");
    };
    moved.latest.as_mut().unwrap().id = Some("4".repeat(64));
    page.machine.say(id.clone(), Ok(Details::App(moved)));
    let why = "The release names another file now. Look it over again.";
    let ends_at_once = |job: &str| JobView {
        job: job.into(),
        item: id.clone(),
        name: "LocalSend".into(),
        ended: Some(Ended {
            how: How::Failed,
            why: Some(why.into()),
            notes: Vec::new(),
            printed: None,
        }),
        ..sample::installing()
    };
    let from = "From: gitlab.example.org/another-person/";
    let shows_it = |page: &mut Shown<'_>| {
        let tree = page.tree();
        tree.controls.iter().any(|control| control.name.starts_with(from))
    };
    assert!(!shows_it(&mut page));
    let releases = |page: &Shown<'_>| {
        let asked = page.machine.asked().into_iter();
        let release = |asked| match asked {
            Asked::Start(JobRequest::Install { release, .. }) => release,
            _ => None,
        };
        asked.filter_map(release).collect::<Vec<_>>()
    };
    for shown in ["2", "4"] {
        page.machine.begins(ends_at_once(shown));
        page.click(Role::Button, "Install LocalSend (localsend)");
        assert_eq!(releases(&page), [shown.repeat(64)]);
        assert!(shows_it(&mut page));
    }
    let tree = page.tree();
    assert!(tree.controls.iter().any(|control| control.name.contains(why)));
}

#[gpui::test]
fn why_the_agent_was_not_asked_is_said_and_the_search_stays(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    let busy = "Finish the current action in the Agent’s surface first.";
    page.machine.refuse(busy);
    page.click(Role::Button, ASK);
    page.tree().assert_visible(Role::Alert, busy);
    page.tree().assert_visible(Role::Heading, NOTHING);
    assert_eq!(agents(&page).len(), 1);
    assert!(!page.tree().assert_visible(Role::Button, ASK).disabled);
    page.keys("ctrl-l");
    page.win.simulate_input("s");
    page.win.run_until_parked();
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "Nothing called “localsends”");
    assert!(tree.find(Role::Alert, busy).is_none());
}

#[gpui::test]
fn an_agent_that_is_not_ready_leaves_a_draft_and_says_why(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    let why = "Lever is offline. Your words are in a draft in the Agent’s surface.";
    page.machine.sends_nothing(why);
    page.tab_to(ASK);
    page.keys("space");
    page.tree().assert_visible(Role::Status, why);
    assert_eq!(page.focused(), ASK);
}

#[gpui::test]
fn the_agent_looks_for_nothing_without_a_network(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    page.reads(Part::Network, Reading::Network { online: false });
    assert!(page.tree().assert_visible(Role::Button, ASK).disabled);
    page.keys("tab tab tab enter");
    assert_eq!(agents(&page), []);
}

#[gpui::test]
fn the_thread_that_found_an_app_is_one_step_away(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    found(&mut page);
    page.app.update_in(page.win, |app, w, cx| {
        app.go(Route::Item(sample::found_by_the_agent().id), w, cx);
    });
    page.win.run_until_parked();
    page.tab_to("Open the thread");
    page.keys("enter");
    assert_eq!(agents(&page), [Asked::Thread("t-0123456789ab".into())]);
    let gone = "That thread is no longer there.";
    page.machine.refuse(gone);
    page.keys("enter");
    page.tree().assert_visible(Role::Alert, gone);
}

#[gpui::test]
fn the_offer_and_what_was_found_fit_every_width_and_text_size(cx: &mut TestAppContext) {
    let mut page = nothing_found(cx);
    let why = "Finish Model setup in Lever Settings to send. Your words are in a draft in the Agent’s surface.";
    page.machine.sends_nothing(why);
    page.click(Role::Button, ASK);
    for told in [
        None,
        Some(sample::from_a_shared_site()),
        Some(sample::with_a_changed_recipe()),
    ] {
        let is_found = told.is_some();
        if let Some(told) = told {
            found(&mut page);
            let id = sample::found_by_the_agent().id;
            page.machine.say(id.clone(), Ok(told));
            page.app.update_in(page.win, |app, w, cx| {
                app.go(Route::Discover(None), w, cx);
                app.go(Route::Item(id), w, cx);
            });
            page.win.run_until_parked();
        }
        for text in [13, 20] {
            page.app.update_in(page.win, |app, _, cx| {
                app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                cx.notify();
            });
            for (width, height) in [(1120., 760.), (704., 440.), (460., 760.), (440., 340.)] {
                page.resize(width, height);
                assert_nothing_leaves(&mut page, width, &format!("{is_found} {text}px {width}x{height}"));
            }
        }
    }
}

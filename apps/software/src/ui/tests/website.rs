// SPDX-License-Identifier: MIT

use super::*;
use crate::ui::frame::IN_SHORT;
use crate::ui::view::HOST;
use crowbar_ui::crowbar_theme::typography::TextSize;
use crowbar_vendor_apps::{LookedUp, Website};
use crowbaros_software::model::act::Tab;
use crowbaros_software::model::item::{self, AppItem, ItemId};
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::page::working;
use crowbaros_software::model::website::{ADD_A_WEBSITE, ADD_IT};
use crowbaros_software::sample::{self, catalog};
use gpui::TextRun;
use std::path::PathBuf;

const NEWS: &str = "news.ycombinator.com";
const AT_NEWS: &str = "https://news.ycombinator.com/";
const LOOK: &str = "Look up the address";
const STOP: &str = "Stop looking it up";

fn site() -> Website {
    Website {
        address: AT_NEWS.into(),
        name: "Hacker News".into(),
        icon: None,
        unread: None,
    }
}

fn form(cx: &mut TestAppContext) -> Shown<'_> {
    let page = shown(Opening::At(Route::Website), cx);
    page.win.update(|w, _| w.activate_window());
    page.win.run_until_parked();
    page.machine.asked();
    page
}

fn types(page: &mut Shown<'_>, text: &str) {
    page.win.simulate_input(text);
    page.win.run_until_parked();
}

fn finds(page: &mut Shown<'_>, nth: usize, told: LookedUp) {
    page.machine.finds(nth, Ok(told));
    page.win.run_until_parked();
}

fn text_of(page: &mut Shown<'_>, field: &str) -> String {
    let tree = page.tree();
    let field = tree.assert_visible(Role::TextInput, field);
    field.value.clone().unwrap_or_default()
}

fn says(page: &mut Shown<'_>, words: &str) {
    page.tree().assert_visible(Role::Status, words);
}

fn found(page: &mut Shown<'_>) {
    page.machine.has_site(NEWS, vec![Ok(LookedUp::New(site()))]);
    types(page, NEWS);
    page.keys("enter");
}

fn adds(name: &str, icon: Option<&[u8]>) -> Asked {
    Asked::Start(JobRequest::AddWebsite {
        address: AT_NEWS.into(),
        name: name.into(),
        icon: icon.map(<[u8]>::to_vec),
    })
}

pub(super) fn adding(how: Option<How>) -> JobView {
    JobView {
        item: ItemId::Website(AT_NEWS.into()),
        name: format!("Hacker News ({NEWS})"),
        doing: Doing::Add,
        stage: "Looking it up",
        percent: None,
        ended: how.map(|how| Ended {
            how,
            why: (how == How::Failed).then(|| "The disk is full.".into()),
            notes: Vec::new(),
            printed: (how == How::Failed).then(|| "No space left on device".into()),
        }),
        ..sample::installing()
    }
}

fn catalog_with(own: &[AppItem]) -> Reading {
    let mut apps = catalog(Path::new(""));
    apps.extend(own.iter().cloned());
    let warnings = Vec::new();
    Reading::Catalog { apps, warnings }
}

#[gpui::test]
fn a_website_is_added_with_the_keyboard_alone_from_its_address_to_its_open_button(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(Some(Tab::WebApps))), cx);
    page.machine.asked();
    page.tab_to(ADD_A_WEBSITE);
    page.keys("enter");
    page.tree().assert_visible(Role::Heading, ADD_A_WEBSITE);
    assert_eq!(page.focused(), "Address");
    types(&mut page, NEWS);
    says(&mut page, "Press Enter to look up its name and icon.");
    page.keys("enter enter");
    assert_eq!(page.machine.asked(), [Asked::LookUp(NEWS.into())]);
    says(&mut page, "Looking it up…");
    finds(&mut page, 0, LookedUp::Reading(site()));
    says(&mut page, &format!("Website at {NEWS}. Reading its name and icon…"));
    assert!(page.tree().assert_visible(Role::Button, "Add the website").disabled);
    finds(&mut page, 0, LookedUp::New(site()));
    page.machine.ends_looking();
    page.win.run_until_parked();
    says(&mut page, &format!("Website at {NEWS}"));
    assert_eq!(text_of(&mut page, "Name"), "Hacker News");
    let mut stops = vec![page.focused()];
    for _ in 0..4 {
        page.keys("tab");
        stops.push(page.focused());
    }
    assert_eq!(
        stops,
        ["Address", "Name", "Choose an icon", "Add Hacker News", "Cancel"]
    );
    page.keys("shift-tab shift-tab shift-tab end");
    types(&mut page, "!");
    assert_eq!(page.machine.asked(), [], "nothing begins before Add");
    page.keys("tab tab");
    assert_eq!(page.focused(), "Add Hacker News!");
    page.keys("enter");
    assert_eq!(page.machine.asked(), [adds("Hacker News!", None)]);
    page.tree().assert_visible(Role::Heading, "Hacker News!");
    page.tree().assert_visible(Role::Label, &format!("Website at {NEWS}"));
    let named = format!("Adding Hacker News! ({NEWS})");
    assert_eq!(page.focused(), named);
    let job = |how| JobView {
        name: format!("Hacker News! ({NEWS})"),
        ..adding(how)
    };
    page.job(Some(job(None)));
    assert_eq!(page.focused(), format!("Cancel {named}"));
    page.job(Some(JobView {
        can_stop: false,
        ..job(None)
    }));
    let own = AppItem {
        name: "Hacker News!".into(),
        ..sample::own_website()
    };
    page.machine
        .set(Part::Catalog, catalog_with(std::slice::from_ref(&own)));
    page.job(Some(job(Some(How::Done))));
    assert_eq!(page.route(), Route::Item(own.id.clone()));
    assert_eq!(page.focused(), format!("Open {}", own.label()));
    let seen = Asked::Seen(sample::installing().job);
    assert!(page.machine.asked().contains(&seen), "its result is left");
    page.keys("alt-left");
    page.tree().assert_visible(Role::Heading, "Websites you added");
    page.tab_to(ADD_A_WEBSITE);
    page.keys("enter");
    assert_eq!(
        (text_of(&mut page, "Address"), text_of(&mut page, "Name")),
        Default::default()
    );
}

#[gpui::test]
fn a_window_opened_while_a_website_is_added_goes_to_its_page_too(cx: &mut TestAppContext) {
    let mut page = form(cx);
    page.job(Some(adding(None)));
    page.tree().assert_visible(Role::Heading, "Hacker News");
    page.reads(Part::Catalog, catalog_with(&[sample::own_website()]));
    page.job(Some(adding(Some(How::Done))));
    assert_eq!(page.route(), Route::Item(sample::own_website().id));
}

#[gpui::test]
fn a_website_added_before_its_job_was_seen_to_run_goes_to_its_page_too(cx: &mut TestAppContext) {
    let mut page = form(cx);
    found(&mut page);
    page.tab_to("Add Hacker News");
    page.keys("enter");
    page.machine.set(Part::Catalog, catalog_with(&[sample::own_website()]));
    page.job(Some(adding(Some(How::Done))));
    assert_eq!(page.route(), Route::Item(sample::own_website().id));
}

#[gpui::test]
fn a_website_whose_app_is_nowhere_once_it_was_added_leaves_no_progress_behind(cx: &mut TestAppContext) {
    let mut page = form(cx);
    page.job(Some(adding(None)));
    page.job(Some(adding(Some(How::Done))));
    page.tree().assert_visible(Role::Heading, ADD_A_WEBSITE);
}

#[gpui::test]
fn a_new_address_ends_the_look_up_before_it_and_its_answers_are_never_heard(cx: &mut TestAppContext) {
    let mut page = form(cx);
    types(&mut page, "first.example");
    page.keys("enter");
    assert!(page.machine.is_wanted(0));
    page.keys("ctrl-a");
    types(&mut page, NEWS);
    assert!(!page.machine.is_wanted(0));
    finds(&mut page, 0, LookedUp::Known { name: "discord".into() });
    says(&mut page, "Press Enter to look up its name and icon.");
    page.keys("enter");
    finds(&mut page, 1, LookedUp::New(site()));
    finds(&mut page, 0, LookedUp::Known { name: "discord".into() });
    says(&mut page, &format!("Website at {NEWS}"));
    page.keys("end");
    types(&mut page, "/a");
    assert_eq!(text_of(&mut page, "Name"), "", "the name was the other page's");
}

#[gpui::test]
fn going_on_to_the_name_looks_the_address_up_and_a_name_of_the_persons_own_stays(cx: &mut TestAppContext) {
    let mut page = form(cx);
    page.keys("tab");
    assert_eq!((page.focused().as_str(), page.machine.asked()), ("Name", vec![]));
    page.keys("shift-tab");
    types(&mut page, NEWS);
    page.keys("tab");
    assert_eq!(page.focused(), LOOK);
    page.keys("tab");
    assert_eq!(page.machine.asked(), [Asked::LookUp(NEWS.into())]);
    types(&mut page, "News");
    finds(&mut page, 0, LookedUp::Reading(site()));
    says(&mut page, "Reading the site's icon… Add waits for it.");
    page.keys("enter");
    assert_eq!(page.machine.asked(), [], "its icon is on its way");
    assert!(page.tree().assert_visible(Role::Button, "Add News").disabled);
    finds(&mut page, 0, LookedUp::New(site()));
    assert_eq!(text_of(&mut page, "Name"), "News");
    page.keys("enter");
    assert_eq!(page.machine.asked(), [adds("News", None)]);
}

#[gpui::test]
fn a_look_up_is_called_off_by_its_button_by_escape_and_by_leaving(cx: &mut TestAppContext) {
    for how in ["button", "escape", "leave", "cancel"] {
        let mut page = form(cx);
        types(&mut page, NEWS);
        page.click(Role::Button, LOOK);
        finds(&mut page, 0, LookedUp::Reading(site()));
        assert!(page.machine.is_wanted(0));
        match how {
            "button" => page.click(Role::Button, STOP),
            "escape" => page.keys("escape"),
            "leave" => page.keys("ctrl-2"),
            _ => page.click(Role::Button, "Cancel"),
        }
        assert!(!page.machine.is_wanted(0), "{how}");
        finds(
            &mut page,
            0,
            LookedUp::New(Website {
                name: "Late".into(),
                ..site()
            }),
        );
        match how {
            "leave" => {
                assert_eq!(page.route(), Route::Installed);
                page.keys("alt-left");
                assert_eq!(text_of(&mut page, "Address"), NEWS);
                page.tree().assert_visible(Role::Button, LOOK);
            }
            "cancel" => {
                assert_eq!(page.route(), Route::Discover(None));
                page.keys("ctrl-1");
            }
            _ => {
                assert_eq!(text_of(&mut page, "Name"), "Hacker News");
                assert!(!page.tree().assert_visible(Role::Button, "Add Hacker News").disabled);
                page.keys("escape");
                assert_eq!(page.route(), Route::Discover(None), "{how}");
            }
        }
    }
}

#[gpui::test]
fn what_is_wrong_with_an_address_is_said_and_what_was_typed_stays(cx: &mut TestAppContext) {
    let mut page = form(cx);
    let why = "“notes” isn't a website's address.";
    page.machine.has_site("notes", vec![Err(why.into())]);
    types(&mut page, "notes");
    page.keys("enter");
    page.tree().assert_visible(Role::Alert, why);
    assert_eq!(
        (page.focused().as_str(), text_of(&mut page, "Address").as_str()),
        ("Address", "notes")
    );
    let known = LookedUp::Known { name: "discord".into() };
    page.machine.has_site("discord.com/app", vec![Ok(known)]);
    page.keys("ctrl-a");
    types(&mut page, "discord.com/app");
    page.keys("enter");
    page.tree()
        .assert_visible(Role::Alert, "Discord is this website already.");
    page.keys("tab");
    assert_eq!(page.focused(), "Show Discord");
    page.keys("enter");
    assert_eq!(page.route(), Route::Item(sample::app("discord")));
    page.click(Role::Button, "Back to Add a website");
    assert_eq!(text_of(&mut page, "Address"), "discord.com/app");
}

#[gpui::test]
fn a_chosen_icon_is_drawn_while_the_person_goes_on(cx: &mut TestAppContext) {
    let mut page = form(cx);
    found(&mut page);
    page.machine.asked();
    let choose = |page: &mut Shown<'_>, button: &str, file: Option<&str>| {
        page.click(Role::Button, button);
        assert!(page.win.did_prompt_for_paths());
        let file = file.map(PathBuf::from);
        page.win.simulate_path_prompt_response(|asked| {
            assert!(asked.files && !asked.directories && !asked.multiple);
            file.map(|file| vec![file])
        });
        page.win.run_until_parked();
    };
    choose(&mut page, "Choose an icon", None);
    says(&mut page, "The site gives no icon that can be used");
    choose(&mut page, "Choose an icon", Some("/slow.svg"));
    says(&mut page, "Reading slow.svg… Add waits for it.");
    assert!(page.machine.is_drawing(0));
    choose(&mut page, "Choose another icon", Some("/notes.txt"));
    assert!(!page.machine.is_drawing(0) && page.machine.is_drawing(1));
    page.machine.draws(1, Err("“notes.txt” can't be the icon.".into()));
    page.machine.draws(0, Ok(b"late".into()));
    page.win.run_until_parked();
    page.tree()
        .assert_visible(Role::Alert, "“notes.txt” can't be the icon.");
    says(&mut page, "The site gives no icon that can be used");
    choose(&mut page, "Choose an icon", Some("/mine.svg"));
    let drawn = ["/slow.svg", "/notes.txt", "/mine.svg"].map(|file| Asked::DrawIcon(file.into()));
    assert_eq!(page.machine.asked(), drawn);
    page.tab_to("Name");
    page.keys("enter");
    assert_eq!(page.machine.asked(), [], "Add waits for the picture");
    assert!(page.tree().assert_visible(Role::Button, "Add Hacker News").disabled);
    page.machine.draws(2, Ok(b"mine".into()));
    page.win.run_until_parked();
    page.click(Role::Button, "Add Hacker News");
    assert_eq!(page.machine.asked(), [adds("Hacker News", Some(b"mine"))]);
}

#[gpui::test]
fn a_drawing_ends_when_its_file_is_left_out_or_the_form_is_left_by_cancel(cx: &mut TestAppContext) {
    for how in ["Leave the icon out", "Cancel"] {
        let mut page = form(cx);
        found(&mut page);
        page.click(Role::Button, "Choose an icon");
        page.win
            .simulate_path_prompt_response(|_| Some(vec!["/slow.svg".into()]));
        page.win.run_until_parked();
        assert!(page.machine.is_drawing(0));
        page.click(Role::Button, how);
        assert!(!page.machine.is_drawing(0), "{how}");
    }
}

fn chooses(page: &mut Shown<'_>, button: &str, file: &str) {
    page.click(Role::Button, button);
    page.win.simulate_path_prompt_response(|_| Some(vec![file.into()]));
    page.win.run_until_parked();
}

#[gpui::test]
fn a_chosen_file_is_drawn_only_while_the_form_is_there(cx: &mut TestAppContext) {
    let mut page = form(cx);
    found(&mut page);
    chooses(&mut page, "Choose an icon", "/slow.svg");
    page.keys("ctrl-2");
    assert!(!page.machine.is_drawing(0));
    page.keys("alt-left");
    assert!(page.machine.is_drawing(1));
    page.machine.draws(1, Ok(b"slow".into()));
    page.win.run_until_parked();
    page.click(Role::Button, "Choose another icon");
    page.machine.asked();
    page.keys("ctrl-2");
    page.win
        .simulate_path_prompt_response(|_| Some(vec!["/late.svg".into()]));
    page.win.run_until_parked();
    assert_eq!(page.machine.asked(), [], "it was chosen after the form was left");
    page.keys("alt-left");
    assert_eq!(page.machine.asked(), [Asked::DrawIcon("/late.svg".into())]);
    page.machine.draws(2, Ok(b"late".into()));
    page.win.run_until_parked();
    page.keys("ctrl-2 alt-left");
    assert_eq!(page.machine.asked(), [], "it has its picture");
}

#[gpui::test]
fn the_focus_stays_with_the_icon_when_the_button_that_left_it_out_goes(cx: &mut TestAppContext) {
    let mut page = form(cx);
    found(&mut page);
    chooses(&mut page, "Choose an icon", "/mine.svg");
    page.tab_to("Leave the icon out");
    page.keys("enter");
    assert_eq!(page.focused(), "Choose an icon");
    chooses(&mut page, "Choose an icon", "/notes.txt");
    page.tab_to("Leave the icon out");
    page.machine.draws(1, Err("“notes.txt” can't be the icon.".into()));
    page.win.run_until_parked();
    assert_eq!(page.focused(), "Choose an icon");

    let mut page = form(cx);
    let icon = Some(b"a picture".into());
    page.machine
        .has_site(NEWS, vec![Ok(LookedUp::New(Website { icon, ..site() }))]);
    types(&mut page, NEWS);
    page.keys("enter");
    chooses(&mut page, "Choose another icon", "/mine.svg");
    page.tab_to("Use the site's icon");
    page.keys("enter");
    assert_eq!(page.focused(), "Choose another icon");
}

#[gpui::test]
fn a_name_or_an_icon_with_no_address_is_never_taken_away_by_another_website_that_is_added(cx: &mut TestAppContext) {
    for filled in ["name", "icon"] {
        let mut page = form(cx);
        if filled == "name" {
            page.tab_to("Name");
            types(&mut page, "Mine");
        } else {
            chooses(&mut page, "Choose an icon", "/mine.svg");
        }
        page.job(Some(adding(None)));
        page.machine.set(Part::Catalog, catalog_with(&[sample::own_website()]));
        page.job(Some(adding(Some(How::Done))));
        assert_eq!(page.route(), Route::Website, "{filled}");
        match filled {
            "name" => assert_eq!(text_of(&mut page, "Name"), "Mine"),
            _ => says(&mut page, "Reading mine.svg… Add waits for it."),
        }
    }
}

#[gpui::test]
fn the_icon_that_is_shown_is_handed_to_the_job(cx: &mut TestAppContext) {
    let mut page = form(cx);
    let with_its_icon = Website {
        icon: Some(b"a picture".into()),
        ..site()
    };
    page.machine.has_site(NEWS, vec![Ok(LookedUp::New(with_its_icon))]);
    types(&mut page, NEWS);
    page.keys("enter");
    page.machine.asked();
    page.click(Role::Button, "Add Hacker News");
    assert_eq!(page.machine.asked(), [adds("Hacker News", Some(b"a picture"))]);
}

#[gpui::test]
fn a_look_up_that_no_answer_came_of_can_be_tried_again_with_a_mouse(cx: &mut TestAppContext) {
    let mut page = form(cx);
    types(&mut page, NEWS);
    page.keys("enter");
    page.machine.ends_looking();
    page.win.run_until_parked();
    page.tree()
        .assert_visible(Role::Alert, "It can't be looked up right now. Try again.");
    page.machine.asked();
    page.click(Role::Button, "Look up the address again");
    assert_eq!(page.machine.asked(), [Asked::LookUp(NEWS.into())]);
}

#[gpui::test]
fn the_host_of_a_website_that_is_added_is_whole_beside_its_name_on_every_page(cx: &mut TestAppContext) {
    let host = "a-rather-long-part.of-its-host.example";
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.job(Some(JobView {
        item: ItemId::Website(format!("https://{host}/")),
        name: format!("{} ({host})", "Google Calendar ".repeat(3).trim()),
        ..adding(None)
    }));
    let tree = page.tree();
    let shown = tree.assert_visible(Role::Label, host);
    let scale = f64::from(page.win.update(|w, _| w.scale_factor()));
    let sidebar = tree.assert_visible(Role::TabList, "Pages");
    let (host, sidebar) = (shown.bounds.unwrap(), sidebar.bounds.unwrap());
    assert!(host.x1 <= sidebar.x1, "{host:?} {sidebar:?}");
    assert!(
        (host.y1 - host.y0) / scale > 30.,
        "it goes on in a second line: {host:?}"
    );
}

#[gpui::test]
fn a_file_is_asked_for_once_however_often_the_button_is_pressed(cx: &mut TestAppContext) {
    let mut page = form(cx);
    page.tab_to("Choose an icon");
    page.keys("enter enter space");
    page.win.simulate_path_prompt_response(|_| None);
    page.win.run_until_parked();
    assert!(!page.win.did_prompt_for_paths());
    page.keys("enter");
    assert!(page.win.did_prompt_for_paths());
}

#[gpui::test]
fn a_website_that_was_not_added_leaves_the_form_as_it_was_and_says_why(cx: &mut TestAppContext) {
    let mut page = form(cx);
    found(&mut page);
    page.machine
        .refuse("Spotify is being installed. Try again when it is done.");
    page.click(Role::Button, "Add Hacker News");
    page.tree()
        .assert_visible(Role::Alert, "Spotify is being installed. Try again when it is done.");
    assert_eq!(text_of(&mut page, "Name"), "Hacker News");

    let mut page = form(cx);
    found(&mut page);
    page.tab_to("Add Hacker News");
    page.keys("enter");
    page.job(Some(adding(None)));
    page.job(Some(adding(Some(How::CalledOff))));
    assert_eq!(page.focused(), "Add Hacker News");
    page.keys("enter");
    page.job(Some(adding(None)));
    page.job(Some(adding(Some(How::Failed))));
    let title = format!("Hacker News ({NEWS}) wasn't added");
    page.tree().assert_visible(Role::Heading, &title);
    page.tree()
        .assert_visible(Role::Alert, &format!("{title}. The disk is full."));
    assert_eq!(page.focused(), "Add Hacker News");
    page.click(Role::Button, "Details");
    page.tree().assert_visible(Role::Label, "No space left on device");
    page.machine.asked();
    page.keys("ctrl-2");
    assert_eq!(page.machine.asked(), [Asked::Seen(sample::installing().job)]);
    page.click(Role::Button, &format!("Details: {title}"));
    assert_eq!(page.route(), Route::Website);
    assert_eq!(text_of(&mut page, "Name"), "Hacker News");
}

#[gpui::test]
fn the_sidebar_leads_to_the_website_that_is_added_and_another_address_waits_for_it(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.job(Some(adding(None)));
    page.click(Role::Button, &format!("Adding Hacker News ({NEWS}), Looking it up"));
    page.tree().assert_visible(Role::Heading, "Hacker News");
    page.click(Role::Button, &format!("Cancel Adding Hacker News ({NEWS})"));
    assert!(page.machine.asked().contains(&Asked::Cancel(sample::installing().job)));
    page.keys("ctrl-l");
    types(&mut page, "other.example");
    page.click(Role::Button, ADD_IT);
    page.machine.set(Part::Catalog, catalog_with(&[sample::own_website()]));
    page.job(Some(adding(Some(How::Done))));
    assert_eq!(page.route(), Route::Website);
    assert_eq!(text_of(&mut page, "Address"), "other.example");
}

#[gpui::test]
fn a_link_opens_the_form_and_never_changes_what_is_typed_in_it(cx: &mut TestAppContext) {
    let mut page = form(cx);
    types(&mut page, NEWS);
    let follow = |page: &mut Shown<'_>, link: &str| {
        let request = ControlRequest::Navigate {
            target: Some(link.into()),
        };
        page.app.update_in(page.win, |app, w, cx| app.navigate(request, w, cx));
        page.win.run_until_parked();
    };
    for link in ["crowbar-packages://website", "crowbar-packages://website/evil.example"] {
        follow(&mut page, link);
    }
    page.tree().assert_visible(Role::Alert, LEADS_NOWHERE);
    follow(&mut page, "crowbar-packages://website");
    assert_eq!(
        (page.route(), text_of(&mut page, "Address")),
        (Route::Website, NEWS.into())
    );
    assert_eq!(page.machine.asked(), [], "a link looks nothing up");
}

#[gpui::test]
fn a_search_that_finds_nothing_offers_to_add_an_address_and_nothing_else(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.keys("ctrl-l");
    types(&mut page, "localsend");
    page.tree().assert_visible(Role::Heading, "Nothing called “localsend”");
    assert!(page.tree().find(Role::Button, ADD_IT).is_none());
    page.keys("ctrl-a");
    types(&mut page, NEWS);
    page.machine.asked();
    page.tab_to(ADD_IT);
    page.keys("enter");
    assert_eq!(page.route(), Route::Website);
    assert_eq!(
        (page.focused().as_str(), text_of(&mut page, "Address").as_str()),
        ("Address", NEWS)
    );
    assert_eq!(page.machine.asked(), [Asked::LookUp(NEWS.into())]);
    page.keys("escape alt-left");
    page.tree()
        .assert_visible(Role::Heading, &format!("Nothing called “{NEWS}”"));
    page.reads(Part::Void, Reading::Void(Loaded::Loading));
    assert!(
        page.tree().find(Role::Button, ADD_IT).is_none(),
        "it may still be found"
    );
}

#[gpui::test]
fn a_double_click_on_look_up_does_not_stop_it(cx: &mut TestAppContext) {
    let mut page = form(cx);
    types(&mut page, NEWS);
    let on = page.tree().assert_visible(Role::Button, LOOK).clone();
    super::presses::press(&mut page, &on, 1);
    super::presses::press(&mut page, &on, 2);
    assert!(page.machine.is_wanted(0));
}

#[gpui::test]
fn the_form_holds_its_controls_in_every_state_at_every_size(cx: &mut TestAppContext) {
    let long = "Its name and icon can't be read. ".repeat(4);
    let unread = Website {
        address: format!("https://{}.example.org/", "a-long-part-of-a-host.".repeat(6)),
        name: "W".repeat(40),
        unread: Some(long.clone()),
        ..site()
    };
    let states: [Vec<Said<LookedUp>>; 5] = [
        vec![],
        vec![Ok(LookedUp::Reading(site()))],
        vec![Err(long)],
        vec![Ok(LookedUp::Known { name: "discord".into() })],
        vec![Ok(LookedUp::New(unread))],
    ];
    for (at, answers) in states.into_iter().enumerate() {
        let mut page = form(cx);
        page.machine.finds_later(NEWS, answers);
        types(&mut page, NEWS);
        page.keys("enter");
        page.job((at == 4).then(|| adding(Some(How::Failed))));
        for text in [13, 20] {
            page.app.update_in(page.win, |app, _, cx| {
                app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                cx.notify();
            });
            for (width, height) in [(1120., 760.), (704., 440.), (460., 760.), (440., 340.)] {
                page.resize(width, height);
                let at = format!("state {at} {text}px {width}x{height}");
                super::navigation::assert_nothing_leaves(&mut page, width, &at);
            }
        }
    }
}

pub(super) fn has_text_of(page: &mut Shown<'_>, size: u8) {
    page.app.update_in(page.win, |app, _, cx| {
        app.pen.p = app.pen.p.with_text_size(TextSize::new(size).unwrap());
        cx.notify();
    });
    page.win.run_until_parked();
}

#[gpui::test]
fn what_is_said_of_an_icon_goes_on_in_a_second_line_where_one_is_too_short(cx: &mut TestAppContext) {
    let mut page = form(cx);
    found(&mut page);
    page.resize(440., 760.);
    has_text_of(&mut page, 20);
    let tree = page.tree();
    let words = tree.assert_visible(Role::Status, "The site gives no icon that can be used");
    let scale = f64::from(page.win.update(|w, _| w.scale_factor()));
    let words = words.bounds.unwrap();
    assert!((words.y1 - words.y0) / scale > 45., "{words:?}");
}

fn assert_holds(page: &mut Shown<'_>, place: &'static str, words: &str, at: &str) {
    let there = page.win.debug_bounds(place).unwrap().size;
    let interface = page.app.read_with(page.win, |app, _| app.pen.p.interface);
    let size = interface.px(12.);
    let run = TextRun {
        len: words.len(),
        font: interface.font(),
        ..TextRun::default()
    };
    let needed = page.win.update(|w, _| {
        let line = w.text_system().shape_line(words.to_owned().into(), size, &[run], None);
        line.width
    });
    let lines = (there.height / (size * 1.5)).round();
    assert!(
        needed <= there.width * lines + px(1.),
        "{at}: {place} has {there:?} for {needed:?}"
    );
}

#[gpui::test]
fn the_end_of_a_host_is_in_every_row_and_in_the_narrow_bar_at_every_size(cx: &mut TestAppContext) {
    let host = "calendar.google.com.sign-in.evil.example";
    let mut own = sample::own_website();
    own.line = format!("Website at {host} · Its recipe is gone");
    own.from = item::From::Web(host.into());
    let adding = JobView {
        item: ItemId::Website(format!("https://{host}/")),
        name: format!("Calendar ({host})"),
        ..adding(None)
    };
    let removing = JobView::of_a_removal(&own);
    let routes = [Route::Discover(Some(Tab::WebApps)), Route::Installed];
    for (route, job) in routes.into_iter().zip([adding, removing]) {
        let mut page = shown(Opening::At(route.clone()), cx);
        page.reads(Part::Catalog, catalog_with(std::slice::from_ref(&own)));
        page.job(Some(job));
        for text in [13, 20] {
            has_text_of(&mut page, text);
            for width in [1120., 860., 720., 460., 440.] {
                page.resize(width, 760.);
                let at = format!("{route:?} {text}px {width}");
                assert_holds(&mut page, HOST, &own.line, &at);
                if page.tree().find(Role::Label, host).is_none() {
                    let short = working(&page.app.read_with(page.win, |app, _| app.shelf.clone())).unwrap();
                    assert!(short.in_short().ends_with(".sign-in.evil.example"), "{at}");
                    assert_holds(&mut page, IN_SHORT, &short.in_short(), &at);
                }
            }
        }
    }
}

fn assert_the_open_tab_is_in_view(page: &mut Shown<'_>, width: f64, at: &str) {
    let tree = page.tree();
    let tab = tree.assert_visible(Role::Tab, "Web apps");
    let scale = f64::from(page.win.update(|w, _| w.scale_factor()));
    assert_eq!(tab.selected, Some(true));
    assert!(tab.bounds.unwrap().x1 / scale <= width, "{at}: {:?}", tab.bounds);
}

#[gpui::test]
fn the_open_tab_is_in_view_when_the_person_is_back_and_once_the_window_is_narrow(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(Some(Tab::WebApps))), cx);
    page.resize(460., 760.);
    assert_the_open_tab_is_in_view(&mut page, 460., "made narrow");
    page.tab_to(ADD_A_WEBSITE);
    page.keys("enter alt-left");
    assert_the_open_tab_is_in_view(&mut page, 460., "back");
}

#[gpui::test]
fn the_open_tab_is_in_view_beside_the_sidebar_too_whatever_the_width_and_the_text_size(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(Some(Tab::WebApps))), cx);
    for (text, width) in [(13, 720.), (13, 1120.), (20, 1120.), (20, 860.), (13, 860.), (13, 720.)] {
        page.resize(width, 660.);
        has_text_of(&mut page, text);
        assert_the_open_tab_is_in_view(&mut page, f64::from(width), &format!("{text}px {width}"));
    }
}

#[gpui::test]
fn an_app_whose_icon_is_another_one_since_a_job_or_since_it_was_removed_is_shown_with_that_one(
    cx: &mut TestAppContext,
) {
    use crate::ui::logo::first_pixel;
    use crowbaros_software::model::item::Picture;
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| Picture::File {
        path: folder.path().join(name),
        plate: false,
    };
    let paint = |name: &str, color: &str| {
        let shape = format!(r#"<rect width="8" height="8" fill="{color}"/>"#);
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">{shape}</svg>"#);
        std::fs::write(folder.path().join(name), svg).unwrap();
    };
    let [first, stand_in] = ["first.svg", "stand-in.svg"];
    let mut page = shown(Opening::At(Route::Installed), cx);
    let [red, lime, blue] = [[0, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255]];
    for (name, picture, or_else) in [
        (first, file(first), None),
        (stand_in, file("cannot-be-drawn.svg"), Some(file(stand_in))),
    ] {
        let mut own = sample::own_website();
        own.icon.picture = Some(picture);
        own.icon.or_else = or_else;
        let mut colors = Vec::new();
        for color in ["red", "blue"] {
            paint(name, color);
            page.reads(Part::Catalog, catalog_with(std::slice::from_ref(&own)));
            page.tree().assert_visible(Role::Link, &own.label());
            let edge = page.win.update(|w, _| (36. * w.scale_factor()).ceil() as u32);
            let mut look = |page: &mut Shown<'_>| {
                colors.push(page.win.update(|_, cx| first_pixel(&file(name), edge, cx)).unwrap());
            };
            look(&mut page);
            page.job(Some(sample::installing()));
            paint(name, "lime");
            page.job(Some(adding(Some(How::Done))));
            look(&mut page);
            page.job(None);
            page.reads(Part::Catalog, catalog_with(&[]));
        }
        assert_eq!(colors, [red, lime, blue, lime], "{name}");
    }
}

fn widths_in_each_frame(page: &mut Shown<'_>) -> Vec<Option<f32>> {
    let mut widths = Vec::new();
    loop {
        let drawn = page.win.debug_bounds(crate::ui::logo::DRAWN);
        widths.push(drawn.map(|drawn| f32::from(drawn.size.width).round()));
        if !page.win.executor().tick() {
            break;
        }
    }
    widths.dedup();
    widths
}

#[gpui::test(iterations = 8)]
fn an_app_keeps_a_picture_in_every_frame_while_the_one_it_has_from_now_on_loads(cx: &mut TestAppContext) {
    use crowbaros_software::model::item::{Picture, State};
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str, plate| {
        let path = folder.path().join(name);
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
        std::fs::write(&path, svg).unwrap();
        Picture::File { path, plate }
    };
    let app = |is_there: bool, picture: &Picture, or_else: Option<&Picture>| {
        let mut app = sample::own_website();
        app.opens.take_if(|_| !is_there);
        app.state = if is_there {
            State::Installed
        } else {
            State::NotInstalled
        };
        app.icon.picture = Some(picture.clone());
        app.icon.or_else = or_else.cloned();
        app
    };
    let [of_the_catalog, its_own] = [file("logo.svg", true), file("own.svg", false)];
    let cannot_be_drawn = Picture::Entry("gone.desktop".into());
    let offered = app(false, &of_the_catalog, None);
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.reads(Part::Catalog, catalog_with(std::slice::from_ref(&offered)));
    page.app.update_in(page.win, |app, w, cx| {
        app.go(Route::Item(offered.id.clone()), w, cx);
    });
    page.win.run_until_parked();
    let mut widths_after = |part: Part, reading: Reading| {
        page.machine.set(part, reading);
        widths_in_each_frame(&mut page)
    };
    let mut widths = |app: &AppItem| widths_after(Part::Catalog, catalog_with(std::slice::from_ref(app)));
    let (on_a_plate, whole) = (Some(52.), Some(72.));
    let installed = app(true, &its_own, Some(&of_the_catalog));
    for _ in 0..2 {
        assert_eq!(widths(&installed), [on_a_plate, whole], "installed");
        assert_eq!(widths(&offered), [whole, on_a_plate], "removed");
    }
    let broken = app(true, &cannot_be_drawn, Some(&of_the_catalog));
    assert_eq!(widths(&broken), [on_a_plate]);
    widths(&app(false, &its_own, None));
    let of_an_own_recipe = app(true, &its_own, Some(&cannot_be_drawn));
    assert_eq!(widths(&of_an_own_recipe), [whole], "an icon that the person gave it");
    let stood_in_for = app(true, &cannot_be_drawn, Some(&its_own));
    assert_eq!(widths(&stood_in_for), [whole]);
    widths(&installed);
    for job in [sample::installing(), adding(Some(How::Done))] {
        let (app, updating) = (Some(job), None);
        assert_eq!(widths_after(Part::Job, Reading::Job { app, updating }), [whole]);
    }
}

#[gpui::test(iterations = 8)]
fn an_app_keeps_its_picture_when_its_page_is_opened_and_left_whether_or_not_a_job_ended_there(cx: &mut TestAppContext) {
    use crowbaros_software::model::item::Picture;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("own.svg");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
    std::fs::write(&path, svg).unwrap();
    let [whole, on_a_plate] = [false, true].map(|plate| Picture::File {
        path: path.clone(),
        plate,
    });
    let mut own = sample::own_website();
    own.icon.picture = Some(whole);
    let mut page = shown(Opening::At(Route::Installed), cx);
    let goes = |page: &mut Shown<'_>, route: Route| {
        page.app.update_in(page.win, |app, w, cx| app.go(route, w, cx));
        widths_in_each_frame(page)
    };
    let mut widths = Vec::new();
    for or_else in [None, Some(on_a_plate)] {
        own.icon.or_else = or_else;
        page.reads(Part::Catalog, catalog_with(std::slice::from_ref(&own)));
        for ends_a_job in [false, true, true] {
            widths.push(goes(&mut page, Route::Item(own.id.clone())));
            if ends_a_job {
                page.job(Some(sample::installing()));
                page.job(Some(adding(Some(How::Done))));
                page.job(None);
            }
            widths.push(goes(&mut page, Route::Installed));
        }
    }
    assert_eq!(widths, [[Some(72.)], [Some(36.)]].repeat(6));
}

#[gpui::test(iterations = 32)]
fn an_app_s_first_picture_is_the_one_that_loads_first_and_no_symbol_follows_it(cx: &mut TestAppContext) {
    use crowbaros_software::model::item::Picture;
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str, plate| {
        let path = folder.path().join(name);
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>"#;
        std::fs::write(&path, svg).unwrap();
        Picture::File { path, plate }
    };
    let mut own = sample::own_website();
    own.icon.picture = Some(file("own.svg", false));
    own.icon.or_else = Some(file("logo.svg", true));
    let mut page = shown(Opening::At(Route::Item(own.id.clone())), cx);
    page.machine
        .set(Part::Catalog, catalog_with(std::slice::from_ref(&own)));
    let widths = widths_in_each_frame(&mut page);
    let drawn = &widths[widths.iter().take_while(|width| width.is_none()).count()..];
    let (on_a_plate, whole) = (Some(52.), Some(72.));
    assert!([&[whole][..], &[on_a_plate, whole]].contains(&drawn), "{widths:?}");
}

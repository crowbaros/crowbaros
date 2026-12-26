// SPDX-License-Identifier: MIT

use super::*;
use crowbar_actions::vendor_apps::catalog::void_apps::PackagedApp;
use crowbaros_software::model::item::{AppItem, State};
use crowbaros_software::model::job::{Doing, Ended, How};
use crowbaros_software::model::remove::OFFER;
use crowbaros_software::model::search::{LOOKING, NOT_FOUND};
use crowbaros_software::model::shelf::{InstalledPackages, VoidRow};
use crowbaros_software::sample::{self, app, catalog};

fn ended(job: JobView, how: How, why: Option<&str>) -> JobView {
    JobView {
        ended: Some(Ended {
            how,
            why: why.map(str::to_owned),
            notes: Vec::new(),
            printed: None,
        }),
        ..job
    }
}

fn removing_chrome() -> JobView {
    JobView {
        item: app("google-chrome"),
        name: "Google Chrome".into(),
        doing: Doing::Remove,
        stage: "Removing",
        percent: None,
        can_stop: false,
        ..sample::installing()
    }
}

fn catalog_with(change: impl Fn(&mut Vec<AppItem>)) -> Reading {
    let mut apps = catalog(Path::new(""));
    change(&mut apps);
    Reading::Catalog {
        apps,
        warnings: Vec::new(),
    }
}

#[gpui::test]
fn the_keyboard_stays_where_install_was_until_the_app_can_be_opened(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(app("spotify"))), cx);
    page.tab_to("Install Spotify");
    page.keys("enter");
    page.job(Some(sample::installing()));
    assert_eq!(page.focused(), "Cancel Installing Spotify");
    page.job(Some(JobView {
        can_stop: false,
        ..sample::installing()
    }));
    assert_eq!(page.focused(), "Installing Spotify");
    page.machine.set(
        Part::Catalog,
        catalog_with(|apps| {
            let spotify = apps.iter_mut().find(|item| item.id == app("spotify")).unwrap();
            spotify.state = State::Installed;
            spotify.opens = Some("spotify.desktop".into());
        }),
    );
    page.job(Some(ended(sample::installing(), How::Done, None)));
    assert_eq!(page.focused(), "Open Spotify");
    page.machine.asked();
    page.keys("enter");
    assert_eq!(page.machine.asked(), [Asked::Open("spotify.desktop".into())]);
}

#[gpui::test]
fn cancel_ends_the_job_that_runs(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(app("spotify"))), cx);
    page.job(Some(sample::installing()));
    page.machine.asked();
    page.click(Role::Button, "Cancel Installing Spotify");
    assert_eq!(page.machine.asked(), [Asked::Cancel(sample::installing().job)]);
}

#[gpui::test]
fn a_failed_install_is_said_on_its_page_and_anywhere_else_until_it_is_left(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.job(Some(ended(
        sample::installing(),
        How::Failed,
        Some("The download did not match its checksum."),
    )));
    page.tree().assert_visible(
        Role::Alert,
        "Spotify wasn't installed. The download did not match its checksum.",
    );
    assert!(
        page.tree()
            .find(Role::Button, "Details: Spotify wasn't installed")
            .is_none()
    );
    page.machine.asked();
    page.click(Role::Button, "Dismiss Spotify wasn't installed");
    assert_eq!(page.machine.asked(), [Asked::Seen(sample::installing().job)]);

    page.app
        .update_in(page.win, |app_, w, cx| app_.go(Route::Item(app("spotify")), w, cx));
    page.win.run_until_parked();
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "Spotify wasn't installed");
    tree.assert_visible(
        Role::Alert,
        "Spotify wasn't installed. The download did not match its checksum.",
    );
    assert!(!tree.assert_visible(Role::Button, "Install Spotify").disabled);
    page.machine.asked();
    page.keys("alt-left");
    assert!(page.machine.asked().contains(&Asked::Seen(sample::installing().job)));
}

#[gpui::test]
fn removing_asks_first_and_hands_the_keyboard_to_the_next_app(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.tab_to("Remove Google Chrome…");
    page.keys("enter");
    assert_eq!(page.focused(), "Cancel");
    page.keys("escape");
    assert_eq!(page.focused(), "Remove Google Chrome…");
    page.keys("enter");
    page.keys("shift-tab space");
    let tick = page.tree();
    let tick = tick.assert_visible(Role::CheckBox, "Also move its settings and data to the Trash");
    assert_eq!(tick.toggled, Some(gpui::accesskit::Toggled::True));
    page.machine.say(app("google-chrome"), Ok(chrome(false)));
    page.keys("space space");
    page.machine.asked();
    page.keys("tab tab enter");
    let request = JobRequest::Remove {
        name: "google-chrome".into(),
        trash: true,
    };
    assert_eq!(page.machine.asked(), [Asked::Start(request)]);
    assert_eq!(page.route(), Route::Installed);
    page.job(Some(removing_chrome()));
    assert_eq!(page.focused(), "Removing Google Chrome");
    page.machine.set(
        Part::Catalog,
        catalog_with(|apps| {
            let chrome = apps.iter_mut().find(|item| item.id == app("google-chrome")).unwrap();
            chrome.state = State::NotInstalled;
        }),
    );
    page.job(Some(ended(removing_chrome(), How::Done, None)));
    assert_eq!(page.focused(), "Linear");
}

fn chrome(is_running: bool) -> Details {
    let Some(Details::App(mut chrome)) = sample::details(&app("google-chrome")) else {
        panic!("Chrome is a download");
    };
    if !is_running {
        chrome.running.clear();
        chrome.trash_waits_for.clear();
    }
    Details::App(chrome)
}

#[gpui::test]
fn an_app_that_runs_has_to_be_closed_before_its_data_goes_and_the_question_sees_that_it_is(cx: &mut TestAppContext) {
    let id = app("google-chrome");
    let ticks: fn(&mut Shown<'_>) = |page| {
        for _ in 0..2 {
            page.click(Role::CheckBox, OFFER);
        }
    };
    let comes_back: fn(&mut Shown<'_>) = |page| {
        page.win.deactivate_window();
        page.win.update(|w, _| w.activate_window());
    };
    let waits: fn(&mut Shown<'_>) = |page| page.win.executor().advance_clock(LOOK_EVERY);
    for (how, looks_again) in [("ticks", ticks), ("comes back", comes_back), ("waits", waits)] {
        let mut page = shown(Opening::At(Route::Remove(id.clone())), cx);
        assert!(
            !page
                .tree()
                .assert_visible(Role::Button, "Remove Google Chrome")
                .disabled
        );
        page.click(Role::CheckBox, OFFER);
        let tree = page.tree();
        tree.assert_visible(Role::Status, "Close Google Chrome first.");
        assert!(tree.assert_visible(Role::Button, "Remove Google Chrome").disabled);
        page.machine.asked();
        page.win.executor().advance_clock(3 * LOOK_EVERY);
        page.win.run_until_parked();
        let asked = page.machine.asked();
        assert!(!asked.is_empty());
        let only_what_is_in_use = |asked: &Asked| *asked == Asked::InUse("google-chrome".into());
        assert!(asked.iter().all(only_what_is_in_use), "{asked:?}");
        page.machine.say(id.clone(), Ok(chrome(false)));
        looks_again(&mut page);
        page.win.run_until_parked();
        let tree = page.tree();
        assert!(
            !tree.assert_visible(Role::Button, "Remove Google Chrome").disabled,
            "{how}"
        );
        page.machine.asked();
        page.win.executor().advance_clock(10 * LOOK_EVERY);
        page.win.run_until_parked();
        assert_eq!(page.machine.asked(), [], "{how}: nothing is looked for any more");
    }
}

#[gpui::test]
fn a_web_app_is_marked_in_a_list_and_no_release_of_it_is_looked_up(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let tree = page.tree();
    tree.assert_visible(Role::Group, "Discord, Voice, video and text communities, Web app");
    page.machine.asked();
    page.click(Role::Link, "Discord");
    let id = app("discord");
    assert_eq!(page.machine.asked(), [Asked::Show { id, release: false }]);
    let tree = page.tree();
    tree.assert_visible(Role::Label, "Voice, video and text communities · Web app");
    tree.assert_visible(
        Role::Group,
        "From: discord.com. Opens in its own window in Chromium, with your sign-ins there.",
    );
    page.tab_to("Install Discord");
    page.keys("enter");
    let request = JobRequest::Install {
        name: "discord".into(),
        revision: "0".repeat(64),
        release: None,
    };
    assert!(page.machine.asked().contains(&Asked::Start(request)));
}

#[gpui::test]
fn a_website_that_goes_with_its_recipe_hands_the_keyboard_to_the_next_app(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.reads(Part::Catalog, catalog_with(|apps| apps.push(sample::own_website())));
    let name = "Hacker News (website-news.ycombinator.com)";
    page.tab_to(&format!("Remove {name}…"));
    page.keys("enter");
    assert_eq!(page.focused(), "Cancel");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, &format!("Remove {name}?"));
    tree.assert_visible(
        Role::Label,
        "Its window and launcher entry go. Your browser keeps the site's data and sign-in.",
    );
    tree.assert_visible(Role::Label, "Your own recipe for it goes too.");
    assert!(tree.controls.iter().all(|control| control.role != Role::CheckBox));
    page.machine.asked();
    page.keys("tab enter");
    let request = JobRequest::Remove {
        name: "website-news.ycombinator.com".into(),
        trash: false,
    };
    assert_eq!(page.machine.asked(), [Asked::Start(request)]);
    let removing = JobView {
        item: sample::own_website().id,
        name: name.into(),
        ..removing_chrome()
    };
    page.job(Some(removing.clone()));
    assert_eq!(page.focused(), format!("Removing {name}"));
    page.reads(Part::Catalog, catalog_with(|_| {}));
    page.job(Some(ended(removing, How::Done, None)));
    assert_eq!(page.focused(), "Linear");
    assert_eq!(page.route(), Route::Installed);
}

#[gpui::test]
fn a_question_that_has_to_wait_says_so(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Remove(app("google-chrome"))), cx);
    page.job(Some(sample::installing()));
    let tree = page.tree();
    tree.assert_visible(Role::Status, "Spotify is being installed. One at a time.");
    assert!(tree.assert_visible(Role::Button, "Remove Google Chrome").disabled);
    tree.assert_visible(Role::Button, "Back to Installed");
}

#[gpui::test]
fn void_is_searched_when_its_list_is_there_and_can_be_asked_again(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.keys("ctrl-l");
    page.win.simulate_input("nothing-has-this-name");
    page.win.run_until_parked();
    page.tree()
        .assert_visible(Role::Heading, "Nothing called “nothing-has-this-name”");
    page.tree().assert_visible(Role::Status, NOT_FOUND);
    page.reads(Part::Void, Reading::Void(Loaded::Loading));
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "“nothing-has-this-name”");
    tree.assert_visible(Role::Status, LOOKING);
    let why = "Void's packages can't be searched right now.";
    page.reads(Part::Void, Reading::Void(Loaded::Failed(why.into())));
    page.tree().assert_visible(Role::Alert, why);
    page.app.update_in(page.win, |app, w, cx| {
        app.act(Act::Retry(Part::Void), w, cx);
        assert_eq!(app.shelf.void, Loaded::Loading);
    });
    page.tree().assert_visible(Role::Alert, why);
    let there = page.machine.clone();
    page.click(Role::Button, "Try again");
    page.tree().assert_visible(Role::Alert, why);
    there.set(Part::Void, Reading::Void(Loaded::Ready(sample::void())));
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Status, NOT_FOUND);
}

#[gpui::test]
fn what_a_failed_job_printed_is_one_step_away_from_every_page(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    let all = "[*] Downloading packages\nERROR: private-command-output";
    let mut failed = ended(sample::installing(), How::Failed, Some("The disk is full."));
    failed.ended.as_mut().unwrap().printed = Some(all.into());
    page.job(Some(failed));
    let is_shown = |page: &mut Shown<'_>| page.tree().find(Role::Label, all).is_some();
    page.tab_to("Details: Spotify wasn't installed");
    page.keys("enter");
    assert_eq!(page.route(), Route::Item(app("spotify")));
    assert_eq!(page.focused(), "Details");
    assert!(is_shown(&mut page));
    page.tree().assert_visible(Role::Heading, "Spotify wasn't installed");
    page.keys("space");
    assert!(!is_shown(&mut page));
    let tree = page.tree();
    assert_eq!(tree.assert_visible(Role::Button, "Details").expanded, Some(false));
    page.keys("space alt-left");
    page.app
        .update_in(page.win, |app_, w, cx| app_.go(Route::Item(app("spotify")), w, cx));
    page.win.run_until_parked();
    assert!(!is_shown(&mut page), "it is folded on a new visit");
}

#[gpui::test]
fn a_package_waits_with_its_removal_while_something_runs(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    page.job(Some(sample::installing()));
    assert!(page.tree().assert_visible(Role::Button, "Remove krita…").disabled);
    page.tab_to("krita");
    page.keys("tab");
    assert_eq!(page.focused(), "LuaJIT", "Tab passes by what is disabled");
    page.job(None);
    page.click(Role::Button, "Remove krita…");
    assert_eq!(page.route(), Route::Remove(ItemId::Package("krita".into())));
}

#[gpui::test]
fn what_is_wrong_with_a_package_is_said_at_every_width_and_text_size(cx: &mut TestAppContext) {
    use crowbar_ui::crowbar_theme::typography::TextSize;
    let mut there = sample::packages();
    there.rows.truncate(2);
    there.rows[0].unfinished = Some("Half removed");
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(there)));
    for text in [13, 20] {
        page.win.update(|_, cx| {
            page.app.update(cx, |app, cx| {
                app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                cx.notify();
            });
        });
        for width in [1120., 800., 704., 460.] {
            page.resize(width, 760.);
            let drawn = page.win.debug_bounds("what is wrong");
            assert!(drawn.is_some(), "{text}px at {width}");
        }
    }
}

#[gpui::test]
fn a_page_that_changes_forgets_the_row_that_was_held(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    for keys in ["ctrl-1", "tab"] {
        page.keys("ctrl-4");
        page.tab_to("krita");
        let is_held = |page: &mut Shown<'_>| page.win.update(|_, cx| page.app.read(cx).held.borrow().is_some());
        assert!(is_held(&mut page));
        if keys == "tab" {
            page.click(Role::Tab, "All of Void 14,917");
        } else {
            page.keys(keys);
        }
        assert!(!is_held(&mut page), "{keys}");
    }
}

#[gpui::test]
fn more_packages_are_shown_when_asked_for(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.keys("ctrl-l");
    page.win.simulate_input("zz-library");
    page.win.run_until_parked();
    let rows = |page: &mut Shown<'_>| {
        let tree = page.tree();
        let names = tree.controls.iter().filter(|control| control.role == Role::Link);
        names.count()
    };
    assert_eq!(rows(&mut page), PACKAGES_AT_ONCE);
    page.tab_to("Show more");
    page.keys("enter");
    assert_eq!(rows(&mut page), 2 * PACKAGES_AT_ONCE);
    assert_eq!(page.focused(), "Show more");
}

#[gpui::test]
fn a_list_of_thousands_draws_only_what_is_near(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::AllOfVoid)), cx);
    let names = |page: &mut Shown<'_>| -> Vec<String> {
        let tree = page.tree();
        let rows = tree.controls.iter().filter(|control| control.role == Role::Link);
        rows.map(|control| control.name.clone()).collect()
    };
    assert!(names(&mut page).len() < 100);
    page.app.update_in(page.win, |app, _, cx| {
        app.scroll.set_offset(gpui::point(px(0.), px(-300_000.)));
        cx.notify();
    });
    page.win.run_until_parked();
    let far = names(&mut page);
    assert!(far.len() < 100, "{}", far.len());
    let near = 300_000 / 47;
    assert!(far.contains(&format!("zz-library-{near:05}")), "{far:?}");
    let tree = page.tree();
    let row = tree.find(Role::Link, &format!("zz-library-{:05}", near + 2)).unwrap();
    let at = row.bounds.unwrap().y0 / f64::from(page.win.update(|w, _| w.scale_factor()));
    assert!(
        (0. ..660.).contains(&at),
        "the row is where its place in the list is: {at}"
    );
}

#[gpui::test]
fn a_package_says_why_it_is_here_and_only_an_added_one_can_go(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    let tree = page.tree();
    tree.assert_visible(Role::Tab, "Installed 605");
    tree.assert_visible(Role::Tab, "All of Void 14,917");
    tree.assert_visible(
        Role::ListItem,
        "krita, Painting and image editing program, 6.0.5.1_1, Added by you",
    );
    assert!(tree.find(Role::Button, "Remove git…").is_none());
    page.click(Role::Button, "Remove krita…");
    page.tree().assert_visible(Role::Heading, "Remove krita?");
    page.tree().assert_visible(Role::Button, "Back to System packages");
    page.keys("escape");
    assert_eq!(page.focused(), "Remove krita…");
    page.keys("shift-tab");
    assert_eq!(page.focused(), "krita");
    page.keys("up up down");
    assert_eq!(page.focused(), "htop");
    page.keys("enter");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "htop");
    assert!(tree.find(Role::Button, "Remove htop…").is_none());

    let mut rows = sample::packages();
    rows.rows[0].unfinished = Some("It was not set up.");
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(rows)));
    page.keys("ctrl-4");
    let tree = page.tree();
    let rows: Vec<_> = tree
        .controls
        .iter()
        .filter(|row| row.role == Role::ListItem)
        .map(|row| row.name.as_str())
        .collect();
    assert!(rows[0].ends_with("It was not set up."), "{rows:?}");
}

#[gpui::test]
fn nothing_installed_leads_to_the_apps_and_a_broken_recipe_is_named(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.machine.set(
        Part::Packages,
        Reading::Packages(Loaded::Ready(InstalledPackages::default())),
    );
    let Reading::Catalog { apps, .. } = catalog_with(|apps| {
        for app in apps {
            app.state = State::NotInstalled;
        }
    }) else {
        unreachable!()
    };
    let warning = "The recipe zoom cannot be read.";
    page.reads(
        Part::Catalog,
        Reading::Catalog {
            apps,
            warnings: vec![warning.into()],
        },
    );
    let tree = page.tree();
    tree.assert_visible(Role::Status, "Nothing yet");
    tree.assert_visible(Role::Label, warning);
    page.click(Role::Button, "Browse apps");
    assert_eq!(page.route(), Route::Discover(None));
}

#[gpui::test]
fn a_long_name_never_pushes_a_button_out(cx: &mut TestAppContext) {
    let long = "A name that goes on ".repeat(12);
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.machine.set(
        Part::Catalog,
        catalog_with(|apps| {
            for item in apps {
                item.name = format!("{long}{}", item.name);
                item.line.clone_from(&long);
                item.version = Some("1".repeat(90));
            }
        }),
    );
    for route in [
        Route::Installed,
        Route::Discover(None),
        Route::Item(app("google-chrome")),
        Route::Remove(app("google-chrome")),
    ] {
        page.app.update_in(page.win, |app, w, cx| app.go(route.clone(), w, cx));
        for width in [1120., 460.] {
            page.resize(width, 760.);
            let scale = f64::from(page.win.update(|w, _| w.scale_factor()));
            let tree = page.tree();
            let buttons = tree
                .controls
                .iter()
                .filter(|control| control.role == Role::Button && !control.hidden);
            for button in buttons {
                let edge = button.bounds.unwrap().x1 / scale;
                assert!(edge <= f64::from(width), "{route:?} {width}: {edge}");
            }
        }
    }
}

#[gpui::test]
fn the_recipe_of_the_persons_own_is_folded(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.reads(Part::Catalog, catalog_with(|apps| apps.push(sample::own_recipe())));
    page.app.update_in(page.win, |window, w, cx| {
        window.go(Route::Item(app("localsend")), w, cx);
    });
    page.win.run_until_parked();
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "A recipe in your own folder");
    assert_eq!(tree.assert_visible(Role::Button, "Recipe").expanded, Some(false));
    page.tab_to("Recipe");
    page.keys("space");
    let tree = page.tree();
    assert_eq!(tree.assert_visible(Role::Button, "Recipe").expanded, Some(true));
    assert!(
        tree.controls
            .iter()
            .any(|control| control.role == Role::Label && control.name.contains("github = \"localsend/localsend\""))
    );
}

#[gpui::test]
fn a_package_that_went_hands_the_keyboard_to_the_next_one(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    page.tab_to("Remove krita…");
    page.keys("enter tab");
    page.machine.asked();
    page.keys("enter");
    let request = JobRequest::RemovePackages {
        packages: vec!["krita".into()],
    };
    assert_eq!(page.machine.asked(), [Asked::Start(request)]);
    assert_eq!(page.focused(), "Remove krita…");
    let mut left = sample::packages();
    let at = left.rows.iter().position(|row| row.name == "krita").unwrap();
    left.rows.remove(at);
    left.apps.retain(|app| app.id != ItemId::Package("krita".into()));
    let next = left.rows[at].name.clone();
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(left)));
    assert_eq!(page.focused(), next);
}

#[gpui::test]
fn a_removal_from_the_app_s_page_keeps_the_keyboard_beside_the_name(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(app("google-chrome"))), cx);
    page.tab_to("Remove Google Chrome…");
    page.keys("enter tab enter");
    assert_eq!(page.route(), Route::Item(app("google-chrome")));
    page.job(Some(removing_chrome()));
    assert_eq!(page.focused(), "Removing Google Chrome");
    page.machine.set(
        Part::Catalog,
        catalog_with(|apps| {
            let chrome = apps.iter_mut().find(|item| item.id == app("google-chrome")).unwrap();
            chrome.state = State::NotInstalled;
        }),
    );
    page.job(Some(ended(removing_chrome(), How::Done, None)));
    assert_eq!(page.focused(), "Install Google Chrome");
}

#[gpui::test]
fn a_removal_that_took_what_another_app_needs_says_so_on_every_page(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    let note = "Slack needs libindicator, which went with google-chrome.";
    let mut removed = ended(removing_chrome(), How::Done, None);
    removed.ended.as_mut().unwrap().notes = vec![note.into()];
    page.job(Some(removed));
    page.tree()
        .assert_visible(Role::Alert, &format!("Google Chrome is removed. {note}"));
    page.machine.asked();
    page.click(Role::Button, "Dismiss Google Chrome is removed");
    assert_eq!(page.machine.asked(), [Asked::Seen(sample::installing().job)]);
}

#[gpui::test]
fn a_page_is_read_again_when_its_app_changes_or_the_network_is_back(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(app("spotify"))), cx);
    let id = app("spotify");
    let looked_up = |release| Asked::Show {
        id: id.clone(),
        release,
    };
    page.machine.asked();
    page.reads(Part::Network, Reading::Network { online: false });
    assert_eq!(page.machine.asked(), []);
    page.reads(Part::Network, Reading::Network { online: true });
    assert_eq!(page.machine.asked(), [looked_up(false), looked_up(true)]);
    page.reads(Part::Catalog, catalog_with(|_| {}));
    assert_eq!(page.machine.asked(), []);
    let installed = catalog_with(|apps| {
        let spotify = apps.iter_mut().find(|item| item.id == id).unwrap();
        spotify.state = State::Installed;
    });
    page.reads(Part::Catalog, installed);
    assert_eq!(page.machine.asked(), [looked_up(false)]);
    page.job(Some(JobView {
        item: app("slack"),
        ..sample::installing()
    }));
    assert_eq!(page.machine.asked(), []);
    page.job(None);
    assert_eq!(page.machine.asked(), [looked_up(false)], "a job ended");
}

#[gpui::test]
fn an_own_recipe_is_told_from_a_shipped_one_in_every_list(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let own = |state| {
        catalog_with(move |apps| {
            let mut own = sample::own_recipe();
            own.name = "Spotify".into();
            own.state = state;
            apps.push(own);
        })
    };
    page.reads(Part::Catalog, own(State::NotInstalled));
    page.keys("ctrl-l");
    page.win.simulate_input("spotify");
    page.win.run_until_parked();
    let tree = page.tree();
    tree.assert_visible(Role::Group, "Spotify, Send files to nearby devices, Your recipe");
    tree.assert_visible(Role::Button, "Look over Spotify (localsend)");
    tree.assert_visible(Role::Button, "Install Spotify");
    page.reads(Part::Catalog, own(State::Installed));
    page.keys("ctrl-2");
    page.tree().assert_visible(
        Role::Group,
        "Spotify, From github.com/localsend/localsend, Your recipe, installed",
    );
}

#[gpui::test]
fn an_update_of_everything_waits_for_the_app_that_is_being_installed(cx: &mut TestAppContext) {
    use crowbaros_software::sample::updates::ready;
    let mut page = shown(Opening::At(Route::Updates), cx);
    page.app.update_in(page.win, |app, _, cx| {
        app.updates
            .update(cx, |updates, cx| updates.pose(None, ready(3), &[], cx));
    });
    let can_begin = |page: &mut Shown<'_>| {
        let tree = page.tree();
        !tree.assert_visible(Role::Button, "Update everything").disabled
    };
    page.win.run_until_parked();
    assert!(can_begin(&mut page));
    page.job(Some(sample::installing()));
    assert!(!can_begin(&mut page));
    page.tree()
        .assert_visible(Role::Status, "Spotify is being installed. One at a time.");
    page.job(None);
    assert!(can_begin(&mut page));
}

#[gpui::test]
fn a_package_installed_from_the_search_hands_the_keyboard_to_its_new_row(cx: &mut TestAppContext) {
    for (has_an_entry, focused) in [(true, "Open Notion"), (false, "notion")] {
        let mut page = shown(Opening::At(Route::Discover(None)), cx);
        page.keys("ctrl-l");
        page.win.simulate_input("notion");
        page.win.run_until_parked();
        page.tab_to("Install notion");
        page.keys("enter");
        let installing = JobView {
            item: ItemId::Package("notion".into()),
            name: "notion".into(),
            ..sample::installing()
        };
        page.job(Some(installing.clone()));
        assert_eq!(page.focused(), "Installing notion");
        let mut there = sample::packages();
        let krita = |row: &&crowbaros_software::model::system::SystemRow| row.name == "krita";
        let mut row = there.rows.iter().find(krita).unwrap().clone();
        row.name = "notion".into();
        there.rows.push(row);
        if has_an_entry {
            let mut app = sample::own_recipe();
            app.state = State::Installed;
            app.id = ItemId::Package("notion".into());
            app.name = "Notion".into();
            app.mine = crowbaros_software::model::item::Mine::No;
            app.opens = Some("notion.desktop".into());
            there.apps.push(app);
        }
        page.machine
            .set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
        page.job(Some(ended(installing, How::Done, None)));
        assert_eq!(page.focused(), focused);
    }
}

#[gpui::test]
fn a_setup_that_was_under_way_is_not_said_to_be_left_once_its_job_went_well(cx: &mut TestAppContext) {
    use crowbaros_software::model::page::page as page_of;
    let id = app("tailscale");
    let mut page = shown(Opening::At(Route::Item(id.clone())), cx);
    let installing = JobView {
        item: id.clone(),
        name: "Tailscale".into(),
        ..sample::installing()
    };
    page.job(Some(installing.clone()));
    let told = |unfinished: bool| {
        let Some(Details::App(mut app)) = sample::details(&id) else {
            panic!("an app of the catalog");
        };
        app.installed = true;
        app.setup.as_mut().unwrap().unfinished = unfinished;
        Ok(Details::App(app))
    };
    let offers_to_finish = |page: &mut Shown<'_>| {
        page.app.update_in(page.win, |app, _, _| {
            let item = app.shelf.item(&id).unwrap();
            let panels = page_of(&item, &app.opened.details, &app.shelf).panels;
            panels.iter().any(|panel| panel.title.contains("fully set up"))
        })
    };
    for unfinished in [false, true] {
        page.job(Some(installing.clone()));
        page.machine.say(id.clone(), told(true));
        let there = catalog_with(|apps| apps.iter_mut().find(|app| app.id == id).unwrap().state = State::Installed);
        page.reads(Part::Catalog, there);
        page.machine.say(id.clone(), told(unfinished));
        let how = if unfinished { How::Failed } else { How::Done };
        let reading = Reading::Job {
            app: Some(ended(installing.clone(), how, None)),
            updating: None,
        };
        page.machine.set(Part::Job, reading.clone());
        page.app.update_in(page.win, |app, w, cx| app.take(reading, w, cx));
        assert!(!offers_to_finish(&mut page), "before the app is read again");
        page.win.run_until_parked();
        assert_eq!(offers_to_finish(&mut page), unfinished);
    }
}

fn with_added<'a>(packages: &[&str], cx: &'a mut TestAppContext) -> Shown<'a> {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let there = sample::packages_with(packages, Path::new(""));
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(there)));
    page
}

fn types(page: &mut Shown<'_>, query: &str) {
    page.keys("ctrl-l");
    page.win.simulate_input(query);
    page.win.run_until_parked();
}

#[gpui::test]
fn an_app_of_void_s_is_found_by_its_name_installed_from_its_page_and_opened(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    types(&mut page, "e-book viewer");
    let line = "Ebook management application · With E-book viewer, E-book editor and LRF viewer";
    page.tree()
        .assert_visible(Role::Group, &format!("Calibre, calibre, {line}"));
    page.tab_to("Calibre (calibre)");
    page.keys("enter");
    assert_eq!(page.focused(), "Calibre");
    let tree = page.tree();
    tree.assert_visible(Role::Label, "calibre");
    tree.assert_visible(Role::Label, "Ebook management application");
    tree.assert_visible(Role::Label, "Not tested by CrowbarOS.");
    tree.assert_visible(Role::List, "Also in it");
    tree.assert_visible(
        Role::ListItem,
        "E-book viewer, Viewer for E-books in all the major formats",
    );
    page.tab_to("Install calibre");
    page.machine.asked();
    page.keys("enter");
    let request = JobRequest::InstallPackages {
        packages: vec!["calibre".into()],
    };
    assert!(page.machine.asked().contains(&Asked::Start(request)));
    let job = JobView {
        item: ItemId::Package("calibre".into()),
        name: "calibre".into(),
        ..sample::installing()
    };
    page.job(Some(job.clone()));
    assert_eq!(page.focused(), "Cancel Installing calibre");
    let there = sample::packages_with(&["calibre"], Path::new(""));
    page.machine
        .set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
    page.job(Some(ended(job, How::Done, None)));
    assert_eq!(page.focused(), "Open Calibre");
    page.machine.asked();
    page.keys("enter");
    assert_eq!(page.machine.asked(), [Asked::Open("calibre-gui.desktop".into())]);
}

#[gpui::test]
fn an_app_of_a_collection_is_opened_from_the_page_it_was_installed_on(cx: &mut TestAppContext) {
    let puzzles = ItemId::Package("puzzles".into());
    let mut page = shown(Opening::At(Route::Item(puzzles.clone())), cx);
    assert!(page.tree().find(Role::Button, "Open Cube").is_none());
    page.tab_to("Install puzzles");
    page.keys("enter");
    let job = JobView {
        item: puzzles,
        name: "puzzles".into(),
        ..sample::installing()
    };
    page.job(Some(job.clone()));
    let there = sample::packages_with(&["puzzles"], Path::new(""));
    page.machine
        .set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
    page.job(Some(ended(job.clone(), How::Done, None)));
    assert_eq!(page.focused(), "puzzles");
    page.tab_to("Open Cube");
    page.machine.asked();
    page.keys("enter");
    assert_eq!(page.machine.asked(), [Asked::Open("puzzles-cube.desktop".into())]);
    page.job(Some(JobView {
        doing: Doing::Remove,
        stage: "Removing",
        percent: None,
        can_stop: false,
        ..job
    }));
    assert!(page.tree().find(Role::Button, "Open Cube").is_none());
    assert_eq!(page.focused(), "puzzles");
}

#[gpui::test]
fn an_installed_collection_found_by_one_of_its_apps_says_which(cx: &mut TestAppContext) {
    let mut page = with_added(&["puzzles"], cx);
    types(&mut page, "black box");
    let line = "Simon Tatham's Portable Puzzle Collection · With Black Box, Bridges, Cube and 9 others";
    page.tree()
        .assert_visible(Role::Group, &format!("puzzles, {line}, installed"));
}

#[gpui::test]
fn a_package_that_is_more_than_its_app_is_named_in_every_step_of_its_removal(cx: &mut TestAppContext) {
    let mut page = with_added(&["cups", "nvidia", "puzzles"], cx);
    page.keys("ctrl-2");
    let tree = page.tree();
    tree.assert_visible(
        Role::Group,
        "NVIDIA X Server Settings, nvidia, From Void · 620.85.02, installed",
    );
    tree.assert_visible(Role::Group, "puzzles, From Void · 20260410.06e37f1, installed");
    page.tab_to("Remove nvidia…");
    page.keys("enter");
    assert_eq!(page.focused(), "Cancel");
    let tree = page.tree();
    tree.assert_visible(Role::Heading, "NVIDIA X Server Settings");
    tree.assert_visible(Role::Label, "nvidia");
    tree.assert_visible(Role::Label, "NVIDIA drivers for linux");
    tree.assert_visible(Role::Heading, "Remove nvidia?");
    tree.assert_visible(Role::Label, "It has NVIDIA X Server Settings.");
    page.tab_to("Remove nvidia");
    page.machine.asked();
    page.keys("enter");
    let request = JobRequest::RemovePackages {
        packages: vec!["nvidia".into()],
    };
    assert_eq!(page.machine.asked(), [Asked::Start(request)]);
    assert_eq!(page.focused(), "Removing nvidia");
}

#[gpui::test]
fn the_package_is_beside_its_app_at_every_width_and_text_size(cx: &mut TestAppContext) {
    use crowbar_ui::crowbar_theme::typography::TextSize;
    let mut page = with_added(&["nvidia"], cx);
    for (route, query) in [
        (Route::Installed, ""),
        (Route::Search, "x server"),
        (Route::Search, "budgie s"),
    ] {
        page.app
            .update_in(page.win, |app, w, cx| app.go(Route::Installed, w, cx));
        if route == Route::Search {
            types(&mut page, query);
        }
        for text in [13, 20] {
            page.win.update(|_, cx| {
                page.app.update(cx, |app, cx| {
                    app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                    cx.notify();
                });
            });
            for width in [1120., 704., 460.] {
                page.resize(width, 760.);
                let drawn = page.win.debug_bounds(super::super::view::BESIDE_THE_APP).unwrap();
                assert!(drawn.size.width > px(20.), "{query:?}, {text}px at {width}: {drawn:?}");
                assert!(drawn.right() < px(width), "{query:?}, {text}px at {width}: {drawn:?}");
            }
        }
    }
}

#[gpui::test]
fn the_name_of_an_app_is_cut_before_that_of_its_package(cx: &mut TestAppContext) {
    use crowbar_ui::crowbar_theme::typography::TextSize;
    let app = |name: &str| {
        Box::new(PackagedApp {
            entry: "app.desktop".into(),
            name: name.into(),
            line: String::new(),
            categories: Vec::new(),
            icon: None,
        })
    };
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.win.update(|_, cx| {
        page.app.update(cx, |app, cx| {
            app.pen.p = app.pen.p.with_text_size(TextSize::new(20).unwrap());
            cx.notify();
        });
    });
    let (package, long) = ("io.elementary.files", "x".repeat(90));
    for (package, title, fits) in [
        (package, "Files", true),
        (package, "A file manager with a very long name of its own", true),
        (&long, "Files", false),
    ] {
        let row = VoidRow::new(package.into(), "1_1".into(), "A package".into());
        let rows = vec![row.with_apps(Some(app(title)), Vec::new())];
        page.reads(Part::Void, Reading::Void(Loaded::Ready(rows)));
        page.keys("escape");
        types(&mut page, package);
        let mut width_at = |width| {
            page.resize(width, 760.);
            let drawn = page.win.debug_bounds(super::super::view::BESIDE_THE_APP).unwrap();
            assert!(drawn.right() < px(width), "{title} at {width}: {drawn:?}");
            drawn.size.width
        };
        let whole = width_at(1700.);
        assert!(whole > px(190.), "{title}: {whole:?}");
        assert_eq!(width_at(460.) == whole, fits, "{title}");
    }
}

#[gpui::test]
fn the_keyboard_stays_on_remove_when_it_is_known_that_the_app_can_be_opened(cx: &mut TestAppContext) {
    let id = ItemId::Package("calibre".into());
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    let mut there = sample::packages_with(&["calibre"], Path::new(""));
    there.apps.clear();
    page.reads(Part::Packages, Reading::Packages(Loaded::Ready(there)));
    let told = page.machine.show(&id, false).unwrap();
    page.machine.say(id.clone(), Err("Not now.".into()));
    page.app
        .update_in(page.win, |app, w, cx| app.go(Route::Item(id.clone()), w, cx));
    page.win.run_until_parked();
    assert!(page.tree().find(Role::Button, "Open Calibre").is_none());
    page.tab_to("Remove calibre…");
    page.app.update(page.win, |app, cx| {
        app.opened.details = Loaded::Ready(told);
        cx.notify();
    });
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Button, "Open Calibre");
    assert_eq!(page.focused(), "Remove calibre…");
}

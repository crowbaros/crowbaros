// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ui::crowbar_theme::typography::TextSize;
use crowbaros_software::model::act::Tab;
use crowbaros_software::sample::{self, app};

fn routes() -> Vec<Route> {
    vec![
        Route::Discover(None),
        Route::Discover(Some(Tab::WebApps)),
        Route::Installed,
        Route::Updates,
        Route::System(Listed::Installed),
        Route::System(Listed::AllOfVoid),
        Route::Website,
        Route::Item(app("spotify")),
        Route::Item(ItemId::Package("notion".into())),
        Route::Remove(app("google-chrome")),
    ]
}

#[gpui::test]
fn every_page_holds_its_controls_at_every_width_and_text_size(cx: &mut TestAppContext) {
    for route in routes() {
        let mut page = shown(Opening::At(route.clone()), cx);
        for text in [13, 20] {
            page.win.update(|_, cx| {
                page.app.update(cx, |app, cx| {
                    app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                    let palette = app.pen.p;
                    app.updates.update(cx, |updates, _| updates.wear(palette));
                    cx.notify();
                });
            });
            for (width, height) in [(1120., 760.), (704., 440.), (460., 760.), (440., 340.)] {
                page.resize(width, height);
                assert_nothing_leaves(&mut page, width, &format!("{route:?} {text}px {width}x{height}"));
            }
        }
    }
}

pub(super) fn assert_nothing_leaves(page: &mut Shown<'_>, width: f32, at: &str) {
    let tree = page.tree();
    let scale = f64::from(page.win.update(|w, _| w.scale_factor()));
    for control in tree.controls.iter().filter(|control| !control.hidden) {
        let edge = control.bounds.unwrap().x1 / scale;
        assert!(
            control.role == Role::Tab || edge <= f64::from(width) + 1.,
            "{at}: {} ends at {edge}",
            control.name
        );
    }
    let crossings = tree.crossings();
    let crossings: Vec<_> = crossings.iter().map(|(a, b)| (&a.name, &b.name)).collect();
    assert!(crossings.is_empty(), "{at}: {crossings:?}");
}

#[gpui::test]
fn updates_holds_its_controls_in_every_state(cx: &mut TestAppContext) {
    use crowbaros_software::sample::updates::{SNAPSHOTS, Scene, ready, report};
    let mut page = shown(Opening::At(Route::Updates), cx);
    for scene in [
        None,
        Some(Scene::Updating),
        Some(Scene::Result),
        Some(Scene::Stopped),
        Some(Scene::UpToDate),
    ] {
        for text in [13, 20] {
            page.win.update(|_, cx| {
                page.app.update(cx, |app, cx| {
                    app.pen.p = app.pen.p.with_text_size(TextSize::new(text).unwrap());
                    let palette = app.pen.p;
                    app.updates.update(cx, |updates, cx| {
                        updates.wear(palette);
                        updates.pose(scene.map(|scene| report(scene, 1, 2)), ready(3), &SNAPSHOTS, cx);
                    });
                    cx.notify();
                });
            });
            for (width, height) in [(1120., 760.), (704., 440.), (460., 760.), (440., 340.)] {
                page.resize(width, height);
                assert_nothing_leaves(&mut page, width, &format!("{scene:?} {text}px {width}x{height}"));
            }
        }
    }
}

#[gpui::test]
fn the_sidebar_is_one_list_of_tabs_that_the_arrows_walk(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.keys("tab");
    assert_eq!(page.focused(), "Discover");
    page.keys("tab");
    assert_eq!(page.focused(), crate::ui::frame::SEARCH);
    page.keys("shift-tab down");
    assert_eq!(page.focused(), "Installed");
    page.keys("end");
    assert_eq!(page.focused(), "System packages");
    page.keys("enter");
    assert_eq!(page.route(), Route::System(Listed::Installed));
    assert_eq!(page.focused(), "System packages");
    let tree = page.tree();
    let selected = |name| tree.assert_visible(Role::Tab, name).selected;
    assert_eq!(
        [selected("System packages"), selected("Discover")],
        [Some(true), Some(false)]
    );
    for (keys, route) in [
        ("ctrl-2", Route::Installed),
        ("ctrl-3", Route::Updates),
        ("ctrl-1", Route::Discover(None)),
        ("alt-left", Route::Updates),
        ("alt-left", Route::Installed),
    ] {
        page.keys(keys);
        assert_eq!(page.route(), route, "{keys}");
    }
}

#[gpui::test]
fn a_narrow_window_opens_its_pages_in_place(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.resize(460., 760.);
    assert!(page.tree().find(Role::TabList, "Pages").is_none());
    page.click(Role::Button, "Pages: Installed");
    assert_eq!(page.focused(), "Installed");
    assert!(page.tree().find(Role::Heading, "Installed").is_none());
    page.keys("escape");
    assert_eq!(page.focused(), "Pages: Installed");
    page.keys("enter");
    page.keys("down enter");
    assert_eq!(page.route(), Route::Updates);
    assert_eq!(page.focused(), "Pages: Updates");
    page.click(Role::Button, "Pages: Updates");
    page.keys("ctrl-l");
    assert_eq!(page.focused(), crate::ui::frame::SEARCH);
    page.click(Role::Button, "Pages: Updates");
    page.resize(1120., 760.);
    page.tree().assert_visible(Role::TabList, "Pages");
    page.resize(460., 760.);
    assert!(page.tree().find(Role::TabList, "Pages").is_none());
}

#[gpui::test]
fn the_groups_are_tabs_that_the_arrows_turn_and_leave_no_way_back(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.keys("ctrl-1");
    page.tab_to("All");
    page.keys("right right");
    assert_eq!(page.focused(), "Chat");
    let tree = page.tree();
    assert_eq!(tree.assert_visible(Role::Tab, "Chat").selected, Some(true));
    tree.assert_visible(Role::Heading, "Chat");
    assert!(tree.find(Role::Heading, "Browsers").is_none());
    page.keys("tab");
    assert_eq!(page.focused(), "Discord");
    page.keys("shift-tab home left");
    assert_eq!(page.focused(), "Web apps");
    page.keys("alt-left");
    assert_eq!(page.route(), Route::Installed);
}

#[gpui::test]
fn back_returns_to_the_row_that_led_away_and_to_the_search(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.tab_to("Zed");
    let far = |page: &mut Shown<'_>| page.win.update(|_, cx| page.app.read(cx).scroll.offset().y);
    let before = far(&mut page);
    assert!(before < px(0.), "a focused row is brought into view");
    page.keys("enter");
    assert_eq!(page.route(), Route::Item(app("zed")));
    page.tab_to("Back to Discover");
    page.keys("enter");
    assert_eq!(page.focused(), "Zed");
    assert_eq!(far(&mut page), before);

    page.keys("ctrl-l");
    page.win.simulate_input("spot");
    page.win.run_until_parked();
    page.tab_to("spotifyd");
    page.keys("enter");
    page.tree().assert_visible(Role::Heading, "spotifyd");
    page.tree().assert_visible(Role::Button, "Back to Search");
    page.keys("alt-left");
    page.tree().assert_visible(Role::Heading, "“spot”");
    assert_eq!(page.focused(), "spotifyd");
    page.keys("ctrl-l escape");
    assert_eq!(page.route(), Route::Discover(None));
    let field = page.win.update(|_, cx| page.app.read(cx).search.read(cx).value());
    assert_eq!(field.as_str(), "");
}

#[gpui::test]
fn an_empty_field_keeps_the_keyboard_and_shows_the_page_before(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.keys("ctrl-l");
    page.win.simulate_input("z");
    page.win.run_until_parked();
    assert_eq!(page.route(), Route::Search);
    page.keys("backspace");
    assert_eq!(page.route(), Route::Installed);
    assert_eq!(page.focused(), crate::ui::frame::SEARCH);
}

#[gpui::test]
fn offline_is_said_and_only_what_needs_the_network_waits(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Discover(None)), cx);
    page.reads(Part::Network, Reading::Network { online: false });
    let tree = page.tree();
    tree.assert_visible(Role::Status, crowbaros_software::model::shelf::OFFLINE);
    assert!(tree.assert_visible(Role::Button, "Install Brave").disabled);
    assert!(!tree.assert_visible(Role::Button, "Open Google Chrome").disabled);
    page.reads(Part::Network, Reading::Network { online: true });
    assert!(!page.tree().assert_visible(Role::Button, "Install Brave").disabled);
}

#[gpui::test]
fn the_sidebar_shows_the_job_and_leads_to_its_page(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.job(Some(sample::installing()));
    let bar = page.tree();
    let bar = bar.assert_visible(Role::ProgressIndicator, "Installing Spotify");
    assert_eq!(bar.numeric_value, Some(62.));
    page.click(Role::Button, "Installing Spotify, Downloading · 62%");
    assert_eq!(page.route(), Route::Item(app("spotify")));
    page.tree().assert_visible(Role::Button, "Back to Installed");
    page.tree().assert_visible(Role::Status, "Downloading");
}

#[gpui::test]
fn a_second_start_hands_its_link_to_the_window_that_is_open(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    let start = |page: &mut Shown<'_>, target: Option<&str>| {
        let request = ControlRequest::Navigate {
            target: target.map(str::to_owned),
        };
        let reply = page.app.update_in(page.win, |app, w, cx| app.navigate(request, w, cx));
        page.win.run_until_parked();
        assert!(matches!(reply, ControlReply::Ok { .. }));
        page.route()
    };
    assert_eq!(start(&mut page, None), Route::Installed);
    let spotify = Route::Item(app("spotify"));
    assert_eq!(start(&mut page, Some("crowbar-packages://app/spotify")), spotify);
    assert_eq!(start(&mut page, None), spotify);
    assert_eq!(start(&mut page, Some("crowbar-packages://updates")), Route::Updates);
    assert_eq!(
        start(&mut page, Some("crowbar-packages://nowhere")),
        Route::Discover(None)
    );
    page.tree().assert_visible(Role::Alert, LEADS_NOWHERE);
}

#[gpui::test]
fn a_link_never_leaves_the_keyboard_on_the_action_of_another_app(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Item(app("google-chrome"))), cx);
    page.tab_to("Update Google Chrome");
    page.app.update_in(page.win, |window, w, cx| {
        window.open(Opening::At(Route::Item(app("spotify"))), w, cx);
    });
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Button, "Install Spotify");
    assert_eq!(page.focused(), "Spotify");
}

#[gpui::test]
fn back_never_leads_to_a_question_that_was_left(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Installed), cx);
    page.tab_to("Remove Google Chrome…");
    page.keys("enter");
    page.app.update_in(page.win, |window, w, cx| {
        window.open(Opening::At(Route::Item(app("google-chrome"))), w, cx);
    });
    page.win.run_until_parked();
    page.tree().assert_visible(Role::Button, "Back to Installed");
    page.keys("alt-left");
    assert_eq!(page.route(), Route::Installed);
}

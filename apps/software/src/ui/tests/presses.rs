// SPDX-License-Identifier: MIT

use super::*;
use crowbar_ui::TreeControl;
use crowbaros_software::model::page::remove_package_button;
use crowbaros_software::sample;
use gpui::{Modifiers, MouseButton, MouseUpEvent};

pub(super) fn press(page: &mut Shown<'_>, on: &TreeControl, click_count: usize) {
    let scale = page.win.update(|w, _| w.scale_factor());
    let (position, modifiers, button) = (on.center_logical(scale).unwrap(), Modifiers::none(), MouseButton::Left);
    page.win.simulate_mouse_move(position, None, modifiers);
    page.win.simulate_event(MouseDownEvent {
        position,
        modifiers,
        button,
        click_count,
        first_mouse: false,
    });
    page.win.simulate_event(MouseUpEvent {
        position,
        modifiers,
        button,
        click_count,
    });
    page.win.run_until_parked();
}

fn starts(page: &Shown<'_>) -> usize {
    let asked = page.machine.asked();
    asked.iter().filter(|asked| matches!(asked, Asked::Start(_))).count()
}

#[gpui::test]
fn the_second_click_of_a_double_click_never_presses_a_button_of_the_page_it_opened(cx: &mut TestAppContext) {
    for (route, role, opens, then) in [
        (
            Route::System(Listed::Installed),
            Role::Button,
            "Remove krita…",
            "Remove krita",
        ),
        (Route::Discover(None), Role::Link, "Firefox", "Install Firefox"),
        (Route::Installed, Role::Link, "Google Chrome", "Update Google Chrome"),
    ] {
        let mut page = shown(Opening::At(route), cx);
        let first = page.tree().assert_visible(role, opens).clone();
        press(&mut page, &first, 1);
        let second = page.tree().assert_visible(Role::Button, then).clone();
        press(&mut page, &second, 2);
        assert_eq!(starts(&page), 0, "{opens}");
        press(&mut page, &second, 1);
        assert_eq!(starts(&page), 1, "{then}");
    }
}

#[gpui::test]
fn quick_clicks_on_one_control_that_stays_all_count(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::Remove(sample::app("google-chrome"))), cx);
    let tick = "Also move its settings and data to the Trash";
    let on = page.tree().assert_visible(Role::CheckBox, tick).clone();
    for (click, is_ticked) in [(1, true), (2, false), (3, true)] {
        press(&mut page, &on, click);
        let toggled = page.tree().assert_visible(Role::CheckBox, tick).toggled;
        assert_eq!(toggled, Some(is_ticked.into()), "click {click}");
    }
}

#[gpui::test]
fn a_link_that_cannot_be_used_has_no_hand_and_no_underline(cx: &mut TestAppContext) {
    let mut page = shown(Opening::At(Route::System(Listed::Installed)), cx);
    let name = "Remove krita…";
    for (job, cursor) in [(None, Some("PointingHand")), (Some(sample::installing()), None)] {
        let is_free = job.is_none();
        page.job(job);
        let on = page.tree().assert_visible(Role::Button, name).clone();
        assert_eq!(on.disabled, !is_free);
        let scale = page.win.update(|w, _| w.scale_factor());
        let at = on.center_logical(scale).unwrap();
        page.win.simulate_mouse_move(at, None, Modifiers::none());
        page.win.run_until_parked();
        let state = page.win.cx.read(App::debug_state);
        assert_eq!(state["windows"][0]["cursor_style"].as_str(), cursor);
        let is_underlined = page.app.update_in(page.win, |app, w, cx| {
            let row = app.shelf.package("krita").unwrap();
            let mut ask = app
                .pen
                .ask("krita", remove_package_button(row, &app.shelf).unwrap(), w, cx);
            ask.style().text.underline.is_some()
        });
        assert_eq!(is_underlined, is_free);
    }
}

#[gpui::test]
fn a_job_is_begun_once_however_often_its_button_is_pressed(cx: &mut TestAppContext) {
    let page = shown(Opening::At(Route::Discover(None)), cx);
    for times in [3, 2] {
        page.app.update_in(page.win, |app, w, cx| {
            for _ in 0..times {
                let id = sample::app("brave-browser");
                app.act(Act::Install { id, release: None }, w, cx);
            }
        });
        page.win.run_until_parked();
        assert_eq!(starts(&page), 1, "another can begin only once the first has answered");
    }
}

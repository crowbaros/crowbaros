// SPDX-License-Identifier: MIT

use super::{Desk, choose, click, keys, read, resize, tree};
use crowbar_theme::typography::TextSize;
use gpui::{Role, TestAppContext};

#[gpui::test]
fn every_control_stays_inside_the_window_at_every_size_and_text_size(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let pictures =
        [("sea.png", [20, 90, 160]), ("dune.png", [230, 150, 48])].map(|(name, color)| desk.picture(name, color));
    desk.save("A theme with a rather long name for its shelf", &pictures);
    let (studio, cx) = desk.open(cx);
    choose(&studio, cx, "a-theme-with-a-rather-long-name-for-its-shelf");
    for text in [TextSize::DEFAULT, TextSize::STOPS[7]] {
        cx.update(|_, cx| {
            studio.update(cx, |s, cx| {
                s.chosen = s.chosen.with_text_size(text);
                cx.notify();
            });
        });
        for dirty in [false, true] {
            if dirty {
                keys(cx, "ctrl-3");
            }
            for (width, height) in [
                (213., 133.),
                (320., 240.),
                (480., 640.),
                (640., 480.),
                (860., 600.),
                (1000., 700.),
                (1920., 1050.),
                (3440., 1400.),
            ] {
                resize(cx, width, height);
                let scale = cx.update(|w, _| f64::from(w.scale_factor()));
                let shown = tree(cx);
                for item in shown.controls.iter().filter(|item| !item.hidden) {
                    let Some(bounds) = item.bounds else { continue };
                    let within_strip = item.role == Role::RadioButton && ["Sea", "Dune"].contains(&item.name.as_str());
                    let at = format!(
                        "{:?} {:?} at {width} x {height}, text {text:?}: {bounds:?}",
                        item.role, item.name
                    );
                    assert!(
                        within_strip || bounds.x0 >= -1. && bounds.x1 <= (f64::from(width) + 1.) * scale,
                        "{at}"
                    );
                }
                for (a, b) in shown.crossings() {
                    let tiles = [a, b].iter().any(|item| {
                        item.role == Role::Image || item.role == Role::RadioButton || item.role == Role::RadioGroup
                    });
                    assert!(
                        tiles,
                        "{:?} {:?} crosses {:?} {:?} at {width} x {height}",
                        a.role, a.name, b.role, b.name
                    );
                }
                let apply = shown.controls.iter().any(|item| {
                    item.role == Role::Button && !item.hidden && ["Apply", "Applied"].contains(&item.name.as_str())
                });
                assert!(apply, "no Apply at {width} x {height}");
            }
            resize(cx, 1180., 780.);
        }
        keys(cx, "ctrl-z");
    }
}

#[gpui::test]
fn a_narrow_window_folds_the_preview_behind_a_tab_and_the_library_behind_a_button(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let shown = tree(cx);
    for (role, name) in [
        (Role::ListBox, "Themes"),
        (Role::Group, "Live preview"),
        (Role::Button, "Canvas"),
    ] {
        shown.assert_visible(role, name);
    }
    resize(cx, 560., 640.);
    let shown = tree(cx);
    shown.assert_visible(Role::Button, "Canvas");
    assert!(shown.find(Role::ListBox, "Themes").is_none());
    assert!(shown.find(Role::Group, "Live preview").is_none());
    click(cx, Role::Tab, "Preview");
    let shown = tree(cx);
    shown.assert_visible(Role::Group, "Live preview");
    assert!(shown.find(Role::Button, "Canvas").is_none());
    click(cx, Role::Button, "Show the library");
    click(cx, Role::ListBoxOption, "Nullkeel Light");
    read(&studio, cx, |s| {
        assert!(!s.drawer);
        assert_eq!(s.theme().unwrap().id(), Some("nullkeel-light"));
    });
    keys(cx, "ctrl-e enter");
    let shown = tree(cx);
    shown.assert_visible(Role::Group, "Edit Canvas");
    resize(cx, 1180., 780.);
    let shown = tree(cx);
    shown.assert_visible(Role::Group, "Edit Canvas");
    shown.assert_visible(Role::Group, "Live preview");
}

#[gpui::test]
fn a_window_too_low_to_edit_offers_the_full_screen_and_keeps_the_theme(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    keys(cx, "ctrl-n");
    super::typed(cx, "Bay");
    resize(cx, 213., 80.);
    let shown = tree(cx);
    shown.assert_visible(Role::Button, "Full screen");
    assert!(shown.find(Role::Button, "Save").is_none());
    keys(cx, "ctrl-s ctrl-n");
    assert!(desk.store.get_theme("bay").is_none());
    resize(cx, 1180., 780.);
    read(&studio, cx, |s| assert_eq!(s.theme().unwrap().name, "Bay"));
    keys(cx, "ctrl-s");
    assert!(desk.store.get_theme("bay").is_some());
}

#[gpui::test]
fn a_question_shows_both_answers_in_the_smallest_window_at_the_largest_text(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    cx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.chosen = s.chosen.with_text_size(TextSize::STOPS[7]);
            cx.notify();
        });
    });
    keys(cx, "ctrl-3 ctrl-q");
    for (width, height) in [(360., 480.), (320., 260.), (213., 240.), (213., 133.)] {
        resize(cx, width, height);
        let shown = tree(cx);
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        for name in ["Keep editing", "Discard & close"] {
            let bounds = shown.assert_visible(Role::Button, name).bounds.unwrap();
            let inside = bounds.x0 >= 0.
                && bounds.y0 >= 0.
                && bounds.x1 <= f64::from(width) * scale
                && bounds.y1 <= f64::from(height) * scale;
            assert!(inside, "{name} at {width} x {height}: {bounds:?}");
        }
    }
}

#[gpui::test]
fn leaving_a_page_in_a_narrow_window_keeps_the_keyboard(cx: &mut TestAppContext) {
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    cx.executor().allow_parking();
    resize(cx, 560., 640.);
    click(cx, Role::Tab, "Preview");
    for open in ["ctrl-p", "ctrl-shift-w"] {
        keys(cx, open);
        read(&studio, cx, |s| assert!(s.page.is_some(), "{open}"));
        keys(cx, "escape");
        cx.update(|w, cx| assert!(studio.read(cx).focus.contains_focused(w, cx), "{open}"));
    }
    keys(cx, "ctrl-n");
    read(&studio, cx, |s| assert!(s.theme().unwrap().id().is_none()));
}

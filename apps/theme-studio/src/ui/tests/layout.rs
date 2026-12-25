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

#[gpui::test]
async fn a_short_window_keeps_the_desktop_switch_and_color_vision_in_reach(cx: &mut TestAppContext) {
    use super::{press, read};
    use crate::ui::Key;
    use crowbar_actions::appearance::preview_fixture;
    use crowbar_theme::editing::Vision;
    cx.executor().allow_parking();
    let mut desk = Desk::new();
    let socket = desk.dir.path().join("launcher");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    desk.paths = desk.paths.clone().with_launcher_socket(socket);
    let (studio, cx) = desk.open(cx);
    let first = preview_fixture::receive(&listener);
    click(cx, Role::Switch, "Preview on desktop");
    cx.condition(&studio, |s, _| s.desktop.showing()).await;
    let shown = first.join().unwrap();
    for (width, height) in [(1180., 299.), (640., 240.), (213., 133.)] {
        resize(cx, width, height);
        click(cx, Role::Tab, "Preview");
        for vision in Vision::ALL.into_iter().rev() {
            press(&studio, cx, Key::Options);
            assert_eq!(
                tree(cx).find(Role::MenuItem, "Preview on desktop").unwrap().toggled,
                Some(gpui::Toggled::True)
            );
            keys(cx, if vision == Vision::Standard { "home down" } else { "end" });
            let name = crate::ui::preview::vision_name(vision);
            while !tree(cx).find(Role::MenuItem, name).unwrap().selected.unwrap() {
                keys(cx, "up");
            }
            tree(cx).assert_visible(Role::MenuItem, name);
            keys(cx, "enter");
            read(&studio, cx, |s| assert_eq!(s.preview.vision, vision));
        }
    }
    click(cx, Role::Button, "Preview options");
    keys(cx, "home enter");
    read(&studio, cx, |s| {
        assert!(!s.preview.on_desktop && !s.desktop.showing());
    });
    shown.assert_released();
}

#[gpui::test]
fn a_menu_whose_button_is_gone_closes_and_leaves_the_window_usable(cx: &mut TestAppContext) {
    use super::read;
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    for (wide, button, small) in [
        ((1180., 780.), "Color vision", (1180., 280.)),
        ((1180., 780.), "Color vision", (600., 780.)),
        ((1180., 780.), "Theme actions", (600., 110.)),
    ] {
        resize(cx, wide.0, wide.1);
        click(cx, Role::Button, button);
        read(&studio, cx, |s| assert!(s.menu.is_some()));
        resize(cx, small.0, small.1);
        read(&studio, cx, |s| assert!(s.menu.is_none(), "{button}"));
        resize(cx, 1180., 780.);
        let before = read(&studio, cx, |s| s.wants_sidebar);
        keys(cx, "ctrl-b");
        assert_ne!(read(&studio, cx, |s| s.wants_sidebar), before);
        keys(cx, "ctrl-b");
        click(cx, Role::Button, "New theme");
        keys(cx, "escape");
    }
}

#[gpui::test]
fn the_preview_shows_the_bar_and_the_dock_at_the_size_the_person_chose(cx: &mut TestAppContext) {
    use crowbar_theme::style::{Density, Size, StyleSettings};
    let desk = Desk::new();
    let (studio, cx) = desk.open(cx);
    let mut measured = |density, bar_and_dock| {
        cx.update(|_, cx| {
            studio.update(cx, |s, cx| {
                s.style = StyleSettings {
                    density,
                    bar_and_dock,
                    ..Default::default()
                };
                cx.notify();
            });
        });
        cx.run_until_parked();
        ["Preview bar", "Preview dock"].map(|name| cx.debug_bounds(name).unwrap().size.height)
    };
    let [compact, spacious] = [Density::Compact, Density::Spacious].map(|density| measured(density, Size::Inherit));
    assert!(compact[0] < spacious[0] && compact[1] < spacious[1]);
    let [small, large] = [Size::Small, Size::Large].map(|size| measured(Density::Comfortable, size));
    assert_eq!(
        [small, large],
        [compact, spacious],
        "the size follows the density until it is set"
    );
}

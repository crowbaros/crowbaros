// SPDX-License-Identifier: MIT

use super::compact::{focused, resize, wheel};
use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, set};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::style::{Border, Corners, Density, Size, Style, StyleEdits, StyleField, StyleSettings};
use crowbar_ui::{assert_window_tree, audit_tree, capture_window_tree};
use gpui::{Role, TestAppContext, Toggled, VisualTestContext, px};

fn focus(cx: &mut VisualTestContext) -> (Role, String) {
    let tree = capture_window_tree(cx).unwrap();
    let report = audit_tree(Some(&tree)).unwrap();
    let focus = report.controls.iter().find(|control| control.id == tree.focus);
    focus.map_or((Role::Unknown, String::new()), |control| {
        (control.role, control.name.clone())
    })
}

pub(super) fn reach(cx: &mut VisualTestContext, name: &str) {
    let mut passed = Vec::new();
    for _ in 0..90 {
        let (_, focused) = focus(cx);
        if focused.starts_with(name) {
            return;
        }
        passed.push(focused);
        keypress(cx, "tab");
    }
    panic!("the keyboard never reaches {name}, only {passed:?}");
}

pub(super) fn choose(cx: &mut VisualTestContext, field: &str, value: &str) {
    let wanted = format!("{field}: {value}");
    reach(cx, &format!("{field}: "));
    keypress(cx, "home");
    for _ in 0..16 {
        if focus(cx).1 == wanted {
            break;
        }
        keypress(cx, "right");
    }
    focused(cx, Role::RadioButton, &wanted);
    keypress(cx, "space");
    let chosen = assert_window_tree(cx).find(Role::RadioButton, &wanted).unwrap().toggled;
    assert_eq!(chosen, Some(Toggled::True), "{wanted}");
    focused(cx, Role::RadioButton, &wanted);
}

fn sample(cx: &mut VisualTestContext) -> String {
    let tree = capture_window_tree(cx).unwrap();
    let report = audit_tree(Some(&tree)).unwrap();
    let sample = report
        .find(Role::Image, "How the desktop looks with these choices")
        .unwrap();
    let (_, node) = tree.nodes.iter().find(|(id, _)| *id == sample.id).unwrap();
    node.description().unwrap().to_owned()
}

#[gpui::test]
fn every_style_and_density_shows_in_the_sample_and_moving_through_them_changes_nothing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-i");
    focused(cx, Role::RadioButton, "Style: Crowbar");
    let before = sample(cx);
    for key in ["right", "right", "end", "home"] {
        keypress(cx, key);
    }
    assert_eq!(sample(cx), before);
    assert_eq!(appearance::get(&paths).unwrap(), original);
    for style in ["Crowbar", "Sharp", "Soft", "Minimal"] {
        click_control(cx, Role::RadioButton, &format!("Style: {style}"));
        for density in ["Compact", "Comfortable", "Spacious"] {
            click_control(cx, Role::RadioButton, &format!("Density: {density}"));
            assert!(sample(cx).starts_with(&format!("{style} style, {density} density.")));
            let saved = appearance::get(&paths).unwrap().visuals;
            let named = [StyleField::Style, StyleField::Density].map(|field| field.value(saved));
            assert_eq!(named, [style, density]);
        }
    }
    keypress(cx, "ctrl-z");
    assert!(sample(cx).starts_with("Minimal style, Comfortable density."));
}

#[gpui::test]
fn fine_tuning_stays_folded_until_asked_for_and_its_choices_survive_a_new_style(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1000., 700.);
    keypress(cx, "ctrl-shift-i");
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Corners: Soft")
            .is_none()
    );
    reach(cx, "Fine-tune");
    keypress(cx, "enter");
    assert_eq!(
        assert_window_tree(cx).find(Role::Button, "Fine-tune").unwrap().expanded,
        Some(true)
    );
    choose(cx, "Corners", "Soft");
    choose(cx, "Window borders", "Bold");
    choose(cx, "Bar and dock size", "Large");
    choose(cx, "Bar and dock size", "Large");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Fine-tune");
    assert!(
        assert_window_tree(cx)
            .find(Role::RadioButton, "Corners: Soft")
            .is_none()
    );
    keypress(cx, "ctrl-shift-i");
    choose(cx, "Style", "Sharp");
    choose(cx, "Density", "Compact");
    let expected = StyleSettings {
        style: Style::Sharp,
        density: Density::Compact,
        corners: Corners::Soft,
        frame_border: Border::Bold,
        bar_and_dock: Size::Large,
    };
    assert_eq!(appearance::get(&paths).unwrap().visuals, expected);
    apply_theme(&paths, "nord", None);
    assert_eq!(appearance::get(&paths).unwrap().visuals, expected);
}

#[gpui::test]
fn a_density_saved_elsewhere_shows_and_the_next_style_here_keeps_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-i");
    choose(cx, "Style", "Soft");
    set(
        &paths,
        PreferenceEdits {
            visuals: StyleEdits {
                density: Some(Density::Spacious),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    assert!(sample(cx).starts_with("Soft style, Spacious density."));
    choose(cx, "Style", "Sharp");
    let visuals = appearance::get(&paths).unwrap().visuals;
    assert_eq!((visuals.style, visuals.density), (Style::Sharp, Density::Spacious));
}

#[test]
fn every_choice_is_reached_by_tab_and_stays_in_view_clear_of_the_sample() {
    let mut app = super::typography::text_app();
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    for (width, height, text) in [
        (568., 480., 13),
        (640., 640., 20),
        (800., 640., 13),
        (1000., 700., 20),
        (1440., 900., 13),
        (2400., 1350., 13),
    ] {
        resize(cx, width, height);
        set(
            &paths,
            PreferenceEdits {
                text_size: appearance::TextSize::new(text),
                ..Default::default()
            },
        );
        notify(cx, &view);
        keypress(cx, "ctrl-shift-i");
        reach(cx, "Fine-tune");
        if assert_window_tree(cx).find(Role::Button, "Fine-tune").unwrap().expanded != Some(true) {
            keypress(cx, "enter");
        }
        keypress(cx, "ctrl-shift-i");
        let mut reached = Vec::new();
        for _ in 0..40 {
            let (role, name) = focus(cx);
            reached.push(name.clone());
            if name == "Reduced motion preference" {
                break;
            }
            focused(cx, role, &name);
            let viewport = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.bounds());
            let sample = cx.debug_bounds("Desktop sample").unwrap();
            let tree = capture_window_tree(cx).unwrap();
            let report = audit_tree(Some(&tree)).unwrap();
            let scale = cx.update(|window, _| f64::from(window.scale_factor()));
            let at = report
                .controls
                .iter()
                .find(|control| control.id == tree.focus)
                .unwrap()
                .bounds
                .unwrap();
            let clear = px((at.y0 / scale) as f32) >= sample.bottom() || px((at.x0 / scale) as f32) >= sample.right();
            assert!(
                clear,
                "{name} under the sample at {width}×{height}: {at:?} {sample:?} in {viewport:?}"
            );
            keypress(cx, "tab");
        }
        for name in [
            "Style: ",
            "Density: ",
            "Fine-tune",
            "Corners: ",
            "Window borders: ",
            "Bar and dock size: ",
            "Text size: ",
            "Interface font: ",
            "Monospace font: ",
            "Icon style: ",
            "Folder tint: ",
            "Cursor style: ",
            "Cursor size: ",
            "Reduced motion",
        ] {
            let count = reached.iter().filter(|reached| reached.starts_with(name)).count();
            assert_eq!(count, 1, "{name} at {width}×{height}: {reached:?}");
        }
    }
}

#[gpui::test]
fn each_shortcut_lands_on_the_choice_in_force_with_its_section_at_the_top(cx: &mut TestAppContext) {
    use crowbar_theme::{
        cursor::{CursorEdits, Family},
        icons::{IconEdits, Treatment},
    };
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    super::typography::Shop::default().open(cx);
    set(
        &paths,
        PreferenceEdits {
            visuals: StyleEdits {
                style: Some(Style::Soft),
                ..Default::default()
            },
            icons: IconEdits {
                treatment: Some(Treatment::Duotone),
                ..Default::default()
            },
            cursor: CursorEdits {
                family: Some(Family::Solid),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height) in [(1000., 700.), (760., 560.), (1440., 900.), (568., 480.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-shift-p");
        keypress(cx, "ctrl-shift-i");
        let offset = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.offset().y);
        assert_eq!(offset, px(0.), "the sample is in view at {width}");
        if width < 600. {
            break;
        }
        for (keys, chosen, heading) in [
            ("ctrl-shift-i", "Style: Soft", "Section Style"),
            ("ctrl-shift-o", "Icon style: Duotone", "Section Icons"),
            ("ctrl-shift-p", "Cursor style: Solid", "Section Cursor"),
            ("ctrl-shift-t", "Interface font: Manrope", "Section Text"),
        ] {
            keypress(cx, keys);
            assert_eq!(focus(cx).1, chosen);
            let scroll = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.clone());
            let sample = cx.debug_bounds("Desktop sample").unwrap();
            let edge = if width < 800. {
                sample.bottom()
            } else {
                scroll.bounds().top()
            };
            let title = cx.debug_bounds(heading).unwrap();
            let at_end = scroll.offset().y <= -scroll.max_offset().y + px(1.);
            assert!(title.top() >= edge, "{heading} at {width}: {title:?} {edge:?}");
            assert!(
                title.top() <= edge + px(40.) || at_end,
                "{heading} at {width}: {title:?} {edge:?}"
            );
        }
    }
}

#[gpui::test]
fn a_focused_choice_shows_its_whole_row_with_room_below(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    super::typography::Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 760., 560.);
    keypress(cx, "ctrl-shift-i");
    for (pack, offer) in [
        ("Install Papirus", "Offer Papirus"),
        ("Install Numix Circle", "Offer Numix Circle"),
        ("Install Tela", "Offer Tela"),
    ] {
        reach(cx, pack);
        let bottom = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.bounds().bottom());
        let row = cx.debug_bounds(offer).unwrap();
        assert!(row.bottom() + px(8.) <= bottom, "{pack}: {row:?} above {bottom:?}");
    }
}

#[gpui::test]
fn the_wheel_scrolls_over_the_sample_which_stays_where_it_is(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    super::typography::Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    for (width, height) in [(1000., 700.), (800., 640.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-shift-i");
        let sample = cx.debug_bounds("Desktop sample").unwrap();
        let start = cx.debug_bounds("Density: Compact").unwrap().top();
        for down in [-40., -4000., -4000.] {
            cx.simulate_event(gpui::ScrollEvent {
                position: sample.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(down))),
                ..Default::default()
            });
            cx.run_until_parked();
            assert_eq!(
                cx.debug_bounds("Desktop sample").unwrap(),
                sample,
                "{width} scrolled by {down}"
            );
        }
        assert!(cx.debug_bounds("Density: Compact").unwrap().top() < start - px(200.));
    }
}

#[gpui::test]
fn the_sample_stays_whole_once_the_tabs_of_a_short_window_have_scrolled_away(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    super::typography::Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 900., 280.);
    keypress(cx, "ctrl-shift-i");
    let scroll = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.clone());
    let mut scrolled = |lines| {
        wheel(cx, lines);
        assert_window_tree(cx);
        cx.debug_bounds("Desktop sample").unwrap()
    };
    let below_the_tabs = scrolled(40.);
    assert_eq!(scroll.offset().y, px(0.));
    for lines in [-6., -20.] {
        let sample = scrolled(lines);
        let view = scroll.bounds();
        assert!(sample.top() < below_the_tabs.top(), "{below_the_tabs:?} {sample:?}");
        assert!(
            sample.top() >= view.top() && sample.bottom() <= view.bottom(),
            "{sample:?} in {view:?}"
        );
    }
}

#[gpui::test]
fn an_open_list_of_fonts_leaves_the_sample_in_view_in_a_small_window(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    super::typography::Shop::default().open(cx);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 760., 560.);
    keypress(cx, "ctrl-shift-t");
    reach(cx, "Monospace font: ");
    keypress(cx, "enter");
    focused(cx, Role::TextInput, "Search monospace fonts");
    let sample = cx.debug_bounds("Desktop sample").unwrap();
    let view = cx.read(|cx| view.read(cx).pages.wallpapers.appearance.scroll.bounds());
    assert!(
        sample.top() >= view.top() && sample.bottom() <= view.bottom(),
        "{sample:?} in {view:?}"
    );
}

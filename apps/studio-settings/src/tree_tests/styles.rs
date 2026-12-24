// SPDX-License-Identifier: MIT

use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, set};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::style::{Border, Corners, Density, Shadow, Size, Style, StyleEdits, StyleSettings};
use crowbar_ui::{assert_window_tree, audit_tree, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};

fn focused(cx: &mut VisualTestContext, role: Role, name: &str) {
    let tree = capture_window_tree(cx).unwrap();
    let report = audit_tree(Some(&tree)).unwrap();
    let focus = report.controls.iter().find(|control| control.id == tree.focus).unwrap();
    assert_eq!((focus.role, focus.name.as_str()), (role, name));
    assert!(!focus.hidden && focus.bounds.is_some(), "{name}");
}

pub(super) fn choose(cx: &mut VisualTestContext, field: &str, value: &str) {
    let label = format!("{field}: {value}");
    let tree = assert_window_tree(cx);
    let prefix = format!("{field}: ");
    let trigger = tree
        .controls
        .iter()
        .find(|item| item.role == Role::Button && item.name.starts_with(&prefix))
        .unwrap();
    click_control(cx, Role::Button, &trigger.name);
    click_control(cx, Role::RadioButton, &label);
    focused(cx, Role::Button, &label);
}

#[gpui::test]
fn every_style_and_density_can_be_previewed_and_left_unsaved(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(1280.), px(900.)));
    cx.run_until_parked();
    click_control(cx, Role::Button, "Customize");
    click_control(cx, Role::Button, "Style…");
    for style in ["Crowbar", "Sharp", "Soft", "Minimal"] {
        choose(cx, "Style", style);
        for density in ["Compact", "Comfortable", "Spacious"] {
            choose(cx, "Density", density);
            let name = format!("Style preview: {style} · {density}");
            assert!(assert_window_tree(cx).find(Role::Image, &name).is_some(), "{name}");
        }
    }
    assert_eq!(appearance::get(&paths).unwrap(), original);
    keypress(cx, "ctrl-z");
    assert!(
        assert_window_tree(cx)
            .find(Role::Image, "Style preview: Crowbar · Comfortable")
            .is_some()
    );
}

#[gpui::test]
fn keyboard_edits_survive_a_theme_switch_until_reset_style(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-shift-i");
    focused(cx, Role::Button, "Style: Crowbar");
    keypress(cx, "space");
    keypress(cx, "end");
    focused(cx, Role::RadioButton, "Style: Minimal");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Style: Crowbar");
    for key in ["enter", "down", "down", "enter", "tab", "space", "home", "enter", "tab"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Fine-tune style");
    keypress(cx, "enter");
    for (name, last) in [
        ("Bar height", "Large"),
        ("Dock icons", "Large"),
        ("Frame border", "Bold"),
        ("Corners", "Soft"),
        ("Shadow", "Deep"),
    ] {
        keypress(cx, "tab");
        focused(cx, Role::Button, &format!("{name}: Inherit"));
        for key in ["enter", "end", "space"] {
            keypress(cx, key);
        }
        focused(cx, Role::Button, &format!("{name}: {last}"));
    }
    let expected = StyleSettings {
        style: Style::Soft,
        density: Density::Compact,
        bar_height: Size::Large,
        dock_icons: Size::Large,
        frame_border: Border::Bold,
        corners: Corners::Soft,
        shadow: Shadow::Deep,
    };
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().visuals, expected);
    for key in ["ctrl-f", "enter", "right", "ctrl-s"] {
        keypress(cx, key);
    }
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.theme_id, "nullkeel-light");
    assert_eq!(saved.visuals, expected);
    keypress(cx, "ctrl-shift-i");
    for _ in 0..12 {
        let tree = capture_window_tree(cx).unwrap();
        let report = audit_tree(Some(&tree)).unwrap();
        if report
            .find(Role::Button, "Reset style")
            .is_some_and(|reset| reset.id == tree.focus)
        {
            break;
        }
        keypress(cx, "tab");
    }
    focused(cx, Role::Button, "Reset style");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap(), saved);
    keypress(cx, "ctrl-s");
    let reset = appearance::get(&paths).unwrap();
    assert_eq!(reset.visuals, StyleSettings::default());
    assert_eq!(reset.theme_id, saved.theme_id);
}

#[gpui::test]
fn a_style_chosen_here_stays_and_the_density_follows_the_one_saved_elsewhere(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    super::compact::resize(cx, 1280., 900.);
    keypress(cx, "ctrl-shift-i");
    choose(cx, "Style", "Minimal");
    let elsewhere = || {
        set(
            &paths,
            PreferenceEdits {
                visuals: StyleEdits {
                    style: Some(Style::Sharp),
                    density: Some(Density::Spacious),
                    ..Default::default()
                },
                ..Default::default()
            },
        );
    };
    elsewhere();
    notify(cx, &settings);
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Style: Minimal").is_some());
    assert!(report.find(Role::Button, "Density: Spacious").is_some());
    keypress(cx, "ctrl-z");
    assert!(assert_window_tree(cx).find(Role::Button, "Style: Sharp").is_some());
    choose(cx, "Style", "Soft");
    keypress(cx, "ctrl-s");
    let visuals = appearance::get(&paths).unwrap().visuals;
    assert_eq!((visuals.style, visuals.density), (Style::Soft, Density::Spacious));
}

#[test]
fn every_style_control_fits_above_save_with_desktop_fonts_and_an_open_list_keeps_tab_order() {
    let platform = gpui_platform::current_platform(true);
    let mut app = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    app.update(crowbar_ui::load_fonts);
    app.update(crate::bind_settings_keys);
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let nord = crowbar_theme::builtin::nord();
    let theme = paths
        .theme_store()
        .save_custom_theme(&"W".repeat(128), nord.colors, nord.appearance, &[])
        .unwrap();
    apply_theme(&paths, &theme.id, None);
    let (view, cx) = app.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    let in_view = |cx: &mut VisualTestContext, name: &'static str| {
        let viewport = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let b = cx.debug_bounds(name).unwrap();
        assert!(
            b.left() >= viewport.left()
                && b.right() <= viewport.right() - px(8.)
                && b.top() >= viewport.top()
                && b.bottom() <= viewport.bottom(),
            "{name}: {b:?} outside {viewport:?}"
        );
    };
    for (width, height) in [
        (209., 129.),
        (213., 133.),
        (284., 205.),
        (355., 190.),
        (356., 190.),
        (568., 360.),
        (704., 460.),
        (800., 640.),
        (980., 720.),
    ] {
        super::compact::resize(cx, width, height);
        keypress(cx, "ctrl-shift-i");
        focused(cx, Role::Button, "Style: Crowbar");
        let report = assert_window_tree(cx);
        assert!(
            report
                .find(Role::Status, &format!("Active theme: {}", theme.name))
                .is_some()
        );
        in_view(cx, "Style");
        for key in ["enter", "end", "enter", "space", "tab"] {
            keypress(cx, key);
        }
        focused(cx, Role::Button, "Density: Comfortable");
        in_view(cx, "Density");
        keypress(cx, "space");
        focused(cx, Role::RadioButton, "Density: Comfortable");
        keypress(cx, "shift-tab");
        focused(cx, Role::Button, "Style: Minimal");
        in_view(cx, "Style");
        for key in ["tab", "tab", "enter"] {
            keypress(cx, key);
        }
        for field in ["Bar height", "Dock icons", "Frame border", "Corners", "Shadow"] {
            keypress(cx, "tab");
            focused(cx, Role::Button, &format!("{field}: Inherit"));
            in_view(cx, field);
            for key in ["enter", "end", "enter"] {
                keypress(cx, key);
            }
            in_view(cx, field);
        }
        keypress(cx, "escape");
        focused(cx, Role::Button, "Fine-tune style");
        keypress(cx, "escape");
        super::compact::focused(cx, Role::Button, "Style…");
        keypress(cx, "escape");
        super::compact::focused(cx, Role::Button, "Customize");
        keypress(cx, "ctrl-z");
    }
}

#[gpui::test]
fn the_style_preview_replaces_the_header_sample_and_keeps_the_wallpapers_accessible(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    super::compact::resize(cx, 980., 720.);
    keypress(cx, "ctrl-shift-i");
    for (width, height) in [
        (980., 720.),
        (1280., 800.),
        (800., 640.),
        (704., 460.),
        (456., 425.),
        (213., 133.),
    ] {
        super::compact::resize(cx, width, height);
        let report = assert_window_tree(cx);
        assert!(
            !report
                .controls
                .iter()
                .any(|item| item.name.starts_with("Desktop preview:"))
        );
        assert!(
            report
                .find(Role::Image, "Style preview: Crowbar · Comfortable")
                .is_some()
        );
        assert!(report.find(Role::RadioButton, "Wallpaper: Signal Feather").is_some());
        assert!(report.find(Role::Button, "Customize").is_some());
    }
    keypress(cx, "escape");
    focused(cx, Role::Button, "Style…");
    keypress(cx, "escape");
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.name.starts_with("Desktop preview:"))
    );
}

#[gpui::test]
fn keyboard_navigation_reveals_the_whole_preview_in_a_short_viewport(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    super::compact::resize(cx, 213., 133.);
    for key in ["ctrl-shift-i", "enter", "end", "enter", "shift-tab", "shift-tab"] {
        keypress(cx, key);
    }
    for (width, height) in [(213., 133.), (209., 129.), (320., 160.), (480., 330.)] {
        super::compact::resize(cx, width, height);
        focused(cx, Role::Image, "Style preview: Minimal · Comfortable");
        let viewport = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let sample = cx.debug_bounds("Style sample").unwrap();
        assert!(
            sample.top() >= viewport.top() && sample.bottom() <= viewport.bottom() && sample.size.height >= px(52.),
            "{sample:?} in {viewport:?}"
        );
    }
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Style: Minimal");
}

#[gpui::test]
fn the_reset_style_focus_ring_clears_the_full_screen_frame(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    set(
        &paths,
        PreferenceEdits {
            visuals: StyleEdits {
                style: Some(Style::Soft),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    super::compact::resize(cx, 213., 133.);
    for key in ["f11", "ctrl-shift-i", "tab", "tab", "enter"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Fine-tune style");
    for _ in 0..6 {
        keypress(cx, "tab");
    }
    super::compact::focused(cx, Role::Button, "Reset style");
    let button = assert_window_tree(cx)
        .find(Role::Button, "Reset style")
        .unwrap()
        .bounds
        .unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(button.y1 + 6. * scale <= 133. * scale, "{button:?} at {scale}×");
}

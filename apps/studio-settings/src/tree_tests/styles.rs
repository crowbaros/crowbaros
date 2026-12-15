// SPDX-License-Identifier: MIT

use super::tests::{click_control, fake_backends, keypress, notify};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceSetArgs};
use crowbar_theme::style::{
    Border, Corners, Density, Effects, Opacity, Shadow, Size, Style, StyleEdits, StyleSettings,
};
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
    for style in ["Crowbar", "Minimal", "Glass", "Sharp", "Soft", "Classic"] {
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
fn keyboard_edits_survive_theme_switch_and_theme_reset_until_reset_style(cx: &mut TestAppContext) {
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
    focused(cx, Role::RadioButton, "Style: Classic");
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
        ("Opacity", "Glass"),
    ] {
        keypress(cx, "tab");
        focused(cx, Role::Button, &format!("{name}: Inherit"));
        for key in ["enter", "end", "space"] {
            keypress(cx, key);
        }
        focused(cx, Role::Button, &format!("{name}: {last}"));
    }
    keypress(cx, "tab");
    focused(cx, Role::Button, "Effects: Automatic");
    for key in ["enter", "end", "enter"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Effects: Minimal");
    let expected = StyleSettings {
        style: Style::Glass,
        density: Density::Compact,
        bar_height: Size::Large,
        dock_icons: Size::Large,
        frame_border: Border::Bold,
        corners: Corners::Soft,
        shadow: Shadow::Deep,
        opacity: Opacity::Glass,
        effects: Effects::Minimal,
    };
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().visuals, expected);
    for key in ["ctrl-f", "enter", "right", "alt-r", "ctrl-s"] {
        keypress(cx, key);
    }
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.theme, appearance::Theme::Light);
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
    assert_eq!(reset.theme, saved.theme);
}

#[gpui::test]
fn concurrent_style_edits_name_both_choices_and_follow_untouched_settings(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (settings, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(1280.), px(900.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-shift-i");
    choose(cx, "Style", "Minimal");
    let other = appearance::set(
        &paths,
        &AppearanceSetArgs {
            visuals: StyleEdits {
                style: Some(Style::Classic),
                density: Some(Density::Spacious),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    notify(cx, &settings, &paths);
    let report = assert_window_tree(cx);
    assert!(
        report
            .find(Role::Status, "Style · Saved Classic · Draft Minimal")
            .is_some()
    );
    assert!(report.find(Role::Button, "Density: Spacious").is_some());
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    keypress(cx, "ctrl-z");
    assert!(assert_window_tree(cx).find(Role::Button, "Style: Classic").is_some());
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
    appearance::apply_theme(&paths, &theme.id, None).unwrap();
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
        focused(cx, Role::Button, "Style: Classic");
        in_view(cx, "Style");
        for key in ["tab", "tab", "enter"] {
            keypress(cx, key);
        }
        for field in [
            "Bar height",
            "Dock icons",
            "Frame border",
            "Corners",
            "Shadow",
            "Opacity",
        ] {
            keypress(cx, "tab");
            focused(cx, Role::Button, &format!("{field}: Inherit"));
            in_view(cx, field);
            for key in ["enter", "end", "enter"] {
                keypress(cx, key);
            }
            in_view(cx, field);
        }
        keypress(cx, "tab");
        focused(cx, Role::Button, "Effects: Automatic");
        in_view(cx, "Effects");
        for key in ["enter", "end", "enter"] {
            keypress(cx, key);
        }
        focused(cx, Role::Button, "Effects: Minimal");
        in_view(cx, "Effects");
        keypress(cx, "escape");
        focused(cx, Role::Button, "Fine-tune style");
        keypress(cx, "escape");
        super::compact::focused(cx, Role::Button, "Style…");
        keypress(cx, "escape");
        super::compact::focused(cx, Role::Button, "Customize");
        super::compact::visible(cx, Role::Button, "History");
        keypress(cx, "ctrl-z");
    }
}

#[gpui::test]
fn history_compares_the_actual_style_and_overrides_of_each_revision(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    appearance::set(
        &paths,
        &AppearanceSetArgs {
            visuals: StyleEdits {
                style: Some(Style::Sharp),
                frame_border: Some(Border::Bold),
                effects: Some(Effects::Full),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    super::compact::resize(cx, 980., 720.);
    keypress(cx, "ctrl-h");
    let report = assert_window_tree(cx);
    assert!(
        report
            .find(
                Role::Status,
                "Current style: Sharp · Comfortable · Frame border: Bold · Effects: Full"
            )
            .is_some()
    );
    assert!(
        report
            .find(
                Role::Status,
                "Selected style: Crowbar · Comfortable · Frame border: Inherit · Effects: Automatic"
            )
            .is_some()
    );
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
        assert!(report.find(Role::Button, "History").is_some());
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
        focused(cx, Role::Image, "Style preview: Classic · Comfortable");
        let viewport = cx.read(|cx| view.read(cx).pages.appearance.scroll.bounds());
        let sample = cx.debug_bounds("Style sample").unwrap();
        assert!(
            sample.top() >= viewport.top() && sample.bottom() <= viewport.bottom() && sample.size.height >= px(52.),
            "{sample:?} in {viewport:?}"
        );
    }
    keypress(cx, "tab");
    keypress(cx, "tab");
    focused(cx, Role::Button, "Style: Classic");
}

#[gpui::test]
fn history_names_a_shared_style_once_and_keeps_it_on_the_single_current_card(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    for edit in [
        AppearanceSetArgs {
            visuals: StyleEdits {
                style: Some(Style::Soft),
                density: Some(Density::Spacious),
                dock_icons: Some(Size::Small),
                ..Default::default()
            },
            ..Default::default()
        },
        AppearanceSetArgs {
            theme: Some(appearance::Theme::Light),
            ..Default::default()
        },
    ] {
        appearance::set(&paths, &edit).unwrap();
    }
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    super::compact::resize(cx, 980., 720.);
    keypress(cx, "ctrl-h");
    let summary = |cx: &mut VisualTestContext| {
        assert_window_tree(cx)
            .controls
            .iter()
            .filter(|item| item.role == Role::Status && item.name.contains("Dock icons: Small"))
            .map(|item| item.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(summary(cx), ["Shared style · Soft · Spacious · Dock icons: Small"]);
    keypress(cx, "left");
    assert_eq!(summary(cx), ["Current style: Soft · Spacious · Dock icons: Small"]);
}

#[gpui::test]
fn the_reset_style_focus_ring_clears_the_full_screen_frame(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    appearance::set(
        &paths,
        &AppearanceSetArgs {
            visuals: StyleEdits {
                style: Some(Style::Glass),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    super::compact::resize(cx, 213., 133.);
    for key in ["f11", "ctrl-shift-i", "tab", "tab", "enter"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Fine-tune style");
    for _ in 0..8 {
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

// SPDX-License-Identifier: MIT

use super::tests::{click_control, fake_backends, keypress, notify};
use crate::Settings;
use crowbar_actions::appearance::{self, AppearanceSetArgs};
use crowbar_theme::style::{Border, Corners, Density, Opacity, Shadow, Size, Style, StyleEdits, StyleSettings};
use crowbar_ui::{assert_window_tree, audit_tree, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};

fn focused(cx: &mut VisualTestContext, role: Role, name: &str) {
    let tree = capture_window_tree(cx).unwrap();
    let report = audit_tree(Some(&tree)).unwrap();
    let focus = report.controls.iter().find(|control| control.id == tree.focus).unwrap();
    assert_eq!((focus.role, focus.name.as_str()), (role, name));
    assert!(!focus.hidden && focus.bounds.is_some(), "{name}");
}

fn choose(cx: &mut VisualTestContext, field: &str, value: &str) {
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
    let expected = StyleSettings {
        style: Style::Glass,
        density: Density::Compact,
        bar_height: Size::Large,
        dock_icons: Size::Large,
        frame_border: Border::Bold,
        corners: Corners::Soft,
        shadow: Shadow::Deep,
        opacity: Opacity::Glass,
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

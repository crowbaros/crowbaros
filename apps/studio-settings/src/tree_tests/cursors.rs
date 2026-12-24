// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::choose;
use super::tests::{click_control, fake_backends, keypress, notify, set};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::cursor::{Cursor, CursorEdits, Family, Size};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext};

#[gpui::test]
fn every_bundled_cursor_can_be_previewed_locally_and_discarded(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    click_control(cx, Role::Button, "Customize");
    click_control(cx, Role::Button, "Icons & cursors…");
    focused(cx, Role::Button, "Icon treatment: Outline");
    keypress(cx, "ctrl-shift-p");
    focused(cx, Role::Button, "Cursor family: Outline");
    for family in Family::ALL {
        choose(cx, "Cursor family", &family.to_string());
        for size in Size::ALL {
            choose(cx, "Cursor size", &size.to_string());
            let label = format!("Cursor preview: {family} · {size}");
            assert!(assert_window_tree(cx).find(Role::Group, &label).is_some(), "{label}");
        }
    }
    assert_eq!(appearance::get(&paths).unwrap(), original);
    keypress(cx, "ctrl-z");
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Cursor preview: Outline · 24 px")
            .is_some()
    );
    keypress(cx, "escape");
    focused(cx, Role::Button, "Icons & cursors…");
}

#[gpui::test]
fn a_cursor_stays_when_the_theme_changes(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    choose(cx, "Cursor family", "Solid");
    choose(cx, "Cursor size", "40 px");
    click_control(cx, Role::Button, "Save changes");
    focused(cx, Role::Button, "Cursor size: 40 px");
    for key in ["ctrl-f", "enter", "right", "ctrl-s"] {
        keypress(cx, key);
    }
    let light = appearance::get(&paths).unwrap();
    assert_eq!(light.theme_id, "nullkeel-light");
    let chosen = Cursor {
        family: Family::Solid,
        size: Size::try_from(40).unwrap(),
    };
    assert_eq!(light.cursor, chosen);
}

#[gpui::test]
fn a_cursor_size_chosen_here_stays_and_the_family_follows_the_one_saved_elsewhere(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    choose(cx, "Cursor size", "32 px");
    set(
        &paths,
        PreferenceEdits {
            cursor: CursorEdits {
                family: Some(Family::Solid),
                size: Some(Size::try_from(48).unwrap()),
            },
            ..Default::default()
        },
    );
    notify(cx, &view);
    let sample = |cx: &mut gpui::VisualTestContext, name| {
        assert!(assert_window_tree(cx).find(Role::Group, name).is_some(), "{name}");
    };
    sample(cx, "Cursor preview: Solid · 32 px");
    keypress(cx, "ctrl-z");
    sample(cx, "Cursor preview: Solid · 48 px");
    choose(cx, "Cursor size", "20 px");
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap().cursor;
    assert_eq!((saved.family, saved.size.pixels()), (Family::Solid, 20));
}

#[gpui::test]
fn cursor_support_is_checked_again_when_the_panel_reopens(cx: &mut TestAppContext) {
    use std::sync::{Arc, atomic::Ordering};
    let root = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&root);
    let bridge = Arc::new(super::tests::FakeSettingsBridge::default());
    backends.settings_bridge = bridge.clone();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-o");
    let note = "This desktop keeps its own cursor. You can still preview and save.";
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
    choose(cx, "Cursor family", "Solid");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().cursor.family, Family::Solid);
    keypress(cx, "escape");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.pages
                .appearance
                .focus_section(crate::pages::appearance::Section::Cursor, window, cx);
        });
        window.draw(cx).clear(cx);
    });
    let pending = crowbar_ui::audit_tree(cx.last_a11y_tree_update().as_ref()).unwrap();
    assert!(pending.find(Role::Group, "Cursor preview: Solid · 24 px").is_some());
    assert!(pending.find(Role::Status, note).is_some());
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
    keypress(cx, "escape");
    bridge.cursor.store(true, Ordering::Release);
    keypress(cx, "ctrl-shift-p");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Status, note).is_none());
    assert!(tree.find(Role::Group, "Cursor preview: Solid · 24 px").is_some());
}

#[gpui::test]
fn an_offline_cursor_preview_can_be_saved_without_promising_desktop_support(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&root);
    backends.settings_bridge = std::sync::Arc::new(crowbar_actions::fulcrum::SocketFulcrumBridge::disabled());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    let note = "Can’t check desktop cursor support. You can still preview and save.";
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
    choose(cx, "Cursor size", "40 px");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "Preview in Settings. Save to keep your changes.")
            .is_some()
    );
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().cursor.size.pixels(), 40);
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
}

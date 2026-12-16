// SPDX-License-Identifier: MIT

use super::compact::{focused, resize};
use super::styles::choose;
use super::tests::{click_control, fake_backends, keypress, notify};
use crate::Settings;
use crowbar_actions::appearance;
use crowbar_theme::{
    cursor::{CursorEdits, Family, Size},
    personalization::Source,
};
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
    focused(cx, Role::Button, "Icon treatment: Inherit");
    keypress(cx, "ctrl-shift-p");
    focused(cx, Role::Button, "Cursor family: Inherit");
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
fn a_cursor_lock_carries_only_its_field_through_switch_reset_and_unlock(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    cx.update(crowbar_ui::bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    choose(cx, "Cursor family", "Solid");
    choose(cx, "Cursor size", "40 px");
    click_control(cx, Role::Switch, "Lock cursor size");
    click_control(cx, Role::Button, "Save changes");
    focused(cx, Role::Switch, "Lock cursor size");
    for key in ["ctrl-f", "enter", "right", "ctrl-s", "ctrl-shift-p"] {
        keypress(cx, key);
    }
    let light = appearance::get(&paths).unwrap();
    assert_eq!(light.theme, appearance::Theme::Light);
    assert_eq!(light.cursor.family.source, Source::Default);
    assert_eq!(light.cursor.size.source, Source::Locked);
    assert_eq!(light.cursor.size.value.pixels(), 40);
    choose(cx, "Cursor size", "20 px");
    choose(cx, "Cursor family", "Duotone");
    click_control(cx, Role::Switch, "Lock cursor family");
    keypress(cx, "ctrl-s");
    let current = appearance::get(&paths).unwrap();
    assert_eq!(current.cursor.family.value, Family::Duotone);
    assert_eq!(current.cursor.adjustment.size.unwrap().pixels(), 20);
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Cursor preview: Duotone · 40 px")
            .is_some()
    );
    click_control(cx, Role::Switch, "Lock cursor size");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().cursor.size.value.pixels(), 20);
    keypress(cx, "alt-r");
    keypress(cx, "ctrl-s");
    let reset = appearance::get(&paths).unwrap().cursor;
    assert_eq!(reset.family.source, Source::Locked);
    assert_eq!(reset.family.value, Family::Duotone);
    assert_eq!(reset.size.source, Source::Default);
    assert_eq!(reset.adjustment, Default::default());
    click_control(cx, Role::Switch, "Lock cursor family");
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap().cursor, Default::default());
}

#[gpui::test]
fn a_contested_cursor_size_keeps_the_draft_and_follows_a_saved_family(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    choose(cx, "Cursor size", "32 px");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            cursor: CursorEdits {
                family: Some(Family::Solid),
                size: Some(Size::try_from(48).unwrap()),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    notify(cx, &view, &paths);
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Group, "Cursor preview: Solid · 32 px").is_some());
    assert!(report.controls.iter().any(|item| item.role == Role::Status
        && item.name.contains("Saved 48 px")
        && item.name.contains("Draft 32 px")));
    keypress(cx, "ctrl-s");
    assert_eq!(appearance::get(&paths).unwrap(), other);
    resize(cx, 213., 133.);
    click_control(cx, Role::Button, "Error details");
    focused(cx, Role::Button, "Back");
    let report = assert_window_tree(cx);
    let alert = &report
        .controls
        .iter()
        .find(|item| item.role == Role::Alert)
        .unwrap()
        .name;
    assert!(
        alert.contains("Saved 48 px") && alert.contains("Draft 32 px"),
        "{alert}"
    );
    assert!(alert.contains("Another change affects cursor size"), "{alert}");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Error details");
    keypress(cx, "ctrl-z");
    assert!(assert_window_tree(cx).find(Role::Button, "Error details").is_none());
    resize(cx, 1280., 940.);
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Cursor preview: Solid · 48 px")
            .is_some()
    );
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
    assert_eq!(appearance::get(&paths).unwrap().cursor.family.value, Family::Solid);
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
    assert_eq!(appearance::get(&paths).unwrap().cursor.size.value.pixels(), 40);
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
}

#[gpui::test]
fn a_pending_size_lock_cannot_hide_another_writers_new_local_size(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    click_control(cx, Role::Switch, "Lock cursor size");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            cursor: CursorEdits {
                size: Some(Size::try_from(40).unwrap()),
                family: Some(Family::Solid),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    notify(cx, &view, &paths);
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, other.revision);
    assert_eq!(saved.cursor, other.cursor);
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Group, "Cursor preview: Solid · 24 px").is_some());
    assert!(report.controls.iter().any(|item| item.role == Role::Status
        && item.name.contains("Cursor size")
        && item.name.contains("Saved 40 px")
        && item.name.contains("Draft inherited")));
    keypress(cx, "ctrl-z");
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Cursor preview: Solid · 40 px")
            .is_some()
    );
}

#[gpui::test]
fn locking_the_cursor_family_detects_a_change_even_before_the_notification(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    click_control(cx, Role::Switch, "Lock cursor family");
    let other = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            cursor: CursorEdits {
                family: Some(Family::Duotone),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, other.revision);
    assert_eq!(saved.cursor, other.cursor);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.role == Role::Status
                && item.name.contains("Cursor family")
                && item.name.contains("Saved Duotone"))
    );
}

#[gpui::test]
fn canceling_a_size_unlock_keeps_another_writers_size_when_saving_the_family(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let set_size = |size, locked| {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                cursor: CursorEdits {
                    size,
                    lock_size: Some(locked),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap()
    };
    set_size(None, true);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    choose(cx, "Cursor family", "Solid");
    click_control(cx, Role::Switch, "Lock cursor size");
    click_control(cx, Role::Switch, "Lock cursor size");
    let other = set_size(Some(Size::try_from(40).unwrap()), false);
    notify(cx, &view, &paths);
    assert!(
        assert_window_tree(cx)
            .find(Role::Group, "Cursor preview: Solid · 40 px")
            .is_some()
    );
    keypress(cx, "ctrl-s");
    let saved = appearance::get(&paths).unwrap();
    assert_eq!(saved.revision, other.revision + 1);
    assert_eq!(saved.cursor.size, other.cursor.size);
    assert_eq!(saved.cursor.family.value, Family::Solid);
}

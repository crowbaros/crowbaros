// SPDX-License-Identifier: MIT

use super::compact::resize;
use super::styles::choose;
use super::tests::{apply_theme, click_control, fake_backends, keypress, notify, set};
use crate::Settings;
use crowbar_actions::appearance::{self, PreferenceEdits};
use crowbar_theme::cursor::{CursorEdits, Family, Size};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled};

const KEPT: &str = "This desktop keeps its own cursor. The choice is still saved.";

#[gpui::test]
fn every_cursor_style_and_size_is_a_picture_to_choose_and_holds_for_every_theme(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 2400., 1350.);
    keypress(cx, "ctrl-shift-p");
    for (family, size) in Family::ALL.into_iter().zip([Size::ALL[4], Size::ALL[0], Size::ALL[2]]) {
        click_control(cx, Role::RadioButton, &format!("Cursor style: {family}"));
        click_control(cx, Role::RadioButton, &format!("Cursor size: {size}"));
        let saved = appearance::get(&paths).unwrap().cursor;
        assert_eq!((saved.family, saved.size), (family, size));
    }
    let before = appearance::get(&paths).unwrap().cursor;
    apply_theme(&paths, "nord", None);
    assert_eq!(appearance::get(&paths).unwrap().cursor, before);
}

#[gpui::test]
fn a_cursor_style_saved_elsewhere_shows_and_the_next_size_here_keeps_it(cx: &mut TestAppContext) {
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
    let tree = assert_window_tree(cx);
    for shown in ["Cursor style: Solid", "Cursor size: 48 px"] {
        assert_eq!(
            tree.find(Role::RadioButton, shown).unwrap().toggled,
            Some(Toggled::True),
            "{shown}"
        );
    }
    choose(cx, "Cursor size", "20 px");
    let saved = appearance::get(&paths).unwrap().cursor;
    assert_eq!((saved.family, saved.size.pixels()), (Family::Solid, 20));
}

#[gpui::test]
fn the_desktop_is_asked_about_cursors_each_time_the_tab_is_opened(cx: &mut TestAppContext) {
    use std::sync::{Arc, atomic::Ordering};
    let root = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&root);
    let bridge = Arc::new(super::tests::FakeSettingsBridge::default());
    backends.settings_bridge = bridge.clone();
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    assert!(assert_window_tree(cx).find(Role::Status, KEPT).is_some());
    click_control(cx, Role::Tab, "Themes");
    bridge.cursor.store(true, Ordering::Release);
    keypress(cx, "ctrl-shift-p");
    assert!(assert_window_tree(cx).find(Role::Status, KEPT).is_none());
}

#[gpui::test]
fn without_a_desktop_to_ask_a_cursor_is_still_saved(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&root);
    backends.settings_bridge = std::sync::Arc::new(crowbar_actions::fulcrum::SocketFulcrumBridge::disabled());
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    resize(cx, 1280., 940.);
    keypress(cx, "ctrl-shift-p");
    let note = "Could not ask the desktop about cursors. The choice is still saved.";
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
    choose(cx, "Cursor size", "40 px");
    assert_eq!(appearance::get(&paths).unwrap().cursor.size.pixels(), 40);
    assert!(assert_window_tree(cx).find(Role::Status, note).is_some());
}

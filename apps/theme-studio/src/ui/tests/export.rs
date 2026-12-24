// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, keys, open, window};
use crowbar_actions::appearance::{
    AppearancePaths,
    library::{PictureUse, WorkingTheme, open_theme, save_theme},
};
use crowbar_ui::assert_window_tree;
use gpui::{Focusable, Role, TestAppContext, VisualTestContext, px, size};
use std::fs;

fn status(cx: &mut VisualTestContext, needle: &str) {
    let tree = assert_window_tree(cx);
    let names = tree
        .controls
        .iter()
        .filter(|node| node.role == Role::Status)
        .map(|node| &node.name)
        .collect::<Vec<_>>();
    assert!(
        names.iter().any(|label| label.contains(needle)),
        "expected {needle} in {names:?}"
    );
}

#[gpui::test]
fn a_private_name_stays_in_the_editor_for_correction_before_export(cx: &mut TestAppContext) {
    use crowbar_theme::typography::Weight;

    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let mut theme = WorkingTheme::blank();
    theme.name = "Harbor: Night".into();
    let saved = save_theme(&paths, &theme).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "harbor-night");
    click(cx, "Export…");
    let message = "Remove “:” to export.";
    status(cx, message);
    assert!(assert_window_tree(cx).find(Role::TextInput, "Public credit").is_none());
    cx.update(|w, cx| {
        assert!(studio.read(cx).name.read(cx).focus_handle(cx).is_focused(w));
        studio.update(cx, |s, cx| {
            s.palette = s.palette.with_text_size(super::large_text());
            s.palette.interface.weight = Weight::Bold;
            cx.notify();
        });
    });
    keys(cx, "f11");
    cx.simulate_resize(size(px(213.), px(133.)));
    keys(cx, "end ctrl-shift-e");
    let tree = assert_window_tree(cx);
    let warning = tree.find(Role::Status, message).unwrap().bounds.unwrap();
    let button = tree.find(Role::Button, "Apply").unwrap().bounds.unwrap();
    let content = cx.debug_bounds("Theme message").unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        warning.x1 <= button.x0 && f64::from(f32::from(content.size.height)) * scale <= warning.height(),
        "{content:?} in {warning:?} beside {button:?}"
    );
    assert!(!cx.did_prompt_for_new_path());
    assert_eq!(open_theme(&paths, "harbor-night").unwrap().version(), saved.version());
    keys(cx, "b a y ctrl-s");
    keys(cx, "ctrl-shift-e t i d e enter");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| None);
    keys(cx, "escape");
    assert_eq!(open_theme(&paths, "harbor-night").unwrap().name, "bay");
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn export_uses_the_picker_and_needs_a_separate_confirmation_after_review(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let image = dir.path().join("private.png");
    image::RgbImage::from_pixel(8, 5, image::Rgb([18, 120, 112]))
        .save(&image)
        .unwrap();
    let mut theme = WorkingTheme::blank();
    theme.name = "Fjord".into();
    theme.picture(&paths, &image, PictureUse::Study).unwrap();
    let before = save_theme(&paths, &theme).unwrap();
    let target = dir.path().join("Shared");
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "fjord");
    click(cx, "Export…");
    keys(cx, "enter");
    status(cx, "public credit");
    assert!(!cx.did_prompt_for_new_path());
    keys(cx, "space");
    status(cx, "public credit");
    for value in ["studio@example.org", "/private/photo", "Studio 127.0.0.1."] {
        keys(cx, "ctrl-a");
        cx.simulate_input(value);
        keys(cx, "enter");
        assert!(!cx.did_prompt_for_new_path(), "{value}");
        status(cx, "paths or addresses");
    }
    keys(cx, "ctrl-a");
    keys(
        cx,
        "b a y ctrl-s ctrl-shift-a ctrl-o ctrl-l ctrl-d ctrl-e ctrl-shift-g ctrl-n",
    );
    assert!(
        !assert_window_tree(cx)
            .controls
            .iter()
            .any(|node| node.role == Role::Status
                && (node.name.contains("public credit") || node.name.contains("paths or addresses")))
    );
    assert!(!cx.did_prompt_for_paths());
    click(cx, "Choose folder…");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    click(cx, "Choose folder…");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    status(cx, "stay private");
    status(cx, "Canvas color");
    assert!(!target.exists());
    keys(cx, "escape");
    assert!(!target.exists());
    click(cx, "Choose folder…");
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    click(cx, "Export");
    status(cx, "Exported");
    let text = fs::read_to_string(target.join("theme.json")).unwrap();
    assert!(!text.contains("private") && !text.contains("revision"));
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved["author"], "bay");
    assert_eq!(saved["license"], "CC-BY-4.0");
    assert_eq!(
        saved["variants"].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["dark"]
    );
    assert!(
        fs::read_dir(&target)
            .unwrap()
            .all(|entry| entry.unwrap().file_name() != "wallpapers")
    );
    keys(cx, "escape");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(!s.guard.is_dirty() && s.design.as_ref().unwrap().unchanged());
    });
    assert_eq!(open_theme(&paths, "fjord").unwrap().version(), before.version());
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn narrow_keyboard_export_preserves_work_and_refuses_a_competing_save(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = AppearancePaths::from(&store);
    let target = dir.path().join("Blue");
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    cx.simulate_resize(size(px(213.), px(133.)));
    keys(cx, "ctrl-n b l u e ctrl-shift-e");
    assert!(assert_window_tree(cx).find(Role::TextInput, "Public credit").is_none());
    keys(cx, "ctrl-s");
    keys(cx, "ctrl-shift-e s e a enter");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    status(cx, "Canvas");
    keys(cx, "end home tab");
    let tree = assert_window_tree(cx);
    let write = tree.find(Role::Button, "Export").unwrap();
    let scale = cx.update(|w, _| w.scale_factor());
    let center = write.center_logical(scale).expect("visible Export after Home, Tab");
    assert!(center.y > px(30.) && center.y < px(133.), "{write:?}");
    assert!(!target.exists());
    let mut other = open_theme(&paths, "blue").unwrap();
    other.name = "Ocean".into();
    let other = save_theme(&paths, &other).unwrap();
    keys(cx, "enter");
    status(cx, "changed");
    assert!(!target.exists());
    assert_eq!(open_theme(&paths, "blue").unwrap().version(), other.version());
    keys(cx, "escape");
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().name, "blue");
        assert!(!s.guard.is_dirty());
    });
    assert!(!store.active_path().exists());
}

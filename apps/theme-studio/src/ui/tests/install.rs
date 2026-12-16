// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, init, window};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn package(dir: &tempfile::TempDir) -> PathBuf {
    let bundle = dir.path().join("package");
    fs::create_dir_all(&bundle).unwrap();
    let file = bundle.join("theme.json");
    let source = include_str!("../../../../../libs/crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json");
    fs::write(&file, source).unwrap();
    file
}

fn choose(cx: &mut VisualTestContext, file: &Path) {
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        Some(vec![file.to_owned()])
    });
    cx.run_until_parked();
}

#[gpui::test]
fn reviewing_a_local_theme_keeps_the_draft_and_installation_leaves_apply_to_the_person(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n b a y ctrl-shift-b");
    click(cx, "Install theme…");
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(store.get_theme("harbor").is_none());
    keys(cx, "ctrl-i");
    choose(cx, &file);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, "Install “Harbor”?").is_some());
    let detail = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("1.0.0"))
        .unwrap();
    assert!(
        detail.name.contains("harbor") && detail.name.contains("Desktop unchanged") && detail.name.contains("SHA-256")
    );
    assert!(store.get_theme("harbor").is_none());
    keys(cx, "enter");
    assert!(store.get_theme("harbor").is_none());
    keys(cx, "ctrl-i");
    choose(cx, &file);
    keys(cx, "tab enter");
    assert!(store.get_theme("harbor").is_some());
    assert!(store.saved_appearance().unwrap().is_none());
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::Button, "Select Harbor").unwrap().toggled,
        Some(Toggled::True)
    );
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.draft.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
    });
    click(cx, "Apply");
    assert_eq!(store.saved_appearance().unwrap().unwrap().theme_id(), "harbor");
}

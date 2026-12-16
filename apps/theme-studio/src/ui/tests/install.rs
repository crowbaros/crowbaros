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
    assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_some());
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

#[gpui::test]
fn compact_themes_keeps_every_toolbar_button_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (_, cx) = super::suggestions::compact(cx, store);
    keys(cx, "ctrl-shift-b");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for (width, height) in [(300., 180.), (360., 200.), (420., 225.), (213., 320.), (213., 133.)] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        let mut left = 0.;
        let back = (height < 260.).then_some("Back to editor");
        for title in back
            .into_iter()
            .chain(["Themes", "Drafts", "Install theme…", "Refresh library"])
        {
            let rect = tree
                .find(Role::Button, title)
                .unwrap()
                .bounds
                .unwrap_or_else(|| panic!("hidden {title} at {width}"));
            assert!(
                rect.width() >= 24. * scale && rect.x0 >= left && rect.x1 <= f64::from(width) * scale,
                "{title} at {width} {rect:?}"
            );
            left = rect.x1;
        }
    }
    click(cx, "Refresh library");
    assert!(!cx.did_prompt_for_paths());
}

#[gpui::test]
fn the_install_review_names_one_wallpaper_and_leaves_the_desktop_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let art = file.parent().unwrap().join("wallpapers");
    fs::create_dir(&art).unwrap();
    image::RgbImage::from_pixel(12, 8, image::Rgb([20, 176, 200]))
        .save(art.join("bay.png"))
        .unwrap();
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    data["variants"]["dark"]["wallpapers"] = serde_json::json!(["bay"]);
    data["wallpapers"] = serde_json::json!({"bay":{"file":"bay.png"}});
    fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (_, cx) = window(cx, store, None);
    keys(cx, "ctrl-i");
    choose(cx, &file);
    let tree = assert_window_tree(cx);
    let detail = tree
        .controls
        .iter()
        .find(|n| n.role == Role::Status && n.name.contains("SHA-256"))
        .unwrap();
    assert!(
        detail.name.starts_with("Desktop unchanged.") && detail.name.contains("1 wallpaper · 0 readability warnings"),
        "{}",
        detail.name
    );
}

#[gpui::test]
fn compact_review_offers_a_distinct_id_and_never_silently_accepts_a_change(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (studio, cx) = super::suggestions::compact(cx, store.clone());
    keys(cx, "ctrl-shift-b");
    click(cx, "Install theme…");
    choose(cx, &file);
    keys(cx, "end");
    click(cx, "Install");
    let installed = store.get_theme("harbor").unwrap();
    keys(cx, "ctrl-i");
    choose(cx, &file);
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Group, "Install “Harbor” as “harbor-2”?").is_some());
    assert!(
        tree.controls
            .iter()
            .any(|n| n.role == Role::Status && n.name.contains("harbor is taken"))
    );
    keys(cx, "escape");
    assert!(store.get_theme("harbor-2").is_none());
    keys(cx, "ctrl-i");
    choose(cx, &file);
    fs::write(file.parent().unwrap().join("LICENSE"), "Check attribution").unwrap();
    keys(cx, "tab enter");
    cx.update(|_, cx| assert!(studio.read(cx).error));
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "The theme changed. Review it again.")
            .is_some()
    );
    assert!(store.get_theme("harbor-2").is_none());
    keys(cx, "ctrl-i");
    choose(cx, &file);
    keys(cx, "end tab enter");
    assert_eq!(store.get_theme("harbor").unwrap(), installed);
    assert_eq!(store.get_theme("harbor-2").unwrap().name, "Harbor · harbor-2");
    assert!(store.saved_appearance().unwrap().is_none());
    let tree = assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::Button, "Select Harbor · harbor-2").unwrap().toggled,
        Some(Toggled::True)
    );
}

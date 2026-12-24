// SPDX-License-Identifier: MIT

use super::{ThemeStore, click, compact, init, keys, open, window};
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, Toggled, VisualTestContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn package(dir: &tempfile::TempDir) -> PathBuf {
    let bundle = dir.path().join("package");
    fs::create_dir_all(&bundle).unwrap();
    let file = bundle.join("theme.json");
    let source = include_str!("../../../../../libs/crowbar-theme/tests/fixtures/theme-v2/valid/harbor/theme.json");
    fs::write(&file, source).unwrap();
    file
}

#[track_caller]
fn choose(cx: &mut VisualTestContext, file: &Path) {
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        Some(vec![file.to_owned()])
    });
    cx.run_until_parked();
}

#[gpui::test]
fn reviewing_a_local_theme_keeps_unsaved_work_and_installation_leaves_apply_to_the_person(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-n b a y ctrl-b");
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
    let row = tree.find(Role::Button, "Open Harbor").unwrap();
    assert!(row.focused);
    assert_eq!(row.toggled, Some(Toggled::False));
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty());
        assert_eq!(s.design.as_ref().unwrap().name, "bay");
    });
    keys(cx, "enter");
    click(cx, "Discard & open");
    click(cx, "Apply");
    assert_eq!(store.saved_appearance().unwrap().unwrap().theme_id(), "harbor");
}

#[gpui::test]
fn compact_themes_keeps_every_toolbar_button_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (_, cx) = compact(cx, store);
    keys(cx, "ctrl-b");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for (width, height) in [(300., 180.), (360., 200.), (420., 225.), (213., 320.), (213., 133.)] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        cx.run_until_parked();
        let tree = assert_window_tree(cx);
        let mut left = 0.;
        let back = (height < 260.).then_some("Back to editor");
        for title in back.into_iter().chain(["Install theme…", "Refresh library"]) {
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
    let (studio, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-b");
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
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().id(), Some("harbor-2"));
        assert!(!s.guard.is_dirty());
    });
}

fn revise(file: &Path) {
    let mut source: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    source["version"] = "2.0.0".into();
    source["variants"]["dark"]["colors"]["accent"] = "#ffb454".into();
    fs::write(file, serde_json::to_vec(&source).unwrap()).unwrap();
}

#[gpui::test]
fn versions_are_reviewed_separately_from_apply(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-i");
    choose(cx, &file);
    keys(cx, "tab enter");
    click(cx, "Apply");
    let original = store.display_appearance().unwrap();
    assert_eq!(original.theme_id(), "harbor");
    revise(&file);
    click(cx, "Theme versions…");
    click(cx, "Choose update…");
    choose(cx, &file);
    let tree = assert_window_tree(cx);
    let contains = |term: &str| {
        tree.controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains(term))
    };
    for word in [
        "1.0.0",
        "2.0.0",
        "Local package",
        "#ffb454",
        "SHA-256",
        "Desktop unchanged",
    ] {
        assert!(contains(word), "{word}");
    }
    assert!(tree.find(Role::Button, "Accept update").is_some());
    keys(cx, "enter");
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0x8edced);
    keys(cx, "ctrl-u");
    keys(cx, "tab enter");
    choose(cx, &file);
    keys(cx, "end tab enter");
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0xffb454);
    assert_eq!(store.display_appearance().unwrap(), original);
    cx.update(|_, cx| {
        let s = studio.read(cx);
        assert_eq!(s.design.as_ref().unwrap().colors().accent, 0xffb454);
        assert!(!s.superseded());
    });
    click(cx, "Apply");
    let second = store.display_appearance().unwrap();
    assert!(second.shows_edition(&store.get_theme("harbor").unwrap()));
    assert_ne!(second.revision(), original.revision());
    keys(cx, "ctrl-u");
    click(cx, "Pin version…");
    click(cx, "Pin version");
    assert!(store.installation("harbor").unwrap().selection.pinned);
    keys(cx, "ctrl-u");
    assert!(assert_window_tree(cx).find(Role::Button, "Roll back…").is_none());
    click(cx, "Unpin version…");
    keys(cx, "tab enter");
    keys(cx, "ctrl-u");
    click(cx, "Roll back…");
    keys(cx, "tab enter");
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0x8edced);
    assert_eq!(store.display_appearance().unwrap(), second);
}

#[gpui::test]
fn an_update_never_replaces_unsaved_edits_of_the_same_theme(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-i");
    choose(cx, &file);
    keys(cx, "tab enter");
    keys(cx, "ctrl-4");
    let edited = cx.update(|_, cx| studio.read(cx).design.as_ref().unwrap().colors());
    revise(&file);
    keys(cx, "ctrl-u");
    click(cx, "Choose update…");
    choose(cx, &file);
    keys(cx, "tab enter");
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0xffb454);
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert!(s.guard.is_dirty() && s.superseded());
        assert_eq!(s.design.as_ref().unwrap().colors(), edited);
        assert!(s.controls.get(&super::StudioControl::EditCopy).unwrap().is_focused(w));
    });
    keys(cx, "enter m i n e ctrl-s");
    assert_eq!(store.get_theme("mine").unwrap().colors, edited);
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0xffb454);
}

#[gpui::test]
fn compact_version_controls_stay_visible_and_a_changed_package_needs_another_review(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let (studio, cx) = compact(cx, store.clone());
    keys(cx, "ctrl-i");
    choose(cx, &file);
    keys(cx, "tab enter");
    revise(&file);
    let visible = |cx: &mut VisualTestContext, names: &[&str]| {
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        let tree = assert_window_tree(cx);
        let mut last = 0.;
        for name in names {
            let button = tree.find(Role::Button, name).unwrap_or_else(|| panic!("{name}"));
            let rect = button.bounds.unwrap_or_else(|| panic!("hidden {name}"));
            assert!(
                rect.x0 >= last
                    && rect.width() >= 24. * scale
                    && rect.x1 <= 213. * scale
                    && rect.y0 >= 0.
                    && rect.y1 <= 133. * scale,
                "{name}: {rect:?}"
            );
            last = rect.x1;
        }
    };
    keys(cx, "ctrl-u");
    visible(cx, &["Back to theme", "Choose update…", "Pin version…"]);
    click(cx, "Choose update…");
    choose(cx, &file);
    visible(cx, &["Cancel", "Accept update"]);
    let tree = assert_window_tree(cx);
    let bar = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap().y0;
    for label in ["Current · 1.0.0", "Proposed · 2.0.0"] {
        let bounds = tree.find(Role::Status, label).unwrap().bounds.unwrap();
        assert!(
            bounds.y0 >= 0. && bounds.y1 < bar,
            "{label} outside the comparison: {bounds:?}"
        );
    }
    keys(cx, "end");
    visible(cx, &["Cancel", "Accept update"]);
    fs::write(dir.path().join("package/LICENSE"), "different").unwrap();
    click(cx, "Accept update");
    assert_eq!(store.get_theme("harbor").unwrap().colors.accent, 0x8edced);
    let tree = assert_window_tree(cx);
    let error = tree
        .controls
        .iter()
        .find(|c| c.role == Role::Status && c.name.contains("Review again"))
        .unwrap()
        .bounds
        .unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(
        error.y0 <= 36. * scale && error.y1 < bar,
        "The notice should come first: {error:?}"
    );
    cx.update(|w, cx| {
        let s = studio.read(cx);
        assert_eq!(s.decision_scroll.offset().y, gpui::px(0.));
        assert!(
            s.controls
                .get(&super::StudioControl::Version(crate::ui::versions::Command::Back))
                .unwrap()
                .is_focused(w)
        );
    });
    keys(cx, "escape");
    keys(cx, "ctrl-u");
    keys(cx, "tab enter");
    choose(cx, &file);
    keys(cx, "tab enter");
    keys(cx, "ctrl-u");
    visible(cx, &["Back to theme", "Choose update…", "Pin version…", "Roll back…"]);
    assert!(store.saved_appearance().unwrap().is_none());
}

#[gpui::test]
fn a_wallpaper_only_update_needs_apply_even_with_the_same_name_and_palette(cx: &mut TestAppContext) {
    use crowbar_actions::appearance::{self, install};
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let art = file.parent().unwrap().join("wallpapers");
    fs::create_dir(&art).unwrap();
    let picture = |color| {
        image::RgbImage::from_pixel(12, 8, image::Rgb(color))
            .save(art.join("sea.png"))
            .unwrap();
    };
    picture([80, 140, 192]);
    let mut source: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    source["wallpapers"] = serde_json::json!({"sea":{"file":"sea.png"}});
    source["variants"]["dark"]["wallpapers"] = serde_json::json!(["sea"]);
    fs::write(&file, serde_json::to_vec(&source).unwrap()).unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    let paths = appearance::AppearancePaths::from(&store);
    let review = install::review_local(&paths, &file).unwrap();
    install::install_reviewed(&paths, review).unwrap();
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    open(&studio, cx, "harbor");
    click(cx, "Apply");
    let saved = store.display_appearance().unwrap();
    let before = saved.wallpaper_bytes(&store).unwrap();
    assert!(assert_window_tree(cx).find(Role::Button, "Harbor · Active").is_some());
    picture([199, 180, 72]);
    keys(cx, "ctrl-u");
    click(cx, "Choose update…");
    choose(cx, &file);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.role == Role::Status && c.name.contains("Changed wallpapers/sea.png"))
    );
    click(cx, "Accept update");
    assert_eq!(store.display_appearance().unwrap(), saved);
    assert_eq!(saved.wallpaper_bytes(&store).unwrap(), before);
    let pending = store.get_theme("harbor").unwrap();
    assert_ne!(
        store.load_active().background_path,
        store.resolve_background_path(&pending, Some("sea.png"))
    );
    let installed = store.resolve_background_path(&pending, Some("sea.png")).unwrap();
    let accepted = fs::read(&installed).unwrap();
    image::RgbImage::from_pixel(12, 8, image::Rgb([22u8, 81, 155]))
        .save(&installed)
        .unwrap();
    click(cx, "Apply");
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.role == Role::Status && item.name.contains("installed wallpaper changed"))
    );
    assert_eq!(store.display_appearance().unwrap(), saved);
    assert_eq!(saved.wallpaper_bytes(&store).unwrap(), before);
    fs::write(&installed, accepted).unwrap();
    click(cx, "Apply");
    let now = store.display_appearance().unwrap();
    assert_ne!(now.wallpaper_bytes(&store).unwrap(), before);
    assert!(assert_window_tree(cx).find(Role::Button, "Harbor · Active").is_some());
}

#[gpui::test]
fn release_decisions_keep_the_chosen_variant_until_it_is_removed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = package(&dir);
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    data["variants"]["day"] = data["variants"]["dark"].clone();
    data["variants"]["day"]["appearance"] = "light".into();
    fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
    let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
    cx.update(init);
    let (studio, cx) = window(cx, store.clone(), None);
    keys(cx, "ctrl-i");
    choose(cx, &file);
    keys(cx, "tab enter");
    open(&studio, cx, "harbor-day");
    let selected = |cx: &mut VisualTestContext, id: &str| {
        cx.update(|_, cx| {
            let s = studio.read(cx);
            assert_eq!(s.design.as_ref().unwrap().id(), Some(id));
            assert!(!s.superseded());
        });
    };
    selected(cx, "harbor-day");
    for label in ["Pin version…", "Unpin version…"] {
        keys(cx, "ctrl-u");
        click(cx, label);
        keys(cx, "tab enter");
        selected(cx, "harbor-day");
    }
    let update = |cx: &mut VisualTestContext| {
        keys(cx, "ctrl-u");
        keys(cx, "tab enter");
        choose(cx, &file);
        keys(cx, "tab enter");
    };
    revise(&file);
    update(cx);
    selected(cx, "harbor-day");
    keys(cx, "ctrl-u");
    click(cx, "Roll back…");
    keys(cx, "tab enter");
    selected(cx, "harbor-day");
    data["version"] = "3.0.0".into();
    data["variants"].as_object_mut().unwrap().remove("day");
    fs::write(&file, serde_json::to_vec(&data).unwrap()).unwrap();
    update(cx);
    selected(cx, "harbor");
    assert!(store.get_theme("harbor-day").is_none());
    assert!(store.saved_appearance().unwrap().is_none());
}

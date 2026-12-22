// SPDX-License-Identifier: MIT

use super::{
    add_harbor,
    compact::{focused, resize, visible},
    tests::{click_control, fake_backends, keypress},
};
use crate::Settings;
use crowbar_actions::appearance::{
    self, AppearancePaths,
    profiles::{self, ProfileSaveArgs},
};
use crowbar_theme::applications::{AppChoice, Application};
use crowbar_ui::{assert_window_tree, bind_text_input_keys, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext};
use std::fs;

fn save_named(cx: &mut VisualTestContext, name: &str) {
    keypress(cx, "ctrl-p");
    focused(cx, Role::TextInput, "Profile name");
    cx.simulate_input(name);
    keypress(cx, "enter");
    visible(cx, Role::Status, &format!("Saved “{name}”. Your desktop is unchanged."));
    keypress(cx, "escape");
    focused(cx, Role::Button, "Profiles");
}

fn check_apply_shortcut(cx: &mut VisualTestContext, enabled: bool) {
    let button = assert_window_tree(cx).find(Role::Button, "Apply Day").unwrap().id;
    let tree = capture_window_tree(cx).unwrap();
    let node = &tree.nodes.iter().find(|(id, _)| *id == button).unwrap().1;
    assert_eq!(node.keyboard_shortcut(), enabled.then_some("Control+Enter"));
}

fn visible_restart_notice(cx: &mut VisualTestContext, outcome: &str) -> f64 {
    let tree = assert_window_tree(cx);
    let notice = tree
        .controls
        .iter()
        .find(|item| item.role == Role::Status && item.name.starts_with(outcome))
        .expect("missing profile feedback");
    visible(cx, Role::Status, &notice.name);
    assert!(notice.name.contains("Reopen running apps"), "{}", notice.name);
    assert!(notice.name.contains("GTK 4"), "{}", notice.name);
    notice.bounds.unwrap().height() / cx.update(|window, _| f64::from(window.scale_factor()))
}

fn compare(cx: &mut VisualTestContext) {
    keypress(cx, "ctrl-p");
    focused(cx, Role::TextInput, "Profile name");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Compare from: Current desktop");
    keypress(cx, "enter");
    focused(cx, Role::RadioButton, "Compare from: Current desktop");
    keypress(cx, "down");
    focused(cx, Role::RadioButton, "Compare from: Paper");
    keypress(cx, "enter");
    focused(cx, Role::Button, "Compare from: Paper");
    visible(cx, Role::Button, "Profile to apply: Day");
    visible(cx, Role::Button, "Apply Day");
    check_apply_shortcut(cx, true);
    visible(cx, Role::Status, "Warm Paper");
    visible(cx, Role::Status, "Nullkeel Light");
    visible(cx, Role::Group, "Wallpaper · Signal Feather → Hoarfrost");
    let report = assert_window_tree(cx);
    for field in ["Theme", "Variant", "Wallpaper"] {
        assert!(
            report
                .controls
                .iter()
                .any(|c| c.role == Role::Group && c.name.starts_with(field) && c.name.contains('→')),
            "missing {field}"
        );
    }
}

#[gpui::test]
fn keyboard_saves_two_profiles_compares_cancels_reopens_applies_and_undoes(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let store = paths.theme_store();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
    resize(cx, 980., 720.);
    for key in [
        "ctrl-f",
        "enter",
        "right",
        "ctrl-s",
        "ctrl-shift-a",
        "enter",
        "down",
        "enter",
        "ctrl-s",
    ] {
        keypress(cx, key);
    }
    let day = appearance::get(&paths).unwrap();
    assert_eq!(day.theme_id, "nullkeel-light");
    assert_eq!(day.apps[&Application::Editor].choice, AppChoice::AlwaysDark);
    save_named(cx, "Day");
    assert_eq!(appearance::get(&paths).unwrap(), day);
    for key in ["ctrl-f", "enter", "right", "ctrl-s"] {
        keypress(cx, key);
    }
    let paper = appearance::get(&paths).unwrap();
    assert_eq!(paper.theme, appearance::Theme::WarmPaper);
    save_named(cx, "Paper");
    let library = profiles::list(&paths).unwrap();
    assert_eq!(library.profiles.len(), 2);
    let original = store.display_appearance().unwrap();
    compare(cx);
    for key in ["ctrl-s", "ctrl-shift-o", "ctrl-f", "ctrl-h", "ctrl-z"] {
        keypress(cx, key);
    }
    focused(cx, Role::Button, "Compare from: Paper");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Profiles");
    assert_eq!(store.display_appearance().unwrap(), original);
    compare(cx);
    resize(cx, 844., 720.);
    keypress(cx, "ctrl-enter");
    focused(cx, Role::Button, "Undo");
    check_apply_shortcut(cx, false);
    let applied_height = visible_restart_notice(cx, "Applied “Day”.");
    let applied = appearance::get(&paths).unwrap();
    assert_eq!(applied.revision, paper.revision + 1);
    assert_eq!(applied.theme_id, day.theme_id);
    assert_eq!(applied.selected_background, day.selected_background);
    assert_eq!(applied.apps, day.apps);
    keypress(cx, "ctrl-z");
    focused(cx, Role::Button, "Apply Day");
    let undone_height = visible_restart_notice(cx, "Restored the previous desktop.");
    for height in [applied_height, undone_height] {
        assert!(height >= 30., "Profile feedback fits only one line at {height}");
    }
    let undone = appearance::get(&paths).unwrap();
    assert_eq!(undone.revision, applied.revision + 1);
    assert_eq!(undone.theme_id, paper.theme_id);
    assert_eq!(undone.wallpaper_revision, paper.wallpaper_revision);
    assert_eq!(undone.apps, paper.apps);
    assert_eq!(profiles::list(&paths).unwrap().profiles, library.profiles);
    keypress(cx, "escape");
    focused(cx, Role::Button, "Profiles");
}

fn store_profile(paths: &AppearancePaths, name: &str) {
    profiles::save(
        paths,
        &ProfileSaveArgs {
            name: name.into(),
            expected_revision: None,
        },
    )
    .unwrap();
}

#[gpui::test]
fn a_pinned_picture_shows_the_descriptive_wallpaper_to_follow(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    appearance::apply_theme(&paths, "nullkeel-light", Some("hoarfrost.png")).unwrap();
    store_profile(&paths, "Day");
    appearance::reset(&paths).unwrap();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[42; 4]).unwrap();
    let pinned = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
    resize(cx, 980., 720.);
    keypress(cx, "ctrl-p");
    visible(
        cx,
        Role::Group,
        "Wallpaper · Pinned picture · Signal Feather underneath → Pinned picture · Hoarfrost underneath",
    );
    keypress(cx, "ctrl-enter");
    focused(cx, Role::Button, "Undo");
    let applied = appearance::get(&paths).unwrap();
    assert!(applied.wallpaper_pinned);
    assert_eq!(applied.wallpaper_revision, pinned.wallpaper_revision);
    assert_eq!(applied.background.as_deref(), Some("hoarfrost.png"));
    keypress(cx, "escape");
    keypress(cx, "ctrl-alt-w");
    keypress(cx, "ctrl-s");
    let released = appearance::get(&paths).unwrap();
    assert!(!released.wallpaper_pinned);
    assert_eq!(released.selected_background.as_deref(), Some("hoarfrost.png"));
}

#[gpui::test]
fn theme_renames_missing_assets_and_stale_reviews_are_visible_before_a_retry(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let mut harbor = add_harbor(&paths);
    let store = paths.theme_store();
    appearance::apply_theme(&paths, "harbor", Some("harbor-east.png")).unwrap();
    store_profile(&paths, "Harbor lights");
    appearance::reset(&paths).unwrap();
    let baseline = store.display_appearance().unwrap();
    let directory = store.user_themes_dir().join("harbor");
    let source = directory.join("theme.json");
    let picture = directory.join("backgrounds/harbor-east.png");
    harbor.name = "Winter".into();
    fs::write(&source, serde_json::to_vec(&harbor).unwrap()).unwrap();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
    resize(cx, 980., 720.);
    click_control(cx, Role::Button, "Profiles");
    visible(cx, Role::Status, "Renamed from Harbor");
    let original = fs::read(&picture).unwrap();
    fs::remove_file(&picture).unwrap();
    click_control(cx, Role::Button, "Apply Harbor lights");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Apply Harbor lights").unwrap().disabled);
    visible(cx, Role::Heading, "Comparison incomplete");
    assert!(
        report
            .controls
            .iter()
            .any(|item| item.role == Role::Status && item.name.contains("harbor-east.png is missing"))
    );
    assert_eq!(store.display_appearance().unwrap(), baseline);
    fs::write(&picture, original).unwrap();
    keypress(cx, "f5");
    assert!(
        !assert_window_tree(cx)
            .controls
            .iter()
            .any(|item| item.name.contains("is missing"))
    );
    visible(cx, Role::Status, "Renamed from Harbor");
    click_control(cx, Role::Button, "Apply Harbor lights");
    assert_eq!(store.display_appearance().unwrap().theme_id(), "harbor");
    click_control(cx, Role::Button, "Undo");
    assert_eq!(store.display_appearance().unwrap().theme_id(), baseline.theme_id());
    click_control(cx, Role::Button, "Cancel");
    focused(cx, Role::Button, "Profiles");
}

#[gpui::test]
fn the_last_difference_keeps_profile_actions_and_feedback_in_reach(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    add_harbor(&paths);
    appearance::apply_theme(&paths, "harbor", Some("harbor-east.png")).unwrap();
    store_profile(&paths, "Coast");
    appearance::reset(&paths).unwrap();
    let original = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (view, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
    resize(cx, 340., 308.);
    keypress(cx, "ctrl-p");
    focused(cx, Role::TextInput, "Profile name");
    let scroll_to_end = |cx: &mut VisualTestContext| {
        for _ in 0..12 {
            keypress(cx, "shift-pagedown");
        }
        cx.update(|_, cx| {
            let scroll = &view.read(cx).pages.appearance.scroll;
            assert!(scroll.offset().y < gpui::px(0.));
            assert_eq!(scroll.offset().y, -scroll.max_offset().y);
        });
    };
    scroll_to_end(cx);
    visible(cx, Role::Button, "Apply Coast");
    visible(cx, Role::Button, "Cancel");
    visible(cx, Role::Button, "Refresh profiles");
    click_control(cx, Role::Button, "Apply Coast");
    assert_eq!(appearance::get(&paths).unwrap().theme_id, "harbor");
    scroll_to_end(cx);
    visible(cx, Role::Button, "Undo");
    visible(cx, Role::Button, "Done");
    visible_restart_notice(cx, "Applied “Coast”.");
    click_control(cx, Role::Button, "Undo");
    assert_eq!(appearance::get(&paths).unwrap().theme_id, original.theme_id);
    scroll_to_end(cx);
    visible_restart_notice(cx, "Restored the previous desktop.");
    resize(cx, 213., 133.);
    scroll_to_end(cx);
    visible(cx, Role::Button, "Apply Coast");
    visible(cx, Role::Button, "Cancel");
    click_control(cx, Role::Button, "Apply Coast");
    focused(cx, Role::Button, "Undo");
    scroll_to_end(cx);
    click_control(cx, Role::Button, "Undo");
    focused(cx, Role::Button, "Apply Coast");
    assert_eq!(appearance::get(&paths).unwrap().theme_id, original.theme_id);
    click_control(cx, Role::Button, "Cancel");
    focused(cx, Role::Button, "Profiles");
}

#[gpui::test]
fn profiles_protect_drafts_and_stay_reachable_in_a_narrow_window(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let initial = appearance::get(&paths).unwrap();
    cx.update(crate::bind_settings_keys);
    cx.update(bind_text_input_keys);
    let (_, cx) = cx.add_window_view(|window, cx| Settings::new(paths.clone(), backends, window, cx));
    resize(cx, 800., 640.);
    for key in ["ctrl-f", "enter", "right", "ctrl-p"] {
        keypress(cx, key);
    }
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::TextInput, "Profile name").is_none());
    assert!(
        tree.find(Role::Status, "Save or undo your draft before opening profiles.")
            .is_some()
    );
    keypress(cx, "ctrl-z");
    resize(cx, 213., 133.);
    keypress(cx, "ctrl-f");
    for control in ["Previous themes", "Next themes", "Profiles"] {
        keypress(cx, "tab");
        focused(cx, Role::Button, control);
    }
    keypress(cx, "enter");
    focused(cx, Role::TextInput, "Profile name");
    keypress(cx, "escape");
    focused(cx, Role::Button, "Profiles");
    resize(cx, 340., 490.);
    keypress(cx, "ctrl-p");
    focused(cx, Role::TextInput, "Profile name");
    let name = "N".repeat(64);
    cx.simulate_input(&name);
    click_control(cx, Role::Button, "Save profile");
    assert_eq!(profiles::list(&paths).unwrap().profiles[0].name, name);
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, &format!("Apply {name}"))
            .unwrap()
            .disabled
    );
    keypress(cx, "escape");
    focused(cx, Role::Button, "Profiles");
    keypress(cx, "ctrl-p");
    cx.simulate_input(&name);
    keypress(cx, "enter");
    focused(cx, Role::TextInput, "Profile name");
    visible(cx, Role::Status, "That profile name is taken. Choose another name.");
    keypress(cx, "escape");
    assert_eq!(initial, appearance::get(&paths).unwrap());
}

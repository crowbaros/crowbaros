// SPDX-License-Identifier: MIT

use super::{
    add_harbor,
    tests::{click_control, fake_backends, keypress, notify},
};
use crate::{Settings, pages::Backends};
use crowbar_actions::appearance::{self, AppearancePaths, ChangeSource};
use crowbar_actions::time_format::TimeFormat;
use crowbar_ui::{assert_window_tree, capture_window_tree};
use gpui::{Role, TestAppContext, VisualTestContext, px, size};
use std::fs;

pub(super) fn setup(root: &tempfile::TempDir) -> (AppearancePaths, Backends) {
    let (paths, backends) = fake_backends(root);
    add_harbor(&paths);
    appearance::apply_theme(&paths, "harbor", Some("harbor-west.png")).unwrap();
    appearance::reset(&paths).unwrap();
    (paths, backends)
}

fn open(paths: AppearancePaths, backends: Backends, cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(crate::bind_settings_keys);
    let (_, cx) = cx.add_window_view(|w, cx| Settings::new(paths, backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-h");
    cx
}

fn status(cx: &mut VisualTestContext, text: &str) {
    let report = assert_window_tree(cx);
    assert!(
        report.find(Role::Status, text).is_some(),
        "Expected {text}: {:?}",
        report.controls.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
}

#[gpui::test]
fn a_single_saved_desktop_is_shown_once_without_unavailable_history_actions(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let store = paths.theme_store();
    let saved = store.display_appearance().unwrap();
    assert_eq!(store.appearance_history().unwrap().len(), 1);
    let cx = open(paths, backends, cx);
    status(cx, "Current · Revision 1 · Nullkeel Dark");
    let report = assert_window_tree(cx);
    assert!(
        report
            .find(Role::Status, "Selected · Revision 1 · Nullkeel Dark")
            .is_none()
    );
    assert!(report.find(Role::Status, "No earlier appearances yet").is_some());
    for name in ["Newer", "Older", "Review restore…", "Remove", "Undo restore"] {
        assert!(report.find(Role::Button, name).is_none(), "{name}");
    }
    assert!(report.find(Role::Button, "Pin").is_some());
    cx.simulate_keystrokes("right enter delete");
    cx.run_until_parked();
    assert_eq!(store.display_appearance().unwrap(), saved);
}

#[gpui::test]
fn a_live_comparison_shares_matching_settings_and_only_offers_refresh_for_recovery(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&dir);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(980.), px(720.)));
    cx.run_until_parked();
    let watch = crowbar_actions::watch::AppearanceWatcher::spawn_with_catalog(paths.clone(), |_| true).unwrap();
    view.update(cx, |settings, _| settings.appearance_watch = Some(watch));
    keypress(cx, "ctrl-h");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Refresh").is_none());
    assert_eq!(
        report
            .controls
            .iter()
            .filter(|c| c.name.contains("Reduced motion on"))
            .count(),
        1
    );
    let remove = report.find(Role::Button, "Remove").unwrap().bounds.unwrap();
    let restore = report.find(Role::Button, "Review restore…").unwrap().bounds.unwrap();
    let selected = report
        .find(Role::Image, "Selected desktop color sample")
        .unwrap()
        .bounds
        .unwrap();
    let pin = report.find(Role::Button, "Pin").unwrap().bounds.unwrap();
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    assert!(remove.x0 >= selected.x0 - 32. && remove.x1 + 80. < restore.x0);
    assert!(remove.x1 < pin.x0 && pin.x0 - remove.x1 <= 16. * scale);
    assert!(pin.x1 < restore.x0 && restore.x0 - pin.x1 <= 16. * scale);
    status(
        cx,
        "Shared settings · Studio Mode off · Reduced motion on · High contrast off",
    );
    fs::remove_dir_all(paths.theme_store().user_themes_dir().join("harbor")).unwrap();
    keypress(cx, "f5");
    status(cx, "Design unavailable · saved colors");
    assert!(assert_window_tree(cx).find(Role::Button, "Refresh").is_some());
    super::add_harbor(&paths);
    cx.update(|w, cx| w.focus(&view.read(cx).footer_refresh_focus.clone(), cx));
    keypress(cx, "enter");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Refresh").is_none());
    assert_eq!(
        capture_window_tree(cx).unwrap().focus,
        report.find(Role::Group, "Compare appearances").unwrap().id
    );
}

#[gpui::test]
fn the_restore_hint_follows_focus_when_tabbing_to_pin(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let cx = open(paths, backends, cx);
    let review = "Enter Review restore";
    assert!(assert_window_tree(cx).find(Role::Group, review).is_some());
    for _ in 0..8 {
        keypress(cx, "tab");
        let report = assert_window_tree(cx);
        if capture_window_tree(cx).unwrap().focus == report.find(Role::Button, "Pin").unwrap().id {
            assert!(report.find(Role::Group, review).is_none());
            keypress(cx, "enter");
            assert!(assert_window_tree(cx).find(Role::Button, "Unpin").is_some());
            return;
        }
    }
    panic!("Could not reach Pin");
}

#[gpui::test]
fn repeating_the_review_click_cannot_confirm_a_history_change(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    let cx = open(paths, backends, cx);
    for (width, height) in [(980., 720.), (800., 596.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        for (start, finish) in [("Review restore…", "Confirm restore"), ("Remove", "Remove")] {
            let before = assert_window_tree(cx)
                .find(Role::Button, start)
                .unwrap()
                .bounds
                .unwrap();
            let scale = cx.update(|w, _| w.scale_factor());
            let at = gpui::point(px(before.x1 as f32 / scale - 24.), px(before.y1 as f32 / scale - 5.));
            cx.simulate_click(at, gpui::Modifiers::none());
            cx.run_until_parked();
            let confirm = assert_window_tree(cx)
                .find(Role::Button, finish)
                .unwrap()
                .bounds
                .unwrap();
            cx.simulate_click(at, gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(store.display_appearance().unwrap().revision(), 3);
            assert!(store.history_choice(2).is_ok());
            assert!(before.y1 < confirm.y0, "{before:?} overlaps {confirm:?}");
            assert!(confirm.y1 <= f64::from((height - 48.) * scale), "{confirm:?}");
            assert!(assert_window_tree(cx).find(Role::Button, "Cancel").is_some());
            keypress(cx, "escape");
        }
    }
}

#[gpui::test]
fn compare_cancel_restore_and_undo_use_only_reviewed_revisions(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    let last = store.display_appearance().unwrap();
    let previous = store.history_choice(2).unwrap();
    let bytes = fs::read(store.active_path()).unwrap();
    let cx = open(paths, backends, cx);
    status(cx, "Current · Revision 3 · Nullkeel Dark");
    status(cx, "Selected · Revision 2 · Harbor");
    let report = assert_window_tree(cx);
    assert!(
        report
            .find(Role::Image, "Current desktop with bundled artwork")
            .is_some()
    );
    assert!(report.find(Role::Image, "Selected desktop color sample").is_some());
    status(cx, "2 of 3");
    assert!(report.find(Role::Button, "Save changes").is_none());
    assert!(report.find(Role::Button, "Review restore…").is_some());
    assert!(
        report
            .controls
            .iter()
            .all(|item| !item.name.contains("Desktop preview:"))
    );
    keypress(cx, "enter");
    status(cx, "Restore Harbor with its saved artwork?");
    let review = assert_window_tree(cx);
    assert!(review.find(Role::Button, "Refresh").is_none());
    assert!(review.find(Role::Button, "Review restore…").is_none());
    let cancel = review.find(Role::Button, "Cancel").unwrap();
    let confirm = review.find(Role::Button, "Confirm restore").unwrap();
    assert_eq!(capture_window_tree(cx).unwrap().focus, cancel.id);
    let scale = f64::from(cx.update(|w, _| w.scale_factor()));
    assert!(confirm.bounds.unwrap().y1 <= 640. * scale);
    keypress(cx, "enter");
    assert_eq!(fs::read(store.active_path()).unwrap(), bytes);
    keypress(cx, "enter");
    keypress(cx, "escape");
    assert_eq!(fs::read(store.active_path()).unwrap(), bytes);
    keypress(cx, "enter");
    keypress(cx, "tab");
    keypress(cx, "enter");
    let restored = store.display_appearance().unwrap();
    assert_eq!(restored.revision(), 4);
    assert_eq!(restored.identity(&store), previous.identity(&store));
    assert_eq!(
        restored.wallpaper_bytes(&store).unwrap(),
        previous.wallpaper_bytes(&store).unwrap()
    );
    status(cx, "Current · Revision 4 · Harbor");
    status(cx, "Saved revision 4. Reopen affected apps to see the new colors.");
    assert_eq!(store.appearance_history().unwrap()[0].source, ChangeSource::Restore);
    keypress(cx, "u");
    status(cx, "Undo the restore at revision 4?");
    keypress(cx, "enter");
    let undone = store.display_appearance().unwrap();
    assert_eq!(undone.revision(), 5);
    assert_eq!(undone.identity(&store), last.identity(&store));
    assert_eq!(store.appearance_history().unwrap()[0].source, ChangeSource::Undo);
    keypress(cx, "escape");
    let tree = capture_window_tree(cx).unwrap();
    assert_eq!(
        tree.focus,
        assert_window_tree(cx).find(Role::Button, "History").unwrap().id
    );
}

#[gpui::test]
fn keyboard_pins_survive_reopening_and_removal_respects_the_pin_and_the_head(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    let last = store.display_appearance().unwrap();
    let cx = open(paths, backends, cx);
    keypress(cx, "right");
    status(cx, "Selected · Revision 1 · Nullkeel Dark");
    keypress(cx, "left");
    keypress(cx, "p");
    assert!(store.appearance_history().unwrap()[1].pinned);
    keypress(cx, "escape");
    click_control(cx, Role::Button, "History");
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Unpin").is_some());
    assert!(tree.find(Role::Button, "Remove").is_none());
    keypress(cx, "delete");
    keypress(cx, "p");
    status(cx, "Unpin revision 2?");
    keypress(cx, "enter");
    assert!(!store.appearance_history().unwrap()[1].pinned);
    keypress(cx, "delete");
    status(cx, "Remove revision 2 from history?");
    keypress(cx, "escape");
    assert!(store.history_choice(2).is_ok());
    keypress(cx, "delete");
    assert_eq!(
        capture_window_tree(cx).unwrap().focus,
        assert_window_tree(cx).find(Role::Button, "Cancel").unwrap().id
    );
    keypress(cx, "enter");
    assert!(store.history_choice(2).is_ok());
    keypress(cx, "delete");
    keypress(cx, "tab");
    keypress(cx, "enter");
    assert!(store.history_choice(2).is_err());
    keypress(cx, "home");
    status(cx, "This is your current appearance");
    assert!(assert_window_tree(cx).find(Role::Button, "Remove").is_none());
    keypress(cx, "delete");
    assert_eq!(store.appearance_history().unwrap().len(), 2);
    assert_eq!(store.display_appearance().unwrap(), last);
}

#[gpui::test]
fn missing_sources_are_named_and_missing_saved_pixels_block_restore(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    fs::remove_dir_all(store.user_themes_dir().join("harbor")).unwrap();
    let cx = open(paths, backends, cx);
    status(cx, "Design unavailable · saved colors");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Review restore…")
            .unwrap()
            .disabled
    );
    let picture = fs::read_dir(store.appearance_directory())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "rgba"))
        .unwrap();
    fs::remove_file(picture).unwrap();
    click_control(cx, Role::Button, "Refresh");
    status(cx, "Picture unavailable");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Review restore…")
            .unwrap()
            .disabled
    );
    keypress(cx, "enter");
    keypress(cx, "enter");
    assert_eq!(store.display_appearance().unwrap().revision(), 3);
}

#[gpui::test]
fn history_never_discards_a_draft_or_restores_over_a_later_save(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    let cx = open(paths.clone(), backends, cx);
    keypress(cx, "escape");
    keypress(cx, "ctrl-f");
    keypress(cx, "escape");
    keypress(cx, "right");
    keypress(cx, "ctrl-h");
    assert!(assert_window_tree(cx).find(Role::Status, "Unsaved changes").is_some());
    keypress(cx, "ctrl-z");
    keypress(cx, "ctrl-h");
    keypress(cx, "enter");
    status(cx, "Restore Harbor with its saved artwork?");
    appearance::apply_theme(&paths, "nullkeel-light", None).unwrap();
    let active = store.display_appearance().unwrap();
    keypress(cx, "tab");
    keypress(cx, "enter");
    assert_eq!(store.display_appearance().unwrap(), active);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.name.contains("The appearance changed"))
    );
}

#[gpui::test]
fn older_pins_are_reachable_after_restart_and_unpin_warns_before_retention_ends(cx: &mut TestAppContext) {
    use crowbar_theme::store::WallpaperEdit;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    {
        let mut lock = store.lock_appearance().unwrap().with_agent_source(true);
        lock.set_pinned(2, true).unwrap();
        for _ in 0..31 {
            let mut prefs = lock.current().preferences();
            prefs.reduced_motion = !prefs.reduced_motion;
            lock.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
        }
    }
    let head = store.display_appearance().unwrap();
    let cx = open(paths, backends, cx);
    let report = assert_window_tree(cx);
    assert!(report.controls.iter().any(|c| c.name.contains("Agent · Appearance")));
    status(cx, "Selected · Revision 33 · Nullkeel Dark");
    keypress(cx, "pagedown");
    status(cx, "Selected · Revision 2 · Harbor");
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.name.contains("Pinned"))
    );
    keypress(cx, "pageup");
    status(cx, "Selected · Revision 5 · Nullkeel Dark");
    keypress(cx, "right");
    status(cx, "Selected · Revision 2 · Harbor");
    keypress(cx, "p");
    status(cx, "Unpin revision 2 and permanently remove it from history?");
    assert_eq!(
        capture_window_tree(cx).unwrap().focus,
        assert_window_tree(cx).find(Role::Button, "Cancel").unwrap().id
    );
    keypress(cx, "escape");
    assert!(store.history_choice(2).is_ok());
    keypress(cx, "p");
    keypress(cx, "tab");
    keypress(cx, "enter");
    assert!(store.history_choice(2).is_err());
    assert_eq!(store.appearance_history().unwrap().len(), 30);
    assert_eq!(store.display_appearance().unwrap(), head);
    status(cx, "Selected · Revision 5 · Nullkeel Dark");
}

#[gpui::test]
fn a_blank_history_is_read_only_and_escape_and_sidebar_leave_the_browser(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (_, backends) = fake_backends(&root);
    let paths = super::tests::window_paths(&root, "empty");
    let store = paths.theme_store();
    let cx = open(paths, backends, cx);
    status(cx, "No saved appearances yet");
    cx.simulate_keystrokes("ctrl-s ctrl-z right p delete enter alt-r ctrl-f ctrl-i ctrl-shift-w");
    cx.run_until_parked();
    status(cx, "No saved appearances yet");
    assert!(!store.active_path().exists());
    keypress(cx, "escape");
    click_control(cx, Role::Button, "History");
    status(cx, "No saved appearances yet");
    click_control(cx, Role::Tab, "About");
    click_control(cx, Role::Tab, "Appearance");
    assert!(assert_window_tree(cx).find(Role::Button, "History").is_some());
    assert!(!store.active_path().exists());
}

#[gpui::test]
fn a_personal_picture_stays_out_of_the_comparison_and_studio_uses_neutral_colors(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = root.path().join("private-source-file.png");
    image::RgbaImage::from_pixel(4, 3, image::Rgba([22u8, 98, 170, 255]))
        .save(&original)
        .unwrap();
    appearance::pin_wallpaper(&paths, &appearance::load_for_edit(&paths).unwrap().0, &original).unwrap();
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    fs::remove_file(original).unwrap();
    let scene = appearance::history_scene(&paths, 3).unwrap();
    assert!(scene.picture_available && scene.artwork.is_none());
    assert!(appearance::history_scene(&paths, 2).unwrap().artwork.is_none());
    assert_eq!(scene.colors, crowbar_theme::ThemeColors::studio_neutral());
    let store = paths.theme_store();
    let cx = open(paths, backends, cx);
    status(cx, "Personal picture · Locked");
    status(cx, "Studio Mode on · Reduced motion on · High contrast off");
    status(cx, "Studio Mode off · Reduced motion on · High contrast off");
    let report = assert_window_tree(cx);
    for side in ["Current", "Selected"] {
        assert!(
            report
                .find(Role::Image, &format!("{side} desktop color sample"))
                .is_some()
        );
    }
    assert!(
        report
            .controls
            .iter()
            .all(|c| !c.name.contains("private-source-file") && !c.name.contains("Desktop preview:"))
    );
    assert!(report.find(Role::Button, "Review restore…").is_some());
    let scale = f64::from(cx.update(|w, _| w.scale_factor()));
    for text in [
        "Review restore…",
        "Newer",
        "Older",
        "Pin",
        "Remove",
        "Back to Appearance",
    ] {
        let bounds = report.find(Role::Button, text).unwrap().bounds.unwrap();
        assert!(
            bounds.x0 >= 176. * scale && bounds.x1 <= 800. * scale && bounds.y1 < 600. * scale,
            "{text} {bounds:?}"
        );
    }
    cx.simulate_keystrokes("right left right left");
    cx.run_until_parked();
    status(cx, "Selected · Revision 2 · Nullkeel Dark");
    keypress(cx, "escape");
    assert_eq!(store.display_appearance().unwrap().revision(), 3);
}

#[gpui::test]
fn a_restore_warning_survives_its_own_notification_and_a_later_change_cancels_confirmation(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let css = paths.xdg_config_dir().join("gtk-4.0/colors.css");
    fs::remove_file(&css).unwrap();
    fs::create_dir(&css).unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-h");
    keypress(cx, "enter");
    keypress(cx, "tab");
    keypress(cx, "enter");
    status(cx, "Current · Revision 4 · Harbor");
    let report = assert_window_tree(cx);
    let warning = &report
        .controls
        .iter()
        .find(|c| c.name.contains("crowbar appearance sync"))
        .unwrap()
        .name;
    assert!(warning.contains("GTK 4"));
    notify(cx, &view, &paths);
    status(cx, warning);
    keypress(cx, "u");
    status(cx, "Undo the restore at revision 4?");
    fs::remove_dir(css).unwrap();
    appearance::apply_theme(&paths, "nullkeel-light", None).unwrap();
    notify(cx, &view, &paths);
    status(cx, "Current · Revision 5 · Nullkeel Light");
    status(cx, "The appearance changed. Review the latest choices.");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Button, "Undo restore").is_none());
    assert!(report.find(Role::Status, warning).is_none());
    assert_eq!(
        capture_window_tree(cx).unwrap().focus,
        report.find(Role::Group, "Compare appearances").unwrap().id
    );
    keypress(cx, "escape");
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .all(|c| !c.name.contains("Saved revision 4"))
    );
}

#[gpui::test]
fn stale_removal_keeps_the_reviewed_entry_and_a_damaged_history_can_be_reloaded(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    let cx = open(paths.clone(), backends, cx);
    keypress(cx, "delete");
    status(cx, "Remove revision 2 from history?");
    appearance::apply_theme(&paths, "nullkeel-light", None).unwrap();
    let bytes = fs::read(store.active_path()).unwrap();
    keypress(cx, "tab");
    keypress(cx, "enter");
    assert_eq!(fs::read(store.active_path()).unwrap(), bytes);
    assert!(store.history_choice(2).is_ok());
    status(cx, "Current · Revision 4 · Nullkeel Light");
    status(cx, "The appearance changed. Review revision 4 before choosing again.");
    fs::write(store.active_path(), b"{").unwrap();
    click_control(cx, Role::Button, "Refresh");
    status(cx, "History unavailable");
    fs::write(store.active_path(), bytes).unwrap();
    click_control(cx, Role::Button, "Refresh");
    status(cx, "Current · Revision 4 · Nullkeel Light");
    assert!(
        assert_window_tree(cx)
            .find(Role::Status, "History unavailable")
            .is_none()
    );
}

#[gpui::test]
fn unpin_requires_the_reviewed_head_when_a_save_pushes_the_entry_out_of_retention(cx: &mut TestAppContext) {
    use crowbar_theme::store::WallpaperEdit;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    let advance = || {
        let mut lock = store.lock_appearance().unwrap();
        let mut prefs = lock.current().preferences();
        prefs.reduced_motion = !prefs.reduced_motion;
        lock.commit(&prefs, None, WallpaperEdit::Keep).unwrap();
    };
    store.lock_appearance().unwrap().set_pinned(2, true).unwrap();
    for _ in 0..28 {
        advance();
    }
    let cx = open(paths, backends, cx);
    keypress(cx, "end");
    status(cx, "Selected · Revision 2 · Harbor");
    keypress(cx, "p");
    advance();
    let before = fs::read(store.active_path()).unwrap();
    keypress(cx, "enter");
    assert!(store.history_choice(2).is_ok());
    assert_eq!(fs::read(store.active_path()).unwrap(), before);
    status(cx, "The appearance changed. Review revision 32 before choosing again.");
    keypress(cx, "pagedown");
    status(cx, "Selected · Revision 2 · Harbor");
    assert!(assert_window_tree(cx).find(Role::Button, "Unpin").is_some());
}

#[gpui::test]
fn repeated_navigation_never_turns_into_a_restore(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    for _ in 0..3 {
        let mut lock = store.lock_appearance().unwrap();
        let mut prefs = lock.current().preferences();
        prefs.studio = !prefs.studio;
        lock.commit(&prefs, None, crowbar_theme::store::WallpaperEdit::Keep)
            .unwrap();
    }
    let before = fs::read(store.active_path()).unwrap();
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-h");
    for (tabs, label, destination) in [
        ("tab tab", "Older", "Selected · Revision 1 · Nullkeel Dark"),
        ("shift-tab", "Newer", "This is your current appearance"),
    ] {
        cx.simulate_keystrokes(tabs);
        cx.run_until_parked();
        let button = assert_window_tree(cx).find(Role::Button, label).unwrap().id;
        assert_eq!(capture_window_tree(cx).unwrap().focus, button);
        for step in 0..7 {
            if step == 2 {
                notify(cx, &view, &paths);
                assert_eq!(capture_window_tree(cx).unwrap().focus, button);
            }
            keypress(cx, "enter");
            assert_eq!(capture_window_tree(cx).unwrap().focus, button);
            assert_eq!(fs::read(store.active_path()).unwrap(), before);
        }
        status(cx, destination);
        assert!(assert_window_tree(cx).find(Role::Button, label).unwrap().disabled);
    }
    keypress(cx, "escape");
    assert!(assert_window_tree(cx).find(Role::Button, "History").is_some());
}

#[gpui::test]
fn a_refresh_returns_focus_to_the_comparison_when_undo_disappears(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    cx.update(crate::bind_settings_keys);
    let (view, cx) = cx.add_window_view(|w, cx| Settings::new(paths.clone(), backends, w, cx));
    cx.simulate_resize(size(px(800.), px(640.)));
    cx.run_until_parked();
    keypress(cx, "ctrl-h");
    keypress(cx, "enter");
    keypress(cx, "tab");
    keypress(cx, "enter");
    status(cx, "Current · Revision 4 · Harbor");
    cx.simulate_keystrokes("tab tab tab tab tab");
    cx.run_until_parked();
    assert_eq!(
        capture_window_tree(cx).unwrap().focus,
        assert_window_tree(cx).find(Role::Button, "Undo restore").unwrap().id
    );
    appearance::apply_theme(&paths, "nullkeel-light", None).unwrap();
    notify(cx, &view, &paths);
    status(cx, "Current · Revision 5 · Nullkeel Light");
    assert_eq!(
        capture_window_tree(cx).unwrap().focus,
        assert_window_tree(cx)
            .find(Role::Group, "Compare appearances")
            .unwrap()
            .id
    );
    keypress(cx, "escape");
    assert!(assert_window_tree(cx).find(Role::Button, "History").is_some());
}

#[gpui::test]
fn a_failed_restore_keeps_the_selected_entry_for_repair(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = setup(&root);
    let store = paths.theme_store();
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let cx = open(paths, backends, cx);
    keypress(cx, "right");
    status(cx, "Selected · Revision 2 · Harbor");
    keypress(cx, "enter");
    status(cx, "Restore Harbor with its saved artwork?");
    let picture = fs::read_dir(store.appearance_directory())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "rgba"))
        .unwrap();
    fs::remove_file(picture).unwrap();
    keypress(cx, "tab");
    keypress(cx, "enter");
    status(cx, "Current · Revision 4 · Nullkeel Dark");
    status(cx, "Selected · Revision 2 · Harbor");
    status(cx, "Picture unavailable");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Review restore…")
            .unwrap()
            .disabled
    );
    assert_eq!(store.display_appearance().unwrap().revision(), 4);
}

#[gpui::test]
fn history_explains_the_same_accent_as_the_inspector_and_restores_its_source(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let original = appearance::get(&paths).unwrap();
    let locked = appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set("#ff8c42".parse().unwrap())),
            lock_accent: Some(true),
            studio: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let cx = open(paths.clone(), backends, cx);
    let earlier = format!("Accent: {}", original.accent.explanation());
    let later = format!("Accent: {}", locked.accent.explanation());
    status(cx, &earlier);
    status(cx, &later);
    keypress(cx, "enter");
    keypress(cx, "tab");
    keypress(cx, "enter");
    let restored = appearance::get(&paths).unwrap();
    assert_eq!(restored.accent, original.accent);
    assert_eq!(restored.theme_accent, original.theme_accent);
    keypress(cx, "u");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap().accent, locked.accent);
    keypress(cx, "escape");
    keypress(cx, "ctrl-i");
    status(cx, &later);
}

#[gpui::test]
fn history_cycles_through_inactive_accents_with_the_keyboard_and_pointer(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    let mut draft = base.choice().personalization().draft();
    let mut design = appearance::Theme::Light.builtin();
    draft.values.set_accent(&design, Some("#587dfb".parse().unwrap()));
    design.builtin = false;
    draft.values.set_accent(&design, Some("#46c992".parse().unwrap()));
    let edits = appearance::AppearanceEdits {
        personalization: Some(draft),
        ..Default::default()
    };
    appearance::save_checked(&paths, base.preferences(), &base, edits, &appearance::NoAnimations).unwrap();
    let cx = open(paths.clone(), backends, cx);
    let installed = "Accent for installed nullkeel-light · inherited → #587dfb";
    let personal = "Accent for personal nullkeel-light · inherited → #46c992";
    status(cx, installed);
    keypress(cx, "a");
    status(cx, personal);
    click_control(cx, Role::Button, "Next adjustment");
    status(cx, installed);
    keypress(cx, "escape");
    assert!(assert_window_tree(cx).find(Role::Button, "History").is_some());
    assert_eq!(appearance::get(&paths).unwrap().revision, base.choice().revision() + 1);
}

#[gpui::test]
fn history_compares_masked_accent_edits_and_restores_them_with_the_lock_intact(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let change = |color: &str, lock| {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                accent: Some(appearance::AccentEdit::Set(color.parse().unwrap())),
                lock_accent: lock,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let first = change("#ff8c42", Some(true));
    let latest = change("#46c992", None);
    assert_eq!(first.accent, latest.accent);
    let cx = open(paths.clone(), backends, cx);
    status(cx, "This theme: #46c992");
    status(cx, "This theme: #ff8c42");
    keypress(cx, "enter");
    keypress(cx, "tab");
    keypress(cx, "enter");
    let restored = appearance::get(&paths).unwrap();
    assert_eq!(restored.accent, first.accent);
    assert_eq!(restored.theme_accent, first.theme_accent);
    keypress(cx, "u");
    keypress(cx, "enter");
    let undone = appearance::get(&paths).unwrap();
    assert_eq!(undone.accent, latest.accent);
    assert_eq!(undone.theme_accent, latest.theme_accent);
}

#[gpui::test]
fn history_compares_the_saved_font_and_the_adjustment_under_its_lock(cx: &mut TestAppContext) {
    use crowbar_theme::typography::{FontEdits, Interface, Monospace, Weight};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let commit = |typography| {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                typography,
                ..Default::default()
            },
        )
        .unwrap()
        .typography
    };
    let first = commit(FontEdits {
        interface_family: Some(Interface::Inter),
        lock_interface: Some(true),
        ..FontEdits::default()
    });
    let latest = commit(FontEdits {
        interface_family: Some(Interface::SpaceGrotesk),
        interface_weight: Some(Weight::Bold),
        monospace_family: Some(Monospace::SourceCodePro),
        monospace_weight: Some(Weight::Semibold),
        ..FontEdits::default()
    });
    let cx = open(paths.clone(), backends, cx);
    status(
        cx,
        "Current interface: Inter · Regular · Locked across themes · This theme: Space Grotesk · Bold",
    );
    status(
        cx,
        "Selected interface: Inter · Regular · Locked across themes · This theme: Inter · Regular",
    );
    status(cx, "Current monospace: Source Code Pro · Semibold · This theme");
    status(cx, "Selected monospace: IBM Plex Mono · Regular · CrowbarOS default");
    for key in ["enter", "tab", "enter"] {
        keypress(cx, key);
    }
    assert_eq!(appearance::get(&paths).unwrap().typography, first);
    keypress(cx, "u");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap().typography, latest);
}

#[gpui::test]
fn history_shows_a_text_size_change_and_restores_and_undoes_it(cx: &mut TestAppContext) {
    use appearance::TextSize;
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let commit = |size| {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                text_size: TextSize::new(size),
                ..Default::default()
            },
        )
        .unwrap()
        .text_size
    };
    let first = commit(16);
    let latest = commit(20);
    let cx = open(paths.clone(), backends, cx);
    status(cx, "Current text size: 16 px → 20 px");
    status(cx, "Selected text size: 13 px → 16 px");
    keypress(cx, "enter");
    status(cx, "Text size 20 px → 16 px.");
    keypress(cx, "tab");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap().text_size, first);
    status(cx, "Current text size: 20 px → 16 px");
    keypress(cx, "u");
    status(cx, "Text size 16 px → 20 px.");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap().text_size, latest);
    keypress(cx, "left");
    keypress(cx, "right");
    keypress(cx, "right");
    keypress(cx, "right");
    status(cx, "Selected text size: 13 px → 16 px");
    keypress(cx, "right");
    let report = assert_window_tree(cx);
    assert!(report.find(Role::Status, "Selected text size: 13 px").is_some());
    assert!(report.find(Role::Status, "Shared text size · 20 px").is_none());
}

#[gpui::test]
fn history_cycles_through_font_edits_on_inactive_designs(cx: &mut TestAppContext) {
    use crowbar_theme::typography::{FontEdits, Pairing, Typography};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    let mut draft = base.choice().personalization().draft();
    let mut design = appearance::Theme::Light.builtin();
    let mut fonts = Typography::default();
    FontEdits {
        pairing: Some(Pairing::Modern),
        ..Default::default()
    }
    .apply(&mut fonts);
    draft.values.set_typography(&design, fonts);
    design.builtin = false;
    draft.values.set_typography(&design, fonts);
    let edits = appearance::AppearanceEdits {
        personalization: Some(draft),
        ..Default::default()
    };
    appearance::save_checked(&paths, base.preferences(), &base, edits, &appearance::NoAnimations).unwrap();
    let cx = open(paths, backends, cx);
    let message = |scope| {
        format!(
            "Fonts for {scope} nullkeel-light · Interface inherited → Inter · Regular · Monospace inherited → JetBrains Mono · Regular"
        )
    };
    status(cx, &message("installed"));
    keypress(cx, "a");
    status(cx, &message("personal"));
    click_control(cx, Role::Button, "Next adjustment");
    status(cx, &message("installed"));
}

#[gpui::test]
fn history_distinguishes_icons_beneath_a_lock_and_neutral_folders_in_studio_mode(cx: &mut TestAppContext) {
    use crowbar_theme::icons::{FolderColor, IconEdits, Treatment};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let commit = |treatment, folder, lock, studio| {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                icons: IconEdits {
                    treatment: Some(treatment),
                    folder: Some(folder),
                    lock,
                    ..Default::default()
                },
                studio: Some(studio),
                ..Default::default()
            },
        )
        .unwrap()
        .icons
    };
    let first = commit(Treatment::Solid, FolderColor::Blue, Some(true), false);
    let latest = commit(Treatment::Outline, FolderColor::Teal, None, true);
    let cx = open(paths.clone(), backends, cx);
    status(cx, "Current icons: Solid · Locked across themes · This theme: Outline");
    status(cx, "Selected icons: Solid · Locked across themes · This theme: Solid");
    status(
        cx,
        "Current folders: Neutral · Studio Mode (keeps Blue · Locked across themes) · This theme: Teal",
    );
    status(cx, "Selected folders: Blue · Locked across themes · This theme: Blue");
    for key in ["enter", "tab", "enter"] {
        keypress(cx, key);
    }
    assert_eq!(appearance::get(&paths).unwrap().icons, first);
    keypress(cx, "u");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap().icons, latest);
}

#[gpui::test]
fn history_lists_other_designs_and_shares_matching_icon_choices(cx: &mut TestAppContext) {
    use crowbar_theme::icons::{FolderColor, IconEdits, Treatment};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let icons = IconEdits {
        treatment: Some(Treatment::Duotone),
        folder: Some(FolderColor::Rose),
        ..Default::default()
    };
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            icons,
            ..Default::default()
        },
    )
    .unwrap();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    let mut draft = base.choice().personalization().draft();
    let mut design = appearance::Theme::Light.builtin();
    let mut local = Default::default();
    icons.apply(&mut local);
    draft.values.set_icons(&design, local);
    design.builtin = false;
    draft.values.set_icons(&design, local);
    let edits = appearance::AppearanceEdits {
        personalization: Some(draft),
        ..Default::default()
    };
    appearance::save_checked(&paths, base.preferences(), &base, edits, &appearance::NoAnimations).unwrap();
    let cx = open(paths, backends, cx);
    status(cx, "Shared icons · Duotone · This theme");
    status(cx, "Shared folders · Rose · This theme");
    let message =
        |scope| format!("Icons for {scope} nullkeel-light · Treatment inherited → Duotone · Folders inherited → Rose");
    status(cx, &message("installed"));
    keypress(cx, "a");
    status(cx, &message("personal"));
    click_control(cx, Role::Button, "Next adjustment");
    status(cx, &message("installed"));
}

#[gpui::test]
fn history_shows_the_saved_cursor_under_a_lock_and_restores_both_fields(cx: &mut TestAppContext) {
    use crowbar_theme::cursor::{CursorEdits, Family, Size};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let commit = |family, size, lock_family| {
        appearance::set(
            &paths,
            &appearance::AppearanceSetArgs {
                cursor: CursorEdits {
                    family: Some(family),
                    size: Some(Size::try_from(size).unwrap()),
                    lock_family,
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .unwrap()
        .cursor
    };
    let first = commit(Family::Solid, 20, Some(true));
    let latest = commit(Family::Duotone, 40, None);
    let cx = open(paths.clone(), backends, cx);
    status(
        cx,
        "Current cursor family: Solid · Locked across themes · This theme: Duotone",
    );
    status(
        cx,
        "Selected cursor family: Solid · Locked across themes · This theme: Solid",
    );
    status(cx, "Current cursor size: 40 px · This theme");
    status(cx, "Selected cursor size: 20 px · This theme");
    for key in ["enter", "tab", "enter"] {
        keypress(cx, key);
    }
    assert_eq!(appearance::get(&paths).unwrap().cursor, first);
    keypress(cx, "u");
    keypress(cx, "enter");
    assert_eq!(appearance::get(&paths).unwrap().cursor, latest);
}

#[gpui::test]
fn history_keeps_both_samples_readable_and_names_access_changes_before_restore(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&root);
    let store = paths.theme_store();
    appearance::set(
        &paths,
        &appearance::AppearanceSetArgs {
            high_contrast: Some(true),
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let cx = open(paths, backends, cx);
    status(cx, "Studio Mode off · Reduced motion off · High contrast on");
    status(cx, "Studio Mode off · Reduced motion on · High contrast off");
    cx.update(|w, _| {
        let ink = crowbar_theme::builtin::nullkeel_dark().colors.accent;
        assert!(
            !w.painted_quads()
                .iter()
                .any(|q| q.background.as_solid() == Some(gpui::rgb(ink).into()))
        );
    });
    keypress(cx, "enter");
    status(cx, "Reduced motion turns on. High contrast turns off.");
    let cancel = assert_window_tree(cx).find(Role::Button, "Cancel").unwrap().id;
    assert_eq!(capture_window_tree(cx).unwrap().focus, cancel);
    keypress(cx, "escape");
    assert!(store.display_appearance().unwrap().preferences().high_contrast);
    keypress(cx, "enter");
    keypress(cx, "tab");
    keypress(cx, "enter");
    let restored = store.display_appearance().unwrap();
    assert!(!restored.preferences().high_contrast);
    assert!(restored.preferences().reduced_motion);
    keypress(cx, "u");
    status(cx, "Reduced motion turns off. High contrast turns on.");
    keypress(cx, "enter");
    assert!(store.display_appearance().unwrap().preferences().high_contrast);
}

fn agent_edit(root: &tempfile::TempDir, overlap: bool) -> (AppearancePaths, Backends) {
    use crowbar_theme::{
        store::WallpaperEdit,
        style::{Corners, Density, Style},
    };
    let (paths, backends) = fake_backends(root);
    let store = paths.theme_store();
    let mut writer = store.lock_appearance().unwrap().with_agent_source(true);
    let current = writer.current().clone();
    let mut draft = current.personalization().draft();
    draft.values.visuals.style = Style::Glass;
    draft.values.visuals.corners = Corners::Square;
    writer.stage_personalization(&current, &draft).unwrap();
    writer
        .commit(&current.preferences(), None, WallpaperEdit::Keep)
        .unwrap();
    let mut writer = writer.with_agent_source(false);
    let current = writer.current().clone();
    let mut draft = current.personalization().draft();
    draft.values.visuals.density = Density::Compact;
    if overlap {
        draft.values.visuals.style = Style::Soft;
    }
    writer.stage_personalization(&current, &draft).unwrap();
    writer
        .commit(&current.preferences(), None, WallpaperEdit::Keep)
        .unwrap();
    (paths, backends)
}

#[gpui::test]
fn an_agent_edit_can_be_reviewed_without_a_write_and_undone_while_keeping_personal_changes(cx: &mut TestAppContext) {
    use crowbar_theme::style::{Corners, Density, Style};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = agent_edit(&root, true);
    let store = paths.theme_store();
    let head = fs::read(store.active_path()).unwrap();
    let cx = open(paths, backends, cx);
    super::compact::resize(cx, 1080., 800.);
    click_control(cx, Role::Button, "Undo Agent edit…");
    status(cx, "Undo Agent edit 2?");
    status(cx, "Corners · Square → Inherit");
    status(cx, "Style · Soft → Crowbar");
    super::compact::focused(cx, Role::Button, "Cancel");
    keypress(cx, "enter");
    assert_eq!(fs::read(store.active_path()).unwrap(), head);
    keypress(cx, "e");
    keypress(cx, "escape");
    assert_eq!(fs::read(store.active_path()).unwrap(), head);
    keypress(cx, "e");
    keypress(cx, "tab");
    super::compact::focused(cx, Role::Button, "Keep later edits");
    keypress(cx, "enter");
    let active = store.display_appearance().unwrap();
    assert_eq!(active.revision(), 4);
    let saved = active.personalization().visuals;
    assert_eq!(saved.style, Style::Soft);
    assert_eq!(saved.corners, Corners::Inherit);
    assert_eq!(saved.density, Density::Compact);
    assert_eq!(store.appearance_history().unwrap()[0].source, ChangeSource::Undo);
    assert!(assert_window_tree(cx).find(Role::Button, "Undo Agent edit…").is_none());
}

#[gpui::test]
fn compact_history_wraps_the_time_offset_and_agent_source_and_follows_the_time_format(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = agent_edit(&root, true);
    let saved = paths.theme_store().appearance_history().unwrap();
    let at = saved[1].local_time.unwrap();
    let (updates, heard) = async_channel::bounded(1);
    cx.update(|cx| crowbar_ui::time_format::install((), heard, cx));
    let cx = open(paths, backends, cx);
    super::compact::resize(cx, 213., 300.);
    for (format, style) in [
        (TimeFormat::TwelveHour, "%b %-d, %Y · %-I:%M:%S %p %:z"),
        (TimeFormat::TwentyFourHour, "%b %-d, %Y · %H:%M:%S %:z"),
    ] {
        updates.force_send(format).unwrap();
        cx.run_until_parked();
        let report = assert_window_tree(cx);
        let meta = report
            .controls
            .iter()
            .find(|c| c.name.contains("Agent · Appearance"))
            .unwrap();
        let bounds = meta.bounds.unwrap();
        let scale = cx.update(|w, _| f64::from(w.scale_factor()));
        assert!(bounds.y1 - bounds.y0 > 24. * scale, "{bounds:?}");
        assert_eq!(meta.name, format!("{} · Agent · Appearance", at.format(style)));
    }
}

#[gpui::test]
fn the_pin_notice_appears_once_while_reviewing_an_agent_edit(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = agent_edit(&root, true);
    let cx = open(paths, backends, cx);
    super::compact::resize(cx, 1080., 800.);
    keypress(cx, "p");
    status(cx, "Pinned revision 2.");
    keypress(cx, "e");
    for (width, height) in [(1080., 800.), (320., 240.)] {
        super::compact::resize(cx, width, height);
        status(cx, "Undo Agent edit 2?");
        let count = assert_window_tree(cx)
            .controls
            .iter()
            .filter(|c| c.role == Role::Status && c.name == "Pinned revision 2.")
            .count();
        assert_eq!(count, 1, "width {width}");
    }
}

#[gpui::test]
fn compact_agent_review_shows_both_choices_and_replaces_only_the_named_edit(cx: &mut TestAppContext) {
    use crowbar_theme::style::{Corners, Density, Style};
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = agent_edit(&root, true);
    let store = paths.theme_store();
    let cx = open(paths, backends, cx);
    super::compact::resize(cx, 213., 133.);
    keypress(cx, "e");
    super::compact::focused(cx, Role::Button, "Cancel");
    for (action, explanation) in [
        ("Keep", "keep your later edits"),
        ("Replace", "including fields you changed later"),
    ] {
        super::compact::visible(cx, Role::Button, action);
        let id = assert_window_tree(cx).find(Role::Button, action).unwrap().id;
        let tree = capture_window_tree(cx).unwrap();
        let (_, button) = tree.nodes.iter().find(|(key, _)| *key == id).unwrap();
        assert!(
            button.description().is_some_and(|text| text.contains(explanation)),
            "{action}"
        );
    }
    keypress(cx, "pagedown");
    keypress(cx, "end");
    assert_eq!(store.display_appearance().unwrap().revision(), 3);
    click_control(cx, Role::Button, "Replace");
    let active = store.display_appearance().unwrap();
    assert_eq!(active.revision(), 4);
    let saved = active.personalization().visuals;
    assert_eq!(saved.style, Style::Crowbar);
    assert_eq!(saved.corners, Corners::Inherit);
    assert_eq!(saved.density, Density::Compact);
}

#[gpui::test]
fn a_stale_agent_review_never_undoes_a_more_recent_save(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let (paths, backends) = agent_edit(&root, false);
    let store = paths.theme_store();
    let cx = open(paths.clone(), backends, cx);
    keypress(cx, "e");
    status(cx, "Undo Agent edit 2?");
    assert!(
        assert_window_tree(cx)
            .find(Role::Button, "Replace later edits")
            .is_none()
    );
    keypress(cx, "tab");
    super::compact::focused(cx, Role::Button, "Undo edit");
    appearance::apply_theme(&paths, "nullkeel-light", None).unwrap();
    let active = store.display_appearance().unwrap();
    keypress(cx, "enter");
    assert_eq!(store.display_appearance().unwrap(), active);
    assert!(
        assert_window_tree(cx)
            .controls
            .iter()
            .any(|c| c.name.contains("The appearance changed"))
    );
}

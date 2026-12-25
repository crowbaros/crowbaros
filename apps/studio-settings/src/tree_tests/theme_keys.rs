// SPDX-License-Identifier: MIT

use super::add_harbor;
use super::compact::{focused, focused_control, resize, visible};
use super::tests::{apply_theme, click_control, fake_backends, focused_radio, keypress, notify};
use super::themes::{UNDO, chosen, open, personal, pictures, theme_on_desktop};
use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_ui::assert_window_tree;
use gpui::{Modifiers, Role, TestAppContext, VisualTestContext, point};
use std::fs;

fn tab_to(cx: &mut VisualTestContext, name: &str) {
    for _ in 0..30 {
        if focused_control(cx).1 == name {
            return;
        }
        keypress(cx, "tab");
    }
    panic!("Tab never reaches {name}");
}

fn keys_still_work(cx: &mut VisualTestContext, paths: &AppearancePaths) {
    let before = appearance::get(paths).unwrap().revision;
    keypress(cx, "tab");
    focused_control(cx);
    keypress(cx, "ctrl-z");
    assert_ne!(appearance::get(paths).unwrap().revision, before);
}

#[gpui::test]
fn a_press_anywhere_in_the_search_field_starts_a_search(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for number in 1..=60 {
        personal(&paths, &format!("Custom {number:03}"), &[]);
    }
    let (_, cx) = open(cx, &paths, backends);
    for (width, height) in [(980., 720.), (360., 560.)] {
        resize(cx, width, height);
        for (across, down) in [(0.5, 0.5), (0.02, 0.5), (0.5, 0.1), (0.5, 0.9)] {
            click_control(cx, Role::Tab, "Themes");
            let field = cx.debug_bounds("Theme search field").unwrap();
            let spot = field.origin + point(field.size.width * across, field.size.height * down);
            cx.simulate_click(spot, Modifiers::none());
            cx.run_until_parked();
            focused(cx, Role::TextInput, "Search themes");
            cx.simulate_input("nor");
            cx.run_until_parked();
            let tree = assert_window_tree(cx);
            assert!(tree.find(Role::RadioButton, "Theme: Nord").is_some(), "{spot:?}");
            assert!(
                tree.find(Role::RadioButton, "Theme: Nullkeel Dark").is_none(),
                "{spot:?}"
            );
            keypress(cx, "escape");
        }
    }
}

#[gpui::test]
fn tab_reaches_the_theme_in_use_from_both_sides_however_far_down_it_is(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for number in 1..=60 {
        personal(&paths, &format!("Custom {number:03}"), &[]);
    }
    apply_theme(&paths, "custom-060", None);
    let (_, cx) = open(cx, &paths, backends);
    for (width, height) in [(980., 720.), (360., 560.), (213., 133.)] {
        resize(cx, width, height);
        keypress(cx, "ctrl-f");
        keypress(cx, "tab");
        focused_radio(cx, "Theme: Custom 060");
        keypress(cx, "tab");
        keypress(cx, "shift-tab");
        focused_radio(cx, "Theme: Custom 060");
    }
}

#[gpui::test]
fn applying_the_edits_by_keyboard_leaves_the_keyboard_on_customize(cx: &mut TestAppContext) {
    use appearance::library::{ColorChange, open_theme, save_theme};
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    let mut theme = open_theme(&paths, "nullkeel-dark").unwrap();
    let value = crowbar_theme::color::Rgb::from_color(0xff8c42);
    let role = crowbar_theme::editing::Role::Accent;
    theme.change_color(ColorChange::Set { role, value }).unwrap();
    save_theme(&paths, &theme).unwrap();
    notify(cx, &view);
    tab_to(cx, "Apply edits");
    keypress(cx, "enter");
    assert!(!appearance::get(&paths).unwrap().theme_changed);
    focused(cx, Role::Button, "Customize");
    keys_still_work(cx, &paths);
}

#[gpui::test]
fn the_keyboard_stays_on_the_page_when_another_app_takes_its_wallpaper_away(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let evening = personal(&paths, "Evening", &pictures(&dir, 16));
    apply_theme(&paths, &evening.id, Some("evening-01.png"));
    let (view, cx) = open(cx, &paths, backends);
    click_control(cx, Role::RadioButton, "Wallpaper: evening-02.png");
    for _ in 0..6 {
        appearance::cycle_background_result(&paths).unwrap();
    }
    notify(cx, &view);
    let (role, name) = focused_control(cx);
    assert!(role == Role::RadioButton && name.starts_with("Wallpaper: "), "{name}");
    keys_still_work(cx, &paths);

    resize(cx, 1920., 1080.);
    tab_to(cx, "Show all 16 wallpapers");
    apply_theme(&paths, "nord", None);
    notify(cx, &view);
    let (role, name) = focused_control(cx);
    assert!(role == Role::RadioButton && name.starts_with("Wallpaper: "), "{name}");
    keys_still_work(cx, &paths);
}

#[gpui::test]
fn a_narrower_window_keeps_the_keyboard_in_the_wallpapers(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let evening = personal(&paths, "Evening", &pictures(&dir, 16));
    apply_theme(&paths, &evening.id, None);
    let (_, cx) = open(cx, &paths, backends);
    apply_theme(&paths, &evening.id, Some("evening-01.png"));
    for width in [360., 560., 760., 980.] {
        resize(cx, 1920., 1080.);
        click_control(cx, Role::RadioButton, "Wallpaper: evening-01.png");
        keypress(cx, "end");
        resize(cx, width, 560.);
        let (role, name) = focused_control(cx);
        assert!(role == Role::RadioButton && name.starts_with("Wallpaper: "), "{name}");
        visible(cx, role, &name);
    }
    click_control(cx, Role::RadioButton, "Wallpaper: evening-02.png");
    keys_still_work(cx, &paths);
}

#[gpui::test]
fn a_record_damaged_while_the_page_is_open_moves_the_keyboard_to_the_way_out(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    apply_theme(&paths, "nord", None);
    let (view, cx) = open(cx, &paths, backends);
    let record = paths.theme_store().active_path();
    for start in ["Theme: Nord", "Customize", "Search themes", UNDO] {
        apply_theme(&paths, "nullkeel-dark", None);
        apply_theme(&paths, "nord", None);
        notify(cx, &view);
        let healthy = fs::read(&record).unwrap();
        tab_to(cx, start);
        fs::write(&record, b"partial").unwrap();
        notify(cx, &view);
        focused(cx, Role::Button, "Reset appearance");
        keypress(cx, "tab");
        focused(cx, Role::Button, "Try again");
        fs::write(&record, healthy).unwrap();
        keypress(cx, "enter");
        focused(cx, Role::Tab, "Themes");
    }
}

#[gpui::test]
fn a_picture_picked_while_the_page_reloads_is_still_applied(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (view, cx) = open(cx, &paths, backends);
    let picture = pictures(&dir, 1).remove(0);
    let pick = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |this, cx| {
                use crate::pages::SettingsPage;
                assert!(this.pages.appearance.refresh(cx));
                this.pages.appearance.use_picture(picture.clone(), cx);
            });
        });
    };
    pick(cx);
    let closes = cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)));
    assert!(!closes, "the choice is still to be written");
    cx.run_until_parked();
    assert!(appearance::get(&paths).unwrap().wallpaper_pinned);
    assert!(chosen(&assert_window_tree(cx), "Wallpaper: Your picture"));

    let record = paths.theme_store().active_path();
    apply_theme(&paths, "nord", None);
    appearance::undo(&paths, None).unwrap();
    fs::write(&record, b"partial").unwrap();
    pick(cx);
    cx.run_until_parked();
    click_control(cx, Role::Button, "Reset appearance");
    assert!(!appearance::get(&paths).unwrap().wallpaper_pinned);
    assert_eq!(theme_on_desktop(&paths), "nullkeel-dark");
}

#[gpui::test]
fn a_theme_gone_from_the_library_shows_the_picture_the_desktop_keeps(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let harbor = add_harbor(&paths);
    apply_theme(&paths, &harbor.id, None);
    let folder = paths.theme_store().user_themes_dir().join(&harbor.id);
    fs::rename(folder, dir.path().join("elsewhere")).unwrap();
    let (_, cx) = open(cx, &paths, backends);
    let tree = assert_window_tree(cx);
    assert!(chosen(&tree, "Wallpaper: harbor-east.png"));
    let tiles = tree.controls.iter().filter(|item| item.name.starts_with("Wallpaper: "));
    assert_eq!(tiles.count(), 1);
}

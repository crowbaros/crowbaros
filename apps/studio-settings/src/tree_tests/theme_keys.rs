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

fn double_click(cx: &mut VisualTestContext, role: Role, name: &str) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let scale = cx.update(|window, _| window.scale_factor());
    let tree = assert_window_tree(cx);
    let position = tree.find(role, name).unwrap().center_logical(scale).unwrap();
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position,
            click_count,
            button: MouseButton::Left,
            ..Default::default()
        });
        cx.simulate_event(MouseUpEvent {
            position,
            click_count,
            button: MouseButton::Left,
            ..Default::default()
        });
    }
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
fn a_click_on_the_wallpaper_in_use_gives_up_a_picture_being_opened(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    apply_theme(&paths, "nullkeel-light", Some("hoarfrost.png"));
    let (view, cx) = open(cx, &paths, backends);
    let before = appearance::get(&paths).unwrap().revision;
    cx.update(|_, cx| view.update(cx, |this, _| this.pages.appearance.state.open_picture()));
    let tree = assert_window_tree(cx);
    assert!(tree.find(Role::Button, "Opening your picture").unwrap().disabled);
    click_control(cx, Role::RadioButton, "Wallpaper: Hoarfrost");
    assert!(
        !assert_window_tree(cx)
            .find(Role::Button, "Choose image…")
            .unwrap()
            .disabled
    );
    assert_eq!(appearance::get(&paths).unwrap().revision, before);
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

#[gpui::test]
fn the_keyboard_stays_on_its_theme_when_another_app_adds_or_removes_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    for name in ["Middle", "Yarrow", "Zebra"] {
        personal(&paths, name, &[]);
    }
    let (view, cx) = open(cx, &paths, backends);
    let start = |cx: &mut VisualTestContext| {
        keypress(cx, "ctrl-f");
        keypress(cx, "enter");
        keypress(cx, "end");
        focused(cx, Role::RadioButton, "Theme: Zebra");
    };
    start(cx);
    let before = paths.theme_store().list_themes().len();
    let first = personal(&paths, "Aardvark", &[]);
    assert_eq!(paths.theme_store().list_themes().len(), before + 1);
    notify(cx, &view);
    focused(cx, Role::RadioButton, "Theme: Zebra");
    appearance::library::delete_theme(&paths, &first.id, &first.version()).unwrap();
    notify(cx, &view);
    focused(cx, Role::RadioButton, "Theme: Zebra");
    keypress(cx, "left");
    focused(cx, Role::RadioButton, "Theme: Yarrow");
    let gone = paths.theme_store().get_theme("yarrow").unwrap();
    appearance::library::delete_theme(&paths, &gone.id, &gone.version()).unwrap();
    notify(cx, &view);
    focused(cx, Role::RadioButton, "Theme: Zebra");
    keypress(cx, "enter");
    assert_eq!(theme_on_desktop(&paths), "zebra");
}

#[gpui::test]
fn the_wallpaper_under_the_pointer_stays_there_when_it_is_chosen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let evening = personal(&paths, "Evening", &pictures(&dir, 13));
    apply_theme(&paths, &evening.id, Some("evening-12.png"));
    let (_, cx) = open(cx, &paths, backends);
    let strip = |cx: &mut VisualTestContext| -> Vec<_> {
        let tree = assert_window_tree(cx);
        let tiles = tree.controls.iter().filter(|item| item.name.starts_with("Wallpaper: "));
        tiles
            .map(|item| (item.name.clone(), item.bounds.unwrap().x0 as i64))
            .collect()
    };
    let before = strip(cx);
    assert!(before.len() > 2 && before.len() < 13);
    assert_eq!(before.last().unwrap().0, "Wallpaper: evening-12.png");
    for index in [0, 1, before.len() - 1, 0] {
        click_control(cx, Role::RadioButton, &before[index].0);
        assert!(chosen(&assert_window_tree(cx), &before[index].0));
        assert_eq!(strip(cx), before);
    }
    click_control(cx, Role::Button, "Show all 13 wallpapers");
    click_control(cx, Role::RadioButton, "Wallpaper: evening-01.png");
    click_control(cx, Role::Button, "Show fewer wallpapers");
    assert_eq!(strip(cx)[0].0, "Wallpaper: evening-01.png");
}

#[gpui::test]
fn a_double_click_is_one_choice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let evening = personal(&paths, "Evening", &pictures(&dir, 13));
    apply_theme(&paths, &evening.id, Some("evening-01.png"));
    let (shown, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &shown, 1, 1, &[42; 4]).unwrap();
    let (_, cx) = open(cx, &paths, backends);
    for name in ["Wallpaper: evening-02.png", "Theme: Nullkeel Light"] {
        let before = appearance::get(&paths).unwrap().revision;
        double_click(cx, Role::RadioButton, name);
        assert!(chosen(&assert_window_tree(cx), name));
        assert_eq!(appearance::get(&paths).unwrap().revision, before + 1);
    }
    double_click(cx, Role::Button, UNDO);
    assert_eq!(theme_on_desktop(&paths), evening.id);
}

#[gpui::test]
fn up_and_down_move_by_row_through_the_open_wallpapers(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let evening = personal(&paths, "Evening", &pictures(&dir, 16));
    apply_theme(&paths, &evening.id, Some("evening-01.png"));
    let (_, cx) = open(cx, &paths, backends);
    for (width, height) in [(1200., 760.), (360., 560.)] {
        resize(cx, width, height);
        click_control(cx, Role::Button, "Show all 16 wallpapers");
        let tree = assert_window_tree(cx);
        let place = |index: usize| {
            let name = format!("Wallpaper: evening-{index:02}.png");
            tree.find(Role::RadioButton, &name).unwrap().bounds.unwrap()
        };
        let room = (1..=16)
            .filter(|&index| (place(index).y0 - place(1).y0).abs() < 1.)
            .count();
        assert!((2..16).contains(&room), "{room}");
        click_control(cx, Role::RadioButton, "Wallpaper: evening-02.png");
        let name = |index: usize| format!("Wallpaper: evening-{index:02}.png");
        let mut at = 2;
        while (at - 1) / room < 15 / room {
            keypress(cx, "down");
            at = (at + room).min(16);
            focused(cx, Role::RadioButton, &name(at));
            visible(cx, Role::RadioButton, &name(at));
        }
        keypress(cx, "down");
        focused_radio(cx, "Theme: Evening");
        keypress(cx, "ctrl-f");
        keypress(cx, "enter");
        while focused_control(cx).1.starts_with("Theme: ") {
            keypress(cx, "up");
        }
        focused(cx, Role::RadioButton, &name(2));
        click_control(cx, Role::RadioButton, &name(1 + room));
        keypress(cx, "up");
        focused(cx, Role::RadioButton, &name(1));
        keypress(cx, "up");
        focused(cx, Role::RadioButton, &name(1));
        click_control(cx, Role::Button, "Show fewer wallpapers");
    }
}

#[gpui::test]
fn enter_right_behind_the_last_letter_applies_what_was_typed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, backends) = fake_backends(&dir);
    let (_, cx) = open(cx, &paths, backends);
    keypress(cx, "ctrl-f");
    cx.update(|window, cx| {
        for key in ["w", "a", "r", "m", "enter"] {
            window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(theme_on_desktop(&paths), "warm-paper");
}

#[gpui::test]
fn a_screen_reader_hears_what_the_wallpapers_and_themes_show(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, mut backends) = fake_backends(&dir);
    backends.draw_pictures = true;
    cx.executor().allow_parking();
    let single = personal(&paths, "Single", &pictures(&dir, 1));
    let harbor = add_harbor(&paths);
    let damaged = paths
        .theme_store()
        .resolve_background_path(&harbor, Some("harbor-west.png"))
        .unwrap();
    fs::write(damaged, b"damaged").unwrap();
    apply_theme(&paths, &harbor.id, Some("harbor-east.png"));
    let (shown, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &shown, 1, 1, &[42; 4]).unwrap();
    let (_, cx) = open(cx, &paths, backends);
    resize(cx, 1920., 1080.);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let tree = loop {
        let tree = crowbar_ui::capture_window_tree(cx).unwrap();
        let unavailable = |(_, node): &(_, gpui::accesskit::Node)| node.description() == Some("Unavailable");
        if tree.nodes.iter().any(unavailable) || std::time::Instant::now() > deadline {
            break tree;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let node = |name: &str| {
        let found = tree.nodes.iter().find(|(_, node)| node.label() == Some(name));
        &found.unwrap_or_else(|| panic!("{name}")).1
    };
    let said = |name: &str| node(name).description().unwrap_or_default().to_owned();
    assert!(said(&format!("Theme: {}", single.name)).ends_with(" · 1 wallpaper"));
    assert!(said("Theme: Harbor").ends_with(" · 2 wallpapers"));
    assert_eq!(said("Wallpaper: Your picture"), "Kept across themes");
    assert_eq!(said("Wallpaper: harbor-east.png"), "");
    assert_eq!(said("Wallpaper: harbor-west.png"), "Unavailable");
    for (index, name) in ["Your picture", "harbor-east.png", "harbor-west.png"]
        .iter()
        .enumerate()
    {
        let node = node(&format!("Wallpaper: {name}"));
        assert_eq!((node.position_in_set(), node.size_of_set()), (Some(index + 1), Some(3)));
    }
}

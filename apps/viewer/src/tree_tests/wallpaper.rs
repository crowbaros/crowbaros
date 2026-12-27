// SPDX-License-Identifier: MIT
use super::*;
use crowbar_actions::appearance::AppearancePaths;
use crowbar_theme::{store::SavedAppearance, wallpaper::decode};
use crowbar_ui::TreeReport;
use std::time::Instant;

const PIN_DESKTOP: &str = "Pin as wallpaper";
const PIN_LOCK: &str = "Pin as lock screen";
const FOLLOW_THEME: &str = "Follow theme wallpaper";
const FOLLOW_DESKTOP: &str = "Follow desktop wallpaper";

#[track_caller]
fn wait(win: &mut VisualTestContext, ready: impl Fn(&TreeReport) -> bool) -> TreeReport {
    let deadline = Instant::now() + media_view::tests::SOON;
    loop {
        let tree = assert_window_tree(win);
        if ready(&tree) {
            return tree;
        }
        let names = || tree.controls.iter().map(|control| &control.name).collect::<Vec<_>>();
        assert!(Instant::now() < deadline, "still waiting: {:?}", names());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn offers(tree: &TreeReport, name: &str) -> bool {
    tree.find(Role::Button, name).is_some_and(|button| !button.disabled)
}

fn saved() -> SavedAppearance {
    AppearancePaths::for_user()
        .unwrap()
        .theme_store()
        .display_appearance()
        .unwrap()
}

fn pixels(lock: bool) -> Option<((u32, u32), Vec<u8>)> {
    let store = AppearancePaths::for_user().unwrap().theme_store();
    let saved = saved();
    let bytes = if lock {
        saved.lock_wallpaper_bytes(&store)
    } else {
        saved.wallpaper_bytes(&store)
    };
    let bytes = bytes.unwrap()?;
    let (info, rgba) = decode(&bytes).unwrap();
    Some(((info.width, info.height), rgba.to_vec()))
}

#[gpui::test]
fn image_tools_pin_and_release_the_lock_screen_apart_from_the_desktop(cx: &mut TestAppContext) {
    if !media_view::tests::in_player_session() {
        return;
    }
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("photo.png");
    let mut picture = image::RgbaImage::from_pixel(3, 2, image::Rgba([20, 90, 160, 255]));
    picture.put_pixel(0, 0, image::Rgba([240, 30, 10, 255]));
    picture.save(&file).unwrap();
    let (view, win) = window(cx, Some(file));
    win.simulate_resize(size(px(720.), px(560.)));
    win.simulate_keystrokes("i r");
    let tools = wait(win, |tree| offers(tree, PIN_LOCK));
    let (desktop, lock) = (
        tools.assert_visible(Role::Button, PIN_DESKTOP),
        tools.assert_visible(Role::Button, PIN_LOCK),
    );
    assert!(desktop.bounds.is_some() && lock.bounds.is_some());
    for name in [FOLLOW_THEME, FOLLOW_DESKTOP] {
        assert!(tools.find(Role::Button, name).is_none(), "{name}");
    }

    lock.click(win);
    let pinned = wait(win, |tree| offers(tree, FOLLOW_DESKTOP));
    pinned.assert_visible(Role::Status, "Pinned to the lock screen.");
    let toast = |win: &VisualTestContext| view.read_with(win, |view, _| view.hud.text().map(str::to_owned));
    assert_eq!(toast(win).as_deref(), Some("Pinned to the lock screen."));
    pinned.assert_visible(Role::Group, "Lock screen");
    assert!(pinned.find(Role::Button, FOLLOW_THEME).is_none());
    let turned = image::imageops::rotate90(&picture);
    assert_eq!(pixels(true), Some((turned.dimensions(), turned.into_raw())));
    assert_eq!(pixels(false), None);

    let stale = view.read_with(win, |view, _| view.wallpaper_source);
    win.simulate_keystrokes("r");
    wait(win, |tree| offers(tree, PIN_DESKTOP));
    win.simulate_keystrokes("ctrl-shift-w");
    let both = wait(win, |tree| offers(tree, FOLLOW_THEME));
    both.assert_visible(Role::Group, "Desktop");
    both.assert_visible(Role::Button, FOLLOW_DESKTOP);
    let newest = saved();
    view.update(win, |view, _| view.wallpaper_source = stale);
    win.simulate_keystrokes("ctrl-alt-k");
    let refused = "The appearance changed. Review the wallpaper and try again.";
    wait(win, |tree| tree.find(Role::Status, refused).is_some());
    assert_eq!(toast(win).as_deref(), Some(refused), "the narrow footer cuts it short");
    win.executor().advance_clock(quiet::HUD_DURATION);
    win.run_until_parked();
    assert_eq!(toast(win).as_deref(), Some(refused), "there is time to read it");
    win.executor().advance_clock(quiet::reading_time(refused));
    win.run_until_parked();
    assert_eq!(toast(win), None);
    assert_window_tree(win).assert_visible(Role::Status, refused);
    assert_eq!(saved(), newest);
    view.update(win, |view, _| view.wallpaper_source = Some(newest.wallpaper_status()));

    win.simulate_keystrokes("ctrl-alt-k");
    let followed = wait(win, |tree| {
        offers(tree, FOLLOW_THEME) && tree.find(Role::Button, FOLLOW_DESKTOP).is_none()
    });
    followed.assert_visible(Role::Status, "Following desktop wallpaper.");
    assert!(pixels(true).is_none() && pixels(false).is_some());
    win.simulate_keystrokes("ctrl-shift-k");
    wait(win, |tree| offers(tree, FOLLOW_DESKTOP))
        .assert_visible(Role::Button, FOLLOW_DESKTOP)
        .click(win);
    wait(win, |tree| tree.find(Role::Button, FOLLOW_DESKTOP).is_none());
}

#[gpui::test]
fn frame_tools_pin_the_frame_on_show_as_the_lock_screen(cx: &mut TestAppContext) {
    if !media_view::tests::in_player_session() {
        return;
    }
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let video = media::tests::fixture(dir.path(), "mp4");
    let (view, win) = window(cx, Some(video));
    win.simulate_resize(size(px(1180.), px(1280.)));
    wait(win, |tree| tree.find(Role::Slider, "Playback position").is_some())
        .assert_visible(Role::Button, "Media tools")
        .click(win);
    wait(win, |tree| offers(tree, PIN_LOCK))
        .assert_visible(Role::Button, PIN_LOCK)
        .click(win);
    let pinned = wait(win, |tree| offers(tree, FOLLOW_DESKTOP));
    pinned.assert_visible(Role::Status, "Pinned to the lock screen.");
    let red = pixels(true).unwrap().1;
    assert!(red[0] > 200 && red[2] < 60, "{:?}", &red[..4]);
    assert_eq!(pixels(false), None);

    pinned
        .assert_visible(Role::Button, "Chapter 2 · 0:00:01 · Blue")
        .click(win);
    wait(win, |tree| {
        let position = tree.find(Role::Slider, "Playback position");
        position.is_some_and(|slider| slider.numeric_value == Some(1000.))
    });
    let first = saved().revision();
    win.simulate_keystrokes("ctrl-shift-k");
    let deadline = Instant::now() + media_view::tests::SOON;
    while view.read_with(win, |view, _| view.wallpaper_source.unwrap().revision) == first {
        assert!(Instant::now() < deadline);
        wait(win, |_| true);
    }
    let blue = pixels(true).unwrap().1;
    assert!(blue[2] > 200 && blue[0] < 60, "{:?}", &blue[..4]);
    wait(win, |tree| offers(tree, FOLLOW_DESKTOP))
        .assert_visible(Role::Button, FOLLOW_DESKTOP)
        .click(win);
    let followed = wait(win, |tree| tree.find(Role::Button, FOLLOW_DESKTOP).is_none());
    followed.assert_visible(Role::Status, "Following desktop wallpaper.");
    assert_eq!(pixels(true), None);
}

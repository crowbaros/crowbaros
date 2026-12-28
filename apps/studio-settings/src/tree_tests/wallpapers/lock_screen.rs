// SPDX-License-Identifier: MIT

use super::*;
use crate::tree_tests::{
    compact::{focused_control, wheel},
    tests::FakeSettingsBridge,
};
use crowbar_actions::{
    appearance::{AppearanceChange, LockScreenAppearance, LockWallpaperChange, WallpaperChange},
    fulcrum::FulcrumError,
};
use crowbar_protocol::settings::{ControlRequest, LOCK_SCREEN_TAB};
use crowbar_theme::{
    lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreenLayout},
    wallpaper::{Adjustments, Dim, Plain, SetupEdits},
};
use gpui::{Bounds, Pixels};

const FOLLOW: &str = "Follow desktop wallpaper";
const HIDE_CLOCK: &str = "Hide clock with card";
const UNDO: &str = "Undo the last change";
const LAYOUTS: [&str; 4] = ["Centered", "Left", "Split", "Minimal"];

fn open(cx: &mut TestAppContext) -> (Account, Entity<Settings>, &mut VisualTestContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    click_control(cx, Role::Tab, "Lock Screen");
    (account, view, cx)
}

impl Account {
    fn locks_with(&self) -> LockScreenAppearance {
        self.shows().lock_screen
    }
}

fn on(cx: &mut VisualTestContext, role: Role, name: &str) -> bool {
    let tree = assert_window_tree(cx);
    let control = tree.find(role, name).unwrap_or_else(|| panic!("{name}"));
    control.toggled == Some(Toggled::True)
}

fn tab_to(cx: &mut VisualTestContext, role: Role, name: &str) {
    for _ in 0..12 {
        if focused_control(cx) == (role, name.into()) {
            break;
        }
        keypress(cx, "tab");
    }
    focused(cx, role, name);
}

fn preview(cx: &mut VisualTestContext) -> String {
    let tree = assert_window_tree(cx);
    let picture = tree.controls.iter().find(|control| control.role == Role::Image);
    picture.unwrap().name.clone()
}

fn part(cx: &mut VisualTestContext, name: &'static str) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(name)
}

fn elsewhere(account: &Account, cx: &mut VisualTestContext, view: &Entity<Settings>, change: &AppearanceChange) {
    appearance::apply(&account.paths, change).unwrap();
    crate::tree_tests::tests::notify(cx, view);
}

#[gpui::test]
fn the_tabs_share_one_gallery_and_only_what_a_click_applies_to_differs(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, paths| {
        add_harbor(paths);
    });
    assert!(on(cx, Role::RadioButton, "Wallpaper: Signal Feather"));
    keypress(cx, "ctrl-f");
    cx.simulate_input("harbor");
    cx.run_until_parked();
    resize(cx, 1200., 420.);
    wheel(cx, -4.);
    let scrolled = cx.read(|cx| view.read(cx).content().offset());
    assert!(scrolled.y < px(0.));
    click_control(cx, Role::Tab, "Lock Screen");
    focused(cx, Role::Tab, "Lock Screen");
    assert_eq!(cx.read(|cx| view.read(cx).content().offset()), scrolled);
    resize(cx, 1200., 900.);
    assert!(card(cx, "Harbor West").is_some() && card(cx, "Signal Feather").is_none());
    click_control(cx, Role::RadioButton, "Wallpaper: Harbor West");
    keypress(cx, "escape");
    assert!(on(cx, Role::RadioButton, "Wallpaper: Harbor West"));
    assert!(!on(cx, Role::RadioButton, "Wallpaper: Signal Feather"));
    focused(cx, Role::RadioButton, "Wallpaper: Harbor West");
    wheel(cx, 40.);
    visible(cx, Role::Heading, "Lock screen wallpaper: Harbor West");
    click_control(cx, Role::Tab, "Lock Screen");
    keypress(cx, "left");
    focused(cx, Role::Tab, "Desktop");
    assert!(on(cx, Role::RadioButton, "Wallpaper: Signal Feather"));
    assert!(!on(cx, Role::RadioButton, "Wallpaper: Harbor West"));
    keypress(cx, "right");
    focused(cx, Role::Tab, "Lock Screen");
    keypress(cx, "tab");
    focused(cx, Role::Button, UNDO);
    let shown = account.shows();
    assert_eq!(
        shown.wallpaper_choice.as_deref(),
        Some("nullkeel-dark/signal-feather.png")
    );
    assert_eq!(
        shown.lock_screen.wallpaper_choice.as_deref(),
        Some("harbor/harbor-west.png")
    );
}

#[gpui::test]
fn each_layout_is_saved_at_once_shown_in_the_preview_and_undone(cx: &mut TestAppContext) {
    let (account, _, cx) = open(cx);
    assert!(on(cx, Role::RadioButton, "Centered"));
    click_control(cx, Role::RadioButton, "Split");
    assert_eq!(account.locks_with().layout, LockScreenLayout::Split);
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Minimal");
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Centered");
    assert_eq!(account.locks_with().layout, LockScreenLayout::Centered);
    for (name, layout) in LAYOUTS.into_iter().zip(LockScreenLayout::ALL) {
        click_control(cx, Role::RadioButton, name);
        assert_eq!(account.locks_with().layout, layout);
        assert!(on(cx, Role::RadioButton, name));
        assert_eq!(preview(cx), format!("Lock screen preview: {name} · Signal Feather"));
        let [whole, time, card] =
            ["Lock screen preview", "Lock time", "Sign-in card"].map(|name| part(cx, name).unwrap());
        for piece in [time, card] {
            assert!(piece.left() >= whole.left() && piece.right() <= whole.right(), "{name}");
            assert!(piece.top() >= whole.top() && piece.bottom() <= whole.bottom(), "{name}");
        }
        let middle = |piece: Bounds<Pixels>| f32::from(piece.center().x - whole.center().x).abs() < 1.;
        let (clock, controls) = match layout {
            LockScreenLayout::Centered | LockScreenLayout::Minimal => (middle(time), middle(card)),
            LockScreenLayout::Left => (time.right() < whole.center().x, card.right() < whole.center().x),
            LockScreenLayout::Split => (time.right() < whole.center().x, card.left() > whole.center().x),
        };
        assert!(clock && controls, "{name}: {time:?} {card:?}");
        assert_eq!(part(cx, "Sign-in avatar").is_some(), name != "Minimal");
        assert!(part(cx, "Lock logo").is_none());
    }
    keypress(cx, "ctrl-z");
    assert_eq!(account.locks_with().layout, LockScreenLayout::Split);
    assert!(on(cx, Role::RadioButton, "Split"));
    click_control(cx, Role::Button, UNDO);
    assert_eq!(account.locks_with().layout, LockScreenLayout::Minimal);
}

#[gpui::test]
fn hiding_and_showing_the_card_are_independent_of_the_layout_and_wallpaper(cx: &mut TestAppContext) {
    let (account, _, cx) = open(cx);
    let before = account.locks_with();
    assert!(on(cx, Role::RadioButton, "30 sec"));
    assert!(on(cx, Role::RadioButton, "Both"));
    click_control(cx, Role::RadioButton, "30 sec");
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "1 min");
    click_control(cx, Role::RadioButton, "Keyboard");
    keypress(cx, "right");
    focused(cx, Role::RadioButton, "Mouse");
    let hidden = LockScreenAppearance {
        card_timeout: CardTimeout::Minute,
        card_reveal: CardReveal::Mouse,
        ..before.clone()
    };
    assert_eq!(account.locks_with(), hidden);
    click_control(cx, Role::RadioButton, "Never");
    assert_eq!(account.locks_with().card_reveal, CardReveal::Mouse);
    keypress(cx, "ctrl-z");
    assert_eq!(account.locks_with(), hidden);
    click_control(cx, Role::Tab, "Desktop");
    assert!(assert_window_tree(cx).find(Role::RadioButton, "Mouse").is_none());
    click_control(cx, Role::Tab, "Lock Screen");
    assert!(on(cx, Role::RadioButton, "Mouse"));
    assert!(on(cx, Role::RadioButton, "1 min"));
}

#[gpui::test]
fn hiding_the_clock_stays_a_separate_choice_and_the_preview_keeps_the_whole_layout(cx: &mut TestAppContext) {
    let (account, _, cx) = open(cx);
    assert!(!on(cx, Role::Switch, HIDE_CLOCK));
    for follows in [true, false] {
        if !follows {
            click_control(cx, Role::Switch, FOLLOW);
        }
        let before = account.locks_with();
        assert_eq!(before.follows_desktop, follows);
        click_control(cx, Role::Switch, HIDE_CLOCK);
        focused(cx, Role::Switch, HIDE_CLOCK);
        assert!(on(cx, Role::Switch, HIDE_CLOCK));
        let hidden = LockScreenAppearance {
            hide_clock: true,
            ..before.clone()
        };
        assert_eq!(account.locks_with(), hidden);
        assert!(part(cx, "Lock time").is_some());
        assert!(part(cx, "Sign-in card").is_some());
        keypress(cx, "ctrl-z");
        assert_eq!(account.locks_with(), before);
        assert!(!on(cx, Role::Switch, HIDE_CLOCK));
        keypress(cx, "space");
        assert_eq!(account.locks_with(), hidden);
        keypress(cx, "space");
        assert_eq!(account.locks_with(), before);
    }
    click_control(cx, Role::Tab, "Desktop");
    assert!(assert_window_tree(cx).find(Role::Switch, HIDE_CLOCK).is_none());
}

#[gpui::test]
fn changing_what_shows_the_card_keeps_the_gallery_in_place(cx: &mut TestAppContext) {
    let (_account, _, cx) = open(cx);
    let first_row = |cx: &mut VisualTestContext| {
        assert_window_tree(cx)
            .find(Role::RadioButton, "Wallpaper: Solid")
            .unwrap()
            .bounds
            .unwrap()
            .y0
    };
    let top = first_row(cx);
    for name in ["Mouse", "Keyboard", "Both"] {
        click_control(cx, Role::RadioButton, name);
        assert!(on(cx, Role::RadioButton, name));
        assert_eq!(first_row(cx), top, "{name}");
        visible(
            cx,
            Role::Status,
            "Enter always brings the card back. Type after it appears.",
        );
    }
}

#[gpui::test]
fn dimming_the_clock_previews_at_once_and_saves_once_with_either_wallpaper(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    let preview_dim = |cx: &VisualTestContext| {
        cx.read(|cx| {
            view.read(cx)
                .pages
                .wallpapers
                .drawn_lock_screen()
                .unwrap()
                .clock_dim
                .percent()
        })
    };
    for follows in [true, false] {
        if !follows {
            click_control(cx, Role::Switch, FOLLOW);
            click_control(cx, Role::RadioButton, "1 min");
        }
        let before = account.shows();
        assert_eq!(before.lock_screen.follows_desktop, follows);
        click_control(cx, Role::Tab, "Lock Screen");
        tab_to(cx, Role::Slider, "Dim clock");
        keypress(cx, "end");
        assert_eq!(preview_dim(cx), ClockDim::MAX);
        keypress(cx, "left");
        assert_eq!(preview_dim(cx), ClockDim::MAX - 5);
        assert_eq!(account.shows(), before);
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        let saved = account.shows();
        assert_eq!(saved.revision, before.revision + 1);
        assert_eq!(saved.wallpaper_adjustments, before.wallpaper_adjustments);
        let wanted = LockScreenAppearance {
            clock_dim: ClockDim::new(ClockDim::MAX - 5).unwrap(),
            ..before.lock_screen.clone()
        };
        assert_eq!(saved.lock_screen, wanted);
        keypress(cx, "ctrl-z");
        assert_eq!(account.locks_with(), before.lock_screen);
        assert_eq!(preview_dim(cx), 0);
    }
}

#[gpui::test]
fn a_drag_of_the_clock_slider_leaves_the_wallpaper_dim_alone(cx: &mut TestAppContext) {
    let (account, _, cx) = open(cx);
    click_control(cx, Role::Switch, FOLLOW);
    let before = account.shows();
    let tree = assert_window_tree(cx);
    let slider = tree.find(Role::Slider, "Dim clock").unwrap();
    let scale = cx.update(|window, _| window.scale_factor());
    let start = slider.center_logical(scale).unwrap();
    let end = point(start.x + px(200.), start.y);
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(account.shows(), before);
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    let saved = account.shows();
    assert_eq!(saved.revision, before.revision + 1);
    assert_eq!(saved.lock_screen.clock_dim.percent(), ClockDim::MAX);
    assert_eq!(
        saved.lock_screen.wallpaper_adjustments,
        before.lock_screen.wallpaper_adjustments
    );
}

#[gpui::test]
fn turning_follow_off_changes_nothing_on_show_and_the_desktop_goes_its_own_way(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    elsewhere(
        &account,
        cx,
        &view,
        &AppearanceChange {
            wallpaper: Some(WallpaperChange::Picture("harbor/harbor-east.png".parse().unwrap())),
            setup: SetupEdits {
                dim: Dim::new(30),
                tint: Some(true),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(on(cx, Role::Switch, FOLLOW));
    assert_eq!(preview(cx), "Lock screen preview: Centered · Harbor East");
    click_control(cx, Role::Switch, FOLLOW);
    let own = account.locks_with();
    assert!(!own.follows_desktop && !on(cx, Role::Switch, FOLLOW));
    assert_eq!(own.wallpaper_choice.as_deref(), Some("harbor/harbor-east.png"));
    assert_eq!(own.wallpaper_adjustments, account.shows().wallpaper_adjustments);
    assert_eq!(preview(cx), "Lock screen preview: Centered · Harbor East");
    apply_theme(&account.paths, "nord", None);
    crate::tree_tests::tests::notify(cx, &view);
    assert_eq!(account.locks_with(), own);
    assert_eq!(preview(cx), "Lock screen preview: Centered · Harbor East");
    keypress(cx, "space");
    assert!(account.locks_with().follows_desktop && on(cx, Role::Switch, FOLLOW));
    assert_ne!(preview(cx), "Lock screen preview: Centered · Harbor East");
    keypress(cx, "ctrl-z");
    assert_eq!(account.locks_with().wallpaper_choice, own.wallpaper_choice);
}

#[gpui::test]
fn a_click_in_the_gallery_gives_the_lock_screen_its_own_wallpaper_in_one_step(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    let before = account.shows();
    for name in ["Signal Feather", "Harbor East"] {
        click_control(cx, Role::RadioButton, &format!("Wallpaper: {name}"));
        assert!(!account.locks_with().follows_desktop, "{name}");
        assert!(on(cx, Role::RadioButton, &format!("Wallpaper: {name}")));
        assert!(!on(cx, Role::Switch, FOLLOW));
        assert_eq!(account.shows().wallpaper_choice, before.wallpaper_choice);
        keypress(cx, "ctrl-z");
        assert!(
            account.locks_with().follows_desktop && on(cx, Role::Switch, FOLLOW),
            "{name}"
        );
    }
    click_control(cx, Role::RadioButton, "Wallpaper: Gradient");
    let gradient = account.locks_with().wallpaper_choice;
    assert_eq!(gradient.as_deref(), Some("@gradient"));
    visible(cx, Role::Heading, "Lock screen wallpaper: Gradient");
    assert!(assert_window_tree(cx).find(Role::RadioButton, "Fill").unwrap().disabled);
    let ground = |account: &Account| {
        let (saved, _) = appearance::load_for_edit(&account.paths).unwrap();
        saved
            .choice()
            .lock_wallpaper()
            .unwrap()
            .setup
            .plain
            .unwrap()
            .kept
            .unwrap()
    };
    let kept = ground(&account);
    apply_theme(&account.paths, "nullkeel-light", None);
    crate::tree_tests::tests::notify(cx, &view);
    assert_eq!(ground(&account), kept);
    assert!(
        !on(cx, Role::RadioButton, "Wallpaper: Gradient"),
        "the card has the colors of the new theme"
    );
    click_control(cx, Role::RadioButton, "Wallpaper: Gradient");
    assert_ne!(ground(&account), kept);
    assert!(on(cx, Role::RadioButton, "Wallpaper: Gradient"));
}

#[gpui::test]
fn both_tabs_mark_the_same_plain_wallpaper_while_the_lock_screen_follows(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    let gradient = AppearanceChange {
        wallpaper: Some(WallpaperChange::Plain(Plain::Gradient)),
        setup: SetupEdits {
            keep: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    elsewhere(&account, cx, &view, &gradient);
    apply_theme(&account.paths, "nullkeel-light", None);
    crate::tree_tests::tests::notify(cx, &view);
    assert!(account.locks_with().follows_desktop);
    visible(cx, Role::Heading, "Lock screen wallpaper: Gradient");
    for tab in ["Lock Screen", "Desktop"] {
        click_control(cx, Role::Tab, tab);
        assert!(on(cx, Role::RadioButton, "Wallpaper: Gradient"), "{tab}");
    }
}

#[gpui::test]
fn fit_dim_and_tint_show_the_desktops_until_the_lock_screen_has_its_own(cx: &mut TestAppContext) {
    let (account, _, cx) = open(cx);
    click_control(cx, Role::Tab, "Desktop");
    click_control(cx, Role::RadioButton, "Center");
    click_control(cx, Role::Tab, "Lock Screen");
    let tree = assert_window_tree(cx);
    for (role, name) in [
        (Role::RadioButton, "Center"),
        (Role::Slider, "Dim"),
        (Role::Switch, "Tint to theme"),
    ] {
        assert!(tree.find(role, name).unwrap().disabled, "{name}");
    }
    let before = account.shows();
    click_control(cx, Role::RadioButton, "Fill");
    click_control(cx, Role::Switch, "Tint to theme");
    click_control(cx, Role::Slider, "Dim");
    keypress(cx, "right");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(account.shows(), before);
    assert!(on(cx, Role::RadioButton, "Center"));

    click_control(cx, Role::RadioButton, "Wallpaper: Harbor East");
    assert_eq!(account.locks_with().wallpaper_adjustments.fit, Fit::Center);
    click_control(cx, Role::RadioButton, "Fit");
    click_control(cx, Role::Switch, "Tint to theme");
    let revision = account.shows().revision;
    click_control(cx, Role::Tab, "Lock Screen");
    tab_to(cx, Role::Slider, "Dim");
    for _ in 0..3 {
        keypress(cx, "right");
    }
    assert_eq!(account.shows().revision, revision, "steps settle before they are saved");
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    let wanted = Adjustments {
        fit: Fit::Fit,
        dim: Dim::new(15).unwrap(),
        tint: true,
    };
    let shown = account.shows();
    assert_eq!(shown.lock_screen.wallpaper_adjustments, wanted);
    assert_eq!(shown.revision, revision + 1);
    assert_eq!(shown.wallpaper_adjustments, before.wallpaper_adjustments);
    keypress(cx, "ctrl-z");
    assert_eq!(account.locks_with().wallpaper_adjustments.dim, Dim::new(0).unwrap());

    keypress(cx, "right");
    click_control(cx, Role::Tab, "Desktop");
    let slider = assert_window_tree(cx).find(Role::Slider, "Dim").unwrap().value.clone();
    assert_eq!(slider.as_deref(), Some("0%"));
    assert_eq!(account.locks_with().wallpaper_adjustments.dim, Dim::new(5).unwrap());
}

#[gpui::test]
fn a_refused_picture_and_a_change_from_elsewhere_leave_the_lock_screen_as_it_is_saved(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    let folder = account.paths.theme_store().user_themes_dir().join("harbor/backgrounds");
    fs::write(folder.join("harbor-east.png"), b"broken").unwrap();
    click_control(cx, Role::RadioButton, "Wallpaper: Harbor East");
    assert!(told(cx, Role::Status, "The lock screen wallpaper was not applied."));
    assert!(on(cx, Role::Switch, FOLLOW) && account.locks_with().follows_desktop);
    elsewhere(
        &account,
        cx,
        &view,
        &AppearanceChange {
            lock_wallpaper: Some(LockWallpaperChange::Picture("harbor/harbor-west.png".parse().unwrap())),
            preferences: PreferenceEdits {
                lock_layout: Some(LockScreenLayout::Left),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert_eq!(preview(cx), "Lock screen preview: Left · Harbor West");
    assert!(on(cx, Role::RadioButton, "Left") && !on(cx, Role::Switch, FOLLOW));
}

#[gpui::test]
async fn the_preview_has_the_picture_of_the_lock_screen_and_the_desktops_once_that_is_damaged(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open_drawn(cx, true, |dir, paths| {
        add_harbor(paths);
        *paths = paths.clone().with_cache_dir(dir.path().join("cache"));
        let change = AppearanceChange {
            wallpaper: Some(WallpaperChange::Plain(crowbar_theme::wallpaper::Plain::Gradient)),
            lock_wallpaper: Some(LockWallpaperChange::Picture("harbor/harbor-east.png".parse().unwrap())),
            ..Default::default()
        };
        appearance::apply(paths, &change).unwrap();
    });
    click_control(cx, Role::Tab, "Lock Screen");
    let shows = |settings: &Settings, picture: bool| {
        let drawn = settings
            .pages
            .wallpapers
            .drawn_lock_screen()
            .map(|face| &face.wallpaper);
        drawn.is_some_and(|drawn| drawn.image.is_some() == picture && drawn.ground.is_none() == picture)
    };
    cx.condition(&view, |this, _| shows(this, true)).await;
    let store = account.paths.theme_store();
    let (saved, _) = appearance::load_for_edit(&account.paths).unwrap();
    let file = saved.choice().lock_wallpaper_file(&store).unwrap();
    let whole = fs::read(&file).unwrap();
    let mut one_pixel_off = whole.clone();
    *one_pixel_off.last_mut().unwrap() ^= 1;
    for damaged in [&b"damaged"[..], &one_pixel_off] {
        for (bytes, picture) in [(damaged, false), (&whole, true)] {
            fs::write(&file, bytes).unwrap();
            keypress(cx, "f5");
            cx.condition(&view, |this, _| shows(this, picture)).await;
        }
    }
}

fn frames_until_the_preview_settles(
    cx: &mut VisualTestContext,
    view: &Entity<Settings>,
    desktops: bool,
    sharp: bool,
) -> Vec<Option<(bool, bool)>> {
    let mut others = Vec::new();
    for _ in 0..5000 {
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let shown = cx.read(|cx| {
            let page = &view.read(cx).pages.wallpapers;
            assert!(page.appearance.holds_only_pictures_on_show());
            let drawn = &page.drawn_lock_screen()?.wallpaper;
            let (picture, _) = drawn.image.as_ref()?;
            let green = picture.as_bytes(0)?.starts_with(&[30, 200, 10]);
            let whole = drawn.arriving.is_none_or(|opacity| opacity >= 1.);
            Some((green == desktops && whole, picture.size(0).width.0 > 400))
        });
        if shown == Some((true, sharp)) {
            return others;
        }
        if shown.is_none_or(|(right, _)| !right) {
            others.push(shown);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the desktop's: {desktops}, sharp: {sharp}, {others:?}");
}

#[gpui::test]
fn no_other_picture_flashes_while_the_preview_takes_a_sharper_or_a_smaller_one(cx: &mut TestAppContext) {
    for listed in [false, true] {
        let (account, view, cx) = Account::open_drawn(cx, true, |dir, paths| {
            add_harbor(paths);
            *paths = paths.clone().with_cache_dir(dir.path().join("cache"));
            let folder = paths.theme_store().user_themes_dir().join("harbor/backgrounds");
            let sources = [("harbor-west.png", [10, 200, 30]), ("harbor-east.png", [200, 10, 30])]
                .map(|(name, color)| (folder.join(name), color));
            for (path, color) in &sources {
                image::RgbImage::from_pixel(1600, 900, image::Rgb(*color))
                    .save(path)
                    .unwrap();
            }
            let change = AppearanceChange {
                wallpaper: Some(WallpaperChange::Picture("harbor/harbor-west.png".parse().unwrap())),
                lock_wallpaper: Some(LockWallpaperChange::Picture("harbor/harbor-east.png".parse().unwrap())),
                ..Default::default()
            };
            appearance::apply(paths, &change).unwrap();
            if !listed {
                for (path, _) in &sources {
                    fs::remove_file(path).unwrap();
                }
            }
        });
        click_control(cx, Role::Tab, "Lock Screen");
        frames_until_the_preview_settles(cx, &view, false, true);
        let (saved, _) = appearance::load_for_edit(&account.paths).unwrap();
        let file = saved
            .choice()
            .lock_wallpaper_file(&account.paths.theme_store())
            .unwrap();
        for damaged in [false, true] {
            if damaged {
                let mut bytes = fs::read(&file).unwrap();
                *bytes.last_mut().unwrap() ^= 1;
                fs::write(&file, bytes).unwrap();
                keypress(cx, "f5");
                frames_until_the_preview_settles(cx, &view, true, true);
            }
            for (width, sharp) in [(460., false), (620., true), (460., false), (1200., true)] {
                resize(cx, width, 900.);
                let others = frames_until_the_preview_settles(cx, &view, damaged, sharp);
                assert!(
                    others.is_empty(),
                    "to {width}, damaged: {damaged}, listed: {listed}: {others:?}"
                );
            }
        }
    }
}

struct Locks {
    refuses: bool,
    saw: Arc<Mutex<Vec<LockScreenAppearance>>>,
}

fn opened_with_a_lock(refuses: bool, cx: &mut TestAppContext) -> (Account, Locks, &mut VisualTestContext) {
    let saw = Arc::new(Mutex::new(Vec::new()));
    let seen = saw.clone();
    let (account, _, cx) = Account::open_prepared(cx, move |_, paths, backends| {
        let paths = paths.clone();
        let bridge = FakeSettingsBridge::default();
        *bridge.on_lock.lock().unwrap() = Some(Box::new(move || {
            seen.lock().unwrap().push(appearance::get(&paths).unwrap().lock_screen);
            if refuses {
                return Err(FulcrumError::Unavailable("no such socket /run/x".into()));
            }
            Ok(())
        }));
        backends.settings_bridge = Arc::new(bridge);
    });
    click_control(cx, Role::Tab, "Lock Screen");
    (account, Locks { refuses, saw }, cx)
}

#[gpui::test]
fn lock_now_locks_once_a_press_and_saves_the_dim_that_is_still_being_set(cx: &mut TestAppContext) {
    for refuses in [false, true] {
        let (account, locks, cx) = opened_with_a_lock(refuses, cx);
        click_control(cx, Role::RadioButton, "Wallpaper: Solid");
        click_control(cx, Role::Tab, "Lock Screen");
        assert!(locks.saw.lock().unwrap().is_empty(), "nothing locks on its own");
        tab_to(cx, Role::Slider, "Dim");
        keypress(cx, "right");
        assert_eq!(account.locks_with().wallpaper_adjustments.dim.percent(), 0);
        click_control(cx, Role::Button, "Lock Now");
        let saw = locks.saw.lock().unwrap().clone();
        assert_eq!(saw.len(), 1);
        assert_eq!(saw[0].wallpaper_choice.as_deref(), Some("@solid"));
        assert_eq!(account.locks_with().wallpaper_adjustments.dim.percent(), 5);
        assert_eq!(
            told(cx, Role::Status, "The desktop was not locked. Try again"),
            locks.refuses
        );
        assert!(!told(cx, Role::Status, "no such socket"));
        keypress(cx, "enter");
        assert_eq!(locks.saw.lock().unwrap().len(), 2, "it can be used again");
    }
}

fn follow_link(cx: &mut VisualTestContext, view: &Entity<Settings>, target: Option<&str>) {
    let request = ControlRequest::Navigate {
        target: target.map(str::to_owned),
    };
    view.update_in(cx, |this, window, cx| {
        this.handle_external_navigation(request, window, cx)
    });
    cx.run_until_parked();
}

fn open_tab_is(cx: &mut VisualTestContext, name: &str) -> bool {
    let tree = assert_window_tree(cx);
    tree.find(Role::Tab, name).unwrap().selected == Some(true)
}

#[gpui::test]
fn a_link_opens_the_tab_it_names_and_one_without_a_page_keeps_it(cx: &mut TestAppContext) {
    let (_account, view, cx) = Account::open(cx, |_, _| ());
    for from in ["wallpapers", "displays", "lock-screen"] {
        follow_link(cx, &view, Some(from));
        follow_link(cx, &view, Some(LOCK_SCREEN_TAB.uri));
        focused(cx, Role::Tab, "Lock Screen");
        assert!(on(cx, Role::Switch, FOLLOW));
        follow_link(cx, &view, None);
        assert!(open_tab_is(cx, "Lock Screen"));
    }
    for (from, target) in [
        ("lock-screen", "crowbar-studio-settings://wallpapers"),
        ("displays", "wallpaper"),
    ] {
        follow_link(cx, &view, Some(from));
        follow_link(cx, &view, Some(target));
        focused(cx, Role::Tab, "Desktop");
        assert!(open_tab_is(cx, "Desktop"), "{target} after {from}");
        follow_link(cx, &view, Some(LOCK_SCREEN_TAB.uri));
    }
    view.update_in(cx, |this, window, cx| {
        this.open_wallpapers(crate::pages::WallpaperSection::All, window, cx);
    });
    cx.run_until_parked();
    assert!(open_tab_is(cx, "Desktop"));
    focused(cx, Role::RadioButton, "Wallpaper: Signal Feather");
}

#[gpui::test]
fn a_link_takes_the_place_of_the_list_of_pages_and_of_the_details_of_an_error(cx: &mut TestAppContext) {
    let (_account, view, cx) = Account::open(cx, |_, _| ());
    resize(cx, 460., 700.);
    for (panel, tab) in [
        ("Error details", "Lock Screen"),
        ("Error details", "Desktop"),
        ("Settings pages: Wallpapers", "Lock Screen"),
    ] {
        follow_link(
            cx,
            &view,
            Some(if tab == "Desktop" { "lock-screen" } else { "wallpapers" }),
        );
        view.update(cx, |this, cx| {
            this.pages.wallpapers.appearance.state.error = Some("Something failed.".into());
            cx.notify();
        });
        cx.run_until_parked();
        click_control(cx, Role::Button, panel);
        assert!(assert_window_tree(cx).find(Role::Tab, tab).is_none());
        if panel == "Error details" {
            follow_link(cx, &view, None);
            assert!(
                assert_window_tree(cx).find(Role::Tab, tab).is_none(),
                "the person still reads it"
            );
        }
        follow_link(
            cx,
            &view,
            Some(if tab == "Desktop" { "wallpapers" } else { "lock-screen" }),
        );
        focused(cx, Role::Tab, tab);
        assert!(open_tab_is(cx, tab), "{panel}");
    }
}

#[gpui::test]
fn the_preview_has_the_shape_of_the_display_beside_controls_of_any_height(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    let display = cx.update(|window, cx| crate::display_size(window, cx)).unwrap();
    let shape = f32::from(display.width) / f32::from(display.height);
    for text in [14, 20] {
        let preferences = PreferenceEdits {
            text_size: TextSize::new(text),
            ..Default::default()
        };
        set(&account.paths, preferences);
        crate::tree_tests::tests::notify(cx, &view);
        for (width, height) in [
            (316., 700.),
            (460., 700.),
            (980., 700.),
            (1050., 720.),
            (1280., 800.),
            (1800., 900.),
            (2600., 1400.),
        ] {
            resize(cx, width, height);
            unfold(cx);
            let picture = part(cx, "Lock screen preview").unwrap().size;
            let tall = f32::from(picture.width) / shape;
            assert!(
                (f32::from(picture.height) - tall).abs() < 1.,
                "{picture:?} at {width}, text {text}"
            );
        }
    }
}

#[gpui::test]
fn the_controls_stand_right_below_the_name_on_both_tabs(cx: &mut TestAppContext) {
    let (_account, _, cx) = open(cx);
    for width in [1200., 1600., 1800., 2600.] {
        resize(cx, width, 1000.);
        let gaps = [
            ("Desktop", "Wallpaper: Signal Feather", "Fill"),
            ("Lock Screen", "Lock screen wallpaper: Signal Feather", "Centered"),
        ]
        .map(|(tab, name, first)| {
            click_control(cx, Role::Tab, tab);
            let scale = f64::from(cx.update(|window, _| window.scale_factor()));
            let tree = assert_window_tree(cx);
            let bounds = |role, name: &str| tree.find(role, name).unwrap().bounds.unwrap();
            (bounds(Role::RadioButton, first).y0 - bounds(Role::Heading, name).y1) / scale
        });
        assert!((gaps[0] - gaps[1]).abs() < 1. && gaps[0] < 24., "{gaps:?} at {width}");
    }
}

#[gpui::test]
fn the_folded_controls_stand_right_below_the_name_on_both_tabs(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    for (text, widths) in [(14, &[460., 620., 680., 900.][..]), (20, &[620., 900.])] {
        let preferences = PreferenceEdits {
            text_size: TextSize::new(text),
            ..Default::default()
        };
        set(&account.paths, preferences);
        crate::tree_tests::tests::notify(cx, &view);
        for &width in widths {
            resize(cx, width, 1000.);
            for (tab, name) in [
                ("Desktop", "Wallpaper: Signal Feather"),
                ("Lock Screen", "Lock screen wallpaper: Signal Feather"),
            ] {
                click_control(cx, Role::Tab, tab);
                let scale = f64::from(cx.update(|window, _| window.scale_factor()));
                let tree = assert_window_tree(cx);
                let bounds = |role, name: &str| tree.find(role, name).unwrap().bounds.unwrap();
                let (name, adjust) = (bounds(Role::Heading, name), bounds(Role::Button, "Adjust"));
                let gap = (adjust.y0 - name.y1) / scale;
                assert!(
                    (gap - 12.).abs() < 1. && (adjust.x0 - name.x0).abs() < 1.,
                    "{gap} on {tab} at {width}, text {text}"
                );
            }
        }
    }
}

#[gpui::test]
fn the_clock_switch_stays_in_the_wallpaper_switch_column_until_the_controls_fold(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    for text in [11, 13, 16, 20] {
        set(
            &account.paths,
            PreferenceEdits {
                text_size: TextSize::new(text),
                ..Default::default()
            },
        );
        crate::tree_tests::tests::notify(cx, &view);
        let mut folded = [false; 2];
        for width in (860..1800).step_by(16).chain([2600]) {
            resize(cx, width as f32, 1000.);
            let tree = assert_window_tree(cx);
            let folds = tree.find(Role::Button, "Adjust").is_some();
            folded[usize::from(folds)] = true;
            if folds {
                continue;
            }
            let bounds = |role, name: &str| tree.find(role, name).unwrap().bounds.unwrap();
            let follow = bounds(Role::Switch, FOLLOW);
            let hide = bounds(Role::Switch, HIDE_CLOCK);
            let dim = bounds(Role::Slider, "Dim clock");
            assert_eq!((follow.x0, follow.x1), (hide.x0, hide.x1), "width {width}, text {text}");
            assert!(
                (hide.y0.midpoint(hide.y1) - dim.y0.midpoint(dim.y1)).abs() < 4.,
                "width {width}, text {text}"
            );
        }
        assert_eq!(folded, [true, true], "text {text}");
    }
}

#[gpui::test]
fn the_lock_screen_controls_stay_in_reach_in_small_windows_large_text_and_every_palette(cx: &mut TestAppContext) {
    let (account, view, cx) = open(cx);
    for (theme, text) in [
        ("nullkeel-dark", 14),
        ("nullkeel-light", 20),
        ("high-contrast-dark", 20),
        ("high-contrast-light", 11),
    ] {
        apply_theme(&account.paths, theme, None);
        let preferences = PreferenceEdits {
            text_size: TextSize::new(text),
            ..Default::default()
        };
        set(&account.paths, preferences);
        crate::tree_tests::tests::notify(cx, &view);
        for width in [316., 420., 460., 620., 800., 980., 1500., 2600.] {
            resize(cx, width, 1800.);
            unfold(cx);
            let scale = f64::from(cx.update(|w, _| w.scale_factor()));
            let tree = assert_window_tree(cx);
            let controls = LAYOUTS.map(|name| (Role::RadioButton, name)).into_iter().chain([
                (Role::RadioButton, "Center"),
                (Role::Slider, "Dim"),
                (Role::Slider, "Dim clock"),
                (Role::RadioButton, "Never"),
                (Role::RadioButton, "1 min"),
                (Role::RadioButton, "Keyboard"),
                (Role::RadioButton, "Both"),
                (Role::Switch, "Tint to theme"),
                (Role::Switch, FOLLOW),
                (Role::Switch, HIDE_CLOCK),
                (Role::Button, "Lock Now"),
                (Role::Button, UNDO),
                (Role::Tab, "Desktop"),
                (Role::TextInput, "Search wallpapers"),
                (Role::RadioButton, "Wallpaper: Solid"),
            ]);
            for (role, name) in controls {
                let bounds = tree
                    .find(role, name)
                    .unwrap_or_else(|| panic!("{name} at {width}"))
                    .bounds
                    .unwrap();
                assert!(
                    bounds.x0 >= 0. && bounds.x1 <= f64::from(width) * scale && bounds.width() >= 20.,
                    "{name} at {width}, text {text}: {bounds:?}"
                );
            }
        }
    }
}

#[gpui::test]
fn tab_reaches_every_lock_screen_control_once_and_keeps_it_in_view(cx: &mut TestAppContext) {
    let (_account, view, cx) = open(cx);
    for (width, height) in [(1200., 900.), (460., 700.), (316., 240.)] {
        resize(cx, width, height);
        unfold(cx);
        view.update_in(cx, |this, window, cx| {
            this.pages
                .wallpapers
                .open_tab(appearance::WallpaperTarget::Lock, window, cx);
        });
        cx.run_until_parked();
        let mut passed = Vec::new();
        while passed.last().is_none_or(|name| name != "Search wallpapers") {
            keypress(cx, "tab");
            let (role, name) = focused_control(cx);
            visible(cx, role, &name);
            assert!(!passed.contains(&name), "{name} twice at {width}: {passed:?}");
            passed.push(name);
        }
        let place = |name: &str| {
            let at = passed.iter().position(|passed| passed == name);
            at.unwrap_or_else(|| panic!("{name} at {width}: {passed:?}"))
        };
        let order = [
            "Lock Now",
            "Centered",
            "Fill",
            "Dim",
            "Dim clock",
            FOLLOW,
            "Tint to theme",
            HIDE_CLOCK,
            "30 sec",
            "Both",
        ]
        .map(place);
        assert!(order.is_sorted(), "{passed:?}");
    }
}

#[gpui::test]
fn the_sidebar_reaches_every_page_in_order_and_returns_in_both_palettes(cx: &mut TestAppContext) {
    let (account, view, cx) = Account::open(cx, |_, _| ());
    resize(cx, 980., 720.);
    let page = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).page);
    for theme in ["nullkeel-light", "nullkeel-dark"] {
        apply_theme(&account.paths, theme, None);
        crate::tree_tests::tests::notify(cx, &view);
        click_control(cx, Role::Tab, "Appearance");
        for next in &PageId::ALL[1..] {
            for key in ["ctrl-l", "tab", "enter"] {
                keypress(cx, key);
            }
            assert_eq!(page(cx), *next, "{theme}");
        }
        assert_eq!(PageId::ALL[1..3], [PageId::Wallpapers, PageId::Displays]);
        keypress(cx, "ctrl-l");
        for _ in &PageId::ALL[1..] {
            keypress(cx, "shift-tab");
        }
        keypress(cx, "enter");
        assert_eq!(page(cx), PageId::Appearance, "{theme}");
    }
}

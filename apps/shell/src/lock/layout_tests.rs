// SPDX-License-Identifier: MIT
use super::{answered, prepare, set_lock_screen, sign_in_screen};
use crate::{
    launcher_client::LauncherClient,
    model::{Model, lock::Session},
    tests::test_model,
    theme_catalog::{fallback, showing},
    unlock::{Answer, UnlockClient},
};
use crowbar_theme::{builtin_themes, lock_screen::LockScreenLayout};
use crowbar_ui::lock_screen::MOST_DOTS;
use gpui::{
    Bounds, Capslock, Entity, Modifiers, ModifiersChangedEvent, MouseButton, Pixels, Role, TestAppContext,
    TestDispatcher, VisualTestContext, point, px, size,
};

const LONG_ERROR: &str = "The unlock helper did not answer. Wait a moment and enter your password again.";

struct Screen {
    model: Entity<Model>,
    session: Entity<Session>,
    view: VisualTestContext,
}

impl Screen {
    fn answer(&mut self, result: Result<(), &str>) {
        let answer = Answer {
            asked_by: self.session.entity_id(),
            result: result.map_err(str::to_owned),
        };
        self.view.update(|_, cx| answered(&self.model, answer, cx));
        self.view.run_until_parked();
    }

    fn typed(&mut self) -> usize {
        self.session.read_with(&self.view, |session, _| session.typed())
    }

    fn caps_lock(&mut self, on: bool) {
        self.view.simulate_event(ModifiersChangedEvent {
            modifiers: Modifiers::default(),
            capslock: Capslock { on },
        });
        self.view.run_until_parked();
    }

    fn choose(&mut self, layout: LockScreenLayout) {
        self.model.update(&mut self.view, |m, cx| {
            let catalog = m.themes.get_or_insert_with(|| fallback(true, None).saved.catalog);
            catalog.active.lock_screen.layout = layout;
            cx.notify();
        });
        let model = self.model.clone();
        self.view.update(|window, cx| {
            window.refresh();
            cx.defer(move |cx| prepare(&model, cx));
        });
        self.view.run_until_parked();
    }

    fn resize(&mut self, width: f32, height: f32) {
        self.view.simulate_resize(size(px(width), px(height)));
        self.view.run_until_parked();
    }

    fn bounds(&mut self, name: &'static str) -> Bounds<Pixels> {
        self.view.debug_bounds(name).unwrap_or_else(|| panic!("Missing {name}"))
    }

    fn fits(&mut self, layout: LockScreenLayout, password: bool) {
        let display = self.view.update(|window, _| window.viewport_size());
        let at = format!("{layout} at {}×{}", display.width, display.height);
        let clock = self.bounds("Lock time");
        let card = self.bounds("Sign-in card");
        let name = self.bounds("Sign-in name");
        let button = self.bounds("Unlock");
        let controls = if password {
            self.bounds("Password field")
        } else {
            button
        };
        let message = self.bounds("Sign-in status");
        let avatar = self.view.debug_bounds("Sign-in avatar");
        let date = self.view.debug_bounds("Lock date");
        assert_eq!(
            avatar.is_some(),
            layout != LockScreenLayout::Minimal && display.height >= px(180.),
            "{at}"
        );
        assert!(self.view.debug_bounds("Lock logo").is_none());
        for part in [Some(clock), date, Some(card)].into_iter().flatten() {
            assert!(
                part.left() >= px(4.)
                    && part.top() >= px(4.)
                    && part.right() <= display.width - px(4.)
                    && part.bottom() <= display.height - px(4.),
                "{at}: {part:?}"
            );
        }
        for words in [Some(clock), date].into_iter().flatten() {
            assert!(!words.intersects(&card), "{at}: {words:?} over {card:?}");
        }
        assert!(date.is_none_or(|date| date.top() >= clock.bottom()), "{at}");
        let mut above = card.top() + px(3.);
        for part in [Some(name), Some(controls), Some(message)].into_iter().flatten() {
            assert!(
                part.top() >= above
                    && part.left() >= card.left() + px(3.)
                    && part.right() <= card.right() - px(3.)
                    && part.bottom() <= card.bottom(),
                "{at}: {part:?} after {above:?} in {card:?}"
            );
            above = part.bottom();
        }
        if let Some(avatar) = avatar {
            assert!(!avatar.intersects(&name) && avatar.bottom() <= controls.top(), "{at}");
        }
        assert!(
            name.size.width >= px(72.) && name.size.height <= px(34.),
            "{at}: {name:?}"
        );
        assert!(
            button.size.width >= px(24.) && button.size.height >= px(24.),
            "{at}: {button:?}"
        );
        assert!(controls.contains(&button.center()) && controls.right() >= button.right());
        if let Some(caret) = self.view.debug_bounds("Password caret") {
            assert!(
                controls.left() < caret.left() && caret.right() < button.left(),
                "{at}: {caret:?}"
            );
            if let Some(mark) = self.view.debug_bounds("Caps Lock") {
                assert!(
                    caret.right() <= mark.left() && mark.right() <= button.left(),
                    "{at}: {mark:?}"
                );
            }
        }
    }
}

fn screen(password: bool, cx: &mut TestAppContext) -> Screen {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| {
        m.lock_time = "10:09 AM".into();
        m.lock_date = "Wednesday, September 30".into();
        m.person = "A person with a very long display name ".repeat(5);
        if password {
            m.unlock_client = UnlockClient::with_socket("unused.sock".into());
        }
    });
    cx.update(|cx| set_lock_screen(&model, true, cx));
    let window = cx.update(|cx| sign_in_screen(&model, cx)).unwrap();
    let mut view = VisualTestContext::from_window(window.into(), cx);
    view.run_until_parked();
    view.simulate_keystrokes("enter");
    view.run_until_parked();
    let session = model.read_with(&view, |m, _| m.lock.clone()).unwrap();
    Screen { model, session, view }
}

fn desktop() -> TestAppContext {
    let platform = gpui_platform::current_platform(true);
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    cx
}

const SIZES: [(f32, f32); 26] = [
    (213., 133.),
    (232., 145.),
    (256., 160.),
    (284., 177.),
    (640., 179.),
    (640., 180.),
    (320., 200.),
    (640., 255.),
    (640., 256.),
    (426., 266.),
    (640., 400.),
    (639., 499.),
    (640., 499.),
    (640., 500.),
    (800., 600.),
    (1280., 800.),
    (1280., 960.),
    (1600., 900.),
    (1920., 1080.),
    (3440., 1440.),
    (1080., 1920.),
    (360., 740.),
    (320., 320.),
    (250., 500.),
    (213., 500.),
    (213., 256.),
];

fn every_place(screen: &mut Screen, password: bool) {
    for layout in LockScreenLayout::ALL {
        screen.choose(layout);
        for (width, height) in SIZES {
            screen.resize(width, height);
            screen.fits(layout, password);
        }
    }
}

#[test]
fn every_layout_fits_every_display_with_a_long_name() {
    let mut cx = desktop();
    every_place(&mut screen(true, &mut cx), true);
}

#[test]
fn every_layout_fits_every_display_in_high_contrast() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    screen.model.update(&mut screen.view, |m, _| {
        m.themes = Some(showing(&crowbar_theme::builtin::high_contrast_dark()));
    });
    every_place(&mut screen, true);
}

#[test]
fn a_long_error_and_caps_lock_leave_every_control_whole() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    screen.caps_lock(true);
    screen.answer(Err(LONG_ERROR));
    every_place(&mut screen, true);
    assert!(screen.view.debug_bounds("Caps Lock").is_some());
}

#[test]
fn the_unlock_button_fits_without_a_password_field_or_caps_lock() {
    let mut cx = desktop();
    let mut screen = screen(false, &mut cx);
    screen.caps_lock(true);
    every_place(&mut screen, false);
    assert!(screen.view.debug_bounds("Password field").is_none());
    assert!(screen.view.debug_bounds("Caps Lock").is_none());
}

#[test]
fn a_full_row_of_masked_characters_leaves_the_caret_and_submit_button_in_view() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    screen.view.simulate_input(&"a".repeat(MOST_DOTS + 5));
    assert_eq!(screen.typed(), MOST_DOTS + 5);
    for factor in [1., 1.25, 1.5, 2., 3.] {
        screen.view.simulate_scale_factor_change(factor);
        for layout in LockScreenLayout::ALL {
            screen.choose(layout);
            for (width, height) in SIZES {
                screen.resize(width, height);
                screen.fits(layout, true);
                let caret = screen.bounds("Password caret");
                let tree = crowbar_ui::assert_window_tree(&mut screen.view);
                let field = tree.find(Role::PasswordInput, "Password").unwrap();
                let text = field.bounds.unwrap();
                let scale = f64::from(screen.view.update(|w, _| w.scale_factor()));
                let physical = |position: Pixels| (f64::from(f32::from(position)) * scale).round();
                assert!(field.value.is_none());
                assert!(
                    text.x0.round() <= physical(caret.left()) && physical(caret.right()) <= text.x1.round(),
                    "{caret:?} outside {text:?} in {layout} at {width}×{height} and {scale}× scale"
                );
                assert!(caret.size.width >= px(1.));
                assert!(!tree.find(Role::Button, "Unlock").unwrap().disabled);
            }
        }
    }
    screen.view.simulate_keystrokes("backspace");
    assert_eq!(screen.typed(), MOST_DOTS + 4);
    screen.view.simulate_keystrokes("escape");
    assert_eq!(screen.typed(), 0);
}

#[test]
fn progress_an_error_and_caps_lock_move_nothing() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    for layout in LockScreenLayout::ALL {
        screen.choose(layout);
        for (width, height) in SIZES {
            screen.resize(width, height);
            screen.caps_lock(false);
            screen.answer(Ok(()));
            let places = |screen: &mut Screen| {
                ["Sign-in card", "Password field", "Unlock", "Sign-in status"].map(|name| screen.bounds(name))
            };
            let before = places(&mut screen);
            let caret = screen.bounds("Password caret");
            screen.caps_lock(true);
            assert_eq!(before, places(&mut screen));
            assert_eq!(caret, screen.bounds("Password caret"));
            screen.answer(Err(LONG_ERROR));
            assert_eq!(before, places(&mut screen));
        }
    }
    screen.answer(Ok(()));
    let before = screen.bounds("Password field");
    screen.view.simulate_input("abc");
    let unlock = screen.bounds("Unlock").center();
    screen.view.simulate_click(unlock, Modifiers::default());
    screen.view.run_until_parked();
    assert_eq!(before, screen.bounds("Password field"));
    assert!(screen.view.debug_bounds("Password caret").is_none());
}

#[test]
fn caps_lock_shows_while_the_key_is_on_and_stays_beside_an_error() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    let tells = |screen: &mut Screen| {
        let tree = crowbar_ui::assert_window_tree(&mut screen.view);
        let mark = tree.find(Role::Image, "Caps Lock is on").is_some();
        let words = tree.find(Role::Status, "Caps Lock is on").is_some();
        assert_eq!(mark, screen.view.debug_bounds("Caps Lock").is_some());
        (mark, words)
    };
    assert_eq!(tells(&mut screen), (false, false));
    screen.caps_lock(true);
    assert_eq!(tells(&mut screen), (true, true));
    screen.view.simulate_input("A");
    assert_eq!(tells(&mut screen), (true, true));
    screen.answer(Err("Wrong password"));
    assert_eq!(tells(&mut screen), (true, false));
    screen.caps_lock(false);
    assert_eq!(tells(&mut screen), (false, false));
}

#[test]
fn a_click_on_the_background_leaves_the_keyboard_on_the_lock_screen() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    screen.resize(1280., 800.);
    for button in [MouseButton::Left, MouseButton::Right] {
        for place in [point(px(8.), px(8.)), screen.bounds("Sign-in name").center()] {
            screen.view.simulate_mouse_down(place, button, Modifiers::default());
            screen.view.simulate_mouse_up(place, button, Modifiers::default());
        }
    }
    screen.view.simulate_input("abc");
    assert_eq!(screen.typed(), 3);
}

#[test]
fn sign_in_announces_progress_and_errors_without_exposing_the_input() {
    let mut cx = desktop();
    let mut screen = screen(true, &mut cx);
    screen.resize(213., 133.);
    let idle = crowbar_ui::assert_window_tree(&mut screen.view);
    assert!(idle.find(Role::Status, "Enter to sign in").is_some());
    assert!(idle.find(Role::Button, "Unlock").unwrap().disabled);
    screen.view.simulate_input("abc");
    let typed = crowbar_ui::assert_window_tree(&mut screen.view);
    assert!(typed.find(Role::PasswordInput, "Password").unwrap().value.is_none());
    assert!(typed.controls.iter().all(|c| !c.name.contains("abc")));
    let unlock = screen.bounds("Unlock").center();
    screen.view.simulate_click(unlock, Modifiers::default());
    screen.view.run_until_parked();
    let busy = crowbar_ui::assert_window_tree(&mut screen.view);
    assert!(busy.find(Role::Status, "Checking password…").is_some());
    assert!(busy.find(Role::PasswordInput, "Password").unwrap().disabled);
    screen.answer(Err("Wrong password"));
    let error = crowbar_ui::assert_window_tree(&mut screen.view);
    assert!(error.find(Role::Alert, "Wrong password").is_some());
    screen.view.simulate_input("x");
    let retried = crowbar_ui::assert_window_tree(&mut screen.view);
    assert!(retried.find(Role::Alert, "Wrong password").is_none());
}

#[test]
fn the_card_and_everything_on_it_read_in_every_theme() {
    for theme in builtin_themes() {
        let active = showing(&theme).active;
        let palette = crate::theme::Palette::from_active(&active, &crowbar_ui::FontBook::default());
        let p = palette.ui;
        let high = p.contrast == crowbar_theme::accessibility::ContrastMode::High;
        let (text, edge) = if high { (7., 4.5) } else { (4.5, 3.) };
        for (ink, ground, least) in [
            (p.text, p.surface, text),
            (p.muted, p.surface, text),
            (p.danger, p.surface, text),
            (p.text, p.canvas, text),
            (p.muted, p.canvas, text),
            (p.focus, p.canvas, edge),
            (p.focus, p.surface, edge),
            (p.danger, p.surface, edge),
            (p.danger, p.canvas, edge),
            (p.line, p.surface, edge),
            (p.line, p.canvas, edge),
            (p.accent, p.canvas, 3.),
            (p.on_accent, p.accent, text),
        ] {
            let ratio = crowbar_theme::contrast_ratio(ink, ground);
            assert!(ratio >= least, "{}: {ink:06x} on {ground:06x} is {ratio}", theme.id);
        }
    }
}

// SPDX-License-Identifier: MIT
use super::{Desk, FIRST, PLACE, apply_appearance, fallback, wrong};
use crate::{
    compositor::{
        CompositorClient,
        test_support::{VERSION, patient, read_frame, scripted},
    },
    unlock::UnlockClient,
};
use crowbar_theme::lock_screen::{CardReveal, CardTimeout, LockScreenLayout};
use gpui::{KeyDownEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, PlatformInput, Role, TestAppContext};
use std::{io::Read, os::unix::net::UnixStream, sync::Arc, time::Duration};

impl Desk<'_> {
    fn choose_card(&mut self, layout: LockScreenLayout, timeout: CardTimeout, reveal: CardReveal, hide_clock: bool) {
        let mut update = fallback(true, None);
        update.saved.revision = self.model.read_with(self.cx, |m, _| m.appearance_revision) + 1;
        let preferences = &mut update.saved.preferences;
        preferences.lock_layout = layout;
        preferences.lock_card_timeout = timeout;
        preferences.lock_card_reveal = reveal;
        preferences.lock_hide_clock = hide_clock;
        let lock = &mut update.saved.catalog.active.lock_screen;
        lock.layout = layout;
        lock.card_timeout = timeout;
        lock.card_reveal = reveal;
        lock.hide_clock = hide_clock;
        self.cx.update(|cx| apply_appearance(&self.model, update, cx));
        self.cx.run_until_parked();
    }

    fn wait(&self, seconds: u64) {
        self.cx.executor().advance_clock(Duration::from_secs(seconds));
        self.cx.run_until_parked();
    }

    fn card(&mut self, active: u64, shown: bool) {
        assert_eq!(self.with_keyboard(), [active]);
        let clock = shown || !self.model.read_with(self.cx, |m, _| m.preferences.lock_hide_clock);
        for (id, screen) in self.screens() {
            let mut view = self.view(screen);
            assert_eq!(
                view.update(|window, _| window.cursor_hidden()),
                !shown,
                "cursor on {id}"
            );
            for part in ["Lock time", "Lock date"] {
                assert_eq!(
                    view.debug_bounds(part).is_some(),
                    clock && id == active,
                    "{part} on {id}"
                );
            }
            for part in [
                "Sign-in card",
                "Sign-in name",
                "Password field",
                "Unlock",
                "Sign-in status",
            ] {
                assert_eq!(
                    view.debug_bounds(part).is_some(),
                    shown && id == active,
                    "{part} on {id}"
                );
            }
            if !shown || id != active {
                assert!(view.debug_bounds("Sign-in avatar").is_none());
                let tree = crowbar_ui::capture_window_tree(&mut view).unwrap();
                assert!(tree.nodes.iter().all(|(_, node)| !matches!(
                    node.role(),
                    Role::PasswordInput | Role::Button | Role::Alert | Role::Status
                )));
            }
        }
    }

    fn move_mouse(&mut self, id: u64) {
        self.on(id).simulate_mouse_move(PLACE, None, Modifiers::default());
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn the_default_wakes_both_ways_and_consumes_the_whole_wake_key(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.lock(true);
    desk.card(FIRST, false);
    desk.plug(7);
    desk.keys("a");
    desk.card(FIRST, true);
    desk.on(FIRST).simulate_event(KeyDownEvent {
        keystroke: Keystroke {
            key_char: Some("a".into()),
            ..Keystroke::parse("a").unwrap()
        },
        is_held: true,
        prefer_character_input: false,
    });
    assert!(desk.state().0.is_empty());
    desk.wait(29);
    desk.card(FIRST, true);
    desk.wait(1);
    desk.card(FIRST, false);
    desk.move_mouse(7);
    desk.card(FIRST, true);
    desk.keys("a a");
    assert_eq!(desk.state().0, "aa");
    desk.lock(false);
    desk.lock(true);
    desk.card(FIRST, false);
}

#[gpui::test]
fn waking_discards_a_pending_dead_key_but_typing_keeps_composition(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let dead_key = || KeyDownEvent {
        keystroke: Keystroke {
            key: "dead_acute".into(),
            ..Default::default()
        },
        is_held: false,
        prefer_character_input: false,
    };
    for reveal in CardReveal::ALL {
        desk.choose_card(LockScreenLayout::Centered, CardTimeout::Seconds10, reveal, false);
        desk.lock(true);
        desk.on(FIRST).simulate_event(dead_key());
        if reveal == CardReveal::Mouse {
            desk.card(FIRST, false);
            desk.move_mouse(FIRST);
        }
        desk.card(FIRST, true);
        assert_eq!(desk.on(FIRST).key_composition_resets(), 1);
        desk.keys("e");
        desk.on(FIRST).simulate_event(dead_key());
        assert_eq!(desk.on(FIRST).key_composition_resets(), 1);
        desk.keys("é");
        assert_eq!(desk.state().0, "eé");
        desk.lock(false);
    }
}

#[gpui::test]
fn a_new_modifier_press_can_wake_but_held_keys_and_releases_do_not(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let event = |modifiers, on| gpui::ModifiersChangedEvent {
        modifiers,
        capslock: gpui::Capslock { on },
    };
    for reveal in CardReveal::ALL {
        desk.choose_card(LockScreenLayout::Centered, CardTimeout::Seconds10, reveal, false);
        desk.lock(true);
        let held = Modifiers {
            platform: true,
            ..Modifiers::default()
        };
        desk.on(FIRST).simulate_event(event(held, true));
        desk.card(FIRST, false);
        desk.on(FIRST).simulate_event(event(Modifiers::default(), true));
        desk.card(FIRST, false);
        for modifiers in [Modifiers::shift(), Modifiers::default()] {
            desk.on(FIRST).simulate_modifier_press();
            desk.on(FIRST).simulate_event(event(modifiers, true));
            desk.card(FIRST, reveal != CardReveal::Mouse);
            desk.wait(10);
            desk.on(FIRST).simulate_event(event(Modifiers::default(), true));
            desk.card(FIRST, false);
        }
        desk.on(FIRST).simulate_modifier_press();
        desk.card(FIRST, reveal != CardReveal::Mouse);
        desk.wait(10);
        desk.on(FIRST).simulate_event(event(Modifiers::default(), false));
        desk.card(FIRST, false);
        assert!(desk.state().0.is_empty());
        desk.lock(false);
    }
}

#[gpui::test]
fn hiding_the_clock_leaves_only_wallpaper_until_the_card_returns(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    for layout in LockScreenLayout::ALL {
        desk.choose_card(layout, CardTimeout::Seconds10, CardReveal::Both, true);
        desk.lock(true);
        desk.card(FIRST, false);
        desk.click(7, MouseButton::Left);
        desk.card(7, true);
        desk.wait(10);
        desk.card(7, false);
        desk.keys("x x");
        desk.card(7, true);
        assert_eq!(desk.state().0, "x");
        desk.lock(false);
    }
}

#[gpui::test]
fn only_the_card_hides_and_the_clock_stays_on_the_active_display_in_every_layout(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.plug(7);
    for layout in LockScreenLayout::ALL {
        desk.choose_card(layout, CardTimeout::Seconds10, CardReveal::Both, false);
        desk.lock(true);
        desk.card(FIRST, false);
        desk.keys("enter");
        desk.card(FIRST, true);
        let clock = desk.on(FIRST).debug_bounds("Lock time").unwrap();
        desk.wait(10);
        desk.card(FIRST, false);
        assert_eq!(desk.on(FIRST).debug_bounds("Lock time"), Some(clock));
        desk.click(7, MouseButton::Left);
        desk.card(7, true);
        desk.wait(10);
        desk.card(7, false);
        desk.keys("a b");
        desk.card(7, true);
        assert_eq!(desk.state().0, "b");
        desk.lock(false);
    }
}

#[gpui::test]
fn input_reveals_only_as_chosen_and_never_buffers_a_key_while_hidden(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for reveal in CardReveal::ALL {
        desk.choose_card(LockScreenLayout::Centered, CardTimeout::Seconds10, reveal, false);
        desk.lock(true);
        desk.wait(10);
        desk.move_mouse(FIRST);
        desk.card(FIRST, reveal != CardReveal::Keyboard);
        desk.wait(10);
        desk.click(FIRST, MouseButton::Right);
        desk.card(FIRST, reveal != CardReveal::Keyboard);
        desk.wait(10);
        desk.keys("a");
        let keyboard = reveal != CardReveal::Mouse;
        desk.card(FIRST, keyboard);
        assert!(desk.state().0.is_empty());
        desk.wait(10);
        desk.card(FIRST, false);
        desk.keys("enter");
        desk.card(FIRST, true);
        assert_eq!(desk.state(), (String::new(), false, None));
        desk.wait(9);
        desk.card(FIRST, true);
        desk.wait(1);
        desk.card(FIRST, false);
        desk.lock(false);
    }
}

#[gpui::test]
fn activity_postpones_hiding_and_passwords_and_checks_suspend_it(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.choose_card(LockScreenLayout::Left, CardTimeout::Never, CardReveal::Both, true);
    desk.lock(true);
    desk.wait(120);
    desk.card(FIRST, true);
    desk.choose_card(LockScreenLayout::Left, CardTimeout::Seconds30, CardReveal::Both, false);
    desk.wait(29);
    desk.move_mouse(FIRST);
    desk.wait(29);
    desk.card(FIRST, true);
    desk.keys("a");
    desk.wait(60);
    desk.card(FIRST, true);
    desk.keys("enter");
    assert!(desk.state().1);
    desk.wait(60);
    desk.card(FIRST, true);
    desk.answer(desk.session(), wrong());
    desk.wait(29);
    desk.card(FIRST, true);
    desk.wait(1);
    desk.card(FIRST, false);
    desk.choose_card(LockScreenLayout::Left, CardTimeout::Never, CardReveal::Both, false);
    desk.wait(120);
    desk.card(FIRST, true);
}

#[gpui::test]
fn a_revealing_click_or_held_enter_cannot_unlock_an_account_without_a_password(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.choose_card(
        LockScreenLayout::Centered,
        CardTimeout::Seconds10,
        CardReveal::Mouse,
        false,
    );
    let (ours, mut peer) = UnixStream::pair().unwrap();
    let adapter = patient(ours, None);
    assert_eq!(read_frame(&mut peer), VERSION);
    desk.model.update(desk.cx, |m, _| {
        m.unlock_client = UnlockClient::default();
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
    });
    desk.lock(true);
    desk.keys("enter");
    let button = desk.on(FIRST).debug_bounds("Unlock").unwrap().center();
    desk.on(FIRST).simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse("enter").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert!(desk.on(FIRST).debug_bounds("Unlock").is_some());
    desk.wait(10);
    let mut view = desk.on(FIRST);
    assert!(view.debug_bounds("Unlock").is_none());
    let press = MouseDownEvent {
        position: button,
        click_count: 1,
        button: MouseButton::Left,
        ..Default::default()
    };
    let result = view.update(|window, cx| window.dispatch_event(PlatformInput::MouseDown(press), cx));
    assert!(!result.propagate);
    view.run_until_parked();
    assert!(view.debug_bounds("Unlock").is_some());
    view.simulate_mouse_up(button, MouseButton::Left, Modifiers::default());
    view.run_until_parked();
    let (adapter, reply) = scripted(vec![(r#"{"op":"unlock"}"#, &[r#"{"reply":"ok"}"#])]);
    desk.model.update(desk.cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
    });
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(peer.read(&mut [0]).unwrap(), 0, "reveal sent a compositor request");
    desk.keys("enter");
    reply.join().unwrap();
}

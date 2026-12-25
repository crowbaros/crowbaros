use std::{
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use crowbar_compositor::{IdentityCheckTestState, InputSource, State, ask::ASK_AUTHORITY_MARK, geometry::Rect};
use crowbar_probe::{Client, KeyEvent};

use super::{
    ask::{
        RootHelperClient, THREAD, click_rect, install_act, open_drawer, open_drawer_beside_work, person_ask,
        press_confirm_chord, screencopy, send_thread_ask, start_with_root_helper, wait_for_ask, wait_for_no_ask,
    },
    root::{give_root_allowance, press_on_drawer},
};
use crate::common::{Compositor, OUTPUT_SIZE, WAIT, control::Control, keys_heard, own_uid};

pub(super) const KEY_ESC: u32 = 1;
pub(super) const KEY_ENTER: u32 = 28;
const KEY_BACKSPACE: u32 = 14;
const KEY_CTRL: u32 = 29;
const KEY_SHIFT: u32 = 42;
const KEY_CAPS: u32 = 58;
const KEY_SUPER: u32 = 125;
const KEY_A: u32 = 30;
const BTN_LEFT: u32 = 0x110;

const CHECK: &str = r#"{"op":"check","app":"1Password","sentence":"This unlocks 1Password. It changes nothing on this machine.","says":"Foot wants to use your passwords"}"#;
const AGAIN: &str = r#"{"op":"check_again"}"#;
const PASSED: &str = r#"{"op":"check_passed"}"#;
const OK: &str = r#"{"reply":"ok"}"#;
const CANCELLED: &str = r#"{"reply":"cancelled"}"#;
const LEFT: &str = "1Password stopped asking.";
const LOCKED: &str = r#"{"reply":"error","message":"the desktop is locked"}"#;

struct Desk {
    compositor: Compositor,
    path: PathBuf,
    root_helper: PathBuf,
}

impl Desk {
    fn start() -> Self {
        let (compositor, root_helper) = start_with_root_helper(own_uid());
        let path = compositor.dir.join("authority");
        let socket = path.clone();
        compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
        Self {
            compositor,
            path,
            root_helper,
        }
    }

    fn authority(&self) -> Control {
        Control::at(&self.path)
    }

    fn ask_for_a_check(&self) -> Control {
        let mut authority = self.authority();
        authority.send(CHECK);
        wait_for_check(&self.compositor);
        authority
    }

    fn check(&self) -> Option<IdentityCheckTestState> {
        self.compositor.with(|state| state.identity_check_for_tests())
    }

    fn app_with_the_keyboard(&self) -> Client {
        let mut app = self.compositor.app();
        app.listen_to_keyboard().unwrap();
        app.open_toplevel("app", "test.app", (600, 500), 0xff20_8040).unwrap();
        self.compositor.click(80, 80);
        assert!(app.take_keys().is_ok());
        press(&self.compositor, KEY_A);
        assert_eq!(keys_heard(&mut app), [KEY_A, KEY_A]);
        app
    }

    fn wait_until(&self, what: &str, done: impl Fn(Option<IdentityCheckTestState>) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done(self.check()) {
            assert!(Instant::now() < deadline, "{what}: {:?}", self.check());
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn in_the_turn_after(&self, wait: Duration, act: impl FnOnce()) {
        thread::scope(|scope| {
            let (begun, begins) = mpsc::channel();
            scope.spawn(move || {
                self.compositor.with(move |_| {
                    begun.send(()).unwrap();
                    thread::sleep(wait);
                });
            });
            begins.recv().unwrap();
            act();
        });
    }

    fn enter(&self, password: &str) {
        type_text(&self.compositor, password);
        press(&self.compositor, KEY_ENTER);
    }

    fn says(&self, text: &str) -> bool {
        self.check()
            .is_some_and(|check| check.texts.iter().any(|(shown, ..)| shown == text))
    }
}

fn password(typed: &str) -> String {
    format!(r#"{{"reply":"password","password":"{typed}"}}"#)
}

pub(super) fn wait_for_check(compositor: &Compositor) -> IdentityCheckTestState {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Some(check) = compositor.with(|state| state.identity_check_for_tests())
            && check.shows
            && check.texts.iter().all(|(text, ..)| text != "Checking\u{2026}")
        {
            return check;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("no identity check waits for the person");
}

pub(super) fn press(compositor: &Compositor, key: u32) {
    compositor.key(key, true);
    compositor.key(key, false);
}

pub(super) fn type_text(compositor: &Compositor, text: &str) {
    const ROWS: [(u32, &str); 3] = [(16, "qwertyuiop"), (30, "asdfghjkl"), (44, "zxcvbnm")];
    for character in text.chars() {
        let (key, shift) = match character {
            '"' => (40, true),
            ' ' => (57, false),
            letter => (
                ROWS.iter()
                    .find_map(|(first, row)| row.find(letter).map(|at| first + at as u32))
                    .unwrap(),
                false,
            ),
        };
        if shift {
            compositor.key(KEY_SHIFT, true);
        }
        press(compositor, key);
        if shift {
            compositor.key(KEY_SHIFT, false);
        }
    }
}

fn silent(authority: &mut Control) {
    if let Some(sent) = authority.frame_within(Duration::from_millis(150)) {
        panic!("the unlock helper was sent {sent}");
    }
}

#[test]
fn the_password_goes_to_the_unlock_helper_until_it_says_the_check_passed() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    assert!(desk.says("1Password wants to check that it\u{2019}s you"));
    assert!(desk.says("The request says"));
    assert!(desk.says("Foot wants to use your passwords"));
    silent(&mut authority);

    desk.enter("wrong");
    assert_eq!(authority.frame().unwrap(), password("wrong"));
    assert!(desk.says("Checking\u{2026}"));
    desk.enter("ignored");
    silent(&mut authority);

    authority.send(AGAIN);
    let again = wait_for_check(&desk.compositor);
    assert_eq!(again.dots, 0);
    assert!(desk.says("Wrong password. Try again."));
    type_text(&desk.compositor, "crowbar");
    assert_eq!(desk.check().unwrap().dots, 7);
    assert!(!desk.says("Wrong password. Try again."));
    click_rect(&desk.compositor, again.continue_rect, InputSource::Human);
    assert_eq!(authority.frame().unwrap(), password("crowbar"));

    authority.send(PASSED);
    assert_eq!(authority.frame().unwrap(), OK);
    assert_eq!(desk.check(), None);
}

#[test]
fn escape_and_cancel_end_the_check_with_no_password() {
    let desk = Desk::start();
    for click in [false, true] {
        let mut authority = desk.ask_for_a_check();
        type_text(&desk.compositor, "crowbar");
        if click {
            let cancel = desk.check().unwrap().cancel_rect;
            click_rect(&desk.compositor, cancel, InputSource::Human);
        } else {
            press(&desk.compositor, KEY_ESC);
        }
        assert_eq!(authority.frame().unwrap(), CANCELLED);
        assert_eq!(desk.check(), None);
        authority.send(AGAIN);
        assert!(authority.frame().unwrap().contains("no password is being checked"));
    }
}

#[test]
fn a_cancel_while_the_password_is_checked_reaches_the_unlock_helper() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    desk.enter("crowbar");
    assert_eq!(authority.frame().unwrap(), password("crowbar"));
    press(&desk.compositor, KEY_ESC);
    assert_eq!(desk.check(), None);
    assert_eq!(authority.frame().unwrap(), CANCELLED);
}

#[test]
fn only_the_persons_own_hand_answers_and_the_confirm_chord_does_not() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    let check = desk.check().unwrap();
    type_text(&desk.compositor, "crowbar");
    press_confirm_chord(&desk.compositor, InputSource::Human);
    for source in [InputSource::Agent, InputSource::Virtual] {
        desk.compositor.with(move |state| {
            for key in [KEY_A, KEY_ENTER, KEY_ESC] {
                state.handle_key_from(source, key, true, 1);
                state.handle_key_from(source, key, false, 2);
            }
        });
        click_rect(&desk.compositor, check.continue_rect, source);
        click_rect(&desk.compositor, check.cancel_rect, source);
    }
    silent(&mut authority);
    assert_eq!(desk.check().unwrap().dots, 7);
    press(&desk.compositor, KEY_ENTER);
    assert_eq!(authority.frame().unwrap(), password("crowbar"));
}

#[test]
fn enter_on_an_empty_field_sends_nothing() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    press(&desk.compositor, KEY_ENTER);
    click_rect(
        &desk.compositor,
        desk.check().unwrap().continue_rect,
        InputSource::Human,
    );
    silent(&mut authority);
    assert!(desk.check().unwrap().shows);
}

#[test]
fn yolo_mode_and_a_root_allowance_answer_no_check() {
    let desk = Desk::start();
    let _lever = desk.compositor.lever_wayland();
    let _drawer = open_drawer(&desk.compositor);
    give_root_allowance(&desk.compositor, &mut Control::connect(&desk.compositor), THREAD);
    desk.compositor.with(|state| state.set_yolo_mode(true));
    let mut authority = desk.ask_for_a_check();
    silent(&mut authority);
    assert!(desk.check().unwrap().shows);
}

#[test]
fn a_locked_desktop_shows_no_check_and_a_lock_ends_the_one_that_shows() {
    let desk = Desk::start();
    let mut waiting = desk.ask_for_a_check();
    type_text(&desk.compositor, "crowbar");
    desk.compositor.with(|state| state.lock("test"));
    assert_eq!(waiting.frame().unwrap(), CANCELLED);
    assert_eq!(desk.check(), None);

    let mut asker = desk.authority();
    asker.send(CHECK);
    assert_eq!(asker.frame().unwrap(), LOCKED);

    desk.compositor.with(State::unlock);
    assert_eq!(desk.check(), None);
    asker.send(CHECK);
    assert_eq!(wait_for_check(&desk.compositor).dots, 0);
}

#[test]
fn a_lock_while_a_password_is_checked_leaves_nothing_to_pass() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    desk.enter("crowbar");
    assert_eq!(authority.frame().unwrap(), password("crowbar"));
    desk.compositor.with(|state| {
        state.lock("test");
        state.unlock();
    });
    assert_eq!(authority.frame().unwrap(), CANCELLED);
    authority.send(PASSED);
    assert!(authority.frame().unwrap().contains("no password is being checked"));
}

#[test]
fn an_ask_goes_in_front_and_what_was_typed_is_gone_when_the_check_shows_again() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    type_text(&desk.compositor, "crow");
    let mut rh = RootHelperClient::connect(&desk.root_helper);
    rh.send(&person_ask("front", &install_act("jq")));
    let ask = wait_for_ask(&desk.compositor);
    assert!(!desk.check().unwrap().shows);
    let screen = desk.compositor.screen(0);
    assert_eq!(
        screen.pixel(ask.card_rect.x + ask.card_rect.width / 2, ask.card_rect.y + 1),
        Some(ASK_AUTHORITY_MARK)
    );
    desk.enter("bar");
    silent(&mut authority);
    press(&desk.compositor, KEY_ESC);
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&desk.compositor);
    silent(&mut authority);

    assert_eq!(wait_for_check(&desk.compositor).dots, 0);
    desk.enter("crowbar");
    assert_eq!(authority.frame().unwrap(), password("crowbar"));
}

#[test]
fn a_check_waits_behind_an_ask_that_shows_first_the_persons_or_a_threads() {
    let desk = Desk::start();
    let mut rh = RootHelperClient::connect(&desk.root_helper);
    let _drawer = open_drawer(&desk.compositor);
    press_on_drawer(&desk.compositor);
    for thread in [false, true] {
        if thread {
            send_thread_ask(&mut rh, "first", "t-1", &install_act("jq"));
        } else {
            rh.send(&person_ask("first", &install_act("jq")));
        }
        wait_for_ask(&desk.compositor);
        let mut authority = desk.authority();
        authority.send(CHECK);
        silent(&mut authority);
        assert!(!desk.check().unwrap().shows);
        press(&desk.compositor, KEY_ESC);
        assert!(rh.recv().contains(r#""decision":"no""#));
        wait_for_check(&desk.compositor);
        press(&desk.compositor, KEY_ESC);
        assert_eq!(authority.frame().unwrap(), CANCELLED);
    }
}

#[test]
fn a_threads_ask_waits_while_a_check_is_open_and_no_app_hears_the_password() {
    let desk = Desk::start();
    let _drawer = open_drawer_beside_work(&desk.compositor);
    let mut app = desk.app_with_the_keyboard();
    let mut authority = desk.ask_for_a_check();
    type_text(&desk.compositor, "crow");
    let mut rh = RootHelperClient::connect(&desk.root_helper);
    send_thread_ask(&mut rh, "midway", "t-1", &install_act("jq"));
    let deadline = Instant::now() + WAIT;
    while desk
        .compositor
        .with(|state| state.ask_waiting_threads_for_tests())
        .is_empty()
    {
        assert!(Instant::now() < deadline, "the thread's ask never came");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(desk.check().unwrap().shows);
    desk.enter("bar");
    assert_eq!(authority.frame().unwrap(), password("crowbar"));

    drop(authority);
    desk.wait_until("the card does not say that the app left", |_| desk.says(LEFT));
    let mut next = desk.authority();
    next.send(CHECK);
    desk.wait_until("the next check does not show", |check| {
        check.is_some_and(|check| check.shows) && !desk.says(LEFT)
    });
    desk.enter("crowbar");
    assert_eq!(next.frame().unwrap(), password("crowbar"));
    assert_eq!(keys_heard(&mut app), [0; 0]);

    next.send(PASSED);
    assert_eq!(next.frame().unwrap(), OK);
    assert_eq!(wait_for_ask(&desk.compositor).id, "midway");
}

#[test]
fn when_the_asker_leaves_midway_no_app_hears_the_rest_of_the_password() {
    for (typed, behind_an_ask, enter) in [
        ("crow", false, true),
        ("", false, true),
        ("crow", false, false),
        ("crow", true, true),
    ] {
        let desk = Desk::start();
        let mut app = desk.app_with_the_keyboard();
        let authority = desk.ask_for_a_check();
        type_text(&desk.compositor, typed);
        let front = behind_an_ask.then(|| {
            let mut rh = RootHelperClient::connect(&desk.root_helper);
            rh.send(&person_ask("front", &install_act("jq")));
            wait_for_ask(&desk.compositor);
            rh
        });
        let waiting = Instant::now();
        drop(authority);
        desk.wait_until("the card does not say that the app left", |_| desk.says(LEFT));
        drop(front);
        wait_for_no_ask(&desk.compositor);
        assert_eq!(desk.check().unwrap().dots, 0);
        type_text(&desk.compositor, "bar");
        assert!(desk.check().unwrap().shows);
        if enter {
            press(&desk.compositor, KEY_ENTER);
            assert_eq!(desk.check(), None);
        } else {
            desk.wait_until("the card stays when no more is typed", |check| check.is_none());
            assert!(waiting.elapsed() >= Duration::from_secs(3));
        }
        assert_eq!(keys_heard(&mut app), [0; 0]);
        press(&desk.compositor, KEY_A);
        assert_eq!(keys_heard(&mut app), [KEY_A, KEY_A]);
    }
}

#[test]
fn a_check_that_was_left_before_the_person_saw_it_never_shows() {
    let desk = Desk::start();
    let _drawer = open_drawer_beside_work(&desk.compositor);
    let mut app = desk.app_with_the_keyboard();
    let mut rh = RootHelperClient::connect(&desk.root_helper);
    send_thread_ask(&mut rh, "first", "t-1", &install_act("jq"));
    wait_for_ask(&desk.compositor);
    let mut authority = desk.authority();
    authority.send(CHECK);
    desk.wait_until("no check waits", |check| check.is_some());
    drop(authority);
    desk.wait_until("a check nobody saw waits on", |check| check.is_none());
    drop(rh);
    wait_for_no_ask(&desk.compositor);
    type_text(&desk.compositor, "a");
    assert_eq!(desk.check(), None);
    assert_eq!(keys_heard(&mut app), [KEY_A, KEY_A]);
}

#[test]
fn typing_keeps_the_card_of_a_check_that_was_left_for_ten_seconds_at_most() {
    let desk = Desk::start();
    let mut app = desk.app_with_the_keyboard();
    let authority = desk.ask_for_a_check();
    type_text(&desk.compositor, "crow");
    let left = Instant::now();
    drop(authority);
    desk.wait_until("the card does not say that the app left", |_| desk.says(LEFT));
    while desk.check().is_some() {
        assert!(left.elapsed() < Duration::from_secs(20), "typing keeps the card");
        assert_eq!(keys_heard(&mut app), [0; 0]);
        press(&desk.compositor, KEY_BACKSPACE);
        thread::sleep(Duration::from_millis(200));
    }
    assert!(left.elapsed() >= Duration::from_secs(10), "{:?}", left.elapsed());
}

#[test]
fn a_check_that_comes_in_the_turn_a_left_card_closes_shows_and_is_answered() {
    let desk = Desk::start();
    let mut next = desk.authority();
    next.send(AGAIN);
    assert!(next.frame().unwrap().contains("no password is being checked"));
    drop(desk.ask_for_a_check());
    desk.wait_until("the card does not say that the app left", |_| desk.says(LEFT));
    desk.in_the_turn_after(Duration::from_millis(3200), || next.send(CHECK));
    wait_for_check(&desk.compositor);
    assert!(!desk.says(LEFT));
    desk.enter("crowbar");
    assert_eq!(next.frame().unwrap(), password("crowbar"));
}

#[test]
fn a_key_in_the_turn_a_left_card_closes_keeps_it_three_more_seconds() {
    let desk = Desk::start();
    let mut app = desk.app_with_the_keyboard();
    drop(desk.ask_for_a_check());
    desk.wait_until("the card does not say that the app left", |_| desk.says(LEFT));
    desk.in_the_turn_after(Duration::from_millis(3200), || {
        desk.compositor.key(KEY_BACKSPACE, true);
    });
    let typed = Instant::now();
    desk.compositor.key(KEY_BACKSPACE, false);
    press(&desk.compositor, KEY_A);
    assert_eq!(keys_heard(&mut app), [0; 0]);
    desk.wait_until("the card stays when no more is typed", |check| check.is_none());
    assert!(typed.elapsed() >= Duration::from_secs(3), "{:?}", typed.elapsed());
}

#[test]
fn backspace_pressed_again_in_the_turn_it_would_repeat_erases_once() {
    let desk = Desk::start();
    let _authority = desk.ask_for_a_check();
    let mut shell = Control::connect(&desk.compositor);
    shell.send(r#"{"op":"configure_input","repeat_delay":1000}"#);
    shell.frame().unwrap();
    type_text(&desk.compositor, "crowbar");
    desk.compositor.key(KEY_BACKSPACE, true);
    desk.in_the_turn_after(Duration::from_millis(1200), || {
        desk.compositor.with(|state| {
            state.handle_key(KEY_BACKSPACE, false, 1);
            state.handle_key(KEY_BACKSPACE, true, 2);
        });
    });
    assert_eq!(desk.check().unwrap().dots, 5);
    desk.compositor.key(KEY_BACKSPACE, false);
}

#[test]
fn a_check_that_no_display_shows_takes_no_password_and_no_app_hears_the_keys() {
    const WAYS: [&str; 4] = ["no display", "unplugged", "covered at first", "covered midway"];
    for way in WAYS {
        let desk = Desk::start();
        let mut app = desk.app_with_the_keyboard();
        let gone = move |state: &mut State| {
            if way.starts_with("covered") {
                state.ask_set_covered(true);
            } else {
                let number = state.outputs()[0].number;
                state.remove_output(number);
            }
        };
        let mut authority = if way == "unplugged" || way == "covered midway" {
            let authority = desk.ask_for_a_check();
            type_text(&desk.compositor, "crow");
            desk.compositor.with(gone);
            authority
        } else {
            desk.compositor.with(gone);
            let mut authority = desk.authority();
            authority.send(CHECK);
            authority
        };
        silent(&mut authority);
        desk.enter("bar");
        silent(&mut authority);
        desk.compositor.with(move |state| {
            if way.starts_with("covered") {
                state.ask_set_covered(false);
            } else {
                state.add_output("BACK-1", OUTPUT_SIZE, 60_000);
            }
        });
        assert_eq!(wait_for_check(&desk.compositor).dots, 0, "{way}");
        desk.enter("crowbar");
        assert_eq!(authority.frame().unwrap(), password("crowbar"), "{way}");
        authority.send(AGAIN);
        wait_for_check(&desk.compositor);
        desk.compositor.with(gone);
        press(&desk.compositor, KEY_ESC);
        assert_eq!(authority.frame().unwrap(), CANCELLED, "{way}");
        assert_eq!(keys_heard(&mut app), [0; 0], "{way}");
    }
}

#[test]
fn a_check_that_comes_out_from_behind_an_ask_ends_a_window_move() {
    for drawer_goes in [false, true] {
        let desk = Desk::start();
        let drawer = open_drawer_beside_work(&desk.compositor);
        let _app = desk.app_with_the_keyboard();
        let mut rh = RootHelperClient::connect(&desk.root_helper);
        send_thread_ask(&mut rh, "first", "t-1", &install_act("jq"));
        wait_for_ask(&desk.compositor);
        let mut authority = desk.authority();
        authority.send(CHECK);
        desk.wait_until("no check waits", |check| check.is_some());
        assert!(!desk.check().unwrap().shows);

        let place = || desk.compositor.with(|state| state.window_rects()[0]);
        let before = place();
        desk.compositor.pointer(100, 100);
        desk.compositor.key(KEY_SUPER, true);
        desk.compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
        desk.compositor.pointer(120, 120);
        let moved = place();
        assert_ne!(moved, before);
        let kept = if drawer_goes {
            drop(drawer);
            (Some(rh), None)
        } else {
            drop(rh);
            (None, Some(drawer))
        };
        wait_for_check(&desk.compositor);
        desk.compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
        desk.compositor.key(KEY_SUPER, false);
        press(&desk.compositor, KEY_ESC);
        assert_eq!(authority.frame().unwrap(), CANCELLED);
        desk.compositor.pointer(200, 200);
        assert_eq!(place(), moved, "with the drawer gone: {drawer_goes}");
        drop(kept);
    }
}

#[test]
fn the_check_goes_when_the_unlock_helper_does_and_one_shows_at_a_time() {
    let desk = Desk::start();
    let authority = desk.ask_for_a_check();
    let mut second = desk.authority();
    second.send(CHECK);
    assert!(second.frame().unwrap().contains("another identity check is open"));
    second.send(PASSED);
    assert!(second.frame().unwrap().contains("no password is being checked"));
    assert!(desk.check().unwrap().shows);
    type_text(&desk.compositor, "crow");
    drop(authority);
    desk.wait_until("the check outlived the unlock helper", |_| desk.says(LEFT));
    second.send(CHECK);
    desk.wait_until("a check that was left keeps the next away", |_| {
        desk.check().is_some() && !desk.says(LEFT)
    });
    assert_eq!(wait_for_check(&desk.compositor).dots, 0);
    desk.enter("crowbar");
    assert_eq!(second.frame().unwrap(), password("crowbar"));
}

#[test]
fn no_app_hears_the_password_or_pictures_the_check() {
    let desk = Desk::start();
    let mut app = desk.compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("app", "test.app", (900, 600), 0xff20_8040).unwrap();
    desk.compositor.click(80, 80);
    keys_heard(&mut app);
    let whole = Rect::new(0, 0, OUTPUT_SIZE.0, OUTPUT_SIZE.1);

    let mut authority = desk.ask_for_a_check();
    app.roundtrip().unwrap();
    assert_eq!(app.take_keys().unwrap(), vec![KeyEvent::Leave]);
    let card = desk.check().unwrap().card_rect;
    let empty = screencopy(&desk.compositor, whole);
    let middle = (card.y + card.height / 2) * whole.width + card.x + card.width / 2;
    assert_eq!(empty[middle as usize] & 0x00ff_ffff, 0x0020_8040);
    type_text(&desk.compositor, "crowbar");
    assert_eq!(screencopy(&desk.compositor, whole), empty);
    press(&desk.compositor, KEY_ENTER);
    authority.frame().unwrap();
    authority.send(PASSED);
    authority.frame().unwrap();
    app.roundtrip().unwrap();
    assert_eq!(app.take_keys().unwrap(), vec![KeyEvent::Enter { keys: Vec::new() }]);
    press(&desk.compositor, KEY_A);
    assert_eq!(keys_heard(&mut app), [KEY_A, KEY_A]);
}

#[test]
fn the_field_edits_as_the_person_expects() {
    let desk = Desk::start();
    let mut authority = desk.ask_for_a_check();
    type_text(&desk.compositor, "crowbar");
    press(&desk.compositor, KEY_BACKSPACE);
    assert_eq!(desk.check().unwrap().dots, 6);
    desk.compositor.key(KEY_CTRL, true);
    press(&desk.compositor, KEY_A);
    assert_eq!(desk.check().unwrap().dots, 6);
    press(&desk.compositor, KEY_BACKSPACE);
    desk.compositor.key(KEY_CTRL, false);
    assert_eq!(desk.check().unwrap().dots, 0);

    type_text(&desk.compositor, "crowbar");
    desk.compositor.key(KEY_BACKSPACE, true);
    let deadline = Instant::now() + WAIT;
    while desk.check().unwrap().dots > 0 {
        assert!(Instant::now() < deadline, "a held Backspace erased no more");
        thread::sleep(Duration::from_millis(10));
    }
    desk.compositor.key(KEY_BACKSPACE, false);

    desk.compositor.key(KEY_SUPER, true);
    press(&desk.compositor, KEY_A);
    desk.compositor.key(KEY_SUPER, false);
    assert_eq!(desk.check().unwrap().dots, 0);
    press(&desk.compositor, KEY_CAPS);
    type_text(&desk.compositor, "crow");
    assert!(desk.says("Caps Lock is on."));
    press(&desk.compositor, KEY_CAPS);
    type_text(&desk.compositor, "bar");
    assert!(!desk.says("Caps Lock is on."));
    press(&desk.compositor, KEY_ENTER);
    assert_eq!(authority.frame().unwrap(), password("CROWbar"));
}

#[test]
fn what_the_app_says_forges_no_line_and_is_cut() {
    let desk = Desk::start();
    let mut authority = desk.authority();
    let says = format!("Fulcrum\\nYour password\\u202e{}", "x".repeat(400));
    authority.send(&CHECK.replace("Foot wants to use your passwords", &says));
    let check = wait_for_check(&desk.compositor);
    let shown = check
        .texts
        .iter()
        .find(|(text, ..)| text.starts_with("Fulcrum"))
        .unwrap()
        .0
        .clone();
    assert!(
        shown.starts_with("Fulcrum\\u{000A}Your password\\u{202E}xxx"),
        "{shown}"
    );
    assert_eq!(shown.chars().count(), 160);
    assert!(shown.ends_with('\u{2026}'));
}

#[test]
fn a_check_with_other_fields_or_words_out_of_bounds_is_refused() {
    let desk = Desk::start();
    let mut authority = desk.authority();
    for refused in [
        r#"{"op":"check"}"#.to_string(),
        r#"{"op":"check","app":"1Password"}"#.to_string(),
        r#"{"op":"check","app":"","sentence":"It is you."}"#.to_string(),
        r#"{"op":"check","app":7,"sentence":"It is you."}"#.to_string(),
        r#"{"op":"check","app":"1Password","sentence":"It is you.","password":"crowbar"}"#.to_string(),
        format!(r#"{{"op":"check","app":"{}","sentence":"It is you."}}"#, "x".repeat(21)),
        r#"{"op":"check_again"}"#.to_string(),
        r#"{"op":"check_passed","app":"1Password"}"#.to_string(),
    ] {
        authority.send(&refused);
        let reply = authority.frame().unwrap();
        assert!(reply.starts_with(r#"{"reply":"error""#), "{refused}: {reply}");
        assert_eq!(desk.check(), None, "{refused}");
    }
}

fn inside(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

fn holds_its_floors(check: &IdentityCheckTestState, region: Rect, case: &str) {
    assert!(inside(check.card_rect, region), "{case}: {check:?}");
    let buttons = [
        ("Cancel", "Esc", check.cancel_rect),
        ("Continue", "Enter", check.continue_rect),
    ];
    assert!(!buttons[0].2.overlaps(&buttons[1].2), "{case}: {check:?}");
    for (index, (text, rect, type_size)) in check.texts.iter().enumerate() {
        assert!(*type_size >= 12.0, "{case}: {text} is under 12 logical pixels");
        assert!(inside(*rect, check.card_rect), "{case}: {text} is clipped");
        for (other, beside, _) in &check.texts[index + 1..] {
            assert!(!rect.overlaps(beside), "{case}: {text} overlaps {other}");
        }
        for (word, key, button) in buttons {
            assert!(
                text == word || text == key || !rect.overlaps(&button),
                "{case}: {text} runs over {word}"
            );
        }
    }
    for word in ["Your CrowbarOS password", "Continue", "Cancel"] {
        assert!(check.texts.iter().any(|(text, ..)| text == word), "{case}: no {word}");
    }
}

#[test]
fn the_card_holds_its_floors_at_every_size_and_scale() {
    let longest = "W".repeat(20);
    for ((size, scale), app) in [
        ((1280, 800), 120),
        ((1280, 800), 360),
        ((480, 600), 120),
        ((480, 600), 240),
        ((640, 480), 120),
    ]
    .into_iter()
    .flat_map(|display| ["1Password", longest.as_str()].map(|app| (display, app)))
    {
        let case = format!("{size:?} at {scale}, {app}");
        let desk = Desk::start();
        let (left, top) = desk.compositor.with(move |state| {
            let first = state.outputs()[0].number;
            let output = state.add_output("SMALL-1", size, 60_000);
            state.remove_output(first);
            state.set_output_scale(output, scale).unwrap();
            let (x, y) = state.outputs()[0].position;
            state.pointer_moved(f64::from(x), f64::from(y));
            (x, y)
        });
        let region = Rect::new(left, top, size.0 * 120 / scale as i32, size.1 * 120 / scale as i32);
        let mut authority = desk.authority();
        authority.send(&CHECK.replacen("1Password", app, 1));
        let first = wait_for_check(&desk.compositor);
        let holds = |status: &str| {
            assert!(desk.says(status), "{case}: no {status}: {:?}", desk.check());
            let check = desk.check().unwrap();
            assert_eq!(check.card_rect, first.card_rect, "{case}: the card moved for {status}");
            holds_its_floors(&check, region, &format!("{case}, {status}"));
        };
        holds("Your CrowbarOS password");
        press(&desk.compositor, KEY_CAPS);
        holds("Caps Lock is on.");
        desk.enter("wrong");
        holds("Checking\u{2026}");
        authority.frame().unwrap();
        authority.send(AGAIN);
        wait_for_check(&desk.compositor);
        holds("Wrong password. Caps Lock is on.");
        press(&desk.compositor, KEY_CAPS);
        holds("Wrong password. Try again.");
        drop(authority);
        let stopped = format!("{app} stopped asking.");
        desk.wait_until("the card does not say that the app left", |_| desk.says(&stopped));
        holds(&stopped);
    }
}

#[test]
fn the_card_never_wears_the_authority_mark_in_any_palette() {
    let desk = Desk::start();
    let whole = Rect::new(0, 0, OUTPUT_SIZE.0, OUTPUT_SIZE.1);
    for canvas in ["#0b1118", "#f6f8fc", "#111111"] {
        let mut shell = Control::connect(&desk.compositor);
        shell.ask(&format!(
            r##"{{"op":"set_theme","focused":"#1f6feb","unfocused":"#39424e","background":"{canvas}"}}"##
        ));
        let _authority = desk.ask_for_a_check();
        let screen = desk.compositor.screen(0);
        let amber = |rect: Rect| {
            (rect.y..rect.y + rect.height)
                .flat_map(|y| (rect.x..rect.x + rect.width).map(move |x| (x, y)))
                .filter(|(x, y)| screen.pixel(*x, *y) == Some(ASK_AUTHORITY_MARK))
                .count()
        };
        assert_eq!(amber(whole), 0, "{canvas}");
        if let Some(folder) = std::env::var_os("CROWBAR_CARD_PICTURES") {
            let mut picture = format!("P6 {} {} 255\n", screen.width, screen.height).into_bytes();
            for pixel in &screen.pixels {
                picture.extend_from_slice(&pixel.to_be_bytes()[1..]);
            }
            std::fs::write(PathBuf::from(folder).join(format!("{}.ppm", &canvas[1..])), picture).unwrap();
        }
        press(&desk.compositor, KEY_ESC);
    }
}

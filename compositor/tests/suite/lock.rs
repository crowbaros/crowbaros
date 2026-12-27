//! Lock: while the session is locked, the
//! shell's lock screen is all that is drawn and all that gets input.

use crate::common;

use std::{
    collections::{HashMap, VecDeque},
    io::Write,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use common::{
    Compositor, WAIT, another_uid,
    control::{Control, VERSION},
    dice::Dice,
    own_uid,
};
use crowbar_compositor::{
    InputSource, State,
    backend::{Backend, Drawn},
    image::Image,
    lock::{LOCK_SCREEN_HELD_WITHIN, LOCK_SHOWN_WITHIN, LOCKED_BACKGROUND},
};
use crowbar_probe::{Client, KeyEvent, LayerRequest, LayerWindow};
use fulcrum_wire::{
    Arg,
    protocol::{
        wayland::wl_surface,
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{self, keyboard_interactivity},
    },
};

use super::layers::bind_the_last_output;

const RED: u32 = 0xffc0_2020;
const BLUE: u32 = 0xff20_20c0;
const KEY_A: u32 = 30;
const KEY_2: u32 = 3;
const KEY_SUPER: u32 = 125;
const KEY_CTRL: u32 = 29;
const KEY_ALT: u32 = 56;
const KEY_ENTER: u32 = 28;

/// The shell's lock screen over the whole of the first output, taking the
/// keyboard.
fn lock_screen(shell: &mut Client) -> u32 {
    shell.listen_to_keyboard().unwrap();
    let layer = shell
        .open_layer(
            LayerRequest {
                namespace: crowbar_compositor::lock::LOCK_NAMESPACE,
                layer: 3,
                anchor: 1 | 2 | 4 | 8,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 1,
            },
            BLUE,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    layer.surface
}

/// An app's window at 48,48 that has the keyboard.
fn focused_window(compositor: &Compositor) -> Client {
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    client.open_toplevel("app", "test.app", (200, 100), RED).unwrap();
    compositor.click(60, 60);
    client.roundtrip().unwrap();
    client.take_keys().unwrap();
    client
}

fn pressed(client: &mut Client) -> Vec<u32> {
    client
        .take_keys()
        .unwrap()
        .into_iter()
        .filter_map(|event| match event {
            KeyEvent::Key { key, pressed: true } => Some(key),
            _ => None,
        })
        .collect()
}

#[test]
fn locked_the_lock_screen_is_all_that_shows_and_all_that_hears() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut client = focused_window(&compositor);

    control.send(r#"{"op":"lock"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(LOCKED_BACKGROUND),
        "the window shows"
    );

    let mut shell = compositor.shell();
    lock_screen(&mut shell);
    assert_eq!(compositor.screen(0).pixel(60, 60), Some(BLUE));
    shell.take_keys().unwrap();

    compositor.click(60, 60);
    compositor.chord(&[KEY_SUPER, KEY_2]);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    shell.roundtrip().unwrap();
    client.roundtrip().unwrap();
    assert_eq!(pressed(&mut shell), [KEY_SUPER, KEY_A], "the lock screen took no text");
    assert!(pressed(&mut client).is_empty(), "a window heard a key while locked");
    assert_eq!(compositor.with(|state| state.workspace()), 1, "a chord acted");

    control.send(r#"{"op":"unlock"}"#);
    assert_eq!(control.message(), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    client.roundtrip().unwrap();
    assert_eq!(pressed(&mut client), [KEY_A]);
}

#[test]
fn the_session_locks_itself_when_idle_unless_a_shown_surface_inhibits_it() {
    let compositor = Compositor::start();
    compositor.with(|state| state.lock_after_idle(Some(Duration::from_millis(100))));
    let deadline = Instant::now() + WAIT;
    while !compositor.with(|state| state.locked()) {
        assert!(Instant::now() < deadline, "idle did not lock");
        std::thread::sleep(Duration::from_millis(5));
    }

    compositor.with(|state| {
        state.lock_after_idle(None);
        state.unlock();
    });
    let mut client = compositor.app();
    let window = client.open_toplevel("video", "test.video", (200, 100), RED).unwrap();
    let manager = client
        .bind(
            fulcrum_wire::protocol::idle_inhibit_unstable_v1::zwp_idle_inhibit_manager_v1::NAME,
            1,
        )
        .unwrap();
    let inhibitor = client.new_id(fulcrum_wire::protocol::idle_inhibit_unstable_v1::zwp_idle_inhibitor_v1::NAME);
    client
        .request(
            manager,
            fulcrum_wire::protocol::idle_inhibit_unstable_v1::zwp_idle_inhibit_manager_v1::Request::CreateInhibitor {
                id: inhibitor,
                surface: fulcrum_wire::ObjectId(window.surface),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.with(|state| state.lock_after_idle(Some(Duration::from_millis(100))));
    std::thread::sleep(Duration::from_millis(400));

    assert!(
        !compositor.with(|state| state.locked()),
        "a shown inhibitor did not hold it"
    );
}

/// How long the idle tests leave the session before it locks itself.
const IDLE: Duration = Duration::from_millis(200);

fn turn_until_locked(state: &mut State) {
    let give_up = Instant::now() + Duration::from_secs(10);
    while !state.locked() {
        assert!(Instant::now() < give_up, "idle did not lock");
        state.turn(Some(Duration::from_secs(1))).unwrap();
    }
}

/// Whether the loop sleeps through a whole turn of twice the idle time:
/// nothing is ready, and no timer runs out.
fn sleeps(state: &mut State) -> bool {
    let started = Instant::now();
    state.turn(Some(IDLE * 2)).unwrap();
    started.elapsed() >= IDLE * 2
}

#[test]
fn the_loop_sleeps_once_the_session_locked_itself_and_unlock_starts_the_timer_again() {
    let mut state = State::new().unwrap();
    state.lock_after_idle(Some(IDLE));
    turn_until_locked(&mut state);
    assert!(sleeps(&mut state), "the loop woke while the session was locked");

    // Already idle > IDLE before unlock, so >= IDLE elapsed proves the timer reset on unlock.
    let unlocked = Instant::now();
    state.unlock();
    turn_until_locked(&mut state);
    assert!(unlocked.elapsed() >= IDLE, "the session locked before it was idle");
    assert!(
        sleeps(&mut state),
        "the loop woke after the session locked itself again"
    );
}

#[test]
fn no_idle_timer_runs_while_the_session_is_locked_by_other_means() {
    let mut state = State::new().unwrap();
    state.lock_after_idle(Some(IDLE));
    state.lock("test");
    assert!(sleeps(&mut state), "the loop woke for the timer set before the lock");
    state.unlock();
    turn_until_locked(&mut state);

    let mut state = State::new().unwrap();
    state.lock("test");
    state.lock_after_idle(Some(IDLE));
    assert!(sleeps(&mut state), "the loop woke for a timer set while locked");
    state.unlock();
    turn_until_locked(&mut state);
}

#[test]
fn the_confirm_chord_neither_locks_nor_unlocks_and_no_client_hears_its_enter() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut client = focused_window(&compositor);

    compositor.chord(&[KEY_CTRL, KEY_ALT, KEY_ENTER]);
    client.roundtrip().unwrap();
    let keys = pressed(&mut client);
    assert!(!keys.contains(&KEY_ENTER), "a client heard the chord's Enter: {keys:?}");
    assert!(!compositor.with(|state| state.locked()), "the chord locked");

    control.send(r#"{"op":"lock"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    let mut shell = compositor.shell();
    lock_screen(&mut shell);
    shell.take_keys().unwrap();
    compositor.chord(&[KEY_CTRL, KEY_ALT, KEY_ENTER]);
    shell.roundtrip().unwrap();
    let keys = pressed(&mut shell);
    assert!(
        !keys.contains(&KEY_ENTER),
        "the lock screen heard the chord's Enter: {keys:?}"
    );
    assert!(compositor.with(|state| state.locked()), "the chord unlocked");

    control.send(r#"{"op":"snapshot"}"#);
    let reply = control.message();
    assert!(reply.starts_with(r#"{"reply":"snapshot""#), "{reply}");
}

/// The unlock authority, listening at `authority` in the compositor's
/// directory, from `uid`.
fn with_authority(compositor: &Compositor, uid: u32) -> std::path::PathBuf {
    let path = compositor.dir.join("authority");
    let socket = path.clone();
    compositor.with(move |state| state.listen_for_unlock_authority(&socket, uid).unwrap());
    path
}

#[test]
fn once_there_is_an_unlock_authority_only_its_word_unlocks() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut authority = Control::at(&with_authority(&compositor, own_uid()));
    let mut client = focused_window(&compositor);

    authority.send(r#"{"op":"lock"}"#);
    assert_eq!(authority.message(), r#"{"reply":"ok"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);

    control.send(r#"{"op":"unlock"}"#);
    let refused = control.message();
    assert!(refused.starts_with(r#"{"reply":"error""#), "{refused}");
    assert!(compositor.with(|state| state.locked()), "the shell unlocked");

    authority.send(r#"{"op":"snapshot"}"#);
    assert!(
        authority.message().starts_with(r#"{"reply":"error""#),
        "the authority took a snapshot"
    );
    authority.send(r#"{"op":"unlock","by":"me"}"#);
    assert!(
        authority.message().starts_with(r#"{"reply":"error""#),
        "an unlock took a field"
    );

    authority.send(r#"{"op":"unlock"}"#);
    assert_eq!(authority.message(), r#"{"reply":"ok"}"#);
    assert_eq!(control.message(), r#"{"event":"unlocked"}"#);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    client.roundtrip().unwrap();
    assert_eq!(pressed(&mut client), [KEY_A], "the window lost the keyboard");
}

#[test]
fn the_unlock_authority_takes_its_user_id_and_no_other() {
    let compositor = Compositor::start();
    let mut impostor = Control::silent(&with_authority(&compositor, another_uid()));
    compositor.with(|state| state.lock("test"));

    // Compositor may have closed the socket before write, making try_send fail.
    for message in [VERSION, r#"{"op":"unlock"}"#] {
        impostor.try_send(message).ok();
    }
    assert!(
        impostor.closed_without_a_word(),
        "the compositor answered a peer that is not the authority, or left it open"
    );
    assert!(compositor.with(|state| state.locked()), "an impostor unlocked");
}

/// The unlock authority's socket speaks as the shell's control channel
/// does: frames, the version first, and no frame past the limit.
#[test]
fn the_unlock_authority_states_the_version_first_or_is_closed() {
    let compositor = Compositor::start();
    let path = with_authority(&compositor, own_uid());
    compositor.with(|state| state.lock("test"));

    let mut authority = Control::silent(&path);
    authority.send(VERSION);
    authority.send(r#"{"op":"lock"}"#);
    assert_eq!(authority.frame().as_deref(), Some(VERSION));
    assert_eq!(authority.frame().as_deref(), Some(r#"{"reply":"ok"}"#));

    for first in [r#"{"op":"unlock"}"#, r#"{"version":2}"#] {
        let mut authority = Control::silent(&path);
        authority.send(first);
        authority.try_send(r#"{"op":"unlock"}"#).ok();
        assert!(authority.closed_without_a_word(), "{first} was answered, or left open");
    }
    // Unframed newline JSON fails because its first 4 bytes decode as an oversized length.
    let mut authority = Control::silent(&path);
    authority.stream.write_all(b"{\"op\":\"unlock\"}\n").unwrap();
    assert!(authority.closed_without_a_word(), "a line was answered, or left open");
    let mut authority = Control::at(&path);
    authority.stream.write_all(&[0, 0, 0x10, 0x01]).unwrap();
    assert!(
        authority.closed_without_a_word(),
        "a frame past the limit was answered, or left open"
    );
    assert!(compositor.with(|state| state.locked()), "a refused peer unlocked");

    let mut authority = Control::at(&path);
    authority.send(r#"{"op":"unlock"}"#);
    assert_eq!(authority.frame().as_deref(), Some(r#"{"reply":"ok"}"#));
    assert!(!compositor.with(|state| state.locked()));
}

#[test]
fn a_session_started_locked_shows_and_gives_nothing_before_the_lock_screen() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.lock("start");
        state.add_output("TEST-1", (640, 480), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    client.open_toplevel("app", "test.app", (200, 100), RED).unwrap();
    compositor.click(60, 60);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    client.roundtrip().unwrap();

    assert!(pressed(&mut client).is_empty(), "a window heard a key before unlock");
    assert_eq!(
        compositor.screen(0).pixel(60, 60),
        Some(LOCKED_BACKGROUND),
        "the window shows"
    );
    let mut shell = compositor.shell();
    lock_screen(&mut shell);
    assert_eq!(compositor.screen(0).pixel(60, 60), Some(BLUE));

    shell.take_keys().unwrap();
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    shell.roundtrip().unwrap();
    assert_eq!(pressed(&mut shell), [KEY_A], "the lock screen took no text");
}

/// Displays that show the frame sent to them only when the test flips them,
/// as a display controller does at its next vertical blank: the frame on its
/// way, and the frame shown, by output.
#[derive(Clone, Default)]
struct Displays(Arc<Mutex<HashMap<u64, Frames>>>);

#[derive(Default)]
struct Frames {
    on_its_way: Option<Image>,
    shown: Option<Image>,
}

impl Backend for Displays {
    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        let Some(image) = state.render_output(output) else {
            return Drawn::Nothing;
        };
        self.0.lock().unwrap().entry(output).or_default().on_its_way = Some(image);
        Drawn::Flip
    }
}

impl Displays {
    /// The `index`th display, or every display where `None`, shows the frame
    /// on its way to it, and the compositor hears so.
    fn flip(&self, compositor: &Compositor, index: Option<usize>) {
        let displays = self.clone();
        compositor.with(move |state| {
            let numbers: Vec<u64> = state.outputs().iter().map(|output| output.number).collect();
            for (at, number) in numbers.into_iter().enumerate() {
                if index.is_some_and(|index| index != at) {
                    continue;
                }
                let flipped = {
                    let mut frames = displays.0.lock().unwrap();
                    let frame = frames.entry(number).or_default();
                    frame.on_its_way.take().map(|image| frame.shown = Some(image)).is_some()
                };
                if flipped {
                    state.frame_shown(number);
                }
            }
        });
    }

    fn shown(&self, compositor: &Compositor) -> Vec<Option<Image>> {
        let displays = self.clone();
        compositor.with(move |state| {
            let frames = displays.0.lock().unwrap();
            state
                .outputs()
                .iter()
                .map(|output| frames.get(&output.number).and_then(|frame| frame.shown.clone()))
                .collect()
        })
    }
}

/// Two displays whose frames show when the test flips them, and a window
/// that has the keyboard, shown on both.
fn with_held_flips() -> (Compositor, Displays, Client) {
    let displays = Displays::default();
    let backend = displays.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", (640, 480), 60_000);
        state.add_output("TEST-2", (640, 480), 60_000);
        state.set_backend(backend);
    });
    let client = focused_window(&compositor);
    // Flush initial frames until the desktop is idle.
    for _ in 0..5 {
        displays.flip(&compositor, None);
    }
    (compositor, displays, client)
}

#[test]
fn a_lock_is_answered_only_once_every_display_shows_the_session_locked() {
    let (compositor, displays, _client) = with_held_flips();
    let mut authority = Control::at(&with_authority(&compositor, own_uid()));
    assert_ne!(
        displays.shown(&compositor)[0]
            .as_ref()
            .and_then(|image| image.pixel(60, 60)),
        Some(LOCKED_BACKGROUND),
        "the desktop did not show before the lock"
    );

    authority.send(r#"{"op":"lock"}"#);
    authority.send(r#"{"op":"snapshot"}"#);
    assert_eq!(authority.frame_within(Duration::from_millis(50)), None);
    displays.flip(&compositor, Some(0));
    assert_eq!(
        authority.frame_within(Duration::from_millis(50)),
        None,
        "answered while the second display showed the desktop"
    );

    displays.flip(&compositor, Some(1));
    assert_eq!(authority.message(), r#"{"reply":"ok"}"#);
    let after = authority.message();
    assert!(after.starts_with(r#"{"reply":"error""#), "{after}");
    for (index, shown) in displays.shown(&compositor).into_iter().enumerate() {
        let shown = shown.unwrap();
        assert!(
            shown.pixels.iter().all(|pixel| *pixel == LOCKED_BACKGROUND),
            "display {index} does not show the session locked"
        );
    }

    authority.send(r#"{"op":"lock"}"#);
    compositor.with(|_| ());
    compositor.with(|_| ());
    assert_eq!(
        authority.frame_within(Duration::from_millis(300)).as_deref(),
        Some(r#"{"reply":"ok"}"#)
    );
}

#[test]
fn a_display_that_never_shows_a_frame_holds_the_lock_reply_only_so_long() {
    const UNLOCK_HELPER_WAITS: Duration = Duration::from_secs(5);

    let (compositor, _displays, _client) = with_held_flips();
    let mut authority = Control::at(&with_authority(&compositor, own_uid()));

    let asked = Instant::now();
    authority.send(r#"{"op":"lock"}"#);
    assert_eq!(authority.message(), r#"{"reply":"ok"}"#);
    let waited = asked.elapsed();
    assert!(waited >= LOCK_SHOWN_WITHIN, "answered after {waited:?}");
    assert!(
        waited < UNLOCK_HELPER_WAITS,
        "answered after {waited:?}, when the unlock helper had given up"
    );
    assert!(compositor.with(|state| state.locked()));
}

#[test]
fn frame_materials_do_not_wake_or_repaint_locked_outputs_or_redirect_the_keyboard() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = focused_window(&compositor);
    let mut shell = compositor.shell();
    control.send(r#"{"op":"lock"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    let with_pointer = || compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    let apply = |control: &mut Control, request, expected| {
        let locked = with_pointer();
        let before = compositor.wait_until_still();
        assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
        assert_eq!(compositor.wait_until_still(), before);
        assert!(compositor.screen(0).pixels.iter().all(|&pixel| pixel == expected));
        assert_eq!(with_pointer(), locked);
    };
    apply(
        &mut control,
        include_str!("../fixtures/shell-control/set_frame_style.request.json"),
        LOCKED_BACKGROUND,
    );
    let overlay = lock_screen(&mut shell);
    apply(
        &mut control,
        r##"{"op":"set_frame_style","version":1,"focused":"#ee1144","unfocused":"#666666",
             "background":"#eeeeee","border":0,"radius":14,"shadow":12,"opacity":100,
             "cursor_family":"solid","cursor_size":48}"##,
        BLUE,
    );
    shell.take_keys().unwrap();
    compositor.chord(&[KEY_A]);
    shell.roundtrip().unwrap();
    app.roundtrip().unwrap();
    assert_eq!(pressed(&mut shell), [KEY_A]);
    assert!(pressed(&mut app).is_empty());
    control.send(r#"{"op":"unlock"}"#);
    assert_eq!(control.message(), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    shell.show(overlay, None).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(compositor.screen(0).pixel(120, 47), Some(0xffee_1144));
}

const SIZE: (i32, i32) = (640, 480);
const BTN_LEFT: u32 = 0x110;
const KEY_B: u32 = 48;
const COLORS: [u32; 3] = [BLUE, 0xff20_c020, 0xffc0_c020];
const LAUNCHER: u32 = 0xff80_20c0;
const NONE: u32 = keyboard_interactivity::NONE;
const EXCLUSIVE: u32 = keyboard_interactivity::EXCLUSIVE;

struct Listener {
    client: Client,
    keyboard_on: Option<u32>,
    pointer_on: Option<u32>,
}

impl Listener {
    fn new(mut client: Client) -> Self {
        client.listen_to_keyboard().unwrap();
        client.listen_to_pointer().unwrap();
        Listener {
            client,
            keyboard_on: None,
            pointer_on: None,
        }
    }

    fn keys(&mut self) -> Vec<(u32, KeyEvent)> {
        self.client.roundtrip().unwrap();
        let (heard, rest): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.client.events)
            .into_iter()
            .partition(|event| event.interface == "wl_keyboard");
        self.client.events = rest;
        heard
            .into_iter()
            .filter_map(|event| match (event.name, event.args.as_slice()) {
                ("enter", [_, Arg::Object(Some(surface)), Arg::Array(held)]) => {
                    assert_eq!(self.keyboard_on.replace(surface.0), None, "entered twice");
                    let keys = held.as_chunks::<4>().0.iter().map(|key| u32::from_ne_bytes(*key));
                    Some((surface.0, KeyEvent::Enter { keys: keys.collect() }))
                }
                ("leave", [_, Arg::Object(Some(surface))]) => {
                    assert_eq!(self.keyboard_on.take(), Some(surface.0), "left what it was not on");
                    Some((surface.0, KeyEvent::Leave))
                }
                ("key", [_, _, Arg::Uint(key), Arg::Uint(state)]) => Some((
                    self.keyboard_on.expect("a key with no surface to go to"),
                    KeyEvent::Key {
                        key: *key,
                        pressed: *state == 1,
                    },
                )),
                _ => None,
            })
            .collect()
    }

    fn pointer(&mut self) -> Vec<(u32, &'static str)> {
        let mut heard = Vec::new();
        for event in self.client.take_pointer_events().unwrap() {
            if matches!(event.name, "enter" | "leave") {
                let Some(Arg::Object(Some(surface))) = event.args.get(1) else {
                    panic!("an event names no surface: {event:?}");
                };
                if event.name == "enter" {
                    assert_eq!(self.pointer_on.replace(surface.0), None, "entered twice");
                } else {
                    assert_eq!(self.pointer_on, Some(surface.0), "left another surface");
                }
            }
            heard.push((
                self.pointer_on.expect("a pointer event with no surface to go to"),
                event.name,
            ));
            if event.name == "leave" {
                self.pointer_on = None;
            }
        }
        heard
    }
}

struct Room {
    compositor: Compositor,
    app: Listener,
    window: u32,
    shell: Listener,
    outputs: Vec<u32>,
}

impl Room {
    fn new(displays: usize) -> Self {
        let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
            state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        });
        let shell = Listener::new(compositor.shell());
        let app = Listener::new(compositor.app());
        let mut room = Room {
            compositor,
            app,
            window: 0,
            shell,
            outputs: Vec::new(),
        };
        for _ in 0..displays {
            room.plug();
        }
        room.window = room
            .app
            .client
            .open_toplevel("app", "test.app", (200, 100), RED)
            .unwrap()
            .surface;
        room.compositor.click(60, 60);
        room.app.keys();
        room.app.pointer();
        room
    }

    fn plug(&mut self) {
        self.compositor.with(|state| {
            let name = format!("TEST-{}", state.outputs().len() + 1);
            state.add_output(&name, SIZE, 60_000);
        });
        self.shell.client.roundtrip().unwrap();
        self.outputs.push(bind_the_last_output(&mut self.shell.client));
    }

    fn unplug(&mut self, display: usize) {
        self.outputs.remove(display);
        self.compositor.with(move |state| {
            let number = state.outputs()[display].number;
            state.remove_output(number);
        });
        self.shell.client.roundtrip().unwrap();
    }

    fn lock(&self) {
        self.compositor.with(|state| state.lock("test"));
    }

    fn unlock(&self) {
        self.compositor.with(State::unlock);
    }

    fn open(&mut self, display: usize, namespace: &str, keyboard: u32, color: u32) -> LayerWindow {
        self.shell
            .client
            .open_layer_on(
                Some(self.outputs[display]),
                LayerRequest {
                    namespace,
                    layer: 3,
                    anchor: 1 | 2 | 4 | 8,
                    size: (0, 0),
                    exclusive_zone: -1,
                    keyboard,
                },
                color,
            )
            .unwrap()
    }

    fn lock_surface(&mut self, display: usize, keyboard: u32) -> LayerWindow {
        self.open(
            display,
            crowbar_compositor::lock::LOCK_NAMESPACE,
            keyboard,
            COLORS[display],
        )
    }

    fn ask(&mut self, layer: LayerWindow, keyboard_interactivity: u32) {
        let request = zwlr_layer_surface_v1::Request::SetKeyboardInteractivity { keyboard_interactivity };
        self.shell.client.request(layer.layer_surface, request).unwrap();
        self.commit(layer);
    }

    fn commit(&mut self, layer: LayerWindow) {
        self.shell
            .client
            .request(layer.surface, wl_surface::Request::Commit)
            .unwrap();
        self.shell.client.roundtrip().unwrap();
    }

    fn paint(&mut self, layer: LayerWindow, color: u32) {
        let buffer = self.shell.client.shm_buffer(SIZE, color).unwrap();
        self.shell.client.show(layer.surface, Some(&buffer)).unwrap();
        self.shell.client.roundtrip().unwrap();
    }

    fn map_again(&mut self, layer: LayerWindow, color: u32) {
        self.shell.client.layer_sizes.remove(&layer.layer_surface);
        self.commit(layer);
        assert!(self.shell.client.layer_sizes.contains_key(&layer.layer_surface));
        self.paint(layer, color);
    }

    fn hide(&mut self, layer: LayerWindow) {
        self.shell.client.show(layer.surface, None).unwrap();
        self.shell.client.roundtrip().unwrap();
    }

    fn middle_of(&self, display: usize) -> (i32, i32) {
        self.compositor.with(move |state| {
            let (x, y) = state.outputs()[display].position;
            (x + SIZE.0 / 2, y + SIZE.1 / 2)
        })
    }

    fn click(&self, display: usize) {
        let (x, y) = self.middle_of(display);
        self.compositor.click(x, y);
    }

    fn shows(&self, display: usize) -> Vec<u32> {
        let mut colors = self.compositor.screen(display).pixels;
        colors.sort_unstable();
        colors.dedup();
        colors
    }

    fn typed_into(&mut self) -> Vec<u32> {
        self.shell.keys();
        self.app.keys();
        self.compositor.key(KEY_A, true);
        self.compositor.key(KEY_A, false);
        let app = self.app.keys();
        assert!(
            app.is_empty() || !self.compositor.with(|state| state.locked()),
            "an app heard keys while locked: {app:?}"
        );
        let mut into = Vec::new();
        for pair in self.shell.keys().chunks(2) {
            let key = |pressed| KeyEvent::Key { key: KEY_A, pressed };
            assert_eq!(pair, [(pair[0].0, key(true)), (pair[0].0, key(false))]);
            into.push(pair[0].0);
        }
        if !app.is_empty() {
            into.push(self.window);
        }
        into
    }
}

#[test]
fn every_display_shows_its_own_lock_surface_and_one_without_is_blank() {
    let mut room = Room::new(2);
    room.lock();
    let first = room.lock_surface(0, EXCLUSIVE);
    assert_eq!(room.shows(0), [COLORS[0]]);
    assert_eq!(room.shows(1), [LOCKED_BACKGROUND]);
    let second = room.lock_surface(1, NONE);
    assert_eq!([room.shows(0), room.shows(1)], [[COLORS[0]], [COLORS[1]]]);

    room.plug();
    assert_eq!(room.shows(2), [LOCKED_BACKGROUND], "a new display shows the desktop");
    room.lock_surface(2, NONE);
    assert_eq!(room.shows(2), [COLORS[2]]);

    room.unplug(1);
    let shell = &mut room.shell.client;
    assert!(shell.take_event(second.layer_surface, "closed").is_some());
    assert!(shell.take_event(first.layer_surface, "closed").is_none());
    assert_eq!([room.shows(0), room.shows(1)], [[COLORS[0]], [COLORS[2]]]);
}

#[test]
fn a_lock_waits_for_each_display_there_was_and_for_none_that_came_or_went() {
    let (compositor, displays, _client) = with_held_flips();
    let mut authority = Control::at(&with_authority(&compositor, own_uid()));
    authority.send(r#"{"op":"lock"}"#);
    assert_eq!(authority.frame_within(Duration::from_millis(50)), None);
    compositor.with(|state| state.add_output("TEST-3", SIZE, 60_000));
    displays.flip(&compositor, Some(0));
    assert_eq!(authority.frame_within(Duration::from_millis(50)), None);
    compositor.with(|state| state.remove_output(state.outputs()[1].number));
    assert_eq!(
        authority.frame_within(LOCK_SHOWN_WITHIN / 2).as_deref(),
        Some(r#"{"reply":"ok"}"#)
    );
    displays.flip(&compositor, None);
    for shown in displays.shown(&compositor) {
        assert!(shown.unwrap().pixels.iter().all(|pixel| *pixel == LOCKED_BACKGROUND));
    }
}

#[test]
fn the_pointer_reaches_the_lock_surface_under_it_on_every_display_and_nothing_else() {
    let mut room = Room::new(3);
    room.lock();
    let surfaces = [room.lock_surface(0, EXCLUSIVE), room.lock_surface(1, NONE)];
    room.shell.pointer();
    room.app.pointer();
    for display in [1, 0, 1] {
        let on = surfaces[display].surface;
        room.click(display);
        room.compositor
            .with(|state| state.pointer_axis_from(InputSource::Human, 0.0, 10.0, 0));
        let heard = room.shell.pointer();
        let here: Vec<_> = heard.iter().filter(|(surface, _)| *surface == on).collect();
        assert_eq!(
            here.iter().map(|(_, name)| *name).collect::<Vec<_>>(),
            ["enter", "button", "button", "motion", "axis"]
        );
        assert!(heard.iter().all(|(surface, name)| *surface == on || *name == "leave"));
    }
    room.click(2);
    assert_eq!(room.shell.pointer(), [(surfaces[1].surface, "leave")]);
    assert_eq!(room.app.pointer(), []);
}

#[test]
fn the_keyboard_moves_between_lock_surfaces_in_either_order_of_their_commits() {
    for new_asks_first in [true, false] {
        let mut room = Room::new(2);
        room.lock();
        room.open(0, "crowbaros-launcher", EXCLUSIVE, LAUNCHER);
        let mut active = room.lock_surface(0, EXCLUSIVE);
        let mut other = room.lock_surface(1, NONE);
        for display in [1, 0, 1] {
            let context = format!("to display {display}, the new one asks first: {new_asks_first}");
            assert_eq!(room.typed_into(), [active.surface], "{context}");
            room.click(display);
            assert_eq!(room.typed_into(), [active.surface], "a click alone moved it {context}");
            if new_asks_first {
                room.ask(other, EXCLUSIVE);
                assert_eq!(room.typed_into(), [other.surface], "{context}");
                room.ask(active, NONE);
            } else {
                room.ask(active, NONE);
                assert_eq!(room.typed_into(), [], "{context}");
                room.ask(other, EXCLUSIVE);
            }
            assert_eq!(room.typed_into(), [other.surface], "{context}");
            std::mem::swap(&mut active, &mut other);
        }
    }
}

#[test]
fn a_key_and_a_button_held_while_the_keyboard_moves_are_let_go_once_and_not_pressed_again() {
    let mut room = Room::new(2);
    room.lock();
    let old = room.lock_surface(0, EXCLUSIVE);
    let new = room.lock_surface(1, NONE);
    let (x, y) = room.middle_of(1);
    room.compositor.pointer(x, y);
    room.shell.keys();
    room.shell.pointer();
    let key = |pressed| KeyEvent::Key { key: KEY_B, pressed };

    room.compositor.key(KEY_B, true);
    room.compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
    room.ask(new, EXCLUSIVE);
    room.ask(old, NONE);
    room.compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
    room.compositor.key(KEY_B, false);
    assert_eq!(
        room.shell.keys(),
        [
            (old.surface, key(true)),
            (old.surface, KeyEvent::Leave),
            (new.surface, KeyEvent::Enter { keys: vec![KEY_B] }),
            (new.surface, key(false)),
        ]
    );
    assert_eq!(
        room.shell.pointer(),
        ["button", "button", "motion"].map(|name| (new.surface, name))
    );

    room.compositor.key(KEY_B, true);
    room.ask(new, NONE);
    room.compositor.key(KEY_B, false);
    room.ask(old, EXCLUSIVE);
    assert_eq!(
        room.shell.keys(),
        [
            (new.surface, key(true)),
            (new.surface, KeyEvent::Leave),
            (old.surface, KeyEvent::Enter { keys: Vec::new() }),
        ]
    );
    assert_eq!(
        room.compositor.with(|state| state.held_keys_and_buttons()),
        (vec![], vec![])
    );
}

#[test]
fn of_two_lock_surfaces_that_ask_the_one_that_asked_or_was_clicked_last_has_the_keyboard() {
    let mut room = Room::new(3);
    room.lock();
    let first = room.lock_surface(0, EXCLUSIVE);
    let second = room.lock_surface(1, EXCLUSIVE);
    let third = room.lock_surface(2, NONE);
    assert_eq!(room.typed_into(), [second.surface]);
    room.ask(first, EXCLUSIVE);
    room.paint(first, COLORS[0]);
    assert_eq!(room.typed_into(), [second.surface], "a frame moved the keyboard");
    room.click(0);
    assert_eq!(room.typed_into(), [first.surface]);
    room.ask(third, EXCLUSIVE);
    assert_eq!(room.typed_into(), [third.surface]);

    room.unplug(2);
    assert_eq!(room.typed_into(), [second.surface], "not the last mapped of the rest");
    room.click(0);
    room.paint(third, COLORS[2]);
    assert_eq!(
        room.typed_into(),
        [first.surface],
        "a closed surface moved the keyboard"
    );
    room.click(1);
    room.hide(second);
    assert_eq!(room.typed_into(), [first.surface]);
    room.map_again(second, COLORS[1]);
    assert_eq!(room.typed_into(), [second.surface]);
}

#[test]
fn a_lock_surface_that_does_not_ask_gets_no_keys_until_it_does() {
    let mut room = Room::new(2);
    room.lock();
    let active = room.lock_surface(1, EXCLUSIVE);
    let other = room.lock_surface(0, NONE);
    room.compositor.key(KEY_B, true);
    room.unplug(1);
    room.compositor.key(KEY_B, false);
    assert_eq!(room.typed_into(), []);
    room.ask(other, keyboard_interactivity::ON_DEMAND);
    room.click(0);
    assert_eq!(room.typed_into(), []);
    room.ask(other, EXCLUSIVE);
    assert_eq!(room.typed_into(), [other.surface]);

    room.paint(active, COLORS[1]);
    assert_eq!(room.typed_into(), [other.surface], "a closed surface took the keyboard");
    room.plug();
    room.click(1);
    room.shell.pointer();
    assert_eq!(room.shell.pointer_on, None, "a closed surface took the pointer");
    assert_eq!(room.shows(1), [LOCKED_BACKGROUND]);
}

#[test]
fn the_first_display_can_go_while_its_lock_surface_has_the_keyboard() {
    for asks_first in [true, false] {
        let mut room = Room::new(2);
        room.lock();
        let active = room.lock_surface(0, EXCLUSIVE);
        let other = room.lock_surface(1, NONE);
        assert_eq!(room.typed_into(), [active.surface]);
        if asks_first {
            room.ask(other, EXCLUSIVE);
        }
        room.unplug(0);
        if !asks_first {
            assert_eq!(room.typed_into(), []);
            room.ask(other, EXCLUSIVE);
        }
        assert_eq!(room.typed_into(), [other.surface]);
        room.click(0);
        room.shell.pointer();
        assert_eq!(room.shell.pointer_on, Some(other.surface));
        assert_eq!(room.shows(0), [COLORS[1]]);
    }
}

#[test]
fn where_several_ask_as_the_session_locks_the_last_mapped_has_the_keyboard() {
    let mut room = Room::new(2);
    room.lock();
    let first = room.lock_surface(0, EXCLUSIVE);
    let second = room.lock_surface(1, EXCLUSIVE);
    room.click(0);
    assert_eq!(room.typed_into(), [first.surface]);
    room.unlock();
    room.lock();
    assert_eq!(room.typed_into(), [second.surface]);
}

#[test]
fn the_log_says_the_lock_screen_is_shown_once_a_lock_surface_has_the_keyboard() {
    const LOGGED_HERE: &str = "CROWBAR_LOCK_LOG_TEST";
    if std::env::var_os(LOGGED_HERE).is_some() {
        let mut room = Room::new(2);
        crowbar_compositor::log::set_level(crowbar_compositor::log::Level::Info);
        room.lock();
        let surface = room.lock_surface(0, NONE);
        eprintln!("no surface asks");
        room.ask(surface, EXCLUSIVE);
        assert_eq!(room.typed_into(), [surface.surface]);
        room.unlock();
        eprintln!("locks again");
        room.lock();
        assert_eq!(room.typed_into(), [surface.surface]);
        return;
    }
    let ran = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .arg("lock::the_log_says_the_lock_screen_is_shown_once_a_lock_surface_has_the_keyboard")
        .env(LOGGED_HERE, "1")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{log}");
    let (before, after) = log.split_once("no surface asks").unwrap();
    assert!(!before.contains("lock screen shown"), "{log}");
    let (first, second) = after.split_once("locks again").unwrap();
    for shown in [first, second] {
        assert_eq!(shown.matches("lock screen shown").count(), 1, "{log}");
    }
}

#[test]
fn a_recorder_that_is_stuck_keeps_every_display_blank_and_not_for_long() {
    let mut room = Room::new(3);
    let mut recorder = room.compositor.recorder();
    recorder.wayland.open_display_session("TEST-2").unwrap();
    let locked = Instant::now();
    room.lock();
    room.lock_surface(0, EXCLUSIVE);
    room.lock_surface(1, NONE);
    loop {
        let shown = [room.shows(0), room.shows(1), room.shows(2)];
        if locked.elapsed() < LOCK_SCREEN_HELD_WITHIN {
            assert!(
                shown.iter().all(|colors| *colors == [LOCKED_BACKGROUND]),
                "a display did not wait for the recorder: {shown:x?}"
            );
        }
        if shown == [[COLORS[0]], [COLORS[1]], [LOCKED_BACKGROUND]] {
            break;
        }
        assert_eq!(shown[2], [LOCKED_BACKGROUND]);
        for (display, colors) in shown.iter().enumerate().take(2) {
            assert!(
                *colors == [LOCKED_BACKGROUND] || *colors == [COLORS[display]],
                "display {display} shows {colors:x?}"
            );
        }
        assert!(locked.elapsed() < WAIT, "the lock screen never shows");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(locked.elapsed() >= LOCK_SCREEN_HELD_WITHIN);
}

#[test]
fn unlock_gives_the_window_the_keyboard_back_with_lock_surfaces_still_there() {
    let mut room = Room::new(2);
    room.lock();
    let first = room.lock_surface(0, EXCLUSIVE);
    let second = room.lock_surface(1, NONE);
    room.ask(second, EXCLUSIVE);
    room.unlock();
    assert_eq!(room.typed_into(), [room.window]);
    room.click(1);
    room.hide(second);
    assert_eq!(room.typed_into(), [room.window]);
    room.ask(first, NONE);
    room.ask(first, EXCLUSIVE);
    assert_eq!(room.typed_into(), [room.window]);
    room.hide(first);
    assert_eq!(room.typed_into(), [room.window]);
}

#[derive(Clone, Copy)]
struct LockSurface {
    layer: LayerWindow,
    mapped: bool,
    keyboard: u32,
}

impl LockSurface {
    fn asks(&self) -> bool {
        self.mapped && self.keyboard == EXCLUSIVE
    }
}

fn walk(seed: u64, steps: usize) {
    let mut dice = Dice::seeded(seed);
    let mut room = Room::new(2);
    let launcher = room.open(0, "crowbaros-launcher", EXCLUSIVE, LAUNCHER);
    room.shell.keys();
    room.app.keys();
    let mut displays: Vec<Option<LockSurface>> = vec![None, None];
    let mut closed: Vec<LayerWindow> = Vec::new();
    let mut locked = false;
    let mut held = false;
    let mut had_the_keys = None;
    let mut taken = String::new();
    for _ in 0..steps {
        let at = dice.roll(displays.len() as i32) as usize;
        let keyboard = [NONE, EXCLUSIVE, EXCLUSIVE, keyboard_interactivity::ON_DEMAND][dice.roll(4) as usize];
        let before = displays[at];
        let was_locked = locked;
        let keyboard_on = room.shell.keyboard_on;
        let mut keys_due = Vec::new();
        let mut chosen = false;
        let did = match (dice.roll(12), before) {
            (0..=2, None) => {
                displays[at] = Some(LockSurface {
                    layer: room.lock_surface(at, keyboard),
                    mapped: true,
                    keyboard,
                });
                chosen = true;
                format!("map {at} asking {keyboard}")
            }
            (0..=2, Some(surface)) if !surface.mapped => {
                room.map_again(surface.layer, COLORS[at]);
                displays[at] = Some(LockSurface {
                    mapped: true,
                    ..surface
                });
                chosen = true;
                format!("map {at} again")
            }
            (0, Some(surface)) => {
                room.hide(surface.layer);
                displays[at] = Some(LockSurface {
                    mapped: false,
                    ..surface
                });
                format!("unmap {at}")
            }
            (1..=5, Some(surface)) if surface.mapped => {
                room.ask(surface.layer, keyboard);
                displays[at] = Some(LockSurface { keyboard, ..surface });
                chosen = !surface.asks();
                format!("{at} asks {keyboard}")
            }
            (6 | 7, _) => {
                room.click(at);
                chosen = true;
                format!("click {at}")
            }
            (8, surface) if at > 0 => {
                room.unplug(at);
                displays.remove(at);
                closed.extend(surface.filter(|surface| surface.mapped).map(|surface| surface.layer));
                format!("unplug {at}")
            }
            (8 | 9, _) if displays.len() < COLORS.len() => {
                room.plug();
                displays.push(None);
                "plug".into()
            }
            (10, _) => {
                locked = !locked;
                if locked {
                    room.lock();
                } else {
                    room.unlock();
                }
                format!("locked {locked}")
            }
            (11, _) => {
                held = !held;
                room.compositor.key(KEY_B, held);
                let key = KeyEvent::Key {
                    key: KEY_B,
                    pressed: held,
                };
                keys_due.extend(keyboard_on.map(|surface| (surface, key)));
                format!("held {held}")
            }
            _ => {
                for layer in closed.drain(..) {
                    room.paint(layer, RED);
                }
                "paint what was closed".into()
            }
        };
        taken = format!("{taken}, {did}");
        let context = format!("on walk {seed} after{taken}");
        assert_eq!(room.app.keys(), [], "the app heard the keyboard {context}");
        let heard = room.shell.keys();
        assert!(
            !(was_locked && locked) || heard.iter().all(|(surface, _)| *surface != launcher.surface),
            "the launcher heard the keyboard while locked: {heard:?} {context}"
        );
        let keys: Vec<_> = heard
            .into_iter()
            .filter(|(_, event)| matches!(event, KeyEvent::Key { .. }))
            .collect();
        assert_eq!(keys, keys_due, "{context}");
        let into = room.typed_into();
        assert!(into.len() <= 1, "two surfaces heard a key: {into:?} {context}");
        let has_the_keys = into.first().copied();
        assert_eq!(room.shell.keyboard_on, has_the_keys, "{context}");
        if !locked {
            assert_eq!(has_the_keys, Some(launcher.surface), "{context}");
            had_the_keys = None;
            continue;
        }
        let asking: Vec<u32> = displays
            .iter()
            .flatten()
            .filter(|surface| surface.asks())
            .map(|surface| surface.layer.surface)
            .collect();
        assert_eq!(has_the_keys.is_some(), !asking.is_empty(), "{context}");
        assert!(
            has_the_keys.is_none_or(|surface| asking.contains(&surface)),
            "{context}"
        );
        let chosen = displays
            .get(at)
            .copied()
            .flatten()
            .filter(|surface| chosen && surface.asks())
            .map(|surface| surface.layer.surface);
        let keeps = had_the_keys.filter(|surface| asking.contains(surface));
        if let Some(expected) = chosen.or(keeps) {
            assert_eq!(has_the_keys, Some(expected), "{context}");
        }
        had_the_keys = has_the_keys;
    }
}

#[test]
fn while_locked_every_key_goes_to_one_lock_surface_that_asks_or_to_nobody() {
    for seed in 1..=8 {
        walk(seed, 60);
    }
}

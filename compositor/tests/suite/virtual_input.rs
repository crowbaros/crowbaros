//! The standard virtual keyboard and virtual pointer, and the wlr list of
//! windows, on a thread's Wayland socket (#541): who is offered
//! them, how their events drive the thread's Agent's pointer, and each rule
//! that drops an event.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use crowbar_compositor::{InputSource, agent::AGENT_NAMESPACE};
use crowbar_probe::{Client, KeyEvent, LayerRequest};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_op_v1, crowbar_agent_ops_v1},
        virtual_keyboard_unstable_v1::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1},
        wayland::{wl_data_device, wl_data_device_manager, wl_data_source, wl_keyboard},
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{BOTTOM, RIGHT, TOP},
            keyboard_interactivity::ON_DEMAND,
        },
        wlr_virtual_pointer_unstable_v1::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1},
    },
};

use crate::common::{
    self, Compositor, WAIT,
    agent_ops::{ContextState, ContextWindow},
    capture::LeverWayland,
    control::Control,
};

const OVERLAY: u32 = 3;
const BTN_LEFT: u32 = 0x110;
const KEY_ESC: u32 = 1;
const KEY_ALPHA: u32 = 2;
const KEY_A: u32 = 30;
const KEY_LEFTMETA: u32 = 125;
const NOT_SHARED: u32 = crowbar_agent_op_v1::reason::NOT_SHARED;
const IN_USE: u32 = crowbar_agent_op_v1::reason::IN_USE;

/// A keymap of the kind a tool such as wtype makes: a few keys, one of them
/// a keysym no ordinary layout has.
const KEYMAP: &str = "xkb_keymap {
xkb_keycodes \"virtual\" { minimum = 8; maximum = 255; <ESC> = 9; <K1> = 10; <LWIN> = 133; <AC01> = 38; };
xkb_types \"virtual\" { include \"complete\" };
xkb_compatibility \"virtual\" { include \"complete\" };
xkb_symbols \"virtual\" { key <ESC> {[Escape]}; key <K1> {[Greek_alpha]}; key <LWIN> {[Super_L]}; key <AC01> {[a, A]}; };
};
";

/// Whether a keymap's text is the one above, as libxkbcommon writes it.
fn is_virtual_keymap(text: &str) -> bool {
    text.contains("Greek_alpha") || text.contains("0x7e1")
}

fn ask_reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let msg = control.message();
        if msg.starts_with(r#"{"reply":"#) {
            return msg;
        }
    }
}

/// The shell with the Agent's drawer open on the right, which the person
/// talks to before a share is granted.
pub(super) fn open_drawer(compositor: &Compositor, control: &mut Control) -> Client {
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    shell.listen_to_pointer().unwrap();
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (300, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    assert_eq!(ask_reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    shell
}

/// The person gives `thread` the use of a window, from the Agent's drawer.
fn grant_use(compositor: &Compositor, control: &mut Control, thread: &str, window: &str) {
    assert_eq!(ask_reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, true, 1));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, false, 2));
    assert_eq!(
        ask_reply(
            control,
            &format!(
                r#"{{"op":"grant_share","thread":"{thread}","kind":"use_window","scope":"allowance","target":"{window}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
}

fn context(lever: &mut LeverWayland) -> ContextState {
    lever.desktop_context().unwrap().clone()
}

fn window(lever: &mut LeverWayland, title: &str) -> ContextWindow {
    context(lever)
        .window_by_title(title)
        .unwrap_or_else(|| panic!("no window {title}"))
        .clone()
}

/// A program a thread runs that was not written for CrowbarOS: it speaks
/// the standard virtual keyboard and virtual pointer on the thread's socket.
pub(super) struct Hands {
    pub(super) client: Client,
    seat: u32,
    keyboards: u32,
    pointers: u32,
    ops: u32,
}

impl Hands {
    pub(super) fn connect(path: &Path) -> Hands {
        let mut client = common::connect(path).expect("a thread's socket takes the person's programs");
        let seat = client.bind("wl_seat", 7).unwrap();
        let keyboards = client.bind(zwp_virtual_keyboard_manager_v1::NAME, 1).unwrap();
        let pointers = client.bind(zwlr_virtual_pointer_manager_v1::NAME, 2).unwrap();
        let ops = client.bind(crowbar_agent_ops_v1::NAME, 2).unwrap();
        client.roundtrip().unwrap();
        Hands {
            client,
            seat,
            keyboards,
            pointers,
            ops,
        }
    }

    pub(super) fn keyboard(&mut self) -> u32 {
        let id = self.client.new_id(zwp_virtual_keyboard_v1::NAME);
        self.client
            .request(
                self.keyboards,
                zwp_virtual_keyboard_manager_v1::Request::CreateVirtualKeyboard {
                    seat: ObjectId(self.seat),
                    id,
                },
            )
            .unwrap();
        self.send_keymap(id.0);
        id.0
    }

    fn send_keymap(&mut self, keyboard: u32) {
        use rustix::fs::{MemfdFlags, memfd_create};
        let file = memfd_create("keymap", MemfdFlags::CLOEXEC).unwrap();
        let mut text = KEYMAP.as_bytes().to_vec();
        text.push(0);
        rustix::io::write(&file, &text).unwrap();
        self.client
            .request(
                keyboard,
                zwp_virtual_keyboard_v1::Request::Keymap {
                    format: wl_keyboard::keymap_format::XKB_V1,
                    fd: file,
                    size: text.len() as u32,
                },
            )
            .unwrap();
        self.client.roundtrip().unwrap();
    }

    fn key(&mut self, keyboard: u32, key: u32, pressed: bool) {
        self.client
            .request(
                keyboard,
                zwp_virtual_keyboard_v1::Request::Key {
                    time: 0,
                    key,
                    state: u32::from(pressed),
                },
            )
            .unwrap();
    }

    pub(super) fn tap(&mut self, keyboard: u32, key: u32) {
        self.key(keyboard, key, true);
        self.key(keyboard, key, false);
        self.client.roundtrip().unwrap();
    }

    pub(super) fn pointer(&mut self, output: Option<u32>) -> u32 {
        let id = self.client.new_id(zwlr_virtual_pointer_v1::NAME);
        self.client
            .request(
                self.pointers,
                zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointerWithOutput {
                    seat: Some(ObjectId(self.seat)),
                    output: output.map(ObjectId),
                    id,
                },
            )
            .unwrap();
        self.client.roundtrip().unwrap();
        id.0
    }

    pub(super) fn move_to(&mut self, pointer: u32, (x, y): (u32, u32), (x_extent, y_extent): (u32, u32)) {
        self.client
            .request(
                pointer,
                zwlr_virtual_pointer_v1::Request::MotionAbsolute {
                    time: 0,
                    x,
                    y,
                    x_extent,
                    y_extent,
                },
            )
            .unwrap();
        self.client
            .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
            .unwrap();
        self.client.roundtrip().unwrap();
    }

    pub(super) fn click(&mut self, pointer: u32) {
        for state in [1, 0] {
            self.client
                .request(
                    pointer,
                    zwlr_virtual_pointer_v1::Request::Button {
                        time: 0,
                        button: BTN_LEFT,
                        state,
                    },
                )
                .unwrap();
            self.client
                .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
                .unwrap();
        }
        self.client.roundtrip().unwrap();
    }

    /// Asks to give a window the thread's Agent's keyboard and does not wait:
    /// the op's object.
    pub(super) fn give_keyboard_later(&mut self, window: &str) -> u32 {
        let id = self.client.new_id(crowbar_agent_op_v1::NAME);
        self.client
            .request(
                self.ops,
                crowbar_agent_ops_v1::Request::GiveKeyboard {
                    id,
                    window_id: window.to_string(),
                },
            )
            .unwrap();
        id.0
    }

    pub(super) fn button(&mut self, pointer: u32, pressed: bool) {
        self.button_code(pointer, BTN_LEFT, pressed);
    }

    fn button_code(&mut self, pointer: u32, button: u32, pressed: bool) {
        self.client
            .request(
                pointer,
                zwlr_virtual_pointer_v1::Request::Button {
                    time: 0,
                    button,
                    state: u32::from(pressed),
                },
            )
            .unwrap();
        self.client
            .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
            .unwrap();
        self.client.roundtrip().unwrap();
    }

    /// Gives a window the thread's Agent's keyboard: `None` when done, or
    /// the reason it was refused.
    pub(super) fn give_keyboard(&mut self, window: &str) -> Option<u32> {
        let id = self.client.new_id(crowbar_agent_op_v1::NAME);
        self.client
            .request(
                self.ops,
                crowbar_agent_ops_v1::Request::GiveKeyboard {
                    id,
                    window_id: window.to_string(),
                },
            )
            .unwrap();
        // Give-keyboard waits behind queued thread keys, so roundtrip alone is insufficient.
        let deadline = Instant::now() + WAIT;
        while !self.client.events.iter().any(|event| event.object == id.0) {
            assert!(Instant::now() < deadline, "give_keyboard({window}) was not answered");
            self.client.roundtrip().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        let answer = self.client.events.iter().find(|event| event.object == id.0).unwrap();
        match (answer.name, answer.args.as_slice()) {
            ("done", _) => None,
            ("refused", [Arg::Uint(reason), _]) => Some(*reason),
            other => panic!("unexpected answer {other:?}"),
        }
    }

    fn heard_stop(&self) -> bool {
        self.client
            .events
            .iter()
            .any(|event| event.object == self.ops && event.name == "stop")
    }
}

fn presses(keys: &[KeyEvent], key: u32) -> usize {
    keys.iter()
        .filter(|event| matches!(event, KeyEvent::Key { key: k, pressed: true } if *k == key))
        .count()
}

/// Reads an app's key events until `enough` holds, for up to [`WAIT`].
fn keys_until(app: &mut Client, mut enough: impl FnMut(&[KeyEvent]) -> bool) -> Vec<KeyEvent> {
    let deadline = Instant::now() + WAIT;
    let mut all = Vec::new();
    loop {
        all.extend(app.take_keys().unwrap());
        if enough(&all) || Instant::now() > deadline {
            return all;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Reads an app's pointer events until one named `name` comes, for up to
/// [`WAIT`].
fn pointer_until(app: &mut Client, name: &str) -> Vec<crowbar_probe::Event> {
    let deadline = Instant::now() + WAIT;
    let mut all = Vec::new();
    loop {
        all.extend(app.take_pointer_events().unwrap());
        if all.iter().any(|event| event.name == name) || Instant::now() > deadline {
            return all;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Long enough for a paced key or glide that is not coming.
fn settle() {
    std::thread::sleep(Duration::from_millis(250));
}

struct Desk {
    compositor: Compositor,
    control: Control,
    shell: Client,
    lever: LeverWayland,
    work: Client,
    work_id: String,
}

/// An app's window `Work`, the drawer open, and Lever connected.
fn desk() -> Desk {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut work = compositor.app();
    work.listen_to_keyboard().unwrap();
    work.listen_to_pointer().unwrap();
    work.open_toplevel("Work", "foot", (300, 200), 0xff20_4080).unwrap();
    let shell = open_drawer(&compositor, &mut control);
    let mut lever = compositor.lever_wayland();
    let work_id = window(&mut lever, "Work").id;
    work.take_keys().unwrap();
    work.take_pointer_events().unwrap();
    Desk {
        compositor,
        control,
        shell,
        lever,
        work,
        work_id,
    }
}

#[test]
fn an_app_and_the_shell_are_refused_virtual_input_even_by_the_globals_number() {
    let mut desk = desk();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let thread = common::connect(&socket.path).unwrap();
    let names = [
        zwp_virtual_keyboard_manager_v1::NAME,
        zwlr_virtual_pointer_manager_v1::NAME,
        zwlr_foreign_toplevel_manager_v1::NAME,
    ];
    for name in names {
        assert!(
            thread.interfaces().iter().any(|i| i == name),
            "a thread is offered {name}"
        );
    }
    for (who, mut client) in [
        ("an app", desk.compositor.app()),
        ("the shell", desk.compositor.shell()),
    ] {
        for name in names {
            assert!(
                !client.interfaces().iter().any(|i| i == name),
                "{who} is offered {name}"
            );
        }
        let number = thread
            .globals
            .iter()
            .find(|g| g.interface == zwp_virtual_keyboard_manager_v1::NAME)
            .unwrap()
            .name;
        client
            .bind_name(number, zwp_virtual_keyboard_manager_v1::NAME, 1)
            .unwrap();
        assert!(
            client.roundtrip().is_err(),
            "{who} bound the virtual keyboard by its number"
        );
    }
}

#[test]
fn virtual_keys_reach_the_window_given_the_agents_keyboard_in_their_own_keymap_and_the_persons_stays() {
    let mut desk = desk();
    let mut mine = desk.compositor.app();
    mine.listen_to_keyboard().unwrap();
    mine.open_toplevel("Mine", "editor", (300, 200), 0xff40_2080).unwrap();
    let mine_window = window(&mut desk.lever, "Mine");
    desk.compositor.click(mine_window.x + 20, mine_window.y + 20);
    let before = context(&mut desk.lever).active_window;
    assert_eq!(before.as_deref(), Some(mine_window.id.as_str()));

    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    desk.compositor.click(mine_window.x + 20, mine_window.y + 20);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    desk.work.take_keys().unwrap();
    mine.take_keys().unwrap();

    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            )
        })
    });
    assert_eq!(presses(&keys, KEY_ALPHA), 1, "{keys:?}");
    assert!(
        desk.work.keymaps.last().is_some_and(|text| is_virtual_keymap(text)),
        "Work reads the virtual keyboard's keymap"
    );
    let theirs = mine.take_keys().unwrap();
    assert_eq!(presses(&theirs, KEY_ALPHA), 0, "{theirs:?}");
    assert_eq!(
        context(&mut desk.lever).active_window,
        before,
        "the person's keyboard did not move"
    );

    let work_window = window(&mut desk.lever, "Work");
    desk.compositor.click(work_window.x + 20, work_window.y + 20);
    desk.compositor.key(KEY_A, true);
    desk.compositor.key(KEY_A, false);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_A) > 0);
    assert_eq!(presses(&keys, KEY_A), 1, "{keys:?}");
    assert!(
        desk.work.keymaps.last().is_some_and(|text| !is_virtual_keymap(text)),
        "the person's keymap came back before their key"
    );
}

#[test]
fn without_a_use_share_virtual_input_is_dropped_and_reaches_no_window() {
    let mut desk = desk();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), Some(NOT_SHARED));
    let keyboard = hands.keyboard();
    let dropped = desk.compositor.with(|state| state.virtual_events_dropped());
    hands.tap(keyboard, KEY_ALPHA);

    let output = hands.client.bind("wl_output", 4).unwrap();
    let pointer = hands.pointer(Some(output));
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    hands.move_to(
        pointer,
        ((work.x + 10 - display.x) as u32, (work.y + 10 - display.y) as u32),
        (display.width as u32, display.height as u32),
    );
    hands.click(pointer);
    settle();

    assert_eq!(presses(&desk.work.take_keys().unwrap(), KEY_ALPHA), 0);
    assert!(
        desk.work.take_pointer_events().unwrap().is_empty(),
        "Work heard the pointer"
    );
    let now = desk.compositor.with(|state| state.virtual_events_dropped());
    assert!(now >= dropped + 4, "every event was dropped: {dropped} then {now}");
}

#[test]
fn the_person_stepping_in_holds_virtual_keys_until_they_are_quiet() {
    let mut desk = desk();
    desk.compositor
        .with(|state| state.set_human_hold_duration(Duration::from_millis(300)));
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();

    let work = window(&mut desk.lever, "Work");
    desk.compositor.click(work.x + 20, work.y + 20);
    desk.compositor.key(KEY_A, true);
    hands.tap(keyboard, KEY_ALPHA);
    desk.compositor.key(KEY_A, false);
    settle();
    let held = desk.work.take_keys().unwrap();
    assert_eq!(
        presses(&held, KEY_ALPHA),
        0,
        "the Agent typed over the person: {held:?}"
    );

    std::thread::sleep(Duration::from_millis(400));
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(
        presses(&keys, KEY_ALPHA),
        1,
        "after the quiet the Agent goes on: {keys:?}"
    );
}

#[test]
fn the_stop_releases_a_held_virtual_key_and_drops_what_follows_and_the_lock_holds_too() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();

    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1);

    desk.compositor.chord(&[KEY_LEFTMETA, KEY_ESC]);
    let after = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            ) || matches!(e, KeyEvent::Leave)
        })
    });
    assert!(
        after.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "no app is left holding a key: {after:?}"
    );
    hands.key(keyboard, KEY_ALPHA, false);
    hands.tap(keyboard, KEY_ALPHA);
    settle();
    assert_eq!(
        presses(&desk.work.take_keys().unwrap(), KEY_ALPHA),
        0,
        "a stopped key went in"
    );

    assert_eq!(
        ask_reply(&mut desk.control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1, "resumed: {keys:?}");

    assert_eq!(ask_reply(&mut desk.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    desk.work.take_keys().unwrap();
    hands.tap(keyboard, KEY_ALPHA);
    settle();
    assert_eq!(
        presses(&desk.work.take_keys().unwrap(), KEY_ALPHA),
        0,
        "a key went in while locked"
    );
}

#[test]
fn a_second_thread_is_refused_a_window_another_thread_is_using() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-a", &desk.work_id);
    grant_use(&desk.compositor, &mut desk.control, "t-b", &desk.work_id);
    let socket_a = desk.lever.create_thread_socket("t-a").unwrap();
    let socket_b = desk.lever.create_thread_socket("t-b").unwrap();
    let mut a = Hands::connect(&socket_a.path);
    let mut b = Hands::connect(&socket_b.path);
    assert_eq!(a.give_keyboard(&desk.work_id), None);
    let keyboard_a = a.keyboard();
    a.tap(keyboard_a, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1);

    assert_eq!(b.give_keyboard(&desk.work_id), Some(IN_USE));
    let keyboard_b = b.keyboard();
    b.tap(keyboard_b, KEY_ALPHA);
    settle();
    assert_eq!(
        presses(&desk.work.take_keys().unwrap(), KEY_ALPHA),
        0,
        "two threads typed in one window"
    );
}

#[test]
fn virtual_keys_never_fire_fulcrums_bindings() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();

    hands.key(keyboard, KEY_LEFTMETA, true);
    hands.key(keyboard, KEY_ESC, true);
    hands.key(keyboard, KEY_ESC, false);
    hands.key(keyboard, KEY_LEFTMETA, false);
    hands.client.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ESC) > 0);
    assert_eq!(presses(&keys, KEY_LEFTMETA), 1, "the window had the keys: {keys:?}");
    assert_eq!(presses(&keys, KEY_ESC), 1, "the window had the keys: {keys:?}");
    hands.client.roundtrip().unwrap();
    assert!(!hands.heard_stop(), "a virtual Super+Escape stopped the Agent");
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1);
}

#[test]
fn a_virtual_key_offers_the_window_the_agents_clipboard_never_the_persons() {
    use fulcrum_wire::protocol::wayland::wl_data_offer;
    let mut desk = desk();
    let mut person = desk.compositor.app();
    person.listen_to_keyboard().unwrap();
    person
        .open_toplevel("Person", "editor", (300, 200), 0xff22_3344)
        .unwrap();
    let person_window = window(&mut desk.lever, "Person");
    let ddm = person.bind(wl_data_device_manager::NAME, 3).unwrap();
    let seat = person.bind("wl_seat", 7).unwrap();
    let device = person.new_id(wl_data_device::NAME);
    person
        .request(
            ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: device,
                seat: ObjectId(seat),
            },
        )
        .unwrap();
    let source = person.new_id(wl_data_source::NAME);
    person
        .request(ddm, wl_data_device_manager::Request::CreateDataSource { id: source })
        .unwrap();
    person
        .request(
            source.0,
            wl_data_source::Request::Offer {
                mime_type: "text/x-the-persons".into(),
            },
        )
        .unwrap();
    desk.compositor.click(person_window.x + 20, person_window.y + 20);
    desk.compositor.key(KEY_A, true);
    desk.compositor.key(KEY_A, false);
    let serial = person
        .take_keys()
        .ok()
        .and_then(|_| {
            person
                .events
                .iter()
                .rev()
                .find_map(|e| match (e.interface, e.name, e.args.first()) {
                    ("wl_keyboard", "enter", Some(Arg::Uint(serial))) => Some(*serial),
                    _ => None,
                })
        })
        .unwrap_or(0);
    person
        .request(
            device.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(source.0)),
                serial,
            },
        )
        .unwrap();
    person.roundtrip().unwrap();

    let wddm = desk.work.bind(wl_data_device_manager::NAME, 3).unwrap();
    let wseat = desk.work.bind("wl_seat", 7).unwrap();
    let wdevice = desk.work.new_id(wl_data_device::NAME);
    desk.work
        .request(
            wddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: wdevice,
                seat: ObjectId(wseat),
            },
        )
        .unwrap();
    desk.work.roundtrip().unwrap();
    desk.work.events.clear();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.tap(keyboard, KEY_ALPHA);
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    desk.work.roundtrip().unwrap();
    let offered: Vec<String> = desk
        .work
        .events
        .iter()
        .filter(|e| e.interface == wl_data_offer::NAME && e.name == "offer")
        .filter_map(|e| match e.args.first() {
            Some(Arg::String(Some(mime))) => Some(mime.clone()),
            _ => None,
        })
        .collect();
    assert!(
        !offered.iter().any(|mime| mime == "text/x-the-persons"),
        "the person's clipboard was offered to the window the Agent types in: {offered:?}"
    );
    assert!(
        desk.work
            .events
            .iter()
            .any(|e| e.interface == wl_data_device::NAME && e.name == "selection"),
        "Work was told its selection: the Agent's, which is empty"
    );
}

#[test]
fn a_virtual_pointer_on_an_output_clicks_the_window_under_it_and_never_the_shell() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let extent = (display.width as u32, display.height as u32);
    desk.shell.take_pointer_events().unwrap();

    hands.move_to(
        pointer,
        ((work.x + 15 - display.x) as u32, (work.y + 15 - display.y) as u32),
        extent,
    );
    hands.click(pointer);
    let deadline = Instant::now() + WAIT;
    let mut events = Vec::new();
    while events
        .iter()
        .filter(|e: &&crowbar_probe::Event| e.name == "button")
        .count()
        < 2
    {
        assert!(Instant::now() < deadline, "the click did not come");
        events.extend(desk.work.take_pointer_events().unwrap());
        std::thread::sleep(Duration::from_millis(10));
    }
    let names: Vec<&str> = events.iter().map(|e| e.name).collect();
    assert!(names.contains(&"enter"), "{names:?}");
    settle();
    events.extend(desk.work.take_pointer_events().unwrap());
    assert_eq!(events.iter().filter(|e| e.name == "button").count(), 2, "{names:?}");

    let keyboard = hands.keyboard();
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1, "{keys:?}");

    let dropped = desk.compositor.with(|state| state.virtual_events_dropped());
    hands.move_to(pointer, (extent.0 - 20, extent.1 / 2), extent);
    hands.click(pointer);
    settle();
    assert!(
        desk.shell.take_pointer_events().unwrap().is_empty(),
        "the shell heard the Agent's pointer"
    );
    let work_after: Vec<&str> = desk
        .work
        .take_pointer_events()
        .unwrap()
        .iter()
        .filter(|e| e.name == "button")
        .map(|e| e.name)
        .collect();
    assert!(work_after.is_empty(), "Work was clicked from over the drawer");
    assert!(desk.compositor.with(|state| state.virtual_events_dropped()) > dropped);
}

#[test]
fn a_virtual_pointer_with_no_output_moves_within_the_window_with_the_agents_keyboard_off_screen_too() {
    let mut desk = desk();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut own = common::connect(&socket.path).unwrap();
    own.listen_to_pointer().unwrap();
    own.listen_to_keyboard().unwrap();
    own.open_toplevel("Own", "tool", (200, 100), 0xff30_3030).unwrap();
    let own_id = window(&mut desk.lever, "Own").id;
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&own_id), None);
    let pointer = hands.pointer(None);
    own.take_pointer_events().unwrap();

    hands.move_to(pointer, (1, 1), (2, 2));
    hands.click(pointer);
    let events = pointer_until(&mut own, "button");
    let enter = events
        .iter()
        .find(|e| e.name == "enter")
        .expect("the pointer entered Own");
    let place = match enter.args.as_slice() {
        [_, _, Arg::Fixed(x), Arg::Fixed(y)] => (x.to_f64(), y.to_f64()),
        other => panic!("{other:?}"),
    };
    assert_eq!(place, (100.0, 50.0), "the middle of the window, at its own size");
    assert!(events.iter().any(|e| e.name == "button"));

    hands
        .client
        .request(
            pointer,
            zwlr_virtual_pointer_v1::Request::AxisDiscrete {
                time: 0,
                axis: 0,
                value: fulcrum_wire::Fixed::from_f64(30.0),
                discrete: 2,
            },
        )
        .unwrap();
    hands
        .client
        .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
        .unwrap();
    hands.client.roundtrip().unwrap();
    let wheel = pointer_until(&mut own, "axis");
    assert!(
        wheel.iter().any(|e| e.name == "axis"),
        "{:?}",
        wheel.iter().map(|e| e.name).collect::<Vec<_>>()
    );

    let keyboard = hands.keyboard();
    for _ in 0..6 {
        hands.key(keyboard, KEY_ALPHA, true);
        hands.key(keyboard, KEY_ALPHA, false);
    }
    hands.client.roundtrip().unwrap();
    let keys = own.take_keys().unwrap();
    assert_eq!(presses(&keys, KEY_ALPHA), 6, "{keys:?}");
}

#[test]
fn virtual_keys_in_a_window_on_screen_keep_a_typists_pace() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    desk.work.take_keys().unwrap();

    let start = Instant::now();
    for _ in 0..6 {
        hands.key(keyboard, KEY_ALPHA, true);
        hands.key(keyboard, KEY_ALPHA, false);
    }
    hands.client.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) >= 6);
    let elapsed = start.elapsed();
    assert_eq!(presses(&keys, KEY_ALPHA), 6, "{keys:?}");
    assert!(elapsed >= Duration::from_millis(100), "six keys in {elapsed:?}");
}

#[test]
fn the_wlr_list_holds_only_windows_the_thread_may_see_and_activate_gives_the_agents_keyboard() {
    let mut desk = desk();
    let mut other = desk.compositor.app();
    other.open_toplevel("Other", "editor", (300, 200), 0xff40_2080).unwrap();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let before = context(&mut desk.lever).active_window;
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let manager = hands.client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
    hands.client.roundtrip().unwrap();
    let handles: Vec<u32> = hands
        .client
        .events
        .iter()
        .filter(|e| e.object == manager && e.name == "toplevel")
        .filter_map(|e| match e.args.first() {
            Some(Arg::NewId(id)) => Some(id.0),
            _ => None,
        })
        .collect();
    let titles: Vec<String> = hands
        .client
        .events
        .iter()
        .filter(|e| e.interface == zwlr_foreign_toplevel_handle_v1::NAME && e.name == "title")
        .filter_map(|e| match e.args.first() {
            Some(Arg::String(Some(title))) => Some(title.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["Work"], "only the shared window is listed");
    assert_eq!(handles.len(), 1);

    let seat = hands.seat;
    hands
        .client
        .request(
            handles[0],
            zwlr_foreign_toplevel_handle_v1::Request::Activate { seat: ObjectId(seat) },
        )
        .unwrap();
    hands.client.roundtrip().unwrap();
    hands.client.roundtrip().unwrap();
    let activated = hands.client.events.iter().any(|e| {
        e.object == handles[0]
            && e.name == "state"
            && matches!(e.args.first(), Some(Arg::Array(state)) if state.as_slice() == 2u32.to_ne_bytes())
    });
    assert!(activated, "the handle shows it has the Agent's keyboard");
    let keyboard = hands.keyboard();
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1, "{keys:?}");
    assert_eq!(
        context(&mut desk.lever).active_window,
        before,
        "the person's keyboard did not move"
    );
}

#[test]
fn a_wlr_handle_hears_its_window_leave_the_threads_sight_after_its_manager_stops() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let manager = hands.client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
    hands.client.roundtrip().unwrap();
    let handle = hands
        .client
        .events
        .iter()
        .find(|e| e.object == manager && e.name == "toplevel")
        .and_then(|e| match e.args.first() {
            Some(Arg::NewId(id)) => Some(id.0),
            _ => None,
        })
        .expect("Work is listed");
    hands
        .client
        .request(manager, zwlr_foreign_toplevel_manager_v1::Request::Stop)
        .unwrap();
    hands.client.roundtrip().unwrap();
    assert!(
        hands
            .client
            .events
            .iter()
            .any(|e| e.object == manager && e.name == "finished")
    );

    assert_eq!(
        ask_reply(
            &mut desk.control,
            &format!(
                r#"{{"op":"revoke_share","thread":"t-v","kind":"use_window","target":"{}"}}"#,
                desk.work_id
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    hands.client.roundtrip().unwrap();
    hands.client.roundtrip().unwrap();
    assert!(
        hands
            .client
            .events
            .iter()
            .any(|e| e.object == handle && e.name == "closed"),
        "the handle was not told its window left the thread's sight"
    );
}

/// Two shared windows of two apps, side by side, for the tests of where
/// the Agent's keyboard and pointer go.
fn two_shared(desk: &mut Desk) -> (Client, String) {
    let mut other = desk.compositor.app();
    other.listen_to_keyboard().unwrap();
    other.listen_to_pointer().unwrap();
    other.open_toplevel("Other", "editor", (300, 200), 0xff40_2080).unwrap();
    let other_id = window(&mut desk.lever, "Other").id;
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    grant_use(&desk.compositor, &mut desk.control, "t-v", &other_id);
    other.take_keys().unwrap();
    (other, other_id)
}

#[test]
fn a_move_refused_over_an_unshared_window_leaves_no_click_for_the_window_before() {
    let mut desk = desk();
    let mut other = desk.compositor.app();
    other.listen_to_pointer().unwrap();
    other.open_toplevel("Other", "editor", (300, 200), 0xff40_2080).unwrap();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let unshared = ctx.window_by_title("Other").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let inside =
        |w: &ContextWindow, (x, y): (i32, i32)| x >= w.x && y >= w.y && x < w.x + w.width && y < w.y + w.height;
    let on_other = (unshared.x + unshared.width - 15, unshared.y + unshared.height - 15);
    assert!(!inside(&work, on_other), "the windows overlap: {work:?} {unshared:?}");
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    let at = |(x, y): (i32, i32)| ((x - display.x) as u32, (y - display.y) as u32);

    hands.move_to(pointer, at((work.x + 15, work.y + 15)), extent);
    pointer_until(&mut desk.work, "enter");
    settle();
    desk.work.take_pointer_events().unwrap();
    other.take_pointer_events().unwrap();

    hands.move_to(pointer, at(on_other), extent);
    hands.click(pointer);
    settle();
    let work_buttons = desk
        .work
        .take_pointer_events()
        .unwrap()
        .iter()
        .filter(|e| e.name == "button")
        .count();
    assert_eq!(work_buttons, 0, "a click aimed at the unshared window landed in Work");
    let other_buttons = other
        .take_pointer_events()
        .unwrap()
        .iter()
        .filter(|e| e.name == "button")
        .count();
    assert_eq!(other_buttons, 0, "the unshared window was clicked");
}

#[test]
fn keys_sent_before_give_keyboard_go_where_they_were_aimed() {
    let mut desk = desk();
    let (mut other, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    desk.work.take_keys().unwrap();
    for _ in 0..3 {
        hands.key(keyboard, KEY_ALPHA, true);
        hands.key(keyboard, KEY_ALPHA, false);
    }
    assert_eq!(hands.give_keyboard(&other_id), None);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) >= 3);
    assert_eq!(presses(&keys, KEY_ALPHA), 3, "{keys:?}");
    assert_eq!(presses(&other.take_keys().unwrap(), KEY_ALPHA), 0);
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut other, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(presses(&keys, KEY_ALPHA), 1, "{keys:?}");
}

#[test]
fn a_key_held_when_the_keyboard_moves_to_another_window_is_let_go_where_it_was_pressed() {
    let mut desk = desk();
    let (_other, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(hands.give_keyboard(&other_id), None);
    let keys = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            )
        })
    });
    assert!(
        keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "Work was left holding the key: {keys:?}"
    );
}

#[test]
fn a_virtual_release_is_never_dropped_while_levers_paced_op_runs() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let mut lever_ops = common::agent_ops::ThreadOpsClient::connect(&socket.path).unwrap();
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);

    let op = lever_ops.start_text(&desk.work_id, &"b".repeat(60), 0).unwrap();
    lever_ops.roundtrip().unwrap();
    hands.key(keyboard, KEY_ALPHA, false);
    hands.client.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            )
        })
    });
    assert!(
        keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "the release was dropped as busy: {keys:?}"
    );
    lever_ops.destroy_op(op).unwrap();
}

#[test]
fn closing_the_threads_socket_lets_go_of_the_keys_its_virtual_keyboard_held() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);

    desk.lever.destroy_thread_socket(&socket).unwrap();
    desk.lever.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            )
        })
    });
    assert!(
        keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "Work was left holding the key: {keys:?}"
    );
}

#[test]
fn a_virtual_keyboards_keymap_counts_against_the_descriptor_budget() {
    let mut desk = desk();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let before = desk.compositor.with(|state| state.descriptors_held());
    hands.keyboard();
    let after = desk.compositor.with(|state| state.descriptors_held());
    assert_eq!(after, before + 1, "the keymap Fulcrum keeps is a descriptor it holds");
}

#[test]
fn a_scroll_gesture_that_stopped_is_not_carried_into_the_next() {
    let mut desk = desk();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut own = common::connect(&socket.path).unwrap();
    own.listen_to_pointer().unwrap();
    own.listen_to_keyboard().unwrap();
    own.open_toplevel("Own", "tool", (200, 100), 0xff30_3030).unwrap();
    let own_id = window(&mut desk.lever, "Own").id;
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&own_id), None);
    let pointer = hands.pointer(None);
    hands.move_to(pointer, (1, 1), (2, 2));
    pointer_until(&mut own, "enter");
    own.take_pointer_events().unwrap();

    for stop in [true, false] {
        hands
            .client
            .request(
                pointer,
                zwlr_virtual_pointer_v1::Request::Axis {
                    time: 0,
                    axis: 0,
                    value: fulcrum_wire::Fixed::from_f64(10.0),
                },
            )
            .unwrap();
        if stop {
            hands
                .client
                .request(pointer, zwlr_virtual_pointer_v1::Request::AxisStop { time: 0, axis: 0 })
                .unwrap();
        }
        hands
            .client
            .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
            .unwrap();
    }
    hands.client.roundtrip().unwrap();
    settle();
    let axis = own
        .take_pointer_events()
        .unwrap()
        .iter()
        .filter(|e| e.name == "axis")
        .count();
    assert_eq!(axis, 0, "two short gestures made a wheel step");
}

#[test]
fn the_agents_keyboard_leaves_a_window_when_its_use_ends() {
    let mut desk = desk();
    assert_eq!(
        ask_reply(&mut desk.control, r#"{"op":"focus_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    desk.compositor
        .with(|state| state.handle_key_from(InputSource::Human, 28, true, 1));
    desk.compositor
        .with(|state| state.handle_key_from(InputSource::Human, 28, false, 2));
    assert_eq!(
        ask_reply(
            &mut desk.control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-v","kind":"window","scope":"allowance","target":"{}"}}"#,
                desk.work_id
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let manager = hands.client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
    hands.client.roundtrip().unwrap();
    let handle = hands
        .client
        .events
        .iter()
        .find(|e| e.object == manager && e.name == "toplevel")
        .and_then(|e| match e.args.first() {
            Some(Arg::NewId(id)) => Some(id.0),
            _ => None,
        })
        .expect("Work is listed");
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    hands.client.roundtrip().unwrap();
    let states = |hands: &Hands| -> Vec<Vec<u8>> {
        hands
            .client
            .events
            .iter()
            .filter(|e| e.object == handle && e.name == "state")
            .filter_map(|e| match e.args.first() {
                Some(Arg::Array(state)) => Some(state.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(states(&hands).last(), Some(&2u32.to_ne_bytes().to_vec()));

    assert_eq!(
        ask_reply(
            &mut desk.control,
            &format!(
                r#"{{"op":"revoke_share","thread":"t-v","kind":"use_window","target":"{}"}}"#,
                desk.work_id
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    hands.client.roundtrip().unwrap();
    hands.client.roundtrip().unwrap();
    assert_eq!(
        states(&hands).last(),
        Some(&Vec::new()),
        "the handle still shows the Agent's keyboard"
    );
    assert!(
        !hands
            .client
            .events
            .iter()
            .any(|e| e.object == handle && e.name == "closed"),
        "Work is still seen"
    );
}

#[test]
fn giving_the_keyboard_enters_the_window_with_the_first_key_not_before() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    desk.work.take_keys().unwrap();
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let early = desk.work.take_keys().unwrap();
    assert!(
        !early.iter().any(|e| matches!(e, KeyEvent::Enter { .. })),
        "entered before any key: {early:?}"
    );
    let keyboard = hands.keyboard();
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert!(matches!(keys.first(), Some(KeyEvent::Enter { .. })), "{keys:?}");
}

fn buttons(app: &mut Client) -> usize {
    app.take_pointer_events()
        .unwrap()
        .iter()
        .filter(|e| e.name == "button")
        .count()
}

#[test]
fn a_windowless_pointer_moves_in_the_window_a_queued_give_keyboard_chose() {
    let mut desk = desk();
    let (mut other, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    let pointer = hands.pointer(None);
    desk.work.take_pointer_events().unwrap();
    other.take_pointer_events().unwrap();
    for _ in 0..3 {
        hands.key(keyboard, KEY_ALPHA, true);
        hands.key(keyboard, KEY_ALPHA, false);
    }
    hands.give_keyboard_later(&other_id);
    hands.move_to(pointer, (1, 1), (2, 2));
    hands.click(pointer);
    pointer_until(&mut other, "button");
    settle();
    assert_eq!(
        buttons(&mut desk.work),
        0,
        "the click went to the window the keyboard left"
    );
}

#[test]
fn a_drag_past_the_windows_edge_is_let_go_in_the_window() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    hands.move_to(
        pointer,
        ((work.x + 15 - display.x) as u32, (work.y + 15 - display.y) as u32),
        extent,
    );
    hands.button(pointer, true);
    pointer_until(&mut desk.work, "button");
    hands.move_to(pointer, (extent.0 - 1, extent.1 - 1), extent);
    hands.button(pointer, false);
    let events = pointer_until(&mut desk.work, "button");
    let released = events
        .iter()
        .any(|e| e.name == "button" && matches!(e.args.last(), Some(Arg::Uint(state)) if *state == 0));
    assert!(released, "Work was left holding the button");
}

#[test]
fn a_glide_refused_partway_leaves_no_click_where_it_stopped() {
    let mut desk = desk();
    let mut shrinking = desk.compositor.app();
    shrinking.listen_to_pointer().unwrap();
    let window = shrinking
        .open_toplevel("Shrinking", "tool", (400, 300), 0xff30_5050)
        .unwrap();
    let id = context(&mut desk.lever)
        .window_by_title("Shrinking")
        .unwrap()
        .id
        .clone();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &id);
    let ctx = context(&mut desk.lever);
    let w = ctx.window_by_title("Shrinking").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    let at = |x: i32, y: i32| ((x - display.x) as u32, (y - display.y) as u32);
    hands.move_to(pointer, at(w.x + 10, w.y + 10), extent);
    pointer_until(&mut shrinking, "enter");
    settle();
    shrinking.take_pointer_events().unwrap();

    hands.move_to(pointer, at(w.x + w.width - 10, w.y + w.height - 10), extent);
    hands.click(pointer);
    let small = shrinking.shm_buffer((100, 80), 0xff30_5050).unwrap();
    shrinking.show(window.surface, Some(&small)).unwrap();
    settle();
    settle();
    assert_eq!(buttons(&mut shrinking), 0, "a click was made where the glide stopped");
}

#[test]
fn a_virtual_key_release_passes_the_descriptor_reserve() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    desk.compositor.with(|state| {
        let held = state.descriptors_held();
        state.set_descriptor_limit(held + 10);
    });
    hands.key(keyboard, KEY_ALPHA, false);
    hands.client.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            )
        })
    });
    assert!(
        keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "the release was refused for a descriptor it needs none of: {keys:?}"
    );
}

#[test]
fn releases_with_no_press_take_no_room_in_the_queue() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.key(keyboard, KEY_ALPHA, false);
    hands.key(keyboard, KEY_ALPHA, true);
    const {
        assert!(6 * 100 > crowbar_compositor::MAX_QUEUED_VIRTUAL_EVENTS);
    }
    for _ in 0..6 {
        for _ in 0..100 {
            hands.key(keyboard, KEY_ESC, false);
        }
        hands.client.roundtrip().unwrap();
    }
    hands.client.roundtrip().unwrap();
    let waiting = desk.compositor.with(|state| state.virtual_events_waiting());
    assert!(waiting <= 2, "{waiting} events wait in the queue");
    hands.key(keyboard, KEY_ALPHA, false);
}

#[test]
fn a_give_keyboard_destroyed_while_it_waits_does_nothing() {
    let mut desk = desk();
    let (mut other, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    for _ in 0..3 {
        hands.key(keyboard, KEY_ALPHA, true);
        hands.key(keyboard, KEY_ALPHA, false);
    }
    let op = hands.give_keyboard_later(&other_id);
    hands.client.request(op, crowbar_agent_op_v1::Request::Destroy).unwrap();
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) >= 3);
    desk.work.take_keys().unwrap();
    hands.tap(keyboard, KEY_ALPHA);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    assert_eq!(
        presses(&keys, KEY_ALPHA),
        1,
        "the keyboard moved for a cancelled op: {keys:?}"
    );
    assert_eq!(presses(&other.take_keys().unwrap(), KEY_ALPHA), 0);
}

#[test]
fn closing_the_threads_socket_ends_a_glide_in_flight() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    let at = |x: i32, y: i32| ((x - display.x) as u32, (y - display.y) as u32);
    hands.move_to(pointer, at(work.x + 10, work.y + 10), extent);
    pointer_until(&mut desk.work, "enter");
    settle();
    hands.move_to(pointer, at(work.x + work.width - 10, work.y + work.height - 10), extent);
    desk.lever.destroy_thread_socket(&socket).unwrap();
    desk.lever.roundtrip().unwrap();
    desk.work.take_pointer_events().unwrap();
    settle();
    let after: Vec<&str> = desk
        .work
        .take_pointer_events()
        .unwrap()
        .iter()
        .map(|e| e.name)
        .filter(|name| *name == "motion")
        .collect();
    assert!(after.is_empty(), "the glide went on after the socket closed: {after:?}");
}

#[test]
fn closing_one_of_a_threads_two_sockets_leaves_the_others_input_alone() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let first = desk.lever.create_thread_socket("t-v").unwrap();
    let second = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&first.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);

    desk.lever.destroy_thread_socket(&second).unwrap();
    desk.lever.roundtrip().unwrap();
    settle();
    let keys = desk.work.take_keys().unwrap();
    assert!(
        !keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "a key held through the other socket was let go: {keys:?}"
    );
    hands.key(keyboard, KEY_ALPHA, false);
    hands.tap(keyboard, KEY_ESC);
    let keys = keys_until(&mut desk.work, |keys| presses(keys, KEY_ESC) > 0);
    assert_eq!(presses(&keys, KEY_ESC), 1, "the other socket's keys stopped: {keys:?}");
}

#[test]
fn a_press_dropped_at_the_queues_bound_brings_no_release_past_it() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    let dropped = desk.compositor.with(|state| state.virtual_events_dropped());
    const {
        assert!(12 * 50 * 2 > crowbar_compositor::MAX_QUEUED_VIRTUAL_EVENTS);
    }
    for _ in 0..12 {
        for _ in 0..50 {
            hands.key(keyboard, KEY_ALPHA, true);
            hands.key(keyboard, KEY_ALPHA, false);
        }
        hands.client.roundtrip().unwrap();
    }
    let waiting = desk.compositor.with(|state| state.virtual_events_waiting());
    assert!(
        desk.compositor.with(|state| state.virtual_events_dropped()) > dropped,
        "the queue never reached its bound"
    );
    // Allow +1 past MAX_QUEUED_VIRTUAL_EVENTS for the paired release of a queued press.
    assert!(
        waiting <= crowbar_compositor::MAX_QUEUED_VIRTUAL_EVENTS + 1,
        "{waiting} events wait in the queue"
    );
}

#[test]
fn a_release_refused_after_the_window_shrank_is_let_go_all_the_same() {
    let mut desk = desk();
    let mut shrinking = desk.compositor.app();
    shrinking.listen_to_pointer().unwrap();
    let window = shrinking
        .open_toplevel("Shrinking", "tool", (400, 300), 0xff30_5050)
        .unwrap();
    let id = context(&mut desk.lever)
        .window_by_title("Shrinking")
        .unwrap()
        .id
        .clone();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &id);
    let ctx = context(&mut desk.lever);
    let w = ctx.window_by_title("Shrinking").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    hands.move_to(
        pointer,
        (
            (w.x + w.width - 10 - display.x) as u32,
            (w.y + w.height - 10 - display.y) as u32,
        ),
        extent,
    );
    hands.button(pointer, true);
    pointer_until(&mut shrinking, "button");
    shrinking.take_pointer_events().unwrap();
    let small = shrinking.shm_buffer((100, 80), 0xff30_5050).unwrap();
    shrinking.show(window.surface, Some(&small)).unwrap();
    settle();
    hands.button(pointer, false);
    let events = pointer_until(&mut shrinking, "button");
    let released = events
        .iter()
        .any(|e| e.name == "button" && matches!(e.args.last(), Some(Arg::Uint(state)) if *state == 0));
    assert!(released, "the window was left holding the button");
}

#[test]
fn a_key_release_refused_at_the_descriptor_reserve_is_let_go_all_the_same() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    hands.send_keymap(keyboard);
    desk.compositor.with(|state| {
        let held = state.descriptors_held();
        state.set_descriptor_limit(held + 10);
    });
    hands.key(keyboard, KEY_ALPHA, false);
    hands.client.roundtrip().unwrap();
    let keys = keys_until(&mut desk.work, |keys| {
        keys.iter().any(|e| {
            matches!(
                e,
                KeyEvent::Key {
                    key: KEY_ALPHA,
                    pressed: false
                }
            )
        })
    });
    assert!(
        keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "Work was left holding the key: {keys:?}"
    );
}

#[test]
fn a_windowless_pointers_drag_stays_in_the_window_it_was_pressed_in() {
    let mut desk = desk();
    let (mut other, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let pointer = hands.pointer(None);
    hands.move_to(pointer, (1, 1), (2, 2));
    hands.button(pointer, true);
    pointer_until(&mut desk.work, "button");
    desk.work.take_pointer_events().unwrap();
    other.take_pointer_events().unwrap();
    assert_eq!(hands.give_keyboard(&other_id), None);
    hands.move_to(pointer, (3, 3), (4, 4));
    hands.button(pointer, false);
    let events = pointer_until(&mut desk.work, "button");
    let names: Vec<&str> = events.iter().map(|e| e.name).collect();
    assert!(!names.contains(&"leave"), "the drag left Work: {names:?}");
    let moved = events.iter().any(|e| {
        e.name == "motion"
            && matches!(e.args.as_slice(), [_, Arg::Fixed(x), Arg::Fixed(y)] if *x == fulcrum_wire::Fixed::from_int(225) && *y == fulcrum_wire::Fixed::from_int(150))
    });
    assert!(moved, "the drag did not move in Work: {names:?}");
    assert!(names.contains(&"button"), "{names:?}");
    let theirs: Vec<&str> = other.take_pointer_events().unwrap().iter().map(|e| e.name).collect();
    assert!(theirs.is_empty(), "the drag went to Other: {theirs:?}");
}

#[test]
fn a_key_code_no_keyboard_has_is_dropped() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    desk.work.take_keys().unwrap();
    hands.tap(keyboard, 0x300);
    settle();
    let keys = desk.work.take_keys().unwrap();
    assert!(
        !keys.iter().any(|e| matches!(e, KeyEvent::Key { key: 0x300, .. })),
        "{keys:?}"
    );
}

#[test]
fn a_refused_release_ends_the_drag_and_drop_the_app_made_of_the_press() {
    let mut desk = desk();
    let mut shrinking = desk.compositor.app();
    shrinking.listen_to_pointer().unwrap();
    let window = shrinking
        .open_toplevel("Shrinking", "files", (400, 300), 0xff30_5050)
        .unwrap();
    let seat = shrinking.bind("wl_seat", 5).unwrap();
    let ddm = shrinking.bind(wl_data_device_manager::NAME, 3).unwrap();
    let device = shrinking.new_id(wl_data_device::NAME);
    shrinking
        .request(
            ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: device,
                seat: ObjectId(seat),
            },
        )
        .unwrap();
    shrinking.roundtrip().unwrap();
    let id = context(&mut desk.lever)
        .window_by_title("Shrinking")
        .unwrap()
        .id
        .clone();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &id);
    let ctx = context(&mut desk.lever);
    let w = ctx.window_by_title("Shrinking").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    hands.move_to(
        pointer,
        (
            (w.x + w.width - 10 - display.x) as u32,
            (w.y + w.height - 10 - display.y) as u32,
        ),
        extent,
    );
    shrinking.take_pointer_events().unwrap();
    hands.button(pointer, true);
    let press = pointer_until(&mut shrinking, "button");
    let serial = press
        .iter()
        .find_map(|e| match (e.name, e.args.first()) {
            ("button", Some(Arg::Uint(serial))) => Some(*serial),
            _ => None,
        })
        .expect("the press came");
    let source = shrinking.new_id(wl_data_source::NAME);
    shrinking
        .request(ddm, wl_data_device_manager::Request::CreateDataSource { id: source })
        .unwrap();
    shrinking
        .request(
            source.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain".into(),
            },
        )
        .unwrap();
    shrinking
        .request(
            device.0,
            wl_data_device::Request::StartDrag {
                source: Some(ObjectId(source.0)),
                origin: ObjectId(window.surface),
                icon: None,
                serial,
            },
        )
        .unwrap();
    shrinking.roundtrip().unwrap();
    let small = shrinking.shm_buffer((100, 80), 0xff30_5050).unwrap();
    shrinking.show(window.surface, Some(&small)).unwrap();
    shrinking.roundtrip().unwrap();
    hands.button(pointer, false);
    shrinking
        .wait_until(|client| {
            client
                .events
                .iter()
                .any(|e| e.object == source.0 && e.name == "cancelled")
        })
        .expect("the drag-and-drop was left going");
}

pub(super) fn drained(compositor: &Compositor) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while compositor.with(|state| state.virtual_events_waiting()) > 0 {
        assert!(Instant::now() < deadline, "the queue did not drain");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn room(compositor: &Compositor) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while compositor.with(|state| state.virtual_events_waiting()) > crowbar_compositor::MAX_QUEUED_VIRTUAL_EVENTS - 10 {
        assert!(Instant::now() < deadline, "the queue made no room");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn fill_queue(hands: &mut Hands, keyboard: u32) {
    const {
        assert!(6 * 50 * 2 > crowbar_compositor::MAX_QUEUED_VIRTUAL_EVENTS);
    }
    for _ in 0..6 {
        for _ in 0..50 {
            hands.key(keyboard, KEY_ALPHA, true);
            hands.key(keyboard, KEY_ALPHA, false);
        }
        hands.client.roundtrip().unwrap();
    }
}

fn refill_in_the_next_write(hands: &mut Hands, keyboard: u32) {
    for _ in 0..20 {
        hands.key(keyboard, KEY_ALPHA, true);
        hands.key(keyboard, KEY_ALPHA, false);
    }
}

#[test]
fn a_move_dropped_at_the_queues_bound_leaves_no_click_for_the_window_before() {
    let mut desk = desk();
    let (_other_app, _) = two_shared(&mut desk);
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let other = ctx.window_by_title("Other").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    let at = |x: i32, y: i32| ((x - display.x) as u32, (y - display.y) as u32);
    hands.move_to(pointer, at(work.x + 15, work.y + 15), extent);
    pointer_until(&mut desk.work, "enter");
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    fill_queue(&mut hands, keyboard);
    refill_in_the_next_write(&mut hands, keyboard);
    hands.move_to(
        pointer,
        at(other.x + other.width - 15, other.y + other.height - 15),
        extent,
    );
    room(&desk.compositor);
    desk.work.take_pointer_events().unwrap();
    let dropped = desk.compositor.with(|state| state.virtual_events_dropped());
    hands.click(pointer);
    assert!(
        desk.compositor.with(|state| state.virtual_events_dropped()) > dropped,
        "the move was not dropped at the bound: the click after it was taken"
    );
    hands
        .client
        .request(
            pointer,
            zwlr_virtual_pointer_v1::Request::AxisDiscrete {
                time: 0,
                axis: 0,
                value: fulcrum_wire::Fixed::from_f64(15.0),
                discrete: 1,
            },
        )
        .unwrap();
    hands
        .client
        .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
        .unwrap();
    hands.client.roundtrip().unwrap();
    drained(&desk.compositor);
    let events = desk.work.take_pointer_events().unwrap();
    let names: Vec<&str> = events.iter().map(|e| e.name).collect();
    assert!(
        !names.contains(&"button") && !names.contains(&"axis"),
        "the window the pointer had left heard it: {names:?}"
    );
}

#[test]
fn a_change_of_modifiers_dropped_at_the_bound_is_put_right_by_the_next_key() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    let modifiers = |hands: &mut Hands, depressed: u32| {
        hands
            .client
            .request(
                keyboard,
                zwp_virtual_keyboard_v1::Request::Modifiers {
                    mods_depressed: depressed,
                    mods_latched: 0,
                    mods_locked: 0,
                    group: 0,
                },
            )
            .unwrap();
        hands.client.roundtrip().unwrap();
    };
    modifiers(&mut hands, 1);
    fill_queue(&mut hands, keyboard);
    modifiers(&mut hands, 0);
    drained(&desk.compositor);
    desk.work.take_keys().unwrap();
    hands.tap(keyboard, KEY_ESC);
    desk.work
        .wait_until(|client| {
            client.events.iter().any(|e| {
                e.interface == "wl_keyboard"
                    && e.name == "key"
                    && matches!(e.args.as_slice(), [_, _, Arg::Uint(KEY_ESC), Arg::Uint(0)])
            })
        })
        .unwrap();
    desk.work.roundtrip().unwrap();
    let last = desk
        .work
        .events
        .iter()
        .rev()
        .find(|e| e.interface == "wl_keyboard" && e.name == "modifiers")
        .and_then(|e| match e.args.get(1) {
            Some(Arg::Uint(depressed)) => Some(*depressed),
            _ => None,
        });
    assert_eq!(last, Some(0), "the window still reads keys with Shift held");
}

#[test]
fn a_refused_release_never_reaches_another_threads_window_of_the_same_app() {
    let mut desk = desk();
    let mut app = desk.compositor.app();
    app.listen_to_pointer().unwrap();
    let first = app.open_toplevel("First", "tool", (300, 200), 0xff30_5050).unwrap();
    app.open_toplevel("Second", "tool", (300, 200), 0xff50_3050).unwrap();
    let ctx = context(&mut desk.lever);
    let a = ctx.window_by_title("First").unwrap().clone();
    let b = ctx.window_by_title("Second").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    grant_use(&desk.compositor, &mut desk.control, "t-a", &a.id);
    grant_use(&desk.compositor, &mut desk.control, "t-b", &b.id);
    let inside =
        |w: &ContextWindow, (x, y): (i32, i32)| x >= w.x && y >= w.y && x < w.x + w.width && y < w.y + w.height;
    let on_a = (a.x + a.width - 10, a.y + 10);
    let on_b = (b.x + b.width - 10, b.y + b.height - 10);
    assert!(
        !inside(&b, on_a) && !inside(&a, on_b),
        "the windows overlap: {a:?} {b:?}"
    );
    let extent = (display.width as u32, display.height as u32);
    let at = |(x, y): (i32, i32)| ((x - display.x) as u32, (y - display.y) as u32);
    let socket_a = desk.lever.create_thread_socket("t-a").unwrap();
    let socket_b = desk.lever.create_thread_socket("t-b").unwrap();
    let mut hands_a = Hands::connect(&socket_a.path);
    let mut hands_b = Hands::connect(&socket_b.path);
    let output_a = hands_a.client.bind("wl_output", 4).unwrap();
    let output_b = hands_b.client.bind("wl_output", 4).unwrap();
    hands_a.client.roundtrip().unwrap();
    hands_b.client.roundtrip().unwrap();
    let pointer_a = hands_a.pointer(Some(output_a));
    let pointer_b = hands_b.pointer(Some(output_b));

    hands_a.move_to(pointer_a, at(on_a), extent);
    hands_a.button(pointer_a, true);
    pointer_until(&mut app, "button");
    hands_b.move_to(pointer_b, at(on_b), extent);
    pointer_until(&mut app, "enter");
    settle();
    app.take_pointer_events().unwrap();
    let small = app.shm_buffer((100, 80), 0xff30_5050).unwrap();
    app.show(first.surface, Some(&small)).unwrap();
    settle();
    hands_a.button(pointer_a, false);
    settle();
    assert_eq!(buttons(&mut app), 0, "the release reached the other thread's window");
}

#[test]
fn a_windowless_move_with_no_window_to_go_to_leaves_no_click_for_the_window_before() {
    let mut desk = desk();
    let (other, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let pointer = hands.pointer(None);
    hands.move_to(pointer, (1, 1), (2, 2));
    pointer_until(&mut desk.work, "enter");
    assert_eq!(hands.give_keyboard(&other_id), None);
    drop(other);
    settle();
    desk.work.take_pointer_events().unwrap();
    hands.move_to(pointer, (1, 1), (4, 4));
    hands.click(pointer);
    settle();
    let events = desk.work.take_pointer_events().unwrap();
    let names: Vec<&str> = events.iter().map(|e| e.name).collect();
    assert!(
        names.contains(&"leave"),
        "Work still thinks the pointer is in it: {names:?}"
    );
    assert!(
        !names.contains(&"button"),
        "the click went to the window the pointer was in before: {names:?}"
    );
}

#[test]
fn a_refused_release_ends_the_drag_and_drop_while_another_button_is_held() {
    let mut desk = desk();
    let mut shrinking = desk.compositor.app();
    shrinking.listen_to_pointer().unwrap();
    let window = shrinking
        .open_toplevel("Shrinking", "files", (400, 300), 0xff30_5050)
        .unwrap();
    let seat = shrinking.bind("wl_seat", 5).unwrap();
    let ddm = shrinking.bind(wl_data_device_manager::NAME, 3).unwrap();
    let device = shrinking.new_id(wl_data_device::NAME);
    shrinking
        .request(
            ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: device,
                seat: ObjectId(seat),
            },
        )
        .unwrap();
    shrinking.roundtrip().unwrap();
    let id = context(&mut desk.lever)
        .window_by_title("Shrinking")
        .unwrap()
        .id
        .clone();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &id);
    let ctx = context(&mut desk.lever);
    let w = ctx.window_by_title("Shrinking").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    hands.move_to(
        pointer,
        (
            (w.x + w.width - 10 - display.x) as u32,
            (w.y + w.height - 10 - display.y) as u32,
        ),
        extent,
    );
    hands.button_code(pointer, 0x111, true);
    pointer_until(&mut shrinking, "button");
    shrinking.take_pointer_events().unwrap();
    hands.button(pointer, true);
    let press = pointer_until(&mut shrinking, "button");
    let serial = press
        .iter()
        .find_map(|e| match (e.name, e.args.first()) {
            ("button", Some(Arg::Uint(serial))) => Some(*serial),
            _ => None,
        })
        .expect("the press came");
    let source = shrinking.new_id(wl_data_source::NAME);
    shrinking
        .request(ddm, wl_data_device_manager::Request::CreateDataSource { id: source })
        .unwrap();
    shrinking
        .request(
            source.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain".into(),
            },
        )
        .unwrap();
    shrinking
        .request(
            device.0,
            wl_data_device::Request::StartDrag {
                source: Some(ObjectId(source.0)),
                origin: ObjectId(window.surface),
                icon: None,
                serial,
            },
        )
        .unwrap();
    shrinking.roundtrip().unwrap();
    let small = shrinking.shm_buffer((100, 80), 0xff30_5050).unwrap();
    shrinking.show(window.surface, Some(&small)).unwrap();
    shrinking.roundtrip().unwrap();
    hands.button(pointer, false);
    shrinking
        .wait_until(|client| {
            client
                .events
                .iter()
                .any(|e| e.object == source.0 && e.name == "cancelled")
        })
        .expect("the drag-and-drop was left going");
}

#[test]
fn a_relative_move_after_one_dropped_at_the_bound_leaves_no_click() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let pointer = hands.pointer(None);
    hands.move_to(pointer, (1, 1), (2, 2));
    pointer_until(&mut desk.work, "enter");
    let keyboard = hands.keyboard();
    let relative = |hands: &mut Hands, dx: f64| {
        hands
            .client
            .request(
                pointer,
                zwlr_virtual_pointer_v1::Request::Motion {
                    time: 0,
                    dx: fulcrum_wire::Fixed::from_f64(dx),
                    dy: fulcrum_wire::Fixed::from_f64(0.0),
                },
            )
            .unwrap();
        hands
            .client
            .request(pointer, zwlr_virtual_pointer_v1::Request::Frame)
            .unwrap();
        hands.client.roundtrip().unwrap();
    };
    fill_queue(&mut hands, keyboard);
    let dropped = desk.compositor.with(|state| state.virtual_events_dropped());
    relative(&mut hands, 40.0);
    assert!(desk.compositor.with(|state| state.virtual_events_dropped()) > dropped);
    room(&desk.compositor);
    relative(&mut hands, 5.0);
    desk.work.take_pointer_events().unwrap();
    hands.click(pointer);
    drained(&desk.compositor);
    assert_eq!(
        buttons(&mut desk.work),
        0,
        "a click was made at a place off by the dropped move"
    );
}

#[test]
fn closing_the_threads_socket_ends_the_drag_and_drop_its_press_began() {
    let mut desk = desk();
    let mut app = desk.compositor.app();
    app.listen_to_pointer().unwrap();
    let window = app.open_toplevel("Files", "files", (400, 300), 0xff30_5050).unwrap();
    let seat = app.bind("wl_seat", 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let device = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: device,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let w = window_info(&mut desk.lever, "Files");
    grant_use(&desk.compositor, &mut desk.control, "t-v", &w.id);
    let display = context(&mut desk.lever).displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    hands.move_to(
        pointer,
        ((w.x + 40 - display.x) as u32, (w.y + 40 - display.y) as u32),
        extent,
    );
    app.take_pointer_events().unwrap();
    hands.button(pointer, true);
    let press = pointer_until(&mut app, "button");
    let serial = press
        .iter()
        .find_map(|e| match (e.name, e.args.first()) {
            ("button", Some(Arg::Uint(serial))) => Some(*serial),
            _ => None,
        })
        .expect("the press came");
    let source = app.new_id(wl_data_source::NAME);
    app.request(ddm, wl_data_device_manager::Request::CreateDataSource { id: source })
        .unwrap();
    app.request(
        source.0,
        wl_data_source::Request::Offer {
            mime_type: "text/plain".into(),
        },
    )
    .unwrap();
    app.request(
        device.0,
        wl_data_device::Request::StartDrag {
            source: Some(ObjectId(source.0)),
            origin: ObjectId(window.surface),
            icon: None,
            serial,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    settle();
    desk.lever.destroy_thread_socket(&socket).unwrap();
    desk.lever.roundtrip().unwrap();
    app.wait_until(|client| {
        client
            .events
            .iter()
            .any(|e| e.object == source.0 && e.name == "cancelled")
    })
    .expect("the drag-and-drop was left going after the socket closed");
}

#[test]
fn a_destroyed_wlr_handle_is_not_announced_again_while_its_window_stays() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let manager = hands.client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
    hands.client.roundtrip().unwrap();
    let toplevels = |hands: &Hands| {
        hands
            .client
            .events
            .iter()
            .filter(|e| e.object == manager && e.name == "toplevel")
            .filter_map(|e| match e.args.first() {
                Some(Arg::NewId(id)) => Some(id.0),
                _ => None,
            })
            .collect::<Vec<u32>>()
    };
    let handles = toplevels(&hands);
    assert_eq!(handles.len(), 1);
    hands
        .client
        .request(handles[0], zwlr_foreign_toplevel_handle_v1::Request::Destroy)
        .unwrap();
    hands.client.roundtrip().unwrap();
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    hands.client.roundtrip().unwrap();
    hands.client.roundtrip().unwrap();
    assert_eq!(toplevels(&hands).len(), 1, "Work was announced again");
}

#[test]
fn a_move_dropped_while_levers_op_runs_leaves_no_click_for_the_window_before() {
    let mut desk = desk();
    let (_other_app, _) = two_shared(&mut desk);
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let other = ctx.window_by_title("Other").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let mut lever_ops = common::agent_ops::ThreadOpsClient::connect(&socket.path).unwrap();
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let extent = (display.width as u32, display.height as u32);
    let at = |x: i32, y: i32| ((x - display.x) as u32, (y - display.y) as u32);
    hands.move_to(pointer, at(work.x + 15, work.y + 15), extent);
    pointer_until(&mut desk.work, "enter");
    settle();
    let op = lever_ops.start_text(&desk.work_id, &"b".repeat(20), 0).unwrap();
    lever_ops.roundtrip().unwrap();
    hands.move_to(
        pointer,
        at(other.x + other.width - 15, other.y + other.height - 15),
        extent,
    );
    lever_ops.wait_op(op, Duration::from_secs(5)).unwrap();
    desk.work.take_pointer_events().unwrap();
    hands.click(pointer);
    settle();
    assert_eq!(
        buttons(&mut desk.work),
        0,
        "the click went to the window the pointer had left"
    );
}

#[test]
fn keys_after_a_give_keyboard_dropped_while_levers_op_runs_do_not_go_to_the_window_before() {
    let mut desk = desk();
    let (_other_app, other_id) = two_shared(&mut desk);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let mut lever_ops = common::agent_ops::ThreadOpsClient::connect(&socket.path).unwrap();
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    let op = lever_ops.start_text(&desk.work_id, &"b".repeat(20), 0).unwrap();
    lever_ops.roundtrip().unwrap();
    assert_eq!(hands.give_keyboard(&other_id), Some(crowbar_agent_op_v1::reason::BUSY));
    lever_ops.wait_op(op, Duration::from_secs(5)).unwrap();
    desk.work.take_keys().unwrap();
    hands.tap(keyboard, KEY_ALPHA);
    settle();
    assert_eq!(
        presses(&desk.work.take_keys().unwrap(), KEY_ALPHA),
        0,
        "the key went to the window the thread had left"
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Aimed {
    AtTheOtherWindow,
    AtTheOtherWindowOnceItsShareEnded,
    AtTheOtherWindowAsItCloses,
    AtTheOtherWindowsHandleOnceItClosed,
    AtTheOtherWindowWhileLeversOpRuns,
    AtTheOtherWindowJustBeforeLeversOpBegan,
    AtTheOtherWindowPastTheBound,
    GivePastTheBound,
    AtTheSameWindowHeldByThePerson,
    AtNoWindow,
}

fn typed_after(aimed: Aimed) -> [usize; 2] {
    let mut desk = desk();
    let (mut other_app, other_id) = two_shared(&mut desk);
    let ctx = context(&mut desk.lever);
    let work = ctx.window_by_title("Work").unwrap().clone();
    let other = ctx.window_by_title("Other").unwrap().clone();
    let display = ctx.displays.values().next().unwrap().clone();
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    let mut lever_ops = common::agent_ops::ThreadOpsClient::connect(&socket.path).unwrap();
    let output = hands.client.bind("wl_output", 4).unwrap();
    let manager = hands.client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
    let seat = hands.client.bind("wl_seat", 5).unwrap();
    hands.client.roundtrip().unwrap();
    assert_ne!(manager, 0);
    let handle = hands
        .client
        .events
        .iter()
        .find(|event| {
            event.interface == zwlr_foreign_toplevel_handle_v1::NAME
                && event.name == "title"
                && matches!(event.args.first(), Some(Arg::String(Some(title))) if title == "Other")
        })
        .unwrap()
        .object;
    let extent = (display.width as u32, display.height as u32);
    let at = |x: i32, y: i32| ((x - display.x) as u32, (y - display.y) as u32);
    let on_other = at(other.x + other.width - 15, other.y + other.height - 15);
    let pointer = hands.pointer(Some(output));
    let keyboard = hands.keyboard();
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    hands.tap(keyboard, KEY_A);
    drained(&desk.compositor);
    match aimed {
        Aimed::AtTheOtherWindow => {
            hands.move_to(pointer, on_other, extent);
            hands.click(pointer);
        }
        Aimed::AtTheOtherWindowOnceItsShareEnded => {
            desk.lever.revoke_thread_shares("t-v").unwrap();
            context(&mut desk.lever);
            hands.move_to(pointer, on_other, extent);
            hands.click(pointer);
            drained(&desk.compositor);
            grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
        }
        Aimed::AtTheOtherWindowAsItCloses => {
            hands.move_to(pointer, on_other, extent);
            pointer_until(&mut other_app, "enter");
            drained(&desk.compositor);
            drop(std::mem::replace(&mut other_app, desk.compositor.app()));
            until_gone(&mut desk.lever, "Other");
            hands.click(pointer);
        }
        Aimed::AtTheOtherWindowsHandleOnceItClosed => {
            drop(std::mem::replace(&mut other_app, desk.compositor.app()));
            until_gone(&mut desk.lever, "Other");
            hands
                .client
                .request(
                    handle,
                    zwlr_foreign_toplevel_handle_v1::Request::Activate { seat: ObjectId(seat) },
                )
                .unwrap();
        }
        Aimed::AtTheOtherWindowWhileLeversOpRuns => {
            let op = lever_ops.start_text(&desk.work_id, &"b".repeat(20), 0).unwrap();
            lever_ops.roundtrip().unwrap();
            hands.move_to(pointer, on_other, extent);
            hands.click(pointer);
            lever_ops.wait_op(op, Duration::from_secs(5)).unwrap();
        }
        Aimed::AtTheOtherWindowJustBeforeLeversOpBegan => {
            for _ in 0..10 {
                hands.tap(keyboard, KEY_A);
            }
            hands.move_to(pointer, on_other, extent);
            hands.click(pointer);
            let waiting = desk.compositor.with(|state| state.virtual_events_waiting());
            assert!(waiting > 3, "{waiting}");
            let op = lever_ops.start_text(&desk.work_id, &"b".repeat(20), 0).unwrap();
            assert!(lever_ops.wait_op(op, Duration::from_secs(5)).unwrap().is_done());
        }
        Aimed::AtTheOtherWindowPastTheBound | Aimed::GivePastTheBound => {
            fill_queue(&mut hands, keyboard);
            refill_in_the_next_write(&mut hands, keyboard);
            let dropped = desk.compositor.with(|state| state.virtual_events_dropped());
            if aimed == Aimed::GivePastTheBound {
                assert_eq!(hands.give_keyboard(&other_id), Some(crowbar_agent_op_v1::reason::BUSY));
            } else {
                hands.move_to(pointer, on_other, extent);
                hands.click(pointer);
            }
            assert!(desk.compositor.with(|state| state.virtual_events_dropped()) > dropped);
        }
        Aimed::AtTheSameWindowHeldByThePerson => {
            desk.compositor
                .with(|state| state.set_human_hold_duration(Duration::from_millis(300)));
            desk.compositor.click(work.x + 15, work.y + 15);
            hands.move_to(pointer, at(work.x + 15, work.y + 15), extent);
            hands.click(pointer);
            std::thread::sleep(Duration::from_millis(400));
        }
        Aimed::AtNoWindow => {
            hands.move_to(pointer, (extent.0 / 2, extent.1 - 2), extent);
            hands.click(pointer);
        }
    }
    drained(&desk.compositor);
    desk.work.take_keys().unwrap();
    hands.tap(keyboard, KEY_ESC);
    drained(&desk.compositor);
    settle();
    [&mut desk.work, &mut other_app].map(|app| presses(&app.take_keys().unwrap(), KEY_ESC))
}

fn until_gone(lever: &mut LeverWayland, title: &str) {
    let deadline = Instant::now() + WAIT;
    while context(lever).window_by_title(title).is_some() {
        assert!(Instant::now() < deadline, "{title} stayed");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn keys_after_a_window_was_chosen_for_them_go_there_or_nowhere_and_stay_when_none_was() {
    std::thread::scope(|scope| {
        for (aimed, reached) in [
            (Aimed::AtTheOtherWindow, [0, 1]),
            (Aimed::AtTheOtherWindowOnceItsShareEnded, [0, 0]),
            (Aimed::AtTheOtherWindowAsItCloses, [0, 0]),
            (Aimed::AtTheOtherWindowsHandleOnceItClosed, [0, 0]),
            (Aimed::AtTheOtherWindowWhileLeversOpRuns, [0, 0]),
            (Aimed::AtTheOtherWindowJustBeforeLeversOpBegan, [0, 0]),
            (Aimed::AtTheOtherWindowPastTheBound, [0, 0]),
            (Aimed::GivePastTheBound, [0, 0]),
            (Aimed::AtTheSameWindowHeldByThePerson, [1, 0]),
            (Aimed::AtNoWindow, [1, 0]),
        ] {
            scope.spawn(move || assert_eq!(typed_after(aimed), reached, "{aimed:?}"));
        }
    });
}

#[test]
fn a_keymap_is_sent_only_when_every_keyboard_of_the_app_can_take_it() {
    let mut desk = desk();
    desk.work.listen_to_keyboard().unwrap();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    desk.work.take_keys().unwrap();
    // Work holds two wl_keyboards (keymap forwarding needs 2 fds), so RESERVE + 1 falls 1 short.
    desk.compositor.with(|state| {
        let held = state.descriptors_held();
        state.set_descriptor_limit(held + crowbar_compositor::limits::RESERVE + 1);
    });
    hands.tap(keyboard, KEY_ALPHA);
    settle();
    assert_eq!(
        presses(&desk.work.take_keys().unwrap(), KEY_ALPHA),
        0,
        "the reserve was dipped into"
    );
}

#[test]
fn a_new_keyboard_gets_one_keymap_and_a_thread_that_ends_takes_its_keymap_with_it() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.tap(keyboard, KEY_ALPHA);
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    let before = desk.work.keymaps.len();
    desk.work.listen_to_keyboard().unwrap();
    assert_eq!(
        desk.work.keymaps.len(),
        before + 1,
        "a new keyboard was sent two keymaps"
    );
    assert!(desk.work.keymaps.last().is_some_and(|text| is_virtual_keymap(text)));
    let Desk { lever, mut work, .. } = desk;
    drop(lever);
    work.wait_until(|client| client.keymaps.last().is_some_and(|text| !is_virtual_keymap(text)))
        .expect("Work was left reading keys in the ended thread's keymap");
}

#[test]
fn a_key_state_that_is_neither_press_nor_release_lets_nothing_go() {
    let mut desk = desk();
    grant_use(&desk.compositor, &mut desk.control, "t-v", &desk.work_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&desk.work_id), None);
    let keyboard = hands.keyboard();
    hands.key(keyboard, KEY_ALPHA, true);
    hands.client.roundtrip().unwrap();
    keys_until(&mut desk.work, |keys| presses(keys, KEY_ALPHA) > 0);
    hands
        .client
        .request(
            keyboard,
            zwp_virtual_keyboard_v1::Request::Key {
                time: 0,
                key: KEY_ALPHA,
                state: 2,
            },
        )
        .unwrap();
    hands.client.roundtrip().unwrap();
    settle();
    let keys = desk.work.take_keys().unwrap();
    assert!(
        !keys.iter().any(|e| matches!(
            e,
            KeyEvent::Key {
                key: KEY_ALPHA,
                pressed: false
            }
        )),
        "a repeat was read as a release: {keys:?}"
    );
}

fn window_info(lever: &mut LeverWayland, title: &str) -> ContextWindow {
    window(lever, title)
}

#[test]
fn a_window_the_thread_typed_in_takes_its_keymap_when_it_closes() {
    use fulcrum_wire::protocol::{
        wayland::wl_surface,
        xdg_shell::{xdg_surface, xdg_toplevel},
    };
    let mut desk = desk();
    let mut app = desk.compositor.app();
    app.listen_to_keyboard().unwrap();
    let first = app.open_toplevel("First", "tool", (300, 200), 0xff30_5050).unwrap();
    app.open_toplevel("Second", "tool", (300, 200), 0xff50_3050).unwrap();
    let first_id = window(&mut desk.lever, "First").id;
    grant_use(&desk.compositor, &mut desk.control, "t-v", &first_id);
    let socket = desk.lever.create_thread_socket("t-v").unwrap();
    let mut hands = Hands::connect(&socket.path);
    assert_eq!(hands.give_keyboard(&first_id), None);
    let keyboard = hands.keyboard();
    hands.tap(keyboard, KEY_ALPHA);
    keys_until(&mut app, |keys| presses(keys, KEY_ALPHA) > 0);
    assert!(app.keymaps.last().is_some_and(|text| is_virtual_keymap(text)));

    app.request(first.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.request(first.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    app.request(first.surface, wl_surface::Request::Destroy).unwrap();
    app.wait_until(|client| client.keymaps.last().is_some_and(|text| !is_virtual_keymap(text)))
        .expect("the app was left reading keys in the thread's keymap");
    let before = app.keymaps.len();
    app.listen_to_keyboard().unwrap();
    assert_eq!(app.keymaps.len(), before + 1, "a new keyboard was sent two keymaps");
    assert!(app.keymaps.last().is_some_and(|text| !is_virtual_keymap(text)));
}

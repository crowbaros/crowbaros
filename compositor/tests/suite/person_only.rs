use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crowbar_compositor::{InputSource, State};
use crowbar_probe::{Client, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_op_v1::reason, crowbar_agent_ops_v1},
        wayland::wl_surface,
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
        xdg_shell::{xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};

use super::{
    agent_workspaces::{open_threads_window_and_toplevel, reply},
    data_device, minimize, primary_selection,
    virtual_input::{Hands, drained, open_drawer},
};
use crate::common::{
    Compositor, WAIT, agent_ops::LeverOpsHarness, agent_ops::OpOutcome, contract::Contract, control::Control,
    keys_heard, own_uid, trees::TreeReader, windows::WindowsClient,
};

const THREAD: &str = "t-hands";
const KEEPER: &str = "Keeper";
const OTHER: &str = "Other";
const KEY_ALPHA: u32 = 30;
const KEY_ENTER: u32 = 28;
const LEFT: u32 = crowbar_agent_ops_v1::button::LEFT;
const OK: &str = r#"{"reply":"ok"}"#;
const PROCESS: &str = r#"{"reply":"process","pid":"#;
const SOON: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Authority {
    None,
    UseOnce,
    UseAlways,
    UseDisplay,
    Yolo,
    Opened,
}

const AUTHORITIES: [Authority; 6] = [
    Authority::None,
    Authority::UseOnce,
    Authority::UseAlways,
    Authority::UseDisplay,
    Authority::Yolo,
    Authority::Opened,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    AtItsFirstWindow,
    AtALaterWindow,
    Never,
    AnotherProgram,
}

struct Teller {
    says: Arc<Mutex<Option<bool>>>,
    asked: Arc<Mutex<Vec<String>>>,
    told: Arc<AtomicUsize>,
    gone: Arc<AtomicBool>,
}

impl Teller {
    fn start(authority: &Path, says: bool) -> Self {
        let mut control = Control::at(authority);
        let teller = Self {
            says: Arc::new(Mutex::new(Some(says))),
            asked: Arc::default(),
            told: Arc::default(),
            gone: Arc::default(),
        };
        let (says, asked) = (teller.says.clone(), teller.asked.clone());
        let (told, gone) = (teller.told.clone(), teller.gone.clone());
        thread::spawn(move || {
            control.send(r#"{"op":"tell_programs"}"#);
            while !gone.load(Ordering::Relaxed) {
                let Some(question) = control.frame_within(Duration::from_millis(20)) else {
                    continue;
                };
                assert!(question.starts_with(PROCESS), "{question}");
                asked.lock().unwrap().push(question);
                let answer = *says.lock().unwrap();
                if let Some(person_only) = answer {
                    let answer = format!(r#"{{"op":"program","person_only":{person_only}}}"#);
                    if control.try_send(&answer).is_err() {
                        return;
                    }
                    told.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
        teller
    }

    fn leaves(&self) {
        self.gone.store(true, Ordering::Relaxed);
        thread::sleep(SOON);
    }

    fn now_says(&self, says: Option<bool>) {
        *self.says.lock().unwrap() = says;
    }

    fn times_asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    fn times_told(&self) -> usize {
        self.told.load(Ordering::Relaxed)
    }

    fn was_asked(&self, times: usize) {
        until(|| self.times_asked() >= times);
    }

    fn has_told(&self, compositor: &Compositor, times: usize) {
        until(|| self.times_told() >= times);
        compositor.with(|_| ());
    }
}

fn until(mut is_so: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !is_so() {
        assert!(Instant::now() < deadline, "it did not come to be");
        thread::sleep(Duration::from_millis(2));
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.gone.store(true, Ordering::Relaxed);
    }
}

struct Copies {
    data: (u32, u32),
    primary: (u32, u32),
}

struct Desk {
    keeper: Client,
    keeper_window: Toplevel,
    keeper_copies: Copies,
    keeper_id: String,
    other: Client,
    other_copies: Copies,
    other_id: String,
    hands: Hands,
    output: u32,
    is_listed: bool,
    harness: LeverOpsHarness,
    _shell: Client,
    control: Control,
    teller: Teller,
    authority: std::path::PathBuf,
    compositor: Compositor,
}

fn listens(client: &mut Client) -> Copies {
    client.listen_to_keyboard().unwrap();
    client.listen_to_pointer().unwrap();
    let copies = Copies {
        data: data_device::data_device(client),
        primary: primary_selection::device(client),
    };
    client.roundtrip().unwrap();
    copies
}

fn heard(client: &mut Client) -> Vec<String> {
    client.roundtrip().unwrap();
    let mut heard = Vec::new();
    client.events.retain(|event| {
        let input = matches!(
            event.interface,
            "wl_keyboard"
                | "wl_pointer"
                | "wl_data_device"
                | "wl_data_offer"
                | "zwp_primary_selection_device_v1"
                | "zwp_primary_selection_offer_v1"
        );
        if input {
            heard.push(format!("{}.{}", event.interface, event.name));
        }
        !input
    });
    heard
}

fn until_heard(client: &mut Client, event: &str) {
    until(|| heard(client).iter().any(|came| came == event));
}

impl Desk {
    fn new(authority: Authority, told: Told) -> Self {
        let compositor = Compositor::start();
        let path = compositor.dir.join("authority");
        let socket = path.clone();
        compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
        let teller = Teller::start(&path, false);
        let mut control = Control::connect(&compositor);
        let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
        harness.thread(THREAD);
        let mut hands = Hands::connect(&harness.sockets[THREAD].path);
        let output = hands.client.bind("wl_output", 4).unwrap();
        hands.client.roundtrip().unwrap();

        let mut other = compositor.app();
        let other_copies = listens(&mut other);
        other.open_toplevel(OTHER, "editor", (260, 180), 0xff40_2080).unwrap();
        teller.has_told(&compositor, 1);

        teller.now_says((told != Told::Never).then_some(told == Told::AtItsFirstWindow));
        let (mut keeper, opened) = if authority == Authority::Opened {
            let (keeper, window) = open_threads_window_and_toplevel(&mut harness, THREAD, KEEPER);
            (keeper, Some(window))
        } else {
            (compositor.app(), None)
        };
        let keeper_copies = listens(&mut keeper);
        let keeper_window =
            opened.unwrap_or_else(|| keeper.open_toplevel(KEEPER, "foot", (300, 200), 0xff20_4080).unwrap());
        if told == Told::Never {
            teller.was_asked(2);
        } else {
            teller.has_told(&compositor, 2);
        }

        let shell = open_drawer(&compositor, &mut control);
        let context = harness.lever.desktop_context().unwrap().clone();
        let id = |title: &str| context.window_by_title(title).unwrap().id.clone();
        let mut desk = Self {
            keeper_id: id(KEEPER),
            other_id: id(OTHER),
            keeper,
            keeper_window,
            keeper_copies,
            other,
            other_copies,
            hands,
            output,
            is_listed: match authority {
                Authority::None => false,
                Authority::UseOnce | Authority::UseAlways => told == Told::AnotherProgram,
                Authority::UseDisplay | Authority::Yolo | Authority::Opened => true,
            },
            harness,
            _shell: shell,
            control,
            teller,
            authority: path,
            compositor,
        };
        if told != Told::Never {
            desk.teller.now_says(Some(false));
        }
        desk.give(authority, told);
        if told == Told::AtALaterWindow {
            desk.becomes_person_only();
        }
        heard(&mut desk.keeper);
        heard(&mut desk.other);
        desk
    }

    fn give(&mut self, authority: Authority, told: Told) {
        let (kind, scope, target) = match authority {
            Authority::None | Authority::Opened => return,
            Authority::Yolo => {
                self.compositor.with(|state| state.set_yolo_mode(true));
                return;
            }
            Authority::UseOnce => ("use_window", "once", self.keeper_id.clone()),
            Authority::UseAlways => ("use_window", "allowance", self.keeper_id.clone()),
            Authority::UseDisplay => ("use_display", "allowance", "TEST-1".to_string()),
        };
        let answer = self.grant(kind, scope, &target);
        let refusal = match told {
            _ if kind != "use_window" => None,
            Told::AtItsFirstWindow => Some("only you can use that app's windows"),
            Told::Never => Some("which app that window belongs to is not known yet, try again in a moment"),
            Told::AtALaterWindow | Told::AnotherProgram => None,
        };
        let expected = refusal.map(|message| format!(r#"{{"reply":"error","message":"{message}"}}"#));
        assert_eq!(answer, expected.as_deref().unwrap_or(OK));
    }

    fn grant(&mut self, kind: &str, scope: &str, target: &str) -> String {
        assert_eq!(reply(&mut self.control, r#"{"op":"focus_agent"}"#), OK);
        for pressed in [true, false] {
            self.compositor
                .with(move |state| state.handle_key_from(InputSource::Human, KEY_ENTER, pressed, 1));
        }
        reply(
            &mut self.control,
            &format!(
                r#"{{"op":"grant_share","thread":"{THREAD}","kind":"{kind}","scope":"{scope}","target":"{target}"}}"#
            ),
        )
    }

    fn start(&mut self, op: Op, window: &str) -> u32 {
        let thread = self.harness.thread(THREAD);
        match op {
            Op::Move => thread.start_pointer_move(window, 40, 40, 0),
            Op::Press => thread.start_pointer_button(window, LEFT, true, 0),
            Op::Click => thread.start_click(window, 40, 40, LEFT, 1, 0),
            Op::Drag => thread.start_drag(window, (40, 40), (90, 90), LEFT, 0),
            Op::Scroll => thread.start_scroll(window, 40, 40, 0, 3, 0),
            Op::Key => thread.start_key(window, "Return", 0),
            Op::Text => thread.start_text(window, "yes", 0),
        }
        .unwrap()
    }

    fn outcome(&mut self, op: u32) -> OpOutcome {
        self.harness.thread(THREAD).wait_op(op, WAIT).unwrap()
    }

    fn virtually(&mut self, route: Virtual, window: &str) {
        let hands = &mut self.hands;
        match route {
            Virtual::KeyGivenTheKeyboard => {
                hands.give_keyboard(window);
                let keyboard = hands.keyboard();
                hands.tap(keyboard, KEY_ALPHA);
            }
            Virtual::KeyAfterActivate => {
                hands.give_keyboard(&self.other_id);
                heard(&mut self.other);
                hands.client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
                hands.client.roundtrip().unwrap();
                let listed = hands.client.events.iter().rev().find(|event| {
                    event.interface == zwlr_foreign_toplevel_handle_v1::NAME
                        && event.name == "title"
                        && matches!(event.args.first(), Some(Arg::String(Some(title))) if title == KEEPER)
                });
                let handle = listed.map(|event| event.object);
                assert_eq!(handle.is_some(), self.is_listed, "the wlr list");
                if let Some(handle) = handle {
                    let seat = hands.client.bind("wl_seat", 5).unwrap();
                    let activate = zwlr_foreign_toplevel_handle_v1::Request::Activate { seat: ObjectId(seat) };
                    hands.client.request(handle, activate).unwrap();
                    let keyboard = hands.keyboard();
                    hands.tap(keyboard, KEY_ALPHA);
                }
            }
            Virtual::PointerInTheWindow => {
                hands.give_keyboard(window);
                let pointer = hands.pointer(None);
                hands.move_to(pointer, (1, 1), (2, 2));
                hands.click(pointer);
            }
            Virtual::PointerOnTheDisplay => {
                let pointer = self.points_at(window);
                self.hands.click(pointer);
            }
        }
        drained(&self.compositor);
        thread::sleep(Duration::from_millis(30));
        if route == Virtual::KeyAfterActivate {
            assert_eq!(
                heard(&mut self.other),
                [""; 0],
                "keys meant for {KEEPER} went to {OTHER}"
            );
        }
    }

    fn points_at(&mut self, window: &str) -> u32 {
        let context = self.harness.lever.desktop_context().unwrap().clone();
        let place = &context.windows[window];
        let display = context.displays.values().next().unwrap();
        let pointer = self.hands.pointer(Some(self.output));
        self.hands.move_to(
            pointer,
            ((place.x + 60) as u32, (place.y + 60) as u32),
            (display.width as u32, display.height as u32),
        );
        pointer
    }

    fn answer(&mut self, given: u32) -> (&'static str, Option<u32>) {
        self.hands
            .client
            .wait_until(|client| client.events.iter().any(|event| event.object == given))
            .unwrap();
        let answer = self.hands.client.events.iter().find(|event| event.object == given);
        let answer = answer.unwrap();
        let why = match answer.args.first() {
            Some(Arg::Uint(why)) if answer.name == "refused" => Some(*why),
            _ => None,
        };
        (answer.name, why)
    }

    fn typed_later(&mut self, window: &str) -> u32 {
        let given = self.hands.give_keyboard_later(window);
        let keyboard = self.hands.keyboard();
        self.hands.tap(keyboard, KEY_ALPHA);
        given
    }

    fn events_waiting(&self) -> usize {
        self.compositor.with(|state| state.virtual_events_waiting())
    }

    fn end_turn(&mut self) {
        self.harness.lever.end_turn(THREAD).unwrap();
        self.harness.lever.desktop_context().unwrap();
    }

    fn becomes_person_only(&mut self) {
        let told = self.teller.times_told();
        self.teller.now_says(Some(true));
        let wm_base = self.keeper.bind(xdg_wm_base::NAME, 1).unwrap();
        let surface = self.keeper.create_surface().unwrap();
        let xdg = self.keeper.new_id(xdg_surface::NAME);
        let made = xdg_wm_base::Request::GetXdgSurface {
            id: xdg,
            surface: ObjectId(surface),
        };
        self.keeper.request(wm_base, made).unwrap();
        let toplevel = self.keeper.new_id(xdg_toplevel::NAME);
        self.keeper
            .request(xdg.0, xdg_surface::Request::GetToplevel { id: toplevel })
            .unwrap();
        self.keeper.roundtrip().unwrap();
        self.teller.has_told(&self.compositor, told + 1);
        self.teller.now_says(Some(false));
    }

    fn keeper_opens(&mut self, title: &str) -> String {
        let told = self.teller.times_told();
        self.keeper
            .open_toplevel(title, "foot", (300, 200), 0xff80_4020)
            .unwrap();
        self.teller.has_told(&self.compositor, told + 1);
        let context = self.harness.lever.desktop_context().unwrap();
        context.window_by_title(title).unwrap().id.clone()
    }

    fn draws_again(&mut self) {
        self.keeper
            .redraw(&self.keeper_window, (300, 200), 0xff20_8040)
            .unwrap();
    }

    fn other_copies(&mut self) {
        let Copies { data, primary } = self.other_copies;
        let copied = data_device::source(&mut self.other, data.0, &["text/plain"]);
        data_device::set_selection(&mut self.other, data.1, Some(copied));
        primary_selection::select(&mut self.other, primary.0, primary.1, "text/plain");
    }

    fn keeper_is_offered(&mut self) -> [bool; 2] {
        self.keeper.roundtrip().unwrap();
        let Copies { data, primary } = self.keeper_copies;
        [data.1, primary.1].map(|device| {
            let last = self.keeper.events.iter().rev();
            let mut last = last.filter(|event| event.object == device && event.name == "selection");
            last.next()
                .is_some_and(|event| matches!(event.args.first(), Some(Arg::Object(Some(_)))))
        })
    }

    fn the_used_window_closes(&mut self) {
        let window = self.keeper_window;
        self.keeper
            .request(window.toplevel, xdg_toplevel::Request::Destroy)
            .unwrap();
        self.keeper
            .request(window.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
        self.keeper
            .request(window.surface, wl_surface::Request::Destroy)
            .unwrap();
        self.keeper.roundtrip().unwrap();
    }

    fn the_person_uses(&self, window: &str) {
        let window = window.to_string();
        let mut control = Control::connect(&self.compositor);
        assert_eq!(
            reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{window}"}}"#)),
            OK
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Move,
    Press,
    Click,
    Drag,
    Scroll,
    Key,
    Text,
}

const OPS: [Op; 7] = [Op::Move, Op::Press, Op::Click, Op::Drag, Op::Scroll, Op::Key, Op::Text];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Virtual {
    KeyGivenTheKeyboard,
    KeyAfterActivate,
    PointerInTheWindow,
    PointerOnTheDisplay,
}

const VIRTUAL: [Virtual; 4] = [
    Virtual::KeyGivenTheKeyboard,
    Virtual::KeyAfterActivate,
    Virtual::PointerInTheWindow,
    Virtual::PointerOnTheDisplay,
];

fn no_route_reaches(authority: Authority, told: Told) {
    let mut desk = Desk::new(authority, told);
    let keeper = desk.keeper_id.clone();
    for op in OPS {
        let id = desk.start(op, &keeper);
        let OpOutcome::Refused { reason: why, message } = desk.outcome(id) else {
            panic!("{authority:?} {told:?} {op:?} was done");
        };
        assert_eq!(why, reason::PERSON_ONLY, "{authority:?} {told:?} {op:?}: {message}");
        assert!(message.contains("no share changes that"), "{message}");
        assert_eq!(heard(&mut desk.keeper), [""; 0], "{authority:?} {told:?} {op:?}");
    }
    for route in VIRTUAL {
        desk.virtually(route, &keeper);
        assert_eq!(heard(&mut desk.keeper), [""; 0], "{authority:?} {told:?} {route:?}");
    }
}

#[test]
fn no_input_of_a_threads_reaches_an_app_only_the_person_may_use_whatever_the_thread_was_given() {
    thread::scope(|scope| {
        for authority in AUTHORITIES {
            for told in [Told::AtItsFirstWindow, Told::AtALaterWindow] {
                scope.spawn(move || no_route_reaches(authority, told));
            }
        }
    });
}

#[test]
fn the_same_input_reaches_the_window_of_any_other_program() {
    thread::scope(|scope| {
        for authority in AUTHORITIES {
            scope.spawn(move || {
                let mut desk = Desk::new(authority, Told::AnotherProgram);
                let keeper = desk.keeper_id.clone();
                for op in OPS {
                    let id = desk.start(op, &keeper);
                    let outcome = desk.outcome(id);
                    if authority == Authority::None {
                        assert_eq!(outcome.reason_str(), Some("not_shared"), "{op:?}");
                        assert_eq!(heard(&mut desk.keeper), [""; 0], "{op:?}");
                        continue;
                    }
                    assert!(outcome.is_done(), "{authority:?} {op:?}: {outcome:?}");
                    assert_ne!(heard(&mut desk.keeper), [""; 0], "{authority:?} {op:?}");
                    if authority != Authority::UseOnce {
                        desk.end_turn();
                        heard(&mut desk.keeper);
                    }
                }
                for route in VIRTUAL {
                    let hidden = authority == Authority::Opened && route == Virtual::PointerOnTheDisplay;
                    desk.virtually(route, &keeper);
                    let reached = !heard(&mut desk.keeper).is_empty();
                    assert_eq!(
                        reached,
                        authority != Authority::None && !hidden,
                        "{authority:?} {route:?}"
                    );
                    if authority != Authority::UseOnce {
                        desk.end_turn();
                        heard(&mut desk.keeper);
                    }
                }
            });
        }
    });
}

#[test]
fn keys_after_a_window_that_was_refused_the_keyboard_go_to_no_window() {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
    assert_eq!(desk.hands.give_keyboard(&other), None);
    let given = desk.typed_later(&keeper);
    assert_eq!(desk.answer(given), ("refused", Some(reason::UNAVAILABLE)));
    drained(&desk.compositor);
    thread::sleep(SOON);
    assert_eq!(heard(&mut desk.keeper), [""; 0]);
    assert_eq!(heard(&mut desk.other), [""; 0]);
}

fn typed_after_a_click(authority: Authority, told: Told, on_the_keeper: bool) -> [usize; 2] {
    let mut desk = Desk::new(authority, told);
    let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
    let clicked = if on_the_keeper { &keeper } else { &other };
    desk.the_person_uses(clicked);
    if authority == Authority::UseAlways {
        assert_eq!(desk.grant("use_window", "allowance", &other), OK);
    }
    assert_eq!(desk.hands.give_keyboard(&other), None);
    desk.virtually(Virtual::PointerOnTheDisplay, clicked);
    heard(&mut desk.other);
    heard(&mut desk.keeper);
    let keyboard = desk.hands.keyboard();
    desk.hands.tap(keyboard, KEY_ALPHA);
    drained(&desk.compositor);
    thread::sleep(SOON);
    [pressed(&mut desk.other).len(), pressed(&mut desk.keeper).len()]
}

#[test]
fn keys_after_a_click_go_to_the_window_clicked_and_to_none_when_the_click_was_refused() {
    thread::scope(|scope| {
        for authority in [Authority::Yolo, Authority::UseAlways, Authority::UseDisplay] {
            for told in [
                Told::AnotherProgram,
                Told::Never,
                Told::AtItsFirstWindow,
                Told::AtALaterWindow,
            ] {
                scope.spawn(move || {
                    let reached = if told == Told::AnotherProgram { [0, 2] } else { [0, 0] };
                    assert_eq!(
                        typed_after_a_click(authority, told, true),
                        reached,
                        "{authority:?} {told:?}"
                    );
                    assert_eq!(
                        typed_after_a_click(authority, told, false),
                        [2, 0],
                        "{authority:?} {told:?}"
                    );
                });
            }
        }
    });
}

#[test]
fn keys_after_a_refused_click_go_to_no_window_when_the_move_was_the_threads_first_input() {
    thread::scope(|scope| {
        for told in [Told::AnotherProgram, Told::Never, Told::AtItsFirstWindow] {
            scope.spawn(move || {
                let mut desk = Desk::new(Authority::Yolo, told);
                let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
                desk.the_person_uses(&keeper);
                let pointer = desk.points_at(&keeper);
                drained(&desk.compositor);
                assert_eq!(desk.hands.give_keyboard(&other), None);
                desk.hands.click(pointer);
                drained(&desk.compositor);
                heard(&mut desk.other);
                heard(&mut desk.keeper);
                let keyboard = desk.hands.keyboard();
                desk.hands.tap(keyboard, KEY_ALPHA);
                drained(&desk.compositor);
                thread::sleep(SOON);
                let reached = [pressed(&mut desk.other).len(), pressed(&mut desk.keeper).len()];
                let expected = if told == Told::AnotherProgram { [0, 2] } else { [0, 0] };
                assert_eq!(reached, expected, "{told:?}");
            });
        }
    });
}

#[test]
fn keys_after_a_click_go_to_no_window_when_the_app_became_the_persons_with_the_pointer_in_it() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
    desk.the_person_uses(&keeper);
    assert_eq!(desk.hands.give_keyboard(&other), None);
    let pointer = desk.points_at(&keeper);
    until_heard(&mut desk.keeper, "wl_pointer.enter");
    desk.becomes_person_only();
    desk.hands.click(pointer);
    let keyboard = desk.hands.keyboard();
    desk.hands.tap(keyboard, KEY_ALPHA);
    drained(&desk.compositor);
    thread::sleep(SOON);
    assert_eq!(pressed(&mut desk.keeper), [""; 0]);
    assert_eq!(pressed(&mut desk.other), [""; 0]);
}

#[test]
fn a_press_held_when_the_program_becomes_one_only_the_person_may_use_is_never_let_go_into_a_click() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    let held = desk.start(Op::Press, &keeper);
    assert!(desk.outcome(held).is_done());
    assert!(heard(&mut desk.keeper).contains(&"wl_pointer.button".to_string()));
    desk.becomes_person_only();
    let after = heard(&mut desk.keeper);
    assert!(after.contains(&"wl_pointer.leave".to_string()), "{after:?}");
    assert!(!after.contains(&"wl_pointer.button".to_string()), "{after:?}");
    let release = desk
        .harness
        .thread(THREAD)
        .pointer_button(&keeper, LEFT, false, 0)
        .unwrap();
    assert_eq!(release.reason_str(), Some("person_only"));
    assert_eq!(heard(&mut desk.keeper), [""; 0]);
}

#[test]
fn input_that_began_before_the_window_came_stays_where_it_began() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let other = desk.other_id.clone();
    let context = desk.harness.lever.desktop_context().unwrap().clone();
    let place = context.windows[&other].clone();
    let display = context.displays.values().next().unwrap().clone();
    let extent = (display.width as u32, display.height as u32);
    let at = ((place.x + 130) as u32, (place.y + 90) as u32);
    desk.compositor.with(|state| state.hold_agent_pace_for_tests(true));
    let typed = desk.start(Op::Text, &other);
    until_heard(&mut desk.other, "wl_keyboard.key");

    desk.teller.now_says(Some(true));
    let told = desk.teller.times_told();
    let mut prompt = desk.compositor.app();
    listens(&mut prompt);
    prompt.open_toplevel("Allow", "foot", (900, 700), 0xffaa_2020).unwrap();
    desk.teller.has_told(&desk.compositor, told + 1);
    let prompt_id = desk
        .harness
        .lever
        .desktop_context()
        .unwrap()
        .window_by_title("Allow")
        .unwrap()
        .id
        .clone();
    desk.teller.now_says(Some(false));
    heard(&mut prompt);
    heard(&mut desk.other);

    desk.compositor.with(|state| state.hold_agent_pace_for_tests(false));
    assert!(desk.outcome(typed).is_done());
    assert!(heard(&mut desk.other).contains(&"wl_keyboard.key".to_string()));

    let pointer = desk.hands.pointer(None);
    assert_eq!(desk.hands.give_keyboard(&other), None);
    desk.hands.move_to(pointer, (1, 1), (2, 2));
    desk.hands.button(pointer, true);
    let on_display = desk.hands.pointer(Some(desk.output));
    desk.hands.move_to(on_display, at, extent);
    desk.hands.button(pointer, false);
    desk.hands.move_to(on_display, at, extent);
    desk.hands.click(on_display);
    drained(&desk.compositor);
    thread::sleep(SOON);
    assert_eq!(heard(&mut prompt), [""; 0], "{prompt_id}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    NothingElse,
    TheTurnEnds,
    ItsSharesEnd,
    ThePersonStepsIn,
    TheDesktopLocks,
    ThePersonStopsIt,
    TheWindowCloses,
}

fn pressed(client: &mut Client) -> Vec<String> {
    let mut heard = heard(client);
    heard.retain(|event| event == "wl_keyboard.key" || event == "wl_pointer.button");
    heard
}

fn input_before_the_answer_is_refused_once_and_never_arrives(then: Then) {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    desk.compositor
        .with(|state| state.set_human_hold_duration(Duration::from_millis(100)));
    let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
    desk.the_person_uses(&keeper);
    let context = desk.harness.lever.desktop_context().unwrap().clone();
    let (above, below) = (&context.windows[&keeper], &context.windows[&other]);
    let at = (above.x.max(below.x) + 20, above.y.max(below.y) + 20);
    for place in [above, below] {
        assert!(
            at.0 < place.x + place.width && at.1 < place.y + place.height,
            "{context:?}"
        );
    }
    let display = context.displays.values().next().unwrap().clone();

    let ops = OPS.map(|op| desk.start(op, &keeper));
    let given = desk.typed_later(&keeper);
    let pointer = desk.hands.pointer(Some(desk.output));
    desk.hands.move_to(
        pointer,
        (at.0 as u32, at.1 as u32),
        (display.width as u32, display.height as u32),
    );
    desk.hands.click(pointer);
    assert_eq!(desk.events_waiting(), 0, "{then:?}: input waits");
    match then {
        Then::NothingElse => {}
        Then::TheTurnEnds => desk.end_turn(),
        Then::ItsSharesEnd => {
            desk.harness.lever.revoke_thread_shares(THREAD).unwrap();
            desk.harness.lever.desktop_context().unwrap();
        }
        Then::ThePersonStepsIn => {
            desk.compositor.key(KEY_ENTER, true);
            desk.compositor.key(KEY_ENTER, false);
            assert_eq!(pressed(&mut desk.keeper).len(), 2);
            thread::sleep(SOON);
        }
        Then::TheDesktopLocks => {
            desk.compositor.with(|state| state.lock("test"));
            assert_eq!(Control::at(&desk.authority).ask(r#"{"op":"unlock"}"#), OK);
        }
        Then::ThePersonStopsIt => {
            assert_eq!(reply(&mut desk.control, r#"{"op":"stop_agent"}"#), OK);
            assert_eq!(reply(&mut desk.control, r#"{"op":"resume_agent"}"#), OK);
        }
        Then::TheWindowCloses => {
            drop(std::mem::replace(&mut desk.keeper, desk.compositor.app()));
            desk.harness.lever.desktop_context().unwrap();
        }
    }
    let _again = Teller::start(&desk.authority, false);
    for op in ops {
        let outcome = desk.outcome(op);
        assert!(!outcome.is_done(), "{then:?}: {outcome:?}");
    }
    assert_eq!(desk.answer(given).0, "refused", "{then:?}");
    drained(&desk.compositor);
    thread::sleep(SOON);
    desk.hands.client.roundtrip().unwrap();
    let answers = desk.hands.client.events.iter().filter(|event| event.object == given);
    assert_eq!(answers.count(), 1, "{then:?}");
    assert_eq!(pressed(&mut desk.keeper), [""; 0], "{then:?}");
    assert_eq!(pressed(&mut desk.other), [""; 0], "{then:?}");
}

#[test]
fn input_sent_before_the_program_is_told_is_refused_once_and_never_arrives_whatever_comes_next() {
    thread::scope(|scope| {
        for then in [
            Then::NothingElse,
            Then::TheTurnEnds,
            Then::ItsSharesEnd,
            Then::ThePersonStepsIn,
            Then::TheDesktopLocks,
            Then::ThePersonStopsIt,
            Then::TheWindowCloses,
        ] {
            scope.spawn(move || input_before_the_answer_is_refused_once_and_never_arrives(then));
        }
    });
}

#[test]
fn input_while_the_person_holds_the_window_is_refused_as_stepped_in_and_never_comes_after() {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    desk.compositor.with(|state| state.set_human_hold_duration(WAIT));
    let keeper = desk.keeper_id.clone();
    desk.the_person_uses(&keeper);
    desk.compositor.key(KEY_ENTER, true);
    desk.compositor.key(KEY_ENTER, false);
    assert_eq!(pressed(&mut desk.keeper).len(), 2);
    for op in OPS {
        let id = desk.start(op, &keeper);
        assert_eq!(desk.outcome(id).reason_str(), Some("stepped_in"), "{op:?}");
    }
    let given = desk.typed_later(&keeper);
    assert_eq!(desk.answer(given), ("refused", Some(reason::STEPPED_IN)));
    assert_eq!(desk.events_waiting(), 0);
    desk.compositor
        .with(|state| state.set_human_hold_duration(Duration::ZERO));
    let _again = Teller::start(&desk.authority, false);
    thread::sleep(SOON);
    assert_eq!(pressed(&mut desk.keeper), [""; 0]);
}

#[test]
fn later_input_of_a_thread_never_overtakes_what_it_sent_before() {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
    let first = desk.start(Op::Key, &keeper);
    let second = desk.start(Op::Key, &other);
    let given = desk.typed_later(&keeper);
    let next = desk.typed_later(&other);
    assert!(desk.outcome(second).is_done());
    assert_eq!(desk.answer(next), ("done", None));
    until_heard(&mut desk.other, "wl_keyboard.key");
    assert_eq!(desk.outcome(first).reason_str(), Some("unavailable"));
    assert_eq!(desk.answer(given), ("refused", Some(reason::UNAVAILABLE)));
    drained(&desk.compositor);
    let _again = Teller::start(&desk.authority, false);
    thread::sleep(SOON);
    assert_eq!(pressed(&mut desk.keeper), [""; 0], "it came after the later input");
}

#[test]
fn a_window_is_shared_for_use_only_once_its_program_is_told_and_the_share_ends_when_only_the_person_may_use_it() {
    let mut desk = Desk::new(Authority::None, Told::Never);
    let keeper = desk.keeper_id.clone();
    for scope in ["once", "allowance"] {
        let answer = desk.grant("use_window", scope, &keeper);
        assert!(answer.contains("not known yet"), "{answer}");
    }
    let shares = reply(&mut desk.control, r#"{"op":"list_shares"}"#);
    assert_eq!(shares, r#"{"reply":"shares","allowances":[]}"#);

    let mut desk = Desk::new(Authority::UseAlways, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    assert_eq!(desk.grant("use_window", "once", &keeper), OK);
    assert!(reply(&mut desk.control, r#"{"op":"list_shares"}"#).contains(&keeper));
    desk.becomes_person_only();
    let shares = reply(&mut desk.control, r#"{"op":"list_shares"}"#);
    assert_eq!(shares, r#"{"reply":"shares","allowances":[]}"#);
}

#[test]
fn a_wait_only_looks_so_it_asks_nothing_and_goes_on_in_any_window_the_thread_may_look_at() {
    for authority in AUTHORITIES {
        for told in [Told::Never, Told::AtItsFirstWindow, Told::AnotherProgram] {
            let mut desk = Desk::new(authority, told);
            let keeper = desk.keeper_id.clone();
            desk.compositor
                .with(|state| state.set_human_hold_duration(Duration::from_secs(5)));
            desk.the_person_uses(&keeper);
            let wait = desk.harness.thread(THREAD).start_wait(&keeper, 5000).unwrap();
            desk.harness.thread(THREAD).roundtrip().unwrap();
            desk.compositor.key(KEY_ENTER, true);
            desk.compositor.key(KEY_ENTER, false);
            desk.draws_again();
            let outcome = desk.outcome(wait);
            let shared = authority != Authority::None
                && (told == Told::AnotherProgram || !matches!(authority, Authority::UseOnce | Authority::UseAlways));
            if shared {
                assert!(outcome.drawn(), "{authority:?} {told:?}: {outcome:?}");
            } else {
                let why = match told {
                    Told::Never => "unavailable",
                    Told::AtItsFirstWindow => "person_only",
                    _ => "not_shared",
                };
                assert_eq!(outcome.reason_str(), Some(why), "{authority:?} {told:?}");
            }
        }
    }
}

#[test]
fn a_threads_clipboard_never_reaches_an_app_that_turns_out_to_be_only_the_persons() {
    for used_window_closes in [true, false] {
        let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
        let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
        desk.keeper_opens("Second");
        desk.the_person_uses(&other);
        for window in [&other, &keeper] {
            let key = desk.start(Op::Key, window);
            assert!(desk.outcome(key).is_done());
        }
        desk.other_copies();
        assert_eq!(desk.keeper_is_offered(), [true, true]);
        if used_window_closes {
            desk.the_used_window_closes();
        }
        desk.becomes_person_only();
        assert_eq!(desk.keeper_is_offered(), [false, false], "closes: {used_window_closes}");
        heard(&mut desk.keeper);
        let key = desk.start(Op::Key, &other);
        assert!(desk.outcome(key).is_done());
        desk.other_copies();
        assert_eq!(heard(&mut desk.keeper), [""; 0], "closes: {used_window_closes}");
    }
}

#[test]
fn an_op_on_the_agents_own_window_is_refused_as_no_window_while_nobody_tells_programs() {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    let mut shell = desk.compositor.shell();
    shell
        .open_toplevel(
            "Agent",
            crowbar_compositor::agent::AGENT_APP_ID,
            (300, 200),
            0xff10_2030,
        )
        .unwrap();
    let agents = minimize::snap_id(&mut desk.control, "Agent");
    for op in OPS {
        let id = desk.start(op, &agents);
        assert_eq!(desk.outcome(id).reason_str(), Some("not_found"), "{op:?}");
    }
}

#[test]
fn a_drag_that_ends_as_the_app_turns_out_to_be_only_the_persons_leaves_their_pointer_where_it_is() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    let second = desk.keeper_opens("Second");
    desk.compositor.with(|state| state.hold_agent_pace_for_tests(true));
    let drag = desk.start(Op::Drag, &keeper);
    until(|| {
        desk.compositor.with(State::step_agent_pace_for_tests);
        heard(&mut desk.keeper).contains(&"wl_pointer.button".to_string())
    });
    desk.the_person_uses(&second);
    let place = desk.harness.lever.desktop_context().unwrap().windows[&second].clone();
    desk.compositor.pointer(place.x + 20, place.y + 20);
    let entered = heard(&mut desk.keeper);
    assert!(entered.contains(&"wl_pointer.enter".to_string()), "{entered:?}");
    desk.becomes_person_only();
    assert_eq!(desk.outcome(drag).reason_str(), Some("person_only"));
    let after = heard(&mut desk.keeper);
    assert!(!after.iter().any(|event| event.starts_with("wl_pointer")), "{after:?}");
}

#[test]
fn a_program_that_left_while_nobody_told_is_never_asked_about() {
    let desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    desk.teller.now_says(None);
    let comes_and_goes = || {
        let mut brief = desk.compositor.app();
        brief.open_toplevel("Brief", "foot", (200, 100), 0xff20_4080).unwrap();
        let clients = desk.compositor.client_count();
        drop(brief);
        until(|| desk.compositor.client_count() < clients);
    };
    let asked = desk.teller.times_asked();
    comes_and_goes();
    desk.teller.was_asked(asked + 1);
    comes_and_goes();
    desk.teller.leaves();
    comes_and_goes();
    let mut stays = desk.compositor.app();
    stays.open_toplevel("Stays", "foot", (200, 100), 0xff20_4080).unwrap();
    desk.compositor
        .with(|state| state.set_peer_pid_of_window("Stays", 424_242));
    let again = Teller::start(&desk.authority, false);
    again.was_asked(1);
    thread::sleep(SOON);
    assert_eq!(*again.asked.lock().unwrap(), [format!("{PROCESS}424242}}")]);
}

#[test]
fn the_person_uses_the_window_as_before_and_a_thread_still_sees_it() {
    let mut desk = Desk::new(Authority::Yolo, Told::AtItsFirstWindow);
    let keeper = desk.keeper_id.clone();
    desk.the_person_uses(&keeper);
    heard(&mut desk.keeper);
    desk.compositor.key(KEY_ALPHA, true);
    desk.compositor.key(KEY_ALPHA, false);
    assert_eq!(keys_heard(&mut desk.keeper), [KEY_ALPHA, KEY_ALPHA]);
    let place = desk.harness.lever.desktop_context().unwrap().windows[&keeper].clone();
    desk.compositor.click(place.x + 20, place.y + 20);
    let clicked = heard(&mut desk.keeper);
    assert_eq!(
        clicked.iter().filter(|event| *event == "wl_pointer.button").count(),
        2,
        "{clicked:?}"
    );

    let mut reader = TreeReader::connect(&desk.harness.sockets[THREAD].path).unwrap();
    let read = reader.read(&keeper).unwrap();
    let events = reader.take(read, WAIT).unwrap();
    let refusal = crate::common::trees::refusal(&events).map(|(why, _)| why);
    assert_ne!(
        refusal,
        Some(fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1::reason::NOT_SHARED)
    );
    let mut windows = WindowsClient::connect(&desk.harness.sockets[THREAD].path).unwrap();
    assert!(format!("{:?}", windows.list().unwrap()).contains(KEEPER));
}

#[test]
fn many_programs_with_windows_are_asked_about_one_at_a_time_however_many_windows_each_has() {
    let desk = Desk::new(Authority::None, Told::AnotherProgram);
    desk.teller.now_says(None);
    let asked = desk.teller.times_asked();
    let mut crowd: Vec<Client> = (0..20).map(|_| desk.compositor.app()).collect();
    for client in &mut crowd {
        for _ in 0..3 {
            client.open_toplevel("Crowd", "foot", (200, 100), 0xff20_4080).unwrap();
        }
    }
    thread::sleep(SOON);
    assert_eq!(desk.teller.times_asked(), asked + 1, "more than one question was out");
    let again = Teller::start(&desk.authority, false);
    again.has_told(&desk.compositor, crowd.len());
    thread::sleep(SOON);
    assert!(again.times_asked() <= crowd.len() + 1, "{}", again.times_asked());
}

#[test]
fn a_use_goes_on_while_the_helper_is_away_and_a_new_window_is_used_once_it_is_back() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    desk.teller.leaves();
    let key = desk.start(Op::Key, &keeper);
    assert!(desk.outcome(key).is_done());
    desk.end_turn();
    let mut newer = desk.compositor.app();
    listens(&mut newer);
    newer.open_toplevel("Newer", "foot", (200, 100), 0xff20_4080).unwrap();
    let context = desk.harness.lever.desktop_context().unwrap();
    let newer_id = context.window_by_title("Newer").unwrap().id.clone();
    let key = desk.start(Op::Key, &newer_id);
    assert_eq!(desk.outcome(key).reason_str(), Some("unavailable"));
    let key = desk.start(Op::Key, &keeper);
    assert!(desk.outcome(key).is_done());
    let again = Teller::start(&desk.authority, false);
    again.has_told(&desk.compositor, 1);
    let key = desk.start(Op::Key, &newer_id);
    assert!(desk.outcome(key).is_done());
    assert_eq!(keys_heard(&mut newer).len(), 2);
}

#[test]
fn an_answer_counts_for_the_windows_there_when_it_was_asked_and_for_no_later_one() {
    for (helper_restarts, person_only) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut desk = Desk::new(Authority::Yolo, Told::Never);
        let mut windows = vec![desk.keeper_id.clone()];
        let mut teller = Control::at(&desk.authority);
        teller.send(r#"{"op":"tell_programs"}"#);
        assert!(teller.message().starts_with(PROCESS));
        for told in 1..=5 {
            let title = format!("Later {told}");
            desk.keeper
                .open_toplevel(&title, "foot", (300, 200), 0xff80_4020)
                .unwrap();
            let context = desk.harness.lever.desktop_context().unwrap();
            windows.push(context.window_by_title(&title).unwrap().id.clone());
            assert!(
                teller
                    .ask(r#"{"op":"program","person_only":false}"#)
                    .starts_with(PROCESS)
            );
            for (at, window) in windows.iter().enumerate() {
                let key = desk.start(Op::Key, window);
                let expected = (at >= told).then_some("unavailable");
                assert_eq!(desk.outcome(key).reason_str(), expected, "window {at}, answer {told}");
            }
        }
        if helper_restarts {
            teller = Control::at(&desk.authority);
            teller.send(r#"{"op":"tell_programs"}"#);
            assert!(teller.message().starts_with(PROCESS));
        }
        teller.send(&format!(r#"{{"op":"program","person_only":{person_only}}}"#));
        until(|| {
            let key = desk.start(Op::Key, &windows[5]);
            desk.outcome(key).reason_str() != Some("unavailable")
        });
        for window in &windows {
            let key = desk.start(Op::Key, window);
            let expected = person_only.then_some("person_only");
            assert_eq!(desk.outcome(key).reason_str(), expected);
        }
    }
}

#[test]
fn a_program_told_as_one_only_the_person_uses_is_never_asked_about_again() {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    let mut teller = Control::at(&desk.authority);
    teller.send(r#"{"op":"tell_programs"}"#);
    assert!(teller.message().starts_with(PROCESS));
    let mut opens = |title: &str| {
        desk.keeper
            .open_toplevel(title, "foot", (300, 200), 0xff80_4020)
            .unwrap();
        desk.keeper.roundtrip().unwrap();
    };
    opens("While it is asked about");
    teller.send(r#"{"op":"program","person_only":true}"#);
    desk.compositor.with(|_| ());
    opens("Later");
    assert_eq!(teller.frame_within(SOON), None);
    let context = desk.harness.lever.desktop_context().unwrap().clone();
    for title in [KEEPER, "While it is asked about", "Later"] {
        let window = context.window_by_title(title).unwrap().id.clone();
        let key = desk.start(Op::Key, &window);
        assert_eq!(desk.outcome(key).reason_str(), Some("person_only"), "{title}");
    }
}

#[test]
fn only_the_connection_that_was_asked_tells_a_program() {
    let compositor = Compositor::start();
    let path = compositor.dir.join("authority");
    let socket = path.clone();
    compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
    let mut stranger = Control::at(&path);
    let nothing_asked = r#"{"reply":"error","message":"no program was asked about"}"#;
    assert_eq!(stranger.ask(r#"{"op":"program","person_only":false}"#), nothing_asked);
    let mut teller = Control::at(&path);
    teller.send(r#"{"op":"tell_programs"}"#);
    let mut app = compositor.app();
    app.open_toplevel("App", "foot", (200, 100), 0xff20_4080).unwrap();
    assert!(teller.message().starts_with(PROCESS));
    assert_eq!(stranger.ask(r#"{"op":"program","person_only":false}"#), nothing_asked);
    for wrong in [
        r#"{"op":"program"}"#,
        r#"{"op":"program","person_only":"no"}"#,
        r#"{"op":"program","person_only":false,"pid":1}"#,
        r#"{"op":"tell_programs","pid":1}"#,
    ] {
        assert!(teller.ask(wrong).starts_with(r#"{"reply":"error""#), "{wrong}");
    }
}

pub(super) fn assert_program_messages(contract: &mut Contract, compositor: &Compositor, authority: &mut Control) {
    let mut first = compositor.app();
    first.open_toplevel("First", "foot", (200, 100), 0xff20_4080).unwrap();
    compositor.with(|state| state.set_peer_pid_of_window("First", 812));
    let mut second = compositor.app();
    second.open_toplevel("Second", "foot", (200, 100), 0xff20_4080).unwrap();
    compositor.with(|state| state.set_peer_pid_of_window("Second", 813));
    let reply = authority.ask(&contract.request("tell-programs"));
    contract.assert_reply("tell-programs", &reply);
    let reply = authority.ask(&contract.request("program"));
    contract.assert_reply("program", &reply);
}

#[test]
fn a_live_offer_and_any_prior_authority_cannot_act_on_a_secret_keeper() {
    for authority in [
        Authority::UseAlways,
        Authority::UseDisplay,
        Authority::Yolo,
        Authority::Opened,
    ] {
        let mut desk = Desk::new(authority, Told::AnotherProgram);
        super::trees::offer(&mut desk.keeper, &desk.keeper_window);
        let mut reader = TreeReader::connect(&desk.harness.sockets[THREAD].path).unwrap();
        let rev = super::trees::revision(&mut reader, &desk.keeper_id);
        desk.compositor.with(|state| state.hold_agent_pace_for_tests(true));
        let underway = desk
            .harness
            .thread(THREAD)
            .start_tree_act(&desk.keeper_id, &rev, "", 2, 1, 0)
            .unwrap();
        desk.harness.thread(THREAD).roundtrip().unwrap();
        desk.becomes_person_only();
        desk.compositor.with(|state| state.hold_agent_pace_for_tests(false));
        assert_eq!(
            desk.outcome(underway).reason_str(),
            Some("person_only"),
            "{authority:?}"
        );
        for (command, node, action) in [("notes::Save", 0, 0), ("", 2, 1)] {
            let op = desk
                .harness
                .thread(THREAD)
                .start_tree_act(&desk.keeper_id, &rev, command, node, action, 0)
                .unwrap();
            assert_eq!(desk.outcome(op).reason_str(), Some("person_only"), "{authority:?}");
        }
        desk.keeper.roundtrip().unwrap();
        assert!(!desk.keeper.events.iter().any(|event| event.name == "act"));
    }
}

#[test]
fn workspace_previews_exclude_person_only_and_unidentified_programs_even_after_a_grant() {
    use super::workspace_preview::{check_pixels, frame, open, press, refused};
    for told in [Told::AtItsFirstWindow, Told::Never, Told::AnotherProgram] {
        let mut desk = Desk::new(Authority::Opened, told);
        let request = open(1, THREAD, &desk.keeper_id);
        assert_eq!(reply(&mut desk.control, r#"{"op":"focus_agent"}"#), OK);
        press(&desk.compositor, InputSource::Human);
        if told == Told::AnotherProgram {
            assert_eq!(reply(&mut desk.control, &request), OK);
            check_pixels(&mut desk.control, 1, "d06010", &["402080"]);
            desk.becomes_person_only();
            assert_eq!(
                desk.control.message(),
                r#"{"event":"workspace_preview_ended","preview":1,"unavailable":true}"#
            );
            press(&desk.compositor, InputSource::Human);
        }
        refused(&mut desk.control, &request);
        refused(&mut desk.control, &frame(1));
    }
}

#[test]
fn workspace_preview_ends_when_a_protected_window_returns_and_leaves_in_one_batch() {
    protected_window_between_frames(super::workspace_preview::move_away_and_back);
}

#[test]
fn workspace_preview_ends_when_a_protected_window_is_restored_and_minimized_in_one_batch() {
    protected_window_between_frames(super::workspace_preview::minimize_and_restore);
}

fn protected_window_between_frames(actions: impl FnOnce(&str) -> [String; 2]) {
    use super::{
        agent_workspaces::{id_of, snapshot},
        workspace_preview::{batch_before_frame, check_pixels, open, press, refused},
    };

    let mut desk = Desk::new(Authority::Opened, Told::AtItsFirstWindow);
    let _ordinary = open_threads_window_and_toplevel(&mut desk.harness, THREAD, "Page");
    desk.teller.has_told(&desk.compositor, 3);
    let page = id_of(&snapshot(&mut desk.control), "Page");
    let [hide, show] = actions(&desk.keeper_id);
    let request = open(1, THREAD, &page);
    assert_eq!(reply(&mut desk.control, r#"{"op":"focus_agent"}"#), OK);
    press(&desk.compositor, InputSource::Human);
    refused(&mut desk.control, &request);
    assert_eq!(reply(&mut desk.control, &hide), OK);
    assert_eq!(reply(&mut desk.control, r#"{"op":"focus_agent"}"#), OK);
    press(&desk.compositor, InputSource::Human);
    assert_eq!(reply(&mut desk.control, &request), OK);
    check_pixels(&mut desk.control, 1, "d06010", &["402080"]);
    batch_before_frame(&mut desk.control, [show, hide], true);
    refused(&mut desk.control, &request);
    assert_eq!(reply(&mut desk.control, r#"{"op":"focus_agent"}"#), OK);
    press(&desk.compositor, InputSource::Human);
    assert_eq!(reply(&mut desk.control, &request), OK);
    check_pixels(&mut desk.control, 1, "d06010", &["402080"]);
}

#[test]
fn workspace_preview_waits_for_a_new_program_then_resumes_without_another_press() {
    use super::workspace_preview::{check_pixels, frame, open, paused, press, visibility};
    let mut desk = Desk::new(Authority::Opened, Told::AnotherProgram);
    assert_eq!(reply(&mut desk.control, r#"{"op":"focus_agent"}"#), OK);
    press(&desk.compositor, InputSource::Human);
    assert_eq!(reply(&mut desk.control, &open(1, THREAD, &desk.keeper_id)), OK);
    check_pixels(&mut desk.control, 1, "d06010", &["402080"]);
    desk.teller.now_says(None);
    let mut teller = Control::at(&desk.authority);
    teller.send(r#"{"op":"tell_programs"}"#);
    desk.keeper
        .open_toplevel("Later", "foot", (300, 200), 0xff80_4020)
        .unwrap();
    desk.keeper.roundtrip().unwrap();
    assert!(teller.message().starts_with(PROCESS));
    visibility(&mut desk.control, 1, false);
    paused(&mut desk.control, &frame(1));
    teller.send(r#"{"op":"program","person_only":false}"#);
    visibility(&mut desk.control, 1, true);
    check_pixels(&mut desk.control, 1, "804020", &["402080"]);
}

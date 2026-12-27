use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crowbar_compositor::InputSource;
use crowbar_probe::Client;
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_op_v1::reason, crowbar_agent_ops_v1},
        wayland::{wl_data_device, wl_data_device_manager},
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
    },
};

use super::{
    agent_workspaces::{open_threads_window, reply},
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
    WhenItConnects,
    WhenUsed,
    Never,
    AnotherProgram,
}

struct Teller {
    says: Arc<Mutex<Option<bool>>>,
    asked: Arc<Mutex<Vec<String>>>,
    gone: Arc<AtomicBool>,
}

impl Teller {
    fn start(authority: &Path, says: bool) -> Self {
        let mut control = Control::at(authority);
        let teller = Self {
            says: Arc::new(Mutex::new(Some(says))),
            asked: Arc::default(),
            gone: Arc::default(),
        };
        let (says, asked, gone) = (teller.says.clone(), teller.asked.clone(), teller.gone.clone());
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
                    let told = format!(r#"{{"op":"program","person_only":{person_only}}}"#);
                    if control.try_send(&told).is_err() {
                        return;
                    }
                }
            }
        });
        teller
    }

    fn now_says(&self, says: Option<bool>) {
        *self.says.lock().unwrap() = says;
    }

    fn times_asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    fn was_asked(&self, times: usize) {
        let deadline = Instant::now() + WAIT;
        while self.times_asked() < times {
            assert!(
                Instant::now() < deadline,
                "asked {} of {times} times",
                self.times_asked()
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.gone.store(true, Ordering::Relaxed);
    }
}

struct Desk {
    keeper: Client,
    keeper_id: String,
    other: Client,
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

fn listens(client: &mut Client) {
    client.listen_to_keyboard().unwrap();
    client.listen_to_pointer().unwrap();
    let seat = client.bind("wl_seat", 5).unwrap();
    let manager = client.bind(wl_data_device_manager::NAME, 3).unwrap();
    let device = client.new_id(wl_data_device::NAME);
    client
        .request(
            manager,
            wl_data_device_manager::Request::GetDataDevice {
                id: device,
                seat: ObjectId(seat),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
}

fn heard(client: &mut Client) -> Vec<String> {
    client.roundtrip().unwrap();
    let mut heard = Vec::new();
    client.events.retain(|event| {
        let input = matches!(
            event.interface,
            "wl_keyboard" | "wl_pointer" | "wl_data_device" | "wl_data_offer"
        );
        if input {
            heard.push(format!("{}.{}", event.interface, event.name));
        }
        !input
    });
    heard
}

fn until_heard(client: &mut Client, event: &str) {
    let deadline = Instant::now() + WAIT;
    while !heard(client).iter().any(|came| came == event) {
        assert!(Instant::now() < deadline, "{event} did not come");
        thread::sleep(Duration::from_millis(5));
    }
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
        listens(&mut other);
        other.open_toplevel(OTHER, "editor", (260, 180), 0xff40_2080).unwrap();
        teller.was_asked(3);

        teller.now_says(Some(told == Told::WhenItConnects));
        let mut keeper = if authority == Authority::Opened {
            open_threads_window(&mut harness, THREAD, KEEPER)
        } else {
            compositor.app()
        };
        teller.was_asked(4);
        listens(&mut keeper);
        if authority != Authority::Opened {
            keeper.open_toplevel(KEEPER, "foot", (300, 200), 0xff20_4080).unwrap();
        }
        teller.now_says(Some(false));

        let shell = open_drawer(&compositor, &mut control);
        let context = harness.lever.desktop_context().unwrap().clone();
        let id = |title: &str| context.window_by_title(title).unwrap().id.clone();
        let mut desk = Self {
            keeper_id: id(KEEPER),
            other_id: id(OTHER),
            keeper,
            other,
            hands,
            output,
            is_listed: match authority {
                Authority::None => false,
                Authority::UseOnce | Authority::UseAlways => told != Told::WhenItConnects,
                Authority::UseDisplay | Authority::Yolo | Authority::Opened => true,
            },
            harness,
            _shell: shell,
            control,
            teller,
            authority: path,
            compositor,
        };
        desk.give(authority, told);
        desk.teller.now_says(match told {
            Told::WhenItConnects | Told::AnotherProgram => Some(false),
            Told::WhenUsed => Some(true),
            Told::Never => None,
        });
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
        if kind == "use_window" && told == Told::WhenItConnects {
            assert_eq!(
                answer,
                r#"{"reply":"error","message":"only you can use that app's windows"}"#
            );
        } else {
            assert_eq!(answer, OK);
        }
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
                let context = self.harness.lever.desktop_context().unwrap().clone();
                let place = &context.windows[window];
                let display = context.displays.values().next().unwrap();
                let hands = &mut self.hands;
                let pointer = hands.pointer(Some(self.output));
                hands.move_to(
                    pointer,
                    ((place.x + 60) as u32, (place.y + 60) as u32),
                    (display.width as u32, display.height as u32),
                );
                hands.click(pointer);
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
            for told in [Told::WhenItConnects, Told::WhenUsed] {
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
fn while_nobody_tells_the_program_input_waits_and_is_then_refused_with_nothing_let_through() {
    thread::scope(|scope| {
        for authority in AUTHORITIES {
            scope.spawn(move || {
                let mut desk = Desk::new(authority, Told::Never);
                let keeper = desk.keeper_id.clone();
                let begun = Instant::now();
                let ops = OPS.map(|op| desk.start(op, &keeper));
                let keyboard = desk.hands.keyboard();
                let given = desk.hands.give_keyboard_later(&keeper);
                desk.hands.tap(keyboard, KEY_ALPHA);
                thread::sleep(SOON);
                assert_eq!(heard(&mut desk.keeper), [""; 0], "{authority:?}");
                for id in ops {
                    let outcome = desk.outcome(id);
                    assert_eq!(outcome.reason_str(), Some("unavailable"), "{authority:?}: {outcome:?}");
                }
                assert!(begun.elapsed() > Duration::from_secs(2), "{authority:?}");
                desk.hands
                    .client
                    .wait_until(|client| {
                        client
                            .events
                            .iter()
                            .any(|event| event.object == given && event.name == "refused")
                    })
                    .unwrap();
                drained(&desk.compositor);
                assert_eq!(heard(&mut desk.keeper), [""; 0], "{authority:?}");
            });
        }
    });
}

#[test]
fn keys_after_a_window_that_was_refused_the_keyboard_go_to_no_window() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
    assert_eq!(desk.hands.give_keyboard(&other), None);
    desk.teller.now_says(None);
    let given = desk.typed_later(&keeper);
    assert_eq!(desk.answer(given), ("refused", Some(reason::UNAVAILABLE)));
    drained(&desk.compositor);
    thread::sleep(SOON);
    assert_eq!(heard(&mut desk.keeper), [""; 0]);
    assert_eq!(heard(&mut desk.other), [""; 0]);
}

#[test]
fn a_window_whose_program_nobody_told_holds_back_no_input_for_the_next_window() {
    for closes in [true, false] {
        let mut desk = Desk::new(Authority::Yolo, Told::Never);
        let (keeper, other) = (desk.keeper_id.clone(), desk.other_id.clone());
        let begun = Instant::now();
        let given = desk.typed_later(&keeper);
        let next = desk.typed_later(&other);
        desk.teller.was_asked(5);
        if closes {
            drop(std::mem::replace(&mut desk.keeper, desk.compositor.app()));
            assert_eq!(desk.answer(given), ("refused", Some(reason::NOT_FOUND)));
        } else {
            assert_eq!(desk.answer(given), ("refused", Some(reason::UNAVAILABLE)));
        }
        let _again = Teller::start(&desk.authority, false);
        assert_eq!(desk.answer(next), ("done", None), "closes: {closes}");
        until_heard(&mut desk.other, "wl_keyboard.key");
        assert_eq!(
            begun.elapsed() < Duration::from_secs(3),
            closes,
            "{:?}",
            begun.elapsed()
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum Ends {
    Stop,
    StepIn,
    Lock,
}

fn waiting_input_ends(ends: Ends) {
    let mut desk = Desk::new(Authority::Yolo, Told::Never);
    desk.compositor
        .with(|state| state.set_human_hold_duration(Duration::from_millis(300)));
    let keeper = desk.keeper_id.clone();
    desk.the_person_uses(&keeper);
    let op = desk.start(Op::Key, &keeper);
    let given = desk.typed_later(&keeper);
    desk.teller.was_asked(5);
    assert_eq!(desk.events_waiting(), 3, "{ends:?}");
    let begun = Instant::now();
    let why = match ends {
        Ends::Stop => {
            assert_eq!(reply(&mut desk.control, r#"{"op":"stop_agent"}"#), OK);
            assert_eq!(desk.events_waiting(), 0);
            assert_eq!(reply(&mut desk.control, r#"{"op":"resume_agent"}"#), OK);
            reason::STOPPED
        }
        Ends::StepIn => {
            desk.compositor.key(KEY_ENTER, true);
            desk.compositor.key(KEY_ENTER, false);
            reason::STEPPED_IN
        }
        Ends::Lock => {
            desk.compositor.with(|state| state.lock("test"));
            reason::LOCKED
        }
    };
    let OpOutcome::Refused { reason: of_the_op, .. } = desk.outcome(op) else {
        panic!("{ends:?}: the op was done");
    };
    assert_eq!(of_the_op, why, "{ends:?}");
    assert_eq!(desk.answer(given), ("refused", Some(why)), "{ends:?}");
    drained(&desk.compositor);
    heard(&mut desk.keeper);
    thread::sleep(Duration::from_millis(400));
    assert!(
        begun.elapsed() < Duration::from_secs(3),
        "{ends:?}: the wait ended by itself"
    );
    let _again = Teller::start(&desk.authority, false);
    thread::sleep(SOON);
    drained(&desk.compositor);
    assert_eq!(heard(&mut desk.keeper), [""; 0], "{ends:?}");
}

#[test]
fn a_stop_the_person_stepping_in_or_the_lock_ends_virtual_input_that_waits_for_its_program() {
    thread::scope(|scope| {
        for ends in [Ends::Stop, Ends::StepIn, Ends::Lock] {
            scope.spawn(move || waiting_input_ends(ends));
        }
    });
}

#[test]
fn a_helper_that_starts_again_lets_the_input_that_waited_for_it_go_on_in_order() {
    let mut desk = Desk::new(Authority::UseAlways, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    let first = desk.start(Op::Move, &keeper);
    assert!(desk.outcome(first).is_done());
    desk.teller.now_says(None);
    desk.end_turn();
    heard(&mut desk.keeper);
    let asked = desk.teller.times_asked();
    let waiting = desk.start(Op::Key, &keeper);
    desk.teller.was_asked(asked + 1);
    let mut again = Teller::start(&desk.authority, false);
    assert!(desk.outcome(waiting).is_done());
    assert!(heard(&mut desk.keeper).contains(&"wl_keyboard.key".to_string()));
    let going_on = desk.start(Op::Key, &keeper);
    again.now_says(None);
    assert!(
        desk.outcome(going_on).is_done(),
        "a use that goes on was asked about again"
    );

    desk.end_turn();
    again.now_says(Some(true));
    std::mem::swap(&mut desk.teller, &mut again);
    let refused = desk.start(Op::Key, &keeper);
    assert_eq!(desk.outcome(refused).reason_str(), Some("person_only"));
}

#[test]
fn a_press_held_when_the_program_becomes_one_only_the_person_may_use_is_never_let_go_into_a_click() {
    let mut desk = Desk::new(Authority::Yolo, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    let held = desk.start(Op::Press, &keeper);
    assert!(desk.outcome(held).is_done());
    assert!(heard(&mut desk.keeper).contains(&"wl_pointer.button".to_string()));
    desk.teller.now_says(Some(true));
    let another = desk.harness.thread("t-another").click(&keeper, 40, 40, LEFT, 1, 0);
    assert_eq!(another.unwrap().reason_str(), Some("person_only"));
    desk.harness.lever.desktop_context().unwrap();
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
    let asked = desk.teller.times_asked();
    let mut prompt = desk.compositor.app();
    listens(&mut prompt);
    desk.teller.was_asked(asked + 1);
    prompt.open_toplevel("Allow", "foot", (900, 700), 0xffaa_2020).unwrap();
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

#[test]
fn the_person_uses_the_window_as_before_and_a_thread_still_sees_it() {
    let mut desk = Desk::new(Authority::Yolo, Told::WhenItConnects);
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
fn many_programs_that_connect_are_asked_about_one_at_a_time_and_a_use_is_asked_about_first() {
    let mut desk = Desk::new(Authority::UseAlways, Told::AnotherProgram);
    let keeper = desk.keeper_id.clone();
    desk.compositor
        .with(|state| state.set_peer_pid_of_window(KEEPER, 424_242));
    desk.teller.now_says(None);
    let asked = desk.teller.times_asked();
    let crowd: Vec<Client> = (0..40).map(|_| desk.compositor.app()).collect();
    desk.teller.was_asked(asked + 1);
    let key = desk.start(Op::Key, &keeper);
    desk.harness.thread(THREAD).roundtrip().unwrap();
    thread::sleep(SOON);
    assert_eq!(
        desk.teller.times_asked(),
        asked + 1,
        "more than one question waited for an answer"
    );
    drop(crowd);
    desk.compositor.client_count();
    let again = Teller::start(&desk.authority, false);
    assert!(desk.outcome(key).is_done());
    let questions = again.asked.lock().unwrap().clone();
    let of_the_use = questions.iter().position(|asked| asked.contains("424242")).unwrap();
    assert!(of_the_use <= 1, "{questions:?}");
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
    let _app = compositor.app();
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

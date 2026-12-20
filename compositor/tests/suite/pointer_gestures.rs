use crate::common::{
    Compositor,
    agent_ops::{LeverOpsHarness, OpOutcome},
};
use crowbar_probe::Client;
use fulcrum_sys::libinput::{Gesture, GestureKind};
use fulcrum_wire::{
    Arg, Fixed, ObjectId,
    protocol::{
        pointer_gestures_unstable_v1::{
            zwp_pointer_gesture_pinch_v1, zwp_pointer_gesture_swipe_v1, zwp_pointer_gestures_v1,
        },
        wayland::{wl_pointer, wl_seat},
    },
};

const PINCH: Gesture = Gesture::Begin {
    kind: GestureKind::Pinch,
    fingers: 2,
};

fn pinch_client(compositor: &Compositor) -> (Client, u32, u32, u32) {
    let mut client = compositor.app();
    client
        .open_toplevel("pinch", "test.pinch", (1000, 700), 0xff20_2020)
        .unwrap();
    compositor.pointer(640, 400);
    let gestures = client.bind(zwp_pointer_gestures_v1::NAME, 1).unwrap();
    let (pointer, pinch) = subscribe(&mut client, gestures);
    (client, pointer, pinch, gestures)
}

fn subscribe(client: &mut Client, gestures: u32) -> (u32, u32) {
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    let pointer = client.new_id("wl_pointer");
    client
        .request(seat, wl_seat::Request::GetPointer { id: pointer })
        .unwrap();
    client.take_pointer_events().unwrap();
    let pinch = client.new_id(zwp_pointer_gesture_pinch_v1::NAME);
    client
        .request(
            gestures,
            zwp_pointer_gestures_v1::Request::GetPinchGesture {
                id: pinch,
                pointer: ObjectId(pointer.0),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    (pointer.0, pinch.0)
}

#[test]
fn a_touchpad_pinch_reaches_the_focused_surface_with_absolute_scale() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);

    compositor.with(|state| state.pointer_gesture(10, PINCH));
    compositor.with(|state| {
        state.pointer_gesture(
            11,
            Gesture::Pinch {
                dx: 1.5,
                dy: -2.0,
                scale: 1.25,
                rotation: 3.0,
            },
        );
    });
    compositor.with(|state| {
        state.pointer_gesture(
            12,
            Gesture::End {
                kind: GestureKind::Pinch,
                cancelled: false,
            },
        );
    });
    client.roundtrip().unwrap();

    let begin = client.take_event(pinch, "begin").unwrap();
    assert!(matches!(
        begin.args.as_slice(),
        [Arg::Uint(_), Arg::Uint(10), Arg::Object(Some(_)), Arg::Uint(2)]
    ));
    let update = client.take_event(pinch, "update").unwrap();
    assert!(matches!(
        update.args.as_slice(),
        [
            Arg::Uint(11),
            Arg::Fixed(Fixed(384)),
            Arg::Fixed(Fixed(-512)),
            Arg::Fixed(Fixed(320)),
            Arg::Fixed(Fixed(768))
        ]
    ));
    let end = client.take_event(pinch, "end").unwrap();
    assert!(matches!(
        end.args.as_slice(),
        [Arg::Uint(_), Arg::Uint(12), Arg::Int(0)]
    ));
}

#[test]
fn losing_pointer_focus_cancels_the_active_pinch_and_sends_no_new_begin() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);

    compositor.with(|state| state.pointer_gesture(20, PINCH));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    compositor.pointer(1, 1);
    client.roundtrip().unwrap();
    let end = client.take_event(pinch, "end").unwrap();
    assert!(matches!(end.args.as_slice(), [Arg::Uint(_), Arg::Uint(_), Arg::Int(1)]));

    compositor.with(|state| state.pointer_gesture(21, PINCH));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_none());
}

#[test]
fn destroying_a_pinch_object_stops_its_active_delivery() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);

    compositor.with(|state| state.pointer_gesture(30, PINCH));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    client
        .request(pinch, zwp_pointer_gesture_pinch_v1::Request::Destroy)
        .unwrap();
    client.roundtrip().unwrap();
    compositor.with(|state| {
        state.pointer_gesture(
            31,
            Gesture::Pinch {
                dx: 1.0,
                dy: 1.0,
                scale: 1.1,
                rotation: 0.0,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.events.iter().all(|event| event.object != pinch));
}

#[test]
fn a_version_one_client_can_subscribe_to_both_gestures_on_one_pointer() {
    let compositor = Compositor::start();
    let (mut client, pointer, pinch, gestures) = pinch_client(&compositor);
    let swipe = client.new_id(zwp_pointer_gesture_swipe_v1::NAME);
    client
        .request(
            gestures,
            zwp_pointer_gestures_v1::Request::GetSwipeGesture {
                id: swipe,
                pointer: ObjectId(pointer),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.with(|state| {
        state.pointer_gesture(
            40,
            Gesture::Begin {
                kind: GestureKind::Swipe,
                fingers: 3,
            },
        );
        state.pointer_gesture(41, Gesture::Swipe { dx: -5., dy: 2. });
        state.pointer_gesture(
            42,
            Gesture::End {
                kind: GestureKind::Swipe,
                cancelled: true,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_none());
    assert!(matches!(
        client.take_event(swipe.0, "begin").unwrap().args.as_slice(),
        [Arg::Uint(_), Arg::Uint(40), Arg::Object(Some(_)), Arg::Uint(3)]
    ));
    assert!(matches!(
        client.take_event(swipe.0, "update").unwrap().args.as_slice(),
        [Arg::Uint(41), Arg::Fixed(Fixed(-1280)), Arg::Fixed(Fixed(512))]
    ));
    assert!(matches!(
        client.take_event(swipe.0, "end").unwrap().args.as_slice(),
        [Arg::Uint(_), Arg::Uint(42), Arg::Int(1)]
    ));
    client
        .request(swipe.0, zwp_pointer_gesture_swipe_v1::Request::Destroy)
        .unwrap();
    client.roundtrip().unwrap();
}

#[test]
fn releasing_another_clients_pointer_cannot_cancel_a_pinch() {
    let compositor = Compositor::start();
    let (mut client, pointer, pinch, _) = pinch_client(&compositor);
    let mut other = compositor.app();
    let seat = other.bind(wl_seat::NAME, 7).unwrap();
    let other_pointer = other.new_id(wl_pointer::NAME);
    other
        .request(seat, wl_seat::Request::GetPointer { id: other_pointer })
        .unwrap();
    other.roundtrip().unwrap();
    compositor.with(|state| state.pointer_gesture(50, PINCH));
    other.request(other_pointer.0, wl_pointer::Request::Release).unwrap();
    other.roundtrip().unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    assert!(client.take_event(pinch, "end").is_none());
    client.request(pointer, wl_pointer::Request::Release).unwrap();
    client.roundtrip().unwrap();
    assert!(matches!(
        client.take_event(pinch, "end").unwrap().args.as_slice(),
        [Arg::Uint(_), Arg::Uint(_), Arg::Int(1)]
    ));
    compositor.with(|state| state.pointer_gesture(51, PINCH));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_none());
}

#[test]
fn locking_cancels_the_gesture_and_prevents_further_delivery() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);
    compositor.with(|state| {
        state.pointer_gesture(60, PINCH);
        state.lock("test");
        state.pointer_gesture(61, PINCH);
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    assert!(matches!(
        client.take_event(pinch, "end").unwrap().args.as_slice(),
        [Arg::Uint(_), Arg::Uint(_), Arg::Int(1)]
    ));
    assert!(client.take_event(pinch, "begin").is_none());
}

#[test]
fn only_subscribed_gestures_take_pointer_focus_back_from_the_agent() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_yolo_mode(true));
    let (mut client, pointer, pinch, _) = pinch_client(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let agent = harness.thread("t-gestures");
    let id = agent.context.window_by_title("pinch").unwrap().id.clone();
    assert!(matches!(
        agent.pointer_move(&id, 50, 50, 0).unwrap(),
        OpOutcome::Done { .. }
    ));
    let events = client.take_pointer_events().unwrap();
    assert!(events.iter().any(|e| e.name == "enter"));
    compositor.with(|state| {
        state.pointer_gesture(
            70,
            Gesture::Begin {
                kind: GestureKind::Swipe,
                fingers: 3,
            },
        );
    });
    assert!(client.take_pointer_events().unwrap().is_empty());
    compositor.with(|state| state.pointer_gesture(71, PINCH));
    client.roundtrip().unwrap();
    let enter = client
        .events
        .iter()
        .position(|e| e.object == pointer && e.name == "enter")
        .unwrap();
    let begin = client
        .events
        .iter()
        .position(|e| e.object == pinch && e.name == "begin")
        .unwrap();
    assert!(enter < begin);
    client.events.clear();
    assert!(matches!(
        agent.pointer_move(&id, 75, 70, 0).unwrap(),
        OpOutcome::Done { .. }
    ));
    client.roundtrip().unwrap();
    let end = client
        .events
        .iter()
        .position(|e| e.object == pinch && e.name == "end")
        .unwrap();
    let leave = client
        .events
        .iter()
        .position(|e| e.object == pointer && e.name == "leave")
        .unwrap();
    assert!(end < leave);
    assert!(matches!(client.events[end].args.as_slice(), [_, _, Arg::Int(1)]));
}

#[test]
fn releasing_one_of_two_pointers_keeps_the_other_pinch_in_progress() {
    let compositor = Compositor::start();
    let (mut client, pointer, first, gestures) = pinch_client(&compositor);
    let (_, second) = subscribe(&mut client, gestures);
    let update = Gesture::Pinch {
        dx: 0.,
        dy: 0.,
        scale: 1.3,
        rotation: 0.,
    };
    compositor.with(move |state| {
        state.pointer_gesture(80, PINCH);
        state.pointer_gesture(81, update);
        state.pointer_gesture(82, Gesture::Swipe { dx: 4., dy: 3. });
    });
    client.request(pointer, wl_pointer::Request::Release).unwrap();
    client.roundtrip().unwrap();
    for id in [first, second] {
        assert!(client.take_event(id, "begin").is_some());
        assert!(client.take_event(id, "update").is_some());
    }
    assert!(matches!(
        client.take_event(first, "end").unwrap().args.as_slice(),
        [_, Arg::Uint(81), Arg::Int(1)]
    ));
    assert!(client.take_event(second, "end").is_none());
    compositor.with(move |state| {
        state.pointer_gesture(83, update);
        state.pointer_gesture(
            84,
            Gesture::End {
                kind: GestureKind::Pinch,
                cancelled: false,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(second, "update").is_some());
    assert!(matches!(
        client.take_event(second, "end").unwrap().args.as_slice(),
        [_, Arg::Uint(84), Arg::Int(0)]
    ));
    assert!(client.events.iter().all(|event| event.object != first));
}

#[test]
fn destroying_the_window_cancels_a_pinch_on_its_surface() {
    use fulcrum_wire::protocol::{
        wayland::wl_surface,
        xdg_shell::{xdg_surface, xdg_toplevel},
    };
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("pinch", "test.pinch", (1000, 700), 0xff20_2020)
        .unwrap();
    compositor.pointer(640, 400);
    let gestures = client.bind(zwp_pointer_gestures_v1::NAME, 1).unwrap();
    let (_, pinch) = subscribe(&mut client, gestures);
    compositor.with(|state| state.pointer_gesture(90, PINCH));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    client.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    client
        .request(window.xdg_surface, xdg_surface::Request::Destroy)
        .unwrap();
    client.request(window.surface, wl_surface::Request::Destroy).unwrap();
    client.roundtrip().unwrap();
    assert!(matches!(
        client.take_event(pinch, "end").unwrap().args.as_slice(),
        [_, Arg::Uint(90), Arg::Int(1)]
    ));
    assert!(client.take_event(pinch, "end").is_none());
}

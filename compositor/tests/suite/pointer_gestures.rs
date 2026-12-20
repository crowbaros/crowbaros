use crate::common::Compositor;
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

fn pinch_client(compositor: &Compositor) -> (Client, u32, u32, u32) {
    let mut client = compositor.app();
    client
        .open_toplevel("pinch", "test.pinch", (1000, 700), 0xff20_2020)
        .unwrap();
    compositor.pointer(640, 400);
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    let pointer = client.new_id("wl_pointer");
    client
        .request(seat, wl_seat::Request::GetPointer { id: pointer })
        .unwrap();
    client.take_pointer_events().unwrap();
    let gestures = client.bind(zwp_pointer_gestures_v1::NAME, 1).unwrap();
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
    (client, pointer.0, pinch.0, gestures)
}

#[test]
fn a_touchpad_pinch_reaches_the_focused_surface_with_absolute_scale() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);

    compositor.with(|state| {
        state.pointer_gesture(
            10,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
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

    compositor.with(|state| {
        state.pointer_gesture(
            20,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    compositor.pointer(1, 1);
    client.roundtrip().unwrap();
    let end = client.take_event(pinch, "end").unwrap();
    assert!(matches!(end.args.as_slice(), [Arg::Uint(_), Arg::Uint(_), Arg::Int(1)]));

    compositor.with(|state| {
        state.pointer_gesture(
            21,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_none());
}

#[test]
fn destroying_a_pinch_object_stops_its_active_delivery() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);

    compositor.with(|state| {
        state.pointer_gesture(
            30,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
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
    compositor.with(|state| {
        state.pointer_gesture(
            50,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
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
    compositor.with(|state| {
        state.pointer_gesture(
            51,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_none());
}

#[test]
fn locking_cancels_the_gesture_and_prevents_further_delivery() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);
    compositor.with(|state| {
        state.pointer_gesture(
            60,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
        state.lock("test");
        state.pointer_gesture(
            61,
            Gesture::Begin {
                kind: GestureKind::Pinch,
                fingers: 2,
            },
        );
    });
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    assert!(matches!(
        client.take_event(pinch, "end").unwrap().args.as_slice(),
        [Arg::Uint(_), Arg::Uint(_), Arg::Int(1)]
    ));
    assert!(client.take_event(pinch, "begin").is_none());
}

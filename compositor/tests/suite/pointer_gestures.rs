use crate::common::Compositor;
use crowbar_probe::Client;
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        pointer_gestures_unstable_v1::{zwp_pointer_gesture_pinch_v1, zwp_pointer_gestures_v1},
        wayland::wl_seat,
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

    compositor.with(|state| state.pinch_begin_for_tests(10, 2));
    compositor.with(|state| state.pinch_update_for_tests(11, 1.5, -2.0, 1.25, 3.0));
    compositor.with(|state| state.pinch_end_for_tests(12, false));
    client.roundtrip().unwrap();

    let begin = client.take_event(pinch, "begin").unwrap();
    assert!(matches!(
        begin.args.as_slice(),
        [Arg::Uint(_), Arg::Uint(10), Arg::Object(Some(_)), Arg::Uint(2)]
    ));
    let update = client.take_event(pinch, "update").unwrap();
    assert!(matches!(
        update.args.as_slice(),
        [Arg::Uint(11), Arg::Fixed(dx), Arg::Fixed(dy), Arg::Fixed(scale), Arg::Fixed(rotation)]
            if dx.to_f64() == 1.5 && dy.to_f64() == -2.0 && scale.to_f64() == 1.25 && rotation.to_f64() == 3.0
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

    compositor.with(|state| state.pinch_begin_for_tests(20, 2));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    compositor.pointer(1, 1);
    client.roundtrip().unwrap();
    let end = client.take_event(pinch, "end").unwrap();
    assert!(matches!(end.args.as_slice(), [Arg::Uint(_), Arg::Uint(_), Arg::Int(1)]));

    compositor.with(|state| state.pinch_begin_for_tests(21, 2));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_none());
}

#[test]
fn destroying_a_pinch_object_stops_its_active_delivery() {
    let compositor = Compositor::start();
    let (mut client, _, pinch, _) = pinch_client(&compositor);

    compositor.with(|state| state.pinch_begin_for_tests(30, 2));
    client.roundtrip().unwrap();
    assert!(client.take_event(pinch, "begin").is_some());
    client
        .request(pinch, zwp_pointer_gesture_pinch_v1::Request::Destroy)
        .unwrap();
    compositor.with(|state| state.pinch_update_for_tests(31, 1.0, 1.0, 1.1, 0.0));
    client.roundtrip().unwrap();
    assert!(client.events.iter().all(|event| event.object != pinch));
}

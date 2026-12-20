// SPDX-License-Identifier: MIT

use std::{
    io::{IoSliceMut, Read},
    mem::MaybeUninit,
    os::unix::net::{UnixListener, UnixStream},
    time::{Duration, Instant},
};

use crate::common::{Compositor, contract::Contract, control::Control, keys_heard};
use crowbar_compositor::{InputSource, State, lock::LOCKED_BACKGROUND};
use crowbar_probe::Client;
use fulcrum_sys::libinput::{Gesture, GestureKind};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        idle_inhibit_unstable_v1::zwp_idle_inhibit_manager_v1,
        pointer_gestures_unstable_v1::{
            zwp_pointer_gesture_pinch_v1, zwp_pointer_gesture_swipe_v1, zwp_pointer_gestures_v1,
        },
        wayland::wl_seat,
        xdg_shell::xdg_toplevel,
    },
};
use rustix::{
    event::{PollFd, PollFlags, poll},
    net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg},
};

const BACKGROUND: u32 = 0xffaa_8844;
const SEA: u32 = 0xff20_7090;
const SKY: u32 = 0xff80_aac0;
const OFFER: Duration = Duration::from_millis(80);
const WAIT: Duration = Duration::from_secs(4);

fn listen(compositor: &Compositor) -> UnixListener {
    let path = compositor.dir.join("idle");
    let listener = UnixListener::bind(&path).unwrap();
    compositor.with(move |state| state.offer_idle_art(path, OFFER));
    listener
}

fn offered(listener: &UnixListener, timeout: Duration) -> bool {
    let timeout = timeout.try_into().unwrap();
    poll(&mut [PollFd::new(listener, PollFlags::IN)], Some(&timeout)).unwrap() != 0
}

fn invitation(listener: &UnixListener) -> (UnixStream, UnixStream) {
    assert!(offered(listener, WAIT));
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut storage = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut data = [0; 16];
    let mut control = RecvAncillaryBuffer::new(&mut storage);
    let reply = recvmsg(
        &stream,
        &mut [IoSliceMut::new(&mut data)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )
    .unwrap();
    let mut contract = Contract::of("idle-art");
    assert_eq!(&data[..reply.bytes], contract.file("invite").as_bytes());
    contract.every_file_was_read();
    let mut fds = Vec::new();
    for msg in control.drain() {
        if let RecvAncillaryMessage::ScmRights(rights) = msg {
            fds.extend(rights);
        }
    }
    assert_eq!(fds.len(), 1);
    (stream, UnixStream::from(fds.pop().unwrap()))
}

fn ended(mut permission: UnixStream) {
    assert_eq!(permission.read(&mut [0]).unwrap(), 0);
}

fn display(player: &mut Client, index: usize, colour: u32) {
    let name = player
        .globals
        .iter()
        .filter(|g| g.interface == "wl_output")
        .nth(index)
        .unwrap()
        .name;
    let output = player.bind_name(name, "wl_output", 1).unwrap();
    player
        .open_toplevel_then("idle", "murmuration", (16, 16), colour, |client, view| {
            client.request(
                view.toplevel,
                xdg_toplevel::Request::SetFullscreen {
                    output: Some(ObjectId(output)),
                },
            )
        })
        .unwrap();
    player.roundtrip().unwrap();
}

fn shown(compositor: &Compositor, listener: &UnixListener) -> (UnixStream, Client) {
    let (permission, stream) = invitation(listener);
    let mut player = Client::new(stream).unwrap();
    display(&mut player, 0, SEA);
    assert_eq!(compositor.screen(0).pixel(64, 64), Some(SEA));
    (permission, player)
}

fn desktop(compositor: &Compositor) -> (Client, u32) {
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let window = app
        .open_toplevel("Work", "murmuration", (200, 100), BACKGROUND)
        .unwrap();
    compositor.click(64, 64);
    keys_heard(&mut app);
    assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
    (app, window.surface)
}

fn gesture_client(compositor: &Compositor, kind: GestureKind) -> (Client, u32) {
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.open_toplevel("Work", "murmuration", (200, 100), BACKGROUND)
        .unwrap();
    compositor.pointer(64, 64);
    app.take_pointer_events().unwrap();
    let gestures = app.bind(zwp_pointer_gestures_v1::NAME, 1).unwrap();
    let seat = app.bind(wl_seat::NAME, 7).unwrap();
    let pointer = app.new_id("wl_pointer");
    app.request(seat, wl_seat::Request::GetPointer { id: pointer }).unwrap();
    app.take_pointer_events().unwrap();
    let gesture = app.new_id(match kind {
        GestureKind::Pinch => zwp_pointer_gesture_pinch_v1::NAME,
        GestureKind::Swipe => zwp_pointer_gesture_swipe_v1::NAME,
    });
    app.request(
        gestures,
        match kind {
            GestureKind::Pinch => zwp_pointer_gestures_v1::Request::GetPinchGesture {
                id: gesture,
                pointer: ObjectId(pointer.0),
            },
            GestureKind::Swipe => zwp_pointer_gestures_v1::Request::GetSwipeGesture {
                id: gesture,
                pointer: ObjectId(pointer.0),
            },
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    (app, gesture.0)
}

#[test]
fn an_invited_display_only_draws_on_its_own_outputs_and_never_takes_the_keyboard() {
    let compositor = Compositor::start();
    compositor.with(|state| state.add_output("SECOND", (640, 480), 75_000));
    let (mut app, _) = desktop(&compositor);
    let listener = listen(&compositor);
    let (permission, mut player) = shown(&compositor, &listener);
    let mut interfaces = player.interfaces();
    interfaces.dedup();
    assert_eq!(
        interfaces,
        [
            "wl_compositor",
            "wl_output",
            "wl_shm",
            "wl_subcompositor",
            "wp_fractional_scale_manager_v1",
            "wp_presentation",
            "wp_viewporter",
            "xdg_wm_base",
            "zwp_linux_dmabuf_v1",
            "zxdg_decoration_manager_v1",
            "zxdg_output_manager_v1",
        ]
    );
    assert_eq!(compositor.screen(1).pixel(12, 12), Some(LOCKED_BACKGROUND));
    display(&mut player, 1, SKY);
    assert_eq!(compositor.screen(0).pixel(1279, 799), Some(SEA));
    assert_eq!(compositor.screen(1).pixel(639, 479), Some(SKY));
    assert_eq!(compositor.with(|state| state.window_rects().len()), 1);
    compositor.chord(&[30]);
    ended(permission);
    assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
    assert!(keys_heard(&mut app).is_empty());
    compositor.chord(&[31]);
    assert_eq!(keys_heard(&mut app), [31, 31]);
    display(&mut player, 0, SKY);
    assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
}

#[test]
fn a_player_stuck_before_or_after_mapping_cannot_delay_lock_or_draw_on_return() {
    for mapped in [false, true] {
        let compositor = Compositor::start();
        let (_app, _) = desktop(&compositor);
        compositor.with(|state| state.lock_after_idle(Some(Duration::from_millis(600))));
        let listener = listen(&compositor);
        let (permission, stream) = invitation(&listener);
        let mut client = Client::new(stream).unwrap();
        if mapped {
            display(&mut client, 0, SEA);
        }
        ended(permission);
        assert!(compositor.with(|state| state.locked()));
        assert_eq!(compositor.screen(0).pixel(64, 64), Some(LOCKED_BACKGROUND));
        assert!(!offered(&listener, OFFER * 2));
        compositor.with(State::unlock);
        assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
        let (next, _new_display) = invitation(&listener);
        compositor.with(|state| state.lock("suspend"));
        ended(next);
        assert_eq!(compositor.screen(0).pixel(64, 64), Some(LOCKED_BACKGROUND));
    }
}

#[test]
fn losing_either_peer_ends_only_this_visit() {
    for lose_player in [true, false] {
        let compositor = Compositor::start();
        let (_app, _) = desktop(&compositor);
        let listener = listen(&compositor);
        let (permission, mut player) = shown(&compositor, &listener);
        if lose_player {
            drop(player);
            ended(permission);
        } else {
            drop(permission);
            player.roundtrip().unwrap();
        }
        let deadline = Instant::now() + WAIT;
        while compositor.screen(0).pixel(64, 64) != Some(BACKGROUND) {
            assert!(Instant::now() < deadline);
        }
        assert!(!offered(&listener, OFFER * 2));
        compositor.pointer(200, 200);
        let (next, _stream) = invitation(&listener);
        compositor.pointer(202, 200);
        ended(next);
        assert!(!compositor.with(|state| state.locked()));
    }
}

#[test]
fn output_loss_switching_away_and_power_changes_end_the_visit() {
    for action in 0..4 {
        let compositor = Compositor::start();
        let listener = listen(&compositor);
        let (permission, _player) = shown(&compositor, &listener);
        compositor.with(move |state| match action {
            0 => state.remove_output(state.outputs()[0].number),
            1 => state.ask_set_covered(true),
            2 => state.lock_after_idle(Some(Duration::from_secs(120))),
            _ => {
                state.pointer_button(0x110, true, 0);
                state.pointer_button(0x110, false, 0);
            }
        });
        ended(permission);
        assert!(!compositor.with(|state| state.locked()));
        assert_eq!(compositor.with(|state| state.held_keys_and_buttons()), (vec![], vec![]));
    }
}

#[test]
fn an_inhibitor_even_under_the_picture_keeps_the_desktop_awake() {
    for before in [false, true] {
        let compositor = Compositor::start();
        let (mut app, surface) = desktop(&compositor);
        let manager = app.bind(zwp_idle_inhibit_manager_v1::NAME, 1).unwrap();
        let inhibit = |app: &mut Client| {
            let id = app.new_id("zwp_idle_inhibitor_v1");
            app.request(
                manager,
                zwp_idle_inhibit_manager_v1::Request::CreateInhibitor {
                    id,
                    surface: ObjectId(surface),
                },
            )
            .unwrap();
            app.roundtrip().unwrap();
        };
        if before {
            inhibit(&mut app);
        }
        let listener = listen(&compositor);
        if !before {
            let (permission, _player) = shown(&compositor, &listener);
            inhibit(&mut app);
            ended(permission);
        }
        assert!(!offered(&listener, OFFER * 3));
        assert!(compositor.with(|state| state.idle_inhibited()));
        assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
    }
}

#[test]
fn a_missing_launcher_never_moves_the_lock_deadline() {
    let compositor = Compositor::start();
    let missing = compositor.dir.join("missing");
    compositor.with(move |state| {
        state.lock_after_idle(Some(OFFER * 2));
        state.offer_idle_art(missing, OFFER);
    });
    let deadline = Instant::now() + WAIT;
    while !compositor.with(|state| state.locked()) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_wake_chord_does_not_type_or_launch_but_super_escape_still_stops() {
    const SUPER: u32 = 125;
    const ESCAPE: u32 = 1;
    for keys in [&[SUPER][..], &[42], &[29, 30], &[SUPER, ESCAPE]] {
        let compositor = Compositor::start();
        let (mut app, _) = desktop(&compositor);
        let mut control = Control::connect(&compositor);
        let listener = listen(&compositor);
        let (permission, _player) = shown(&compositor, &listener);
        compositor.chord(keys);
        ended(permission);
        if keys.contains(&ESCAPE) {
            assert_eq!(control.message(), r#"{"event":"stop_agent"}"#);
            let shares = control.message();
            assert!(shares.starts_with(r#"{"event":"shares_changed","#) && shares.contains(r#""stopped":true"#));
        }
        let reply = control.ask(r#"{"op":"snapshot"}"#);
        assert!(reply.starts_with(r#"{"reply":"snapshot""#), "{keys:?} {reply}");
        assert!(keys_heard(&mut app).is_empty());
        assert_eq!(compositor.with(|state| state.held_keys_and_buttons()), (vec![], vec![]));
        compositor.chord(&[31]);
        assert_eq!(keys_heard(&mut app), [31, 31]);
    }
}

#[test]
fn a_suspend_deadline_retires_art_even_with_lock_disabled() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.ask(r#"{"op":"configure_power","lock_after_secs":0,"suspend_after_secs":1}"#),
        r#"{"reply":"ok"}"#
    );
    let listener = listen(&compositor);
    let (permission, _player) = shown(&compositor, &listener);
    ended(permission);
    assert!(!compositor.with(|state| state.locked()));
    assert_ne!(compositor.screen(0).pixel(64, 64), Some(SEA));
    assert!(!offered(&listener, OFFER * 2));
}

#[test]
fn a_lock_due_at_or_before_the_offer_wins() {
    for delay in [OFFER / 2, OFFER] {
        let compositor = Compositor::start();
        compositor.with(move |state| state.lock_after_idle(Some(delay)));
        let listener = listen(&compositor);
        assert!(!offered(&listener, OFFER * 3));
        assert!(compositor.with(|state| state.locked()));
    }
}

#[test]
fn waking_by_click_or_scroll_does_not_act_on_the_window_beneath() {
    for (scroll, modifier) in [(false, false), (true, false), (false, true), (true, true)] {
        let compositor = Compositor::start();
        let (mut app, _) = desktop(&compositor);
        app.listen_to_pointer().unwrap();
        compositor.pointer(65, 65);
        app.take_pointer_events().unwrap();
        let listener = listen(&compositor);
        let (permission, _player) = shown(&compositor, &listener);
        let action = move |state: &mut State| {
            if scroll {
                state.pointer_axis_from(InputSource::Human, 0.0, 3.0, 0);
            } else {
                state.pointer_button(0x110, true, 0);
                state.pointer_button(0x110, false, 0);
            }
        };
        if modifier {
            compositor.key(29, true);
        }
        compositor.with(action);
        if modifier {
            compositor.key(29, false);
        }
        ended(permission);
        let heard = |client: &mut Client| {
            client
                .take_pointer_events()
                .unwrap()
                .iter()
                .any(|event| matches!(event.name, "button" | "axis"))
        };
        assert!(!heard(&mut app), "scroll={scroll} modifier={modifier}");
        compositor.with(action);
        assert!(heard(&mut app));
    }
}

#[test]
fn waking_by_touchpad_gesture_consumes_the_begin_event() {
    for kind in [GestureKind::Pinch, GestureKind::Swipe] {
        let compositor = Compositor::start();
        let (mut app, gesture) = gesture_client(&compositor, kind);
        let listener = listen(&compositor);
        let (permission, _player) = shown(&compositor, &listener);

        compositor.with(move |state| {
            state.pointer_gesture(10, Gesture::Begin { kind, fingers: 2 });
        });
        app.roundtrip().unwrap();
        assert!(app.take_event(gesture, "begin").is_none(), "{kind:?}");
        ended(permission);

        compositor.with(move |state| {
            state.pointer_gesture(11, Gesture::Begin { kind, fingers: 2 });
        });
        app.roundtrip().unwrap();
        assert!(app.take_event(gesture, "begin").is_some(), "{kind:?}");
    }
}

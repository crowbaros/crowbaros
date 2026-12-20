// SPDX-License-Identifier: MIT

use std::{
    io::{IoSliceMut, Read},
    mem::MaybeUninit,
    os::unix::net::{UnixListener, UnixStream},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::common::{Compositor, contract::Contract, control::Control, keys_heard, own_uid};
use crowbar_compositor::{
    InputSource, State,
    backend::headless::{Headless, PlaneLog},
    lock::LOCKED_BACKGROUND,
};
use crowbar_probe::{Client, LayerRequest, Toplevel};
use fulcrum_sys::libinput::{Gesture, GestureKind};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        idle_inhibit_unstable_v1::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1},
        pointer_gestures_unstable_v1::{
            zwp_pointer_gesture_pinch_v1, zwp_pointer_gesture_swipe_v1, zwp_pointer_gestures_v1,
        },
        wayland::{wl_seat, wl_surface},
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager},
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

fn small_display() -> Compositor {
    Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("ONE", (320, 240), 60_000);
        state.set_backend(Headless::default());
    })
}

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

fn display(player: &mut Client, index: usize, colour: u32) -> Toplevel {
    let name = player
        .globals
        .iter()
        .filter(|g| g.interface == "wl_output")
        .nth(index)
        .unwrap()
        .name;
    let output = player.bind_name(name, "wl_output", 1).unwrap();
    let view = player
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
    view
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
        let compositor = small_display();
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
            id.0
        };
        let inhibitor = before.then(|| inhibit(&mut app));
        let listener = listen(&compositor);
        let inhibitor = inhibitor.unwrap_or_else(|| {
            let (permission, _player) = shown(&compositor, &listener);
            let id = inhibit(&mut app);
            ended(permission);
            id
        });
        assert!(!offered(&listener, OFFER * 3));
        assert!(compositor.with(|state| state.idle_inhibited()));
        assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
        app.request(inhibitor, zwp_idle_inhibitor_v1::Request::Destroy).unwrap();
        app.roundtrip().unwrap();
        let (_permission, _player) = shown(&compositor, &listener);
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
    let compositor = small_display();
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
fn waking_by_pointer_motion_does_not_move_the_pointer_in_the_window_beneath() {
    for initial in [65, 500] {
        let compositor = Compositor::start();
        let (mut app, _) = desktop(&compositor);
        app.listen_to_pointer().unwrap();
        compositor.pointer(initial, 65);
        app.take_pointer_events().unwrap();
        let listener = listen(&compositor);
        let (permission, _player) = shown(&compositor, &listener);

        compositor.pointer(70, 65);
        app.roundtrip().unwrap();
        assert!(
            app.take_pointer_events()
                .unwrap()
                .iter()
                .all(|event| !matches!(event.name, "enter" | "motion"))
        );
        ended(permission);

        compositor.pointer(75, 65);
        app.roundtrip().unwrap();
        assert!(
            app.take_pointer_events()
                .unwrap()
                .iter()
                .any(|event| event.name == if initial == 65 { "motion" } else { "enter" })
        );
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

        let (permission, _player) = shown(&compositor, &listener);
        compositor.key(29, true);
        ended(permission);
        compositor.with(move |state| state.pointer_gesture(11, Gesture::Begin { kind, fingers: 2 }));
        compositor.key(29, false);
        app.roundtrip().unwrap();
        assert!(app.take_event(gesture, "begin").is_none());
        compositor.with(move |state| state.pointer_gesture(12, Gesture::Begin { kind, fingers: 2 }));
        app.roundtrip().unwrap();
        assert!(app.take_event(gesture, "begin").is_some(), "{kind:?}");
        assert!(!offered(&listener, OFFER * 3));
        compositor.with(move |state| state.pointer_gesture(13, Gesture::End { kind, cancelled: false }));
        let (_permission, _player) = shown(&compositor, &listener);
    }
}

#[test]
fn a_cursor_plane_hides_when_the_first_picture_maps_and_returns_on_wake() {
    let log = Arc::new(Mutex::new(PlaneLog::default()));
    let plane = Arc::clone(&log);
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("ONE", (320, 240), 60_000);
        state.set_backend(Headless::with_cursor_plane((128, 128), plane));
    });
    compositor.pointer(100, 100);
    compositor.wait_until_still();
    assert_eq!(log.lock().unwrap().showing.len(), 1);
    let listener = listen(&compositor);
    let (permission, _player) = shown(&compositor, &listener);
    compositor.wait_until_still();
    assert!(log.lock().unwrap().showing.is_empty());
    compositor.pointer(110, 100);
    ended(permission);
    compositor.wait_until_still();
    assert_eq!(log.lock().unwrap().showing.len(), 1);
}

#[test]
fn removing_the_only_view_repaints_both_its_output_and_the_blanked_output() {
    for unmap in [true, false] {
        let compositor = Compositor::start();
        compositor.with(|state| state.add_output("SECOND", (640, 480), 120_000));
        let (_app, _) = desktop(&compositor);
        let second = compositor.screen(1).pixel(8, 8);
        assert_ne!(second, Some(LOCKED_BACKGROUND));
        let listener = listen(&compositor);
        let (_permission, stream) = invitation(&listener);
        let mut player = Client::new(stream).unwrap();
        let view = display(&mut player, 0, SEA);
        assert_eq!(compositor.screen(1).pixel(8, 8), Some(LOCKED_BACKGROUND));
        let (before, _) = compositor.wait_until_still();
        if unmap {
            player.show(view.surface, None).unwrap();
        } else {
            player
                .request(view.toplevel, xdg_toplevel::Request::UnsetFullscreen)
                .unwrap();
        }
        player.roundtrip().unwrap();
        let (after, _) = compositor.wait_until_still();
        assert!(after >= before + 2, "unmap={unmap}, draws {before} -> {after}");
        assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
        assert_eq!(compositor.screen(1).pixel(8, 8), second);
    }
}

#[test]
fn unplugging_the_only_display_with_a_picture_retires_the_visit_and_retries_on_the_other() {
    let compositor = small_display();
    let (_app, _) = desktop(&compositor);
    let second = compositor.with(|state| state.add_output("TWO", (320, 240), 120_000));
    let listener = listen(&compositor);
    let (permission, stream) = invitation(&listener);
    let mut player = Client::new(stream).unwrap();
    display(&mut player, 1, SKY);
    assert_eq!(compositor.screen(0).pixel(64, 64), Some(LOCKED_BACKGROUND));
    let (draws, _) = compositor.wait_until_still();

    compositor.with(move |state| state.remove_output(second));
    ended(permission);
    assert!(compositor.wait_until_still().0 > draws);
    assert_eq!(compositor.screen(0).pixel(64, 64), Some(BACKGROUND));
    let (_new_permission, _new_player) = shown(&compositor, &listener);
}

#[test]
fn active_views_keep_getting_frame_callbacks_on_both_refresh_rates_and_after_unplug() {
    let compositor = small_display();
    compositor.with(|state| state.add_output("TWO", (320, 240), 120_000));
    let listener = listen(&compositor);
    let (_permission, stream) = invitation(&listener);
    let mut player = Client::new(stream).unwrap();
    let views = [display(&mut player, 0, SEA), display(&mut player, 1, SKY)];
    for i in 0..6 {
        if i == 4 {
            compositor.with(|s| s.remove_output(s.outputs()[1].number));
        }
        let count = if i < 4 { 2 } else { 1 };
        for (index, view) in views[..count].iter().enumerate() {
            let colour = if (i + index) % 2 == 0 { SKY } else { SEA };
            let callback = player.new_id("wl_callback");
            player
                .request(view.surface, wl_surface::Request::Frame { callback })
                .unwrap();
            player.redraw(view, (320, 240), colour).unwrap();
            let deadline = Instant::now() + WAIT;
            while !player.callback_done(callback.0) {
                assert!(Instant::now() < deadline, "output {index}, frame {i}");
                player.wait_for_events(Duration::from_millis(50)).unwrap();
            }
            assert_eq!(compositor.screen(index).pixel(64, 64), Some(colour));
        }
    }
}

#[test]
fn a_covered_session_retries_on_return_without_moving_the_lock_deadline() {
    for lock in [true, false] {
        let compositor = Compositor::start();
        compositor.with(move |state| {
            state.lock_after_idle(lock.then_some(OFFER * 4));
            state.ask_set_covered(true);
        });
        let listener = listen(&compositor);
        assert!(!offered(&listener, OFFER * 6));
        assert_eq!(compositor.with(|state| state.locked()), lock);
        compositor.with(|state| state.ask_set_covered(false));
        if !lock {
            let (permission, _player) = shown(&compositor, &listener);
            compositor.with(|state| state.ask_set_covered(true));
            ended(permission);
            assert!(!offered(&listener, OFFER * 2));
            compositor.with(|state| state.ask_set_covered(false));
            let (_permission, _player) = shown(&compositor, &listener);
        }
    }
}

#[test]
fn a_screenshot_stops_the_visit_and_closing_the_picker_allows_another() {
    let compositor = small_display();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    let manager = shell.bind(manager::NAME, 1).unwrap();
    let output = shell.bind("wl_output", 4).unwrap();
    let frame = shell.new_id(frame::NAME);
    shell
        .request(
            manager,
            manager::Request::CaptureOutputRegion {
                frame,
                overlay_cursor: 0,
                output: ObjectId(output),
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
        )
        .unwrap();
    let buffer = shell.shm_buffer((1, 1), 0).unwrap();
    shell.roundtrip().unwrap();
    assert!(shell.take_event(frame.0, "buffer").is_some());
    let listener = listen(&compositor);
    let (permission, _player) = shown(&compositor, &listener);
    shell
        .request(
            frame.0,
            frame::Request::Copy {
                buffer: ObjectId(buffer.buffer),
            },
        )
        .unwrap();
    shell.roundtrip().unwrap();
    assert!(shell.take_event(frame.0, "failed").is_some());
    assert!(
        control
            .ask(r#"{"op":"prepare_screenshot"}"#)
            .contains(r#""reply":"screenshot""#)
    );
    ended(permission);
    assert!(!offered(&listener, OFFER * 2));
    let picker = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-capture",
                layer: 3,
                anchor: 15,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 1,
            },
            SKY,
        )
        .unwrap();
    assert!(!offered(&listener, OFFER * 2));
    shell.show(picker.surface, None).unwrap();
    shell.roundtrip().unwrap();
    let (_permission, _player) = shown(&compositor, &listener);
}

#[test]
#[ignore = "requires the launcher's nested_idle_visit with a private Void pair"]
fn private_fjord_playback() {
    use crowbar_compositor::backend::vblank::Vblank;

    let trial = std::path::PathBuf::from(std::env::var_os("CROWBAR_IDLE_TRIAL").unwrap());
    let (rate, count) = match std::env::var("CROWBAR_IDLE_OUTPUTS").as_deref() {
        Ok("60") => (60_000, 1),
        Ok("120") => (120_000, 1),
        Ok("60+60") => (60_000, 2),
        _ => panic!("set CROWBAR_IDLE_OUTPUTS to 60, 120 or 60+60"),
    };
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        for index in 0..count {
            state.add_output(&format!("PANEL-{index}"), (640, 360), rate);
        }
        Vblank::init(state, rate, Duration::ZERO).unwrap();
    });
    let (_app, _) = desktop(&compositor);
    let screens = || (0..count).map(|index| compositor.screen(index)).collect::<Vec<_>>();
    let before = screens();
    let (initial, _) = compositor.wait_until_still();
    let socket = trial.join("idle");
    assert!(socket.exists(), "start the launcher test first");
    compositor.with(move |state| state.offer_idle_art(socket, Duration::from_secs(1)));
    let deadline = Instant::now() + Duration::from_secs(45);
    while compositor.drawing().0 < initial + 8 * count as u64 {
        assert!(Instant::now() < deadline, "no continuing pictures from the player");
        std::thread::sleep(Duration::from_millis(50));
    }
    let first = screens();
    let start = Instant::now();
    let (draws, _) = compositor.drawing();
    std::thread::sleep(Duration::from_secs(5));
    let elapsed = start.elapsed().as_secs_f64();
    let frames = compositor.drawing().0 - draws;
    eprintln!("{count} outputs at {rate} mHz: {frames} draws in {elapsed:.3} s");
    let later = screens();
    for i in 0..count {
        assert_ne!(first[i], before[i]);
        assert_ne!(later[i], first[i]);
    }
    compositor.chord(&[1]);
    assert_eq!(screens(), before);
}

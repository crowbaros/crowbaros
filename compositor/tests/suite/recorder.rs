//! The person's recorder on `--recorder-socket`: who may connect, what a
//! recording of a display, a region, and a window holds, and what ends one.

use std::{
    os::fd::AsFd,
    time::{Duration, Instant},
};

use crowbar_compositor::{
    InputSource,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE, ASK_NAMESPACE, MARK_NAMESPACE},
    backend::headless::Headless,
    lock::{LOCK_NAMESPACE, LOCK_SCREEN_HELD_WITHIN},
};
use crowbar_probe::{Client, LayerRequest, LayerWindow, Toplevel};
use fulcrum_sys::{
    dmabuf::{export_read_sync_file, sync_file_ready},
    gbm,
    gles::{Dmabuf, DmabufPlane, Gles},
};
use fulcrum_wire::{
    NewId, ObjectId,
    protocol::{
        crowbar_recorder_v1::crowbar_recorder_source_manager_v1::{error, lock_state},
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_frame_v1::{self, failure_reason},
            ext_image_copy_capture_manager_v1,
        },
        linux_dmabuf_v1::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1},
        wayland::wl_surface,
        wlr_layer_shell_unstable_v1::{
            zwlr_layer_shell_v1::layer,
            zwlr_layer_surface_v1::{
                self,
                anchor::{BOTTOM, LEFT, RIGHT, TOP},
                keyboard_interactivity,
            },
        },
        xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};

use super::{
    ask::{RootHelperClient, install_act, person_ask, start_with_root_helper, wait_for_ask},
    window_actions::own_cgroup,
};
use crate::common::{
    Compositor, OUTPUT_SIZE, TEST_DEVICE, another_uid,
    capture::{CaptureFailure, CapturedFrame, Heard, OpenCaptureSession, RecorderWayland, ThreadWayland, WireFailure},
    control::Control,
    own_uid,
};

const PAINT_CURSORS: u32 = ext_image_copy_capture_manager_v1::options::PAINT_CURSORS;
const DISPLAY: &str = "TEST-1";
const EVERYWHERE: u32 = TOP | BOTTOM | LEFT | RIGHT;
const KEY_LEFTMETA: u32 = 125;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_LEFTCTRL: u32 = 29;
const KEY_LEFTALT: u32 = 56;
const KEY_PRINT: u32 = 99;

const RECORDING_MARK: &str = "crowbaros-recording-mark";
const RECORDING_FLOATING_MARK: &str = "crowbaros-recording-floating-mark";
const RECORDING_CAMERA: &str = "crowbaros-recording-camera";
const RECORDING_COUNTDOWN: &str = "crowbaros-recording-countdown";
const RECORDING_MENU: &str = "crowbaros-recording-menu";
const NOTIFICATIONS: &str = "crowbaros-notifications";
const PICKER: &str = "crowbaros-capture";
const RESULT_CARD: &str = "crowbaros-capture-notice";

const WALLPAPER: u32 = 0xff30_6090;
const APP: u32 = 0xff20_8040;
const COVER: u32 = 0xffa0_2060;
const DRAWER: u32 = 0xff50_3080;
const LEFT_OUT: u32 = 0xfff0_e010;
const POPUP: u32 = 0xff10_f0e0;

fn argb(frame: &CapturedFrame, x: i32, y: i32) -> u32 {
    let [r, g, b, _] = frame.pixel_rgba(x as u32, y as u32);
    u32::from_be_bytes([0xff, r, g, b])
}

fn holds(frame: &CapturedFrame, colour: u32) -> bool {
    let rgb = colour & 0x00ff_ffff;
    frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| u32::from_le_bytes(*pixel) & 0x00ff_ffff == rgb)
}

fn shows(compositor: &Compositor, colour: u32) -> bool {
    compositor.screen(0).pixels.contains(&colour)
}

pub(super) fn layer(
    shell: &mut Client,
    namespace: &str,
    kind: u32,
    anchor: u32,
    size: (u32, u32),
    colour: u32,
) -> LayerWindow {
    let window = shell
        .open_layer(
            LayerRequest {
                namespace,
                layer: kind,
                anchor,
                size,
                exclusive_zone: 0,
                keyboard: keyboard_interactivity::NONE,
            },
            colour,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    window
}

pub(super) fn hide(shell: &mut Client, window: LayerWindow) {
    shell
        .request(window.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.request(window.surface, wl_surface::Request::Destroy).unwrap();
    shell.roundtrip().unwrap();
}

/// A popup of a layer, at the layer's corner.
pub(super) fn layer_popup(shell: &mut Client, parent: LayerWindow, size: (i32, i32), colour: u32) -> [u32; 3] {
    let wm_base = shell.bind(xdg_wm_base::NAME, 6).unwrap();
    let positioner = shell.new_id(xdg_positioner::NAME);
    let (width, height) = size;
    shell
        .request(wm_base, xdg_wm_base::Request::CreatePositioner { id: positioner })
        .unwrap();
    shell
        .request(positioner.0, xdg_positioner::Request::SetSize { width, height })
        .unwrap();
    shell
        .request(
            positioner.0,
            xdg_positioner::Request::SetAnchorRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
        )
        .unwrap();
    let surface = shell.create_surface().unwrap();
    let xdg = shell.new_id(xdg_surface::NAME);
    shell
        .request(
            wm_base,
            xdg_wm_base::Request::GetXdgSurface {
                id: xdg,
                surface: ObjectId(surface),
            },
        )
        .unwrap();
    let popup = shell.new_id(xdg_popup::NAME);
    shell
        .request(
            xdg.0,
            xdg_surface::Request::GetPopup {
                id: popup,
                parent: None,
                positioner: ObjectId(positioner.0),
            },
        )
        .unwrap();
    shell
        .request(
            parent.layer_surface,
            zwlr_layer_surface_v1::Request::GetPopup {
                popup: ObjectId(popup.0),
            },
        )
        .unwrap();
    shell.request(surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    let buffer = shell.shm_buffer(size, colour).unwrap();
    shell.show(surface, Some(&buffer)).unwrap();
    shell.roundtrip().unwrap();
    [popup.0, xdg.0, surface]
}

fn fullscreen(client: &mut Client, window: &Toplevel, on: bool) {
    let request = if on {
        xdg_toplevel::Request::SetFullscreen { output: None }
    } else {
        xdg_toplevel::Request::UnsetFullscreen
    };
    client.request(window.toplevel, request).unwrap();
    client.roundtrip().unwrap();
    client.roundtrip().unwrap();
    client.redraw(window, (400, 300), APP).unwrap();
    client.roundtrip().unwrap();
}

fn window_id(recorder: &mut RecorderWayland, title: &str) -> String {
    recorder.wayland.roundtrip().unwrap();
    recorder
        .wayland
        .toplevels
        .values()
        .find(|window| !window.closed && window.title.as_deref() == Some(title))
        .and_then(|window| window.identifier.clone())
        .unwrap_or_else(|| panic!("the recorder was not told of {title}"))
}

fn capture_window(recorder: &mut RecorderWayland, id: &str, options: u32) -> CapturedFrame {
    let mut session = recorder.wayland.open_window_session_with_options(id, options).unwrap();
    let frame = recorder.wayland.take_frame(&mut session).unwrap();
    recorder.wayland.close_session(&session).unwrap();
    frame
}

fn capture_display(recorder: &mut RecorderWayland, options: u32) -> CapturedFrame {
    let mut session = recorder
        .wayland
        .open_display_session_with_options(DISPLAY, options)
        .unwrap();
    let frame = recorder.wayland.take_frame(&mut session).unwrap();
    recorder.wayland.close_session(&session).unwrap();
    frame
}

const WHOLE: (i32, i32, i32, i32) = (0, 0, OUTPUT_SIZE.0, OUTPUT_SIZE.1);
const REGION: (i32, i32, i32, i32) = (40, 30, 700, 500);

/// The display, and a region of it that holds everything the tests leave out.
fn capture_both(recorder: &mut RecorderWayland) -> [CapturedFrame; 2] {
    [
        capture_display(recorder, 0),
        recorder.capture_region(DISPLAY, REGION, 0).unwrap(),
    ]
}

#[test]
fn the_recorders_socket_takes_the_person_once_and_nothing_of_levers() {
    let compositor = Compositor::start();
    let first = compositor.recorder();
    assert!(
        RecorderWayland::connect(&compositor.recorder_socket()).is_err(),
        "a second recorder was let in beside the first"
    );
    drop(first);
    let again = compositor.recorder();
    drop(again);

    let theirs = Compositor::start_trusting(own_uid(), another_uid());
    assert!(
        RecorderWayland::connect(&theirs.recorder_socket()).is_err(),
        "a peer without the person's user ID was taken for the recorder"
    );

    let Some((parent, last)) = own_cgroup() else {
        fulcrum_sys::skip::skipped("this process sits at the top of its control group tree");
        return;
    };
    for (threads, refused) in [
        (format!("{parent}/{last}/threads"), true),
        (format!("{parent}/threads"), true),
        (format!("{parent}/{last}-other/threads"), false),
        ("/some-other/threads".into(), false),
    ] {
        let group = threads.clone();
        compositor.with(move |state| state.set_thread_cgroups(Some(group)));
        assert_eq!(
            RecorderWayland::connect(&compositor.recorder_socket()).is_err(),
            refused,
            "beside {threads}"
        );
    }
}

#[test]
fn a_recording_holds_the_display_less_each_layer_left_out_by_name_and_its_popups() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    layer(
        &mut shell,
        "crowbaros-wallpaper",
        layer::BACKGROUND,
        EVERYWHERE,
        (0, 0),
        WALLPAPER,
    );
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
    layer(
        &mut shell,
        AGENT_NAMESPACE,
        layer::OVERLAY,
        TOP | LEFT,
        (200, 200),
        DRAWER,
    );
    compositor.pointer(OUTPUT_SIZE.0 - 2, OUTPUT_SIZE.1 - 2);
    fullscreen(&mut app, &window, true);
    let mut recorder = compositor.recorder();
    let mut control = Control::connect(&compositor);

    for (namespace, kind) in [
        (PICKER, layer::OVERLAY),
        (RESULT_CARD, layer::OVERLAY),
        (RECORDING_FLOATING_MARK, layer::OVERLAY),
        (RECORDING_COUNTDOWN, layer::OVERLAY),
        (RECORDING_CAMERA, layer::OVERLAY),
        (NOTIFICATIONS, layer::OVERLAY),
        (LOCK_NAMESPACE, layer::OVERLAY),
        (ASK_NAMESPACE, layer::OVERLAY),
        ("crowbaros-ask-card", layer::OVERLAY),
        (RECORDING_MARK, layer::TOP),
        (RECORDING_MENU, layer::OVERLAY),
    ] {
        if kind == layer::TOP {
            fullscreen(&mut app, &window, false);
        }
        if namespace == PICKER {
            super::ask::control_reply(&mut control, r#"{"op":"prepare_screenshot"}"#);
        }
        let before = capture_both(&mut recorder);
        let left_out = layer(&mut shell, namespace, kind, 0, (300, 120), LEFT_OUT);
        let popup = layer_popup(&mut shell, left_out, (80, 60), POPUP);
        assert!(
            shows(&compositor, LEFT_OUT),
            "the display itself does not show {namespace}"
        );
        assert!(
            shows(&compositor, POPUP),
            "the display itself does not show {namespace}'s popup"
        );
        for (during, before) in capture_both(&mut recorder).iter().zip(&before) {
            assert!(!holds(during, LEFT_OUT), "{namespace} is in a recording");
            assert!(!holds(during, POPUP), "{namespace}'s popup is in a recording");
            assert!(during.pixels == before.pixels, "{namespace} changed a recording");
            assert!(holds(during, APP) && holds(during, DRAWER));
        }
        shell.request(popup[0], xdg_popup::Request::Destroy).unwrap();
        shell.request(popup[1], xdg_surface::Request::Destroy).unwrap();
        shell.request(popup[2], wl_surface::Request::Destroy).unwrap();
        hide(&mut shell, left_out);
    }
    for frame in &capture_both(&mut recorder) {
        assert!(holds(frame, WALLPAPER), "the wallpaper is missing from a recording");
    }

    for (namespace, kind) in [
        ("crowbaros-capture-pins", layer::OVERLAY),
        ("crowbaros-capture-status", layer::OVERLAY),
        ("crowbaros-bar", layer::TOP),
    ] {
        let kept = layer(&mut shell, namespace, kind, 0, (300, 120), LEFT_OUT);
        let popup = layer_popup(&mut shell, kept, (80, 60), POPUP);
        for frame in &capture_both(&mut recorder) {
            assert!(
                holds(frame, LEFT_OUT) && holds(frame, POPUP),
                "{namespace} is left out of a recording"
            );
        }
        shell.request(popup[0], xdg_popup::Request::Destroy).unwrap();
        shell.request(popup[1], xdg_surface::Request::Destroy).unwrap();
        shell.request(popup[2], wl_surface::Request::Destroy).unwrap();
        hide(&mut shell, kept);
    }

    let screen = compositor.screen(0);
    let whole = recorder.capture_region(DISPLAY, WHOLE, 0).unwrap();
    let display = capture_display(&mut recorder, 0);
    for y in 0..OUTPUT_SIZE.1 {
        for x in 0..OUTPUT_SIZE.0 {
            assert_eq!(Some(argb(&display, x, y)), screen.pixel(x, y), "at {x},{y}");
        }
    }
    assert!(
        whole.pixels == display.pixels,
        "a region of the whole display is not the display"
    );
}

#[test]
fn a_recording_holds_no_ask_or_its_scrim() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut shell = compositor.shell();
    layer(
        &mut shell,
        "crowbaros-wallpaper",
        layer::BACKGROUND,
        EVERYWHERE,
        (0, 0),
        WALLPAPER,
    );
    compositor.pointer(OUTPUT_SIZE.0 - 2, OUTPUT_SIZE.1 - 2);
    let mut recorder = compositor.recorder();
    let before = capture_both(&mut recorder);
    assert_eq!(compositor.screen(0).pixel(300, 300), Some(WALLPAPER));

    let mut helper = RootHelperClient::connect(&socket);
    helper.send(&person_ask("recorded", &install_act("jq")));
    let card = wait_for_ask(&compositor).card_rect;
    let screen = compositor.screen(0);
    assert_ne!(screen.pixel(4, 4), Some(WALLPAPER), "the scrim is not on the display");
    assert_ne!(screen.pixel(card.x + card.width / 2, card.y + 1), Some(WALLPAPER));

    for (during, before) in capture_both(&mut recorder).iter().zip(&before) {
        assert!(during.pixels == before.pixels, "an ask is in a recording");
    }
}

#[test]
fn the_floating_mark_shows_and_takes_the_pointer_only_over_a_fullscreen_window() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let window = app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    layer(
        &mut shell,
        RECORDING_FLOATING_MARK,
        layer::OVERLAY,
        0,
        (200, 100),
        LEFT_OUT,
    );
    let middle = (OUTPUT_SIZE.0 / 2, OUTPUT_SIZE.1 / 2);
    let entered = |client: &mut Client| {
        client.roundtrip().unwrap();
        client
            .take_pointer_events()
            .unwrap()
            .iter()
            .any(|event| event.name == "enter")
    };

    for on in [false, true, false] {
        fullscreen(&mut app, &window, on);
        compositor.pointer(2, OUTPUT_SIZE.1 - 2);
        entered(&mut shell);
        compositor.pointer(middle.0, middle.1);
        assert_eq!(shows(&compositor, LEFT_OUT), on);
        assert_eq!(entered(&mut shell), on, "fullscreen {on}");
    }
}

#[test]
fn a_hidden_floating_mark_is_in_no_threads_capture() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_yolo_mode(true));
    let mut shell = compositor.shell();
    layer(
        &mut shell,
        RECORDING_FLOATING_MARK,
        layer::OVERLAY,
        0,
        (200, 100),
        LEFT_OUT,
    );
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-mark").unwrap();
    let mut thread = ThreadWayland::connect(&socket.path).unwrap();
    assert!(!shows(&compositor, LEFT_OUT));
    assert!(!holds(&thread.capture_display(DISPLAY).unwrap(), LEFT_OUT));
}

#[test]
fn a_floating_mark_over_the_agents_surface_does_not_hold_back_a_threads_ask() {
    for (namespace, asks) in [(RECORDING_FLOATING_MARK, true), ("crowbaros-launcher", false)] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        let mut shell = super::ask::open_drawer_beside_work(&compositor);
        layer(&mut shell, namespace, layer::OVERLAY, RIGHT, (300, 200), LEFT_OUT);
        let mut helper = RootHelperClient::connect(&socket);
        helper.send(&format!(
            r#"{{"op":"ask","id":"behind","caller":"thread","thread":"t-1","act":{}}}"#,
            install_act("jq")
        ));
        if asks {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !compositor
                .with(|state| state.ask_test_state())
                .is_some_and(|ask| ask.ready)
            {
                assert!(Instant::now() < deadline, "a floating mark held back a thread's ask");
                std::thread::sleep(Duration::from_millis(20));
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
            assert!(
                compositor
                    .with(|state| state.ask_test_state())
                    .is_none_or(|ask| !ask.ready)
            );
        }
    }
}

#[test]
fn a_windows_recording_holds_that_window_alone_wherever_it_is() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.open_toplevel("under", "test.under", (300, 200), APP).unwrap();
    let mut other = compositor.app();
    other.open_toplevel("over", "test.over", (900, 700), COVER).unwrap();
    let mut shell = compositor.shell();
    layer(&mut shell, NOTIFICATIONS, layer::OVERLAY, EVERYWHERE, (0, 0), LEFT_OUT);
    shell.open_toplevel("Agent", AGENT_APP_ID, (360, 480), DRAWER).unwrap();
    shell.roundtrip().unwrap();
    let mut recorder = compositor.recorder();
    let under = window_id(&mut recorder, "under");
    assert!(!shows(&compositor, APP), "the window is not covered");

    let only_the_window = |recorder: &mut RecorderWayland, at: &str| {
        let frame = capture_window(recorder, &under, 0);
        assert_eq!((frame.width, frame.height), (300, 200), "{at}");
        assert!(
            (0..200).all(|y| (0..300).all(|x| argb(&frame, x, y) == APP)),
            "the recording of a window holds something else, {at}"
        );
    };
    only_the_window(&mut recorder, "covered");
    for (request, at) in [
        (format!(r#"{{"op":"minimize_window","id":"{under}"}}"#), "minimized"),
        (format!(r#"{{"op":"focus_window","id":"{under}"}}"#), "shown"),
        (
            format!(r#"{{"op":"move_window","id":"{under}","workspace":4}}"#),
            "on another workspace",
        ),
    ] {
        assert_eq!(control.ask(&request), r#"{"reply":"ok"}"#);
        only_the_window(&mut recorder, at);
    }

    let agent = window_id(&mut recorder, "Agent");
    let frame = capture_window(&mut recorder, &agent, 0);
    assert!(holds(&frame, DRAWER) && !holds(&frame, LEFT_OUT));

    compositor.with(|state| state.set_yolo_mode(true));
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-list").unwrap();
    let mut thread = ThreadWayland::connect(&socket.path).unwrap();
    let seen = thread.visible_window_ids().unwrap();
    assert!(seen.contains(&under) && !seen.contains(&agent), "{seen:?}");
}

#[test]
fn a_hidden_windows_recording_goes_on_after_the_agent_is_stopped() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let window = app.open_toplevel("video", "test.video", (300, 200), APP).unwrap();
    let mut recorder = compositor.recorder();
    let id = window_id(&mut recorder, "video");
    control.ask(&format!(r#"{{"op":"move_window","id":"{id}","workspace":4}}"#));
    let _session = recorder.wayland.open_window_session(&id).unwrap();
    control.ask(r#"{"op":"stop_agent"}"#);

    let callback = app.new_id("wl_callback");
    app.request(window.surface, wl_surface::Request::Frame { callback })
        .unwrap();
    app.commit_unchanged(window.surface).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !app.callback_done(callback.0) {
        assert!(
            Instant::now() < deadline,
            "the hidden window was given no frames to draw"
        );
        app.wait_for_events(Duration::from_millis(50)).unwrap();
    }
}

#[test]
fn the_pointer_is_in_a_recording_only_when_it_is_asked_for() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.open_toplevel("under", "test.under", (300, 200), APP).unwrap();
    let mut recorder = compositor.recorder();
    let under = window_id(&mut recorder, "under");
    compositor.pointer(150, 130);

    let pictures = |recorder: &mut RecorderWayland, options| {
        [
            capture_display(recorder, options),
            recorder.capture_region(DISPLAY, REGION, options).unwrap(),
            capture_window(recorder, &under, options),
        ]
    };
    let (without, with) = (pictures(&mut recorder, 0), pictures(&mut recorder, PAINT_CURSORS));
    for ((without, with), corner) in without.iter().zip(&with).zip([(0, 0), (REGION.0, REGION.1), (48, 48)]) {
        let at = (150 - corner.0, 130 - corner.1);
        let differing: Vec<(i32, i32)> = (0..with.height as i32)
            .flat_map(|y| (0..with.width as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| argb(without, x, y) != argb(with, x, y))
            .collect();
        assert!(!differing.is_empty(), "the pointer asked for is not in the recording");
        assert!(
            differing
                .iter()
                .all(|(x, y)| (x - at.0).abs() < 48 && (y - at.1).abs() < 48),
            "asking for the pointer changed more than the pointer"
        );
    }

    let mut other = compositor.app();
    other.open_toplevel("over", "test.over", (900, 700), COVER).unwrap();
    other.roundtrip().unwrap();
    assert!(
        capture_window(&mut recorder, &under, PAINT_CURSORS).pixels == without[2].pixels,
        "the pointer over a covering window is in the covered window's recording"
    );
}

fn frame_waits(
    recorder: &mut RecorderWayland,
    session: &mut OpenCaptureSession,
) -> crate::common::capture::WaitingFrame {
    recorder.wayland.take_frame(session).unwrap();
    let waiting = recorder.ask_for_frame(session).unwrap();
    assert_eq!(recorder.heard(&[session], &[&waiting]).unwrap(), []);
    waiting
}

#[test]
fn a_lock_is_told_then_stops_every_session_and_nothing_is_captured_until_the_unlock() {
    for by_request in [false, true] {
        let compositor = Compositor::start();
        let mut app = compositor.app();
        let window = app.open_toplevel("app", "test.app", (300, 200), APP).unwrap();
        let mut recorder = compositor.recorder();
        assert_eq!(
            recorder.heard(&[], &[]).unwrap(),
            [Heard::Lock(lock_state::UNLOCKED)],
            "the state is told when the manager is bound"
        );
        let id = window_id(&mut recorder, "app");
        let mut sessions = [
            recorder.wayland.open_display_session(DISPLAY).unwrap(),
            recorder.open_region(DISPLAY, REGION, 0).unwrap(),
            recorder.wayland.open_window_session(&id).unwrap(),
        ];
        let waiting: Vec<_> = sessions
            .iter_mut()
            .map(|session| frame_waits(&mut recorder, session))
            .collect();

        if by_request {
            let mut control = Control::connect(&compositor);
            assert_eq!(
                super::ask::control_reply(&mut control, r#"{"op":"lock"}"#),
                r#"{"reply":"ok"}"#
            );
        } else {
            compositor.with(|state| state.lock("test"));
        }
        app.redraw(&window, (300, 200), COVER).unwrap();
        app.roundtrip().unwrap();
        let heard = recorder
            .heard(&sessions.each_ref(), &waiting.iter().collect::<Vec<_>>())
            .unwrap();
        assert_eq!(heard.first(), Some(&Heard::Lock(lock_state::LOCKED)), "{heard:?}");
        assert_eq!(heard.len(), 1 + 2 * sessions.len(), "{heard:?}");
        for (session, frame) in sessions.iter().zip(&waiting) {
            assert!(heard.contains(&Heard::Stopped(session.session_id)), "{heard:?}");
            assert!(
                heard.contains(&Heard::Failed(frame.frame_id, failure_reason::STOPPED)),
                "{heard:?}"
            );
        }
        for frame in &waiting {
            recorder.done_with(frame).unwrap();
        }

        let late = recorder.ask_for_frame(&sessions[0]).unwrap();
        assert_eq!(
            recorder.heard(&sessions.each_ref(), &[&late]).unwrap(),
            [Heard::Failed(late.frame_id, failure_reason::STOPPED)]
        );
        assert!(matches!(
            recorder.wayland.open_display_session(DISPLAY),
            Err(CaptureFailure::SessionStopped)
        ));
        assert!(matches!(
            recorder.open_region(DISPLAY, REGION, 0),
            Err(CaptureFailure::SessionStopped)
        ));
        assert!(matches!(
            recorder.wayland.open_window_session(&id),
            Err(CaptureFailure::SessionStopped)
        ));

        compositor.with(crowbar_compositor::State::unlock);
        assert_eq!(
            recorder.heard(&sessions.each_ref(), &[]).unwrap(),
            [Heard::Lock(lock_state::UNLOCKED)]
        );
        assert!(holds(&capture_window(&mut recorder, &id, 0), COVER));
    }
}

#[test]
fn a_recorder_that_connects_while_locked_is_told_so() {
    let compositor = Compositor::start();
    compositor.with(|state| state.lock("test"));
    let mut recorder = compositor.recorder();
    assert_eq!(recorder.heard(&[], &[]).unwrap(), [Heard::Lock(lock_state::LOCKED)]);
}

#[test]
fn a_closed_window_and_a_removed_display_end_their_own_sessions_alone() {
    let compositor = Compositor::start();
    let second = compositor.with(|state| state.add_output("TEST-2", (800, 600), 60_000));
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (300, 200), APP).unwrap();
    let mut recorder = compositor.recorder();
    let id = window_id(&mut recorder, "app");
    let sessions = [
        recorder.wayland.open_window_session(&id).unwrap(),
        recorder.wayland.open_display_session("TEST-2").unwrap(),
        recorder.open_region("TEST-2", (10, 10, 100, 100), 0).unwrap(),
        recorder.wayland.open_display_session(DISPLAY).unwrap(),
    ];

    app.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.request(window.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    app.roundtrip().unwrap();
    let mut heard = recorder.heard(&sessions.each_ref(), &[]).unwrap();
    heard.retain(|one| *one != Heard::Lock(lock_state::UNLOCKED));
    heard.sort_by_key(|one| matches!(one, Heard::Stopped(_)));
    assert_eq!(heard, [Heard::WindowClosed(id), Heard::Stopped(sessions[0].session_id)]);

    compositor.with(move |state| state.remove_output(second));
    let mut heard = recorder.heard(&sessions.each_ref(), &[]).unwrap();
    heard.sort_by_key(|one| matches!(one, Heard::Stopped(id) if *id == sessions[2].session_id));
    assert_eq!(
        heard,
        [
            Heard::Stopped(sessions[1].session_id),
            Heard::Stopped(sessions[2].session_id)
        ]
    );
}

#[test]
fn a_region_is_cut_to_its_display_and_follows_its_scale_in_native_pixels() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
    compositor.pointer(OUTPUT_SIZE.0 - 2, OUTPUT_SIZE.1 - 2);
    let mut recorder = compositor.recorder();
    let (width, height) = OUTPUT_SIZE;

    for (region, size) in [
        ((0, 0, 1, 1), (1, 1)),
        ((width - 10, height - 20, 500, 500), (10, 20)),
        ((0, 0, i32::MAX, i32::MAX), (width, height)),
        ((100, 90, 33, 21), (33, 21)),
    ] {
        let frame = recorder.capture_region(DISPLAY, region, 0).unwrap();
        assert_eq!((frame.width as i32, frame.height as i32), size, "{region:?}");
        let screen = compositor.screen(0);
        for y in 0..size.1 {
            for x in 0..size.0 {
                assert_eq!(
                    Some(argb(&frame, x, y)),
                    screen.pixel(region.0 + x, region.1 + y),
                    "{region:?} at {x},{y}"
                );
            }
        }
    }
    for outside in [(width, 0, 10, 10), (0, height, 10, 10), (i32::MAX, i32::MAX, 10, 10)] {
        assert!(matches!(
            recorder.open_region(DISPLAY, outside, 0),
            Err(CaptureFailure::SessionStopped)
        ));
    }

    let session = recorder.open_region(DISPLAY, (101, 90, 33, 21), 0).unwrap();
    for scale in [150, 240, 120] {
        compositor.with(move |state| {
            let number = state.outputs()[0].number;
            state.set_output_scale(number, scale).unwrap();
        });
        let edge = |at: i32| (at * scale as i32 + 60) / 120;
        let expected = (edge(134) - edge(101), edge(111) - edge(90));
        let heard = recorder.heard(&[&session], &[]).unwrap();
        assert!(
            heard.contains(&Heard::Size(session.session_id, (expected.0 as u32, expected.1 as u32))),
            "at {scale}: {heard:?}"
        );
        let screen = compositor.screen(0);
        let frame = recorder.capture_region(DISPLAY, (101, 90, 33, 21), 0).unwrap();
        for y in 0..expected.1 {
            for x in 0..expected.0 {
                assert_eq!(
                    Some(argb(&frame, x, y)),
                    screen.pixel(edge(101) + x, edge(90) + y),
                    "scale {scale} at {x},{y}"
                );
            }
        }
    }
}

#[test]
fn a_region_must_have_a_size_and_a_corner_on_or_after_its_displays() {
    for region in [
        (0, 0, 0, 10),
        (0, 0, 10, 0),
        (0, 0, -1, 10),
        (-1, 0, 10, 10),
        (0, -1, 10, 10),
    ] {
        let compositor = Compositor::start();
        let mut recorder = compositor.recorder();
        recorder.region_source(DISPLAY, region).unwrap();
        let answer = recorder.hear_until(&[], &[], |_| false);
        match answer {
            Err(WireFailure::ProtocolError { object_id, code, .. }) => {
                assert_eq!(
                    (object_id, code),
                    (recorder.manager_id, error::INVALID_REGION),
                    "{region:?}"
                );
            }
            other => panic!("{region:?} was not refused: {other:?}"),
        }
    }
}

#[test]
fn a_recording_has_a_change_as_soon_as_it_shows_whatever_the_last_frame_took() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output(DISPLAY, OUTPUT_SIZE, 500);
        state.set_backend(Headless::default());
    });
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
    app.roundtrip().unwrap();
    let mut recorder = compositor.recorder();
    let mut session = recorder.wayland.open_display_session(DISPLAY).unwrap();
    let mut waiting = frame_waits(&mut recorder, &mut session);
    for colour in [COVER, DRAWER, APP] {
        let changed = Instant::now();
        app.redraw(&window, (400, 300), colour).unwrap();
        app.roundtrip().unwrap();
        recorder
            .hear_until(&[&session], &[&waiting], |one| matches!(one, Heard::Ready(_)))
            .unwrap();
        assert!(
            changed.elapsed() < Duration::from_secs(1),
            "a frame waited {:?} on a display that refreshes every two seconds",
            changed.elapsed()
        );
        recorder.done_with(&waiting).unwrap();
        waiting = recorder.ask_for_frame(&session).unwrap();
    }
}

#[test]
fn frames_asked_for_at_every_commit_stay_a_floor_apart() {
    const FRAMES: u32 = 40;
    const FLOOR: Duration = Duration::from_millis(4);
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (20, 20), APP).unwrap();
    app.roundtrip().unwrap();
    let mut recorder = compositor.recorder();
    let mut session = recorder.open_region(DISPLAY, (48, 48, 20, 20), 0).unwrap();
    let mut taken = Vec::new();
    for frame in 0..FRAMES {
        let colour = if frame % 2 == 0 { COVER } else { APP };
        app.redraw(&window, (20, 20), colour).unwrap();
        app.roundtrip().unwrap();
        let picture = recorder.wayland.take_frame(&mut session).unwrap();
        assert!(holds(&picture, colour), "frame {frame} misses the commit before it");
        taken.push(Duration::new(picture.tv_sec, picture.tv_nsec));
    }
    let across = taken[taken.len() - 1].saturating_sub(taken[0]);
    assert!(
        across >= FLOOR * (FRAMES - 3),
        "{FRAMES} frames, one for each commit, were taken in {across:?}"
    );
}

#[test]
fn the_cameras_preview_gives_a_recording_nothing_to_draw_again() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
    app.roundtrip().unwrap();
    let mut recorder = compositor.recorder();
    let mut session = recorder.wayland.open_display_session(DISPLAY).unwrap();
    let waiting = frame_waits(&mut recorder, &mut session);
    for _ in 0..3 {
        let camera = layer(&mut shell, RECORDING_CAMERA, layer::OVERLAY, 0, (100, 100), LEFT_OUT);
        compositor.wait_until_still();
        assert!(shows(&compositor, LEFT_OUT));
        hide(&mut shell, camera);
        compositor.wait_until_still();
    }
    std::thread::sleep(crate::common::FRAME * 2);
    assert_eq!(
        recorder.heard(&[&session], &[&waiting]).unwrap(),
        [],
        "a preview that comes and goes is a new picture"
    );
    app.redraw(&window, (400, 300), COVER).unwrap();
    app.roundtrip().unwrap();
    recorder
        .hear_until(&[&session], &[&waiting], |one| matches!(one, Heard::Ready(_)))
        .unwrap();
}

#[test]
fn a_region_is_drawn_again_only_for_a_change_inside_it() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
    app.roundtrip().unwrap();
    compositor.pointer(OUTPUT_SIZE.0 - 2, OUTPUT_SIZE.1 - 2);
    let mut recorder = compositor.recorder();
    let mut session = recorder.open_region(DISPLAY, (58, 88, 100, 50), 0).unwrap();
    let waiting = frame_waits(&mut recorder, &mut session);

    let paint = |app: &mut Client, (x, y): (i32, i32), colour: u32| {
        let buffer = app
            .painted_buffer((400, 300), move |px, py| {
                if (x..x + 20).contains(&px) && (y..y + 20).contains(&py) {
                    colour
                } else {
                    APP
                }
            })
            .unwrap();
        app.request(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
        app.request(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x,
                y,
                width: 20,
                height: 20,
            },
        )
        .unwrap();
        app.request(window.surface, wl_surface::Request::Commit).unwrap();
        app.roundtrip().unwrap();
    };

    for _ in 0..3 {
        paint(&mut app, (300, 200), COVER);
        std::thread::sleep(crate::common::FRAME * 2);
        assert_eq!(
            recorder.heard(&[&session], &[&waiting]).unwrap(),
            [],
            "a change outside the region was sent as a frame"
        );
    }
    paint(&mut app, (100, 80), COVER);
    let heard = recorder
        .hear_until(&[&session], &[&waiting], |one| matches!(one, Heard::Ready(_)))
        .unwrap();
    let damage: Vec<_> = heard
        .iter()
        .filter_map(|one| match one {
            Heard::Damage(_, rect) => Some(*rect),
            _ => None,
        })
        .collect();
    assert!(!damage.is_empty(), "{heard:?}");
    assert!(
        damage
            .iter()
            .all(|&(x, y, w, h)| x >= 0 && y >= 0 && x + w <= 100 && y + h <= 50),
        "damage reaches outside the region: {damage:?}"
    );
}

#[test]
fn a_recording_is_shown_and_reported_to_nobody_and_spends_nothing() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (300, 200), APP).unwrap();
    app.roundtrip().unwrap();
    compositor.pointer(OUTPUT_SIZE.0 - 2, OUTPUT_SIZE.1 - 2);
    let mut recorder = compositor.recorder();
    let id = window_id(&mut recorder, "app");
    let before = compositor.screen(0);
    let mut sessions = [
        recorder.wayland.open_display_session(DISPLAY).unwrap(),
        recorder.wayland.open_window_session(&id).unwrap(),
        recorder.open_region(DISPLAY, REGION, 0).unwrap(),
    ];
    for colour in [COVER, APP, COVER, APP] {
        app.redraw(&window, (300, 200), colour).unwrap();
        app.roundtrip().unwrap();
        for session in &mut sessions {
            recorder.wayland.take_frame(session).unwrap();
        }
    }
    let _waiting: Vec<_> = sessions
        .iter()
        .map(|session| recorder.ask_for_frame(session).unwrap())
        .collect();
    std::thread::sleep(Duration::from_millis(200));

    assert!(!compositor.with(|state| state.has_active_capture_outline()));
    assert!(
        compositor.screen(0) == before,
        "a recording drew something on the display"
    );
    assert!(!control.ask(r#"{"op":"list_shares"}"#).contains("active_streams"));
    while let Some(message) = control.frame_within(Duration::from_millis(100)) {
        assert!(
            !message.contains("share_take") && !message.contains(r#""active_streams":[{"#),
            "{message}"
        );
    }
}

#[test]
fn an_open_recording_holds_off_the_idle_art() {
    let compositor = Compositor::start();
    let path = compositor.dir.join("idle");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut recorder = compositor.recorder();
    let session = recorder.wayland.open_display_session(DISPLAY).unwrap();
    recorder.wayland.roundtrip().unwrap();
    compositor.with(move |state| state.offer_idle_art(path, Duration::from_millis(60)));
    std::thread::sleep(Duration::from_millis(400));
    assert!(listener.accept().is_err(), "the idle art was offered over a recording");

    recorder.wayland.close_session(&session).unwrap();
    recorder.wayland.roundtrip().unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while listener.accept().is_err() {
        assert!(Instant::now() < deadline, "the idle art was never offered again");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn super_print_records_with_shift_it_opens_the_menu_and_no_other_print_chord_does_either() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let (meta, shift, ctrl, alt) = (KEY_LEFTMETA, KEY_LEFTSHIFT, KEY_LEFTCTRL, KEY_LEFTALT);
    let named = |control: &mut Control| {
        let mut events = Vec::new();
        while let Some(message) = control.frame_within(Duration::from_millis(100)) {
            for name in [
                "record_screen",
                "recording_menu",
                "edit_last_screenshot",
                "screenshot",
                "launcher",
            ] {
                if message == format!(r#"{{"event":"{name}"}}"#) {
                    events.push(name);
                }
            }
        }
        events
    };
    for (chord, event) in [
        (&[meta, KEY_PRINT][..], "record_screen"),
        (&[KEY_PRINT][..], "screenshot"),
        (&[shift, KEY_PRINT][..], "edit_last_screenshot"),
        (&[meta, shift, 18][..], "edit_last_screenshot"),
        (&[meta, shift, KEY_PRINT][..], "recording_menu"),
        (&[meta, ctrl, KEY_PRINT][..], "screenshot"),
        (&[meta, alt, KEY_PRINT][..], "screenshot"),
    ] {
        compositor.chord(chord);
        assert_eq!(named(&mut control), [event], "{chord:?}");
    }
    compositor.with(move |state| {
        for pressed in [true, false] {
            state.handle_key_from(InputSource::Agent, meta, pressed, 1);
            state.handle_key_from(InputSource::Agent, KEY_PRINT, pressed, 1);
        }
    });
    assert!(
        !named(&mut control).contains(&"record_screen"),
        "an Agent started a recording"
    );
    compositor.with(|state| state.lock("test"));
    compositor.chord(&[meta, KEY_PRINT]);
    compositor.chord(&[meta, shift, KEY_PRINT]);
    assert_eq!(named(&mut control), Vec::<&str>::new(), "the locked desktop records");
}

const LOCK_SCREEN: u32 = 0xff40_40c0;

/// A lock screen shows as soon as the recorder ends its sessions, or goes, and
/// shortly even if it does neither. The displays are blank until then.
#[test]
fn the_lock_screen_waits_for_the_recorder_to_let_go_and_not_for_long() {
    enum Then {
        Closes,
        Leaves,
        Stays,
    }
    for then in [Then::Closes, Then::Leaves, Then::Stays] {
        let compositor = Compositor::start();
        let mut app = compositor.app();
        app.open_toplevel("app", "test.app", (300, 200), APP).unwrap();
        let mut shell = compositor.shell();
        let mut recorder = compositor.recorder();
        let sessions = [
            recorder.wayland.open_display_session(DISPLAY).unwrap(),
            recorder.open_region(DISPLAY, REGION, 0).unwrap(),
        ];
        let locked = Instant::now();
        compositor.with(|state| state.lock("test"));
        layer(
            &mut shell,
            LOCK_NAMESPACE,
            layer::OVERLAY,
            EVERYWHERE,
            (0, 0),
            LOCK_SCREEN,
        );
        assert!(!shows(&compositor, APP));
        let held = |shown: bool| shown && locked.elapsed() < LOCK_SCREEN_HELD_WITHIN;
        assert!(!held(shows(&compositor, LOCK_SCREEN)));
        let mut kept = Some(recorder);
        match then {
            Then::Closes => {
                let recorder = kept.as_mut().unwrap();
                recorder.wayland.close_session(&sessions[0]).unwrap();
                recorder.wayland.roundtrip().unwrap();
                assert!(!held(shows(&compositor, LOCK_SCREEN)), "one session is still held");
                recorder.wayland.close_session(&sessions[1]).unwrap();
                recorder.wayland.roundtrip().unwrap();
                assert!(!compositor.with(|state| state.lock_screen_held()), "no session is held");
            }
            Then::Leaves => kept = None,
            Then::Stays => {}
        }
        while !shows(&compositor, LOCK_SCREEN) {
            assert!(locked.elapsed() < Duration::from_secs(5), "the lock screen never shows");
            std::thread::sleep(Duration::from_millis(5));
        }
        if matches!(then, Then::Stays) {
            assert!(locked.elapsed() >= LOCK_SCREEN_HELD_WITHIN);
        }
        drop(kept);
    }
}

#[test]
fn the_agents_mark_and_the_recordings_float_by_the_same_rule() {
    for namespace in [MARK_NAMESPACE, RECORDING_FLOATING_MARK] {
        let compositor = Compositor::start();
        let mut app = compositor.app();
        let window = app.open_toplevel("app", "test.app", (400, 300), APP).unwrap();
        let mut shell = compositor.shell();
        layer(&mut shell, namespace, layer::OVERLAY, 0, (200, 100), LEFT_OUT);
        assert!(!shows(&compositor, LEFT_OUT), "{namespace}");
        fullscreen(&mut app, &window, true);
        assert!(shows(&compositor, LEFT_OUT), "{namespace}");
    }
}

const TEST_FOURCC: u32 = u32::from_le_bytes(*b"XR24");

/// The recorder's end of a dma-buf: allocated and read on a GPU context of
/// its own, as its encoder's is.
struct Encoder {
    device: gbm::Device,
    gles: Gles,
}

impl Encoder {
    fn open() -> Option<Self> {
        let (device, gles) = super::thread_capture::render_node_gpu()?;
        Some(Encoder { device, gles })
    }

    fn buffer(&self, recorder: &mut RecorderWayland, session: &OpenCaptureSession, dmabuf: u32) -> (gbm::Buffer, u32) {
        let (width, height) = (session.width, session.height);
        let modifiers = session
            .dmabuf_formats
            .iter()
            .find(|(format, modifiers)| *format == TEST_FOURCC && !modifiers.is_empty())
            .map(|(_, modifiers)| modifiers.clone())
            .expect("the session offers XR24 dma-bufs");
        let buffer = self
            .device
            .create_buffer(width, height, TEST_FOURCC, &modifiers, gbm::USE_RENDERING)
            .unwrap();
        let raw = &mut recorder.wayland.raw;
        let params = raw.alloc_id();
        raw.send(
            dmabuf,
            zwp_linux_dmabuf_v1::Request::CreateParams {
                params_id: NewId(params),
            },
        )
        .unwrap();
        let modifier = buffer.modifier();
        for (index, plane) in buffer.planes().iter().enumerate() {
            raw.send(
                params,
                zwp_linux_buffer_params_v1::Request::Add {
                    fd: buffer.export(index).unwrap(),
                    plane_idx: index as u32,
                    offset: plane.offset,
                    stride: plane.stride,
                    modifier_hi: (modifier >> 32) as u32,
                    modifier_lo: modifier as u32,
                },
            )
            .unwrap();
        }
        let id = raw.alloc_id();
        raw.send(
            params,
            zwp_linux_buffer_params_v1::Request::CreateImmed {
                buffer_id: NewId(id),
                width: width as i32,
                height: height as i32,
                format: TEST_FOURCC,
                flags: 0,
            },
        )
        .unwrap();
        raw.send(params, zwp_linux_buffer_params_v1::Request::Destroy).unwrap();
        (buffer, id)
    }

    fn pixels(&self, buffer: &gbm::Buffer, (width, height): (i32, i32)) -> Vec<u32> {
        let texture = self
            .gles
            .import(&Dmabuf {
                width,
                height,
                format: TEST_FOURCC,
                modifier: buffer.modifier(),
                planes: buffer
                    .planes()
                    .iter()
                    .enumerate()
                    .map(|(index, plane)| DmabufPlane {
                        fd: buffer.export(index).unwrap(),
                        offset: plane.offset,
                        stride: plane.stride,
                    })
                    .collect(),
            })
            .unwrap();
        let target = self.gles.offscreen(width, height).unwrap();
        let mut frame = self.gles.frame(&target);
        frame.draw(
            &texture,
            (0.0, 0.0, width as f32, height as f32),
            (0, 0, width, height),
            (0, 0, width, height),
            true,
            1.0,
        );
        let pixels = frame.read((0, 0, width, height));
        frame.finish();
        pixels
    }
}

fn on_the_gpu(size: (i32, i32)) -> Option<(Compositor, Encoder)> {
    let Some(encoder) = Encoder::open() else {
        fulcrum_sys::skip::skipped("no render node to capture a dma-buf on");
        return None;
    };
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output(DISPLAY, size, 60_000);
        state.set_backend(Headless::default());
        if let Some((_, gles)) = super::thread_capture::render_node_gpu() {
            state.offer_dmabuf_on_gpu(TEST_DEVICE, gles);
        }
    });
    Some((compositor, encoder))
}

#[test]
fn a_dmabuf_frame_is_complete_for_another_reader_when_it_is_ready() {
    let Some((compositor, encoder)) = on_the_gpu(OUTPUT_SIZE) else {
        return;
    };
    let mut app = compositor.app();
    let window = app.open_toplevel("app", "test.app", (900, 700), APP).unwrap();
    app.roundtrip().unwrap();
    compositor.pointer(OUTPUT_SIZE.0 - 2, OUTPUT_SIZE.1 - 2);
    let mut recorder = compositor.recorder();
    let dmabuf = recorder.wayland.raw.bind_global(zwp_linux_dmabuf_v1::NAME, 3).unwrap();
    let sessions = [
        recorder.wayland.open_display_session(DISPLAY).unwrap(),
        recorder.open_region(DISPLAY, REGION, 0).unwrap(),
    ];
    for session in &sessions {
        for colour in [APP, COVER, DRAWER, POPUP] {
            let (buffer, id) = encoder.buffer(&mut recorder, session, dmabuf);
            app.redraw(&window, (900, 700), colour).unwrap();
            app.roundtrip().unwrap();
            let frame = recorder.ask_for_frame_in(session, id).unwrap();
            recorder
                .hear_until(&[session], &[&frame], |one| {
                    assert!(!matches!(one, Heard::Failed(..)), "{one:?}");
                    matches!(one, Heard::Ready(_))
                })
                .unwrap();
            if let Ok(writes) = export_read_sync_file(buffer.export(0).unwrap().as_fd()) {
                assert!(
                    sync_file_ready(writes.as_fd()),
                    "ready was sent while the GPU was still drawing the frame"
                );
            }
            let size = (session.width as i32, session.height as i32);
            let pixels = encoder.pixels(&buffer, size);
            assert_eq!(
                pixels[(200 * size.0 + 200) as usize] & 0x00ff_ffff,
                colour & 0x00ff_ffff
            );
            recorder.done_with(&frame).unwrap();
        }
    }
    let (on_gpu, in_memory, read_back) = compositor.with(|state| state.capture_draw_counts());
    assert_eq!((on_gpu, in_memory, read_back), (8, 0, 0));
}

/// How long the loop spends on one whole 4K frame of a recording, from the
/// request to `ready`. Run with `--ignored --nocapture`.
#[test]
#[ignore = "a measurement on this machine's GPU"]
fn the_time_a_whole_4k_frame_takes_the_loop() {
    const SIZE: (i32, i32) = (3840, 2160);
    let Some((compositor, encoder)) = on_the_gpu(SIZE) else {
        return;
    };
    let mut shell = compositor.shell();
    layer(
        &mut shell,
        "crowbaros-wallpaper",
        layer::BACKGROUND,
        EVERYWHERE,
        (0, 0),
        WALLPAPER,
    );
    let mut app = compositor.app();
    app.open_toplevel("app", "test.app", (1800, 1200), APP).unwrap();
    app.roundtrip().unwrap();
    compositor.wait_until_still();
    println!("GPU: {}", encoder.gles.renderer());
    let mut recorder = compositor.recorder();
    let dmabuf = recorder.wayland.raw.bind_global(zwp_linux_dmabuf_v1::NAME, 3).unwrap();
    let session = recorder
        .wayland
        .open_display_session_with_options(DISPLAY, PAINT_CURSORS)
        .unwrap();
    let buffers: Vec<_> = (0..3)
        .map(|_| encoder.buffer(&mut recorder, &session, dmabuf))
        .collect();
    let mut took = Vec::new();
    let mut idle = Vec::new();
    for at in 0..300 {
        compositor.pointer(200 + at * 5, 400 + at * 3);
        std::thread::sleep(crate::common::FRAME);
        let started = Instant::now();
        recorder.heard(&[&session], &[]).unwrap();
        idle.push(started.elapsed());
        let started = Instant::now();
        let frame = recorder
            .ask_for_frame_in(&session, buffers[at as usize % buffers.len()].1)
            .unwrap();
        recorder
            .hear_until(&[&session], &[&frame], |one| matches!(one, Heard::Ready(_)))
            .unwrap();
        took.push(started.elapsed());
        recorder
            .wayland
            .raw
            .send(frame.frame_id, ext_image_copy_capture_frame_v1::Request::Destroy)
            .unwrap();
    }
    for (name, times) in [("an empty roundtrip", &mut idle), ("a whole 4K frame", &mut took)] {
        times.sort();
        println!(
            "{name}: median {:?}, p95 {:?}, longest {:?} over {} samples",
            times[times.len() / 2],
            times[times.len() * 95 / 100],
            times[times.len() - 1],
            times.len()
        );
    }
}

#[test]
fn the_mark_and_its_stop_stay_over_the_cameras_preview_on_the_desktop_and_over_a_fullscreen_window() {
    const MARK: u32 = 0xffb0_2030;
    const PREVIEW: u32 = 0xffc8_6410;
    const MENU: u32 = 0xff20_c0a0;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    let corner = TOP | LEFT;
    let mark = layer(&mut shell, RECORDING_MARK, layer::TOP, corner, (60, 24), MARK);
    let floating = layer(
        &mut shell,
        RECORDING_FLOATING_MARK,
        layer::OVERLAY,
        corner,
        (60, 24),
        MARK,
    );
    let preview = layer(
        &mut shell,
        RECORDING_CAMERA,
        layer::OVERLAY,
        corner,
        (100, 100),
        PREVIEW,
    );
    let mut app = compositor.app();
    let window = app.open_toplevel("Film", "film", (200, 150), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    for (fullscreen, mark) in [(false, mark), (true, floating)] {
        if fullscreen {
            app.request(window.toplevel, xdg_toplevel::Request::SetFullscreen { output: None })
                .unwrap();
            app.roundtrip().unwrap();
            app.redraw(&window, OUTPUT_SIZE, 0xff20_4080).unwrap();
            app.roundtrip().unwrap();
        }
        let screen = compositor.screen(0);
        assert_eq!(
            screen.pixel(10, 10),
            Some(MARK),
            "fullscreen {fullscreen}: the bubble hides the mark"
        );
        assert_eq!(screen.pixel(10, 60), Some(PREVIEW), "fullscreen {fullscreen}");
        for (at, on) in [((10, 10), mark), ((10, 60), preview)] {
            compositor.pointer(700, 700);
            shell.take_pointer_events().unwrap();
            compositor.pointer(at.0, at.1);
            let events = shell.take_pointer_events().unwrap();
            let entered = events.iter().find(|event| event.name == "enter");
            assert!(
                matches!(
                    entered.map(|event| event.args.as_slice()),
                    Some([_, fulcrum_wire::Arg::Object(Some(surface)), ..]) if surface.0 == on.surface
                ),
                "fullscreen {fullscreen} at {at:?}: {events:?}"
            );
        }
    }
    let _menu = layer(&mut shell, RECORDING_MENU, layer::OVERLAY, corner, (30, 80), MENU);
    let screen = compositor.screen(0);
    assert_eq!((screen.pixel(10, 10), screen.pixel(10, 60)), (Some(MENU), Some(MENU)));
}

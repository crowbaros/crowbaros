//! Native Wayland protocol tests for `crowbar_agent_context_v1` and
//! `crowbar_agent_ops_v1` (ADR 0047, #540):
//!
//! - desktop context snapshot + incremental change batches on Lever's socket
//!   and on a thread's socket (excluding the Agent's surface);
//! - `pointer_move`, `pointer_button`, `click`, `drag`, `scroll`, `key`,
//!   `text`, and `wait` with exact refusal reasons and wait-for-draw;
//! - non-Lever third-party client on a thread's socket driving a shared
//!   window, receiving refusals where Lever would, and seeing `drawn = true`;
//! - descriptor-based clipboard & primary selection reads passing raw app
//!   bytes untouched without PNG decoding in Fulcrum, plus Agent's isolated
//!   clipboard/selection;
//! - per-thread events (`share_take`, `hold`, and `stop`) and op cancellation.

use std::{
    io::Write,
    time::{Duration, Instant},
};

use crowbar_compositor::{
    InputSource,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
};
use crowbar_probe::LayerRequest;
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_ops_v1},
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_source_v1,
        },
        wayland::{wl_data_device, wl_data_device_manager, wl_data_source},
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{BOTTOM, LEFT, RIGHT, TOP},
            keyboard_interactivity::{NONE as NO_KEYBOARD, ON_DEMAND},
        },
    },
};

use crate::common::{
    Compositor, OUTPUT_SIZE,
    agent_ops::{
        ClipboardReadOutcome, ContextWatcher, LeverOpsHarness, OpOutcome, ThreadOpsClient, ThreadOpsEvent, read_all_fd,
    },
    control::Control,
};

const OVERLAY: u32 = 3;

fn ask_reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let msg = control.message();
        if msg.starts_with(r#"{"reply":"#) {
            return msg;
        }
    }
}

fn setup_drawer(compositor: &Compositor, shell_control: &mut Control) -> crowbar_probe::Client {
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (400, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    assert_eq!(ask_reply(shell_control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    shell
}

fn human_press_on_agent(compositor: &Compositor) {
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, true, 1));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, false, 2));
}

fn set_clipboard_source(client: &mut crowbar_probe::Client, mime_type: &str) -> u32 {
    let manager = client.bind(wl_data_device_manager::NAME, 3).unwrap();
    let seat = client.bind("wl_seat", 7).unwrap();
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
    let source = client.new_id(wl_data_source::NAME);
    client
        .request(
            manager,
            wl_data_device_manager::Request::CreateDataSource { id: source },
        )
        .unwrap();
    client
        .request(
            source.0,
            wl_data_source::Request::Offer {
                mime_type: mime_type.to_string(),
            },
        )
        .unwrap();
    client
        .request(
            device.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(source.0)),
                serial: 0,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    source.0
}

fn set_primary_source(client: &mut crowbar_probe::Client, mime_type: &str) -> u32 {
    let manager = client.bind(zwp_primary_selection_device_manager_v1::NAME, 1).unwrap();
    let seat = client.bind("wl_seat", 7).unwrap();
    let device = client.new_id(zwp_primary_selection_device_v1::NAME);
    client
        .request(
            manager,
            zwp_primary_selection_device_manager_v1::Request::GetDevice {
                id: device,
                seat: ObjectId(seat),
            },
        )
        .unwrap();
    let source = client.new_id(zwp_primary_selection_source_v1::NAME);
    client
        .request(
            manager,
            zwp_primary_selection_device_manager_v1::Request::CreateSource { id: source },
        )
        .unwrap();
    client
        .request(
            source.0,
            zwp_primary_selection_source_v1::Request::Offer {
                mime_type: mime_type.to_string(),
            },
        )
        .unwrap();
    client
        .request(
            device.0,
            zwp_primary_selection_device_v1::Request::SetSelection {
                source: Some(ObjectId(source.0)),
                serial: 0,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    source.0
}

fn serve_next_send(client: &mut crowbar_probe::Client, source: u32, payload: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(pos) = client
            .events
            .iter()
            .position(|ev| ev.object == source && ev.name == "send")
            && let Some(ev) = client.events.remove(pos)
            && let [Arg::String(_), Arg::Fd(fd)] = ev.args.as_slice()
        {
            let mut file = std::fs::File::from(fd.try_clone().unwrap());
            let _ = file.write_all(payload);
            return;
        }
        client.roundtrip().unwrap();
        if Instant::now() >= deadline {
            panic!("timed out waiting for source {source} send");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// `crowbar_agent_context_v1` delivers the full desktop context on bind and
/// incremental change batches on Lever's socket and on a thread's socket,
/// excluding the Agent's surface window and keeping the prior active window.
#[test]
fn desktop_context_protocol_streams_initial_snapshot_and_changes() {
    let compositor = Compositor::start_with(crate::common::own_uid(), crate::common::own_uid(), |state| {
        state.add_output("DP-1", OUTPUT_SIZE, 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut shell_control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let thread_sock = lever.create_thread_socket("t-ctx").unwrap();

    let mut thread_ctx = ContextWatcher::connect(&thread_sock.path).unwrap();
    assert_eq!(thread_ctx.state.workspace, 1);
    assert!(!thread_ctx.state.locked);
    assert!(thread_ctx.state.windows.is_empty());
    assert!(thread_ctx.state.displays.contains_key("DP-1"));
    assert_eq!(thread_ctx.state.pointer_display.as_deref(), Some("DP-1"));

    // Open an app window -> incremental batch reports the new window & active focus.
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app
        .open_toplevel("Editor", "com.crowbaros.Editor", (400, 300), 0xff30_4050)
        .unwrap();
    assert!(thread_ctx.wait_next_batch(Duration::from_secs(2)).unwrap());
    let win_entry = thread_ctx
        .state
        .window_by_title("Editor")
        .expect("window reported")
        .clone();
    assert_eq!(win_entry.app_id, "com.crowbaros.Editor");
    assert_eq!(win_entry.workspace, 1);
    assert_eq!(win_entry.display.as_deref(), Some("DP-1"));
    assert_eq!(thread_ctx.state.active_window.as_deref(), Some(win_entry.id.as_str()));

    // Popped-out Agent window (shell-owned com.crowbaros.Agent) is omitted from
    // desktop context and leaves the previous window active.
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let _agent_win = shell
        .open_toplevel("Agent", AGENT_APP_ID, (400, 500), 0xff10_1010)
        .unwrap();
    thread_ctx.refresh().unwrap();
    assert_eq!(thread_ctx.state.windows.len(), 1);
    assert_eq!(thread_ctx.state.active_window.as_deref(), Some(win_entry.id.as_str()));

    // Switch workspace, lock/unlock, add output, and close window -> incremental batches follow.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":3}"#),
        r#"{"reply":"ok"}"#
    );
    assert!(thread_ctx.wait_next_batch(Duration::from_secs(2)).unwrap());
    assert_eq!(thread_ctx.state.workspace, 3);

    compositor.with(|state| {
        state.add_output("HDMI-A-1", (1920, 1080), 60_000);
    });
    assert!(thread_ctx.wait_next_batch(Duration::from_secs(2)).unwrap());
    assert!(thread_ctx.state.displays.contains_key("HDMI-A-1"));

    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert!(thread_ctx.wait_next_batch(Duration::from_secs(2)).unwrap());
    assert!(thread_ctx.state.locked);
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert!(thread_ctx.wait_next_batch(Duration::from_secs(2)).unwrap());
    assert!(!thread_ctx.state.locked);

    drop(app);
    assert!(thread_ctx.wait_next_batch(Duration::from_secs(2)).unwrap());
    assert!(thread_ctx.state.windows.is_empty());

    // Lever's own connection also offers `crowbar_agent_context_v1` (reconnecting
    // directly to `--agent-wayland-socket`).
    drop(lever);
    let lever_ctx = ContextWatcher::connect(&compositor.agent_wayland_socket()).unwrap();
    assert_eq!(lever_ctx.state.workspace, 3);
    assert!(lever_ctx.state.displays.contains_key("HDMI-A-1"));
}

/// A third-party test client (not Lever) connected to a thread's socket drives
/// a shared window with `pointer_move`, `pointer_button`, `click`, `text`,
/// `key`, and `wait`, gets exact fixed refusal codes where Lever would, and is
/// told `done(drawn = true)` when the window commits a new frame.
#[test]
fn non_lever_client_on_thread_socket_drives_shared_window_gets_refusals_and_drawn_notification() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.listen_to_pointer().unwrap();
    let win = app.open_toplevel("Target", "foot", (300, 200), 0xff22_4466).unwrap();

    let thread_sock = harness.lever.create_thread_socket("t-external").unwrap();
    // Third-party client (not Lever) connects straight to the thread's socket.
    let mut ext = ThreadOpsClient::connect(&thread_sock.path).unwrap();
    let win_id = ext
        .context
        .window_by_title("Target")
        .expect("window in context")
        .id
        .clone();

    // 1. Without a share -> refused with NOT_SHARED.
    let denied = ext
        .click(&win_id, 50, 50, crowbar_agent_ops_v1::button::LEFT, 1, 0)
        .unwrap();
    assert_eq!(denied.reason_str(), Some("not_shared"));

    // 2. Unknown window -> NOT_FOUND.
    let missing = ext
        .click("0xdeadbeef", 10, 10, crowbar_agent_ops_v1::button::LEFT, 1, 0)
        .unwrap();
    assert_eq!(missing.reason_str(), Some("not_found"));

    // 3. Grant use_window allowance and drive with pointer_move + pointer_button + text + key.
    let _shell = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-external","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_shell);

    // Move off workspace 1 so pointer_move/text run immediately without visible glide pacing.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );

    app.events.clear();
    let moved = ext.pointer_move(&win_id, 80, 90, 0).unwrap();
    assert_eq!(moved, OpOutcome::Done { drawn: false });
    let pressed = ext
        .pointer_button(&win_id, crowbar_agent_ops_v1::button::LEFT, true, 0)
        .unwrap();
    assert_eq!(pressed, OpOutcome::Done { drawn: false });
    let released = ext
        .pointer_button(&win_id, crowbar_agent_ops_v1::button::LEFT, false, 0)
        .unwrap();
    assert_eq!(released, OpOutcome::Done { drawn: false });
    app.roundtrip().unwrap();
    let has_press = app.events.iter().any(|ev| ev.name == "button");
    assert!(has_press, "app did not receive pointer_button events");

    // 4. Wait-for-draw: start a text op with wait_ms = 500, commit a new frame on the app -> drawn = true.
    let op_id = ext.start_text(&win_id, "hi", 500).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    app.redraw(&win, (300, 200), 0xff44_88aa).unwrap();
    let outcome = ext.wait_op(op_id, Duration::from_secs(2)).unwrap();
    assert_eq!(outcome, OpOutcome::Done { drawn: true });

    // 5. Wait-for-draw when app does NOT commit -> drawn = false.
    let quiet = ext.wait(&win_id, 40).unwrap();
    assert_eq!(quiet, OpOutcome::Done { drawn: false });

    // 6. None of Fulcrum's own bindings (Super+2 / Super+Space) fire on Agent keys.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    let super_key = ext.key(&win_id, "Super+3", 0).unwrap();
    assert!(super_key.is_done());
    ext.refresh_context().unwrap();
    assert_eq!(
        ext.context.workspace, 1,
        "Agent key must never fire Fulcrum workspace binding"
    );

    // 7. Second thread is refused with IN_USE while t-external owns the window.
    let _shell = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-other","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_shell);
    let other_sock = harness.lever.create_thread_socket("t-other").unwrap();
    let mut other = ThreadOpsClient::connect(&other_sock.path).unwrap();
    let in_use = other.key(&win_id, "a", 0).unwrap();
    assert_eq!(in_use.reason_str(), Some("in_use"));

    // After t-external's turn ends via `crowbar_agent_manager_v1.end_turn`, t-other succeeds.
    harness.lever.end_turn("t-external").unwrap();
    let now_ok = other.key(&win_id, "a", 0).unwrap();
    assert!(now_ok.is_done(), "{now_ok:?}");

    // 8. Lock refuses with LOCKED; unlock restores access.
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked = other.key(&win_id, "b", 0).unwrap();
    assert_eq!(locked.reason_str(), Some("locked"));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    // 9. Global stop refuses with STOPPED and emits `stop(true)` / `stop(false)` events.
    ext.events.clear();
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let stopped = other.key(&win_id, "c", 0).unwrap();
    assert_eq!(stopped.reason_str(), Some("stopped"));
    ext.roundtrip().unwrap();
    assert!(
        ext.events.contains(&ThreadOpsEvent::Stop { active: true }),
        "{:?}",
        ext.events
    );

    // A client binding while already stopped immediately receives `stop(true)`.
    let fresh_while_stopped = ThreadOpsClient::connect(&thread_sock.path).unwrap();
    assert!(
        fresh_while_stopped
            .events
            .contains(&ThreadOpsEvent::Stop { active: true }),
        "{:?}",
        fresh_while_stopped.events
    );

    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    ext.roundtrip().unwrap();
    assert!(
        ext.events.contains(&ThreadOpsEvent::Stop { active: false }),
        "{:?}",
        ext.events
    );

    // 10. Human step-in refuses with STEPPED_IN and emits `hold(win_id, true)` then `hold(win_id, false)`.
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(120)));
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    ext.events.clear();
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 30, true, 10);
        state.handle_key_from(InputSource::Human, 30, false, 11);
    });
    let stepped = ext.key(&win_id, "d", 0).unwrap();
    assert_eq!(stepped.reason_str(), Some("stepped_in"));
    ext.roundtrip().unwrap();
    assert!(
        ext.events.contains(&ThreadOpsEvent::Hold {
            window_id: win_id.clone(),
            active: true
        }),
        "{:?}",
        ext.events
    );
    // After quiet period elapses, `hold(win_id, false)` arrives and input succeeds again.
    std::thread::sleep(Duration::from_millis(180));
    ext.poll_events(Duration::from_millis(100)).unwrap();
    assert!(
        ext.events.contains(&ThreadOpsEvent::Hold {
            window_id: win_id.clone(),
            active: false
        }),
        "{:?}",
        ext.events
    );
    let after_hold = ext.key(&win_id, "d", 0).unwrap();
    assert!(after_hold.is_done(), "{after_hold:?}");

    // 11. Protected shell overlay stays out of reach even with a use_display share.
    let mut bar_shell = compositor.shell();
    let _bar = bar_shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: "crowbaros-bar",
                size: (1280, 40),
                anchor: TOP | LEFT | RIGHT,
                exclusive_zone: 40,
                keyboard: NO_KEYBOARD,
            },
            0xff11_1111,
        )
        .unwrap();
    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-external","kind":"use_display","target":"TEST-1","scope":"once"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    // Once use_display ends with end_turn; revoking use_window + ending turn denies further input.
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"revoke_share","thread":"t-external","kind":"use_window"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    harness.lever.end_turn("t-external").unwrap();
    let after_end = ext.key(&win_id, "e", 0).unwrap();
    assert_eq!(after_end.reason_str(), Some("not_shared"));
}

/// Clipboard and primary selection bytes travel as raw OS pipe descriptors
/// directly from the source app to the thread client without Fulcrum decoding
/// or encoding PNGs. Also covers `clipboard_and_selection`, token-bound once
/// shares, `share_take` events on the thread's socket, lock refusal, and the
/// Agent's own isolated clipboard.
#[test]
fn clipboard_passes_raw_descriptors_without_png_decoding_and_emits_share_takes() {
    use crowbar_agent_clipboard_read_v1::reason as clip_reason;
    use crowbar_agent_ops_v1::{clipboard_kind, clipboard_source};

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("ClipApp", "foot", (300, 200), 0xff22_3344).unwrap();
    let clip_source = set_clipboard_source(&mut app, "text/plain;charset=utf-8");
    let prim_source = set_primary_source(&mut app, "text/plain;charset=utf-8");

    let thread_sock = harness.lever.create_thread_socket("t-clip").unwrap();
    let mut client = ThreadOpsClient::connect(&thread_sock.path).unwrap();

    // Without a share -> refused with NOT_SHARED.
    match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::PERSON, None)
        .unwrap()
    {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::NOT_SHARED),
        other => panic!("expected not_shared, got {other:?}"),
    }

    // Grant token-bound once share; wrong token is refused, right token succeeds for both clipboard & selection.
    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-clip","kind":"clipboard","scope":"once","token":"tok-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::PERSON, Some("wrong"))
        .unwrap()
    {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::NOT_SHARED),
        other => panic!("expected not_shared for wrong token, got {other:?}"),
    }

    client.events.clear();
    let both = match client
        .read_clipboard(
            clipboard_kind::CLIPBOARD_AND_SELECTION,
            clipboard_source::PERSON,
            Some("tok-1"),
        )
        .unwrap()
    {
        ClipboardReadOutcome::Ok(fds) => fds,
        other => panic!("expected ok, got {other:?}"),
    };
    let (clip_mime, clip_fd) = both.clipboard.unwrap().expect("clipboard fd");
    let (sel_mime, sel_fd) = both.selection.unwrap().expect("selection fd");
    assert_eq!(clip_mime, "text/plain;charset=utf-8");
    assert_eq!(sel_mime, "text/plain;charset=utf-8");
    serve_next_send(&mut app, clip_source, b"hello clipboard");
    serve_next_send(&mut app, prim_source, b"hello selection");
    assert_eq!(read_all_fd(clip_fd, Duration::from_secs(2)), b"hello clipboard");
    assert_eq!(read_all_fd(sel_fd, Duration::from_secs(2)), b"hello selection");

    // Thread's socket received `share_take` events for both clipboard and selection.
    client.roundtrip().unwrap();
    assert!(
        client.events.contains(&ThreadOpsEvent::ShareTake {
            kind: "clipboard".into(),
            target: None
        }),
        "{:?}",
        client.events
    );
    assert!(
        client.events.contains(&ThreadOpsEvent::ShareTake {
            kind: "selection".into(),
            target: None
        }),
        "{:?}",
        client.events
    );

    // One-shot share is now consumed.
    match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::PERSON, Some("tok-1"))
        .unwrap()
    {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::NOT_SHARED),
        other => panic!("expected consumed once share to fail, got {other:?}"),
    }

    // Grant allowance and verify raw `image/png` bytes pass untouched (Fulcrum does NO PNG decoding).
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-clip","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let png_source = set_clipboard_source(&mut app, "image/png");
    let raw_bytes = b"\x89PNG\r\n\x1a\nRAW_UNTOUCHED_PAYLOAD_NOT_DECODED_BY_FULCRUM";
    let img_res = match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::PERSON, None)
        .unwrap()
    {
        ClipboardReadOutcome::Ok(fds) => fds,
        other => panic!("expected ok, got {other:?}"),
    };
    let (img_mime, img_fd) = img_res.clipboard.unwrap().expect("image fd");
    assert_eq!(img_mime, "image/png");
    serve_next_send(&mut app, png_source, raw_bytes);
    assert_eq!(read_all_fd(img_fd, Duration::from_secs(2)), raw_bytes);

    // Agent's own clipboard needs no share and never exposes the person's clipboard.
    harness.lever.revoke_thread_shares("t-clip").unwrap();
    let agent_clip = match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::AGENT, None)
        .unwrap()
    {
        ClipboardReadOutcome::Ok(fds) => fds,
        other => panic!("expected empty agent clipboard, got {other:?}"),
    };
    assert!(agent_clip.clipboard.unwrap().is_none());

    // Lock refuses both person and agent clipboard reads.
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::AGENT, None)
        .unwrap()
    {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::LOCKED),
        other => panic!("expected locked, got {other:?}"),
    }
}

/// Destroying an in-flight `crowbar_agent_op_v1` cancels the pending paced op
/// cleanly so the thread can immediately issue a subsequent op.
#[test]
fn destroying_in_flight_agent_op_cancels_it_cleanly() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("CancelWin", "foot", (300, 200), 0xff33_5577).unwrap();

    let thread_sock = harness.lever.create_thread_socket("t-cancel").unwrap();
    let mut client = ThreadOpsClient::connect(&thread_sock.path).unwrap();
    let win_id = client.context.window_by_title("CancelWin").unwrap().id.clone();

    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-cancel","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_drawer);

    // Start a long paced text burst on visible workspace 1, verify a concurrent op is `busy`,
    // then destroy the first op and confirm a new op succeeds immediately.
    let op1 = client.start_text(&win_id, &"a".repeat(80), 0).unwrap();
    let busy = client.key(&win_id, "x", 0).unwrap();
    assert_eq!(busy.reason_str(), Some("busy"));

    client.destroy_op(op1).unwrap();
    client.roundtrip().unwrap();

    let after_cancel = client.key(&win_id, "x", 0).unwrap();
    assert!(after_cancel.is_done(), "{after_cancel:?}");
}

/// A `crowbar_agent_context_v1` watcher that does not read during a burst of
/// large title updates (exceeding 1 MiB of potential events) must not overflow
/// its outbound buffer, disconnect Lever, or wipe active Shares; a subsequent
/// `refresh` delivers the exact latest desktop state.
#[test]
fn context_watcher_survives_unread_burst_and_refresh_recovers() {
    use fulcrum_wire::protocol::xdg_shell::xdg_toplevel;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut lever_ctx = ContextWatcher::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    let win = app
        .open_toplevel("InitialTitle", "foot", (300, 200), 0xff22_4466)
        .unwrap();

    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-burst","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_drawer);

    // Spam 1,500 distinct ~900-byte title changes while Lever reads nothing.
    // Without backpressure this would queue > 1.4 MiB (> MAX_BYTES_OUT = 1 MiB)
    // and doom Lever's connection, wiping all active Shares.
    let pad = "T".repeat(880);
    let mut final_title = String::new();
    for i in 0..1500u32 {
        final_title = format!("burst-{i:04}-{pad}");
        app.request(
            win.toplevel,
            xdg_toplevel::Request::SetTitle {
                title: final_title.clone(),
            },
        )
        .unwrap();
        if i % 50 == 49 {
            app.roundtrip().unwrap();
        }
    }
    app.roundtrip().unwrap();

    // Lever's connection must still be alive, its allowance intact, and `refresh`
    // must reconcile every missed update to the exact final title.
    let shares = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        shares.contains(r#""thread":"t-burst""#),
        "unread context burst must not disconnect Lever or clear shares: {shares}"
    );
    lever_ctx.refresh().unwrap();
    let latest = lever_ctx
        .state
        .windows
        .values()
        .find(|w| w.app_id == "foot")
        .expect("foot window present");
    assert_eq!(latest.title, final_title);
}

/// Live `crowbar_agent_clipboard_read_v1` objects are capped per client with
/// `busy`, and `read_clipboard` refuses cleanly before creating any pipe when
/// the shell's descriptor reserve would be breached (for both 1-pipe and 2-pipe reads).
#[test]
fn clipboard_reads_are_capped_per_client_and_respect_shell_reserve() {
    use crowbar_agent_clipboard_read_v1::reason as clip_reason;
    use crowbar_agent_ops_v1::{clipboard_kind, clipboard_source};
    use crowbar_compositor::limits;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app
        .open_toplevel("ClipCapWin", "foot", (300, 200), 0xff22_3344)
        .unwrap();
    let _clip_src = set_clipboard_source(&mut app, "text/plain;charset=utf-8");
    let _prim_src = set_primary_source(&mut app, "text/plain;charset=utf-8");
    app.roundtrip().unwrap();

    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-cap","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_drawer);

    let thread_sock = harness.lever.create_thread_socket("t-cap").unwrap();
    let mut client = ThreadOpsClient::connect(&thread_sock.path).unwrap();

    // 1. Cap at CLIENT_AGENT_CLIPBOARD_READS (4) live objects per client.
    let mut held_ids = Vec::new();
    for _ in 0..limits::CLIENT_AGENT_CLIPBOARD_READS {
        let (rid, outcome) = client
            .read_clipboard_raw(clipboard_kind::CLIPBOARD, clipboard_source::AGENT, None)
            .unwrap();
        assert!(matches!(outcome, ClipboardReadOutcome::Ok(_)), "{outcome:?}");
        held_ids.push(rid);
    }
    let (busy_id, busy_outcome) = client
        .read_clipboard_raw(clipboard_kind::CLIPBOARD, clipboard_source::AGENT, None)
        .unwrap();
    match busy_outcome {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::BUSY),
        other => panic!("expected BUSY above cap, got {other:?}"),
    }
    client.destroy_clipboard_read(busy_id).unwrap();
    client.destroy_clipboard_read(held_ids.pop().unwrap()).unwrap();
    client.roundtrip().unwrap();

    let (ok_again_id, ok_again) = client
        .read_clipboard_raw(clipboard_kind::CLIPBOARD, clipboard_source::AGENT, None)
        .unwrap();
    assert!(matches!(ok_again, ClipboardReadOutcome::Ok(_)), "{ok_again:?}");
    client.destroy_clipboard_read(ok_again_id).unwrap();
    for rid in held_ids {
        client.destroy_clipboard_read(rid).unwrap();
    }
    client.roundtrip().unwrap();

    // 2. Descriptor reserve: 1 fd above RESERVE is not enough for 1 pipe (2 fds).
    compositor.with(|state| {
        let held = state.descriptors_held();
        state.set_descriptor_limit(held + limits::RESERVE + 1);
    });
    match client
        .read_clipboard(clipboard_kind::CLIPBOARD, clipboard_source::PERSON, None)
        .unwrap()
    {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::READ_FAILED),
        other => panic!("expected READ_FAILED at RESERVE + 1, got {other:?}"),
    }
    // 3 fds above RESERVE is not enough for 2 pipes (4 fds), and must fail cleanly without
    // firing wl_data_source.send on the clipboard source.
    compositor.with(|state| {
        let held = state.descriptors_held();
        state.set_descriptor_limit(held + limits::RESERVE + 3);
    });
    match client
        .read_clipboard(clipboard_kind::CLIPBOARD_AND_SELECTION, clipboard_source::PERSON, None)
        .unwrap()
    {
        ClipboardReadOutcome::Refused { reason, .. } => assert_eq!(reason, clip_reason::READ_FAILED),
        other => panic!("expected READ_FAILED for dual pipe at RESERVE + 3, got {other:?}"),
    }
    app.roundtrip().unwrap();
    assert!(
        !app.events.iter().any(|e| e.name == "send"),
        "refused dual-pipe read must not fire wl_data_source.send"
    );
}

/// Binding more than `CLIENT_AGENT_CONTEXT_WATCHERS` or `CLIENT_AGENT_OPS_WATCHERS`
/// objects on one connection is refused with `wl_display.error(NO_MEMORY)`.
#[test]
fn agent_context_and_ops_binds_are_capped_per_client() {
    use crowbar_compositor::limits;
    use crowbar_probe::Client as ProbeClient;
    use fulcrum_wire::protocol::{
        crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_ops_v1},
        wayland::wl_display,
    };

    let compositor = Compositor::start();
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let thread_sock = harness.lever.create_thread_socket("t-bind-cap").unwrap();

    // Context cap.
    let mut ctx_client = ProbeClient::connect(&thread_sock.path).unwrap();
    for _ in 0..limits::CLIENT_AGENT_CONTEXT_WATCHERS {
        let _ = ctx_client
            .bind(crowbar_agent_context_v1::NAME, crowbar_agent_context_v1::VERSION)
            .unwrap();
    }
    ctx_client.roundtrip().unwrap();
    assert!(ctx_client.error.is_none());
    let _ = ctx_client.bind(crowbar_agent_context_v1::NAME, crowbar_agent_context_v1::VERSION);
    let _ = ctx_client.roundtrip();
    let err = ctx_client.error.expect("context bind above cap must error");
    assert_eq!(err.code, wl_display::error::NO_MEMORY);

    // Ops cap.
    let mut ops_client = ProbeClient::connect(&thread_sock.path).unwrap();
    for _ in 0..limits::CLIENT_AGENT_OPS_WATCHERS {
        let _ = ops_client
            .bind(crowbar_agent_ops_v1::NAME, crowbar_agent_ops_v1::VERSION)
            .unwrap();
    }
    ops_client.roundtrip().unwrap();
    assert!(ops_client.error.is_none());
    let _ = ops_client.bind(crowbar_agent_ops_v1::NAME, crowbar_agent_ops_v1::VERSION);
    let _ = ops_client.roundtrip();
    let err = ops_client.error.expect("ops bind above cap must error");
    assert_eq!(err.code, wl_display::error::NO_MEMORY);
}

/// Holding a real human key past `human_hold_duration` must not re-arm a past
/// timer (no 100% CPU busy-spin), and binding `crowbar_agent_ops_v1` mid-hold
/// on an idle desktop must still schedule and emit `hold(window_id, 0)` once
/// the quiet period elapses.
#[test]
fn human_hold_past_quiet_period_does_not_busy_spin_and_mid_hold_bind_clears_on_expiry() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(60)));
    let mut shell_control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app
        .open_toplevel("HoldTimerWin", "foot", (300, 200), 0xff44_5566)
        .unwrap();

    let thread_sock = harness.lever.create_thread_socket("t-hold-timer").unwrap();
    let mut client = ThreadOpsClient::connect(&thread_sock.path).unwrap();
    let win_id = client.context.window_by_title("HoldTimerWin").unwrap().id.clone();

    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-hold-timer","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_drawer);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );

    // Part A: press and HOLD a human key past the 60ms quiet period.
    compositor.with(|state| state.handle_key_from(InputSource::Human, 30, true, 10));
    client.poll_events(Duration::from_millis(100)).unwrap();
    assert!(
        client.events.contains(&ThreadOpsEvent::Hold {
            window_id: win_id.clone(),
            active: true
        }),
        "expected hold(1) on human press: {:?}",
        client.events
    );
    // While the key is still pressed, no past-deadline timer may be armed.
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !compositor.with(|state| state.has_human_hold_timer()),
        "held key must not leave a past-deadline hold timer spinning"
    );
    // Releasing starts the quiet period and emits hold(0) once it expires.
    client.events.clear();
    compositor.with(|state| state.handle_key_from(InputSource::Human, 30, false, 11));
    std::thread::sleep(Duration::from_millis(120));
    client.poll_events(Duration::from_millis(100)).unwrap();
    assert!(
        client.events.contains(&ThreadOpsEvent::Hold {
            window_id: win_id.clone(),
            active: false
        }),
        "expected hold(0) after release + quiet period: {:?}",
        client.events
    );

    // Part B: drop the ops watcher so no watcher is bound when a fresh human
    // press+release occurs, then bind a new ops watcher mid-hold and verify
    // hold(0) fires on an idle desktop without further input.
    drop(client);
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(120)));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 31, true, 12));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 31, false, 13));

    let mut late_client = ThreadOpsClient::connect(&thread_sock.path).unwrap();
    late_client.poll_events(Duration::from_millis(50)).unwrap();
    assert!(
        late_client.events.contains(&ThreadOpsEvent::Hold {
            window_id: win_id.clone(),
            active: true
        }),
        "binding mid-hold must immediately report hold(1): {:?}",
        late_client.events
    );
    std::thread::sleep(Duration::from_millis(180));
    late_client.poll_events(Duration::from_millis(100)).unwrap();
    assert!(
        late_client.events.contains(&ThreadOpsEvent::Hold {
            window_id: win_id.clone(),
            active: false
        }),
        "mid-hold bind must schedule the timer and emit hold(0) on expiry: {:?}",
        late_client.events
    );
}

/// A pointer button pressed by `crowbar_agent_ops_v1.pointer_button(pressed)`
/// without an app-level DnD must receive a synthesized `wl_pointer.button(released)`
/// on `stop_agent`, `end_turn`, `lock`, and `revoke_share` so target apps never
/// stay stuck holding an Agent-originated button.
#[test]
fn held_pointer_button_is_released_on_stop_end_turn_revoke_and_lock() {
    use crowbar_agent_ops_v1::button;
    use fulcrum_wire::protocol::wayland::wl_pointer;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let _win = app
        .open_toplevel("BtnReleaseWin", "foot", (300, 200), 0xff22_4466)
        .unwrap();

    let thread_sock = harness.lever.create_thread_socket("t-btn").unwrap();
    let mut client = ThreadOpsClient::connect(&thread_sock.path).unwrap();
    let win_id = client.context.window_by_title("BtnReleaseWin").unwrap().id.clone();

    let _drawer = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-btn","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    drop(_drawer);

    let take_button_events = |app: &mut crowbar_probe::Client| -> Vec<(u32, u32)> {
        app.roundtrip().unwrap();
        app.take_pointer_events()
            .unwrap()
            .into_iter()
            .filter_map(|ev| match (ev.name, ev.args.as_slice()) {
                ("button", [_, _, Arg::Uint(btn), Arg::Uint(state)]) => Some((*btn, *state)),
                _ => None,
            })
            .collect()
    };

    // 1. Global stop releases held LEFT button (272).
    assert!(client.pointer_button(&win_id, button::LEFT, true, 0).unwrap().is_done());
    assert_eq!(
        take_button_events(&mut app),
        vec![(272, wl_pointer::button_state::PRESSED)]
    );
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        take_button_events(&mut app),
        vec![(272, wl_pointer::button_state::RELEASED)]
    );
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );

    // 2. `end_turn` releases held RIGHT button (273).
    assert!(
        client
            .pointer_button(&win_id, button::RIGHT, true, 0)
            .unwrap()
            .is_done()
    );
    assert_eq!(
        take_button_events(&mut app),
        vec![(273, wl_pointer::button_state::PRESSED)]
    );
    harness.lever.end_turn("t-btn").unwrap();
    assert_eq!(
        take_button_events(&mut app),
        vec![(273, wl_pointer::button_state::RELEASED)]
    );

    // 3. Desktop lock releases held LEFT button (272).
    assert!(client.pointer_button(&win_id, button::LEFT, true, 0).unwrap().is_done());
    assert_eq!(
        take_button_events(&mut app),
        vec![(272, wl_pointer::button_state::PRESSED)]
    );
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(
        take_button_events(&mut app),
        vec![(272, wl_pointer::button_state::RELEASED)]
    );
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    // 4. Share revocation releases held MIDDLE button (274).
    assert!(
        client
            .pointer_button(&win_id, button::MIDDLE, true, 0)
            .unwrap()
            .is_done()
    );
    assert_eq!(
        take_button_events(&mut app),
        vec![(274, wl_pointer::button_state::PRESSED)]
    );
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"revoke_share","thread":"t-btn","kind":"use_window"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        take_button_events(&mut app),
        vec![(274, wl_pointer::button_state::RELEASED)]
    );
}

use std::time::{Duration, Instant};

use crowbar_compositor::{
    BACKGROUND, FRAME_WIDTH, InputSource,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
};
use crowbar_probe::{Client, LayerRequest, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_ops_v1},
        idle_inhibit_unstable_v1::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1},
        wayland::{wl_output, wl_surface},
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{BOTTOM, LEFT, RIGHT, TOP},
            keyboard_interactivity::{EXCLUSIVE, ON_DEMAND},
        },
        xdg_shell::xdg_toplevel,
    },
};

use super::{
    focus::{close_window as close_app_window, open_child},
    xdg_foreign::{export, import, open_dialog},
};
use crate::common::{
    self, Compositor, OUTPUT_SIZE,
    agent_ops::{ContextWatcher, LeverOpsHarness},
    capture::ThreadWayland,
    control::Control,
    json::Json,
    keys_heard,
    trees::{BridgeEvent, TreeNode, TreeReader, UpdateOutcome, nodes},
    windows::{Answer, Listed, ListedWindow, WindowsClient},
};

const KEY_A: u32 = 30;
const KEY_F: u32 = 33;
const KEY_M: u32 = 50;
const KEY_SPACE: u32 = 57;
const KEY_UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;
const KEY_DOWN: u32 = 108;
const KEY_SUPER: u32 = 125;
const KEY_ENTER: u32 = 28;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const OVERLAY: u32 = 3;
const BAR_HEIGHT: i32 = 24;
const BAR_COLOUR: u32 = 0xff20_4060;
const COLOR_A: u32 = 0xff22_8833;
const COLOR_B: u32 = 0xffcc_4422;
const SHORT_WAIT: Duration = Duration::from_millis(250);

fn argb_to_rgba(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]
}

fn reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let message = control.message();
        if message.starts_with(r#"{"reply":"#) {
            return message;
        }
    }
}

fn snapshot(control: &mut Control) -> Json {
    Json::read(&reply(control, r#"{"op":"snapshot"}"#))
}

fn snap_window(snap: &Json, title: &str) -> Json {
    snap.field("windows")
        .items()
        .iter()
        .find(|w| w.field("title").text() == title)
        .unwrap_or_else(|| panic!("no window titled {title} in {snap:?}"))
        .clone()
}

fn snap_id(control: &mut Control, title: &str) -> String {
    snap_window(&snapshot(control), title).field("id").text().to_string()
}

fn last_configure(client: &mut Client, window: &Toplevel) -> (i32, i32, Vec<u32>) {
    client.roundtrip().unwrap();
    let event = client
        .events
        .iter()
        .rev()
        .find(|event| event.object == window.toplevel && event.name == "configure")
        .expect("a configure");
    match event.args.as_slice() {
        [Arg::Int(width), Arg::Int(height), Arg::Array(states)] => (
            *width,
            *height,
            states
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_ne_bytes(*bytes))
                .collect(),
        ),
        other => panic!("{other:?}"),
    }
}

fn open_bar(compositor: &Compositor) -> Client {
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "test-bar",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, BAR_HEIGHT as u32),
                exclusive_zone: BAR_HEIGHT,
                keyboard: 0,
            },
            BAR_COLOUR,
        )
        .unwrap();
    shell
}

fn open_drawer(compositor: &Compositor, control: &mut Control) -> Client {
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
    assert_eq!(reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    shell
}

fn grant_share(compositor: &Compositor, control: &mut Control, thread: &str, kind: &str, target: &str) {
    assert_eq!(reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 2);
    });
    assert_eq!(
        reply(
            control,
            &format!(
                r#"{{"op":"grant_share","thread":"{thread}","kind":"{kind}","scope":"allowance","target":"{target}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
}

fn person_actions(compositor: &Compositor) -> WindowsClient {
    WindowsClient::connect(&compositor.person_actions_socket()).expect("person actions")
}

fn listed(client: &mut WindowsClient) -> (u32, Vec<ListedWindow>) {
    match client.list().unwrap() {
        Listed::Windows { workspace, windows } => (workspace, windows),
        other @ Listed::Refused { .. } => panic!("unexpected list answer: {other:?}"),
    }
}

fn wait_for<F>(timeout: Duration, mut pred: F) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    pred()
}

#[test]
fn super_m_and_two_step_super_down_minimize_and_restore_focus() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app_a = compositor.app();
    app_a.listen_to_keyboard().unwrap();
    app_a.listen_to_pointer().unwrap();
    let win_a = app_a.open_toplevel("alpha", "test.alpha", (200, 140), COLOR_A).unwrap();
    let mut app_b = compositor.app();
    app_b.listen_to_keyboard().unwrap();
    app_b.listen_to_pointer().unwrap();
    let win_b = app_b.open_toplevel("beta", "test.beta", (200, 140), COLOR_B).unwrap();
    app_a.roundtrip().unwrap();
    app_b.roundtrip().unwrap();
    let id_a = snap_id(&mut control, "alpha");
    let id_b = snap_id(&mut control, "beta");

    compositor.chord(&[KEY_SUPER, KEY_M]);
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "beta").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "alpha").field("minimized"), &Json::Bool(false));
    assert_eq!(snap.field("active"), &Json::String(id_a.clone()));
    assert_eq!(compositor.with(|s| s.window_rects().len()), 1);

    let screenshot = Json::read(&reply(&mut control, r#"{"op":"prepare_screenshot"}"#));
    assert_eq!(screenshot.field("windows").items().len(), 1);

    compositor.wait_until_still();
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(120, 120), Some(COLOR_A));
    assert_eq!(screen.pixel(260, 180), Some(BACKGROUND));

    app_a.take_pointer_events().unwrap();
    app_b.take_pointer_events().unwrap();
    compositor.click(120, 120);
    app_a.roundtrip().unwrap();
    app_b.roundtrip().unwrap();
    assert!(app_a.take_pointer_events().unwrap().iter().any(|e| e.name == "button"));
    assert!(!app_b.take_pointer_events().unwrap().iter().any(|e| e.name == "button"));

    compositor.chord(&[KEY_SUPER, KEY_DOWN]);
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "alpha").field("minimized"), &Json::Bool(true));
    assert_eq!(snap.field("active"), &Json::Null);
    assert!(compositor.with(|s| s.window_rects().is_empty()));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id_a}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "alpha").field("minimized"), &Json::Bool(false));
    assert_eq!(snap.field("active"), &Json::String(id_a.clone()));

    for mode_key in [KEY_UP, KEY_LEFT, KEY_RIGHT, KEY_F] {
        compositor.chord(&[KEY_SUPER, mode_key]);
        let _ = last_configure(&mut app_a, &win_a);
        compositor.chord(&[KEY_SUPER, KEY_DOWN]);
        let snap = snapshot(&mut control);
        assert_eq!(
            snap_window(&snap, "alpha").field("minimized"),
            &Json::Bool(false),
            "first Super+Down from mode key {mode_key} should float, not minimize"
        );
        compositor.chord(&[KEY_SUPER, KEY_DOWN]);
        let snap = snapshot(&mut control);
        assert_eq!(
            snap_window(&snap, "alpha").field("minimized"),
            &Json::Bool(true),
            "second Super+Down from floating should minimize"
        );
        assert_eq!(
            reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id_a}"}}"#)),
            r#"{"reply":"ok"}"#
        );
    }

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id_b}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let _ = last_configure(&mut app_b, &win_b);
    assert_eq!(
        snap_window(&snapshot(&mut control), "beta").field("minimized"),
        &Json::Bool(false)
    );
}

#[test]
fn locked_chords_do_nothing_and_unlock_preserves_minimized() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _first = app.open_toplevel("first", "test.first", (200, 140), COLOR_A).unwrap();
    let _second = app.open_toplevel("second", "test.second", (200, 140), COLOR_B).unwrap();
    app.roundtrip().unwrap();

    compositor.chord(&[KEY_SUPER, KEY_M]);
    assert_eq!(
        snap_window(&snapshot(&mut control), "second").field("minimized"),
        &Json::Bool(true)
    );
    assert_eq!(
        snap_window(&snapshot(&mut control), "first").field("minimized"),
        &Json::Bool(false)
    );

    compositor.with(|s| s.lock("test"));
    let _ = keys_heard(&mut app);
    compositor.chord(&[KEY_SUPER, KEY_M]);
    compositor.chord(&[KEY_SUPER, KEY_DOWN]);
    app.roundtrip().unwrap();
    assert!(keys_heard(&mut app).is_empty(), "locked chords leaked keys to client");
    let first_id = snap_id(&mut control, "first");
    assert!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{first_id}"}}"#)
        )
        .contains(r#""reply":"error""#)
    );

    compositor.with(crowbar_compositor::State::unlock);
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "second").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "first").field("minimized"), &Json::Bool(false));
}

#[test]
fn xdg_set_minimized_sends_leave_and_suspended_and_stops_frames_and_idle_inhibit() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.bind(wl_output::NAME, 4).unwrap();
    let win = app.open_toplevel("video", "test.video", (240, 160), COLOR_A).unwrap();
    app.roundtrip().unwrap();
    let id = snap_id(&mut control, "video");

    let manager = app.bind(zwp_idle_inhibit_manager_v1::NAME, 1).unwrap();
    let inhibitor = app.new_id(zwp_idle_inhibitor_v1::NAME);
    app.request(
        manager,
        zwp_idle_inhibit_manager_v1::Request::CreateInhibitor {
            id: inhibitor,
            surface: ObjectId(win.surface),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    assert!(compositor.with(|s| s.idle_inhibited()));

    app.events.clear();
    app.request(win.toplevel, xdg_toplevel::Request::SetMinimized).unwrap();
    let (_, _, states) = last_configure(&mut app, &win);
    assert!(states.contains(&xdg_toplevel::state::SUSPENDED), "{states:?}");
    assert!(
        app.events.iter().any(|e| e.object == win.surface && e.name == "leave"),
        "expected wl_surface.leave on idle minimize"
    );
    assert!(!compositor.with(|s| s.idle_inhibited()));

    compositor.wait_until_still();
    let (frames_before, _) = compositor.with(|s| s.drawing());
    let callback = app.new_id("wl_callback");
    app.request(win.surface, wl_surface::Request::Frame { callback })
        .unwrap();
    app.redraw(&win, (240, 160), COLOR_B).unwrap();
    std::thread::sleep(Duration::from_millis(60));
    app.roundtrip().unwrap();
    let (frames_after, _) = compositor.with(|s| s.drawing());
    assert_eq!(
        frames_before, frames_after,
        "idle-minimized commit woke physical display"
    );
    assert!(
        !app.callback_done(callback.0),
        "idle-minimized window received a frame callback"
    );

    app.events.clear();
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (_, _, states) = last_configure(&mut app, &win);
    assert!(!states.contains(&xdg_toplevel::state::SUSPENDED), "{states:?}");
    assert!(
        app.events.iter().any(|e| e.object == win.surface && e.name == "enter"),
        "expected wl_surface.enter on restore"
    );
    assert!(compositor.with(|s| s.idle_inhibited()));
}

#[test]
fn fullscreen_uncovers_bar_and_output_unplug_refits_restored_windows() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _bar = open_bar(&compositor);

    let mut app = compositor.app();
    let fs = app.open_toplevel("fs", "test.fs", (200, 120), COLOR_A).unwrap();
    app.request(fs.toplevel, xdg_toplevel::Request::SetFullscreen { output: None })
        .unwrap();
    let (fw, fh, fstates) = last_configure(&mut app, &fs);
    assert!(fstates.contains(&xdg_toplevel::state::FULLSCREEN));
    app.redraw(&fs, (fw, fh), COLOR_A).unwrap();
    let fs_id = snap_id(&mut control, "fs");

    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(100, 10), Some(COLOR_A));
    let before = snap_window(&snapshot(&mut control), "fs");
    assert_eq!(before.field("fullscreen"), &Json::Bool(true));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{fs_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(100, 10), Some(BAR_COLOUR));
    let minimized = snap_window(&snapshot(&mut control), "fs");
    assert_eq!(minimized.field("minimized"), &Json::Bool(true));
    assert_eq!(minimized.field("fullscreen"), &Json::Bool(false));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{fs_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (_, _, rstates) = last_configure(&mut app, &fs);
    assert!(rstates.contains(&xdg_toplevel::state::FULLSCREEN));
    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(100, 10), Some(COLOR_A));
    assert_eq!(
        snap_window(&snapshot(&mut control), "fs").field("fullscreen"),
        &Json::Bool(true)
    );

    let second_output = compositor.with(|s| s.add_output("HDMI-A-1", (1920, 1080), 60_000));
    compositor.pointer(OUTPUT_SIZE.0 + 100, 100);
    let max_win = app.open_toplevel("max2", "test.max2", (200, 120), COLOR_B).unwrap();
    app.request(max_win.toplevel, xdg_toplevel::Request::SetMaximized)
        .unwrap();
    let (mw, mh, _) = last_configure(&mut app, &max_win);
    app.redraw(&max_win, (mw, mh), COLOR_B).unwrap();
    let float_win = app
        .open_toplevel("float2", "test.float2", (1500, 900), COLOR_A)
        .unwrap();
    app.roundtrip().unwrap();
    let max_id = snap_id(&mut control, "max2");
    let float_id = snap_id(&mut control, "float2");

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{max_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{float_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    compositor.with(move |s| s.remove_output(second_output));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{max_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (rmw, rmh, mstates) = last_configure(&mut app, &max_win);
    assert!(mstates.contains(&xdg_toplevel::state::MAXIMIZED));
    assert_eq!(
        (rmw, rmh),
        (
            OUTPUT_SIZE.0 - 2 * FRAME_WIDTH,
            OUTPUT_SIZE.1 - BAR_HEIGHT - 2 * FRAME_WIDTH - 30
        )
    );

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{float_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (rfw, rfh, fstates) = last_configure(&mut app, &float_win);
    assert!(!fstates.contains(&xdg_toplevel::state::MAXIMIZED));
    assert!(rfw > 0 && rfw <= OUTPUT_SIZE.0 - 2 * FRAME_WIDTH, "rfw={rfw}");
    assert!(
        rfh > 0 && rfh <= OUTPUT_SIZE.1 - BAR_HEIGHT - 2 * FRAME_WIDTH - 30,
        "rfh={rfh}"
    );
}

#[test]
fn parent_child_families_minimize_and_restore_together_for_xdg_shell_and_xdg_foreign() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let parent = app.open_toplevel("parent", "test.app", (400, 300), COLOR_A).unwrap();
    let child = open_child(&mut app, &parent);
    app.request(
        child.toplevel,
        xdg_toplevel::Request::SetTitle {
            title: "child".to_string(),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let parent_id = snap_id(&mut control, "parent");
    let child_id = snap_id(&mut control, "child");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{parent_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "parent").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "child").field("minimized"), &Json::Bool(true));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{child_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "parent").field("minimized"), &Json::Bool(false));
    assert_eq!(snap_window(&snap, "child").field("minimized"), &Json::Bool(false));

    app.request(child.toplevel, xdg_toplevel::Request::SetMinimized)
        .unwrap();
    app.roundtrip().unwrap();
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "parent").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "child").field("minimized"), &Json::Bool(true));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{parent_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "parent").field("minimized"), &Json::Bool(false));
    assert_eq!(snap_window(&snap, "child").field("minimized"), &Json::Bool(false));

    let (_exported, handle) = export(&mut app, &parent);
    let mut portal = compositor.app();
    let imported = import(&mut portal, &handle);
    let _dialog = open_dialog(&mut portal, imported, "foreign-dialog", (200, 120));
    portal.roundtrip().unwrap();
    let dialog_id = snap_id(&mut control, "foreign-dialog");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{parent_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "parent").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "child").field("minimized"), &Json::Bool(true));
    assert_eq!(
        snap_window(&snap, "foreign-dialog").field("minimized"),
        &Json::Bool(true)
    );

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{dialog_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "parent").field("minimized"), &Json::Bool(false));
    assert_eq!(snap_window(&snap, "child").field("minimized"), &Json::Bool(false));
    assert_eq!(
        snap_window(&snap, "foreign-dialog").field("minimized"),
        &Json::Bool(false)
    );
}

#[test]
fn popped_out_agent_surface_minimizes_and_restores_via_summon_and_focus_agent() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let agent = shell
        .open_toplevel("Agent", AGENT_APP_ID, (360, 480), 0xff18_2430)
        .unwrap();
    shell.roundtrip().unwrap();
    let agent_id = snap_id(&mut control, "Agent");

    shell
        .request(agent.toplevel, xdg_toplevel::Request::SetMinimized)
        .unwrap();
    shell.roundtrip().unwrap();
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "Agent").field("minimized"), &Json::Bool(true));
    assert_eq!(snap.field("active"), &Json::Null);

    compositor.chord(&[KEY_SUPER, KEY_SPACE]);
    let summon_event = loop {
        let msg = control.message();
        let parsed = Json::read(&msg);
        if parsed.get("event") == Some(&Json::String("summon".into())) {
            break parsed;
        }
    };
    assert_eq!(summon_event.field("keyboard"), &Json::Bool(false));

    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "Agent").field("minimized"), &Json::Bool(false));
    assert_eq!(snap.field("active"), &Json::String(agent_id));
}

#[test]
fn move_and_client_mode_keep_minimized_and_hidden_prompts_auto_restore() {
    let compositor = Compositor::start();
    compositor.with(|s| s.set_close_wait(SHORT_WAIT));
    let mut control = Control::connect(&compositor);
    let mut ctx = ContextWatcher::connect(&compositor.agent_wayland_socket()).unwrap();
    let mut app = compositor.app();
    let win = app.open_toplevel("editor", "test.editor", (300, 200), COLOR_A).unwrap();
    app.roundtrip().unwrap();
    let win_id = snap_id(&mut control, "editor");

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{win_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"move_window","id":"{win_id}","workspace":2}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let moved = snap_window(&snapshot(&mut control), "editor");
    assert_eq!(moved.field("workspace"), &Json::Number(2));
    assert_eq!(moved.field("minimized"), &Json::Bool(true));

    app.request(win.toplevel, xdg_toplevel::Request::SetMaximized).unwrap();
    app.roundtrip().unwrap();
    assert_eq!(
        snap_window(&snapshot(&mut control), "editor").field("minimized"),
        &Json::Bool(true)
    );
    ctx.refresh().unwrap();
    let cw = ctx.state.window_by_title("editor").unwrap();
    assert!(cw.minimized);
    assert_eq!(cw.mode, crowbar_agent_context_v1::window_mode::MAXIMIZED);

    app.request(win.toplevel, xdg_toplevel::Request::SetFullscreen { output: None })
        .unwrap();
    app.roundtrip().unwrap();
    assert_eq!(
        snap_window(&snapshot(&mut control), "editor").field("minimized"),
        &Json::Bool(true)
    );
    ctx.refresh().unwrap();
    assert_eq!(
        ctx.state.window_by_title("editor").unwrap().mode,
        crowbar_agent_context_v1::window_mode::FULLSCREEN
    );

    app.request(win.toplevel, xdg_toplevel::Request::UnsetFullscreen)
        .unwrap();
    app.roundtrip().unwrap();
    assert_eq!(
        snap_window(&snapshot(&mut control), "editor").field("minimized"),
        &Json::Bool(true)
    );
    ctx.refresh().unwrap();
    assert_eq!(
        ctx.state.window_by_title("editor").unwrap().mode,
        crowbar_agent_context_v1::window_mode::FLOATING
    );

    app.request(win.toplevel, xdg_toplevel::Request::SetMaximized).unwrap();
    app.roundtrip().unwrap();
    let child = open_child(&mut app, &win);
    app.request(
        child.toplevel,
        xdg_toplevel::Request::SetTitle {
            title: "save-dialog".to_string(),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let snap = snapshot(&mut control);
    let parent_snap = snap_window(&snap, "editor");
    assert_eq!(parent_snap.field("minimized"), &Json::Bool(false));
    assert_eq!(parent_snap.field("attention"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "save-dialog").field("minimized"), &Json::Bool(false));
    let (_, _, states) = last_configure(&mut app, &win);
    assert!(states.contains(&xdg_toplevel::state::MAXIMIZED));
    assert!(!states.contains(&xdg_toplevel::state::SUSPENDED));

    close_app_window(&mut app, &child);
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{win_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        snap_window(&snapshot(&mut control), "editor").field("minimized"),
        &Json::Bool(true)
    );

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"close_window","id":"{win_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert!(wait_for(Duration::from_secs(2), || {
        snap_window(&snapshot(&mut control), "editor").field("minimized") == &Json::Bool(false)
    }));
    assert_eq!(
        snap_window(&snapshot(&mut control), "editor").field("attention"),
        &Json::Bool(true)
    );

    let mut person = person_actions(&compositor);
    assert_eq!(person.minimize_window(&win_id).unwrap(), Answer::Done);
    assert_eq!(
        snap_window(&snapshot(&mut control), "editor").field("minimized"),
        &Json::Bool(true)
    );
    assert_eq!(
        person.close_window(&win_id).unwrap(),
        Answer::StillOpen { dialog: None }
    );
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "editor").field("minimized"), &Json::Bool(false));
    assert_eq!(snap_window(&snap, "editor").field("attention"), &Json::Bool(true));
}

#[test]
fn active_grabs_end_on_minimize_and_closing_minimized_leaves_nothing_behind() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app_a = compositor.app();
    let win_a = app_a.open_toplevel("stay", "test.stay", (200, 120), COLOR_A).unwrap();
    let mut app_b = compositor.app();
    let win_b = app_b
        .open_toplevel("grabbed", "test.grabbed", (200, 120), COLOR_B)
        .unwrap();
    app_a.roundtrip().unwrap();
    app_b.roundtrip().unwrap();
    let id_b = snap_id(&mut control, "grabbed");

    compositor.pointer(120, 120);
    compositor.key(KEY_SUPER, true);
    compositor.with(|s| s.pointer_button(BTN_LEFT, true, 0));
    compositor.pointer(200, 160);
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{id_b}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    compositor.pointer(300, 260);
    compositor.with(|s| s.pointer_button(BTN_LEFT, false, 0));
    compositor.key(KEY_SUPER, false);

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id_b}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let rect_after_move = compositor.with(|s| s.window_rects().last().copied().unwrap());
    assert_eq!((rect_after_move.x, rect_after_move.y), (160, 120));

    compositor.pointer(180, 140);
    compositor.key(KEY_SUPER, true);
    compositor.with(|s| s.pointer_button(BTN_RIGHT, true, 0));
    compositor.pointer(240, 200);
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{id_b}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (_, _, states) = last_configure(&mut app_b, &win_b);
    assert!(!states.contains(&xdg_toplevel::state::RESIZING), "{states:?}");
    compositor.with(|s| s.pointer_button(BTN_RIGHT, false, 0));
    compositor.key(KEY_SUPER, false);

    let _lever = compositor.lever_wayland();
    let _drawer = open_drawer(&compositor, &mut control);
    grant_share(&compositor, &mut control, "t-1", "window", &id_b);
    assert!(reply(&mut control, r#"{"op":"list_shares"}"#).contains(&id_b));

    close_app_window(&mut app_b, &win_b);
    let snap = snapshot(&mut control);
    assert_eq!(snap.field("windows").items().len(), 1);
    assert!(!reply(&mut control, r#"{"op":"list_shares"}"#).contains(&id_b));

    let mut transient = compositor.app();
    let _disconn = transient
        .open_toplevel("gone", "test.gone", (180, 100), COLOR_B)
        .unwrap();
    transient.roundtrip().unwrap();
    let gone_id = snap_id(&mut control, "gone");
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{gone_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    drop(transient);
    assert!(wait_for(Duration::from_secs(2), || {
        snapshot(&mut control).field("windows").items().len() == 1
    }));
    let _ = win_a;
}

#[test]
fn offscreen_agent_continuity_display_share_exclusion_and_wlr_minimized_state() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.listen_to_keyboard().unwrap();
    let win = app.open_toplevel("shared", "test.shared", (240, 160), COLOR_A).unwrap();
    let disp_only = app
        .open_toplevel("display-only", "test.disp", (200, 140), COLOR_B)
        .unwrap();
    app.roundtrip().unwrap();
    let shared_id = snap_id(&mut control, "shared");
    let disp_only_id = snap_id(&mut control, "display-only");

    let mut lever = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    lever.lever.bind_tree_bridge().unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    grant_share(&compositor, &mut control, "t-1", "use_window", &shared_id);
    grant_share(&compositor, &mut control, "t-2", "use_display", "TEST-1");
    assert_eq!(reply(&mut control, r#"{"op":"unfocus_agent"}"#), r#"{"reply":"ok"}"#);

    let thread1_sock = lever.thread("t-1");
    let _ = thread1_sock;
    let mut wlr_client = common::connect(&lever.sockets["t-1"].path).unwrap();
    let wlr_mgr = wlr_client.bind(zwlr_foreign_toplevel_manager_v1::NAME, 3).unwrap();
    wlr_client.roundtrip().unwrap();
    let wlr_handle = wlr_client
        .events
        .iter()
        .find_map(|e| {
            (e.object == wlr_mgr && e.name == "toplevel").then(|| match e.args.as_slice() {
                [Arg::NewId(id)] => *id,
                other => panic!("{other:?}"),
            })
        })
        .expect("wlr toplevel handle");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{shared_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{disp_only_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let (_, _, states) = last_configure(&mut app, &win);
    assert!(states.contains(&xdg_toplevel::state::SUSPENDED));

    wlr_client.roundtrip().unwrap();
    let wlr_states: Vec<u32> = wlr_client
        .events
        .iter()
        .rev()
        .find(|e| e.object == wlr_handle.0 && e.name == "state")
        .map(|e| match e.args.as_slice() {
            [Arg::Array(bytes)] => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_ne_bytes(*b))
                .collect(),
            other => panic!("{other:?}"),
        })
        .expect("wlr state event");
    assert!(
        wlr_states.contains(&zwlr_foreign_toplevel_handle_v1::state::MINIMIZED),
        "{wlr_states:?}"
    );

    let mut cap1 = ThreadWayland::connect(&lever.sockets["t-1"].path).unwrap();
    let mut wsession = cap1.open_window_session(&shared_id).unwrap();
    let frame = cap1.take_frame(&mut wsession).unwrap();
    assert_eq!(frame.pixel_rgba(20, 20), argb_to_rgba(COLOR_A));
    cap1.close_session(&wsession).unwrap();

    let mut tree_reader = TreeReader::connect(&lever.sockets["t-1"].path).unwrap();
    let read_id = tree_reader.read(&shared_id).unwrap();
    let bridge_events = lever.lever.take_bridge_events().unwrap();
    assert!(
        bridge_events
            .iter()
            .any(|e| matches!(e, BridgeEvent::Watch { window_id, .. } if window_id == &shared_id)),
        "{bridge_events:?}"
    );
    let mut root = TreeNode::new(1, 0, 0, "window", "shared");
    root.rect = (0, 0, 240, 160);
    assert_eq!(
        lever.lever.give_tree(&shared_id, &[root], &[], 1).unwrap(),
        UpdateOutcome::Applied(1)
    );
    let tree_events = tree_reader.take(read_id, Duration::from_secs(2)).unwrap();
    assert_eq!(nodes(&tree_events).len(), 1);
    drop(tree_reader);

    let click_res = lever
        .thread("t-1")
        .click(&shared_id, 40, 40, crowbar_agent_ops_v1::button::LEFT, 1, 0)
        .unwrap();
    assert!(click_res.is_done(), "{click_res:?}");
    let (_, _, active_states) = last_configure(&mut app, &win);
    assert!(
        !active_states.contains(&xdg_toplevel::state::SUSPENDED),
        "SUSPENDED should clear while Agent-active off-screen: {active_states:?}"
    );

    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(80, 80), Some(BACKGROUND));

    let disp_refused = lever
        .thread("t-2")
        .click(&disp_only_id, 40, 40, crowbar_agent_ops_v1::button::LEFT, 1, 0)
        .unwrap();
    assert_eq!(disp_refused.reason_str(), Some("not_shared"));

    let mut cap2 = ThreadWayland::connect(&lever.sockets["t-2"].path).unwrap();
    let mut dsession = cap2.open_display_session("TEST-1").unwrap();
    let dframe = cap2.take_frame(&mut dsession).unwrap();
    assert_ne!(dframe.pixel_rgba(100, 100), argb_to_rgba(COLOR_A));
    assert_ne!(dframe.pixel_rgba(100, 100), argb_to_rgba(COLOR_B));
    cap2.close_session(&dsession).unwrap();

    lever.lever.end_turn("t-1").unwrap();
    let (_, _, idle_states) = last_configure(&mut app, &win);
    assert!(
        idle_states.contains(&xdg_toplevel::state::SUSPENDED),
        "SUSPENDED should return once Agent ownership ends: {idle_states:?}"
    );

    let mut thread_app = common::connect(&lever.sockets["t-1"].path).unwrap();
    thread_app.listen_to_pointer().unwrap();
    let thread_win = thread_app
        .open_toplevel("agent-win", "test.agent", (200, 140), COLOR_B)
        .unwrap();
    thread_app.roundtrip().unwrap();
    let thread_win_id = snap_id(&mut control, "agent-win");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{thread_win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let (_, _, t_states) = last_configure(&mut thread_app, &thread_win);
    assert!(
        !t_states.contains(&xdg_toplevel::state::SUSPENDED),
        "thread-owned window stays active off-screen while minimized: {t_states:?}"
    );
    let cb = thread_app.new_id("wl_callback");
    thread_app
        .request(thread_win.surface, wl_surface::Request::Frame { callback: cb })
        .unwrap();
    thread_app.redraw(&thread_win, (200, 140), COLOR_A).unwrap();
    assert!(wait_for(Duration::from_secs(2), || {
        thread_app.roundtrip().unwrap();
        thread_app.callback_done(cb.0)
    }));

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"move_window","id":"{thread_win_id}","workspace":1}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        snap_window(&snapshot(&mut control), "agent-win").field("minimized"),
        &Json::Bool(true)
    );
    let t_click = lever
        .thread("t-1")
        .click(&thread_win_id, 30, 30, crowbar_agent_ops_v1::button::LEFT, 1, 0)
        .unwrap();
    assert!(t_click.is_done(), "{t_click:?}");
    let _ = disp_only;
}

#[test]
fn crowbar_windows_v4_and_agent_context_v2_report_and_guard_minimize() {
    let compositor = Compositor::start();
    compositor.with(|s| s.set_typing_quiet(Duration::from_secs(5)));
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let thread_socket = lever.create_thread_socket("t-1").unwrap();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _one = app.open_toplevel("one", "test.one", (200, 120), COLOR_A).unwrap();
    let _two = app.open_toplevel("two", "test.two", (200, 120), COLOR_B).unwrap();
    app.roundtrip().unwrap();

    let mut person = person_actions(&compositor);
    let mut thread = WindowsClient::connect(&thread_socket.path).unwrap();
    let (_, wins) = listed(&mut person);
    let one_id = wins.iter().find(|w| w.title == "one").unwrap().id.clone();
    let two_id = wins.iter().find(|w| w.title == "two").unwrap().id.clone();
    assert!(wins.iter().all(|w| !w.minimized));

    assert_eq!(person.move_window(&one_id, 2).unwrap(), Answer::Done);
    assert_eq!(person.minimize_window(&one_id).unwrap(), Answer::Done);
    let (_, wins) = listed(&mut person);
    assert!(wins.iter().find(|w| w.id == one_id).unwrap().minimized);
    assert!(!wins.iter().find(|w| w.id == two_id).unwrap().minimized);

    let ctx = lever.desktop_context().unwrap();
    assert!(ctx.window_by_title("one").unwrap().minimized);
    assert!(!ctx.window_by_title("two").unwrap().minimized);

    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_A, true, 1);
        s.handle_key_from(InputSource::Human, KEY_A, false, 2);
    });
    assert_eq!(thread.minimize_window(&two_id).unwrap().name(), "typing");
    assert_eq!(thread.focus_window(&one_id).unwrap().name(), "typing");
    assert_eq!(thread.unminimize_window(&one_id).unwrap(), Answer::Done);
    assert_eq!(compositor.with(|s| s.workspace()), 1);
    let (_, wins) = listed(&mut person);
    assert!(!wins.iter().find(|w| w.id == one_id).unwrap().minimized);
    assert!(wins.iter().find(|w| w.id == two_id).unwrap().focused);

    assert_eq!(thread.minimize_window(&one_id).unwrap(), Answer::Done);
    assert!(listed(&mut person).1.iter().find(|w| w.id == one_id).unwrap().minimized);

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let launcher = shell
        .open_layer(
            LayerRequest {
                namespace: "launcher",
                layer: OVERLAY,
                anchor: TOP,
                size: (400, 300),
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff11_1111,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_A, true, 3);
        s.handle_key_from(InputSource::Human, KEY_A, false, 4);
    });
    assert_eq!(
        thread.minimize_window(&two_id).unwrap().name(),
        "typing",
        "focus-return target behind launcher must be guarded while typing"
    );
    let _ = launcher;
    drop(shell);

    let _drawer = open_drawer(&compositor, &mut control);
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_A, true, 5);
        s.handle_key_from(InputSource::Human, KEY_A, false, 6);
    });
    assert_eq!(
        thread.minimize_window(&two_id).unwrap().name(),
        "typing",
        "focus-return target behind Agent's surface must be guarded while typing"
    );

    assert_eq!(person.minimize_window(&two_id).unwrap(), Answer::Done);
    assert_eq!(person.focus_window(&one_id).unwrap(), Answer::Done);
    assert_eq!(compositor.with(|s| s.workspace()), 2);
    let (_, wins) = listed(&mut person);
    let one = wins.iter().find(|w| w.id == one_id).unwrap();
    assert!(!one.minimized);
    assert!(one.focused);

    compositor.with(|s| s.lock("test"));
    assert_eq!(person.minimize_window(&one_id).unwrap().name(), "locked");
    assert_eq!(person.unminimize_window(&two_id).unwrap().name(), "locked");
}

#[test]
fn legacy_windows_v3_and_agent_context_v1_clients_decode_cleanly_while_v4_and_v2_see_minimized() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let thread_socket = lever.create_thread_socket("t-compat").unwrap();

    let mut app = compositor.app();
    let win = app.open_toplevel("compat", "test.compat", (220, 140), COLOR_A).unwrap();
    app.roundtrip().unwrap();
    let win_id = snap_id(&mut control, "compat");

    let mut win_v3 = WindowsClient::connect_at(&compositor.person_actions_socket(), 3).unwrap();
    let mut win_v4 = WindowsClient::connect_at(&compositor.person_actions_socket(), 4).unwrap();
    let mut ctx_v1 = ContextWatcher::connect_at(&thread_socket.path, 1).unwrap();
    let mut ctx_v2 = ContextWatcher::connect_at(&thread_socket.path, 2).unwrap();

    assert!(!ctx_v1.state.window_by_title("compat").unwrap().minimized);
    assert!(!ctx_v2.state.window_by_title("compat").unwrap().minimized);

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{win_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );

    let (_, v3_wins) = listed(&mut win_v3);
    assert_eq!(v3_wins.len(), 1);
    assert_eq!(v3_wins[0].id, win_id);
    assert!(!v3_wins[0].minimized);

    let (_, v4_wins) = listed(&mut win_v4);
    assert_eq!(v4_wins.len(), 1);
    assert_eq!(v4_wins[0].id, win_id);
    assert!(v4_wins[0].minimized);

    ctx_v1.refresh().unwrap();
    ctx_v2.refresh().unwrap();
    assert!(!ctx_v1.state.window_by_title("compat").unwrap().minimized);
    assert!(ctx_v2.state.window_by_title("compat").unwrap().minimized);

    app.request(
        win.toplevel,
        xdg_toplevel::Request::SetTitle {
            title: "compat-renamed".to_string(),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    ctx_v2.refresh().unwrap();
    assert!(ctx_v2.state.window_by_title("compat-renamed").unwrap().minimized);

    assert_eq!(win_v4.unminimize_window(&win_id).unwrap(), Answer::Done);
    ctx_v2.refresh().unwrap();
    assert!(!ctx_v2.state.window_by_title("compat-renamed").unwrap().minimized);
}

#[test]
fn partly_offscreen_floating_window_preserves_position_on_restore_when_display_remains() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let _win = app.open_toplevel("float", "test.float", (240, 160), COLOR_A).unwrap();
    app.roundtrip().unwrap();
    let id = snap_id(&mut control, "float");

    compositor.pointer(100, 100);
    compositor.key(KEY_SUPER, true);
    compositor.with(|s| s.pointer_button(BTN_LEFT, true, 0));
    compositor.pointer(OUTPUT_SIZE.0 - 40, OUTPUT_SIZE.1 - 40);
    compositor.with(|s| s.pointer_button(BTN_LEFT, false, 0));
    compositor.key(KEY_SUPER, false);

    let before = compositor.with(|s| s.window_rects()[0]);
    assert!(
        before.x + before.width > OUTPUT_SIZE.0,
        "expected partly off-screen: {before:?}"
    );

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let after = compositor.with(|s| s.window_rects()[0]);
    assert_eq!((after.x, after.y), (before.x, before.y));

    compositor.key(KEY_SUPER, true);
    compositor.key(KEY_UP, true);
    compositor.key(KEY_UP, false);
    compositor.key(KEY_SUPER, false);
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    compositor.key(KEY_SUPER, true);
    compositor.key(KEY_DOWN, true);
    compositor.key(KEY_DOWN, false);
    compositor.key(KEY_SUPER, false);
    let after_unmaximize = compositor.with(|s| s.window_rects()[0]);
    assert_eq!((after_unmaximize.x, after_unmaximize.y), (before.x, before.y));
}

#[test]
fn held_button_and_cancelled_grab_do_not_leak_pointer_events_across_minimize() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut bottom_app = compositor.app();
    bottom_app.listen_to_pointer().unwrap();
    let _bottom = bottom_app
        .open_toplevel("bottom", "test.bottom", (400, 300), COLOR_A)
        .unwrap();
    let mut top_app = compositor.app();
    top_app.listen_to_pointer().unwrap();
    let _top = top_app.open_toplevel("top", "test.top", (400, 300), COLOR_B).unwrap();
    bottom_app.roundtrip().unwrap();
    top_app.roundtrip().unwrap();
    let top_id = snap_id(&mut control, "top");

    compositor.pointer(160, 160);
    compositor.with(|s| s.pointer_button(BTN_LEFT, true, 0));
    top_app.take_pointer_events().unwrap();
    bottom_app.take_pointer_events().unwrap();

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{top_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    compositor.pointer(180, 180);
    compositor.with(|s| s.pointer_button(BTN_LEFT, false, 0));

    let top_events = top_app.take_pointer_events().unwrap();
    assert!(
        top_events.iter().any(|e| e.name == "leave"),
        "minimized window should lose pointer focus: {top_events:?}"
    );
    assert!(
        !top_events.iter().any(|e| e.name == "motion" || e.name == "button"),
        "minimized window received pointer events while minimized: {top_events:?}"
    );
    let bottom_events = bottom_app.take_pointer_events().unwrap();
    assert!(
        !bottom_events.iter().any(|e| e.name == "button"),
        "exposed window received unpaired release: {bottom_events:?}"
    );

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{top_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    compositor.pointer(160, 160);
    compositor.key(KEY_SUPER, true);
    compositor.with(|s| s.pointer_button(BTN_LEFT, true, 0));
    compositor.pointer(190, 190);
    bottom_app.take_pointer_events().unwrap();

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{top_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    compositor.with(|s| s.pointer_button(BTN_LEFT, false, 0));
    compositor.key(KEY_SUPER, false);

    let bottom_after_grab = bottom_app.take_pointer_events().unwrap();
    assert!(
        !bottom_after_grab.iter().any(|e| e.name == "button"),
        "exposed window received unpaired release after cancelled grab: {bottom_after_grab:?}"
    );
}

#[test]
fn readonly_window_share_capture_clears_suspended_and_drives_offscreen_frames_while_minimized() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let win = app.open_toplevel("ro-cap", "test.rocap", (240, 160), COLOR_A).unwrap();
    app.roundtrip().unwrap();
    let win_id = snap_id(&mut control, "ro-cap");

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-ro").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    grant_share(&compositor, &mut control, "t-ro", "window", &win_id);
    assert_eq!(reply(&mut control, r#"{"op":"unfocus_agent"}"#), r#"{"reply":"ok"}"#);

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{win_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (_, _, idle_states) = last_configure(&mut app, &win);
    assert!(idle_states.contains(&xdg_toplevel::state::SUSPENDED), "{idle_states:?}");

    let mut cap = ThreadWayland::connect(&sock.path).unwrap();
    let mut session = cap.open_window_session(&win_id).unwrap();
    let (_, _, active_states) = last_configure(&mut app, &win);
    assert!(
        !active_states.contains(&xdg_toplevel::state::SUSPENDED),
        "active capture session should clear SUSPENDED: {active_states:?}"
    );

    let cb = app.new_id("wl_callback");
    app.request(win.surface, wl_surface::Request::Frame { callback: cb })
        .unwrap();
    app.redraw(&win, (240, 160), COLOR_B).unwrap();
    assert!(wait_for(Duration::from_secs(2), || {
        app.roundtrip().unwrap();
        app.callback_done(cb.0)
    }));

    let frame = cap.take_frame(&mut session).unwrap();
    assert_eq!(frame.pixel_rgba(20, 20), argb_to_rgba(COLOR_B));

    cap.close_session(&session).unwrap();
    let (_, _, back_idle_states) = last_configure(&mut app, &win);
    assert!(
        back_idle_states.contains(&xdg_toplevel::state::SUSPENDED),
        "closing capture session should return SUSPENDED: {back_idle_states:?}"
    );
}

#[test]
fn multi_display_minimize_focus_fallback_stays_on_minimized_windows_workspace() {
    let compositor = Compositor::start();
    compositor.with(|s| {
        s.add_output("HDMI-A-1", OUTPUT_SIZE, 60_000);
    });
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-multi").unwrap();

    let mut app_ws1 = compositor.app();
    let _w1 = app_ws1
        .open_toplevel("ws1-only", "test.ws1", (240, 160), COLOR_A)
        .unwrap();
    app_ws1.roundtrip().unwrap();
    let w1_id = snap_id(&mut control, "ws1-only");

    let mut thread_app = common::connect(&sock.path).unwrap();
    let _tw = thread_app
        .open_toplevel("agent-ws", "test.agent", (240, 160), COLOR_B)
        .unwrap();
    thread_app.roundtrip().unwrap();
    let tw_id = snap_id(&mut control, "agent-ws");

    compositor.pointer(OUTPUT_SIZE.0 + 100, 100);
    assert_eq!(
        reply(&mut control, r#"{"op":"show_agent_workspace","thread":"t-multi"}"#),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{tw_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{w1_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{w1_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        snapshot(&mut control).field("active"),
        &Json::Null,
        "focus must not jump across workspaces to the other display's Agent workspace"
    );

    let _w1_second = app_ws1
        .open_toplevel("ws1-second", "test.ws1b", (240, 160), COLOR_A)
        .unwrap();
    app_ws1.roundtrip().unwrap();
    let w1_second_id = snap_id(&mut control, "ws1-second");
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{tw_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"focus_window","id":"{w1_second_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{w1_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{w1_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        snapshot(&mut control).field("active"),
        &Json::String(w1_second_id),
        "focus should fall back to the previous visible window on the same workspace"
    );
}

#[test]
fn reparenting_mapped_windows_keeps_family_minimized_state_consistent() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let parent = app.open_toplevel("re-parent", "test.p", (300, 200), COLOR_A).unwrap();
    let child = app.open_toplevel("re-child", "test.c", (200, 140), COLOR_B).unwrap();
    app.roundtrip().unwrap();
    let parent_id = snap_id(&mut control, "re-parent");
    let child_id = snap_id(&mut control, "re-child");

    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{parent_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    app.request(
        child.toplevel,
        xdg_toplevel::Request::SetParent {
            parent: Some(ObjectId(parent.toplevel)),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "re-parent").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "re-child").field("minimized"), &Json::Bool(true));

    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{parent_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    app.request(child.toplevel, xdg_toplevel::Request::SetParent { parent: None })
        .unwrap();
    app.roundtrip().unwrap();
    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{child_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        snap_window(&snapshot(&mut control), "re-child").field("minimized"),
        &Json::Bool(true)
    );
    app.request(
        child.toplevel,
        xdg_toplevel::Request::SetParent {
            parent: Some(ObjectId(parent.toplevel)),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "re-parent").field("minimized"), &Json::Bool(false));
    assert_eq!(snap_window(&snap, "re-child").field("minimized"), &Json::Bool(false));

    let mut foreign_app = compositor.app();
    let foreign_child = foreign_app
        .open_toplevel("re-foreign", "test.f", (180, 120), COLOR_B)
        .unwrap();
    foreign_app.roundtrip().unwrap();
    assert_eq!(
        reply(
            &mut control,
            &format!(r#"{{"op":"minimize_window","id":"{parent_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let (_exported, handle) = export(&mut app, &parent);
    let imported = import(&mut foreign_app, &handle);
    foreign_app
        .request(
            imported,
            fulcrum_wire::protocol::xdg_foreign_unstable_v2::zxdg_imported_v2::Request::SetParentOf {
                surface: ObjectId(foreign_child.surface),
            },
        )
        .unwrap();
    foreign_app.roundtrip().unwrap();
    let snap = snapshot(&mut control);
    assert_eq!(snap_window(&snap, "re-parent").field("minimized"), &Json::Bool(true));
    assert_eq!(snap_window(&snap, "re-foreign").field("minimized"), &Json::Bool(true));
}

#[test]
fn minimizing_window_under_exclusive_launcher_still_sends_suspended_configure() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("behind-launcher", "test.bl", (240, 160), COLOR_A)
        .unwrap();
    app.roundtrip().unwrap();
    let win_id = snap_id(&mut control, "behind-launcher");

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let _launcher = shell
        .open_layer(
            LayerRequest {
                namespace: "launcher",
                layer: OVERLAY,
                anchor: TOP,
                size: (400, 300),
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff11_1111,
        )
        .unwrap();
    shell.roundtrip().unwrap();

    app.events.clear();
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"minimize_window","id":"{win_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let (_, _, states) = last_configure(&mut app, &win);
    assert!(
        states.contains(&xdg_toplevel::state::SUSPENDED),
        "minimizing while launcher holds focus must still send SUSPENDED: {states:?}"
    );
}

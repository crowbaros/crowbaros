//! Fulcrum tests for the Agent's pointer, keyboard, clipboard isolation, and
//! use shares (#526, ADR 0046).

use std::time::{Duration, Instant};

use crowbar_compositor::{
    InputSource,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
};
use crowbar_probe::{KeyEvent, LayerRequest};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_source_v1,
        },
        wayland::{wl_data_device, wl_data_device_manager, wl_data_source},
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{BOTTOM, LEFT, RIGHT, TOP},
            keyboard_interactivity::{EXCLUSIVE, NONE as NO_KEYBOARD, ON_DEMAND},
        },
    },
};

use crate::common::{Compositor, control::Control};

const OVERLAY: u32 = 3;
const TOP_LAYER: u32 = 2;

fn agent_connect(compositor: &Compositor) -> Control {
    Control::at(&compositor.dir.join("agent"))
}

fn ask_reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let msg = control.message();
        if msg.starts_with(r#"{"reply":"#) {
            return msg;
        }
    }
}

fn first_window_id(snap: &str) -> String {
    snap.split(r#""id":""#)
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("window id in snapshot")
        .to_string()
}

fn nth_window_id(snap: &str, idx: usize) -> String {
    snap.split(r#""id":""#)
        .nth(idx + 1)
        .and_then(|s| s.split('"').next())
        .expect("nth window id in snapshot")
        .to_string()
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

#[test]
fn use_share_gates_input_satisfies_capture_and_capture_share_stays_read_only() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.listen_to_pointer().unwrap();
    let _win = app.open_toplevel("Work", "foot", (300, 200), 0xff20_4080).unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();
    app.take_pointer_events().unwrap();

    // 1. Without any share, input is refused with not_shared.
    let refused = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":50,"y":50}}"#
    ));
    assert!(refused.contains(r#""code":"not_shared""#), "{refused}");

    // 2. Granting a use share requires real input from the person (Agent input is rejected).
    compositor.with(|state| state.handle_key_from(InputSource::Agent, 28, true, 3));
    let synth_grant = ask_reply(
        &mut shell_control,
        &format!(r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"once","target":"{win_id}"}}"#),
    );
    assert!(synth_grant.contains(r#""reply":"error""#), "{synth_grant}");

    // 3. A capture-only share stays read-only and refuses input.
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let ro_refused = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"hi"}}"#
    ));
    assert!(ro_refused.contains(r#""code":"not_shared""#), "{ro_refused}");
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-1","kind":"window","target":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );

    // 4. Granting a turn-scoped (`once`) use_window share unlocks BOTH input and capture,
    // lasts across multiple ops in the turn, and ends on `end_turn`.
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"once","target":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let listed = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        listed.contains(r#""turn_uses":[{"thread":"t-1","kind":"use_window""#),
        "{listed}"
    );

    // Capture succeeds under the live use share WITHOUT consuming it.
    let cap = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-1","id":"{win_id}"}}"#));
    assert!(cap.contains(r#""reply":"capture""#), "{cap}");
    assert!(cap.contains(r#""logical_width":300,"logical_height":200"#), "{cap}");

    // Multiple input ops succeed during the same turn.
    let click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":60,"y":40,"count":2}}"#
    ));
    assert!(click.contains(r#""reply":"input_done""#), "{click}");
    let typed = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"Hi!"}}"#
    ));
    assert!(typed.contains(r#""reply":"input_done""#), "{typed}");
    app.roundtrip().unwrap();
    let keys = app.take_keys().unwrap();
    assert!(
        matches!(keys.first(), Some(KeyEvent::Enter { .. })),
        "must enter before keys: {keys:?}"
    );
    let pressed_keys: Vec<u32> = keys
        .iter()
        .filter_map(|e| match e {
            KeyEvent::Key { key, pressed: true } => Some(*key),
            _ => None,
        })
        .collect();
    // 'H' (Shift + h=35), 'i' (23), '!' (Shift + 1=2)
    assert!(
        pressed_keys.contains(&35) && pressed_keys.contains(&23) && pressed_keys.contains(&2),
        "{pressed_keys:?}"
    );

    // `end_turn` ends the turn-scoped use share immediately.
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-1"}"#), r#"{"reply":"ok"}"#);
    let after_end = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":60,"y":40}}"#
    ));
    assert!(after_end.contains(r#""code":"not_shared""#), "{after_end}");
    let cap_after_end = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-1","id":"{win_id}"}}"#));
    assert!(cap_after_end.contains(r#""code":"not_shared""#), "{cap_after_end}");
}

#[test]
fn display_use_protects_shell_surfaces_and_checks_each_event() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut shell = setup_drawer(&compositor, &mut shell_control);
    // Open a top bar layer at y=0..24
    let _bar = shell
        .open_layer(
            LayerRequest {
                layer: TOP_LAYER,
                namespace: "crowbaros-bar",
                size: (0, 24),
                anchor: TOP | LEFT | RIGHT,
                exclusive_zone: 24,
                keyboard: NO_KEYBOARD,
            },
            0xff11_1111,
        )
        .unwrap();
    // Popped-out Agent window (com.crowbaros.Agent) must also stay out of reach.
    let _agent_win = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 300), 0xff10_2030)
        .unwrap();

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let _win = app.open_toplevel("Editor", "editor", (1200, 700), 0xff30_4050).unwrap();
    app.roundtrip().unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    // Focus the Agent's surface again before real human input grants display use.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-disp","kind":"use_display","scope":"allowance","target":"TEST-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );

    // Clicking an unobstructed point of the app window on TEST-1 succeeds.
    let ok = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{win_id}","x":50,"y":50}}"#
    ));
    assert!(ok.contains(r#""reply":"input_done""#), "{ok}");

    // Clicking a point inside the window's rect that is covered by the Agent's surface drawer
    // (on the right 400px of 1280px output, i.e., x >= 880 desktop) is refused!
    let covered = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{win_id}","x":1100,"y":200}}"#
    ));
    assert!(covered.contains(r#""code":"not_shared""#), "{covered}");

    // Display use also satisfies display & window capture without sharing twice.
    let dcap = agent.ask(r#"{"op":"capture_display","thread":"t-disp","name":"TEST-1"}"#);
    assert!(dcap.contains(r#""reply":"capture""#), "{dcap}");
    let wcap = agent.ask(&format!(
        r#"{{"op":"capture_window","thread":"t-disp","id":"{win_id}"}}"#
    ));
    assert!(wcap.contains(r#""reply":"capture""#), "{wcap}");
}

#[test]
fn single_thread_exclusivity_lock_visibility_and_yolo_mode() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("Shared", "foot", (300, 200), 0xff40_5060).unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    let _shell = setup_drawer(&compositor, &mut shell_control);

    // Grant use allowance to two different threads for the same window.
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-2","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    // t-1 uses the window; t-2 is refused with in_use until t-1 lets go (end_turn).
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    let busy = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_id}","key":"b"}}"#
    ));
    assert!(busy.contains(r#""code":"in_use""#), "{busy}");

    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-1"}"#), r#"{"reply":"ok"}"#);
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_key","thread":"t-2","id":"{win_id}","key":"b"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-2"}"#), r#"{"reply":"ok"}"#);

    // Switching workspace leaves the shared window usable off screen (#532).
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    let hidden = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
    ));
    assert!(
        hidden.contains(r#""reply":"input_done""#),
        "input into a shared window on a hidden workspace must succeed: {hidden}"
    );
    // Locking while on another workspace still refuses input into the hidden shared window.
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked_hidden = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
    ));
    assert!(
        locked_hidden.contains(r#""code":"locked""#),
        "lock must refuse input on a hidden workspace too: {locked_hidden}"
    );
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-1"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );

    // Locking the desktop refuses input even with a live allowance or YOLO mode.
    compositor.with(|state| state.set_yolo_mode(true));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(locked.contains(r#""code":"locked""#), "{locked}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    // Unlocked with YOLO mode enabled, a thread with NO share may use the window.
    let yolo_ok = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(yolo_ok.contains(r#""reply":"input_done""#), "{yolo_ok}");
}

#[test]
fn agent_input_isolates_pointer_keyboard_bindings_two_windows_and_clipboard() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    // App A: person's window with clipboard data device and primary selection.
    let mut person_app = compositor.app();
    person_app.listen_to_keyboard().unwrap();
    person_app.listen_to_pointer().unwrap();
    let _person_win = person_app
        .open_toplevel("Person", "editor", (250, 200), 0xff22_3344)
        .unwrap();

    // App B: TWO windows in ONE process (to verify true leave before enter).
    let mut multi_app = compositor.app();
    multi_app.listen_to_keyboard().unwrap();
    multi_app.listen_to_pointer().unwrap();
    let _w1 = multi_app
        .open_toplevel("Multi1", "multi", (250, 200), 0xff44_5566)
        .unwrap();
    let _w2 = multi_app
        .open_toplevel("Multi2", "multi", (250, 200), 0xff66_7788)
        .unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let person_id = nth_window_id(&snap, 0);
    let w1_id = nth_window_id(&snap, 1);
    let w2_id = nth_window_id(&snap, 2);

    // Set up clipboard + primary selection on person_app and multi_app.
    let p_ddm = person_app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let p_seat = person_app.bind("wl_seat", 7).unwrap();
    let p_dd = person_app.new_id(wl_data_device::NAME);
    person_app
        .request(
            p_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: p_dd,
                seat: ObjectId(p_seat),
            },
        )
        .unwrap();
    let p_src = person_app.new_id(wl_data_source::NAME);
    person_app
        .request(p_ddm, wl_data_device_manager::Request::CreateDataSource { id: p_src })
        .unwrap();
    person_app
        .request(
            p_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();

    let m_ddm = multi_app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let m_seat = multi_app.bind("wl_seat", 7).unwrap();
    let m_dd = multi_app.new_id(wl_data_device::NAME);
    multi_app
        .request(
            m_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: m_dd,
                seat: ObjectId(m_seat),
            },
        )
        .unwrap();

    let p_pm = person_app
        .bind(zwp_primary_selection_device_manager_v1::NAME, 1)
        .unwrap();
    let p_pd = person_app.new_id(zwp_primary_selection_device_v1::NAME);
    person_app
        .request(
            p_pm,
            zwp_primary_selection_device_manager_v1::Request::GetDevice {
                id: p_pd,
                seat: ObjectId(p_seat),
            },
        )
        .unwrap();
    let p_psrc = person_app.new_id(zwp_primary_selection_source_v1::NAME);
    person_app
        .request(
            p_pm,
            zwp_primary_selection_device_manager_v1::Request::CreateSource { id: p_psrc },
        )
        .unwrap();
    person_app
        .request(
            p_psrc.0,
            zwp_primary_selection_source_v1::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();

    // Focus person_app and set person's clipboard + primary selection.
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{person_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    person_app
        .request(
            p_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(p_src.0)),
                serial: 1,
            },
        )
        .unwrap();
    person_app
        .request(
            p_pd.0,
            zwp_primary_selection_device_v1::Request::SetSelection {
                source: Some(ObjectId(p_psrc.0)),
                serial: 2,
            },
        )
        .unwrap();
    person_app.roundtrip().unwrap();

    // Put person's pointer at (10, 10) and keep person_app focused.
    compositor.pointer(10, 10);
    let pointer_before = compositor.with(|state| state.pointer_position_for_tests());

    // Grant display use via YOLO (so drawer doesn't steal person's keyboard focus).
    compositor.with(|state| state.set_yolo_mode(true));

    multi_app.roundtrip().unwrap();
    multi_app.take_keys().unwrap();
    multi_app.take_pointer_events().unwrap();
    while multi_app.take_event(m_dd.0, "selection").is_some() {}

    // 1. Agent types into W1, then W2 of the SAME process -> true Leave before Enter!
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_key","thread":"t-iso","id":"{w1_id}","key":"a"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    // Before receiving keys, multi_app was offered selection = None (never person's clipboard!).
    multi_app.roundtrip().unwrap();
    let sel_ev = multi_app
        .take_event(m_dd.0, "selection")
        .expect("selection event on Agent enter");
    assert!(
        matches!(sel_ev.args.as_slice(), [fulcrum_wire::Arg::Object(None)]),
        "Agent paste must NOT receive person's clipboard offer: {:?}",
        sel_ev.args
    );

    // Agent copies into its own selection using its Agent keyboard focus -> must NOT replace person's clipboard!
    let a_src = multi_app.new_id(wl_data_source::NAME);
    multi_app
        .request(m_ddm, wl_data_device_manager::Request::CreateDataSource { id: a_src })
        .unwrap();
    multi_app
        .request(
            a_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    multi_app
        .request(
            m_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(a_src.0)),
                serial: 0,
            },
        )
        .unwrap();
    multi_app.roundtrip().unwrap();
    person_app.roundtrip().unwrap();
    // Person's source must NOT have been cancelled!
    assert!(
        person_app.take_event(p_src.0, "cancelled").is_none(),
        "Agent copy replaced the person's clipboard!"
    );

    // Swap Agent input to W2 in the SAME process -> must emit Leave(W1) before Enter(W2)!
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_key","thread":"t-iso","id":"{w2_id}","key":"b"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    multi_app.roundtrip().unwrap();
    let events = multi_app.take_keys().unwrap();
    let leave_pos = events.iter().position(|e| matches!(e, KeyEvent::Leave));
    let second_enter_pos = events
        .iter()
        .enumerate()
        .filter(|(_, e)| matches!(e, KeyEvent::Enter { .. }))
        .nth(1)
        .map(|(i, _)| i);
    assert!(
        matches!((leave_pos, second_enter_pos), (Some(l), Some(e)) if l < e),
        "two windows of one process must swap with true Leave before Enter: {events:?}"
    );

    // 2. Agent keys NEVER trigger Fulcrum's bindings (Super+Space, Super+L, Super+2, Ctrl+Alt+Enter).
    for chord in ["Super+Space", "Super+l", "Super+2", "Ctrl+Alt+Return"] {
        let res = agent.ask(&format!(
            r#"{{"op":"input_key","thread":"t-iso","id":"{w2_id}","key":"{chord}"}}"#
        ));
        assert!(res.contains(r#""reply":"input_done""#), "{chord}: {res}");
    }
    let after_snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        after_snap.contains(r#""workspace":1"#),
        "Agent Super+2 switched workspace: {after_snap}"
    );
    assert!(
        after_snap.contains(r#""locked":false"#),
        "Agent Super+L locked desktop: {after_snap}"
    );
    assert!(
        after_snap.contains(&format!(r#""active":"{person_id}""#)),
        "Agent input moved the person's keyboard focus: {after_snap}"
    );
    while let Some(ev) = shell_control.frame_within(Duration::from_millis(50)) {
        assert!(
            !ev.contains(r#""event":"summon""#),
            "Agent Super+Space triggered summon: {ev}"
        );
    }

    // 3. Agent pointer moves/clicks/drags/scrolls never move the person's pointer.
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_drag","thread":"t-iso","id":"{w1_id}","from_x":20,"from_y":20,"to_x":120,"to_y":90}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_scroll","thread":"t-iso","id":"{w1_id}","x":50,"y":50,"dx":0,"dy":3}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    let pointer_after = compositor.with(|state| state.pointer_position_for_tests());
    assert_eq!(
        pointer_before, pointer_after,
        "Agent pointer moved the person's pointer"
    );
}

#[test]
fn input_wait_and_capture_waits_for_window_commit_and_returns_fresh_capture() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win = app.open_toplevel("WaitWin", "foot", (240, 160), 0xff10_2030).unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    // Request a click that waits up to 2000ms for the window to draw and returns a capture.
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-wait","id":"{win_id}","x":40,"y":40,"wait_ms":2000,"capture":true}}"#
    ));
    // Wait until the paced glide finishes and delivers the click, then commit a new frame.
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_release = false;
    while !saw_release && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_release = app
            .take_pointer_events()
            .unwrap()
            .iter()
            .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(0)]));
        if !saw_release {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(saw_release, "app must receive paced click release before redrawing");
    // Now commit a new frame on the window; Fulcrum should wake and return drawn:true + capture immediately.
    app.redraw(&win, (240, 160), 0xffcc_3322).unwrap();
    let reply = agent.message();
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
    assert!(reply.contains(r#""drawn":true"#), "{reply}");
    assert!(reply.contains(r#""capture":{"kind":"window""#), "{reply}");
    assert!(reply.contains(r#""logical_width":240,"logical_height":160"#), "{reply}");
}

#[test]
fn pointer_only_clipboard_isolation_human_pointer_restore_and_refused_drag_no_owner_leak() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

    // Human app copies a selection while holding human keyboard focus.
    let mut human_app = compositor.app();
    let _human_win = human_app
        .open_toplevel("HumanSrc", "editor", (200, 140), 0xff22_3344)
        .unwrap();
    let h_seat = human_app
        .bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5)
        .unwrap();
    let h_ddm = human_app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let h_dd = human_app.new_id(wl_data_device::NAME);
    human_app
        .request(
            h_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: h_dd,
                seat: ObjectId(h_seat),
            },
        )
        .unwrap();
    let h_src = human_app.new_id(wl_data_source::NAME);
    human_app
        .request(h_ddm, wl_data_device_manager::Request::CreateDataSource { id: h_src })
        .unwrap();
    human_app
        .request(
            h_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    human_app
        .request(
            h_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(h_src.0)),
                serial: 1,
            },
        )
        .unwrap();
    human_app.roundtrip().unwrap();

    // Open target app (takes human focus and receives the person's clipboard offer).
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let _win = app.open_toplevel("TargetApp", "foot", (240, 180), 0xff44_5566).unwrap();
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let initial_sel = app
        .take_event(dd.0, "selection")
        .expect("TargetApp receives person's clipboard offer on human focus");
    assert!(
        matches!(initial_sel.args.as_slice(), [fulcrum_wire::Arg::Object(Some(_))]),
        "expected person's offer before Agent click, got {:?}",
        initial_sel.args
    );

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = snap
        .split(r#""id":""#)
        .skip(1)
        .filter_map(|rest| {
            let id = rest.split('"').next()?;
            rest.contains("TargetApp").then(|| id.to_string())
        })
        .next()
        .expect("TargetApp window id");

    // 1. Refused input_drag with out-of-bounds endpoint must NOT claim window ownership!
    let bad_drag = agent.ask(&format!(
        r#"{{"op":"input_drag","thread":"t-bad","id":"{win_id}","from_x":20,"from_y":20,"to_x":9999,"to_y":20}}"#
    ));
    assert!(bad_drag.contains(r#""code":"invalid_request""#), "{bad_drag}");

    // Move the person's pointer inside TargetApp's actual desktop rect from `snap`.
    let target_chunk = snap.split(&format!(r#""id":"{win_id}""#)).nth(1).unwrap();
    let rect_chunk = target_chunk.split(r#""rect":{"x":"#).nth(1).unwrap();
    let rx: i32 = rect_chunk.split(',').next().unwrap().parse().unwrap();
    let ry: i32 = rect_chunk
        .split(r#""y":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    compositor.pointer(rx + 24, ry + 24);
    let pre_ptr = app.take_pointer_events().unwrap();
    assert!(
        pre_ptr.iter().any(|ev| ev.name == "enter"),
        "person's pointer should enter TargetApp before Agent click: {pre_ptr:?}"
    );
    while app.take_event(dd.0, "selection").is_some() {}

    // 2. A second thread ("t-good") succeeds immediately because t-bad's refused drag
    //    did not leak window_owner. Its pointer-only click (with NO Agent key event)
    //    must replace TargetApp's clipboard offer with None (never leaking the person's)!
    let click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-good","id":"{win_id}","x":150,"y":120}}"#
    ));
    assert!(click.contains(r#""reply":"input_done""#), "{click}");
    app.roundtrip().unwrap();
    let after_click_sel = app
        .take_event(dd.0, "selection")
        .expect("pointer-only Agent click must refresh TargetApp's clipboard offer");
    assert!(
        matches!(after_click_sel.args.as_slice(), [fulcrum_wire::Arg::Object(None)]),
        "pointer-only Agent click must clear person's clipboard offer, got {:?}",
        after_click_sel.args
    );
    app.take_pointer_events().unwrap();

    // 3. Now the person clicks WITHOUT moving their pointer first: Fulcrum must
    //    emit a fresh wl_pointer::Enter back at the person's pointer location (not 150, 120)
    //    before delivering the person's button press!
    compositor.with(|state| {
        state.pointer_button(0x110, true, 10);
        state.pointer_button(0x110, false, 11);
    });
    let ptr_events = app.take_pointer_events().unwrap();
    let enter_pos = ptr_events.iter().position(|ev| ev.name == "enter");
    let button_pos = ptr_events.iter().position(|ev| ev.name == "button");
    assert!(
        enter_pos.is_some() && button_pos.is_some() && enter_pos < button_pos,
        "human click without motion after Agent click must re-enter before button: {ptr_events:?}"
    );
    let enter_ev = &ptr_events[enter_pos.unwrap()];
    if let [_, _, fulcrum_wire::Arg::Fixed(fx), fulcrum_wire::Arg::Fixed(fy)] = enter_ev.args.as_slice() {
        let ex = fx.to_f64();
        let ey = fy.to_f64();
        assert!(
            (ex - 24.0).abs() < 0.01 && (ey - 24.0).abs() < 0.01,
            "re-enter must be at person's exact surface-local pointer (24, 24), got ({ex}, {ey})"
        );
    } else {
        panic!("unexpected wl_pointer.enter args: {:?}", enter_ev.args);
    }

    // 4. After the person's click on TargetApp, TargetApp MUST receive the person's
    //    clipboard offer back (non-None), never stuck on the Agent's cleared offer!
    app.roundtrip().unwrap();
    let restored_sel = app
        .take_event(dd.0, "selection")
        .expect("human click after Agent click must restore person's clipboard offer");
    assert!(
        matches!(restored_sel.args.as_slice(), [fulcrum_wire::Arg::Object(Some(_))]),
        "expected person's clipboard offer restored on human click, got {:?}",
        restored_sel.args
    );
}

#[test]
fn clipboard_isolation_across_pointer_keyboard_interleaving_and_op_validation() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

    // Human source app sets a clipboard selection.
    let mut human_app = compositor.app();
    let _human_win = human_app
        .open_toplevel("HumanClip", "editor", (200, 140), 0xff22_3344)
        .unwrap();
    let h_seat = human_app
        .bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5)
        .unwrap();
    let h_ddm = human_app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let h_dd = human_app.new_id(wl_data_device::NAME);
    human_app
        .request(
            h_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: h_dd,
                seat: ObjectId(h_seat),
            },
        )
        .unwrap();
    let h_src = human_app.new_id(wl_data_source::NAME);
    human_app
        .request(h_ddm, wl_data_device_manager::Request::CreateDataSource { id: h_src })
        .unwrap();
    human_app
        .request(
            h_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    human_app
        .request(
            h_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(h_src.0)),
                serial: 1,
            },
        )
        .unwrap();
    human_app.roundtrip().unwrap();

    // Target app with both keyboard and pointer + data device.
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.listen_to_pointer().unwrap();
    let _win = app
        .open_toplevel("TargetTerm", "foot", (240, 180), 0xff44_5566)
        .unwrap();
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    while app.take_event(dd.0, "selection").is_some() {}
    app.take_keys().unwrap();
    app.take_pointer_events().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = snap
        .split(r#""id":""#)
        .skip(1)
        .filter_map(|rest| {
            let id = rest.split('"').next()?;
            rest.contains("TargetTerm").then(|| id.to_string())
        })
        .next()
        .expect("TargetTerm window id");

    // 1. Invalid wait_ms must be rejected BEFORE delivering events or claiming window_owner.
    let bad_wait = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-bad-wait","id":"{win_id}","x":30,"y":30,"wait_ms":99999}}"#
    ));
    assert!(bad_wait.contains(r#""code":"invalid_request""#), "{bad_wait}");
    app.roundtrip().unwrap();
    assert!(
        app.take_pointer_events().unwrap().is_empty(),
        "invalid wait_ms must not deliver pointer events"
    );

    // 2. input_wait does not claim exclusive window_owner, so another thread can act right away.
    let wait_reply = agent.ask(&format!(
        r#"{{"op":"input_wait","thread":"t-waiter","id":"{win_id}","wait_ms":0}}"#
    ));
    assert!(wait_reply.contains(r#""reply":"input_done""#), "{wait_reply}");

    // 3. Agent types a key (acquiring Agent keyboard focus and Agent's empty clipboard).
    let k1 = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-owner","id":"{win_id}","key":"Ctrl+A"}}"#
    ));
    assert!(k1.contains(r#""reply":"input_done""#), "{k1}");
    app.roundtrip().unwrap();
    let sel_agent = app.take_event(dd.0, "selection").expect("Agent selection offer");
    assert!(
        matches!(sel_agent.args.as_slice(), [fulcrum_wire::Arg::Object(None)]),
        "Agent key must offer Agent clipboard (None), got {:?}",
        sel_agent.args
    );
    // Verify Ctrl+A did NOT add Shift (only Ctrl=29 and A=30 pressed).
    let keys = app.take_keys().unwrap();
    let pressed: Vec<u32> = keys
        .iter()
        .filter_map(|e| match e {
            KeyEvent::Key { key, pressed: true } => Some(*key),
            _ => None,
        })
        .collect();
    assert!(
        !pressed.contains(&42),
        "Ctrl+A must not implicitly press Shift (42): {pressed:?}"
    );

    // 4. Person moves pointer into TargetTerm and clicks (restoring person's clipboard offer
    //    and briefly holding Agent input), then after the quiet period Agent sends Ctrl+v ->
    //    Agent MUST re-offer Agent's clipboard (None) before key!
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(80)));
    let target_chunk = snap.split(&format!(r#""id":"{win_id}""#)).nth(1).unwrap();
    let rect_chunk = target_chunk.split(r#""rect":{"x":"#).nth(1).unwrap();
    let rx: i32 = rect_chunk.split(',').next().unwrap().parse().unwrap();
    let ry: i32 = rect_chunk
        .split(r#""y":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    compositor.pointer(rx + 20, ry + 20);
    compositor.with(|state| {
        state.pointer_button(0x110, true, 20);
        state.pointer_button(0x110, false, 21);
    });
    app.roundtrip().unwrap();
    let sel_human = app
        .take_event(dd.0, "selection")
        .expect("human click must restore person's clipboard");
    assert!(
        matches!(sel_human.args.as_slice(), [fulcrum_wire::Arg::Object(Some(_))]),
        "expected person's clipboard offer on human click, got {:?}",
        sel_human.args
    );

    let held_paste = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-owner","id":"{win_id}","key":"Ctrl+v"}}"#
    ));
    assert!(
        held_paste.contains(r#""code":"stepped_in""#),
        "immediate Agent Ctrl+v right after human click must be held: {held_paste}"
    );
    std::thread::sleep(Duration::from_millis(100));

    let paste = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-owner","id":"{win_id}","key":"Ctrl+v"}}"#
    ));
    assert!(paste.contains(r#""reply":"input_done""#), "{paste}");
    app.roundtrip().unwrap();
    let sel_reoffered = app
        .take_event(dd.0, "selection")
        .expect("Agent key after human click must re-offer Agent clipboard");
    assert!(
        matches!(sel_reoffered.args.as_slice(), [fulcrum_wire::Arg::Object(None)]),
        "Agent Ctrl+v must not see person's clipboard, got {:?}",
        sel_reoffered.args
    );

    // 5. Caps_Lock toggled via input_key must not corrupt subsequent input_text case.
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_key","thread":"t-owner","id":"{win_id}","key":"Caps_Lock"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    app.take_keys().unwrap();
    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_text","thread":"t-owner","id":"{win_id}","text":"hi"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    app.roundtrip().unwrap();
    let text_keys = app.take_keys().unwrap();
    assert!(
        text_keys
            .iter()
            .any(|e| matches!(e, KeyEvent::Key { key: 58, pressed: true })),
        "input_text should clear Caps Lock (evdev 58) before typing lowercase: {text_keys:?}"
    );

    // 6. Crop overflow in capture_window must return invalid_request without panicking.
    let bad_crop = agent.ask(&format!(
        r#"{{"op":"capture_window","thread":"t-owner","id":"{win_id}","crop_x":2147483647,"crop_y":0,"crop_w":1,"crop_h":1}}"#
    ));
    assert!(bad_crop.contains(r#""code":"invalid_request""#), "{bad_crop}");

    // 7. Turning off YOLO while a wait-for-draw capture is pending cancels the wait cleanly.
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-owner","id":"{win_id}","wait_ms":2000,"capture":true}}"#
    ));
    std::thread::sleep(Duration::from_millis(40));
    compositor.with(|state| state.set_yolo_mode(false));
    let cancelled = agent.message();
    assert!(cancelled.contains(r#""code":"not_shared""#), "{cancelled}");
}

#[test]
fn revoke_share_cancels_unowned_input_wait_and_exclusive_layer_click_never_exposes_clipboard() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    // Another app sets the person's clipboard while holding focus.
    let mut human_src = compositor.app();
    let _src_win = human_src
        .open_toplevel("SrcClip", "editor", (200, 140), 0xff11_2233)
        .unwrap();
    let h_seat = human_src
        .bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5)
        .unwrap();
    let h_ddm = human_src.bind(wl_data_device_manager::NAME, 3).unwrap();
    let h_dd = human_src.new_id(wl_data_device::NAME);
    human_src
        .request(
            h_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: h_dd,
                seat: ObjectId(h_seat),
            },
        )
        .unwrap();
    let src_obj = human_src.new_id(wl_data_source::NAME);
    human_src
        .request(h_ddm, wl_data_device_manager::Request::CreateDataSource { id: src_obj })
        .unwrap();
    human_src
        .request(
            src_obj.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    human_src
        .request(
            h_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(src_obj.0)),
                serial: 1,
            },
        )
        .unwrap();
    human_src.roundtrip().unwrap();

    // Open an exclusive-keyboard top layer (like a launcher) BEFORE mapping WaitTarget,
    // so WaitTarget has never held keyboard focus and has no `client_selection_holder` entry.
    let mut excl_shell = compositor.shell();
    excl_shell.listen_to_keyboard().unwrap();
    let _excl_layer = excl_shell
        .open_layer(
            LayerRequest {
                layer: TOP_LAYER,
                namespace: "launcher",
                size: (120, 40),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff20_2020,
        )
        .unwrap();
    excl_shell.roundtrip().unwrap();

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win = app
        .open_toplevel("WaitTarget", "foot", (240, 180), 0xff33_4455)
        .unwrap();

    // Bind data device on WaitTarget (which has NEVER had keyboard focus because
    // the exclusive layer held keyboard focus before WaitTarget mapped).
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    while app.take_event(dd.0, "selection").is_some() {}

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = snap
        .split(r#""id":""#)
        .skip(1)
        .filter_map(|rest| {
            let id = rest.split('"').next()?;
            rest.contains("WaitTarget").then(|| id.to_string())
        })
        .next()
        .expect("WaitTarget window id");
    let target_chunk = snap.split(&format!(r#""id":"{win_id}""#)).nth(1).unwrap();
    let rect_chunk = target_chunk.split(r#""rect":{"x":"#).nth(1).unwrap();
    let rx: i32 = rect_chunk.split(',').next().unwrap().parse().unwrap();
    let ry: i32 = rect_chunk
        .split(r#""y":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();

    // 1. Clicking WaitTarget while the exclusive layer holds keyboard focus
    //    must NOT offer the person's clipboard to WaitTarget.
    compositor.pointer(rx + 20, ry + 20);
    compositor.with(|state| {
        state.pointer_button(0x110, true, 30);
        state.pointer_button(0x110, false, 31);
    });
    app.roundtrip().unwrap();
    assert!(
        app.take_event(dd.0, "selection").is_none(),
        "clicking a window behind an exclusive keyboard layer must not expose person's clipboard"
    );
    drop(excl_shell);

    // 2. Grant use_window allowance on WaitTarget, then start `input_wait` (no prior
    //    click/key, so thread does NOT hold window_owner) with BOTH capture:false and
    //    capture:true, and verify `revoke_share` cancels IMMEDIATELY (< 1s, not 5s timeout).
    let _shell = setup_drawer(&compositor, &mut shell_control);
    for want_capture in [false, true] {
        human_press_on_agent(&compositor);
        let grant = ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-wait-rev","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
            ),
        );
        assert_eq!(grant, r#"{"reply":"ok"}"#);

        agent.send(&format!(
            r#"{{"op":"input_wait","thread":"t-wait-rev","id":"{win_id}","wait_ms":5000,"capture":{want_capture}}}"#
        ));
        std::thread::sleep(Duration::from_millis(40));
        let start = Instant::now();
        let revoked = ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-wait-rev","kind":"use_window","target":"{win_id}"}}"#),
        );
        assert_eq!(revoked, r#"{"reply":"ok"}"#);
        let reply = agent.message();
        let elapsed = start.elapsed();
        assert!(
            reply.contains(r#""code":"not_shared""#),
            "revoke_share must cancel unowned input_wait (capture={want_capture}): {reply}"
        );
        assert!(
            elapsed < Duration::from_secs(1),
            "revoke_share must cancel unowned input_wait immediately, took {elapsed:?}"
        );
    }

    // 3. Switching away from the window's workspace while an `input_wait(capture: false)`
    //    is pending keeps the wait alive (#532), and committing a new frame on the
    //    hidden window wakes it immediately with `drawn: true`.
    human_press_on_agent(&compositor);
    let grant = ask_reply(
        &mut shell_control,
        &format!(
            r#"{{"op":"grant_share","thread":"t-wait-ws","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
        ),
    );
    assert_eq!(grant, r#"{"reply":"ok"}"#);
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-wait-ws","id":"{win_id}","wait_ms":5000,"capture":false}}"#
    ));
    std::thread::sleep(Duration::from_millis(40));
    compositor.with(|state| state.show_workspace(2));
    std::thread::sleep(Duration::from_millis(40));
    let start = Instant::now();
    app.redraw(&win, (240, 160), 0xff44_88cc).unwrap();
    let reply = agent.message();
    let elapsed = start.elapsed();
    assert!(
        reply.contains(r#""reply":"input_done""#) && reply.contains(r#""drawn":true"#),
        "workspace switch must keep pending input_wait alive and wake on hidden commit: {reply}"
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "hidden window commit must wake input_wait immediately, took {elapsed:?}"
    );
}

fn parse_window_rect(snap: &str, id: &str) -> (i32, i32, i32, i32) {
    let needle = format!(r#""id":"{id}""#);
    let idx = snap.find(&needle).expect("window in snapshot");
    let rest = &snap[idx..];
    let rect_idx = rest.find(r#""rect":{"x":"#).expect("rect in snapshot");
    let rect_str = &rest[rect_idx + r#""rect":{"x":"#.len()..];
    let mut nums = Vec::new();
    for part in rect_str.split(&[',', '}'][..]).take(4) {
        let val_str = part.rsplit(':').next().unwrap();
        nums.push(val_str.parse::<i32>().expect("rect coord"));
    }
    (nums[0], nums[1], nums[2], nums[3])
}

#[test]
fn drawn_agent_pointer_and_standing_use_outline_lifecycle() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.listen_to_keyboard().unwrap();
    let win_colour = 0xff22_3344;
    let _win = app.open_toplevel("DrawnWin", "foot", (300, 200), win_colour).unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    let (wx, wy, ww, wh) = parse_window_rect(&snap, &win_id);

    // Put the person's pointer somewhere far away from the Agent's click targets.
    compositor.pointer(10, 10);
    let human_before = compositor.with(|state| state.pointer_position_for_tests());

    // Baseline frame before Agent use: interior of window at (80, 60) and inner outline band are plain window colour.
    let before = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    assert_eq!(before.pixel(wx + 80, wy + 60), Some(win_colour));
    assert_eq!(before.pixel(wx + 3, wy + 3), Some(win_colour));

    // Grant a use_window allowance and click inside the window at (80, 60).
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-draw","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    let reply = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-draw","id":"{win_id}","x":80,"y":60}}"#
    ));
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");

    // Person's pointer never moved.
    assert_eq!(
        compositor.with(|state| state.pointer_position_for_tests()),
        human_before,
        "Agent pointer must never move the person's pointer"
    );

    // Drawn Agent pointer appears at (wx + 80, wy + 60) with accent pixels distinct from window and human pointer.
    let during = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    let has_pointer_pixels = (0..20).any(|dy| {
        (0..20).any(|dx| during.pixel(wx + 80 + dx, wy + 60 + dy) == Some(crowbar_compositor::FRAME_FOCUSED))
    });
    assert!(
        has_pointer_pixels,
        "Agent pointer accent pixels must be drawn at the clicked location"
    );

    // Standing outline appears inside the window edge while the outer 2px frame
    // still reflects keyboard focus (here the drawer holds focus after granting
    // the share, so the outer frame remains FRAME_UNFOCUSED).
    assert_eq!(
        during.pixel(wx - 1, wy + 10),
        Some(crowbar_compositor::FRAME_UNFOCUSED),
        "outer frame must remain distinct from the standing use outline when another surface holds focus"
    );
    assert_eq!(
        during.pixel(wx + 3, wy + 3),
        Some(crowbar_compositor::FRAME_FOCUSED),
        "standing use outline inner accent band must be drawn while Agent owns the window"
    );
    // And the person's own pointer still renders at its original location (10, 10).
    assert_ne!(
        during.pixel(10, 10),
        Some(crowbar_compositor::BACKGROUND),
        "person's pointer must remain drawn at its own position"
    );

    // Moving the Agent's pointer to (180, 110) moves the drawn pointer there and clears the old spot.
    let reply2 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-draw","id":"{win_id}","x":180,"y":110}}"#
    ));
    assert!(reply2.contains(r#""reply":"input_done""#), "{reply2}");
    let moved = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    assert_eq!(
        moved.pixel(wx + 84, wy + 66),
        Some(win_colour),
        "old Agent pointer position must be cleared after moving"
    );
    let has_moved_pointer = (0..20).any(|dy| {
        (0..20).any(|dx| moved.pixel(wx + 180 + dx, wy + 110 + dy) == Some(crowbar_compositor::FRAME_FOCUSED))
    });
    assert!(has_moved_pointer, "Agent pointer must appear at the new position");
    assert_eq!(
        compositor.with(|state| state.pointer_position_for_tests()),
        human_before
    );

    // GLES renderer parity (when EGL is available).
    compositor.with(move |state| {
        let Ok(gles) = fulcrum_sys::gles::Gles::surfaceless() else {
            return;
        };
        let mut renderer = crowbar_compositor::render::Renderer::new(gles);
        let output = state.outputs()[0].number;
        let cpu = state.render_output(output).unwrap();
        let gpu = crowbar_compositor::render::render_output_offscreen(state, output, &mut renderer).unwrap();
        assert_eq!((cpu.width, cpu.height), (gpu.width, gpu.height));
        for y in (wy.max(0))..((wy + wh).min(cpu.height)) {
            for x in (wx.max(0))..((wx + ww).min(cpu.width)) {
                let a = cpu.pixel(x, y).unwrap();
                let b = gpu.pixel(x, y).unwrap();
                let close = (0..4).all(|ch| ((a >> (ch * 8)) & 0xff).abs_diff((b >> (ch * 8)) & 0xff) <= 2);
                assert!(close, "CPU/GPU mismatch at ({x},{y}): CPU {a:#010x} vs GPU {b:#010x}");
            }
        }
    });

    // Ending the turn clears both the standing outline and the drawn Agent pointer.
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-draw"}"#), r#"{"reply":"ok"}"#);
    let after_end = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    assert_eq!(
        after_end.pixel(wx + 3, wy + 3),
        Some(win_colour),
        "standing outline must clear on end_turn"
    );
    assert_eq!(
        after_end.pixel(wx + 184, wy + 116),
        Some(win_colour),
        "Agent pointer must clear on end_turn"
    );

    // Revoking a use share while active also clears the standing outline and pointer.
    let reply3 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-draw","id":"{win_id}","x":90,"y":70}}"#
    ));
    assert!(reply3.contains(r#""reply":"input_done""#), "{reply3}");
    let active_again = compositor.with(|state| state.render_output(state.outputs()[0].number).unwrap());
    assert_eq!(
        active_again.pixel(wx + 3, wy + 3),
        Some(crowbar_compositor::FRAME_FOCUSED)
    );
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-draw","kind":"use_window","target":"{win_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let after_revoke = compositor.with(|state| state.render_output(state.outputs()[0].number).unwrap());
    assert_eq!(
        after_revoke.pixel(wx + 3, wy + 3),
        Some(win_colour),
        "standing outline must clear when use share is revoked"
    );
    assert_eq!(
        after_revoke.pixel(wx + 94, wy + 76),
        Some(win_colour),
        "Agent pointer must clear when use share is revoked"
    );

    // Under YOLO mode without any share, the standing outline still appears and clears when YOLO turns off.
    compositor.with(|state| state.set_yolo_mode(true));
    let reply4 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-yolo","id":"{win_id}","x":70,"y":50}}"#
    ));
    assert!(reply4.contains(r#""reply":"input_done""#), "{reply4}");
    let yolo_on = compositor.with(|state| state.render_output(state.outputs()[0].number).unwrap());
    assert_eq!(
        yolo_on.pixel(wx + 3, wy + 3),
        Some(crowbar_compositor::FRAME_FOCUSED),
        "standing outline must show under YOLO mode"
    );
    compositor.with(|state| state.set_yolo_mode(false));
    let yolo_off = compositor.with(|state| state.render_output(state.outputs()[0].number).unwrap());
    assert_eq!(
        yolo_off.pixel(wx + 3, wy + 3),
        Some(win_colour),
        "standing outline must clear when YOLO mode turns off"
    );

    // Captures (both capture_window and capture_display) must exclude the
    // standing use outline and drawn Agent pointer.
    compositor.with(|state| state.set_yolo_mode(true));
    let reply5 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-cap","id":"{win_id}","x":80,"y":60}}"#
    ));
    assert!(reply5.contains(r#""reply":"input_done""#), "{reply5}");
    let cap_win = agent.ask(&format!(
        r#"{{"op":"capture_window","thread":"t-cap","id":"{win_id}"}}"#
    ));
    let cap_png =
        super::agent_socket::decode_base64_for_test(super::agent_socket::extract_json_str(&cap_win, "data_base64"));
    let (cw, _ch, crgba) = super::agent_socket::decode_png_rgba(&cap_png);
    let outline_px = ((3 * cw as usize) + 3) * 4;
    assert_eq!(
        &crgba[outline_px..outline_px + 4],
        &[0x22, 0x33, 0x44, 0xff],
        "capture_window must exclude the standing use outline"
    );
    let ptr_px = ((64 * cw as usize) + 84) * 4;
    assert_eq!(
        &crgba[ptr_px..ptr_px + 4],
        &[0x22, 0x33, 0x44, 0xff],
        "capture_window must exclude the drawn Agent pointer"
    );
    let out_name = compositor.with(|state| state.outputs()[0].name.clone());
    let cap_disp = agent.ask(&format!(
        r#"{{"op":"capture_display","thread":"t-cap","name":"{out_name}"}}"#
    ));
    let disp_png =
        super::agent_socket::decode_base64_for_test(super::agent_socket::extract_json_str(&cap_disp, "data_base64"));
    let (dw, _dh, drgba) = super::agent_socket::decode_png_rgba(&disp_png);
    let d_outline_px = (((wy + 3) as usize * dw as usize) + (wx + 3) as usize) * 4;
    assert_eq!(
        &drgba[d_outline_px..d_outline_px + 4],
        &[0x22, 0x33, 0x44, 0xff],
        "capture_display must exclude the standing use outline"
    );
    let d_ptr_px = (((wy + 64) as usize * dw as usize) + (wx + 84) as usize) * 4;
    assert_eq!(
        &drgba[d_ptr_px..d_ptr_px + 4],
        &[0x22, 0x33, 0x44, 0xff],
        "capture_display must exclude the drawn Agent pointer"
    );
}

#[test]
fn visible_pacing_glides_pointer_paces_typing_and_full_speed_out_of_sight() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("PacedWin", "foot", (400, 300), 0xff20_3040).unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-pace","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // 1. Visible click glides from start to target across multiple motion events over >= 90ms.
    app.take_pointer_events().unwrap();
    let t0 = Instant::now();
    let click1 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-pace","id":"{win_id}","x":340,"y":240}}"#
    ));
    let click_elapsed = t0.elapsed();
    assert!(click1.contains(r#""reply":"input_done""#), "{click1}");
    assert!(
        click_elapsed >= Duration::from_millis(90),
        "visible pointer glide should take >= 90ms, took {click_elapsed:?}"
    );
    app.roundtrip().unwrap();
    let ptr_events = app.take_pointer_events().unwrap();
    let motion_count = ptr_events.iter().filter(|e| e.name == "motion").count();
    assert!(
        motion_count >= 4,
        "visible pointer glide should emit multiple intermediate motion events, got {motion_count}: {ptr_events:?}"
    );

    // 2. Visible typing arrives at a paced typist's rate (~25ms/char for 10 chars => >= 150ms).
    app.take_keys().unwrap();
    let t_type = Instant::now();
    let typed = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-pace","id":"{win_id}","text":"echo hello"}}"#
    ));
    let type_elapsed = t_type.elapsed();
    assert!(typed.contains(r#""reply":"input_done""#), "{typed}");
    assert!(
        type_elapsed >= Duration::from_millis(150),
        "visible typing of 10 chars should be paced (>= 150ms), took {type_elapsed:?}"
    );
    app.roundtrip().unwrap();
    let keys = app.take_keys().unwrap();
    let pressed = keys
        .iter()
        .filter(|k| matches!(k, KeyEvent::Key { pressed: true, .. }))
        .count();
    assert_eq!(pressed, 10, "all 10 typed characters should arrive");

    // 3. Cover the window completely with a fullscreen window (out of sight on the same workspace).
    let mut cover_app = compositor.app();
    let cover_win = cover_app
        .open_toplevel("CoverWin", "viewer", (400, 300), 0xff10_1010)
        .unwrap();
    cover_app
        .request(
            cover_win.toplevel,
            fulcrum_wire::protocol::xdg_shell::xdg_toplevel::Request::SetFullscreen { output: None },
        )
        .unwrap();
    cover_app.roundtrip().unwrap();
    // Acknowledge configure and commit fullscreen buffer so it covers the whole output.
    let (cw, ch) = compositor.with(|state| state.outputs()[0].logical_size());
    cover_app.redraw(&cover_win, (cw, ch), 0xff10_1010).unwrap();
    cover_app.roundtrip().unwrap();

    // Out of sight: click and 12-char typing run at full speed with no pacing delay (< 90ms combined).
    app.take_pointer_events().unwrap();
    app.take_keys().unwrap();
    let t_fast = Instant::now();
    let fast_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-pace","id":"{win_id}","x":40,"y":40}}"#
    ));
    assert!(fast_click.contains(r#""reply":"input_done""#), "{fast_click}");
    let fast_type = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-pace","id":"{win_id}","text":"fast typing!"}}"#
    ));
    let fast_elapsed = t_fast.elapsed();
    assert!(fast_type.contains(r#""reply":"input_done""#), "{fast_type}");
    assert!(
        fast_elapsed < Duration::from_millis(150),
        "out-of-sight click + 12-char type must run at full speed (< 150ms), took {fast_elapsed:?}"
    );
    app.roundtrip().unwrap();
    let fast_keys = app.take_keys().unwrap();
    // 12 chars + Shift for '!' = 13 pressed keys.
    assert!(
        fast_keys
            .iter()
            .filter(|k| matches!(k, KeyEvent::Key { pressed: true, .. }))
            .count()
            >= 12,
        "all out-of-sight characters must be delivered"
    );
}

#[test]
fn wait_for_draw_and_capture_waits_until_paced_input_finishes() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let win = app
        .open_toplevel("PacedWaitWin", "foot", (260, 180), 0xff10_2030)
        .unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    // Send 10 chars (~225ms paced typing) with wait_ms=2000 and capture=true.
    let started = Instant::now();
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-pwait","id":"{win_id}","text":"abcdefghij","wait_ms":2000,"capture":true}}"#
    ));
    // Commit an early frame mid-typing; Fulcrum must NOT treat this as post-input draw!
    std::thread::sleep(Duration::from_millis(50));
    app.redraw(&win, (260, 180), 0xff33_4455).unwrap();

    // Wait until all 10 key presses have arrived at the app, then commit the post-input frame.
    let mut total_pressed = 0usize;
    let deadline = Instant::now() + Duration::from_secs(3);
    while total_pressed < 10 && Instant::now() < deadline {
        app.roundtrip().unwrap();
        total_pressed += app
            .take_keys()
            .unwrap()
            .iter()
            .filter(|k| matches!(k, KeyEvent::Key { pressed: true, .. }))
            .count();
        if total_pressed < 10 {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    assert_eq!(total_pressed, 10, "expected all 10 paced keystrokes");
    let finished_typing_at = started.elapsed();
    assert!(
        finished_typing_at >= Duration::from_millis(150),
        "typing should have been paced before completing: {finished_typing_at:?}"
    );

    // Now draw the window's response after paced typing finished.
    app.redraw(&win, (260, 180), 0xffcc_3322).unwrap();
    let reply = agent.message();
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
    assert!(reply.contains(r#""drawn":true"#), "{reply}");
    assert!(reply.contains(r#""capture":{"kind":"window""#), "{reply}");
    // Decode the embedded capture PNG to prove Fulcrum captured the post-typing
    // redraw (0xffcc_3322) rather than the mid-typing redraw (0xff33_4455).
    let png = super::agent_socket::decode_base64_for_test(super::agent_socket::extract_json_str(&reply, "data_base64"));
    let (cw, ch, rgba) = super::agent_socket::decode_png_rgba(&png);
    let center = (((ch as usize / 2) * cw as usize) + (cw as usize / 2)) * 4;
    assert_eq!(
        &rgba[center..center + 4],
        &[0xcc, 0x33, 0x22, 0xff],
        "capture must show the post-typing redraw (0xffcc_3322), not the mid-typing frame (0xff33_4455)"
    );
}

#[test]
fn paced_agent_drag_supports_wl_data_device_start_drag_without_human_seat() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));
    compositor.pointer(10, 10);
    let human_before = compositor.with(|state| state.pointer_position_for_tests());

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win = app.open_toplevel("DragWin", "files", (320, 220), 0xff22_4466).unwrap();
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    app.take_pointer_events().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    // Start a paced Agent drag across the window.
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-dnd","id":"{win_id}","from_x":40,"from_y":40,"to_x":240,"to_y":160}}"#
    ));

    // Wait for the button press event, then immediately call wl_data_device.start_drag with its serial!
    let mut press_serial = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    while press_serial.is_none() && Instant::now() < deadline {
        app.roundtrip().unwrap();
        for ev in app.take_pointer_events().unwrap() {
            if ev.name == "button"
                && let [
                    fulcrum_wire::Arg::Uint(s),
                    fulcrum_wire::Arg::Uint(_),
                    fulcrum_wire::Arg::Uint(_),
                    fulcrum_wire::Arg::Uint(1),
                ] = ev.args.as_slice()
            {
                press_serial = Some(*s);
            }
        }
        if press_serial.is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let press_serial = press_serial.expect("app must receive Agent drag press serial");

    let src = app.new_id(wl_data_source::NAME);
    app.request(ddm, wl_data_device_manager::Request::CreateDataSource { id: src })
        .unwrap();
    app.request(
        src.0,
        wl_data_source::Request::Offer {
            mime_type: "text/plain".into(),
        },
    )
    .unwrap();
    app.request(
        src.0,
        wl_data_source::Request::SetActions {
            dnd_actions: wl_data_device_manager::dnd_action::COPY,
        },
    )
    .unwrap();
    app.request(
        dd.0,
        wl_data_device::Request::StartDrag {
            source: Some(ObjectId(src.0)),
            origin: ObjectId(win.surface),
            icon: None,
            serial: press_serial,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();

    // Accept the drag offer as soon as wl_data_device.enter arrives.
    let mut entered_offer = None;
    let mut saw_drop = false;
    let mut saw_dnd_performed = false;
    let dnd_deadline = Instant::now() + Duration::from_secs(2);
    while (!saw_drop || !saw_dnd_performed) && Instant::now() < dnd_deadline {
        app.roundtrip().unwrap();
        if entered_offer.is_none()
            && let Some(ev) = app.take_event(dd.0, "enter")
            && let [
                fulcrum_wire::Arg::Uint(enter_serial),
                _,
                _,
                _,
                fulcrum_wire::Arg::Object(Some(offer_id)),
            ] = ev.args.as_slice()
        {
            entered_offer = Some(offer_id.0);
            app.request(
                offer_id.0,
                fulcrum_wire::protocol::wayland::wl_data_offer::Request::Accept {
                    serial: *enter_serial,
                    mime_type: Some("text/plain".into()),
                },
            )
            .unwrap();
            app.request(
                offer_id.0,
                fulcrum_wire::protocol::wayland::wl_data_offer::Request::SetActions {
                    dnd_actions: wl_data_device_manager::dnd_action::COPY,
                    preferred_action: wl_data_device_manager::dnd_action::COPY,
                },
            )
            .unwrap();
            app.roundtrip().unwrap();
        }
        if app.take_event(dd.0, "drop").is_some() {
            saw_drop = true;
        }
        if app.take_event(src.0, "dnd_drop_performed").is_some() {
            saw_dnd_performed = true;
        }
        if !saw_drop || !saw_dnd_performed {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    let reply = agent.message();
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
    assert!(entered_offer.is_some(), "Agent drag must enter wl_data_device target");
    assert!(saw_drop, "Agent drag release must deliver wl_data_device.drop");
    assert!(saw_dnd_performed, "Agent drag source must receive dnd_drop_performed");
    assert_eq!(
        compositor.with(|state| state.pointer_position_for_tests()),
        human_before,
        "Agent DnD drag must never move the person's pointer"
    );
}

#[test]
fn active_uses_reported_to_shell_and_aborted_paced_drag_releases_button() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let _win = app
        .open_toplevel("UseMarkWin", "foot", (360, 240), 0xff22_3344)
        .unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-mark","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // Before any input op, list_shares has no active_uses.
    let before_list = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(!before_list.contains(r#""active_uses""#), "{before_list}");

    // Clicking claims the window -> list_shares and shares_changed report active_uses.
    let click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-mark","id":"{win_id}","x":60,"y":60}}"#
    ));
    assert!(click.contains(r#""reply":"input_done""#), "{click}");
    let during_list = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        during_list.contains(&format!(r#""active_uses":[{{"thread":"t-mark","window":"{win_id}"}}]"#)),
        "expected active_uses in list_shares while Agent uses window: {during_list}"
    );

    // Start a long paced drag, wait for button press, then revoke the share mid-drag!
    // Fulcrum must cancel the drag with not_shared, deliver button release, and clear active_uses.
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-mark","id":"{win_id}","from_x":40,"from_y":40,"to_x":300,"to_y":200}}"#
    ));
    let mut saw_press = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !saw_press && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_press = app
            .take_pointer_events()
            .unwrap()
            .iter()
            .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(1)]));
        if !saw_press {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(saw_press, "expected drag button press before revoke");

    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-mark","kind":"use_window","target":"{win_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let drag_reply = agent.message();
    assert!(
        drag_reply.contains(r#""code":"not_shared""#),
        "revoking share mid-drag must abort with not_shared: {drag_reply}"
    );
    app.roundtrip().unwrap();
    let post_events = app.take_pointer_events().unwrap();
    assert!(
        post_events
            .iter()
            .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(0)])),
        "aborted paced drag must release held pointer button: {post_events:?}"
    );
    let after_revoke = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        !after_revoke.contains(r#""active_uses""#),
        "active_uses must clear when use share is revoked: {after_revoke}"
    );

    // Under YOLO mode, active_uses still reports the window in use and clears when YOLO turns off.
    compositor.with(|state| state.set_yolo_mode(true));
    let yolo_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-yolo-mark","id":"{win_id}","x":80,"y":80}}"#
    ));
    assert!(yolo_click.contains(r#""reply":"input_done""#), "{yolo_click}");
    let yolo_list = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        yolo_list.contains(&format!(
            r#""active_uses":[{{"thread":"t-yolo-mark","window":"{win_id}"}}]"#
        )),
        "expected active_uses under YOLO mode: {yolo_list}"
    );
    compositor.with(|state| state.set_yolo_mode(false));
    let yolo_off_list = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        !yolo_off_list.contains(r#""active_uses""#),
        "active_uses must clear when YOLO turns off: {yolo_off_list}"
    );
}

#[test]
fn review_regressions_mid_glide_drawer_dnd_revoke_order_and_display_move_clear() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win = app.open_toplevel("RegWin", "foot", (400, 300), 0xff22_3344).unwrap();
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();

    let mut shell = setup_drawer(&compositor, &mut shell_control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    let (wx, wy, _, _) = parse_window_rect(&snap, &win_id);

    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-dnd-rev","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // 1. Revoking use share while an Agent wl_data_device.start_drag is active
    //    must cancel the drag cleanly and NOT send a stray wl_pointer.button(RELEASED).
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-dnd-rev","id":"{win_id}","from_x":40,"from_y":40,"to_x":340,"to_y":240}}"#
    ));
    let mut press_serial = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    while press_serial.is_none() && Instant::now() < deadline {
        app.roundtrip().unwrap();
        for ev in app.take_pointer_events().unwrap() {
            if ev.name == "button"
                && let [fulcrum_wire::Arg::Uint(s), _, _, fulcrum_wire::Arg::Uint(1)] = ev.args.as_slice()
            {
                press_serial = Some(*s);
            }
        }
        if press_serial.is_none() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let press_serial = press_serial.expect("expected drag press serial");
    let src = app.new_id(wl_data_source::NAME);
    app.request(ddm, wl_data_device_manager::Request::CreateDataSource { id: src })
        .unwrap();
    app.request(
        src.0,
        wl_data_source::Request::Offer {
            mime_type: "text/plain".into(),
        },
    )
    .unwrap();
    app.request(
        dd.0,
        wl_data_device::Request::StartDrag {
            source: Some(ObjectId(src.0)),
            origin: ObjectId(win.surface),
            icon: None,
            serial: press_serial,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    app.take_pointer_events().unwrap();

    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-dnd-rev","kind":"use_window","target":"{win_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let reply = agent.message();
    assert!(reply.contains(r#""code":"not_shared""#), "{reply}");
    app.roundtrip().unwrap();
    assert!(
        app.take_event(src.0, "cancelled").is_some(),
        "revoking share during active Agent DnD must cancel the data source"
    );
    let stray_release = app
        .take_pointer_events()
        .unwrap()
        .iter()
        .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(0)]));
    assert!(
        !stray_release,
        "revoking share during active Agent DnD must not send a stray wl_pointer.button(RELEASED)"
    );

    // 2. Opening a protected shell overlay over the target point mid-glide must
    //    refuse the delayed click with not_shared instead of clicking through it.
    compositor.with(|state| state.set_yolo_mode(true));
    // Park the Agent's pointer at the top-left corner so the next click at the
    // window/screen center glides across ~222 px (~185 ms).
    let park = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-mid","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park.contains(r#""reply":"input_done""#), "{park}");
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-mid","id":"{win_id}","x":200,"y":150}}"#
    ));
    // Wait until the glide has started emitting motion events instead of a fixed sleep.
    let motion_deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_motion = false;
    while !saw_motion && Instant::now() < motion_deadline {
        app.roundtrip().unwrap();
        saw_motion = app.take_pointer_events().unwrap().iter().any(|e| e.name == "motion");
        if !saw_motion {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_motion, "expected glide motion before opening shield");
    // Open a compact TOP|LEFT overlay covering (wx + 200, wy + 150) mid-glide.
    let _shield = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: "crowbaros-ask",
                size: ((wx + 240) as u32, (wy + 190) as u32),
                anchor: TOP | LEFT,
                exclusive_zone: -1,
                keyboard: NO_KEYBOARD,
            },
            0xff11_1111,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let mid_reply = agent.message();
    assert!(
        mid_reply.contains(r#""code":"not_shared""#),
        "protected shell overlay appearing mid-glide must refuse delayed click: {mid_reply}"
    );
    app.roundtrip().unwrap();
    let clicked_through = app.take_pointer_events().unwrap().iter().any(|e| e.name == "button");
    assert!(
        !clicked_through,
        "delayed click must not fire through a protected overlay that appeared mid-glide"
    );

    // Clear the shield & YOLO mode, then verify use_display ownership clears when
    // the window moves onto an unshared second output.
    drop(shell);
    compositor.with(|state| state.set_yolo_mode(false));
    let _shell2 = setup_drawer(&compositor, &mut shell_control);
    let out1_name = compositor.with(|state| state.outputs()[0].name.clone());
    let (out1_w, out1_h) = compositor.with(|state| state.outputs()[0].logical_size());
    let ext2 = compositor.with(move |state| state.add_output("EXT-2", (out1_w, out1_h), 60_000));
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-disp-move","kind":"use_display","scope":"allowance","target":"{out1_name}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    let click_ok = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp-move","id":"{win_id}","x":50,"y":50}}"#
    ));
    assert!(click_ok.contains(r#""reply":"input_done""#), "{click_ok}");
    let owned_before = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(owned_before.contains(r#""active_uses""#), "{owned_before}");

    // Drag the window with Super+Left onto EXT-2 (outside the shared display).
    let win_before = compositor.with(|state| state.window_rects()[0]);
    let grab_x = win_before.x + 80;
    let grab_y = win_before.y + 80;
    compositor.pointer(grab_x, grab_y);
    compositor.key(125 /* KEY_LEFTMETA */, true);
    compositor.with(|state| state.pointer_button(0x110 /* BTN_LEFT */, true, 1));
    compositor.pointer(grab_x + out1_w, grab_y);
    compositor.with(|state| state.pointer_button(0x110 /* BTN_LEFT */, false, 2));
    compositor.key(125 /* KEY_LEFTMETA */, false);
    let win_after = compositor.with(|state| state.window_rects()[0]);
    assert!(
        win_after.x >= out1_w,
        "window should have moved onto EXT-2: {win_after:?}"
    );
    let owned_after = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        !owned_after.contains(r#""active_uses""#),
        "moving a use_display window off its shared display must clear active_uses: {owned_after}"
    );
    let screen = compositor.with(move |state| state.render_output(ext2).unwrap());
    let local_x = win_after.x - out1_w;
    let local_y = win_after.y;
    assert_eq!(
        screen.pixel(local_x + 2, local_y + 2),
        Some(0xff22_3344),
        "standing outline must clear when window moves off shared display (wx={wx}, wy={wy})"
    );
}

#[test]
fn council_round1_regressions_multiclick_focus_shrink_workspace_lock_and_zorder() {
    use fulcrum_wire::ObjectId;
    use fulcrum_wire::protocol::wayland::{wl_data_device, wl_data_device_manager, wl_data_source};

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win = app
        .open_toplevel("RegressWin", "foot", (400, 300), 0xff22_3344)
        .unwrap();
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let ddm = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        ddm,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    let (wx, wy, _ww, _wh) = parse_window_rect(&snap, &win_id);

    // 1. PacedAction::MultiClick re-enters Agent pointer focus if the person
    //    moves their pointer over the same window between click 1 and click 2.
    let park = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-mc","id":"{win_id}","x":300,"y":200}}"#
    ));
    assert!(park.contains(r#""reply":"input_done""#), "{park}");
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-mc","id":"{win_id}","x":300,"y":200,"count":2}}"#
    ));
    // Wait for click 1's button release, then sweep the human pointer onto a
    // different corner of the same window during the 40ms multi-click interval.
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_first_release = false;
    while !saw_first_release && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_first_release = app
            .take_pointer_events()
            .unwrap()
            .iter()
            .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(0)]));
        if !saw_first_release {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(
        saw_first_release,
        "expected click 1 release before moving human pointer"
    );
    compositor.pointer(wx + 20, wy + 20);
    let mc_reply = agent.message();
    assert!(mc_reply.contains(r#""reply":"input_done""#), "{mc_reply}");
    app.roundtrip().unwrap();
    let after_events = app.take_pointer_events().unwrap();
    let enter_idx = after_events.iter().rposition(|e| {
        e.name == "enter"
            && matches!(
                e.args.as_slice(),
                [_, _, fulcrum_wire::Arg::Fixed(fx), fulcrum_wire::Arg::Fixed(fy)]
                if fx.to_f64().round() as i32 == 300 && fy.to_f64().round() as i32 == 200
            )
    });
    let second_press_idx = after_events
        .iter()
        .rposition(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(1)]));
    assert!(
        enter_idx.is_some() && second_press_idx.is_some() && enter_idx < second_press_idx,
        "click 2 must re-enter Agent pointer at (300,200) before pressing: {after_events:?}"
    );

    // 2. Window shrinking mid-glide must refuse with invalid_request instead of
    //    silently clamping the click onto the new corner.
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-mc"}"#), r#"{"reply":"ok"}"#);
    let park2 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-shrink","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park2.contains(r#""reply":"input_done""#), "{park2}");
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-shrink","id":"{win_id}","x":350,"y":250}}"#
    ));
    let mut saw_motion = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !saw_motion && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_motion = app.take_pointer_events().unwrap().iter().any(|e| e.name == "motion");
        if !saw_motion {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_motion, "expected glide motion before shrinking window");
    app.redraw(&win, (120, 100), 0xff22_3344).unwrap();
    app.roundtrip().unwrap();
    let shrink_reply = agent.message();
    assert!(
        shrink_reply.contains(r#""code":"invalid_request""#),
        "shrinking window mid-glide must refuse out-of-bounds dest, got: {shrink_reply}"
    );
    app.redraw(&win, (400, 300), 0xff22_3344).unwrap();
    app.roundtrip().unwrap();

    // 3. Switching workspace during an active Agent DnD drag cancels the data
    //    source AND releases window ownership (clearing active_uses).
    assert_eq!(
        agent.ask(r#"{"op":"end_turn","thread":"t-shrink"}"#),
        r#"{"reply":"ok"}"#
    );
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-ws","id":"{win_id}","from_x":40,"from_y":40,"to_x":340,"to_y":240}}"#
    ));
    let mut press_serial = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    while press_serial.is_none() && Instant::now() < deadline {
        app.roundtrip().unwrap();
        for ev in app.take_pointer_events().unwrap() {
            if ev.name == "button"
                && let [fulcrum_wire::Arg::Uint(s), _, _, fulcrum_wire::Arg::Uint(1)] = ev.args.as_slice()
            {
                press_serial = Some(*s);
            }
        }
        if press_serial.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let press_serial = press_serial.expect("expected drag press serial");
    let src = app.new_id(wl_data_source::NAME);
    app.request(ddm, wl_data_device_manager::Request::CreateDataSource { id: src })
        .unwrap();
    app.request(
        src.0,
        wl_data_source::Request::Offer {
            mime_type: "text/plain".into(),
        },
    )
    .unwrap();
    app.request(
        dd.0,
        wl_data_device::Request::StartDrag {
            source: Some(ObjectId(src.0)),
            origin: ObjectId(win.surface),
            icon: None,
            serial: press_serial,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    compositor.with(|state| state.show_workspace(2));
    let ws_reply = agent.message();
    assert!(
        ws_reply.contains(r#""reply":"input_done""#),
        "workspace switch during Agent DnD must complete at full speed instead of cancelling: {ws_reply}"
    );
    let shares_after_ws = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        shares_after_ws.contains(r#""active_uses""#),
        "workspace switch must preserve active_uses on hidden window until end_turn: {shares_after_ws}"
    );
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-ws"}"#), r#"{"reply":"ok"}"#);
    compositor.with(|state| state.show_workspace(1));

    // 4. Desktop lock mid-glide aborts cleanly with locked.
    let park3 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-lock","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park3.contains(r#""reply":"input_done""#), "{park3}");
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-lock","id":"{win_id}","x":340,"y":240}}"#
    ));
    let mut saw_motion = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !saw_motion && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_motion = app.take_pointer_events().unwrap().iter().any(|e| e.name == "motion");
        if !saw_motion {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_motion, "expected glide motion before locking");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let lock_reply = agent.message();
    assert!(lock_reply.contains(r#""code":"locked""#), "{lock_reply}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-lock"}"#), r#"{"reply":"ok"}"#);

    // 5. Unfocused window owned by Agent keeps its unfocused outer frame while
    //    showing the inner use outline, and a sibling window partially overlapping
    //    the Agent pointer does not hide the drawn Agent pointer.
    let mut app2 = compositor.app();
    let _win2 = app2
        .open_toplevel("SiblingWin", "viewer", (260, 200), 0xff44_5566)
        .unwrap();
    app2.roundtrip().unwrap();
    // Default +32/+32 cascade places win2 over (wx + 200, wy + 150) without
    // fully covering win (leaving win's top-left corner uncovered).
    let click_overlap = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-z","id":"{win_id}","x":200,"y":150}}"#
    ));
    assert!(click_overlap.contains(r#""reply":"input_done""#), "{click_overlap}");
    let frame = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    // Outer frame of unfocused `win` stays FRAME_UNFOCUSED while inner outline is FRAME_FOCUSED.
    assert_eq!(
        frame.pixel(wx - 1, wy + 10),
        Some(crowbar_compositor::FRAME_UNFOCUSED),
        "unfocused window in use must keep FRAME_UNFOCUSED outer frame"
    );
    assert_eq!(
        frame.pixel(wx + 3, wy + 3),
        Some(crowbar_compositor::FRAME_FOCUSED),
        "unfocused window in use must show standing use outline inside bounds"
    );
    let ptr_visible = (0..20).any(|dy| {
        (0..20).any(|dx| frame.pixel(wx + 200 + dx, wy + 150 + dy) == Some(crowbar_compositor::FRAME_FOCUSED))
    });
    assert!(
        ptr_visible,
        "Agent pointer must remain visible above a partially overlapping sibling window"
    );

    // 6. Window closing mid-glide aborts cleanly with not_found.
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-z"}"#), r#"{"reply":"ok"}"#);
    let park4 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-close","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park4.contains(r#""reply":"input_done""#), "{park4}");
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-close","id":"{win_id}","x":340,"y":240}}"#
    ));
    let mut saw_motion = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !saw_motion && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_motion = app.take_pointer_events().unwrap().iter().any(|e| e.name == "motion");
        if !saw_motion {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_motion, "expected glide motion before closing window");
    drop(app);
    let close_reply = agent.message();
    assert!(close_reply.contains(r#""code":"not_found""#), "{close_reply}");
}

#[test]
fn paced_drag_restores_grabbed_focus_and_fullscreen_use_keeps_focus_frame() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    // One client opens two windows: only the first is shared for use.
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win_shared = app
        .open_toplevel("SharedDrag", "editor", (300, 220), 0xff22_3344)
        .unwrap();
    let win_other = app
        .open_toplevel("UnsharedSibling", "editor", (300, 220), 0xff33_4455)
        .unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    // Find both window IDs from snapshot.
    let shared_id = snap
        .split(r#""id":""#)
        .skip(1)
        .find_map(|part| {
            let id = part.split('"').next()?;
            part.contains("SharedDrag").then(|| id.to_string())
        })
        .expect("SharedDrag id");
    let other_id = snap
        .split(r#""id":""#)
        .skip(1)
        .find_map(|part| {
            let id = part.split('"').next()?;
            part.contains("UnsharedSibling").then(|| id.to_string())
        })
        .expect("UnsharedSibling id");
    let (ox, oy, ow, oh) = parse_window_rect(&snap, &other_id);

    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-grab","kind":"use_window","scope":"allowance","target":"{shared_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // 1. Start a paced non-DnD drag on win_shared, then sweep the person's
    //    pointer onto win_other (same client) mid-drag. Fulcrum must re-enter
    //    win_shared before sending subsequent motion and the button release.
    app.take_pointer_events().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-grab","id":"{shared_id}","from_x":20,"from_y":20,"to_x":240,"to_y":160}}"#
    ));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_press = false;
    while !saw_press && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_press = app
            .take_pointer_events()
            .unwrap()
            .iter()
            .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(1)]));
        if !saw_press {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_press, "expected drag button press on win_shared");
    // Move the person's pointer onto the uncovered bottom-right region of win_other.
    compositor.pointer(ox + ow - 15, oy + oh - 15);
    let drag_reply = agent.message();
    assert!(drag_reply.contains(r#""reply":"input_done""#), "{drag_reply}");
    app.roundtrip().unwrap();
    let events = app.take_pointer_events().unwrap();
    let last_enter_surface = events.iter().rev().find_map(|e| {
        if e.name == "enter"
            && let [_, fulcrum_wire::Arg::Object(Some(obj)), _, _] = e.args.as_slice()
        {
            Some(obj.0)
        } else {
            None
        }
    });
    let saw_release = events
        .iter()
        .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(0)]));
    assert!(saw_release, "expected drag button release: {events:?}");
    assert_eq!(
        last_enter_surface,
        Some(win_shared.surface),
        "non-DnD paced drag must restore wire focus onto win_shared before release, never leaving it on win_other ({}): {events:?}",
        win_other.surface
    );

    // 2. Fullscreen window owned by Agent keeps its outer 2px keyboard-focus
    //    frame (FRAME_UNFOCUSED when drawer holds focus) alongside the inner
    //    standing double-rail use outline.
    app.request(
        win_shared.toplevel,
        fulcrum_wire::protocol::xdg_shell::xdg_toplevel::Request::SetFullscreen { output: None },
    )
    .unwrap();
    let (cw, ch) = compositor.with(|state| state.outputs()[0].logical_size());
    app.redraw(&win_shared, (cw, ch), 0xff22_3344).unwrap();
    app.roundtrip().unwrap();
    // Give keyboard focus back to the drawer so the fullscreen window is unfocused.
    human_press_on_agent(&compositor);
    let frame = compositor.with(|state| state.render_output(state.outputs()[0].number).unwrap());
    assert_eq!(
        frame.pixel(0, 10),
        Some(crowbar_compositor::FRAME_UNFOCUSED),
        "unfocused fullscreen window in use must keep FRAME_UNFOCUSED on its outer 2px frame"
    );
    assert_eq!(
        frame.pixel(crowbar_compositor::FRAME_WIDTH + 3, crowbar_compositor::FRAME_WIDTH + 3),
        Some(crowbar_compositor::FRAME_FOCUSED),
        "fullscreen window in use must still draw the standing double-rail use outline inside the focus frame"
    );
}

#[test]
fn human_key_or_click_stops_paced_input_holds_same_process_and_focus_alone_does_not() {
    assert_eq!(crowbar_compositor::HUMAN_HOLD_DURATION, Duration::from_secs(2));

    let compositor = Compositor::start();
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(250)));
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.listen_to_pointer().unwrap();
    let _main_win = app.open_toplevel("MainTerm", "foot", (360, 240), 0xff20_4080).unwrap();
    let _sibling_win = app
        .open_toplevel("SiblingTerm", "foot", (360, 240), 0xff30_5090)
        .unwrap();

    let mut other_app = compositor.app();
    other_app.listen_to_keyboard().unwrap();
    other_app.listen_to_pointer().unwrap();
    let _other_win = other_app
        .open_toplevel("OtherApp", "editor", (300, 200), 0xff40_6020)
        .unwrap();

    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();
    other_app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let find_id = |title: &str| {
        snap.split(r#""id":""#)
            .skip(1)
            .find_map(|part| {
                let id = part.split('"').next()?;
                part.contains(title).then(|| id.to_string())
            })
            .unwrap_or_else(|| panic!("missing window {title} in {snap}"))
    };
    let main_id = find_id("MainTerm");
    let sibling_id = find_id("SiblingTerm");
    let other_id = find_id("OtherApp");

    // Grant use allowances on MainTerm (t-1) and OtherApp (t-2).
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{main_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-2","kind":"use_window","scope":"allowance","target":"{other_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // 1. Focusing MainTerm merely to watch (and hovering the pointer over it without clicking)
    //    must NOT hold the Agent.
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{main_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let (mx, my, _, _) = parse_window_rect(&snap, &main_id);
    compositor.pointer(mx + 40, my + 40);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    let focus_ok = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"a"}}"#
    ));
    assert!(
        focus_ok.contains(r#""reply":"input_done""#),
        "focusing without keys/buttons must not hold Agent: {focus_ok}"
    );

    // Tapping Super alone on a focused window must NOT trigger a window hold.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 125, true, 10);
        state.handle_key_from(InputSource::Human, 125, false, 11);
    });
    let super_ok = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"b"}}"#
    ));
    assert!(
        super_ok.contains(r#""reply":"input_done""#),
        "tapping Super alone must not hold Agent: {super_ok}"
    );

    // An orphan key-up or button-up on a newly focused window (e.g. releasing Escape
    // after dismissing the Agent drawer or launcher) must NOT start a window hold.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 1, false, 12);
        state.pointer_button_from(InputSource::Human, 272, false, 13);
    });
    let release_ok = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"c"}}"#
    ));
    assert!(
        release_ok.contains(r#""reply":"input_done""#),
        "orphan key/button release without press must not hold Agent: {release_ok}"
    );

    // 2. Pressing a key as the person in MainTerm while paced typing is in flight
    //    stops it immediately with `stepped_in`, refuses subsequent ops (never queuing),
    //    leaves unrelated OtherApp unaffected, and lets captures through so the Agent can look again.
    app.take_keys().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{main_id}","text":"abcdefghijklmnopqrstuvwxyz"}}"#
    ));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_any_key = false;
    while !saw_any_key && Instant::now() < deadline {
        app.roundtrip().unwrap();
        saw_any_key = app
            .take_keys()
            .unwrap()
            .iter()
            .any(|k| matches!(k, KeyEvent::Key { pressed: true, .. }));
        if !saw_any_key {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_any_key, "expected paced typing to start delivering keys");

    // Person presses 'x' (evdev 45) in MainTerm.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 45, true, 20);
        state.handle_key_from(InputSource::Human, 45, false, 21);
    });
    let aborted = agent.message();
    assert!(
        aborted.contains(r#""reply":"error""#) && aborted.contains(r#""code":"stepped_in""#),
        "in-flight paced typing must abort immediately with stepped_in: {aborted}"
    );

    // Held input is refused immediately (never queued).
    let held = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"c"}}"#
    ));
    assert!(
        held.contains(r#""reply":"error""#) && held.contains(r#""code":"stepped_in""#),
        "Agent input during quiet period must be refused with stepped_in: {held}"
    );

    // Waiting for the window to draw is looking, not input, so it is not held.
    let waited = agent.ask(&format!(
        r#"{{"op":"input_wait","thread":"t-1","id":"{main_id}","wait_ms":0}}"#
    ));
    assert!(
        waited.contains(r#""reply":"input_done""#),
        "input_wait must remain allowed during human hold: {waited}"
    );

    // Read-only capture still works during hold so the Agent can look again.
    let cap = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-1","id":"{main_id}"}}"#));
    assert!(
        cap.contains(r#""reply":"capture""#),
        "capture_window must remain allowed during human hold: {cap}"
    );

    // Unrelated app process (OtherApp) is NOT held.
    let other_ok = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{other_id}","key":"d"}}"#
    ));
    assert!(
        other_ok.contains(r#""reply":"input_done""#),
        "human hold in MainTerm must not affect unrelated OtherApp: {other_ok}"
    );

    // Once the quiet period elapses, Agent input in MainTerm resumes cleanly.
    std::thread::sleep(Duration::from_millis(300));
    let resumed = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"e"}}"#
    ));
    assert!(
        resumed.contains(r#""reply":"input_done""#),
        "Agent input must resume after quiet period elapses: {resumed}"
    );

    // 3. Clicking a button as the person in SiblingTerm (another window of the same app process)
    //    also holds Agent input in MainTerm.
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{sibling_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let snap2 = agent.ask(r#"{"op":"snapshot"}"#);
    let (sx, sy, _, _) = parse_window_rect(&snap2, &sibling_id);
    compositor.pointer(sx + 50, sy + 50);
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, 0x110, true, 30);
        state.pointer_button_from(InputSource::Human, 0x110, false, 31);
    });
    let held_by_sibling = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"f"}}"#
    ));
    assert!(
        held_by_sibling.contains(r#""reply":"error""#) && held_by_sibling.contains(r#""code":"stepped_in""#),
        "human click in sibling window of same process must hold Agent input: {held_by_sibling}"
    );

    std::thread::sleep(Duration::from_millis(300));
    let resumed_again = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"g"}}"#
    ));
    assert!(
        resumed_again.contains(r#""reply":"input_done""#),
        "Agent input must resume after sibling quiet period elapses: {resumed_again}"
    );
}

#[test]
fn super_escape_and_shell_stop_agent_refuse_every_thread_preserve_shares_and_resume() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app_a = compositor.app();
    app_a.listen_to_keyboard().unwrap();
    app_a.listen_to_pointer().unwrap();
    let _win_a = app_a.open_toplevel("WindowA", "foot", (360, 240), 0xff22_4466).unwrap();

    let mut app_b = compositor.app();
    app_b.listen_to_keyboard().unwrap();
    app_b.listen_to_pointer().unwrap();
    let _win_b = app_b
        .open_toplevel("WindowB", "editor", (360, 240), 0xff44_6622)
        .unwrap();

    let _shell = setup_drawer(&compositor, &mut shell_control);
    app_a.roundtrip().unwrap();
    app_b.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let find_id = |title: &str| {
        snap.split(r#""id":""#)
            .skip(1)
            .find_map(|part| {
                let id = part.split('"').next()?;
                part.contains(title).then(|| id.to_string())
            })
            .unwrap_or_else(|| panic!("missing window {title} in {snap}"))
    };
    let win_a_id = find_id("WindowA");
    let win_b_id = find_id("WindowB");

    // Grant use allowances on WindowA (t-1) and WindowB (t-2).
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{win_a_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-2","kind":"use_window","scope":"allowance","target":"{win_b_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // 1. Start paced typing on WindowA, then press Super+Escape (KEY_LEFTMETA=125, KEY_ESC=1).
    app_a.take_keys().unwrap();
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_a_id}","text":"abcdefghijklmnopqrstuvwxyz"}}"#
    ));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut started = false;
    while !started && Instant::now() < deadline {
        app_a.roundtrip().unwrap();
        started = app_a
            .take_keys()
            .unwrap()
            .iter()
            .any(|k| matches!(k, KeyEvent::Key { pressed: true, .. }));
        if !started {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(started, "expected paced typing on WindowA to begin");

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 125, true, 50);
        state.handle_key_from(InputSource::Human, 1, true, 51);
        state.handle_key_from(InputSource::Human, 1, false, 52);
        state.handle_key_from(InputSource::Human, 125, false, 53);
    });

    let aborted = agent.message();
    assert!(
        aborted.contains(r#""reply":"error""#) && aborted.contains(r#""code":"stopped""#),
        "Super+Escape must abort in-flight paced input with stopped: {aborted}"
    );

    // Shell control receives `stop_agent` event and `list_shares` keeps both allowances intact.
    shell_control.send(r#"{"op":"list_shares"}"#);
    let mut saw_stop_event = false;
    let mut saw_stopped_shares = false;
    let listed = loop {
        let msg = shell_control.message();
        if msg == r#"{"event":"stop_agent"}"# {
            saw_stop_event = true;
        }
        if msg.contains(r#""event":"shares_changed""#) && msg.contains(r#""stopped":true"#) {
            saw_stopped_shares = true;
        }
        if msg.starts_with(r#"{"reply":"#) {
            break msg;
        }
    };
    assert!(saw_stop_event, "Super+Escape must emit stop_agent event to shell");
    assert!(
        saw_stopped_shares,
        "Super+Escape must broadcast shares_changed with stopped:true"
    );
    assert!(
        listed.contains(&win_a_id) && listed.contains(&win_b_id) && listed.contains(r#""stopped":true"#),
        "global stop must preserve active allowances and report stopped:true: {listed}"
    );
    assert!(
        !listed.contains(r#""active_uses""#),
        "global stop must release active window ownership: {listed}"
    );

    // Every thread across every window is refused while stopped.
    let ref_a = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_a_id}","key":"a"}}"#
    ));
    let ref_b = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_b_id}","key":"b"}}"#
    ));
    assert!(ref_a.contains(r#""code":"stopped""#), "{ref_a}");
    assert!(ref_b.contains(r#""code":"stopped""#), "{ref_b}");

    // The Agent socket cannot clear a human global stop.
    let agent_resume = agent.ask(r#"{"op":"resume_agent"}"#);
    assert!(
        agent_resume.contains(r#""reply":"error""#),
        "Agent socket must never be able to clear global stop: {agent_resume}"
    );

    // Shell's `resume_agent` clears the stop so the next message carries on without re-sharing.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let ok_a = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_a_id}","key":"a"}}"#
    ));
    let ok_b = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_b_id}","key":"b"}}"#
    ));
    assert!(ok_a.contains(r#""reply":"input_done""#), "{ok_a}");
    assert!(ok_b.contains(r#""reply":"input_done""#), "{ok_b}");

    // 2. Shell control `stop_agent` (mark stop button) halts all threads and preserves shares too.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let ref_a2 = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_a_id}","key":"c"}}"#
    ));
    let ref_b2 = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_b_id}","key":"d"}}"#
    ));
    assert!(ref_a2.contains(r#""code":"stopped""#), "{ref_a2}");
    assert!(ref_b2.contains(r#""code":"stopped""#), "{ref_b2}");

    let listed2 = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        listed2.contains(&win_a_id) && listed2.contains(&win_b_id) && listed2.contains(r#""stopped":true"#),
        "shell stop_agent must preserve allowances: {listed2}"
    );

    // Nothing gives the hands back while the desktop is locked.
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked_resume = ask_reply(&mut shell_control, r#"{"op":"resume_agent"}"#);
    assert!(
        locked_resume.contains(r#""reply":"error""#),
        "resume_agent must be refused while locked: {locked_resume}"
    );
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert!(
        ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#).contains(r#""stopped":true"#),
        "a refused resume must leave the stop in place"
    );

    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let ok_after = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_b_id}","key":"e"}}"#
    ));
    assert!(ok_after.contains(r#""reply":"input_done""#), "{ok_after}");

    // 3. A stop outlives Lever's connection: a new Agent connection is still
    //    refused until the shell resumes for the person's next message.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    drop(agent);
    let mut agent = agent_connect(&compositor);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let listed = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
        if !listed.contains(&win_b_id) {
            assert!(
                listed.contains(r#""stopped":true"#),
                "the stop must survive Lever's disconnect: {listed}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the old Agent connection's shares never cleared: {listed}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let after_reconnect = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_b_id}","key":"f"}}"#
    ));
    assert!(
        after_reconnect.contains(r#""code":"stopped""#),
        "a reconnected Agent must still be stopped: {after_reconnect}"
    );
}

#[test]
fn agent_can_read_its_own_isolated_clipboard_and_selection_without_seeing_persons() {
    use fulcrum_wire::protocol::{
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_source_v1,
        },
        wayland::{wl_data_device, wl_data_device_manager, wl_data_source, wl_seat},
    };
    use std::io::Write;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut person_app = compositor.app();
    person_app.listen_to_keyboard().unwrap();
    let _person_win = person_app
        .open_toplevel("PersonApp", "editor", (360, 240), 0xff20_4080)
        .unwrap();
    let p_seat = person_app.bind(wl_seat::NAME, 7).unwrap();
    let p_ddm = person_app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let p_dd = person_app.new_id(wl_data_device::NAME);
    person_app
        .request(
            p_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: p_dd,
                seat: ObjectId(p_seat),
            },
        )
        .unwrap();
    let p_src = person_app.new_id(wl_data_source::NAME);
    person_app
        .request(p_ddm, wl_data_device_manager::Request::CreateDataSource { id: p_src })
        .unwrap();
    person_app
        .request(
            p_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    person_app
        .request(
            p_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(p_src.0)),
                serial: 1,
            },
        )
        .unwrap();
    person_app.roundtrip().unwrap();

    // Second app shared for use with thread t-1.
    let mut shared_app = compositor.app();
    shared_app.listen_to_keyboard().unwrap();
    shared_app.listen_to_pointer().unwrap();
    let _shared_win = shared_app
        .open_toplevel("SharedTerm", "foot", (400, 260), 0xff30_5070)
        .unwrap();
    let s_seat = shared_app.bind(wl_seat::NAME, 7).unwrap();
    let s_ddm = shared_app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let s_dd = shared_app.new_id(wl_data_device::NAME);
    shared_app
        .request(
            s_ddm,
            wl_data_device_manager::Request::GetDataDevice {
                id: s_dd,
                seat: ObjectId(s_seat),
            },
        )
        .unwrap();
    let s_pm = shared_app
        .bind(zwp_primary_selection_device_manager_v1::NAME, 1)
        .unwrap();
    let s_pd = shared_app.new_id(zwp_primary_selection_device_v1::NAME);
    shared_app
        .request(
            s_pm,
            zwp_primary_selection_device_manager_v1::Request::GetDevice {
                id: s_pd,
                seat: ObjectId(s_seat),
            },
        )
        .unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    shared_app.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let shared_id = snap
        .split(r#""id":""#)
        .skip(1)
        .find_map(|part| {
            let id = part.split('"').next()?;
            part.contains("SharedTerm").then(|| id.to_string())
        })
        .expect("SharedTerm window id");

    // Grant ONLY use_window on SharedTerm to t-1 (NO Clipboard Share granted).
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{shared_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    // Agent presses Ctrl+Shift+C in SharedTerm; capture the Agent keyboard serial.
    let copy_key = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{shared_id}","key":"Ctrl+Shift+c"}}"#
    ));
    assert!(copy_key.contains(r#""reply":"input_done""#), "{copy_key}");
    shared_app.roundtrip().unwrap();
    let agent_serial = shared_app
        .events
        .iter()
        .rev()
        .find_map(|ev| match (ev.interface, ev.name, ev.args.as_slice()) {
            ("wl_keyboard", "key", [fulcrum_wire::Arg::Uint(serial), _, _, _]) => Some(*serial),
            _ => None,
        })
        .expect("Agent keyboard serial on SharedTerm");

    // SharedTerm sets both its clipboard and primary selection using the Agent serial.
    let a_src = shared_app.new_id(wl_data_source::NAME);
    shared_app
        .request(s_ddm, wl_data_device_manager::Request::CreateDataSource { id: a_src })
        .unwrap();
    shared_app
        .request(
            a_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    shared_app
        .request(
            s_dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(a_src.0)),
                serial: agent_serial,
            },
        )
        .unwrap();
    let a_psrc = shared_app.new_id(zwp_primary_selection_source_v1::NAME);
    shared_app
        .request(
            s_pm,
            zwp_primary_selection_device_manager_v1::Request::CreateSource { id: a_psrc },
        )
        .unwrap();
    shared_app
        .request(
            a_psrc.0,
            zwp_primary_selection_source_v1::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    shared_app
        .request(
            s_pd.0,
            zwp_primary_selection_device_v1::Request::SetSelection {
                source: Some(ObjectId(a_psrc.0)),
                serial: agent_serial,
            },
        )
        .unwrap();
    shared_app.roundtrip().unwrap();

    // 1. Default read_clipboard (person's clipboard) is STILL refused without Clipboard Share.
    let person_refused = agent.ask(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    assert!(
        person_refused.contains(r#""code":"not_shared""#),
        "person clipboard must still require Clipboard Share: {person_refused}"
    );

    // 2. read_clipboard with source="agent" reads t-1's own isolated clipboard without Clipboard Share,
    //    and the person revoking t-1's clipboard share while that read waits leaves it running.
    agent.send(r#"{"op":"read_clipboard","thread":"t-1","source":"agent"}"#);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"revoke_share","thread":"t-1","kind":"clipboard"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let read_clip_handle = std::thread::spawn(move || {
        // Wait for wl_data_source.send on shared_app and serve "AGENT_COPIED_TEXT".
        shared_app
            .wait_until(|c| c.events.iter().any(|e| e.object == a_src.0 && e.name == "send"))
            .unwrap();
        {
            let ev = shared_app.take_event(a_src.0, "send").unwrap();
            if let [_, fulcrum_wire::Arg::Fd(fd)] = ev.args.as_slice() {
                let mut file = std::fs::File::from(fd.try_clone().unwrap());
                file.write_all(b"AGENT_COPIED_TEXT").unwrap();
            }
        }
        // Then wait for primary selection send and serve "AGENT_SELECTED_TEXT".
        shared_app
            .wait_until(|c| c.events.iter().any(|e| e.object == a_psrc.0 && e.name == "send"))
            .unwrap();
        {
            let pev = shared_app.take_event(a_psrc.0, "send").unwrap();
            if let [_, fulcrum_wire::Arg::Fd(fd)] = pev.args.as_slice() {
                let mut file = std::fs::File::from(fd.try_clone().unwrap());
                file.write_all(b"AGENT_SELECTED_TEXT").unwrap();
            }
        }
        shared_app
    });

    let agent_clip = loop {
        let msg = agent.message();
        if msg.starts_with(r#"{"reply":"#) {
            break msg;
        }
    };
    assert!(
        agent_clip.contains("AGENT_COPIED_TEXT"),
        "source=agent must read t-1's isolated clipboard: {agent_clip}"
    );
    let agent_sel = agent.ask(r#"{"op":"read_selection","thread":"t-1","source":"agent"}"#);
    assert!(
        agent_sel.contains("AGENT_SELECTED_TEXT"),
        "source=agent must read t-1's isolated primary selection: {agent_sel}"
    );
    let _shared_app = read_clip_handle.join().unwrap();

    // 3. Another thread t-2 sees an empty Agent clipboard (strict per-thread isolation)
    //    and never sees the person's clipboard.
    let other_clip = agent.ask(r#"{"op":"read_clipboard","thread":"t-2","source":"agent"}"#);
    assert!(
        other_clip.contains(r#""empty":true"#),
        "t-2 must not see t-1's or person's clipboard: {other_clip}"
    );

    // 4. Invalid source value is rejected cleanly, and lock still blocks source="agent".
    let bad_source = agent.ask(r#"{"op":"read_clipboard","thread":"t-1","source":"bogus"}"#);
    assert!(bad_source.contains(r#""code":"invalid_request""#), "{bad_source}");

    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked_clip = agent.ask(r#"{"op":"read_clipboard","thread":"t-1","source":"agent"}"#);
    assert!(
        locked_clip.contains(r#""code":"locked""#),
        "locked desktop must refuse source=agent clipboard reads: {locked_clip}"
    );
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
}

#[test]
fn a_release_holds_only_where_its_press_went_however_long_it_was_held() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(100)));
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("Term", "foot", (360, 240), 0xff20_4080).unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let id = first_window_id(&snap);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        ask_reply(&mut shell_control, &format!(r#"{{"op":"focus_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );

    // The person types in the window, then nothing reaches it until the hold
    // has expired, with no Agent op looking in between.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 45, true, 10);
        state.handle_key_from(InputSource::Human, 45, false, 11);
    });
    std::thread::sleep(Duration::from_millis(200));

    // Releasing a key pressed elsewhere (Escape that closed the drawer) must
    // not bring the expired hold back.
    compositor.with(|state| state.handle_key_from(InputSource::Human, 1, false, 12));
    let reply = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"a"}}"#));
    assert!(
        reply.contains(r#""reply":"input_done""#),
        "a release after the hold expired must not hold the Agent again: {reply}"
    );

    // A key held down since it was pressed in the Agent's drawer does not hold
    // the window that has the keyboard now.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, true, 13));
    assert_eq!(
        ask_reply(&mut shell_control, &format!(r#"{{"op":"focus_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let held_elsewhere = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"d"}}"#));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, false, 14));
    assert!(
        held_elsewhere.contains(r#""reply":"input_done""#),
        "a key pressed in the drawer must not hold the window focused after it: {held_elsewhere}"
    );

    // A key the person holds down longer than the quiet period, with no Agent
    // op looking meanwhile, still holds the Agent for a quiet period after it
    // is let go.
    compositor.with(|state| state.handle_key_from(InputSource::Human, 14, true, 20));
    std::thread::sleep(Duration::from_millis(200));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 14, false, 21));
    let after_long_press = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"b"}}"#));
    assert!(
        after_long_press.contains(r#""code":"stepped_in""#),
        "letting go of a long press must start the quiet period again: {after_long_press}"
    );
    std::thread::sleep(Duration::from_millis(200));
    let quiet = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"c"}}"#));
    assert!(
        quiet.contains(r#""reply":"input_done""#),
        "input resumes once the quiet period after the release has passed: {quiet}"
    );
}

#[test]
fn a_drop_into_a_window_holds_the_agent_there() {
    use crate::data_device::{accept_drag, pair, release_drag_button};
    use fulcrum_wire::protocol::wayland::wl_data_device_manager::dnd_action;

    let compositor = Compositor::start();
    let mut pair = pair(&compositor);
    pair.paster.listen_to_pointer().unwrap();
    pair.paster.roundtrip().unwrap();

    // The person drags from the copier's window and drops on the paster's.
    pair.start_drag(&compositor, dnd_action::COPY, None);
    let (serial, offer) = pair.drag_to_paster(&compositor);
    accept_drag(&mut pair.paster, serial, offer);
    release_drag_button(&compositor);
    pair.paster.roundtrip().unwrap();

    // The paster's window is then shared for use. The drop still holds it.
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let _shell = setup_drawer(&compositor, &mut shell_control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let paster_id = snap
        .split(r#""id":""#)
        .skip(1)
        .find_map(|part| {
            part.contains("test.paster")
                .then(|| part.split('"').next().unwrap().to_string())
        })
        .unwrap_or_else(|| panic!("missing the paster's window in {snap}"));
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{paster_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    let reply = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{paster_id}","key":"a"}}"#
    ));
    assert!(
        reply.contains(r#""reply":"error""#) && reply.contains(r#""code":"stepped_in""#),
        "a drop into a window must hold the Agent there: {reply}"
    );
}

#[test]
fn two_connections_from_one_process_share_a_hold() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_human_hold_duration(Duration::from_secs(1)));
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    // Two connections from one app process, and one from another.
    let mut first = compositor.app();
    first.listen_to_keyboard().unwrap();
    let _first_win = first.open_toplevel("ProcA-1", "foot", (300, 200), 0xff20_4080).unwrap();
    let mut second = compositor.app();
    second.listen_to_keyboard().unwrap();
    let _second_win = second
        .open_toplevel("ProcA-2", "foot", (300, 200), 0xff30_5090)
        .unwrap();
    let mut other = compositor.app();
    other.listen_to_keyboard().unwrap();
    let _other_win = other.open_toplevel("ProcB", "editor", (300, 200), 0xff40_6020).unwrap();
    compositor.with(|state| {
        state.set_peer_pid_of_window("ProcA-1", 424_242);
        state.set_peer_pid_of_window("ProcA-2", 424_242);
        state.set_peer_pid_of_window("ProcB", 434_343);
    });
    let _shell = setup_drawer(&compositor, &mut shell_control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let find_id = |title: &str| {
        snap.split(r#""id":""#)
            .skip(1)
            .find_map(|part| {
                part.contains(title)
                    .then(|| part.split('"').next().unwrap().to_string())
            })
            .unwrap_or_else(|| panic!("missing window {title} in {snap}"))
    };
    let (first_id, second_id, other_id) = (find_id("ProcA-1"), find_id("ProcA-2"), find_id("ProcB"));
    for (thread, id) in [("t-1", &second_id), ("t-2", &other_id)] {
        human_press_on_agent(&compositor);
        assert_eq!(
            ask_reply(
                &mut shell_control,
                &format!(
                    r#"{{"op":"grant_share","thread":"{thread}","kind":"use_window","scope":"allowance","target":"{id}"}}"#
                ),
            ),
            r#"{"reply":"ok"}"#
        );
    }

    // The person types in the first connection's window.
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{first_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 45, true, 10);
        state.handle_key_from(InputSource::Human, 45, false, 11);
    });
    let held = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{second_id}","key":"a"}}"#
    ));
    assert!(
        held.contains(r#""code":"stepped_in""#),
        "a key in one connection's window must hold the same process's other connection: {held}"
    );
    let free = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{other_id}","key":"b"}}"#
    ));
    assert!(
        free.contains(r#""reply":"input_done""#),
        "another process must not be held: {free}"
    );

    // The connection the person typed in goes away; the process still has
    // the other one, so its hold stays.
    drop(first);
    let deadline = Instant::now() + Duration::from_secs(1);
    while agent.ask(r#"{"op":"snapshot"}"#).contains("ProcA-1") {
        assert!(Instant::now() < deadline, "the first connection's window never closed");
        std::thread::sleep(Duration::from_millis(10));
    }
    let still_held = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{second_id}","key":"c"}}"#
    ));
    assert!(
        still_held.contains(r#""code":"stepped_in""#),
        "the hold must outlive one of the process's connections: {still_held}"
    );
}

#[test]
fn moving_a_window_holds_the_agent_only_for_the_press_that_began_it() {
    use fulcrum_wire::protocol::{wayland::wl_seat, xdg_shell::xdg_toplevel};

    let compositor = Compositor::start();
    compositor.with(|state| state.set_human_hold_duration(Duration::from_millis(150)));
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.listen_to_keyboard().unwrap();
    let win = app.open_toplevel("Movable", "foot", (300, 200), 0xff20_4080).unwrap();
    let seat = app.bind(wl_seat::NAME, 7).unwrap();
    let _shell = setup_drawer(&compositor, &mut shell_control);
    app.roundtrip().unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let id = first_window_id(&snap);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // The person presses on the window, and the app asks to be moved.
    let (x, y, _, _) = parse_window_rect(&snap, &id);
    compositor.pointer(x + 20, y + 20);
    compositor.with(|state| state.pointer_button_from(InputSource::Human, 0x110, true, 1));
    app.request(
        win.toplevel,
        xdg_toplevel::Request::Move {
            seat: ObjectId(seat),
            serial: 0,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();

    // Moving the window is not working in it: once the press's own quiet
    // period has passed, the Agent may go on while the move goes on.
    std::thread::sleep(Duration::from_millis(250));
    let during_move = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"a"}}"#));
    assert!(
        during_move.contains(r#""reply":"input_done""#),
        "a move must not hold the Agent for its whole length: {during_move}"
    );

    // Letting go ends the move and holds nothing, and leaves no stale press behind.
    compositor.pointer(x + 60, y + 60);
    compositor.with(|state| state.pointer_button_from(InputSource::Human, 0x110, false, 2));
    let after_move = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"b"}}"#));
    assert!(
        after_move.contains(r#""reply":"input_done""#),
        "letting go of a move must not hold the Agent: {after_move}"
    );

    // Super with the left button moves the window too. The press that begins
    // that move holds the Agent there, as the app's own move did.
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let (x, y, _, _) = parse_window_rect(&snap, &id);
    compositor.pointer(x + 20, y + 20);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 125, true, 3);
        state.pointer_button_from(InputSource::Human, 0x110, true, 4);
    });
    let super_press = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"c"}}"#));
    assert!(
        super_press.contains(r#""code":"stepped_in""#),
        "the press that begins a Super move must hold the Agent: {super_press}"
    );
    std::thread::sleep(Duration::from_millis(250));
    let during_super_move = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"d"}}"#));
    assert!(
        during_super_move.contains(r#""reply":"input_done""#),
        "a Super move must not hold the Agent for its whole length: {during_super_move}"
    );
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, 0x110, false, 5);
        state.handle_key_from(InputSource::Human, 125, false, 6);
    });
}

#[test]
fn hidden_workspace_capture_and_input_progress_frames_at_full_speed_and_resume_visible_pacing() {
    use fulcrum_wire::protocol::wayland::wl_output;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.listen_to_keyboard().unwrap();
    app.bind(wl_output::NAME, 4).unwrap();
    let win = app.open_toplevel("SharedWin", "foot", (400, 260), 0xff10_3060).unwrap();

    let mut idle_app = compositor.app();
    idle_app.bind(wl_output::NAME, 4).unwrap();
    let idle_win = idle_app
        .open_toplevel("IdleWin", "idle", (220, 140), 0xff30_3030)
        .unwrap();

    let _shell = setup_drawer(&compositor, &mut shell_control);

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    // Grant both a use_window allowance (t-1) and a read-only window allowance (t-ro).
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-ro","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // Drain initial enter events before switching away from workspace 1.
    app.roundtrip().unwrap();
    idle_app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "enter");
    let _ = idle_app.take_event(idle_win.surface, "enter");

    // 1. Switch to workspace 2 before any Agent activity: both windows on W1 leave
    //    their outputs and stay completely quiet even with pending frame callbacks.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    app.roundtrip().unwrap();
    idle_app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "leave").is_some(),
        "inactive shared window on hidden workspace must leave output until driven"
    );
    assert!(
        idle_app.take_event(idle_win.surface, "leave").is_some(),
        "idle window on hidden workspace must leave output"
    );
    let app_frames_before = app.frames_done;
    let idle_frames_before = idle_app.frames_done;
    app.commit_unchanged(win.surface).unwrap();
    idle_app.commit_unchanged(idle_win.surface).unwrap();
    app.roundtrip().unwrap();
    idle_app.roundtrip().unwrap();
    let offscreen_before = compositor.with(|s| s.offscreen_draws());
    std::thread::sleep(Duration::from_millis(120));
    app.roundtrip().unwrap();
    idle_app.roundtrip().unwrap();
    assert_eq!(
        compositor.with(|s| s.offscreen_draws()),
        offscreen_before,
        "hidden workspace with no active Agent capture or input must not draw"
    );
    assert_eq!(app.frames_done, app_frames_before);
    assert_eq!(idle_app.frames_done, idle_frames_before);

    // 2. Drive SharedWin on hidden W1 with wait_ms + capture:
    //    - arrives at full speed (no glide wait),
    //    - sends wl_surface.enter + answers the pending frame callback,
    //    - a frame-callback-only commit (no buffer) progresses frame callbacks WITHOUT
    //      prematurely waking the wait,
    //    - attaching a newly rendered green buffer wakes the wait with drawn:true and green PNG,
    //    - IdleWin stays quiet and physical display frames_drawn stays unchanged.
    let (display_frames_before, _) = compositor.wait_until_still();
    app.take_pointer_events().unwrap();
    let click_start = Instant::now();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":320,"y":120,"wait_ms":2000,"capture":true}}"#
    ));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_release = false;
    while (!saw_release || app.frames_done == app_frames_before) && Instant::now() < deadline {
        app.roundtrip().unwrap();
        if app
            .take_pointer_events()
            .unwrap()
            .iter()
            .any(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, fulcrum_wire::Arg::Uint(0)]))
        {
            saw_release = true;
        }
        if !saw_release || app.frames_done == app_frames_before {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let click_elapsed = click_start.elapsed();
    assert!(saw_release, "hidden window must receive Agent click");
    assert!(
        click_elapsed < Duration::from_millis(250),
        "hidden-workspace click must run at full speed with no glide wait, took {click_elapsed:?}"
    );
    assert!(
        app.take_event(win.surface, "enter").is_some(),
        "hidden window driven by the Agent must receive wl_surface.enter"
    );
    assert!(
        app.frames_done > app_frames_before,
        "hidden window driven by the Agent must have its pending frame callback answered"
    );

    // App requests a fresh frame callback before rendering (as GTK/GPUI/Chromium do):
    // must receive wl_callback.done WITHOUT waking input_click prematurely.
    let frames_after_first = app.frames_done;
    app.commit_unchanged(win.surface).unwrap();
    let cb_deadline = Instant::now() + Duration::from_secs(1);
    while app.frames_done == frames_after_first && Instant::now() < cb_deadline {
        app.wait_for_events(Duration::from_millis(50)).unwrap();
    }
    assert!(
        app.frames_done > frames_after_first,
        "off-screen window must continue receiving frame callbacks while driven"
    );
    // Now commit the newly rendered green frame -> wakes wait_ms with drawn:true + green capture!
    app.redraw(&win, (400, 260), 0xff22_cc44).unwrap();
    let click_reply = agent.message();
    assert!(
        click_reply.contains(r#""reply":"input_done""#) && click_reply.contains(r#""drawn":true"#),
        "wait-for-draw on hidden window must wake on new buffer commit: {click_reply}"
    );
    let png =
        super::agent_socket::decode_base64_for_test(super::agent_socket::extract_json_str(&click_reply, "data_base64"));
    let (cw, ch, rgba) = super::agent_socket::decode_png_rgba(&png);
    assert_eq!((cw, ch), (400, 260));
    let center = ((ch / 2) * cw + (cw / 2)) as usize * 4;
    assert_eq!(
        &rgba[center..center + 3],
        &[0x22, 0xcc, 0x44],
        "capture must contain newly drawn green frame from hidden workspace"
    );

    idle_app.roundtrip().unwrap();
    assert_eq!(
        idle_app.frames_done, idle_frames_before,
        "unshared window on the same hidden workspace must remain quiet"
    );
    assert_eq!(
        compositor.drawing().0,
        display_frames_before,
        "off-screen progression must not redraw physical displays"
    );

    // 3. Typing 32 characters on hidden W1 arrives at full speed (visibly 32 * 25ms = 800ms).
    app.take_keys().unwrap();
    let text_start = Instant::now();
    let text_reply = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#
    ));
    let text_elapsed = text_start.elapsed();
    assert!(text_reply.contains(r#""reply":"input_done""#), "{text_reply}");
    assert!(
        text_elapsed < Duration::from_millis(450),
        "hidden-workspace typing must run at full speed, took {text_elapsed:?}"
    );
    app.roundtrip().unwrap();
    let pressed_count = app
        .take_keys()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e, crowbar_probe::KeyEvent::Key { pressed: true, .. }))
        .count();
    assert_eq!(pressed_count, 32, "all 32 characters must reach the hidden window");

    // 4. A busy client committing on every frame callback while driven off screen
    //    is paced (~60 Hz) and never spins or redraws physical displays.
    let busy_start = Instant::now();
    let busy_before = app.frames_done;
    let mut answered = busy_before;
    while busy_start.elapsed() < Duration::from_millis(160) {
        app.commit_unchanged(win.surface).unwrap();
        while app.frames_done == answered {
            app.wait_for_events(Duration::from_millis(100)).unwrap();
        }
        answered = app.frames_done;
    }
    let busy_count = answered - busy_before;
    assert!(
        (2..=20).contains(&busy_count),
        "off-screen busy client must be paced at ~60 Hz, got {busy_count} answers in 160ms"
    );
    assert_eq!(
        compositor.drawing().0,
        display_frames_before,
        "off-screen busy client must not redraw physical displays"
    );

    // 5. Switching back to W1 resumes the standing outline, drawn Agent pointer,
    //    and visible typing pace (>= 200ms for 12 chars at 25ms/char).
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    compositor.wait_until_still();
    let (wx, wy, _, _) = parse_window_rect(&snap, &win_id);
    let screen = compositor.screen(0);
    assert_eq!(
        screen.pixel(wx, wy),
        Some(crowbar_compositor::FRAME_FOCUSED),
        "switching back to W1 must resume drawing the standing use outline"
    );
    let pointer_drawn = (wy + 118..=wy + 144)
        .any(|py| (wx + 318..=wx + 344).any(|px| screen.pixel(px, py) == Some(crowbar_compositor::FRAME_FOCUSED)));
    assert!(
        pointer_drawn,
        "switching back to W1 must resume drawing the Agent's pointer at its last position"
    );

    let vis_start = Instant::now();
    let vis_reply = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"bbbbbbbbbbbb"}}"#
    ));
    let vis_elapsed = vis_start.elapsed();
    assert!(vis_reply.contains(r#""reply":"input_done""#), "{vis_reply}");
    assert!(
        vis_elapsed >= Duration::from_millis(200),
        "switching back to W1 must resume visible typing pace, took {vis_elapsed:?}"
    );

    // Switching away from W1 mid-burst drops visible pacing and finishes the remaining
    // 60-character burst (1.5s visibly) at full speed instead of cancelling or waiting.
    app.take_keys().unwrap();
    let mid_start = Instant::now();
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"{}"}}"#,
        "c".repeat(60)
    ));
    std::thread::sleep(Duration::from_millis(45));
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    let mid_reply = agent.message();
    let mid_elapsed = mid_start.elapsed();
    assert!(mid_reply.contains(r#""reply":"input_done""#), "{mid_reply}");
    assert!(
        mid_elapsed < Duration::from_millis(600),
        "switching workspace mid-typing must finish at full speed, took {mid_elapsed:?}"
    );
    app.roundtrip().unwrap();
    let mid_pressed = app
        .take_keys()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e, crowbar_probe::KeyEvent::Key { pressed: true, .. }))
        .count();
    assert_eq!(mid_pressed, 60, "all 60 characters must arrive across mid-burst switch");

    // 6. Still on W2 after switching away while owned: SharedWin stays entered until end_turn.
    assert!(
        app.take_event(win.surface, "leave").is_none(),
        "owned window must stay entered on output while turn is active"
    );
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-1"}"#), r#"{"reply":"ok"}"#);
    app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "leave").is_some(),
        "ending turn on hidden window must send wl_surface.leave"
    );
    let quiet_frames = app.frames_done;
    app.commit_unchanged(win.surface).unwrap();
    app.roundtrip().unwrap();
    let quiet_draws = compositor.with(|s| s.offscreen_draws());
    std::thread::sleep(Duration::from_millis(120));
    app.roundtrip().unwrap();
    assert_eq!(
        compositor.with(|s| s.offscreen_draws()),
        quiet_draws,
        "after end_turn, hidden workspace must stop drawing"
    );
    assert_eq!(app.frames_done, quiet_frames);

    // 7. Read-only capture_window on hidden W1 nudges the pending frame callback ONCE
    //    and does not keep spinning afterwards.
    let ro_cap = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-ro","id":"{win_id}"}}"#));
    assert!(ro_cap.contains(r#""reply":"capture""#), "{ro_cap}");
    let nudge_deadline = Instant::now() + Duration::from_secs(1);
    while app.frames_done == quiet_frames && Instant::now() < nudge_deadline {
        app.wait_for_events(Duration::from_millis(50)).unwrap();
    }
    assert_eq!(
        app.frames_done,
        quiet_frames + 1,
        "read-only capture_window must advance one pending frame callback"
    );
    app.commit_unchanged(win.surface).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(120));
    app.roundtrip().unwrap();
    assert_eq!(
        app.frames_done,
        quiet_frames + 1,
        "read-only capture_window must not leave hidden workspace spinning"
    );

    // 8. Locking while on W2 refuses both capture_window and input on hidden W1, even in YOLO mode.
    compositor.with(|s| s.set_yolo_mode(true));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked_cap = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-ro","id":"{win_id}"}}"#));
    assert!(locked_cap.contains(r#""code":"locked""#), "{locked_cap}");
    let locked_inp = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
    ));
    assert!(locked_inp.contains(r#""code":"locked""#), "{locked_inp}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    let unlocked_cap = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-ro","id":"{win_id}"}}"#));
    assert!(unlocked_cap.contains(r#""reply":"capture""#), "{unlocked_cap}");
    let unlocked_inp = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
    ));
    assert!(unlocked_inp.contains(r#""reply":"input_done""#), "{unlocked_inp}");
}

#[test]
fn hidden_workspace_presentation_feedback_popup_and_use_display_occlusion() {
    use fulcrum_wire::protocol::{
        presentation_time::wp_presentation,
        wayland::{wl_output, wl_surface},
        xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_wm_base},
    };

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    // Two windows on W1: BackWin and CoverWin stacked above it on the same display.
    let mut back_app = compositor.app();
    back_app.listen_to_pointer().unwrap();
    let pres = back_app.bind(wp_presentation::NAME, 2).unwrap();
    let back_win = back_app
        .open_toplevel("BackWin", "foot", (360, 260), 0xff10_2040)
        .unwrap();
    // Map an xdg_popup anchored at (20, 20) of size 120x80 on BackWin.
    let wm_base = back_app.bind(xdg_wm_base::NAME, 6).unwrap();
    let pos = back_app.new_id(xdg_positioner::NAME);
    back_app
        .request(wm_base, xdg_wm_base::Request::CreatePositioner { id: pos })
        .unwrap();
    back_app
        .request(pos.0, xdg_positioner::Request::SetSize { width: 120, height: 80 })
        .unwrap();
    back_app
        .request(
            pos.0,
            xdg_positioner::Request::SetAnchorRect {
                x: 20,
                y: 20,
                width: 1,
                height: 1,
            },
        )
        .unwrap();
    back_app
        .request(
            pos.0,
            xdg_positioner::Request::SetAnchor {
                anchor: xdg_positioner::anchor::TOP_LEFT,
            },
        )
        .unwrap();
    back_app
        .request(
            pos.0,
            xdg_positioner::Request::SetGravity {
                gravity: xdg_positioner::gravity::BOTTOM_RIGHT,
            },
        )
        .unwrap();
    let popup_surface = back_app.create_surface().unwrap();
    let popup_xdg = back_app.new_id(xdg_surface::NAME);
    back_app
        .request(
            wm_base,
            xdg_wm_base::Request::GetXdgSurface {
                id: popup_xdg,
                surface: ObjectId(popup_surface),
            },
        )
        .unwrap();
    let popup_obj = back_app.new_id(xdg_popup::NAME);
    back_app
        .request(
            popup_xdg.0,
            xdg_surface::Request::GetPopup {
                id: popup_obj,
                parent: Some(ObjectId(back_win.xdg_surface)),
                positioner: ObjectId(pos.0),
            },
        )
        .unwrap();
    back_app.request(popup_surface, wl_surface::Request::Commit).unwrap();
    back_app.roundtrip().unwrap();
    let popup_buf = back_app.shm_buffer((120, 80), 0xffee_8822).unwrap();
    back_app.show(popup_surface, Some(&popup_buf)).unwrap();
    back_app.roundtrip().unwrap();

    let mut cover_app = compositor.app();
    cover_app.listen_to_pointer().unwrap();
    cover_app.bind(wl_output::NAME, 4).unwrap();
    let cover_win = cover_app
        .open_toplevel("CoverWin", "editor", (200, 200), 0xff40_1010)
        .unwrap();

    let _shell = setup_drawer(&compositor, &mut shell_control);

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let back_id = first_window_id(&snap);
    let cover_id = nth_window_id(&snap, 1);

    // Grant use_display for TEST-1 so we test workspace-local occlusion on hidden W1.
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-disp","kind":"use_display","scope":"allowance","target":"TEST-1"}"#,
        ),
        r#"{"reply":"ok"}"#
    );

    // Switch to W2 and open a window there that overlaps the same screen coordinates.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    let mut w2_app = compositor.app();
    let _w2_win = w2_app
        .open_toplevel("VisibleW2", "viewer", (600, 500), 0xff20_2020)
        .unwrap();

    // 1. Hidden-workspace capture includes mapped popups on BackWin.
    let cap = agent.ask(&format!(
        r#"{{"op":"capture_window","thread":"t-disp","id":"{back_id}"}}"#
    ));
    assert!(cap.contains(r#""reply":"capture""#), "{cap}");
    let png = super::agent_socket::decode_base64_for_test(super::agent_socket::extract_json_str(&cap, "data_base64"));
    let (w, h, rgba) = super::agent_socket::decode_png_rgba(&png);
    assert_eq!((w, h), (360, 260));
    let pop_px = (50 * w + 50) as usize * 4;
    assert_eq!(
        &rgba[pop_px..pop_px + 3],
        &[0xee, 0x88, 0x22],
        "off-workspace window capture must render mapped popups"
    );

    // 2. Under use_display on hidden W1:
    //    - clicking CoverWin (topmost on W1, even though VisibleW2 overlaps on W2) SUCCEEDS,
    //    - clicking BackWin at a point covered by CoverWin on W1 is REFUSED,
    //    - clicking BackWin's popup at an uncovered corner (25, 25) hits the popup surface!
    let cover_ok = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{cover_id}","x":50,"y":50}}"#
    ));
    assert!(
        cover_ok.contains(r#""reply":"input_done""#),
        "a window on visible W2 must not occlude a window on hidden W1: {cover_ok}"
    );
    let (bx, by, _, _) = parse_window_rect(&snap, &back_id);
    let (cx, cy, _, _) = parse_window_rect(&snap, &cover_id);
    let covered_local = (cx - bx + 10, cy - by + 10);
    let blocked = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{back_id}","x":{},"y":{}}}"#,
        covered_local.0, covered_local.1
    ));
    assert!(
        blocked.contains(r#""code":"not_shared""#),
        "use_display must still refuse a point covered by another window on the same hidden workspace: {blocked}"
    );

    back_app.take_pointer_events().unwrap();
    let popup_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{back_id}","x":25,"y":25}}"#
    ));
    assert!(
        popup_click.contains(r#""reply":"input_done""#),
        "clicking uncovered popup on hidden workspace must succeed: {popup_click}"
    );
    back_app.roundtrip().unwrap();
    let entered_popup = back_app
        .take_pointer_events()
        .unwrap()
        .iter()
        .any(|e| e.name == "enter" && matches!(e.args.as_slice(), [_, fulcrum_wire::Arg::Object(s), _, _] if *s == Some(ObjectId(popup_surface))));
    assert!(
        entered_popup,
        "Agent click on hidden window popup must enter the popup surface"
    );

    // 3. wp_presentation_feedback on an active off-screen window receives `presented`.
    let fb = back_app.new_id("wp_presentation_feedback");
    back_app
        .request(
            pres,
            wp_presentation::Request::Feedback {
                surface: fulcrum_wire::ObjectId(back_win.surface),
                callback: fb,
            },
        )
        .unwrap();
    back_app.commit_unchanged(back_win.surface).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut presented = false;
    while !presented && Instant::now() < deadline {
        back_app.wait_for_events(Duration::from_millis(50)).unwrap();
        if back_app.take_event(fb.0, "presented").is_some() {
            presented = true;
        }
    }
    assert!(
        presented,
        "wp_presentation_feedback on an active off-screen window must receive presented"
    );

    // 4. W1-pinned use_display("TEST-1") must NOT expose windows on W2 or W5,
    //    and must refuse capture_display("TEST-1") while W2 is showing.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":5}"#),
        r#"{"reply":"ok"}"#
    );
    let mut w5_app = compositor.app();
    let _w5_win = w5_app
        .open_toplevel("SecretW5", "vault", (300, 200), 0xff50_1050)
        .unwrap();
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    let snap_all = agent.ask(r#"{"op":"snapshot"}"#);
    let w2_id = nth_window_id(&snap_all, 2);
    let w5_id = nth_window_id(&snap_all, 3);

    for (label, target_id) in [("VisibleW2", &w2_id), ("SecretW5", &w5_id)] {
        let cap_denied = agent.ask(&format!(
            r#"{{"op":"capture_window","thread":"t-disp","id":"{target_id}"}}"#
        ));
        assert!(
            cap_denied.contains(r#""code":"not_shared""#),
            "W1-pinned use_display must refuse capture_window on {label}: {cap_denied}"
        );
        let click_denied = agent.ask(&format!(
            r#"{{"op":"input_click","thread":"t-disp","id":"{target_id}","x":30,"y":30}}"#
        ));
        assert!(
            click_denied.contains(r#""code":"not_shared""#),
            "W1-pinned use_display must refuse input_click on {label}: {click_denied}"
        );
    }
    let disp_cap_w2 = agent.ask(r#"{"op":"capture_display","thread":"t-disp","name":"TEST-1"}"#);
    assert!(
        disp_cap_w2.contains(r#""code":"not_shared""#),
        "W1-pinned use_display must refuse capture_display while W2 is showing: {disp_cap_w2}"
    );

    // 5. Unmapping an active hidden window's popup must not wake physical displays.
    let (frames_before_unmap, passes_before_unmap) = compositor.wait_until_still();
    back_app.request(popup_obj.0, xdg_popup::Request::Destroy).unwrap();
    back_app.request(popup_xdg.0, xdg_surface::Request::Destroy).unwrap();
    back_app.request(popup_surface, wl_surface::Request::Destroy).unwrap();
    back_app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        compositor.drawing(),
        (frames_before_unmap, passes_before_unmap),
        "unmapping a hidden active window's popup must not wake physical displays"
    );

    // 6. Returning to W1 allows capture_display("TEST-1") again; moving CoverWin
    //    off W1 (Super+Shift+3) revokes W1-pinned use_display access and cancels
    //    even an unowned pending input_wait immediately (sending wl_surface.leave).
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    let disp_cap_w1 = agent.ask(r#"{"op":"capture_display","thread":"t-disp","name":"TEST-1"}"#);
    assert!(
        disp_cap_w1.contains(r#""reply":"capture""#),
        "W1-pinned use_display must allow capture_display when back on W1: {disp_cap_w1}"
    );
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-disp"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{cover_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    cover_app.roundtrip().unwrap();
    let _ = cover_app.take_event(cover_win.surface, "leave");
    let wait_start = Instant::now();
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-disp","id":"{cover_id}","wait_ms":2000,"capture":false}}"#
    ));
    std::thread::sleep(Duration::from_millis(25));
    compositor.chord(&[125, 42, 4]); // Super+Shift+3 moves CoverWin to W3.
    let wait_cancelled = agent.message();
    let wait_elapsed = wait_start.elapsed();
    assert!(
        wait_cancelled.contains(r#""code":"not_shared""#)
            && wait_cancelled.contains("window left the shared display or workspace"),
        "moving CoverWin off W1 must immediately cancel unowned input_wait: {wait_cancelled}"
    );
    assert!(
        wait_elapsed < Duration::from_millis(500),
        "unowned input_wait must cancel immediately on workspace move, took {wait_elapsed:?}"
    );
    cover_app.roundtrip().unwrap();
    assert!(
        cover_app.take_event(cover_win.surface, "leave").is_some(),
        "cancelling unowned input_wait on workspace move must send wl_surface.leave"
    );
    let moved_denied = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{cover_id}","x":50,"y":50}}"#
    ));
    assert!(
        moved_denied.contains(r#""code":"not_shared""#),
        "moving CoverWin off W1 must revoke W1-pinned use_display access: {moved_denied}"
    );
}

#[test]
fn hidden_workspace_lock_unlock_stop_disconnect_timer_and_close_edge_cases() {
    use fulcrum_wire::protocol::{
        wayland::{wl_output, wl_surface},
        xdg_shell::{xdg_surface, xdg_toplevel},
    };

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.listen_to_keyboard().unwrap();
    app.bind(wl_output::NAME, 4).unwrap();
    let win = app.open_toplevel("WorkWin", "foot", (420, 260), 0xff14_2848).unwrap();

    let _shell = setup_drawer(&compositor, &mut shell_control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "enter");

    // 1. Lock while t-1 owns hidden WorkWin sends wl_surface.leave; unlock
    //    restores wl_surface.enter and answers pending frame callbacks without
    //    requiring another Agent op.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "leave");
    let claim = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
    ));
    assert!(claim.contains(r#""reply":"input_done""#), "{claim}");
    app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "enter").is_some(),
        "driving hidden WorkWin must send wl_surface.enter"
    );

    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "leave").is_some(),
        "locking while hidden window is owned must send wl_surface.leave"
    );
    let frames_while_locked = app.frames_done;
    app.commit_unchanged(win.surface).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(60));
    app.roundtrip().unwrap();
    assert_eq!(
        app.frames_done, frames_while_locked,
        "locked hidden window must not receive frame answers"
    );

    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    let unlock_deadline = Instant::now() + Duration::from_secs(1);
    let mut saw_reenter = false;
    while (!saw_reenter || app.frames_done == frames_while_locked) && Instant::now() < unlock_deadline {
        app.wait_for_events(Duration::from_millis(50)).unwrap();
        if app.take_event(win.surface, "enter").is_some() {
            saw_reenter = true;
        }
    }
    assert!(
        saw_reenter,
        "unlocking while hidden window is still owned must restore wl_surface.enter"
    );
    assert!(
        app.frames_done > frames_while_locked,
        "unlocking while hidden window is still owned must answer pending frame callbacks"
    );

    // 2. Rapid W2 -> W1 -> W2 toggles while an off-screen frame-wait timer is in
    //    flight must not cause a stale timer collision or break 60 Hz pacing.
    app.commit_unchanged(win.surface).unwrap();
    app.roundtrip().unwrap();
    for _ in 0..3 {
        assert_eq!(
            ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
            r#"{"reply":"ok"}"#
        );
        assert_eq!(
            ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
            r#"{"reply":"ok"}"#
        );
        app.commit_unchanged(win.surface).unwrap();
        app.roundtrip().unwrap();
    }
    let (frames_before_busy, _) = compositor.wait_until_still();
    let busy_start = Instant::now();
    let busy_before = app.frames_done;
    let mut answered = busy_before;
    while busy_start.elapsed() < Duration::from_millis(160) {
        app.commit_unchanged(win.surface).unwrap();
        while app.frames_done == answered {
            app.wait_for_events(Duration::from_millis(100)).unwrap();
        }
        answered = app.frames_done;
    }
    let busy_count = answered - busy_before;
    assert!(
        (2..=20).contains(&busy_count),
        "rapid workspace toggles must preserve ~60 Hz off-screen pacing, got {busy_count} answers in 160ms"
    );
    assert_eq!(
        compositor.drawing().0,
        frames_before_busy,
        "off-screen busy client after rapid toggles must not wake physical displays"
    );

    // 3. Super+Escape on a hidden owned window sends wl_surface.leave, refuses
    //    further input with stopped, and leaves the hidden workspace quiet.
    let _ = app.take_event(win.surface, "leave");
    compositor.chord(&[125, 1]); // Super+Escape
    app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "leave").is_some(),
        "Super+Escape must send wl_surface.leave to hidden owned window"
    );
    let stopped_reply = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"b"}}"#
    ));
    assert!(stopped_reply.contains(r#""code":"stopped""#), "{stopped_reply}");
    let frames_after_stop = app.frames_done;
    app.commit_unchanged(win.surface).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(80));
    app.roundtrip().unwrap();
    assert_eq!(
        app.frames_done, frames_after_stop,
        "hidden window must stay quiet after Super+Escape"
    );
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );

    // 4. Wait-only input_wait timeout on a hidden unowned window sends enter
    //    during the wait, returns drawn:false on timeout, and sends leave after.
    let _ = app.take_event(win.surface, "enter");
    let _ = app.take_event(win.surface, "leave");
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-1","id":"{win_id}","wait_ms":80,"capture":false}}"#
    ));
    let wait_reply = agent.message();
    assert!(
        wait_reply.contains(r#""reply":"input_done""#) && wait_reply.contains(r#""drawn":false"#),
        "input_wait timeout on hidden window must return drawn:false: {wait_reply}"
    );
    app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "enter").is_some(),
        "input_wait on hidden window must enter output while waiting"
    );
    assert!(
        app.take_event(win.surface, "leave").is_some(),
        "input_wait timeout on hidden unowned window must send wl_surface.leave"
    );

    // 5. Super+Shift+2 moving an owned visible window off-workspace mid-glide
    //    drops visible pacing and completes the glide at full speed.
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    // Prime pointer at (10, 10) first so the next click glides across ~360px.
    let prime = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":10,"y":10}}"#
    ));
    assert!(prime.contains(r#""reply":"input_done""#), "{prime}");
    let glide_start = Instant::now();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":390,"y":230}}"#
    ));
    std::thread::sleep(Duration::from_millis(35));
    compositor.chord(&[125, 42, 3]); // Super+Shift+2 moves WorkWin to hidden W2.
    let glide_reply = agent.message();
    let glide_elapsed = glide_start.elapsed();
    assert!(glide_reply.contains(r#""reply":"input_done""#), "{glide_reply}");
    assert!(
        glide_elapsed < Duration::from_millis(450),
        "moving an owned window off-workspace mid-glide must finish at full speed, took {glide_elapsed:?}"
    );
    let moved_snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        moved_snap.contains(r#""workspace":2"#),
        "WorkWin must now reside on workspace 2: {moved_snap}"
    );

    // 6. Lever disconnect while a hidden window is owned sends wl_surface.leave
    //    and leaves the hidden workspace quiet.
    app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "leave");
    drop(agent);
    let disc_deadline = Instant::now() + Duration::from_secs(1);
    let mut left_on_disconnect = false;
    while !left_on_disconnect && Instant::now() < disc_deadline {
        app.wait_for_events(Duration::from_millis(50)).unwrap();
        if app.take_event(win.surface, "leave").is_some() {
            left_on_disconnect = true;
        }
    }
    assert!(
        left_on_disconnect,
        "agent socket disconnect must send wl_surface.leave to hidden owned window"
    );

    // 7. Closing an owned hidden window must NOT wake physical displays, whereas
    //    closing an owned visible window MUST queue a physical redraw.
    let mut agent = agent_connect(&compositor);
    let mut vis_app = compositor.app();
    vis_app.listen_to_pointer().unwrap();
    let vis_win = vis_app
        .open_toplevel("VisClose", "editor", (240, 180), 0xff22_4466)
        .unwrap();
    let snap2 = agent.ask(r#"{"op":"snapshot"}"#);
    let cand0 = nth_window_id(&snap2, 0);
    let vis_id = if cand0 == win_id {
        nth_window_id(&snap2, 1)
    } else {
        cand0
    };
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-c","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-c","kind":"use_window","scope":"allowance","target":"{vis_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );
    let hid_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-c","id":"{win_id}","x":40,"y":40,"capture":true}}"#
    ));
    assert!(hid_click.contains(r#""reply":"input_done""#), "{hid_click}");
    let vis_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-c","id":"{vis_id}","x":40,"y":40,"capture":true}}"#
    ));
    assert!(vis_click.contains(r#""reply":"input_done""#), "{vis_click}");
    let (frames_before_close, passes_before_close) = compositor.wait_until_still();

    // Unmap hidden WorkWin via null-buffer commit (on W2 while viewing W1):
    // client receives wl_surface.leave and physical displays stay still.
    app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "leave");
    app.show(win.surface, None).unwrap();
    app.roundtrip().unwrap();
    assert!(
        app.take_event(win.surface, "leave").is_some(),
        "null-buffer unmap of an owned hidden window must send wl_surface.leave"
    );
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        compositor.drawing(),
        (frames_before_close, passes_before_close),
        "null-buffer unmap of an owned hidden window must not wake physical displays"
    );
    app.request(win.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.request(win.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    app.request(win.surface, wl_surface::Request::Destroy).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        compositor.drawing(),
        (frames_before_close, passes_before_close),
        "destroying an unmapped hidden window must not wake physical displays"
    );

    // Unmap visible VisClose (on W1): physical displays redraw to clear window/outline/pointer.
    vis_app
        .request(vis_win.toplevel, xdg_toplevel::Request::Destroy)
        .unwrap();
    vis_app
        .request(vis_win.xdg_surface, xdg_surface::Request::Destroy)
        .unwrap();
    vis_app.request(vis_win.surface, wl_surface::Request::Destroy).unwrap();
    vis_app.roundtrip().unwrap();
    let (_, passes_after_vis_close) = compositor.wait_until_still();
    assert!(
        passes_after_vis_close > passes_before_close,
        "closing an owned visible window must queue a physical redraw"
    );
}

#[test]
fn subsurface_position_change_without_new_buffer_wakes_input_wait() {
    use fulcrum_wire::protocol::wayland::{wl_subcompositor, wl_subsurface, wl_surface};

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut app = compositor.app();
    let subcomp = app.bind(wl_subcompositor::NAME, 1).unwrap();
    let win = app.open_toplevel("SubWin", "foot", (300, 200), 0xff10_2030).unwrap();
    let child_surf = app.create_surface().unwrap();
    let sub = app.new_id(wl_subsurface::NAME);
    app.request(
        subcomp,
        wl_subcompositor::Request::GetSubsurface {
            id: sub,
            surface: ObjectId(child_surf),
            parent: ObjectId(win.surface),
        },
    )
    .unwrap();
    app.request(sub.0, wl_subsurface::Request::SetPosition { x: 10, y: 10 })
        .unwrap();
    let child_buf = app.shm_buffer((40, 40), 0xffcc_3322).unwrap();
    app.show(child_surf, Some(&child_buf)).unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();

    let _shell = setup_drawer(&compositor, &mut shell_control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-sub","kind":"use_window","scope":"allowance","target":"{win_id}"}}"#
            ),
        ),
        r#"{"reply":"ok"}"#
    );

    // Wait for a visual update, then only move the already-buffered subsurface
    // (no new buffer attach and no damage) and commit the parent.
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-sub","id":"{win_id}","wait_ms":1500,"capture":false}}"#
    ));
    std::thread::sleep(Duration::from_millis(30));
    app.request(sub.0, wl_subsurface::Request::SetPosition { x: 80, y: 60 })
        .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();

    let reply = agent.message();
    assert!(
        reply.contains(r#""reply":"input_done""#) && reply.contains(r#""drawn":true"#),
        "moving an already-buffered subsurface must wake input_wait with drawn:true: {reply}"
    );
}

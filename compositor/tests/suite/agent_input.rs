//! Fulcrum tests for the Agent's pointer, keyboard, clipboard isolation, and
//! use shares (#526).

use std::time::{Duration, Instant};

use crowbar_compositor::{
    InputSource, State,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
};
use crowbar_probe::{Client, KeyEvent, LayerRequest};
use fulcrum_wire::{
    Arg, ObjectId,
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

use crate::common::{Compositor, WAIT, agent_ops::WaylandAgentClient, control::Control};

const OVERLAY: u32 = 3;
const TOP_LAYER: u32 = 2;
/// The outline of the Agent's pointer.
const AGENT_POINTER_OUTLINE: u32 = 0xfff5_fafc;
/// A quiet period no test outlasts.
const LONG_HOLD: Duration = Duration::from_secs(60);

/// Whether an unscaled picture of an output shows the Agent's pointer with
/// its tip at `(x, y)`: its outline there, and the black arrow inside it.
pub(crate) fn shows_agent_pointer(image: &crowbar_compositor::image::Image, (x, y): (i32, i32)) -> bool {
    image.pixel(x, y) == Some(AGENT_POINTER_OUTLINE) && image.pixel(x + 5, y + 5) == Some(0xff00_0000)
}

fn agent_connect(compositor: &Compositor) -> WaylandAgentClient {
    WaylandAgentClient::connect(&compositor.agent_wayland_socket())
}

/// Holds every paced step of the Agent's input, or lets the pace go on.
fn hold_pace(compositor: &Compositor, hold: bool) {
    compositor.with(move |state| state.hold_agent_pace_for_tests(hold));
}

/// Runs the paced steps held, once one has come due.
fn step_pace(compositor: &Compositor) {
    let deadline = Instant::now() + WAIT;
    while !compositor.with(State::step_agent_pace_for_tests) {
        assert!(Instant::now() < deadline, "no paced step came due");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Runs the paced steps held one after another until the app has `seen` what
/// it waits for.
fn step_until(compositor: &Compositor, app: &mut Client, mut seen: impl FnMut(&mut Client) -> bool) {
    let deadline = Instant::now() + WAIT;
    while !seen(app) {
        assert!(Instant::now() < deadline, "the paced input never got there");
        step_pace(compositor);
    }
}

/// Runs the paced steps held until the app hears a button go down, and gives
/// the press's serial.
fn step_until_press(compositor: &Compositor, app: &mut Client) -> u32 {
    let mut serial = None;
    step_until(compositor, app, |app| {
        let events = app.take_pointer_events().unwrap();
        serial = events
            .iter()
            .find_map(|event| match (event.name, event.args.as_slice()) {
                ("button", [Arg::Uint(serial), _, _, Arg::Uint(1)]) => Some(*serial),
                _ => None,
            });
        serial.is_some()
    });
    serial.unwrap()
}

/// Runs the paced steps held until the app sees the Agent's pointer glide.
fn step_until_motion(compositor: &Compositor, app: &mut Client) {
    step_until(compositor, app, |app| {
        app.take_pointer_events()
            .unwrap()
            .iter()
            .any(|event| event.name == "motion")
    });
}

/// How many keys the app heard go down since it was last asked.
fn presses(app: &mut Client) -> usize {
    app.take_keys()
        .unwrap()
        .iter()
        .filter(|event| matches!(event, KeyEvent::Key { pressed: true, .. }))
        .count()
}

/// Asks for a frame of a window off screen each time the last is answered,
/// and checks that the answers come at about 60 Hz. The whole run takes the
/// frame times between its answers, and a busy machine only makes it longer.
/// One gap near a frame time shows that the wait is no longer than that.
fn assert_frames_paced_off_screen(app: &mut Client, surface: u32) {
    const ANSWERS: u32 = 10;
    let deadline = Instant::now() + WAIT;
    let wait_for_answers = |app: &mut Client| {
        while app.frames_waiting() > 0 {
            assert!(Instant::now() < deadline, "an off-screen frame was never answered");
            app.wait_for_events(Duration::from_millis(50)).unwrap();
        }
    };
    wait_for_answers(app);

    let start = Instant::now();
    app.commit_unchanged(surface).unwrap();
    wait_for_answers(app);
    let mut shortest = Duration::MAX;
    for _ in 1..ANSWERS {
        let answered = Instant::now();
        app.commit_unchanged(surface).unwrap();
        wait_for_answers(app);
        shortest = shortest.min(answered.elapsed());
    }
    let total = start.elapsed();
    assert!(
        total >= Duration::from_millis(16) * (ANSWERS - 1),
        "{ANSWERS} off-screen frames were answered faster than 60 Hz, in {total:?}"
    );
    assert!(
        shortest < Duration::from_millis(100),
        "off-screen frames were answered far slower than 60 Hz, {shortest:?} apart at the least"
    );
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

    let refused = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":50,"y":50}}"#
    ));
    assert!(refused.contains(r#""code":"not_shared""#), "{refused}");

    compositor.with(|state| state.handle_key_from(InputSource::Agent, 28, true, 3));
    let synth_grant = ask_reply(
        &mut shell_control,
        &format!(r#"{{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"once","target":"{win_id}"}}"#),
    );
    assert!(synth_grant.contains(r#""reply":"error""#), "{synth_grant}");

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

    let t1_sock = agent.harness.lever.create_thread_socket("t-1").unwrap();
    let mut t1 = crate::common::capture::ThreadWayland::connect(&t1_sock.path).unwrap();
    let cap = t1.capture_window(&win_id).expect("use_window satisfies capture");
    assert_eq!((cap.width, cap.height), (300, 200));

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
    // Evdev keycodes: h=35, i=23, 1=2.
    assert!(
        pressed_keys.contains(&35) && pressed_keys.contains(&23) && pressed_keys.contains(&2),
        "{pressed_keys:?}"
    );

    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-1"}"#), r#"{"reply":"ok"}"#);
    let after_end = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":60,"y":40}}"#
    ));
    assert!(after_end.contains(r#""code":"not_shared""#), "{after_end}");
    assert!(matches!(
        t1.capture_window(&win_id),
        Err(crate::common::capture::CaptureFailure::NotListed)
    ));
}

#[test]
fn display_use_protects_shell_surfaces_and_checks_each_event() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let mut shell = setup_drawer(&compositor, &mut shell_control);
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
    let _agent_win = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 300), 0xff10_2030)
        .unwrap();

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let _win = app.open_toplevel("Editor", "editor", (1200, 700), 0xff30_4050).unwrap();
    app.roundtrip().unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);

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

    let ok = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{win_id}","x":50,"y":50}}"#
    ));
    assert!(ok.contains(r#""reply":"input_done""#), "{ok}");

    let covered = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-disp","id":"{win_id}","x":1100,"y":200}}"#
    ));
    assert!(covered.contains(r#""code":"not_shared""#), "{covered}");

    let disp_sock = agent.harness.lever.create_thread_socket("t-disp").unwrap();
    let mut t_disp = crate::common::capture::ThreadWayland::connect(&disp_sock.path).unwrap();
    let dcap = t_disp
        .capture_display("TEST-1")
        .expect("use_display satisfies capture_display");
    assert!(dcap.width > 0 && dcap.height > 0);
    let wcap = t_disp
        .capture_window(&win_id)
        .expect("use_display satisfies capture_window");
    assert!(wcap.width > 0 && wcap.height > 0);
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

    compositor.with(|state| state.set_yolo_mode(true));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(locked.contains(r#""code":"locked""#), "{locked}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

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

    let mut person_app = compositor.app();
    person_app.listen_to_keyboard().unwrap();
    person_app.listen_to_pointer().unwrap();
    let _person_win = person_app
        .open_toplevel("Person", "editor", (250, 200), 0xff22_3344)
        .unwrap();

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

    compositor.pointer(10, 10);
    let pointer_before = compositor.with(|state| state.pointer_position_for_tests());

    // Use YOLO mode so opening the drawer does not steal person_app's keyboard focus.
    compositor.with(|state| state.set_yolo_mode(true));

    multi_app.roundtrip().unwrap();
    multi_app.take_keys().unwrap();
    multi_app.take_pointer_events().unwrap();
    while multi_app.take_event(m_dd.0, "selection").is_some() {}

    assert!(
        agent
            .ask(&format!(
                r#"{{"op":"input_key","thread":"t-iso","id":"{w1_id}","key":"a"}}"#
            ))
            .contains(r#""reply":"input_done""#)
    );
    multi_app.roundtrip().unwrap();
    let sel_ev = multi_app
        .take_event(m_dd.0, "selection")
        .expect("selection event on Agent enter");
    assert!(
        matches!(sel_ev.args.as_slice(), [fulcrum_wire::Arg::Object(None)]),
        "Agent paste must NOT receive person's clipboard offer: {:?}",
        sel_ev.args
    );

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
    assert!(
        person_app.take_event(p_src.0, "cancelled").is_none(),
        "Agent copy replaced the person's clipboard!"
    );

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
        "Agent Super+L left desktop unlocked: {after_snap}"
    );
    assert!(
        after_snap.contains(&format!(r#""active":"{person_id}""#)),
        "Agent input moved the person's keyboard focus: {after_snap}"
    );
    while let Some(ev) = shell_control.frame_within(Duration::from_millis(50)) {
        assert!(
            !ev.contains(r#""event":"summon""#),
            "synthetic Agent Super+L triggered summon: {ev}"
        );
    }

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

    let wait_sock = agent.harness.lever.create_thread_socket("t-wait").unwrap();
    let mut t_wait = crate::common::capture::ThreadWayland::connect(&wait_sock.path).unwrap();
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-wait","id":"{win_id}","x":40,"y":40,"wait_ms":5000}}"#
    ));
    let deadline = Instant::now() + WAIT;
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
    app.redraw(&win, (240, 160), 0xffcc_3322).unwrap();
    let reply = agent.message();
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
    assert!(reply.contains(r#""drawn":true"#), "{reply}");
    let cap = t_wait.capture_window(&win_id).expect("post-wait Wayland capture");
    assert_eq!((cap.width, cap.height), (240, 160));
    assert_eq!(cap.pixel_rgba(120, 80), [0xcc, 0x33, 0x22, 0xff]);
}

#[test]
fn pointer_only_clipboard_isolation_human_pointer_restore_and_refused_drag_no_owner_leak() {
    isolated_selection(None);
}

#[test]
fn tree_acts_keep_the_persons_clipboard_separate_for_reads_and_writes() {
    isolated_selection(Some(false));
    isolated_selection(Some(true));
}

#[test]
fn a_delayed_paste_cannot_replace_a_newer_copy_from_another_connection_after_turn_end() {
    delayed_paste(false);
}

#[test]
fn a_closed_target_on_a_live_connection_receives_no_more_offers() {
    delayed_paste(true);
}

fn delayed_paste(close: bool) {
    use super::{data_device, primary_selection};
    use fulcrum_wire::protocol::{
        wayland::wl_surface,
        xdg_shell::{xdg_surface, xdg_toplevel},
    };
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));
    let target = |title: &str| {
        let mut client = compositor.app();
        client.listen_to_pointer().unwrap();
        let window = client.open_toplevel(title, "files", (240, 180), 0xff44_5566).unwrap();
        let clipboard = data_device::data_device(&mut client);
        let primary = primary_selection::device(&mut client);
        client.roundtrip().unwrap();
        (client, window, clipboard, primary)
    };
    let (mut from, from_window, from_clip, from_primary) = target("Source");
    let (mut into, into_window, into_clip, into_primary) = target("Destination");
    let _sibling = close.then(|| into.open_toplevel("Sibling", "files", (240, 180), 0xff22_3344).unwrap());
    let (mut next, next_window, next_clip, next_primary) = target("Replacement");
    let snapshot = agent.ask(r#"{"op":"snapshot"}"#);
    let id = |title: &str| {
        snapshot
            .split(r#""id":""#)
            .skip(1)
            .find(|entry| entry.contains(title))
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_owned()
    };
    let write = |client: &mut Client, (dm, d), (pm, p), serial, mime: &str| {
        let source = data_device::source(client, dm, &[mime]);
        client
            .request(
                d,
                wl_data_device::Request::SetSelection {
                    source: Some(ObjectId(source)),
                    serial,
                },
            )
            .unwrap();
        let primary = primary_selection::select_types(client, pm, p, &[mime], serial);
        [source, primary]
    };
    let thread = "files";
    agent.harness.thread(thread);
    let cut = super::trees::complete_act(
        &mut from,
        &from_window,
        &mut agent.harness,
        thread,
        &id("Source"),
        false,
    );
    let old = write(&mut from, from_clip, from_primary, cut, "text/uri-list");
    let paste = super::trees::complete_act(
        &mut into,
        &into_window,
        &mut agent.harness,
        thread,
        &id("Destination"),
        true,
    );
    for device in [into_clip.1, into_primary.1] {
        let offered = into.take_event(device, "selection").unwrap();
        assert!(matches!(offered.args.as_slice(), [Arg::Object(Some(_))]));
    }
    if close {
        into.request(into_window.toplevel, xdg_toplevel::Request::Destroy)
            .unwrap();
        into.request(into_window.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
        into.request(into_window.surface, wl_surface::Request::Destroy).unwrap();
        into.roundtrip().unwrap();
        for device in [into_clip.1, into_primary.1] {
            assert!(into.events.iter().any(|event| event.object == device
                && event.name == "selection"
                && matches!(event.args.as_slice(), [Arg::Object(None)])));
        }
    }
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"files"}"#), r#"{"reply":"ok"}"#);
    into.roundtrip().unwrap();
    let withdrawn = [into_clip.1, into_primary.1].map(|device| {
        into.take_event(device, "selection")
            .is_some_and(|e| matches!(e.args.as_slice(), [Arg::Object(None)]))
    });
    let copy = super::trees::complete_act(
        &mut next,
        &next_window,
        &mut agent.harness,
        thread,
        &id("Replacement"),
        false,
    );
    let current = write(&mut next, next_clip, next_primary, copy, "text/plain");
    from.roundtrip().unwrap();
    assert!(old.into_iter().all(|id| from.take_event(id, "cancelled").is_some()));
    let late = write(&mut into, into_clip, into_primary, paste, "application/x-empty");
    next.roundtrip().unwrap();
    let replaced = current.map(|id| next.take_event(id, "cancelled").is_some());
    let refused = late.map(|id| into.take_event(id, "cancelled").is_some());
    assert!(
        !into
            .events
            .iter()
            .any(|event| event.name == "selection" && matches!(event.args.as_slice(), [Arg::Object(Some(_))]))
    );
    assert_eq!((withdrawn, replaced, refused), ([true; 2], [false; 2], [true; 2]));
}

#[test]
fn two_windows_on_one_connection_keep_their_threads_selections_when_the_first_write_is_late() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let seat = app.bind(fulcrum_wire::protocol::wayland::wl_seat::NAME, 5).unwrap();
    let manager = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let device = app.new_id(wl_data_device::NAME);
    app.request(
        manager,
        wl_data_device_manager::Request::GetDataDevice {
            id: device,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    app.listen_to_keyboard().unwrap();
    let mut deliver = |thread: &str| {
        let win = app.open_toplevel(thread, "editor", (240, 180), 0xff44_5566).unwrap();
        let snap = agent.ask(r#"{"op":"snapshot"}"#);
        let id = snap
            .split(r#""id":""#)
            .skip(1)
            .find_map(|entry| {
                entry
                    .contains(thread)
                    .then(|| entry.split('"').next().unwrap().to_owned())
            })
            .unwrap();
        if thread == "group-one" {
            let key = agent.ask(&format!(
                r#"{{"op":"input_key","thread":"{thread}","id":"{id}","key":"Ctrl+A"}}"#
            ));
            assert!(key.contains(r#""reply":"input_done""#), "{key}");
        }
        agent.harness.thread(thread);
        super::trees::complete_act(&mut app, &win, &mut agent.harness, thread, &id, false)
    };
    let first = deliver("group-one");
    let second = deliver("group-two");
    let write = |app: &mut Client, serial| {
        let id = app.new_id(wl_data_source::NAME);
        app.request(manager, wl_data_device_manager::Request::CreateDataSource { id })
            .unwrap();
        app.request(
            id.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain".into(),
            },
        )
        .unwrap();
        app.request(
            device.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(id.0)),
                serial,
            },
        )
        .unwrap();
        app.roundtrip().unwrap();
        id.0
    };
    let newer = write(&mut app, second);
    while app.take_event(device.0, "selection").is_some() {}
    let older = write(&mut app, first);
    assert!(
        app.take_event(device.0, "selection").is_none(),
        "keyboard focus exposed a different thread's selection"
    );
    assert!(
        app.take_event(newer, "cancelled").is_none(),
        "a later act received the first thread's copy"
    );
    write(&mut app, first);
    assert!(app.take_event(older, "cancelled").is_some());
    assert!(app.take_event(newer, "cancelled").is_none());
    write(&mut app, second);
    assert!(app.take_event(newer, "cancelled").is_some());
}

fn isolated_selection(tree_control: Option<bool>) {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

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

    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let win = app.open_toplevel("TargetApp", "foot", (240, 180), 0xff44_5566).unwrap();
    let (person_manager, person_primary) = super::primary_selection::device(&mut human_app);
    let person_source = super::primary_selection::select(&mut human_app, person_manager, person_primary, "text/plain");
    let (primary_manager, primary) = super::primary_selection::device(&mut app);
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
        .find_map(|rest| {
            let id = rest.split('"').next()?;
            rest.contains("TargetApp").then(|| id.to_string())
        })
        .expect("TargetApp window id");

    let bad_drag = agent.ask(&format!(
        r#"{{"op":"input_drag","thread":"t-bad","id":"{win_id}","from_x":20,"from_y":20,"to_x":9999,"to_y":20}}"#
    ));
    assert!(bad_drag.contains(r#""code":"invalid_request""#), "{bad_drag}");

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

    let mut original_press = None;
    if let Some(control) = tree_control {
        compositor.with(|state| {
            state.set_human_hold_duration(Duration::ZERO);
            state.pointer_button(0x110, true, 8);
            state.pointer_button(0x110, false, 9);
        });
        let human = app
            .take_pointer_events()
            .unwrap()
            .into_iter()
            .find_map(|ev| match (ev.name, ev.args.as_slice()) {
                ("button", [Arg::Uint(serial), _, _, Arg::Uint(1)]) => Some(*serial),
                _ => None,
            })
            .unwrap();
        agent.harness.thread("t-good");
        let serial = super::trees::complete_act(&mut app, &win, &mut agent.harness, "t-good", &win_id, control);
        original_press = Some(human);
        assert_ne!(serial, human);
        let serial = if control { human } else { serial };
        let before_write = app
            .take_event(dd.0, "selection")
            .expect("isolated selection before the app writes");
        assert!(matches!(before_write.args.as_slice(), [Arg::Object(None)]));
        app.request(dd.0, wl_data_device::Request::SetSelection { source: None, serial })
            .unwrap();
        app.roundtrip().unwrap();
        human_app.roundtrip().unwrap();
        assert!(human_app.take_event(h_src.0, "cancelled").is_none());
    } else {
        let click = agent.ask(&format!(
            r#"{{"op":"input_click","thread":"t-good","id":"{win_id}","x":150,"y":120}}"#
        ));
        assert!(click.contains(r#""reply":"input_done""#), "{click}");
    }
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

    app.roundtrip().unwrap();
    let restored_sel = app
        .take_event(dd.0, "selection")
        .expect("human click after Agent click must restore person's clipboard offer");
    assert!(
        matches!(restored_sel.args.as_slice(), [fulcrum_wire::Arg::Object(Some(_))]),
        "expected person's clipboard offer restored on human click, got {:?}",
        restored_sel.args
    );
    if let Some(serial) = original_press {
        while app.take_event(dd.0, "selection").is_some() {}
        while app.take_event(primary, "selection").is_some() {}
        let late_primary =
            super::primary_selection::select_types(&mut app, primary_manager, primary, &["text/plain"], serial);
        assert!(app.take_event(late_primary, "cancelled").is_some());
        let primary_offer = app
            .take_event(primary, "selection")
            .expect("primary selection restored after refusal");
        assert!(matches!(primary_offer.args.as_slice(), [Arg::Object(Some(_))]));
        let late = app.new_id(wl_data_source::NAME);
        app.request(ddm, wl_data_device_manager::Request::CreateDataSource { id: late })
            .unwrap();
        app.request(
            dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(late.0)),
                serial,
            },
        )
        .unwrap();
        app.roundtrip().unwrap();
        human_app.roundtrip().unwrap();
        assert!(
            human_app.take_event(h_src.0, "cancelled").is_none(),
            "a delayed selection overwrote the person's copy"
        );
        assert!(app.take_event(late.0, "cancelled").is_some());
        let reoffered = app
            .take_event(dd.0, "selection")
            .is_some_and(|event| matches!(event.args.as_slice(), [Arg::Object(Some(_))]));
        let [Arg::Uint(serial), ..] = ptr_events[button_pos.unwrap()].args.as_slice() else {
            panic!()
        };
        compositor.with(move |state| {
            for i in 0..2049 {
                state.pointer_moved(f64::from(rx + 24 + i % 2), f64::from(ry + 24));
            }
            state.pointer_axis_from(InputSource::Human, 0.0, 1.0, 12);
        });
        let events = app.take_pointer_events().unwrap();
        assert!(events.iter().filter(|e| e.name == "motion").count() >= 2048);
        app.request(
            dd.0,
            wl_data_device::Request::SetSelection {
                source: None,
                serial: *serial,
            },
        )
        .unwrap();
        app.roundtrip().unwrap();
        human_app.roundtrip().unwrap();
        assert!(human_app.take_event(person_source, "cancelled").is_none());
        let fresh =
            super::primary_selection::select_types(&mut app, primary_manager, primary, &["text/plain"], *serial);
        human_app.roundtrip().unwrap();
        assert!(app.take_event(fresh, "cancelled").is_none());
        assert!(human_app.take_event(person_source, "cancelled").is_some());
        let accepted = human_app.take_event(h_src.0, "cancelled").is_some();
        assert_eq!(
            (reoffered, accepted),
            (true, true),
            "reoffer after refusal, accept the person's delayed write"
        );
    }
}

#[test]
fn clipboard_isolation_across_pointer_keyboard_interleaving_and_op_validation() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));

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
        .find_map(|rest| {
            let id = rest.split('"').next()?;
            rest.contains("TargetTerm").then(|| id.to_string())
        })
        .expect("TargetTerm window id");

    let bad_wait = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-bad-wait","id":"{win_id}","x":30,"y":30,"wait_ms":99999}}"#
    ));
    assert!(bad_wait.contains(r#""code":"invalid_request""#), "{bad_wait}");
    app.roundtrip().unwrap();
    assert!(
        app.take_pointer_events().unwrap().is_empty(),
        "invalid wait_ms must not deliver pointer events"
    );

    let wait_reply = agent.ask(&format!(
        r#"{{"op":"input_wait","thread":"t-waiter","id":"{win_id}","wait_ms":0}}"#
    ));
    assert!(wait_reply.contains(r#""reply":"input_done""#), "{wait_reply}");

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

    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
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
    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));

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

    let bad_wait = agent.ask(&format!(
        r#"{{"op":"input_wait","thread":"t-owner","id":"{win_id}","wait_ms":99999}}"#
    ));
    assert!(bad_wait.contains(r#""code":"invalid_request""#), "{bad_wait}");

    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-owner","id":"{win_id}","wait_ms":5000}}"#
    ));
    agent.taken();
    compositor.with(|state| state.set_yolo_mode(false));
    let cancelled = agent.message();
    assert!(cancelled.contains(r#""code":"not_shared""#), "{cancelled}");
}

#[test]
fn revoke_share_cancels_unowned_input_wait_and_exclusive_layer_click_never_exposes_clipboard() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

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
        .find_map(|rest| {
            let id = rest.split('"').next()?;
            rest.contains("WaitTarget").then(|| id.to_string())
        })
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

    let _shell = setup_drawer(&compositor, &mut shell_control);
    human_press_on_agent(&compositor);
    let grant = ask_reply(
        &mut shell_control,
        &format!(
            r#"{{"op":"grant_share","thread":"t-wait-rev","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
        ),
    );
    assert_eq!(grant, r#"{"reply":"ok"}"#);

    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-wait-rev","id":"{win_id}","wait_ms":5000}}"#
    ));
    agent.taken();
    let revoked = ask_reply(
        &mut shell_control,
        &format!(r#"{{"op":"revoke_share","thread":"t-wait-rev","kind":"use_window","target":"{win_id}"}}"#),
    );
    assert_eq!(revoked, r#"{"reply":"ok"}"#);
    let reply = agent.message_now();
    assert!(
        reply.contains(r#""code":"not_shared""#),
        "revoke_share must cancel unowned input_wait: {reply}"
    );

    human_press_on_agent(&compositor);
    let grant = ask_reply(
        &mut shell_control,
        &format!(
            r#"{{"op":"grant_share","thread":"t-wait-ws","kind":"use_window","target":"{win_id}","scope":"allowance"}}"#
        ),
    );
    assert_eq!(grant, r#"{"reply":"ok"}"#);
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-wait-ws","id":"{win_id}","wait_ms":5000}}"#
    ));
    agent.taken();
    compositor.with(|state| state.show_workspace(2));
    app.redraw(&win, (240, 160), 0xff44_88cc).unwrap();
    app.roundtrip().unwrap();
    let reply = agent.message_now();
    assert!(
        reply.contains(r#""reply":"input_done""#) && reply.contains(r#""drawn":true"#),
        "workspace switch must keep pending input_wait alive and wake on hidden commit: {reply}"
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

    compositor.pointer(10, 10);
    let human_before = compositor.with(|state| state.pointer_position_for_tests());

    let before = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    assert_eq!(before.pixel(wx + 80, wy + 60), Some(win_colour));
    assert_eq!(before.pixel(wx + 3, wy + 3), Some(win_colour));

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

    assert_eq!(
        compositor.with(|state| state.pointer_position_for_tests()),
        human_before,
        "Agent pointer must never move the person's pointer"
    );

    let during = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    assert!(
        shows_agent_pointer(&during, (wx + 80, wy + 60)),
        "the Agent pointer's tip must be drawn at the clicked location"
    );
    let glow = during.pixel(wx + 76, wy + 56).unwrap();
    assert!(
        ![win_colour, crowbar_compositor::FRAME_FOCUSED].contains(&glow),
        "the glow must blend with the window beneath it: {glow:08x}"
    );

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
    assert_ne!(
        during.pixel(10, 10),
        Some(crowbar_compositor::BACKGROUND),
        "person's pointer must remain drawn at its own position"
    );

    let reply2 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-draw","id":"{win_id}","x":180,"y":110}}"#
    ));
    assert!(reply2.contains(r#""reply":"input_done""#), "{reply2}");
    let moved = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    let cleared = |image: &crowbar_compositor::image::Image, (x, y): (i32, i32)| {
        (-20..40).all(|dy| (-20..40).all(|dx| image.pixel(wx + x + dx, wy + y + dy) == Some(win_colour)))
    };
    assert!(
        cleared(&moved, (80, 60)),
        "old Agent pointer position must be cleared after moving"
    );
    assert!(
        shows_agent_pointer(&moved, (wx + 180, wy + 110)),
        "Agent pointer must appear at the new position"
    );
    assert_eq!(
        compositor.with(|state| state.pointer_position_for_tests()),
        human_before
    );

    compositor.with(move |state| {
        let Some(gles) = fulcrum_sys::skip::surfaceless_gles() else {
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

    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-draw"}"#), r#"{"reply":"ok"}"#);
    let after_end = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    assert_eq!(
        after_end.pixel(wx + 3, wy + 3),
        Some(win_colour),
        "standing outline must clear on end_turn"
    );
    assert!(cleared(&after_end, (180, 110)), "Agent pointer must clear on end_turn");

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
    assert!(
        cleared(&after_revoke, (90, 70)),
        "Agent pointer must clear when use share is revoked"
    );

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

    compositor.with(|state| state.set_yolo_mode(true));
    let reply5 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-cap","id":"{win_id}","x":80,"y":60}}"#
    ));
    assert!(reply5.contains(r#""reply":"input_done""#), "{reply5}");
    let cap_sock = agent.harness.lever.create_thread_socket("t-cap").unwrap();
    let mut t_cap = crate::common::capture::ThreadWayland::connect(&cap_sock.path).unwrap();
    let cap_win = t_cap.capture_window(&win_id).expect("window capture under YOLO");
    assert_eq!(
        cap_win.pixel_rgba(3, 3),
        [0x22, 0x33, 0x44, 0xff],
        "window capture must exclude the standing use outline"
    );
    assert_eq!(
        cap_win.pixel_rgba(84, 64),
        [0x22, 0x33, 0x44, 0xff],
        "window capture must exclude the drawn Agent pointer"
    );
    let out_name = compositor.with(|state| state.outputs()[0].name.clone());
    let cap_disp = t_cap.capture_display(&out_name).expect("display capture under YOLO");
    assert_eq!(
        cap_disp.pixel_rgba((wx + 3) as u32, (wy + 3) as u32),
        [0x22, 0x33, 0x44, 0xff],
        "display capture must exclude the standing use outline"
    );
    assert_eq!(
        cap_disp.pixel_rgba((wx + 84) as u32, (wy + 64) as u32),
        [0x22, 0x33, 0x44, 0xff],
        "display capture must exclude the drawn Agent pointer"
    );
}

#[test]
fn the_agents_click_is_at_the_drawn_tip_at_each_scale_and_the_pointer_takes_no_input() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let colour = 0xff22_3344;
    app.open_toplevel("Clicked", "foot", (300, 200), colour).unwrap();
    app.roundtrip().unwrap();
    compositor.with(|state| state.set_yolo_mode(true));

    for (scale, click) in [
        (120, (81, 61)),
        (126, (90, 70)),
        (138, (77, 63)),
        (180, (83, 65)),
        (240, (121, 77)),
    ] {
        compositor.with(move |state| {
            let output = state.outputs()[0].number;
            state.set_output_scale(output, scale).unwrap();
        });
        app.roundtrip().unwrap();
        app.take_pointer_events().unwrap();
        let snap = agent.ask(r#"{"op":"snapshot"}"#);
        let window = first_window_id(&snap);
        let (wx, wy, ..) = parse_window_rect(&snap, &window);
        let (x, y) = click;
        let reply = agent.ask(&format!(
            r#"{{"op":"input_click","thread":"t-tip","id":"{window}","x":{x},"y":{y}}}"#
        ));
        assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
        app.roundtrip().unwrap();
        let heard = app.take_pointer_events().unwrap();
        let mut moves = heard.iter().filter(|event| matches!(event.name, "enter" | "motion"));
        let clicked = moves.next_back().map(|event| match event.args[event.args.len() - 2..] {
            [Arg::Fixed(x), Arg::Fixed(y)] => (x.to_f64(), y.to_f64()),
            _ => panic!("{event:?}"),
        });
        assert_eq!(
            clicked,
            Some((f64::from(x), f64::from(y))),
            "{scale}: the app heard the click"
        );

        let screen = compositor.screen(0);
        let pixel = |at: i32| (f64::from(at) * f64::from(scale) / 120.).round() as i32;
        let (px, py) = (pixel(wx + x), pixel(wy + y));
        assert_eq!(screen.pixel(px, py), Some(AGENT_POINTER_OUTLINE), "{scale}: the tip");
        let past = screen.pixel(px - 1, py - 1).unwrap();
        assert!(
            past & 0x00ff_0000 < 0x0080_0000,
            "{scale}: only glow is past it, not {past:08x}"
        );

        assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-tip"}"#), r#"{"reply":"ok"}"#);
    }
    let mut above = compositor.app();
    above.listen_to_pointer().unwrap();
    above.open_toplevel("Above", "viewer", (300, 200), 0xff44_5566).unwrap();
    above.roundtrip().unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let below = (0..2)
        .map(|index| nth_window_id(&snap, index))
        .find(|id| parse_window_rect(&snap, id).0 == 48)
        .unwrap();
    let reply = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-tip","id":"{below}","x":160,"y":120}}"#
    ));
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
    above.take_pointer_events().unwrap();
    let (wx, wy, ..) = parse_window_rect(&snap, &below);
    compositor.pointer(wx + 165, wy + 125);
    let heard = above.take_pointer_events().unwrap();
    assert!(
        heard.iter().any(|event| event.name == "enter"),
        "the window under the Agent's pointer must hear the person's: {heard:?}"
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
    let (cw, ch) = compositor.with(|state| state.outputs()[0].logical_size());
    cover_app.redraw(&cover_win, (cw, ch), 0xff10_1010).unwrap();
    cover_app.roundtrip().unwrap();

    app.take_pointer_events().unwrap();
    app.take_keys().unwrap();
    hold_pace(&compositor, true);
    let fast_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-pace","id":"{win_id}","x":40,"y":40}}"#
    ));
    assert!(fast_click.contains(r#""reply":"input_done""#), "{fast_click}");
    let fast_type = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-pace","id":"{win_id}","text":"fast typing!"}}"#
    ));
    hold_pace(&compositor, false);
    assert!(fast_type.contains(r#""reply":"input_done""#), "{fast_type}");
    app.roundtrip().unwrap();
    let fast_keys = app.take_keys().unwrap();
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

    let pwait_sock = agent.harness.lever.create_thread_socket("t-pwait").unwrap();
    let mut t_pwait = crate::common::capture::ThreadWayland::connect(&pwait_sock.path).unwrap();
    let started = Instant::now();
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-pwait","id":"{win_id}","text":"abcdefghij","wait_ms":5000}}"#
    ));
    std::thread::sleep(Duration::from_millis(50));
    app.redraw(&win, (260, 180), 0xff33_4455).unwrap();

    let mut total_pressed = 0usize;
    let deadline = Instant::now() + WAIT;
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

    app.redraw(&win, (260, 180), 0xffcc_3322).unwrap();
    let reply = agent.message();
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
    assert!(reply.contains(r#""drawn":true"#), "{reply}");
    let cap = t_pwait.capture_window(&win_id).expect("post-typing Wayland capture");
    assert_eq!(
        cap.pixel_rgba(cap.width / 2, cap.height / 2),
        [0xcc, 0x33, 0x22, 0xff],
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

    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-dnd","id":"{win_id}","from_x":40,"from_y":10,"to_x":240,"to_y":10}}"#
    ));

    let press_serial = step_until_press(&compositor, &mut app);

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
    const ICON: u32 = 0xff12_fa34;
    let icon = app.create_surface().unwrap();
    let painted = app.shm_buffer((32, 32), ICON).unwrap();
    app.request(
        dd.0,
        wl_data_device::Request::StartDrag {
            source: Some(ObjectId(src.0)),
            origin: ObjectId(win.surface),
            icon: Some(ObjectId(icon)),
            serial: press_serial,
        },
    )
    .unwrap();
    app.request(
        icon,
        fulcrum_wire::protocol::wayland::wl_surface::Request::Offset { x: 0, y: -24 },
    )
    .unwrap();
    app.show(icon, Some(&painted)).unwrap();
    app.roundtrip().unwrap();
    let rect = compositor.with(|state| state.window_rects()[0]);
    let screen = compositor.screen(0);
    let icon_on_row = |y| (rect.x..rect.x + rect.width).any(|x| screen.pixel(x, y) == Some(ICON));
    assert!(icon_on_row(rect.y + 5));
    assert!(!icon_on_row(rect.y - 5));

    let mut enter = None;
    step_until(&compositor, &mut app, |app| {
        app.roundtrip().unwrap();
        enter = app
            .take_event(dd.0, "enter")
            .and_then(|event| match event.args.as_slice() {
                [Arg::Uint(serial), _, _, _, Arg::Object(Some(offer))] => Some((*serial, *offer)),
                _ => None,
            });
        enter.is_some()
    });
    let (enter_serial, offer) = enter.expect("Agent drag must enter wl_data_device target");
    app.request(
        offer.0,
        fulcrum_wire::protocol::wayland::wl_data_offer::Request::Accept {
            serial: enter_serial,
            mime_type: Some("text/plain".into()),
        },
    )
    .unwrap();
    app.request(
        offer.0,
        fulcrum_wire::protocol::wayland::wl_data_offer::Request::SetActions {
            dnd_actions: wl_data_device_manager::dnd_action::COPY,
            preferred_action: wl_data_device_manager::dnd_action::COPY,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    hold_pace(&compositor, false);

    let mut saw_drop = false;
    let mut saw_dnd_performed = false;
    let dnd_deadline = Instant::now() + WAIT;
    while (!saw_drop || !saw_dnd_performed) && Instant::now() < dnd_deadline {
        app.roundtrip().unwrap();
        saw_drop |= app.take_event(dd.0, "drop").is_some();
        saw_dnd_performed |= app.take_event(src.0, "dnd_drop_performed").is_some();
        if !saw_drop || !saw_dnd_performed {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    let reply = agent.message();
    assert!(reply.contains(r#""reply":"input_done""#), "{reply}");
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

    let before_list = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(!before_list.contains(r#""active_uses""#), "{before_list}");

    let click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-mark","id":"{win_id}","x":60,"y":60}}"#
    ));
    assert!(click.contains(r#""reply":"input_done""#), "{click}");
    let during_list = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        during_list.contains(&format!(r#""active_uses":[{{"thread":"t-mark","window":"{win_id}"}}]"#)),
        "expected active_uses in list_shares while Agent uses window: {during_list}"
    );

    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-mark","id":"{win_id}","from_x":40,"from_y":40,"to_x":300,"to_y":200}}"#
    ));
    step_until_press(&compositor, &mut app);

    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-mark","kind":"use_window","target":"{win_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let drag_reply = agent.message();
    hold_pace(&compositor, false);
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

    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-dnd-rev","id":"{win_id}","from_x":40,"from_y":40,"to_x":340,"to_y":240}}"#
    ));
    let press_serial = step_until_press(&compositor, &mut app);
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
    hold_pace(&compositor, false);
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

    compositor.with(|state| state.set_yolo_mode(true));
    // Park pointer at top-left so the next click glides.
    let park = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-mid","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park.contains(r#""reply":"input_done""#), "{park}");
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-mid","id":"{win_id}","x":200,"y":150}}"#
    ));
    step_until_motion(&compositor, &mut app);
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
    hold_pace(&compositor, false);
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

    let win_before = compositor.with(|state| state.window_rects()[0]);
    let grab_x = win_before.x + 80;
    let grab_y = win_before.y + 80;
    compositor.pointer(grab_x, grab_y);
    compositor.key(125 /* KEY_LEFTMETA */, true);
    compositor.with(|state| state.pointer_button(0x110 /* BTN_LEFT */, true, 1));
    compositor.pointer(grab_x + out1_w, grab_y);
    compositor.with(|state| state.pointer_button(0x110, false, 2));
    compositor.key(125, false);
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

    let park = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-mc","id":"{win_id}","x":300,"y":200}}"#
    ));
    assert!(park.contains(r#""reply":"input_done""#), "{park}");
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-mc","id":"{win_id}","x":300,"y":200,"count":2}}"#
    ));
    agent.taken();
    let first_click = app.take_pointer_events().unwrap();
    let buttons = |state: u32| {
        first_click
            .iter()
            .filter(|e| e.name == "button" && matches!(e.args.as_slice(), [_, _, _, Arg::Uint(at)] if *at == state))
            .count()
    };
    assert_eq!(
        (buttons(1), buttons(0)),
        (1, 1),
        "expected click 1 alone before moving human pointer: {first_click:?}"
    );
    compositor.pointer(wx + 20, wy + 20);
    hold_pace(&compositor, false);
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

    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-mc"}"#), r#"{"reply":"ok"}"#);
    let park2 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-shrink","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park2.contains(r#""reply":"input_done""#), "{park2}");
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-shrink","id":"{win_id}","x":350,"y":250}}"#
    ));
    step_until_motion(&compositor, &mut app);
    app.redraw(&win, (120, 100), 0xff22_3344).unwrap();
    app.roundtrip().unwrap();
    hold_pace(&compositor, false);
    let shrink_reply = agent.message();
    assert!(
        shrink_reply.contains(r#""code":"invalid_request""#),
        "shrinking window mid-glide must refuse out-of-bounds dest, got: {shrink_reply}"
    );
    app.redraw(&win, (400, 300), 0xff22_3344).unwrap();
    app.roundtrip().unwrap();

    assert_eq!(
        agent.ask(r#"{"op":"end_turn","thread":"t-shrink"}"#),
        r#"{"reply":"ok"}"#
    );
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-ws","id":"{win_id}","from_x":40,"from_y":40,"to_x":340,"to_y":240}}"#
    ));
    let press_serial = step_until_press(&compositor, &mut app);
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
    hold_pace(&compositor, false);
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

    let park3 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-lock","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park3.contains(r#""reply":"input_done""#), "{park3}");
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-lock","id":"{win_id}","x":340,"y":240}}"#
    ));
    step_until_motion(&compositor, &mut app);
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let lock_reply = agent.message();
    hold_pace(&compositor, false);
    assert!(lock_reply.contains(r#""code":"locked""#), "{lock_reply}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-lock"}"#), r#"{"reply":"ok"}"#);

    let mut app2 = compositor.app();
    let _win2 = app2
        .open_toplevel("SiblingWin", "viewer", (260, 200), 0xff44_5566)
        .unwrap();
    app2.roundtrip().unwrap();
    // Default +32/+32 cascade overlaps (wx+200, wy+150) while leaving top-left visible.
    let click_overlap = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-z","id":"{win_id}","x":200,"y":150}}"#
    ));
    assert!(click_overlap.contains(r#""reply":"input_done""#), "{click_overlap}");
    let frame = compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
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
    assert!(
        shows_agent_pointer(&frame, (wx + 200, wy + 150)),
        "Agent pointer must remain visible above a partially overlapping sibling window"
    );

    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-z"}"#), r#"{"reply":"ok"}"#);
    let park4 = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-close","id":"{win_id}","x":20,"y":20}}"#
    ));
    assert!(park4.contains(r#""reply":"input_done""#), "{park4}");
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-close","id":"{win_id}","x":340,"y":240}}"#
    ));
    step_until_motion(&compositor, &mut app);
    drop(app);
    let close_reply = agent.message();
    hold_pace(&compositor, false);
    assert!(close_reply.contains(r#""code":"not_found""#), "{close_reply}");
}

#[test]
fn paced_drag_restores_grabbed_focus_and_fullscreen_use_keeps_focus_frame() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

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

    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_drag","thread":"t-grab","id":"{shared_id}","from_x":20,"from_y":20,"to_x":240,"to_y":160}}"#
    ));
    step_until_press(&compositor, &mut app);
    compositor.pointer(ox + ow - 15, oy + oh - 15);
    hold_pace(&compositor, false);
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

    app.request(
        win_shared.toplevel,
        fulcrum_wire::protocol::xdg_shell::xdg_toplevel::Request::SetFullscreen { output: None },
    )
    .unwrap();
    let (cw, ch) = compositor.with(|state| state.outputs()[0].logical_size());
    app.redraw(&win_shared, (cw, ch), 0xff22_3344).unwrap();
    app.roundtrip().unwrap();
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
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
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

    app.take_keys().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{main_id}","text":"abcdefghijklmnopqrstuvwxyz"}}"#
    ));
    step_until(&compositor, &mut app, |app| presses(app) > 0);

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 45, true, 20);
        state.handle_key_from(InputSource::Human, 45, false, 21);
    });
    let aborted = agent.message();
    hold_pace(&compositor, false);
    assert!(
        aborted.contains(r#""reply":"error""#) && aborted.contains(r#""code":"stepped_in""#),
        "in-flight paced typing must abort immediately with stepped_in: {aborted}"
    );

    let held = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"c"}}"#
    ));
    assert!(
        held.contains(r#""reply":"error""#) && held.contains(r#""code":"stepped_in""#),
        "Agent input during quiet period must be refused with stepped_in: {held}"
    );

    let waited = agent.ask(&format!(
        r#"{{"op":"input_wait","thread":"t-1","id":"{main_id}","wait_ms":0}}"#
    ));
    assert!(
        waited.contains(r#""reply":"input_done""#),
        "input_wait must remain allowed during human hold: {waited}"
    );

    let t1_sock = agent.harness.lever.create_thread_socket("t-1").unwrap();
    let mut t1 = crate::common::capture::ThreadWayland::connect(&t1_sock.path).unwrap();
    let cap = t1
        .capture_window(&main_id)
        .expect("window capture must remain allowed during human hold");
    assert!(cap.width > 0 && cap.height > 0);

    let other_ok = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{other_id}","key":"d"}}"#
    ));
    assert!(
        other_ok.contains(r#""reply":"input_done""#),
        "human hold in MainTerm must not affect unrelated OtherApp: {other_ok}"
    );

    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
    let resumed = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{main_id}","key":"e"}}"#
    ));
    assert!(
        resumed.contains(r#""reply":"input_done""#),
        "Agent input must resume after quiet period elapses: {resumed}"
    );

    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"focus_window","id":"{sibling_id}"}}"#),
        ),
        r#"{"reply":"ok"}"#
    );
    let snap2 = agent.ask(r#"{"op":"snapshot"}"#);
    let (sx, sy, _, _) = parse_window_rect(&snap2, &sibling_id);
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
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

    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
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

    app_a.take_keys().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_a_id}","text":"abcdefghijklmnopqrstuvwxyz"}}"#
    ));
    step_until(&compositor, &mut app_a, |app| presses(app) > 0);

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 125, true, 50);
        state.handle_key_from(InputSource::Human, 1, true, 51);
        state.handle_key_from(InputSource::Human, 1, false, 52);
        state.handle_key_from(InputSource::Human, 125, false, 53);
    });

    let aborted = agent.message();
    hold_pace(&compositor, false);
    assert!(
        aborted.contains(r#""reply":"error""#) && aborted.contains(r#""code":"stopped""#),
        "Super+Escape must abort in-flight paced input with stopped: {aborted}"
    );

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

    let ref_a = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_a_id}","key":"a"}}"#
    ));
    let ref_b = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-2","id":"{win_b_id}","key":"b"}}"#
    ));
    assert!(ref_a.contains(r#""code":"stopped""#), "{ref_a}");
    assert!(ref_b.contains(r#""code":"stopped""#), "{ref_b}");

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

    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    drop(agent);
    let mut agent = agent_connect(&compositor);
    let deadline = Instant::now() + WAIT;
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

    let person_refused = agent.ask(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    assert!(
        person_refused.contains(r#""code":"not_shared""#),
        "person clipboard must still require Clipboard Share: {person_refused}"
    );

    agent.send(r#"{"op":"read_clipboard","thread":"t-1","source":"agent"}"#);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"revoke_share","thread":"t-1","kind":"clipboard"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let read_clip_handle = std::thread::spawn(move || {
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

    let other_clip = agent.ask(r#"{"op":"read_clipboard","thread":"t-2","source":"agent"}"#);
    assert!(
        other_clip.contains(r#""empty":true"#),
        "t-2 must not see t-1's or person's clipboard: {other_clip}"
    );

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
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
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

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 45, true, 10);
        state.handle_key_from(InputSource::Human, 45, false, 11);
    });
    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));

    compositor.with(|state| state.handle_key_from(InputSource::Human, 1, false, 12));
    let reply = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"a"}}"#));
    assert!(
        reply.contains(r#""reply":"input_done""#),
        "a release after the hold expired must not hold the Agent again: {reply}"
    );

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

    compositor.with(|state| state.handle_key_from(InputSource::Human, 14, true, 20));
    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 14, false, 21));
    let after_long_press = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"b"}}"#));
    assert!(
        after_long_press.contains(r#""code":"stepped_in""#),
        "letting go of a long press must start the quiet period again: {after_long_press}"
    );
    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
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
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
    let mut pair = pair(&compositor);
    pair.paster.listen_to_pointer().unwrap();
    pair.paster.roundtrip().unwrap();

    pair.start_drag(&compositor, dnd_action::COPY, None);
    let (serial, offer) = pair.drag_to_paster(&compositor);
    accept_drag(&mut pair.paster, serial, offer);
    release_drag_button(&compositor);
    pair.paster.roundtrip().unwrap();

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
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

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

    drop(first);
    let deadline = Instant::now() + WAIT;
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
    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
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

    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
    let during_move = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"a"}}"#));
    assert!(
        during_move.contains(r#""reply":"input_done""#),
        "a move must not hold the Agent for its whole length: {during_move}"
    );

    compositor.with(|state| state.set_human_hold_duration(LONG_HOLD));
    compositor.pointer(x + 60, y + 60);
    compositor.with(|state| state.pointer_button_from(InputSource::Human, 0x110, false, 2));
    let after_move = agent.ask(&format!(r#"{{"op":"input_key","thread":"t-1","id":"{id}","key":"b"}}"#));
    assert!(
        after_move.contains(r#""reply":"input_done""#),
        "letting go of a move must not hold the Agent: {after_move}"
    );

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
    compositor.with(|state| state.set_human_hold_duration(Duration::ZERO));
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

    app.roundtrip().unwrap();
    idle_app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "enter");
    let _ = idle_app.take_event(idle_win.surface, "enter");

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

    let t1_sock = agent.harness.lever.create_thread_socket("t-1").unwrap();
    let mut t1 = crate::common::capture::ThreadWayland::connect(&t1_sock.path).unwrap();
    let ro_sock = agent.harness.lever.create_thread_socket("t-ro").unwrap();
    let mut t_ro = crate::common::capture::ThreadWayland::connect(&ro_sock.path).unwrap();

    let (display_frames_before, _) = compositor.wait_until_still();
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":320,"y":120,"wait_ms":5000}}"#
    ));
    let deadline = Instant::now() + WAIT;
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
    assert!(
        saw_release,
        "hidden window must receive Agent click at full speed, with no glide wait"
    );
    assert!(
        app.take_event(win.surface, "enter").is_some(),
        "hidden window driven by the Agent must receive wl_surface.enter"
    );
    assert!(
        app.frames_done > app_frames_before,
        "hidden window driven by the Agent must have its pending frame callback answered"
    );

    // Mimic GTK/GPUI/Chromium: request a frame callback before rendering.
    let frames_after_first = app.frames_done;
    app.commit_unchanged(win.surface).unwrap();
    let cb_deadline = Instant::now() + WAIT;
    while app.frames_done == frames_after_first && Instant::now() < cb_deadline {
        app.wait_for_events(Duration::from_millis(50)).unwrap();
    }
    assert!(
        app.frames_done > frames_after_first,
        "off-screen window must continue receiving frame callbacks while driven"
    );
    app.redraw(&win, (400, 260), 0xff22_cc44).unwrap();
    let click_reply = agent.message();
    assert!(
        click_reply.contains(r#""reply":"input_done""#) && click_reply.contains(r#""drawn":true"#),
        "wait-for-draw on hidden window must wake on new buffer commit: {click_reply}"
    );
    let cap = t1.capture_window(&win_id).expect("capture hidden window after redraw");
    assert_eq!((cap.width, cap.height), (400, 260));
    assert_eq!(
        cap.pixel_rgba(cap.width / 2, cap.height / 2),
        [0x22, 0xcc, 0x44, 0xff],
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

    app.take_keys().unwrap();
    let text_reply = agent.ask(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#
    ));
    hold_pace(&compositor, false);
    assert!(text_reply.contains(r#""reply":"input_done""#), "{text_reply}");
    app.roundtrip().unwrap();
    let pressed_count = app
        .take_keys()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e, crowbar_probe::KeyEvent::Key { pressed: true, .. }))
        .count();
    assert_eq!(pressed_count, 32, "all 32 characters must reach the hidden window");

    assert_frames_paced_off_screen(&mut app, win.surface);
    assert_eq!(
        compositor.drawing().0,
        display_frames_before,
        "off-screen busy client must not redraw physical displays"
    );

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
    assert!(
        shows_agent_pointer(&screen, (wx + 320, wy + 120)),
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

    app.take_keys().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_text","thread":"t-1","id":"{win_id}","text":"{}"}}"#,
        "c".repeat(60)
    ));
    let mut mid_pressed = 0;
    step_until(&compositor, &mut app, |app| {
        mid_pressed += presses(app);
        mid_pressed > 0
    });
    assert!(mid_pressed < 60, "typing on a visible workspace must be paced");
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    step_pace(&compositor);
    let mid_reply = agent.message_now();
    hold_pace(&compositor, false);
    assert!(
        mid_reply.contains(r#""reply":"input_done""#),
        "switching workspace mid-typing must finish at full speed: {mid_reply}"
    );
    mid_pressed += presses(&mut app);
    assert_eq!(mid_pressed, 60, "all 60 characters must arrive across mid-burst switch");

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

    let ro_cap = t_ro.capture_window(&win_id).expect("read-only capture on hidden W1");
    assert_eq!((ro_cap.width, ro_cap.height), (400, 260));
    let nudge_deadline = Instant::now() + WAIT;
    while app.frames_done == quiet_frames && Instant::now() < nudge_deadline {
        app.wait_for_events(Duration::from_millis(50)).unwrap();
    }
    assert_eq!(
        app.frames_done,
        quiet_frames + 1,
        "read-only window capture must advance one pending frame callback"
    );
    app.commit_unchanged(win.surface).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(120));
    app.roundtrip().unwrap();
    assert_eq!(
        app.frames_done,
        quiet_frames + 1,
        "read-only window capture must not leave hidden workspace spinning"
    );

    compositor.with(|s| s.set_yolo_mode(true));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert!(matches!(
        t_ro.capture_window(&win_id),
        Err(crate::common::capture::CaptureFailure::NotListed)
    ));
    let locked_inp = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-1","id":"{win_id}","key":"a"}}"#
    ));
    assert!(locked_inp.contains(r#""code":"locked""#), "{locked_inp}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    let unlocked_cap = t_ro.capture_window(&win_id).expect("capture works again after unlock");
    assert_eq!((unlocked_cap.width, unlocked_cap.height), (400, 260));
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

    let mut back_app = compositor.app();
    back_app.listen_to_pointer().unwrap();
    let pres = back_app.bind(wp_presentation::NAME, 2).unwrap();
    let back_win = back_app
        .open_toplevel("BackWin", "foot", (360, 260), 0xff10_2040)
        .unwrap();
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

    human_press_on_agent(&compositor);
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-disp","kind":"use_display","scope":"allowance","target":"TEST-1"}"#,
        ),
        r#"{"reply":"ok"}"#
    );

    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    let mut w2_app = compositor.app();
    let _w2_win = w2_app
        .open_toplevel("VisibleW2", "viewer", (600, 500), 0xff20_2020)
        .unwrap();

    let disp_sock = agent.harness.lever.create_thread_socket("t-disp").unwrap();
    let mut t_disp = crate::common::capture::ThreadWayland::connect(&disp_sock.path).unwrap();
    let cap = t_disp
        .capture_window(&back_id)
        .expect("hidden-workspace window capture");
    assert_eq!((cap.width, cap.height), (360, 260));
    assert_eq!(
        cap.pixel_rgba(50, 50),
        [0xee, 0x88, 0x22, 0xff],
        "off-workspace window capture must render mapped popups"
    );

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
    let deadline = Instant::now() + WAIT;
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
        assert!(
            matches!(
                t_disp.capture_window(target_id),
                Err(crate::common::capture::CaptureFailure::NotListed)
            ),
            "W1-pinned use_display must refuse window capture on {label}"
        );
        let click_denied = agent.ask(&format!(
            r#"{{"op":"input_click","thread":"t-disp","id":"{target_id}","x":30,"y":30}}"#
        ));
        assert!(
            click_denied.contains(r#""code":"not_shared""#),
            "W1-pinned use_display must refuse input_click on {label}: {click_denied}"
        );
    }
    assert!(
        matches!(
            t_disp.capture_display("TEST-1"),
            Err(crate::common::capture::CaptureFailure::SessionStopped)
        ),
        "W1-pinned use_display must refuse display capture while W2 is showing"
    );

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

    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );
    let disp_cap_w1 = t_disp
        .capture_display("TEST-1")
        .expect("W1-pinned use_display must allow display capture when back on W1");
    assert!(disp_cap_w1.width > 0 && disp_cap_w1.height > 0);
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
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-disp","id":"{cover_id}","wait_ms":5000}}"#
    ));
    agent.taken();
    compositor.chord(&[125, 42, 4]); // Super+Shift+3
    let wait_cancelled = agent.message_now();
    assert!(
        wait_cancelled.contains(r#""code":"not_shared""#)
            && wait_cancelled.contains("window left the shared display or workspace"),
        "moving CoverWin off W1 must immediately cancel unowned input_wait: {wait_cancelled}"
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
    let unlock_deadline = Instant::now() + WAIT;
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
    assert_frames_paced_off_screen(&mut app, win.surface);
    assert_eq!(
        compositor.drawing().0,
        frames_before_busy,
        "off-screen busy client after rapid toggles must not wake physical displays"
    );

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

    let _ = app.take_event(win.surface, "enter");
    let _ = app.take_event(win.surface, "leave");
    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-1","id":"{win_id}","wait_ms":80}}"#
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
    // Park pointer at (10, 10) so the next click triggers a long paced glide.
    let prime = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":10,"y":10}}"#
    ));
    assert!(prime.contains(r#""reply":"input_done""#), "{prime}");
    app.take_pointer_events().unwrap();
    hold_pace(&compositor, true);
    agent.send(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{win_id}","x":390,"y":230}}"#
    ));
    step_until_motion(&compositor, &mut app);
    compositor.chord(&[125, 42, 3]); // Super+Shift+2
    step_pace(&compositor);
    let glide_reply = agent.message_now();
    hold_pace(&compositor, false);
    assert!(
        glide_reply.contains(r#""reply":"input_done""#),
        "moving an owned window off-workspace mid-glide must finish at full speed: {glide_reply}"
    );
    let moved_snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        moved_snap.contains(r#""workspace":2"#),
        "WorkWin must now reside on workspace 2: {moved_snap}"
    );

    app.roundtrip().unwrap();
    let _ = app.take_event(win.surface, "leave");
    drop(agent);
    let disc_deadline = Instant::now() + WAIT;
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
        r#"{{"op":"input_click","thread":"t-c","id":"{win_id}","x":40,"y":40}}"#
    ));
    assert!(hid_click.contains(r#""reply":"input_done""#), "{hid_click}");
    let vis_click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-c","id":"{vis_id}","x":40,"y":40}}"#
    ));
    assert!(vis_click.contains(r#""reply":"input_done""#), "{vis_click}");
    let (frames_before_close, passes_before_close) = compositor.wait_until_still();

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

    agent.send(&format!(
        r#"{{"op":"input_wait","thread":"t-sub","id":"{win_id}","wait_ms":5000}}"#
    ));
    agent.taken();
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

#[test]
fn a_surface_that_maps_under_the_persons_still_pointer_leaves_an_agents_pointer_alone() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    compositor.with(|state| state.set_yolo_mode(true));
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let window = app.open_toplevel("TargetApp", "foot", (240, 180), 0xff44_5566).unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = first_window_id(&snap);
    let rect = snap.split(r#""rect":{"x":"#).nth(1).unwrap();
    let rx: i32 = rect.split(',').next().unwrap().parse().unwrap();
    let ry: i32 = rect
        .split(r#""y":"#)
        .nth(1)
        .unwrap()
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    compositor.pointer(rx + 24, ry + 24);
    let click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-hold","id":"{win_id}","x":150,"y":120}}"#
    ));
    assert!(click.contains(r#""reply":"input_done""#), "{click}");
    app.take_pointer_events().unwrap();

    let subsurface = app.open_subsurface(&window, (100, 100), 0xff00_ff00).unwrap();
    let names = |app: &mut crowbar_probe::Client| -> Vec<&'static str> {
        app.take_pointer_events().unwrap().into_iter().map(|e| e.name).collect()
    };
    let crossed = names(&mut app);
    assert!(
        !crossed.contains(&"leave") && !crossed.contains(&"enter"),
        "a surface mapping under the person's still pointer took the client from the Agent: {crossed:?}"
    );

    compositor.with(|state| state.pointer_button(0x110, true, 10));
    let clicked = app.take_pointer_events().unwrap();
    let entered = clicked
        .iter()
        .find(|event| event.name == "enter")
        .map(|event| &event.args[1]);
    assert!(
        matches!(entered, Some(fulcrum_wire::Arg::Object(Some(fulcrum_wire::ObjectId(id)))) if *id == subsurface),
        "the person's click did not enter the new surface: {clicked:?}"
    );
    let clicked: Vec<&str> = clicked.iter().map(|event| event.name).collect();
    let enter = clicked.iter().position(|name| *name == "enter");
    let button = clicked.iter().position(|name| *name == "button");
    assert!(
        enter.is_some() && enter < button,
        "the person's click did not reach the new surface: {clicked:?}"
    );
}

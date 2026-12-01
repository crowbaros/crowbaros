//! The Harness's socket on Fulcrum (ADR 0035): shared framing, person's UID
//! alone, a new connection replacing the old one, and the snapshot that serves
//! as desktop context.

use std::{io::Write, time::Duration};

use crowbar_compositor::agent::{AGENT_APP_ID, AGENT_NAMESPACE, MARK_NAMESPACE};
use crowbar_probe::{KeyEvent, LayerRequest};
use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
    anchor::{BOTTOM, RIGHT, TOP},
    keyboard_interactivity::{NONE as NO_KEYBOARD, ON_DEMAND},
};

use crate::common::{
    Compositor, OUTPUT_SIZE, another_uid,
    control::{Control, VERSION},
    own_uid,
};

const OVERLAY: u32 = 3;

fn agent_connect(compositor: &Compositor) -> Control {
    Control::at(&compositor.dir.join("agent"))
}

fn open_window(compositor: &Compositor, app_id: &str, title: &str) -> crowbar_probe::Client {
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    client.open_toplevel(title, app_id, (200, 100), 0xffc0_2020).unwrap();
    client
}

#[test]
fn the_harness_socket_speaks_shared_framing_and_refuses_bad_versions() {
    let compositor = Compositor::start();
    for bad in [
        r#"{"op":"snapshot"}"#,
        r#"{"version":2}"#,
        r#"{"version":0}"#,
        r#"{"version":"1"}"#,
        r#"{"version":1,"op":"snapshot"}"#,
        "not json",
        "",
    ] {
        let mut peer = Control::silent(&compositor.dir.join("agent"));
        peer.send(bad);
        assert!(peer.closed_without_a_word(), "{bad:?} was not refused");
    }

    // Oversized frame closes the connection as soon as its length is read.
    let mut too_long = Control::silent(&compositor.dir.join("agent"));
    too_long.stream.write_all(&[0, 0, 0x10, 0x01]).unwrap();
    assert!(too_long.closed_without_a_word());

    // A valid peer gets version 1 and answers snapshot.
    let mut agent = agent_connect(&compositor);
    let reply = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(reply.starts_with(r#"{"reply":"snapshot","#), "{reply}");
}

#[test]
fn the_harness_socket_refuses_any_user_id_but_the_persons() {
    // Our process has the shell's user ID, not the person's (apps_uid).
    let compositor = Compositor::start_trusting(own_uid(), another_uid());
    let mut peer = Control::silent(&compositor.dir.join("agent"));
    let _ = peer.try_send(VERSION);
    assert!(
        peer.closed_without_a_word(),
        "a peer without the person's user ID was answered on the Harness's socket"
    );
}

#[test]
fn a_new_harness_connection_replaces_the_old_one() {
    let compositor = Compositor::start();
    let mut first = agent_connect(&compositor);
    assert!(first.ask(r#"{"op":"snapshot"}"#).starts_with(r#"{"reply":"snapshot","#));

    // Connecting a second peer from the person's UID replaces the first.
    let mut second = agent_connect(&compositor);
    assert!(
        first.closed_without_a_word(),
        "the old Harness connection was not closed when a new one connected"
    );
    assert!(
        second
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot","#)
    );
}

#[test]
fn the_harness_snapshot_lists_active_window_windows_by_workspace_and_displays() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("DP-1", OUTPUT_SIZE, 60_000);
        state.add_output("HDMI-A-1", (1920, 1080), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut shell = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let _first = open_window(&compositor, "foot", "~");
    assert_eq!(shell.ask(r#"{"op":"focus_workspace","id":2}"#), r#"{"reply":"ok"}"#);
    let _second = open_window(&compositor, "com.crowbaros.StudioSettings", "Studio Settings");

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.starts_with(r#"{"reply":"snapshot","workspace":2,"#), "{snap}");
    assert!(snap.contains(r#""locked":false"#), "{snap}");
    assert!(snap.contains(r#""app_id":"foot","title":"~","workspace":1"#), "{snap}");
    assert!(
        snap.contains(r#""app_id":"com.crowbaros.StudioSettings","title":"Studio Settings","workspace":2"#),
        "{snap}"
    );
    // Active points to the window on workspace 2 with the keyboard.
    assert!(!snap.contains(r#""active":null"#), "{snap}");
    // Displays are included.
    assert!(snap.contains(r#""name":"DP-1","width":1280,"height":800,"#), "{snap}");
    assert!(
        snap.contains(r#""name":"HDMI-A-1","width":1920,"height":1080,"#),
        "{snap}"
    );
    // No shell events are pushed to the Harness socket.
    assert_eq!(agent.frame_within(Duration::from_millis(150)), None);
}

#[test]
fn the_harness_snapshot_keeps_the_active_window_while_the_agents_surface_has_the_keyboard() {
    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let _foot = open_window(&compositor, "foot", "work-terminal");
    let before = agent.ask(r#"{"op":"snapshot"}"#);
    let active_id = before
        .split(r#""active":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("foot should be active before summoning")
        .to_string();

    // Open the Agent's surface and give it the keyboard, as the shell does on Super+Space.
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
    assert_eq!(shell_control.ask(r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    assert!(
        shell
            .take_keys()
            .unwrap()
            .into_iter()
            .any(|e| matches!(e, KeyEvent::Enter { .. })),
        "Agent's surface did not take the keyboard"
    );

    // The shell's snapshot has active:null (the drawer holds focus), while
    // the Harness's snapshot still names foot as the window with the keyboard.
    let shell_snap = shell_control.ask(r#"{"op":"snapshot"}"#);
    assert!(shell_snap.contains(r#""active":null"#), "{shell_snap}");
    let agent_snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        agent_snap.contains(&format!(r#""active":"{active_id}""#)),
        "expected {active_id} to stay active while the drawer has focus: {agent_snap}"
    );
}

/// Popped out into a window, the Agent's surface is still no part of the
/// desktop context: the Harness's snapshot names the window that had the
/// keyboard before it, and leaves the Agent's window out of the list. An
/// app's window with the same app ID is listed like any other.
#[test]
fn the_harness_snapshot_leaves_out_the_agents_window_and_keeps_the_window_before_it_active() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);

    let _foot = open_window(&compositor, "foot", "work-terminal");
    let before = agent.ask(r#"{"op":"snapshot"}"#);
    let active_id = before
        .split(r#""active":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("foot should be active before the Agent's window opens")
        .to_string();

    let mut shell = compositor.shell();
    let _window = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 200), 0xff10_2030)
        .unwrap();
    shell.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        snap.contains(&format!(r#""active":"{active_id}""#)),
        "expected {active_id} to stay active while the Agent's window has the keyboard: {snap}"
    );
    assert!(
        !snap.contains(AGENT_APP_ID),
        "the Agent's window is in the context: {snap}"
    );
    assert!(snap.contains(r#""app_id":"foot""#), "{snap}");

    let _imposter = open_window(&compositor, AGENT_APP_ID, "not the Agent");
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        snap.contains(r#""title":"not the Agent""#),
        "an app's window was left out of the context: {snap}"
    );
}

#[test]
fn the_harness_socket_refuses_unknown_or_shell_only_requests_without_closing() {
    let compositor = Compositor::start();
    let mut agent = agent_connect(&compositor);
    for request in [
        r#"{"op":"unlock"}"#,
        r#"{"op":"lock"}"#,
        r#"{"op":"focus_workspace","id":2}"#,
        r#"{"op":"snapshot","extra":1}"#,
        r#"{"op":"bogus"}"#,
        r#"{"op":"clipboard_start"}"#,
        r#"{"op":"clipboard_history"}"#,
        r#"{"op":"clipboard_clear"}"#,
    ] {
        let reply = agent.ask(request);
        assert!(reply.starts_with(r#"{"reply":"error","#), "{request} -> {reply}");
    }
    // Channel stays open and serves snapshot.
    assert!(agent.ask(r#"{"op":"snapshot"}"#).starts_with(r#"{"reply":"snapshot","#));
}

#[test]
fn the_shell_snapshot_reports_when_a_window_is_fullscreen_and_its_output() {
    const KEY_LEFTMETA: u32 = 125;
    const KEY_F: u32 = 33;

    let compositor = Compositor::start();
    let mut shell = Control::connect(&compositor);
    let _win = open_window(&compositor, "foot", "~");

    let before = shell.ask(r#"{"op":"snapshot"}"#);
    assert!(before.contains(r#""fullscreen":false"#), "{before}");
    assert!(before.contains(r#""output":"TEST-1""#), "{before}");

    // Super+F makes the active window fullscreen and pushes a snapshot event.
    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_F, true);
    compositor.key(KEY_F, false);
    compositor.key(KEY_LEFTMETA, false);

    let after = shell.ask(r#"{"op":"snapshot"}"#);
    assert!(after.contains(r#""fullscreen":true"#), "{after}");

    // Super+F again leaves fullscreen.
    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_F, true);
    compositor.key(KEY_F, false);
    compositor.key(KEY_LEFTMETA, false);

    let restored = shell.ask(r#"{"op":"snapshot"}"#);
    assert!(restored.contains(r#""fullscreen":false"#), "{restored}");
}

#[test]
fn the_mark_overlay_lands_on_the_fullscreen_windows_display() {
    const KEY_LEFTMETA: u32 = 125;
    const KEY_F: u32 = 33;

    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("DP-1", (1280, 800), 60_000);
        state.add_output("HDMI-A-1", (1024, 768), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut shell_control = Control::connect(&compositor);
    // Put the pointer on HDMI-A-1 (to the right of DP-1 at x=1280) so the new
    // window opens and goes fullscreen on the second display.
    compositor.pointer(1280 + 300, 200);
    let _win = open_window(&compositor, "foot", "second-display");
    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_F, true);
    compositor.key(KEY_F, false);
    compositor.key(KEY_LEFTMETA, false);

    let snap = shell_control.ask(r#"{"op":"snapshot"}"#);
    assert!(
        snap.contains(r#""fullscreen":true,"output":"HDMI-A-1""#),
        "expected fullscreen window on HDMI-A-1: {snap}"
    );

    // Opening the mark overlay with no explicit output puts it on HDMI-A-1.
    let mut shell = compositor.shell();
    let _mark = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: MARK_NAMESPACE,
                size: (112, 28),
                anchor: TOP | RIGHT,
                exclusive_zone: -1,
                keyboard: NO_KEYBOARD,
            },
            0xff20_c080,
        )
        .unwrap();
    shell.roundtrip().unwrap();

    // The top-right corner of HDMI-A-1 (pixel (1024 - 20, 10) on output 1)
    // should show the mark overlay's green color, while DP-1's top-right does not.
    assert_eq!(
        compositor.screen(1).pixel(1024 - 20, 10),
        Some(0xff20_c080),
        "mark overlay did not render on HDMI-A-1"
    );
    assert_ne!(
        compositor.screen(0).pixel(1280 - 20, 10),
        Some(0xff20_c080),
        "mark overlay leaked onto DP-1"
    );
}

#[test]
fn the_harness_snapshot_reports_pointer_display_and_enriched_window_fields() {
    const KEY_LEFTMETA: u32 = 125;
    const KEY_UP: u32 = 103;
    const KEY_LEFT: u32 = 105;
    const KEY_F: u32 = 33;
    const KEY_L: u32 = 38;

    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("DP-1", (1280, 800), 60_000);
        state.add_output("HDMI-A-1", (1024, 768), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);

    let press_super = |key: u32| {
        compositor.key(KEY_LEFTMETA, true);
        compositor.key(key, true);
        compositor.key(key, false);
        compositor.key(KEY_LEFTMETA, false);
    };

    // Pointer starts on DP-1.
    let _first = open_window(&compositor, "foot", "left-term");
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""pointer_display":"DP-1""#), "{snap}");
    assert!(
        snap.contains(r#""app_id":"foot","title":"left-term","workspace":1,"display":"DP-1","mode":"floating","rect":{"x":48,"y":48,"width":200,"height":100},"attention":false"#),
        "{snap}"
    );

    // Tile left (Super+Left) -> mode "tiled".
    press_super(KEY_LEFT);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""mode":"tiled""#), "{snap}");

    // Maximize (Super+Up) -> mode "maximized".
    press_super(KEY_UP);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""mode":"maximized""#), "{snap}");

    // Fullscreen (Super+F) -> mode "fullscreen".
    press_super(KEY_F);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""mode":"fullscreen""#), "{snap}");

    // Move pointer to HDMI-A-1 and open a second window there; it gets display "HDMI-A-1".
    compositor.pointer(1280 + 200, 150);
    let _second = open_window(&compositor, "com.crowbaros.Files", "Home");
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""pointer_display":"HDMI-A-1""#), "{snap}");
    assert!(
        snap.contains(r#""app_id":"com.crowbaros.Files","title":"Home","workspace":1,"display":"HDMI-A-1","mode":"floating","rect":{"#),
        "{snap}"
    );
    assert!(snap.contains(r#""attention":false"#), "{snap}");

    // A window mapped while locked does not get keyboard focus and sets attention:true.
    press_super(KEY_L);
    let _unfocused = open_window(&compositor, "com.crowbaros.Editor", "Draft");
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""locked":true"#), "{snap}");
    assert!(
        snap.contains(r#""app_id":"com.crowbaros.Editor","title":"Draft""#) && snap.contains(r#""attention":true"#),
        "{snap}"
    );
    shell_control.send(r#"{"op":"unlock"}"#);
    while shell_control.message() != r#"{"event":"unlocked"}"# {}
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""locked":false"#), "{snap}");

    // Agent's popped-out window is still excluded even with enriched fields.
    let mut shell = compositor.shell();
    let _agent_win = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 200), 0xff10_2030)
        .unwrap();
    shell.roundtrip().unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(
        !snap.contains(AGENT_APP_ID),
        "popped-out Agent's surface leaked into snapshot: {snap}"
    );
}

#[test]
fn the_harness_snapshot_reports_null_pointer_display_with_no_outputs() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let mut agent = agent_connect(&compositor);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    assert!(snap.contains(r#""pointer_display":null"#), "{snap}");
}

fn open_agent_drawer(
    compositor: &Compositor,
    shell_control: &mut Control,
) -> (crowbar_probe::Client, crowbar_probe::LayerWindow) {
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let drawer = shell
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
    assert_eq!(shell_control.ask(r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    (shell, drawer)
}

fn set_clipboard_source(client: &mut crowbar_probe::Client, mime_type: &str) -> u32 {
    use fulcrum_wire::{
        ObjectId,
        protocol::wayland::{wl_data_device, wl_data_device_manager, wl_data_source, wl_seat},
    };
    let manager = client.bind(wl_data_device_manager::NAME, 3).unwrap();
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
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
                mime_type: mime_type.into(),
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
    use fulcrum_wire::{
        ObjectId,
        protocol::{
            primary_selection_unstable_v1::{
                zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1,
                zwp_primary_selection_source_v1,
            },
            wayland::wl_seat,
        },
    };
    let manager = client.bind(zwp_primary_selection_device_manager_v1::NAME, 1).unwrap();
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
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
                mime_type: mime_type.into(),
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

fn ask_reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let msg = control.message();
        if msg.starts_with(r#"{"reply":"#) {
            return msg;
        }
    }
}

fn serve_next_send(client: &mut crowbar_probe::Client, source: u32, payload: &[u8]) {
    use fulcrum_wire::Arg;
    let fd = loop {
        client.events.clear();
        client.roundtrip().unwrap();
        if let Some(fd) = client.events.iter().find_map(|ev| {
            if ev.object == source && ev.name == "send" {
                match ev.args.as_slice() {
                    [Arg::String(_), Arg::Fd(fd)] => Some(fd.try_clone().unwrap()),
                    _ => None,
                }
            } else {
                None
            }
        }) {
            break fd;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    client.events.clear();
    let mut file = std::fs::File::from(fd);
    let _ = file.write_all(payload);
}

#[test]
fn share_grants_require_real_human_input_on_the_agents_surface() {
    use crowbar_compositor::InputSource;
    const BTN_LEFT: u32 = 0x110;
    const KEY_ENTER: u32 = 28;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let _app = open_window(&compositor, "foot", "work");

    // Without the Agent's surface mapped, granting fails.
    let err = shell_control.ask(r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"once"}"#);
    assert!(err.starts_with(r#"{"reply":"error","#), "{err}");

    let (_shell, _drawer) = open_agent_drawer(&compositor, &mut shell_control);

    // Without recent human input on the Agent's surface, granting fails.
    let err = shell_control.ask(r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"once"}"#);
    assert!(err.starts_with(r#"{"reply":"error","#), "{err}");

    // Synthetic Agent pointer and keyboard input on the Agent's surface are rejected.
    compositor.pointer(1100, 300);
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Agent, BTN_LEFT, true, 1);
        state.pointer_button_from(InputSource::Agent, BTN_LEFT, false, 2);
        state.handle_key_from(InputSource::Agent, KEY_ENTER, true, 3);
        state.handle_key_from(InputSource::Agent, KEY_ENTER, false, 4);
    });
    let err = shell_control.ask(r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"once"}"#);
    assert!(
        err.starts_with(r#"{"reply":"error","#),
        "synthetic Agent input must not authorize grant_share: {err}"
    );

    // Real human pointer click on the Agent's surface authorizes ONE grant_share.
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 10);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 11);
    });
    assert_eq!(
        shell_control.ask(r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"once"}"#),
        r#"{"reply":"ok"}"#
    );

    // Replaying a second grant without a new real human press is rejected.
    let replay = shell_control.ask(r#"{"op":"grant_share","thread":"t-replay","kind":"clipboard","scope":"once"}"#);
    assert!(
        replay.starts_with(r#"{"reply":"error","#),
        "single-use human input must not authorize a second grant: {replay}"
    );

    // Mixed real + synthetic input: synthetic Agent input after a real press invalidates it.
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 12);
        state.pointer_button_from(InputSource::Agent, BTN_LEFT, true, 13);
    });
    let after_synth = shell_control.ask(r#"{"op":"grant_share","thread":"t-synth","kind":"clipboard","scope":"once"}"#);
    assert!(
        after_synth.starts_with(r#"{"reply":"error","#),
        "synthetic input must invalidate prior human input: {after_synth}"
    );

    // A bare modifier release (e.g. releasing Super after Super+Space) never authorizes a grant.
    const KEY_LEFTMETA: u32 = 125;
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 14);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 15);
    });
    let after_release =
        shell_control.ask(r#"{"op":"grant_share","thread":"t-release","kind":"clipboard","scope":"once"}"#);
    assert!(
        after_release.starts_with(r#"{"reply":"error","#),
        "key/button releases alone must not authorize grant_share: {after_release}"
    );

    // Real human click outside the Agent's surface clears verification.
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 18);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 19);
    });
    compositor.pointer(100, 100);
    compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 20);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 21);
    });
    let err = shell_control.ask(r#"{"op":"grant_share","thread":"t-2","kind":"clipboard","scope":"once"}"#);
    assert!(err.starts_with(r#"{"reply":"error","#), "{err}");

    // Focus back to Agent's surface + real human keyboard press authorizes grant_share.
    assert_eq!(shell_control.ask(r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 30);
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 31);
    });
    assert_eq!(
        shell_control.ask(r#"{"op":"grant_share","thread":"t-2","kind":"clipboard","scope":"allowance"}"#),
        r#"{"reply":"ok"}"#
    );
    // Agent socket itself cannot grant shares.
    let agent_grant = agent.ask(r#"{"op":"grant_share","thread":"t-3","kind":"clipboard","scope":"once"}"#);
    assert!(agent_grant.starts_with(r#"{"reply":"error","#), "{agent_grant}");

    // Without a connected Agent, grant_share is refused even with fresh human input.
    drop(agent);
    let mut refused_disconnected = false;
    for _ in 0..40 {
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_ENTER, true, 40);
            state.handle_key_from(InputSource::Human, KEY_ENTER, false, 41);
        });
        let resp = shell_control.ask(r#"{"op":"grant_share","thread":"t-4","kind":"clipboard","scope":"once"}"#);
        if resp.contains("no Agent is connected") {
            refused_disconnected = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        refused_disconnected,
        "grant_share must fail when no versioned Agent is connected"
    );
}

#[test]
fn clipboard_and_selection_enforcement_caps_images_lock_and_lifecycle() {
    use crowbar_compositor::InputSource;
    const KEY_ENTER: u32 = 28;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let mut app = open_window(&compositor, "foot", "work");
    let clip_source = set_clipboard_source(&mut app, "text/plain;charset=utf-8");
    let prim_source = set_primary_source(&mut app, "text/plain;charset=utf-8");

    // Without a share, both read_clipboard and read_selection are refused.
    let denied = agent.ask(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    assert!(denied.contains(r#""code":"not_shared""#), "{denied}");
    let denied_sel = agent.ask(r#"{"op":"read_selection","thread":"t-1"}"#);
    assert!(denied_sel.contains(r#""code":"not_shared""#), "{denied_sel}");

    let (_shell, _drawer) = open_agent_drawer(&compositor, &mut shell_control);
    let human_key = || {
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_ENTER, true, 1);
            state.handle_key_from(InputSource::Human, KEY_ENTER, false, 2);
        });
    };

    // Grant once on a pending thread key -> read_clipboard(include_selection: true)
    // returns both clipboard and primary selection and consumes the one-shot grant.
    human_key();
    assert_eq!(
        shell_control.ask(r#"{"op":"grant_share","thread":"pending:abc","kind":"clipboard","scope":"once"}"#),
        r#"{"reply":"ok"}"#
    );
    agent.send(r#"{"op":"read_clipboard","thread":"pending:abc","include_selection":true}"#);
    serve_next_send(&mut app, clip_source, b"copied text");
    serve_next_send(&mut app, prim_source, b"highlighted text");
    let reply = agent.message();
    assert!(reply.contains(r#""reply":"clipboard""#), "{reply}");
    assert!(reply.contains(r#""text":"copied text""#), "{reply}");
    assert!(reply.contains(r#""selection":{"empty":false,"#), "{reply}");
    assert!(reply.contains(r#""text":"highlighted text""#), "{reply}");
    assert!(reply.contains(r#""truncated":false"#), "{reply}");

    // Second read on the consumed once share is refused.
    let after_once = agent.ask(r#"{"op":"read_clipboard","thread":"pending:abc"}"#);
    assert!(after_once.contains(r#""code":"not_shared""#), "{after_once}");

    // Grant allowance on pending:def, then bind_share to t-1.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"pending:def","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"bind_share","from":"pending:def","thread":"t-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let listed = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(listed.contains(r#""thread":"t-1","kind":"clipboard""#), "{listed}");
    assert!(!listed.contains("pending:def"), "{listed}");

    // Oversized UTF-8 text (> 64 KiB) is truncated cleanly with truncated:true.
    let big = "a".repeat(70 * 1024);
    agent.send(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    serve_next_send(&mut app, clip_source, big.as_bytes());
    let big_reply = agent.message();
    assert!(big_reply.contains(r#""bytes":65536"#), "{big_reply}");
    assert!(big_reply.contains(r#""truncated":true"#), "{big_reply}");

    // Allowance also unlocks read_selection repeatedly.
    agent.send(r#"{"op":"read_selection","thread":"t-1"}"#);
    serve_next_send(&mut app, prim_source, b"sel-1");
    let sel_reply = agent.message();
    assert!(sel_reply.contains(r#""reply":"selection""#), "{sel_reply}");
    assert!(sel_reply.contains(r#""text":"sel-1""#), "{sel_reply}");

    // Shell receives shares_changed and share_take events.
    let mut saw_take = false;
    while let Some(msg) = shell_control.frame_within(Duration::from_millis(50)) {
        if msg.contains(r#""event":"share_take""#) {
            saw_take = true;
        }
    }
    assert!(saw_take, "shell did not receive share_take event");

    // Truncated/corrupt PNG is rejected; valid PNG clipboard image returns base64 PNG bytes.
    let png_source = set_clipboard_source(&mut app, "image/png");
    let corrupt_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    agent.send(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    serve_next_send(&mut app, png_source, corrupt_png);
    let corrupt_reply = agent.message();
    assert!(
        corrupt_reply.contains(r#""code":"invalid_clipboard""#),
        "{corrupt_reply}"
    );

    // Minimal valid 1x1 RGBA PNG.
    let valid_png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
        0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0xf0, 0x1f, 0x00, 0x05, 0x00, 0x01, 0xff,
        0x89, 0x99, 0x3d, 0x1d, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    agent.send(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    serve_next_send(&mut app, png_source, valid_png);
    let png_reply = agent.message();
    assert!(png_reply.contains(r#""mime":"image/png""#), "{png_reply}");
    assert!(png_reply.contains(r#""data_base64":"iVBORw0KGgo"#), "{png_reply}");

    // Pipelined request behind an in-flight read preserves strict FIFO reply ordering.
    agent.send(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    agent.send(r#"{"op":"snapshot"}"#);
    serve_next_send(&mut app, png_source, valid_png);
    let first_pipelined = agent.message();
    let second_pipelined = agent.message();
    assert!(
        first_pipelined.contains(r#""reply":"clipboard""#),
        "first pipelined reply must be clipboard: {first_pipelined}"
    );
    assert!(
        second_pipelined.contains(r#""reply":"snapshot""#),
        "second pipelined reply must be snapshot: {second_pipelined}"
    );

    // Revoking a thread's share while a read is in flight aborts the read with not_shared.
    agent.send(r#"{"op":"read_clipboard","thread":"t-1","include_selection":true}"#);
    // Wait until Fulcrum sends the Wayland data source `send` event (read is in flight).
    let _stalled_fd = loop {
        use fulcrum_wire::Arg;
        app.events.clear();
        app.roundtrip().unwrap();
        if let Some(fd) = app.events.iter().find_map(|ev| {
            if ev.object == png_source && ev.name == "send" {
                match ev.args.as_slice() {
                    [Arg::String(_), Arg::Fd(fd)] => Some(fd.try_clone().unwrap()),
                    _ => None,
                }
            } else {
                None
            }
        }) {
            break fd;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"revoke_share","thread":"t-1","kind":"clipboard"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let aborted = agent.message();
    assert!(
        aborted.contains(r#""code":"not_shared""#),
        "revocation must abort in-flight read: {aborted}"
    );
    drop(_stalled_fd);

    // Re-grant allowance for lock/lifecycle checks below.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );

    // Locking ALWAYS refuses reads — even with an active allowance and YOLO mode enabled.
    // (`set_yolo_mode` is wired here directly until Ask/YOLO UI toggles it in production.)
    compositor.with(|state| state.set_yolo_mode(true));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked_clip = agent.ask(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    assert!(locked_clip.contains(r#""code":"locked""#), "{locked_clip}");
    let locked_sel = agent.ask(r#"{"op":"read_selection","thread":"t-1"}"#);
    assert!(locked_sel.contains(r#""code":"locked""#), "{locked_sel}");
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    compositor.with(|state| state.set_yolo_mode(false));

    // Agent socket revoke_thread_shares ends the thread's allowance.
    assert_eq!(
        agent.ask(r#"{"op":"revoke_thread_shares","thread":"t-1"}"#),
        r#"{"reply":"ok"}"#
    );
    let revoked = agent.ask(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    assert!(revoked.contains(r#""code":"not_shared""#), "{revoked}");

    // Window allowance ends when the pinned window closes, and all allowances end when Agent disconnects.
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = snap
        .split(r#""id":""#)
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("app window id")
        .to_string();
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    drop(app);
    // Wait until Fulcrum processes the window disconnect and drops the window allowance.
    let mut cleared_window = false;
    for _ in 0..40 {
        let shares = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
        if !shares.contains(r#""kind":"window""#) {
            cleared_window = true;
            assert!(shares.contains(r#""kind":"clipboard""#), "{shares}");
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cleared_window, "window allowance did not end when pinned window closed");

    // Connecting a second Agent peer replaces the first and wipes existing allowances.
    let mut replacement = agent_connect(&compositor);
    let replaced_denied = replacement.ask(r#"{"op":"read_clipboard","thread":"t-1"}"#);
    assert!(
        replaced_denied.contains(r#""code":"not_shared""#),
        "replacement peer must not inherit prior peer's allowance: {replaced_denied}"
    );
    drop(agent);

    // Granting a fresh allowance on the replacement peer and then disconnecting clears all allowances.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"allowance"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    drop(replacement);
    let mut cleared_all = false;
    for _ in 0..40 {
        let shares = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
        if shares == r#"{"reply":"shares","allowances":[]}"# {
            cleared_all = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cleared_all, "allowances did not end when Agent disconnected");
}

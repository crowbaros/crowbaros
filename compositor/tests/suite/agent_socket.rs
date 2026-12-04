//! The Harness's socket on Fulcrum (ADR 0035): shared framing, person's UID
//! alone, a new connection replacing the old one, and the snapshot that serves
//! as desktop context.

use std::{io::Write, time::Duration};

use crowbar_compositor::agent::{AGENT_APP_ID, AGENT_NAMESPACE, MARK_NAMESPACE};
use crowbar_probe::{KeyEvent, LayerRequest};
use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
    anchor::{BOTTOM, LEFT, RIGHT, TOP},
    keyboard_interactivity::{NONE as NO_KEYBOARD, ON_DEMAND},
};

use crate::common::{
    Compositor, OUTPUT_SIZE, another_uid,
    control::{Control, VERSION},
    own_uid,
};

const OVERLAY: u32 = 3;

pub(super) fn agent_connect(compositor: &Compositor) -> Control {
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

pub(super) fn ask_reply(control: &mut Control, request: &str) -> String {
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

pub(super) fn extract_json_str<'a>(json: &'a str, key: &str) -> &'a str {
    let needle = format!(r#""{key}":""#);
    json.split(&needle)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or_else(|| panic!("missing string field {key:?} in {json}"))
}

fn open_colored_window(
    compositor: &Compositor,
    app_id: &str,
    title: &str,
    size: (i32, i32),
    colour: u32,
) -> (crowbar_probe::Client, crowbar_probe::Toplevel) {
    let mut client = compositor.app();
    let window = client.open_toplevel(title, app_id, size, colour).unwrap();
    client.roundtrip().unwrap();
    (client, window)
}

fn open_shell_layer(
    compositor: &Compositor,
    namespace: &str,
    anchor: u32,
    size: (u32, u32),
    colour: u32,
) -> (crowbar_probe::Client, crowbar_probe::LayerWindow) {
    let mut shell = compositor.shell();
    let layer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace,
                size,
                anchor,
                exclusive_zone: -1,
                keyboard: 0,
            },
            colour,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    (shell, layer)
}

#[test]
fn capture_window_and_display_enforce_shares_exclude_agent_draw_outline_and_deliver_native_frames() {
    use crate::common::capture::{CaptureFailure, ThreadWayland};
    use crowbar_compositor::{FRAME_FOCUSED, InputSource};
    const KEY_ENTER: u32 = 28;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let t1_sock = lever.create_thread_socket("t-1").expect("create t-1 socket");
    let mut t1 = ThreadWayland::connect(&t1_sock.path).expect("connect t-1");

    // Open two distinct colored app windows (red Editor and green Terminal).
    let (red_app, _red_win) =
        open_colored_window(&compositor, "com.crowbaros.Editor", "notes.md", (300, 200), 0xffff_2020);
    let (green_app, _green_win) = open_colored_window(&compositor, "foot", "shell", (300, 200), 0xff20_ff20);

    // Also open a popped-out Agent window (bright cyan-purple) to verify it is excluded from display captures.
    let mut agent_win_shell = compositor.shell();
    let _popped_agent = agent_win_shell
        .open_toplevel("Agent", AGENT_APP_ID, (320, 240), 0xffaa_00ff)
        .unwrap();
    agent_win_shell.roundtrip().unwrap();

    // Map the Agent drawer, mark overlay (bright yellow), and an ask card (bright blue).
    let (_drawer_shell, _drawer) = open_agent_drawer(&compositor, &mut shell_control);
    let (_mark_shell, _mark) = open_shell_layer(
        &compositor,
        crowbar_compositor::agent::MARK_NAMESPACE,
        TOP | RIGHT,
        (120, 40),
        0xffff_ff00,
    );
    let (_ask_shell, _ask) = open_shell_layer(&compositor, "crowbaros-ask", TOP | LEFT, (200, 120), 0xff00_00ff);

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let ids: Vec<String> = snap
        .split(r#""id":""#)
        .skip(1)
        .filter_map(|s| s.split('"').next().map(str::to_string))
        .collect();
    assert_eq!(ids.len(), 2, "expected 2 non-agent app windows in {snap}");
    let (red_id, green_id) = (&ids[0], &ids[1]);
    let disp_name = extract_json_str(&snap, "name").to_string();

    // Removed JSON capture ops are rejected on the Harness JSON socket.
    let removed_win = agent.ask(&format!(r#"{{"op":"capture_window","thread":"t-1","id":"{red_id}"}}"#));
    assert!(
        removed_win.contains(r#""reply":"error""#) && removed_win.contains("no op"),
        "{removed_win}"
    );
    let removed_disp = agent.ask(&format!(
        r#"{{"op":"capture_display","thread":"t-1","name":"{disp_name}"}}"#
    ));
    assert!(
        removed_disp.contains(r#""reply":"error""#) && removed_disp.contains("no op"),
        "{removed_disp}"
    );

    // Unshared captures are refused on the thread's Wayland socket: unshared windows are omitted
    // from ext_foreign_toplevel_list_v1 and unshared displays stop the session immediately.
    assert!(t1.visible_window_ids().unwrap().is_empty());
    assert!(matches!(t1.capture_window(red_id), Err(CaptureFailure::NotListed)));
    assert!(matches!(
        t1.capture_display(&disp_name),
        Err(CaptureFailure::SessionStopped)
    ));

    let human_key = || {
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_ENTER, true, 1);
            state.handle_key_from(InputSource::Human, KEY_ENTER, false, 2);
        });
    };

    // Grant a pinned Window Allowance for red_id ONLY.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-1","kind":"window","scope":"allowance","target":"{red_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    // Only red_id appears in t-1's toplevel list; green_id is still hidden.
    assert_eq!(t1.visible_window_ids().unwrap(), vec![red_id.clone()]);
    let red_info = t1.toplevel_by_id(red_id).expect("red_id handle");
    assert_eq!(red_info.app_id.as_deref(), Some("com.crowbaros.Editor"));
    assert_eq!(red_info.title.as_deref(), Some("notes.md"));
    assert!(matches!(t1.capture_window(green_id), Err(CaptureFailure::NotListed)));

    // Capturing red_id succeeds with valid red pixels and activates the capture outline.
    let cap_win = t1.capture_window(red_id).expect("capture shared red_id");
    assert!(cap_win.width > 0 && cap_win.height > 0);
    assert_eq!(
        cap_win.pixel_rgba(cap_win.width / 2, cap_win.height / 2),
        [0xff, 0x20, 0x20, 0xff]
    );
    assert!(
        compositor.with(|state| state.has_active_capture_outline()),
        "window capture must activate the transient capture outline"
    );

    // Confirm shell receives a share_take event for window capture.
    let mut saw_take = false;
    for _ in 0..10 {
        let ev = shell_control.message();
        if ev.contains(r#""event":"share_take""#) && ev.contains(r#""kind":"window""#) {
            saw_take = true;
            break;
        }
    }
    assert!(saw_take, "shell must receive share_take event for window capture");

    // Grant a one-shot display Share and capture the primary display.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"grant_share","thread":"t-1","kind":"display","scope":"once","target":"{disp_name}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let cap_disp = t1.capture_display(&disp_name).expect("capture shared display");
    assert_eq!(
        (cap_disp.width, cap_disp.height),
        (OUTPUT_SIZE.0 as u32, OUTPUT_SIZE.1 as u32)
    );
    // Display capture must exclude popped-out Agent window (0xaa,0x00,0xff), mark overlay (0xff,0xff,0x00),
    // ask card (0x00,0x00,0xff), and active cyan capture outline.
    let has_pixel = |target: [u8; 4]| {
        (0..cap_disp.height).any(|y| (0..cap_disp.width).any(|x| cap_disp.pixel_rgba(x, y) == target))
    };
    assert!(
        !has_pixel([0xaa, 0x00, 0xff, 0xff]),
        "display capture must exclude popped-out Agent window"
    );
    assert!(
        !has_pixel([0xff, 0xff, 0x00, 0xff]),
        "display capture must exclude mark overlay"
    );
    assert!(
        !has_pixel([0x00, 0x00, 0xff, 0xff]),
        "display capture must exclude ask cards"
    );
    // Corner pixel of the live rendered frame HAS the accent capture outline (FRAME_FOCUSED),
    // while the captured display frame does NOT include the capture outline.
    let live_corner = compositor.with(|state| {
        let out = state.outputs()[0].number;
        state.render_output(out).unwrap().pixel(0, 0)
    });
    assert_eq!(
        live_corner,
        Some(FRAME_FOCUSED),
        "live display frame must show the accent capture outline at (0,0)"
    );
    assert_ne!(
        cap_disp.pixel_rgba(0, 0),
        [0x49, 0xd7, 0xe8, 0xff],
        "display capture itself must not include the capture outline"
    );

    // One-shot display share was consumed by that single take.
    assert!(matches!(
        t1.capture_display(&disp_name),
        Err(CaptureFailure::SessionStopped)
    ));

    // Locking ALWAYS refuses captures, even with active Allowance and YOLO mode enabled.
    compositor.with(|state| state.set_yolo_mode(true));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert!(t1.visible_window_ids().unwrap().is_empty());
    assert!(matches!(t1.capture_window(red_id), Err(CaptureFailure::NotListed)));
    assert!(matches!(
        t1.capture_display(&disp_name),
        Err(CaptureFailure::SessionStopped)
    ));
    assert_eq!(ask_reply(&mut shell_control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    compositor.with(|state| state.set_yolo_mode(false));

    // Closing the pinned window auto-revokes its allowance and removes it from the toplevel list.
    drop(red_app);
    let mut revoked = false;
    for _ in 0..40 {
        let shares = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
        if !shares.contains(r#""kind":"window""#) {
            revoked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(revoked, "closing pinned window must auto-revoke its Window Allowance");
    assert!(matches!(t1.capture_window(red_id), Err(CaptureFailure::NotListed)));

    // Oversized display (>1920px) is delivered at native 2560x1440 resolution (Lever scales to <=1920px).
    compositor.with(|state| {
        state.add_output("BIG-1", (2560, 1440), 60_000);
    });
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-1","kind":"display","scope":"once","target":"BIG-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let big_cap = t1.capture_display("BIG-1").expect("capture BIG-1 at native resolution");
    assert_eq!(
        (big_cap.width, big_cap.height),
        (2560, 1440),
        "2560x1440 display must capture at native 2560x1440 resolution"
    );

    // Atomic batch grant_shares grants both clipboard + window on one real human press and consumes the token.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_shares","thread":"t-batch","clipboard_scope":"once","visual_kind":"window","visual_target":"{green_id}","visual_scope":"allowance"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let replay = ask_reply(
        &mut shell_control,
        r#"{"op":"grant_share","thread":"t-replay","kind":"clipboard","scope":"once"}"#,
    );
    assert!(
        replay.starts_with(r#"{"reply":"error","#),
        "batch grant must consume human input token: {replay}"
    );
    let batch_sock = lever.create_thread_socket("t-batch").expect("t-batch socket");
    let mut t_batch = ThreadWayland::connect(&batch_sock.path).expect("connect t-batch");
    let green_cap = t_batch.capture_window(green_id).expect("capture green_id on t-batch");
    assert_eq!(
        green_cap.pixel_rgba(green_cap.width / 2, green_cap.height / 2),
        [0x20, 0xff, 0x20, 0xff]
    );

    // Wait for the ~1.5s capture outline timer to expire cleanly.
    let deadline = std::time::Instant::now() + Duration::from_millis(2200);
    while std::time::Instant::now() < deadline {
        if !compositor.with(|state| state.has_active_capture_outline()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !compositor.with(|state| state.has_active_capture_outline()),
        "capture outline must expire after ~1.5s"
    );

    drop(green_app);
}

#[test]
fn capture_outline_above_overlay_hidden_workspace_refusal_token_scoping_and_bounded_geometry() {
    use crate::common::capture::{CaptureFailure, ThreadWayland};
    use crowbar_compositor::{CAPTURE_OUTLINE_INNER, FRAME_FOCUSED, InputSource};
    use fulcrum_wire::protocol::{
        viewporter::{wp_viewport, wp_viewporter},
        wayland::wl_surface,
        xdg_shell::xdg_surface,
    };
    const KEY_ENTER: u32 = 28;

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let mut lever = compositor.lever_wayland();

    // Open a window and a fullscreen-sized Agent drawer overlay right over it.
    let (mut app, win) = open_colored_window(
        &compositor,
        "com.crowbaros.Editor",
        "overlay-check.md",
        (300, 200),
        0xffff_3030,
    );
    // Also open a popped-out Agent window and confirm it never appears in a thread's toplevel list.
    let mut agent_win_shell = compositor.shell();
    let popped_agent = agent_win_shell
        .open_toplevel("Agent", AGENT_APP_ID, (220, 160), 0xffaa_00ff)
        .unwrap();
    agent_win_shell.roundtrip().unwrap();
    let popped_agent_id = format!("0x{:x}", popped_agent.surface);
    let t1_sock = lever.create_thread_socket("t-1").unwrap();
    let mut t1 = ThreadWayland::connect(&t1_sock.path).unwrap();
    assert!(matches!(
        t1.capture_window(&popped_agent_id),
        Err(CaptureFailure::NotListed)
    ));

    // Full-screen overlay drawer covers the entire output (including the window behind it).
    let mut drawer_shell = compositor.shell();
    drawer_shell.listen_to_keyboard().unwrap();
    let _drawer = drawer_shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (0, 0),
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_1018,
        )
        .unwrap();
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    drawer_shell.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = extract_json_str(&snap, "id").to_string();

    let human_key = || {
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_ENTER, true, 1);
            state.handle_key_from(InputSource::Human, KEY_ENTER, false, 2);
        });
    };

    // Token-bound one-shot grants: revoking tok-2 leaves tok-1 intact, and one capture consumes tok-1.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-tok","kind":"window","scope":"once","target":"{win_id}","token":"tok-1"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-tok","kind":"window","scope":"once","target":"{win_id}","token":"tok-2"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(r#"{{"op":"revoke_share","thread":"t-tok","kind":"window","target":"{win_id}","token":"tok-2"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let tok_sock = lever.create_thread_socket("t-tok").unwrap();
    let mut t_tok = ThreadWayland::connect(&tok_sock.path).unwrap();
    let matched = t_tok
        .capture_window(&win_id)
        .expect("remaining tok-1 once grant must authorize one capture");
    assert_eq!(
        matched.pixel_rgba(matched.width / 2, matched.height / 2),
        [0xff, 0x30, 0x30, 0xff]
    );
    // Consuming tok-1 leaves no remaining grant for t-tok.
    assert!(matches!(t_tok.capture_window(&win_id), Err(CaptureFailure::NotListed)));

    // Live frame MUST show the capture outline ABOVE the overlay drawer!
    let live = compositor.with(|state| {
        let out = state.outputs()[0].number;
        state.render_output(out).unwrap()
    });
    assert!(
        live.pixels.contains(&FRAME_FOCUSED),
        "window capture outline must render above OVERLAY layers so the drawer cannot hide it"
    );
    assert!(
        live.pixels.contains(&CAPTURE_OUTLINE_INNER),
        "window capture outline must render its distinct inner highlight ring above OVERLAY layers"
    );

    // Capturing a shared window on another (hidden) workspace continues to work (#532),
    // while an unshared thread is still refused.
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-ws","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );
    let ws_sock = lever.create_thread_socket("t-ws").unwrap();
    let mut t_ws = ThreadWayland::connect(&ws_sock.path).unwrap();
    let hidden_ws = t_ws
        .capture_window(&win_id)
        .expect("capturing a shared window on another workspace must succeed");
    assert!(hidden_ws.width > 0 && hidden_ws.height > 0);
    let unshared_sock = lever.create_thread_socket("t-unshared").unwrap();
    let mut t_unshared = ThreadWayland::connect(&unshared_sock.path).unwrap();
    assert!(matches!(
        t_unshared.capture_window(&win_id),
        Err(CaptureFailure::NotListed)
    ));
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_workspace","id":1}"#),
        r#"{"reply":"ok"}"#
    );

    // Oversized client window geometry + oversized wp_viewport destination (20000x10000)
    // is bounded to MAX_CAPTURE_EDGE (8192x4096) BEFORE rendering without allocating 20000x10000.
    let viewporter = app.bind(wp_viewporter::NAME, 1).unwrap();
    let viewport = app.new_id(wp_viewport::NAME);
    app.request(
        viewporter,
        wp_viewporter::Request::GetViewport {
            id: viewport,
            surface: fulcrum_wire::ObjectId(win.surface),
        },
    )
    .unwrap();
    app.request(
        viewport.0,
        wp_viewport::Request::SetDestination {
            width: 20_000,
            height: 10_000,
        },
    )
    .unwrap();
    app.request(
        win.xdg_surface,
        xdg_surface::Request::SetWindowGeometry {
            x: 0,
            y: 0,
            width: 20_000,
            height: 10_000,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    let huge_session = t_ws
        .open_window_session(&win_id)
        .expect("oversized window geometry session must report bounded dimensions");
    assert_eq!(
        (huge_session.width, huge_session.height),
        (8192, 4096),
        "oversized 20000x10000 window geometry + viewport must bound to 8192x4096 before rendering"
    );
    t_ws.close_session(&huge_session).unwrap();

    // Fractional output scale (1.5x = 180) scales window capture cleanly to 450x300.
    app.request(
        viewport.0,
        wp_viewport::Request::SetDestination {
            width: 300,
            height: 200,
        },
    )
    .unwrap();
    app.request(
        win.xdg_surface,
        xdg_surface::Request::SetWindowGeometry {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    compositor.with(|state| {
        let out = state.outputs()[0].number;
        state.set_output_scale(out, 180).unwrap();
    });
    let scaled_cap = t_ws
        .capture_window(&win_id)
        .expect("300x200 window at 1.5x scale must capture");
    assert_eq!(
        (scaled_cap.width, scaled_cap.height),
        (450, 300),
        "300x200 window at 1.5x scale must capture at 450x300"
    );

    // Idle output hotplug pushes `{"event":"outputs",...}` immediately, and unplugging
    // a pinned display pushes the updated list + auto-revokes its Display Allowance.
    let extra_output = compositor.with(|state| state.add_output("EXT-1", (1280, 720), 60_000));
    let mut saw_added_event = false;
    for _ in 0..16 {
        let Some(msg) = shell_control.frame_within(Duration::from_millis(200)) else {
            break;
        };
        if msg.contains(r#""event":"outputs""#) && msg.contains(r#""EXT-1""#) {
            saw_added_event = true;
            break;
        }
    }
    assert!(saw_added_event, "add_output must emit outputs event even when idle");
    human_key();
    assert_eq!(
        ask_reply(
            &mut shell_control,
            r#"{"op":"grant_share","thread":"t-disp","kind":"display","scope":"allowance","target":"EXT-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let before_remove = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(before_remove.contains(r#""target":"EXT-1""#), "{before_remove}");
    compositor.with(move |state| state.remove_output(extra_output));
    let mut saw_removed_event = false;
    for _ in 0..16 {
        let Some(msg) = shell_control.frame_within(Duration::from_millis(200)) else {
            break;
        };
        if msg.contains(r#""event":"outputs""#) && !msg.contains(r#""EXT-1""#) {
            saw_removed_event = true;
            break;
        }
    }
    assert!(
        saw_removed_event,
        "remove_output must emit outputs event even when idle"
    );
    let after_remove = ask_reply(&mut shell_control, r#"{"op":"list_shares"}"#);
    assert!(
        !after_remove.contains(r#""target":"EXT-1""#),
        "unplugging pinned display must auto-revoke its Display Allowance: {after_remove}"
    );
}

#[test]
fn native_window_capture_preserves_full_resolution_on_oversized_and_scaled_windows() {
    use crate::common::capture::ThreadWayland;
    use crowbar_compositor::InputSource;
    use fulcrum_wire::protocol::{
        viewporter::{wp_viewport, wp_viewporter},
        wayland::{wl_subsurface, wl_surface},
        xdg_shell::xdg_surface,
    };

    let compositor = Compositor::start();
    let mut shell_control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
    let mut lever = compositor.lever_wayland();

    let mut app = compositor.app();
    // 3840x1200 logical window (red background), wider than 1920,
    // via wp_viewport so we don't allocate a huge SHM buffer for the app.
    let win = app.open_toplevel("WideZoom", "editor", (120, 60), 0xffcc_2211).unwrap();
    let viewporter = app.bind(wp_viewporter::NAME, 1).unwrap();
    let viewport = app.new_id(wp_viewport::NAME);
    app.request(
        viewporter,
        wp_viewporter::Request::GetViewport {
            id: viewport,
            surface: fulcrum_wire::ObjectId(win.surface),
        },
    )
    .unwrap();
    app.request(
        viewport.0,
        wp_viewport::Request::SetDestination {
            width: 3840,
            height: 1200,
        },
    )
    .unwrap();
    app.request(
        win.xdg_surface,
        xdg_surface::Request::SetWindowGeometry {
            x: 0,
            y: 0,
            width: 3840,
            height: 1200,
        },
    )
    .unwrap();

    // Place a green 200x150 subsurface at logical (2400, 300) inside the wide window.
    let child_surface = app.create_surface().unwrap();
    let child_sub = app.subsurface(child_surface, win.surface).unwrap();
    app.request(child_sub, wl_subsurface::Request::SetDesync).unwrap();
    app.request(child_sub, wl_subsurface::Request::SetPosition { x: 2400, y: 300 })
        .unwrap();
    let child_buf = app.shm_buffer((200, 150), 0xff11_aa33).unwrap();
    app.show(child_surface, Some(&child_buf)).unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();

    // Focus the Agent drawer so human_key() satisfies the share-grant gate.
    let mut drawer_shell = compositor.shell();
    drawer_shell.listen_to_keyboard().unwrap();
    let _drawer = drawer_shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (400, 300),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: ON_DEMAND,
            },
            0xff10_1018,
        )
        .unwrap();
    assert_eq!(
        ask_reply(&mut shell_control, r#"{"op":"focus_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    drawer_shell.roundtrip().unwrap();

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = extract_json_str(&snap, "id").to_string();

    // Grant a window allowance to take multiple captures.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
    assert_eq!(
        ask_reply(
            &mut shell_control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-zoom","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    let zoom_sock = lever.create_thread_socket("t-zoom").unwrap();
    let mut t_zoom = ThreadWayland::connect(&zoom_sock.path).unwrap();

    // 1. Full capture of 3840x1200 window delivers native 3840x1200 pixels so Lever can crop
    //    zoomed regions without losing resolution before its 1920px downscale.
    let full = t_zoom.capture_window(&win_id).expect("native 3840x1200 capture");
    assert_eq!((full.width, full.height), (3840, 1200));
    assert_eq!(full.pixel_rgba(2350, 250), [0xcc, 0x22, 0x11, 0xff]);
    assert_eq!(full.pixel_rgba(2500, 375), [0x11, 0xaa, 0x33, 0xff]);

    // 2. At 1.5x fractional output scale (scale_120 = 180), native capture is 5760x1800 and
    //    the subsurface at logical (2400, 300) aligns at physical (3600, 450).
    compositor.with(|state| {
        let out = state.outputs()[0].number;
        state.set_output_scale(out, 180).unwrap();
    });
    let scaled = t_zoom
        .capture_window(&win_id)
        .expect("native 5760x1800 capture at 1.5x scale");
    assert_eq!((scaled.width, scaled.height), (5760, 1800));
    assert_eq!(scaled.pixel_rgba(3500, 400), [0xcc, 0x22, 0x11, 0xff]);
    assert_eq!(scaled.pixel_rgba(3750, 560), [0x11, 0xaa, 0x33, 0xff]);
}

//! Keyboard focus: which new window takes the keyboard, and where the
//! keyboard goes when the window holding it closes.

use crate::common;

use std::time::Duration;

use common::{
    Compositor,
    control::Control,
    own_uid,
    windows::{Answer, WindowsClient},
};
use crowbar_compositor::{
    FRAME_FOCUSED, FRAME_UNFOCUSED, FRAME_WIDTH, NEW_WINDOW_OFFSET,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
    lock::LOCK_NAMESPACE,
};
use crowbar_probe::{Client, KeyEvent, LayerRequest, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        wayland::wl_surface,
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            self,
            anchor::{BOTTOM, LEFT, RIGHT, TOP},
            keyboard_interactivity::{EXCLUSIVE, ON_DEMAND},
        },
        xdg_foreign_unstable_v2::{zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2},
        xdg_shell::{xdg_surface, xdg_toplevel},
    },
};

const KEY_ESC: u32 = 1;
const KEY_A: u32 = 30;
const KEY_SUPER: u32 = 125;
const KEY_W: u32 = 17;
const KEY_2: u32 = 3;
const TOP_LAYER: u32 = 2;
const OVERLAY: u32 = 3;

#[test]
fn a_dialog_of_the_window_with_the_keyboard_takes_it() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    let parent = client
        .open_toplevel("app", "test.app", (300, 200), 0xffc0_2020)
        .unwrap();
    client.take_keys().unwrap();

    open_child(&mut client, &parent);

    let keys = client.take_keys().unwrap();
    assert!(
        keys.contains(&KeyEvent::Leave),
        "the parent kept the keyboard: {keys:?}"
    );
    assert!(
        keys.iter().any(|event| matches!(event, KeyEvent::Enter { .. })),
        "the dialog did not get it: {keys:?}"
    );
}

#[test]
fn a_dialog_of_a_window_without_the_keyboard_does_not_take_it() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    let parent = client
        .open_toplevel("app", "test.app", (300, 200), 0xffc0_2020)
        .unwrap();
    let mut other = compositor.app();
    other
        .open_toplevel("other", "test.other", (300, 200), 0xff20_20c0)
        .unwrap();
    client.roundtrip().unwrap();
    let keys = client.take_keys().unwrap();
    assert_eq!(keys.last(), Some(&KeyEvent::Leave), "{keys:?}");

    open_child(&mut client, &parent);

    assert_eq!(client.take_keys().unwrap(), []);
}

/// Opens a toplevel whose parent is set before its first commit.
pub(super) fn open_child(client: &mut Client, parent: &Toplevel) -> Toplevel {
    let window = commit_unmapped_toplevel(client, Some(parent));
    client.redraw(&window, (100, 60), 0xff20_c020).unwrap();
    window
}

/// Closes a toplevel cleanly, destroying its xdg objects and surface.
pub(super) fn close_window(client: &mut Client, window: &Toplevel) {
    client.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    client
        .request(window.xdg_surface, xdg_surface::Request::Destroy)
        .unwrap();
    client.request(window.surface, wl_surface::Request::Destroy).unwrap();
    client.roundtrip().unwrap();
}

fn tap(compositor: &Compositor, key: u32) {
    compositor.key(key, true);
    compositor.key(key, false);
}

fn configure_details(client: &mut Client, toplevel: u32) -> Vec<(i32, i32, bool)> {
    let mut results = Vec::new();
    while let Some(event) = client.take_event(toplevel, "configure") {
        let [Arg::Int(width), Arg::Int(height), Arg::Array(states)] = event.args.as_slice() else {
            panic!("{event:?}");
        };
        let activated = states
            .as_chunks::<4>()
            .0
            .iter()
            .any(|state| u32::from_ne_bytes(*state) == xdg_toplevel::state::ACTIVATED);
        results.push((*width, *height, activated));
    }
    results
}

pub(super) fn configure_activated_states(client: &mut Client, toplevel: u32) -> Vec<bool> {
    configure_details(client, toplevel)
        .into_iter()
        .map(|(_, _, activated)| activated)
        .collect()
}

fn last_activated(client: &mut Client, toplevel: u32) -> bool {
    configure_activated_states(client, toplevel)
        .into_iter()
        .last()
        .expect("no configure")
}

fn commit_unmapped_toplevel(client: &mut Client, parent: Option<&Toplevel>) -> Toplevel {
    use fulcrum_wire::protocol::xdg_shell::xdg_wm_base;
    let wm_base = client.bind(xdg_wm_base::NAME, 6).unwrap();
    let surface = client.create_surface().unwrap();
    let xdg = client.new_id(xdg_surface::NAME);
    client
        .request(
            wm_base,
            xdg_wm_base::Request::GetXdgSurface {
                id: xdg,
                surface: ObjectId(surface),
            },
        )
        .unwrap();
    let toplevel = client.new_id(xdg_toplevel::NAME);
    client
        .request(xdg.0, xdg_surface::Request::GetToplevel { id: toplevel })
        .unwrap();
    if let Some(parent) = parent {
        client
            .request(
                toplevel.0,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(parent.toplevel)),
                },
            )
            .unwrap();
    }
    client.request(surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    Toplevel {
        surface,
        xdg_surface: xdg.0,
        toplevel: toplevel.0,
    }
}

#[test]
fn closing_the_window_with_the_keyboard_returns_it_to_the_previous_window() {
    let compositor = Compositor::start();
    let mut a = compositor.app();
    a.listen_to_keyboard().unwrap();
    let win_a = a.open_toplevel("A", "test.a", (300, 200), 0xffc0_2020).unwrap();

    let mut b = compositor.app();
    b.listen_to_keyboard().unwrap();
    let win_b = b.open_toplevel("B", "test.b", (300, 200), 0xff20_20c0).unwrap();

    let mut c = compositor.app();
    c.listen_to_keyboard().unwrap();
    let win_c = c.open_toplevel("C", "test.c", (300, 200), 0xff20_c020).unwrap();

    a.roundtrip().unwrap();
    b.roundtrip().unwrap();
    c.roundtrip().unwrap();
    a.take_keys().unwrap();
    b.take_keys().unwrap();
    c.take_keys().unwrap();

    close_window(&mut c, &win_c);
    b.roundtrip().unwrap();
    assert!(
        b.take_keys()
            .unwrap()
            .iter()
            .any(|event| matches!(event, KeyEvent::Enter { .. })),
        "B did not receive keyboard enter after C closed"
    );
    assert!(last_activated(&mut b, win_b.toplevel), "B was not activated");
    tap(&compositor, KEY_A);
    assert_eq!(common::keys_heard(&mut b), [KEY_A, KEY_A]);
    assert_eq!(common::keys_heard(&mut a), []);

    close_window(&mut b, &win_b);
    a.roundtrip().unwrap();
    assert!(
        a.take_keys()
            .unwrap()
            .iter()
            .any(|event| matches!(event, KeyEvent::Enter { .. })),
        "A did not receive keyboard enter after B closed"
    );
    assert!(last_activated(&mut a, win_a.toplevel), "A was not activated");
    tap(&compositor, KEY_A);
    assert_eq!(common::keys_heard(&mut a), [KEY_A, KEY_A]);

    compositor.chord(&[KEY_SUPER, KEY_W]);
    a.roundtrip().unwrap();
    assert!(
        a.take_event(win_a.toplevel, "close").is_some(),
        "Super+W did not ask A to close after B closed"
    );
}

#[test]
fn closing_a_dialog_returns_the_keyboard_to_its_parent() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let parent = app.open_toplevel("app", "test.app", (300, 200), 0xffc0_2020).unwrap();
    let dialog = open_child(&mut app, &parent);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    close_window(&mut app, &dialog);
    let keys = app.take_keys().unwrap();
    assert!(
        keys.contains(&KeyEvent::Leave),
        "closing dialog did not leave it: {keys:?}"
    );
    assert!(
        keys.iter().any(|event| matches!(event, KeyEvent::Enter { .. })),
        "parent did not regain keyboard enter: {keys:?}"
    );
    assert!(last_activated(&mut app, parent.toplevel), "parent was not activated");
    tap(&compositor, KEY_A);
    assert_eq!(common::keys_heard(&mut app), [KEY_A, KEY_A]);

    let exporter = app.bind(zxdg_exporter_v2::NAME, 1).unwrap();
    let exported = app.new_id(zxdg_exported_v2::NAME);
    app.request(
        exporter,
        zxdg_exporter_v2::Request::ExportToplevel {
            id: exported,
            surface: ObjectId(parent.surface),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
    let handle = match app.take_event(exported.0, "handle").expect("no handle").args.as_slice() {
        [Arg::String(Some(handle))] => handle.clone(),
        other => panic!("unexpected handle event: {other:?}"),
    };

    let mut picker = compositor.app();
    picker.listen_to_keyboard().unwrap();
    let importer = picker.bind(zxdg_importer_v2::NAME, 1).unwrap();
    let imported = picker.new_id(zxdg_imported_v2::NAME);
    picker
        .request(
            importer,
            zxdg_importer_v2::Request::ImportToplevel { id: imported, handle },
        )
        .unwrap();
    let foreign_dialog = picker
        .open_toplevel_then("picker", "test.picker", (200, 140), 0xff20_c020, |client, win| {
            client.request(
                imported.0,
                zxdg_imported_v2::Request::SetParentOf {
                    surface: ObjectId(win.surface),
                },
            )
        })
        .unwrap();
    app.roundtrip().unwrap();
    assert_eq!(app.take_keys().unwrap(), [KeyEvent::Leave]);

    close_window(&mut picker, &foreign_dialog);
    app.roundtrip().unwrap();
    assert!(
        app.take_keys()
            .unwrap()
            .iter()
            .any(|event| matches!(event, KeyEvent::Enter { .. })),
        "parent did not regain keyboard after foreign dialog closed"
    );
    tap(&compositor, KEY_A);
    assert_eq!(common::keys_heard(&mut app), [KEY_A, KEY_A]);
}

#[test]
fn when_the_focused_clients_connection_dies_the_keyboard_returns_to_the_previous_window() {
    let compositor = Compositor::start();
    let mut a = compositor.app();
    a.listen_to_keyboard().unwrap();
    let win_a = a.open_toplevel("A", "test.a", (300, 200), 0xffc0_2020).unwrap();

    let mut b = compositor.app();
    b.listen_to_keyboard().unwrap();
    b.open_toplevel("B1", "test.b1", (300, 200), 0xff20_20c0).unwrap();
    b.open_toplevel("B2", "test.b2", (300, 200), 0xff20_c020).unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    drop(b);
    compositor.wait_until_still();
    a.roundtrip().unwrap();

    assert!(
        a.take_keys()
            .unwrap()
            .iter()
            .any(|event| matches!(event, KeyEvent::Enter { .. })),
        "A did not regain keyboard after B's client died"
    );
    assert!(last_activated(&mut a, win_a.toplevel), "A was not activated");
    tap(&compositor, KEY_A);
    assert_eq!(common::keys_heard(&mut a), [KEY_A, KEY_A]);
}

#[test]
fn closing_a_window_does_not_focus_a_window_on_another_workspace_or_one_that_never_had_the_keyboard() {
    let compositor = Compositor::start();
    let mut a = compositor.app();
    a.listen_to_keyboard().unwrap();
    a.open_toplevel("A", "test.a", (300, 200), 0xffc0_2020).unwrap();

    compositor.chord(&[KEY_SUPER, KEY_2]);
    let mut b = compositor.app();
    b.listen_to_keyboard().unwrap();
    let win_b = b.open_toplevel("B", "test.b", (300, 200), 0xff20_20c0).unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    close_window(&mut b, &win_b);
    a.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut a),
        [],
        "a window on a hidden workspace got the keyboard"
    );

    compositor.chord(&[KEY_SUPER, 2]);
    compositor.click(60, 60);
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    compositor.with(|state| state.lock("test"));
    let mut quiet = compositor.app();
    quiet.listen_to_keyboard().unwrap();
    quiet
        .open_toplevel("quiet", "test.quiet", (300, 200), 0xff20_c020)
        .unwrap();
    compositor.with(crowbar_compositor::State::unlock);
    quiet.roundtrip().unwrap();
    quiet.take_keys().unwrap();

    drop(a);
    compositor.wait_until_still();
    quiet.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut quiet),
        [],
        "a window that never had the keyboard was handed it"
    );
}

#[test]
fn closing_a_window_leaves_the_agents_surface_unchanged() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut a = compositor.app();
    a.listen_to_keyboard().unwrap();
    a.open_toplevel("A", "test.a", (200, 120), 0xffc0_2020).unwrap();
    let mut b = compositor.app();
    b.listen_to_keyboard().unwrap();
    let win_b = b.open_toplevel("B", "test.b", (200, 120), 0xff20_20c0).unwrap();

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    assert_eq!(control.ask(r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    let drawer = shell
        .open_layer(
            LayerRequest {
                namespace: AGENT_NAMESPACE,
                layer: OVERLAY,
                anchor: TOP | BOTTOM | RIGHT,
                size: (400, 0),
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff20_6040,
        )
        .unwrap();
    shell.take_keys().unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    close_window(&mut b, &win_b);
    shell.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut shell),
        [KEY_A, KEY_A],
        "Agent's drawer lost the keyboard when a window closed"
    );
    assert_eq!(common::keys_heard(&mut a), []);

    shell
        .request(drawer.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(control.ask(r#"{"op":"unfocus_agent"}"#), r#"{"reply":"ok"}"#);
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut a),
        [],
        "unfocus_agent handed focus to a different window than keyboard_before"
    );

    let mut c = compositor.app();
    c.listen_to_keyboard().unwrap();
    let win_c = c.open_toplevel("C", "test.c", (200, 120), 0xff20_c020).unwrap();
    let agent_win = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 200), 0xff20_6040)
        .unwrap();
    shell.roundtrip().unwrap();
    shell.take_keys().unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    close_window(&mut c, &win_c);
    shell.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut shell),
        [KEY_A, KEY_A],
        "Agent's window lost the keyboard when a window closed"
    );

    close_window(&mut shell, &agent_win);
    assert_eq!(control.ask(r#"{"op":"unfocus_agent"}"#), r#"{"reply":"ok"}"#);
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut a),
        [],
        "closing popped-out Agent window bypassed unfocus_agent"
    );
}

#[test]
fn closing_a_window_leaves_layer_surfaces_and_lock_screen_unchanged() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut a = compositor.app();
    a.listen_to_keyboard().unwrap();
    a.open_toplevel("A", "test.a", (200, 120), 0xffc0_2020).unwrap();
    let mut b = compositor.app();
    b.listen_to_keyboard().unwrap();
    let win_b = b.open_toplevel("B", "test.b", (200, 120), 0xff20_20c0).unwrap();

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let launcher = shell
        .open_layer(
            LayerRequest {
                namespace: "test-launcher",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (100, 100),
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff20_4060,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    shell.take_keys().unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    close_window(&mut b, &win_b);
    shell.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut shell),
        [KEY_A, KEY_A],
        "exclusive layer lost focus when window underneath closed"
    );
    assert_eq!(common::keys_heard(&mut a), []);

    shell
        .request(launcher.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.roundtrip().unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut a),
        [KEY_A, KEY_A],
        "A did not get focus after exclusive layer closed"
    );

    let on_demand = shell
        .open_layer(
            LayerRequest {
                namespace: "test-on-demand",
                layer: TOP_LAYER,
                anchor: BOTTOM | LEFT | RIGHT,
                size: (0, 60),
                exclusive_zone: 60,
                keyboard: ON_DEMAND,
            },
            0xff40_6020,
        )
        .unwrap();
    compositor.click(600, 770);
    shell.roundtrip().unwrap();
    shell.take_keys().unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();
    shell
        .request(on_demand.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut a),
        [],
        "closing an on-demand layer unexpectedly handed focus to A"
    );

    compositor.click(60, 60);
    let mut d = compositor.app();
    d.listen_to_keyboard().unwrap();
    let win_d = d.open_toplevel("D", "test.d", (200, 120), 0xff20_20c0).unwrap();
    assert_eq!(control.ask(r#"{"op":"lock"}"#), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    let _lock = shell
        .open_layer(
            LayerRequest {
                namespace: LOCK_NAMESPACE,
                layer: OVERLAY,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            0xff00_00ff,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    shell.take_keys().unwrap();
    a.roundtrip().unwrap();
    a.take_keys().unwrap();

    close_window(&mut d, &win_d);
    shell.roundtrip().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut shell),
        [KEY_A, KEY_A],
        "lock screen lost keyboard when window closed while locked"
    );
    assert_eq!(common::keys_heard(&mut a), []);

    assert_eq!(control.ask(r#"{"op":"unlock"}"#), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    a.roundtrip().unwrap();
    a.take_keys().unwrap();
    tap(&compositor, KEY_A);
    assert_eq!(
        common::keys_heard(&mut a),
        [KEY_A, KEY_A],
        "A did not get keyboard after unlock when D closed while locked"
    );
}

#[test]
fn a_new_window_is_activated_in_its_first_configure_with_no_second_configure_at_map() {
    let compositor = Compositor::start();
    let mut a = compositor.app();
    let first = a.open_toplevel("first", "test.first", (120, 80), 0xffc0_2020).unwrap();
    assert_eq!(
        configure_activated_states(&mut a, first.toplevel),
        [true],
        "new window should receive one configure with ACTIVATED and none at map"
    );
    compositor.wait_until_still();
    let (x, y) = NEW_WINDOW_OFFSET;
    assert_eq!(
        compositor.screen(0).pixel(x - 1, y),
        Some(FRAME_FOCUSED),
        "new window's frame colour should still be focused without a second configure"
    );

    let mut b = compositor.app();
    let second = b
        .open_toplevel("second", "test.second", (120, 80), 0xff20_20c0)
        .unwrap();
    assert_eq!(
        configure_activated_states(&mut b, second.toplevel),
        [true],
        "second window should receive one configure with ACTIVATED and none at map"
    );
    a.roundtrip().unwrap();
    assert_eq!(
        configure_activated_states(&mut a, first.toplevel),
        [false],
        "previous window should be deactivated when the new window takes focus"
    );
    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(x - 1, y), Some(FRAME_UNFOCUSED));
    assert_eq!(compositor.screen(0).pixel(x + 31, y + 32), Some(FRAME_FOCUSED));

    compositor.click(x + 10, y + 10);
    a.roundtrip().unwrap();
    b.roundtrip().unwrap();
    assert_eq!(configure_activated_states(&mut a, first.toplevel), [true]);
    assert_eq!(configure_activated_states(&mut b, second.toplevel), [false]);
}

#[test]
fn a_window_that_will_not_take_the_keyboard_has_no_activated_in_its_first_configure() {
    let compositor = Compositor::start();

    compositor.with(|state| state.lock("test"));
    let mut locked_app = compositor.app();
    let locked_win = locked_app
        .open_toplevel("locked", "test.locked", (120, 80), 0xffc0_2020)
        .unwrap();
    assert_eq!(
        configure_activated_states(&mut locked_app, locked_win.toplevel),
        [false],
        "a window opened while locked must not get ACTIVATED"
    );
    compositor.with(crowbar_compositor::State::unlock);

    let mut lever = compositor.lever_wayland();
    let thread_socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread_app = Client::connect(&thread_socket.path).unwrap();
    let thread_win = thread_app
        .open_toplevel("thread", "test.thread", (120, 80), 0xff20_c020)
        .unwrap();
    assert_eq!(
        configure_activated_states(&mut thread_app, thread_win.toplevel),
        [false],
        "a thread's window must not get ACTIVATED"
    );

    let mut parent_app = compositor.app();
    let parent = parent_app
        .open_toplevel("parent", "test.parent", (200, 140), 0xff20_4080)
        .unwrap();
    let mut other_app = compositor.app();
    let _other = other_app
        .open_toplevel("other", "test.other", (200, 140), 0xff80_4020)
        .unwrap();
    parent_app.roundtrip().unwrap();

    let unfocused_dialog = open_child(&mut parent_app, &parent);
    assert_eq!(
        configure_activated_states(&mut parent_app, unfocused_dialog.toplevel),
        [false],
        "a dialog whose parent lacks the keyboard must not get ACTIVATED"
    );

    let (x, y) = NEW_WINDOW_OFFSET;
    compositor.click(x + 40, y + 40);
    parent_app.roundtrip().unwrap();
    let _ = configure_activated_states(&mut parent_app, parent.toplevel);
    let focused_dialog = open_child(&mut parent_app, &parent);
    assert_eq!(
        configure_activated_states(&mut parent_app, focused_dialog.toplevel),
        [true],
        "a dialog whose parent has the keyboard should get ACTIVATED in its first configure"
    );

    let mut shell = compositor.shell();
    let exclusive = shell
        .open_layer(
            LayerRequest {
                namespace: "test-exclusive",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (100, 100),
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff20_4060,
        )
        .unwrap();
    let mut behind_layer = compositor.app();
    let behind_win = behind_layer
        .open_toplevel("behind", "test.behind", (120, 80), 0xff40_6020)
        .unwrap();
    assert_eq!(
        configure_activated_states(&mut behind_layer, behind_win.toplevel),
        [false],
        "a window opened while an exclusive layer holds the keyboard must not get ACTIVATED"
    );
    shell
        .request(exclusive.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.roundtrip().unwrap();
    behind_layer.roundtrip().unwrap();
    assert_eq!(
        configure_activated_states(&mut behind_layer, behind_win.toplevel),
        [true],
        "the window should be activated once the exclusive layer closes"
    );

    compositor.with(|state| {
        state.set_typing_quiet(Duration::from_millis(600));
        state.set_starting_app_hold(Duration::from_millis(1500));
    });
    let mut thread_actions = WindowsClient::connect(&thread_socket.path).unwrap();
    assert_eq!(thread_actions.starting_app().unwrap(), Answer::Done);
    compositor.key(KEY_A, true);
    let mut held_app = compositor.app();
    let held_win = held_app
        .open_toplevel("held", "test.held", (120, 80), 0xff60_2040)
        .unwrap();
    compositor.key(KEY_A, false);
    assert_eq!(
        configure_activated_states(&mut held_app, held_win.toplevel),
        [false],
        "a window opened during a typing hold must not get ACTIVATED"
    );
}

#[test]
fn a_window_whose_activation_prediction_fails_at_map_is_configured_inactive() {
    let compositor = Compositor::start();

    let mut locked_mid_flight = compositor.app();
    let win_a = commit_unmapped_toplevel(&mut locked_mid_flight, None);
    assert_eq!(
        configure_activated_states(&mut locked_mid_flight, win_a.toplevel),
        [true],
        "initial configure while unlocked should predict ACTIVATED"
    );
    compositor.with(|state| state.lock("test"));
    locked_mid_flight.redraw(&win_a, (120, 80), 0xffc0_2020).unwrap();
    assert_eq!(
        configure_activated_states(&mut locked_mid_flight, win_a.toplevel),
        [false],
        "locking before map must send a configure without ACTIVATED"
    );
    compositor.with(crowbar_compositor::State::unlock);

    compositor.with(|state| state.lock("test"));
    let mut unlocked_mid_flight = compositor.app();
    let win_c = commit_unmapped_toplevel(&mut unlocked_mid_flight, None);
    assert_eq!(
        configure_activated_states(&mut unlocked_mid_flight, win_c.toplevel),
        [false],
        "initial configure while locked should predict inactive"
    );
    compositor.with(crowbar_compositor::State::unlock);
    unlocked_mid_flight.redraw(&win_c, (120, 80), 0xff20_8040).unwrap();
    assert_eq!(
        configure_activated_states(&mut unlocked_mid_flight, win_c.toplevel),
        [true],
        "unlocking before map must activate the window at map"
    );

    let mut parent_app = compositor.app();
    let parent = parent_app
        .open_toplevel("parent", "test.parent", (200, 140), 0xff20_4080)
        .unwrap();
    let dialog = commit_unmapped_toplevel(&mut parent_app, Some(&parent));
    assert_eq!(
        configure_activated_states(&mut parent_app, dialog.toplevel),
        [true],
        "dialog committed while parent has focus should predict ACTIVATED"
    );
    let mut stealer = compositor.app();
    let _other = stealer
        .open_toplevel("other", "test.other", (200, 140), 0xff80_4020)
        .unwrap();
    parent_app.redraw(&dialog, (100, 60), 0xff20_c020).unwrap();
    assert_eq!(
        configure_activated_states(&mut parent_app, dialog.toplevel),
        [false],
        "dialog whose parent lost focus before map must be configured inactive"
    );

    compositor.with(|state| {
        state.set_typing_quiet(Duration::from_millis(600));
        state.set_starting_app_hold(Duration::from_millis(1500));
    });
    let mut typer = compositor.app();
    typer.listen_to_keyboard().unwrap();
    let _typer_win = typer
        .open_toplevel("typer", "test.typer", (200, 120), 0xff20_4080)
        .unwrap();

    let mut typed_mid_flight = compositor.app();
    let win_b = commit_unmapped_toplevel(&mut typed_mid_flight, None);
    assert_eq!(
        configure_activated_states(&mut typed_mid_flight, win_b.toplevel),
        [true],
        "initial configure before typing starts should predict ACTIVATED"
    );
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread_actions = WindowsClient::connect(&socket.path).unwrap();
    assert_eq!(thread_actions.starting_app().unwrap(), Answer::Done);
    compositor.key(KEY_A, true);
    typed_mid_flight.redraw(&win_b, (120, 80), 0xff40_2080).unwrap();
    compositor.key(KEY_A, false);
    assert_eq!(
        configure_activated_states(&mut typed_mid_flight, win_b.toplevel),
        [false],
        "starting a typing hold before map must send a configure without ACTIVATED"
    );

    let unplugged = Compositor::start();
    let mut no_output_app = unplugged.app();
    let orphan = commit_unmapped_toplevel(&mut no_output_app, None);
    assert_eq!(
        configure_activated_states(&mut no_output_app, orphan.toplevel),
        [true],
        "initial configure with an output should predict ACTIVATED"
    );
    unplugged.with(|state| {
        let output = state.outputs()[0].number;
        state.remove_output(output);
    });
    no_output_app.redraw(&orphan, (120, 80), 0xff40_6080).unwrap();
    assert_eq!(
        configure_activated_states(&mut no_output_app, orphan.toplevel),
        [false],
        "removing the last output before map must send a configure without ACTIVATED"
    );
}

#[test]
fn a_window_opened_during_the_persons_ask_has_no_activated_until_dismissed() {
    let (compositor, socket) = crate::ask::start_with_root_helper(own_uid());
    let mut rh = crate::ask::RootHelperClient::connect(&socket);
    let act = crate::ask::install_act("ripgrep");
    rh.send(&crate::ask::person_ask("ask-focus-1", &act));
    crate::ask::wait_for_ask(&compositor);

    let mut app = compositor.app();
    let win = app
        .open_toplevel("behind-ask", "test.behind_ask", (120, 80), 0xff20_4080)
        .unwrap();
    assert_eq!(
        configure_activated_states(&mut app, win.toplevel),
        [false],
        "a window opened while the person's ask holds the keyboard must not get ACTIVATED"
    );

    tap(&compositor, KEY_ESC);
    crate::ask::wait_for_no_ask(&compositor);
    let _ = rh.recv();
    app.roundtrip().unwrap();
    assert_eq!(
        configure_activated_states(&mut app, win.toplevel),
        [true],
        "dismissing the person's ask should activate the window that mapped behind it"
    );
}

#[test]
fn maximized_or_fullscreen_window_whose_output_resizes_before_map_gets_updated_size() {
    let compositor = Compositor::start();
    let (output, initial_w, initial_h) = compositor.with(|state| {
        let out = &state.outputs()[0];
        let rect = out.rect();
        (out.number, rect.width, rect.height)
    });
    let frame = 2 * FRAME_WIDTH;

    let mut steady = compositor.app();
    let steady_win = steady
        .open_toplevel_then(
            "steady-max",
            "test.steady_max",
            (120, 80),
            0xff20_4080,
            |client, win| client.request(win.toplevel, xdg_toplevel::Request::SetMaximized),
        )
        .unwrap();
    assert_eq!(
        configure_details(&mut steady, steady_win.toplevel),
        [(initial_w - frame, initial_h - frame - 30, true)],
        "pre-commit maximized window without output resize needs only one configure"
    );

    let commit_with_mode = |client: &mut Client, fullscreen: bool| {
        use fulcrum_wire::protocol::xdg_shell::xdg_wm_base;
        let wm_base = client.bind(xdg_wm_base::NAME, 6).unwrap();
        let surface = client.create_surface().unwrap();
        let xdg = client.new_id(xdg_surface::NAME);
        client
            .request(
                wm_base,
                xdg_wm_base::Request::GetXdgSurface {
                    id: xdg,
                    surface: ObjectId(surface),
                },
            )
            .unwrap();
        let toplevel = client.new_id(xdg_toplevel::NAME);
        client
            .request(xdg.0, xdg_surface::Request::GetToplevel { id: toplevel })
            .unwrap();
        if fullscreen {
            client
                .request(toplevel.0, xdg_toplevel::Request::SetFullscreen { output: None })
                .unwrap();
        } else {
            client.request(toplevel.0, xdg_toplevel::Request::SetMaximized).unwrap();
        }
        client.request(surface, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        Toplevel {
            surface,
            xdg_surface: xdg.0,
            toplevel: toplevel.0,
        }
    };

    let mut max_client = compositor.app();
    let max_win = commit_with_mode(&mut max_client, false);
    assert_eq!(
        configure_details(&mut max_client, max_win.toplevel),
        [(initial_w - frame, initial_h - frame - 30, true)]
    );
    let mut fs_client = compositor.app();
    let fs_win = commit_with_mode(&mut fs_client, true);
    assert_eq!(
        configure_details(&mut fs_client, fs_win.toplevel),
        [(initial_w, initial_h, true)]
    );

    compositor.with(move |state| state.resize_output(output, (1600, 900)));

    max_client.redraw(&max_win, (120, 80), 0xff40_8020).unwrap();
    assert_eq!(
        configure_details(&mut max_client, max_win.toplevel),
        [(1600 - frame, 900 - frame - 30, true)],
        "maximized window whose output resized before map must receive the new maximized size"
    );

    fs_client.redraw(&fs_win, (120, 80), 0xff80_2040).unwrap();
    assert_eq!(
        configure_details(&mut fs_client, fs_win.toplevel),
        [(1600, 900, true)],
        "fullscreen window whose output resized before map must receive the new fullscreen size"
    );
}

#[test]
fn unmapping_and_remapping_a_window_keeps_single_activated_configure() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let window = app
        .open_toplevel("remap", "test.remap", (120, 80), 0xff20_c080)
        .unwrap();
    assert_eq!(configure_activated_states(&mut app, window.toplevel), [true]);

    app.show(window.surface, None).unwrap();
    app.roundtrip().unwrap();
    assert_eq!(configure_activated_states(&mut app, window.toplevel), []);

    app.request(window.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    assert_eq!(configure_activated_states(&mut app, window.toplevel), [true]);

    app.redraw(&window, (120, 80), 0xff20_c080).unwrap();
    assert_eq!(
        configure_activated_states(&mut app, window.toplevel),
        [],
        "remapping should not send a redundant second configure"
    );
}

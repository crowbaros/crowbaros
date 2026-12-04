//! Keyboard focus: which new window takes the keyboard, and where the
//! keyboard goes when the window holding it closes.

use crate::common;

use common::{Compositor, control::Control};
use crowbar_compositor::{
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

    // The parent is set before the dialog maps, as toolkits do.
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
    // Another app's window opens, and takes the keyboard from the parent.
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
fn open_child(client: &mut Client, parent: &Toplevel) -> Toplevel {
    use fulcrum_wire::protocol::{
        wayland::wl_surface,
        xdg_shell::{xdg_surface, xdg_wm_base},
    };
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
    client
        .request(
            toplevel.0,
            xdg_toplevel::Request::SetParent {
                parent: Some(ObjectId(parent.toplevel)),
            },
        )
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    let window = Toplevel {
        surface,
        xdg_surface: xdg.0,
        toplevel: toplevel.0,
    };
    client.redraw(&window, (100, 60), 0xff20_c020).unwrap();
    window
}

/// Closes a toplevel cleanly, destroying its xdg objects and surface.
fn close_window(client: &mut Client, window: &Toplevel) {
    client.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    client
        .request(window.xdg_surface, xdg_surface::Request::Destroy)
        .unwrap();
    client.request(window.surface, wl_surface::Request::Destroy).unwrap();
    client.roundtrip().unwrap();
}

/// Presses and releases one key.
fn tap(compositor: &Compositor, key: u32) {
    compositor.key(key, true);
    compositor.key(key, false);
}

/// Whether the last configure on `toplevel` marked it activated.
fn last_activated(client: &mut Client, toplevel: u32) -> bool {
    let mut last = None;
    while let Some(event) = client.take_event(toplevel, "configure") {
        last = Some(event);
    }
    let event = last.expect("no configure");
    let [_, _, Arg::Array(states)] = event.args.as_slice() else {
        panic!("{event:?}");
    };
    states
        .as_chunks::<4>()
        .0
        .iter()
        .any(|state| u32::from_ne_bytes(*state) == xdg_toplevel::state::ACTIVATED)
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

    // Closing C returns the keyboard to B.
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

    // Closing B returns the keyboard to A, and Super+W now asks A to close.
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
    // Same-client dialog.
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

    // Cross-client dialog via xdg-foreign, as a file picker opens over an app.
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

    // Client B opens two windows and then disconnects without closing either.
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
    // Window A on workspace 1.
    let mut a = compositor.app();
    a.listen_to_keyboard().unwrap();
    a.open_toplevel("A", "test.a", (300, 200), 0xffc0_2020).unwrap();

    // Switch to workspace 2, open B, then close B: A on workspace 1 must not take focus.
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

    // Back on workspace 1: a window opened while locked never had the keyboard, so
    // closing A does not hand it the keyboard either.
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
    compositor.with(|state| state.unlock());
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

    // Agent's drawer takes the keyboard; closing B behind it leaves the drawer focused.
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

    // Putting the drawer away when the window before it (B) closed gives A nothing.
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

    // Popped-out Agent window behaves the same: closing it does not bypass unfocus_agent.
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

    // Exclusive overlay layer (launcher) holds the keyboard while B closes,
    // and closing the layer returns focus to A.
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

    // On-demand layer holds focus when clicked; closing it leaves focus unset as before.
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

    // Lock screen keeps the keyboard when a window closes while locked.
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

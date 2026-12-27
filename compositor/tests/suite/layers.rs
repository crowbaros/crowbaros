//! The Wayland socket as the shell sees it: layer surfaces, where they go,
//! and the room they reserve.

use crate::common;

use common::{Compositor, OUTPUT_SIZE};
use crowbar_compositor::geometry::Rect;
use crowbar_probe::{Client, LayerRequest};
use fulcrum_wire::{
    Arg,
    protocol::{
        wayland::wl_surface,
        wlr_layer_shell_unstable_v1::{zwlr_layer_shell_v1, zwlr_layer_surface_v1},
    },
};

use zwlr_layer_surface_v1::{
    anchor::{BOTTOM, LEFT, RIGHT, TOP},
    keyboard_interactivity::{EXCLUSIVE, ON_DEMAND},
};

const BACKGROUND: u32 = 0;
const TOP_LAYER: u32 = 2;
const OVERLAY: u32 = 3;

fn bar(namespace: &str) -> LayerRequest<'_> {
    LayerRequest {
        namespace,
        layer: TOP_LAYER,
        anchor: TOP | LEFT | RIGHT,
        size: (0, 44),
        exclusive_zone: 44,
        keyboard: 0,
    }
}

/// The bar reserves 44 at the top and the dock 96 at the bottom, the sizes
/// the shell uses.
#[test]
fn the_shells_layers_get_their_size_and_reserve_their_room() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();

    let bar = shell.open_layer(bar("test-bar"), 0xff20_4060).unwrap();
    let dock = shell
        .open_layer(
            LayerRequest {
                namespace: "test-dock",
                layer: TOP_LAYER,
                anchor: BOTTOM,
                size: (400, 96),
                exclusive_zone: 96,
                keyboard: 0,
            },
            0xff40_6020,
        )
        .unwrap();

    assert_eq!(bar.size, (OUTPUT_SIZE.0 as u32, 44));
    assert_eq!(dock.size, (400, 96));
    let usable = compositor.with(|state| {
        let output = state.outputs()[0].number;
        state.usable_area(output)
    });
    assert_eq!(usable, Rect::new(0, 44, OUTPUT_SIZE.0, OUTPUT_SIZE.1 - 44 - 96));
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(0, 0), Some(0xff20_4060));
    assert_eq!(screen.pixel(OUTPUT_SIZE.0 / 2, OUTPUT_SIZE.1 - 1), Some(0xff40_6020));
}

#[test]
fn a_new_window_opens_below_the_bar() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.open_layer(bar("test-bar"), 0xff20_4060).unwrap();
    let mut client = compositor.app();

    client
        .open_toplevel("app", "test.app", (300, 200), 0xffff_ffff)
        .unwrap();

    let at = compositor.with(|state| state.window_rects()[0]);
    assert_eq!((at.x, at.y), (48, 44 + 48));
}

#[test]
fn background_layers_are_below_windows_and_overlays_above() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "test-wallpaper",
                layer: BACKGROUND,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xff11_2233,
        )
        .unwrap();
    let mut client = compositor.app();
    client
        .open_toplevel("app", "test.app", (300, 200), 0xffff_ffff)
        .unwrap();
    shell
        .open_layer(
            LayerRequest {
                namespace: "test-overlay",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (100, 100),
                exclusive_zone: 0,
                keyboard: 0,
            },
            0xff00_00ff,
        )
        .unwrap();
    compositor.wait_until_still();

    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(1000, 600), Some(0xff11_2233), "the wallpaper");
    assert_eq!(
        screen.pixel(200, 200),
        Some(0xffff_ffff),
        "the window, over the wallpaper"
    );
    assert_eq!(screen.pixel(60, 60), Some(0xff00_00ff), "the overlay, over the window");
}

/// A layer that ignores exclusive zones (-1) covers the whole output, and
/// the first layer to reserve room keeps it.
#[test]
fn exclusive_zones_are_kept_in_the_order_layers_were_made() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.open_layer(bar("first"), 0xff20_4060).unwrap();
    let second = shell.open_layer(bar("second"), 0xff60_4020).unwrap();
    assert_eq!(second.size, (OUTPUT_SIZE.0 as u32, 44));
    let rects = compositor.with(|state| state.layer_rects_by_namespace());
    assert_eq!(rects[0], ("first".into(), Rect::new(0, 0, OUTPUT_SIZE.0, 44)));
    assert_eq!(rects[1], ("second".into(), Rect::new(0, 44, OUTPUT_SIZE.0, 44)));
}

#[test]
fn a_layer_that_changes_its_zone_moves_the_usable_area() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let bar = shell.open_layer(bar("test-bar"), 0xff20_4060).unwrap();
    shell
        .request(
            bar.layer_surface,
            zwlr_layer_surface_v1::Request::SetExclusiveZone { zone: 60 },
        )
        .unwrap();
    shell.request(bar.surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));
    assert_eq!(usable.y, 60);
}

fn refused(compositor: &Compositor, code: u32, send: impl FnOnce(&mut Client)) {
    let mut shell = compositor.shell();
    send(&mut shell);
    assert!(shell.roundtrip().is_err(), "the compositor accepted it");
    let error = shell.error.clone().expect("a protocol error");
    assert_eq!(error.code, code, "{error:?}");
}

#[test]
fn the_layer_shell_errors() {
    let compositor = Compositor::start();
    refused(&compositor, zwlr_layer_surface_v1::error::INVALID_SIZE, |shell| {
        let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
        let surface = shell.create_surface().unwrap();
        let id = shell.new_id(zwlr_layer_surface_v1::NAME);
        shell
            .request(
                layer_shell,
                zwlr_layer_shell_v1::Request::GetLayerSurface {
                    id,
                    surface: fulcrum_wire::ObjectId(surface),
                    output: None,
                    layer: TOP_LAYER,
                    namespace: "bad".into(),
                },
            )
            .unwrap();
        shell
            .request(id.0, zwlr_layer_surface_v1::Request::SetAnchor { anchor: TOP })
            .unwrap();
        shell.request(surface, wl_surface::Request::Commit).unwrap();
    });
    refused(&compositor, zwlr_layer_shell_v1::error::INVALID_LAYER, |shell| {
        let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
        let surface = shell.create_surface().unwrap();
        let id = shell.new_id(zwlr_layer_surface_v1::NAME);
        shell
            .request(
                layer_shell,
                zwlr_layer_shell_v1::Request::GetLayerSurface {
                    id,
                    surface: fulcrum_wire::ObjectId(surface),
                    output: None,
                    layer: 9,
                    namespace: "bad".into(),
                },
            )
            .unwrap();
    });
    refused(
        &compositor,
        zwlr_layer_surface_v1::error::INVALID_SURFACE_STATE,
        |shell| {
            let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
            let surface = shell.create_surface().unwrap();
            let id = shell.new_id(zwlr_layer_surface_v1::NAME);
            shell
                .request(
                    layer_shell,
                    zwlr_layer_shell_v1::Request::GetLayerSurface {
                        id,
                        surface: fulcrum_wire::ObjectId(surface),
                        output: None,
                        layer: TOP_LAYER,
                        namespace: "early".into(),
                    },
                )
                .unwrap();
            shell
                .request(id.0, zwlr_layer_surface_v1::Request::SetSize { width: 10, height: 10 })
                .unwrap();
            let buffer = shell.shm_buffer((10, 10), 0xffff_ffff).unwrap();
            shell.show(surface, Some(&buffer)).unwrap();
        },
    );
}

#[test]
fn commits_without_a_buffer_before_the_first_buffer_leave_the_layer_ready_to_map() {
    for (before_ack, after_ack) in (0..=2).flat_map(|before| (0..=2).map(move |after| (before, after))) {
        let compositor = Compositor::start();
        let mut shell = compositor.shell();
        let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
        let surface = shell.create_surface().unwrap();
        let layer = shell.new_id(zwlr_layer_surface_v1::NAME);
        shell
            .request(
                layer_shell,
                zwlr_layer_shell_v1::Request::GetLayerSurface {
                    id: layer,
                    surface: fulcrum_wire::ObjectId(surface),
                    output: None,
                    layer: OVERLAY,
                    namespace: "test-osd".into(),
                },
            )
            .unwrap();
        shell
            .request(
                layer.0,
                zwlr_layer_surface_v1::Request::SetSize { width: 0, height: 44 },
            )
            .unwrap();
        shell
            .request(
                layer.0,
                zwlr_layer_surface_v1::Request::SetAnchor {
                    anchor: BOTTOM | LEFT | RIGHT,
                },
            )
            .unwrap();
        for _ in 0..=before_ack {
            shell.request(surface, wl_surface::Request::Commit).unwrap();
        }
        shell
            .wait_until(|client| client.layer_sizes.contains_key(&layer.0))
            .unwrap();
        for _ in 0..after_ack {
            shell.request(surface, wl_surface::Request::Commit).unwrap();
        }
        let size = shell.layer_sizes[&layer.0];
        let buffer = shell.shm_buffer((size.0 as i32, size.1 as i32), 0xff20_4060).unwrap();
        shell.show(surface, Some(&buffer)).unwrap();

        let reply = shell.roundtrip();
        assert!(
            reply.is_ok(),
            "after {before_ack} commit(s) without a buffer before the acknowledgement and {after_ack} after: {:?}",
            shell.error
        );
        assert_eq!(
            compositor.screen(0).pixel(OUTPUT_SIZE.0 / 2, OUTPUT_SIZE.1 - 1),
            Some(0xff20_4060),
            "after {before_ack} commit(s) without a buffer before the acknowledgement and {after_ack} after, the layer is not shown"
        );
    }
}

#[test]
fn a_preloaded_launcher_gets_a_new_configure_after_explicitly_detaching_before_its_first_buffer() {
    use crowbar_probe::KeyEvent;

    for (initial_null, acknowledge) in [(false, false), (false, true), (true, false), (true, true)] {
        let compositor = Compositor::start();
        let mut shell = compositor.shell();
        shell.listen_to_keyboard().unwrap();
        let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
        let surface = shell.create_surface().unwrap();
        let layer = shell.new_id(zwlr_layer_surface_v1::NAME);
        shell
            .request(
                layer_shell,
                zwlr_layer_shell_v1::Request::GetLayerSurface {
                    id: layer,
                    surface: fulcrum_wire::ObjectId(surface),
                    output: None,
                    layer: OVERLAY,
                    namespace: "crowbaros-launcher".into(),
                },
            )
            .unwrap();
        shell
            .request(
                layer.0,
                zwlr_layer_surface_v1::Request::SetSize {
                    width: 200,
                    height: 100,
                },
            )
            .unwrap();
        shell.auto_ack_layers = acknowledge;
        if initial_null {
            shell.show(surface, None).unwrap();
        } else {
            shell.request(surface, wl_surface::Request::Commit).unwrap();
        }
        if acknowledge {
            shell.roundtrip().unwrap();
        }
        shell.show(surface, None).unwrap();
        shell.roundtrip().unwrap();
        assert_eq!(shell.layer_sizes.remove(&layer.0), Some((200, 100)));
        shell.auto_ack_layers = true;
        let child = shell.create_surface().unwrap();
        shell.subsurface(child, surface).unwrap();
        shell.show(child, None).unwrap();
        shell.roundtrip().unwrap();
        assert!(!shell.layer_sizes.contains_key(&layer.0));

        shell
            .request(
                layer.0,
                zwlr_layer_surface_v1::Request::SetSize {
                    width: 200,
                    height: 100,
                },
            )
            .unwrap();
        shell
            .request(
                layer.0,
                zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                    keyboard_interactivity: EXCLUSIVE,
                },
            )
            .unwrap();
        if initial_null {
            shell.show(surface, None).unwrap();
        } else {
            shell.request(surface, wl_surface::Request::Commit).unwrap();
        }
        shell.roundtrip().unwrap();
        assert_eq!(shell.layer_sizes.remove(&layer.0), Some((200, 100)));
        shell.show(child, None).unwrap();
        shell.roundtrip().unwrap();
        assert!(!shell.layer_sizes.contains_key(&layer.0));
        let buffer = shell.shm_buffer((200, 100), 0xff20_4060).unwrap();
        shell.show(surface, Some(&buffer)).unwrap();
        shell.roundtrip().unwrap();
        assert_eq!(
            compositor.screen(0).pixel(OUTPUT_SIZE.0 / 2, OUTPUT_SIZE.1 / 2),
            Some(0xff20_4060)
        );
        compositor.key(30, true);
        compositor.key(30, false);
        assert!(
            shell
                .take_keys()
                .unwrap()
                .contains(&KeyEvent::Key { key: 30, pressed: true })
        );
    }
}

/// Binds the newest output.
pub(super) fn bind_the_last_output(shell: &mut Client) -> u32 {
    let output = shell
        .globals
        .iter()
        .filter(|global| global.interface == "wl_output")
        .map(|global| global.name)
        .max()
        .unwrap();
    let id = shell.new_id("wl_output");
    shell
        .request(
            2,
            fulcrum_wire::protocol::wayland::wl_registry::Request::Bind {
                name: output,
                id: fulcrum_wire::DynamicNewId {
                    interface: "wl_output".into(),
                    version: 4,
                    id: id.0,
                },
            },
        )
        .unwrap();
    id.0
}

/// Opens a layer that names `wl_output`, and returns its layer surface.
fn open_on(shell: &mut Client, wl_output: u32, namespace: &str) -> u32 {
    let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
    let surface = shell.create_surface().unwrap();
    let id = shell.new_id(zwlr_layer_surface_v1::NAME);
    shell
        .request(
            layer_shell,
            zwlr_layer_shell_v1::Request::GetLayerSurface {
                id,
                surface: fulcrum_wire::ObjectId(surface),
                output: Some(fulcrum_wire::ObjectId(wl_output)),
                layer: TOP_LAYER,
                namespace: namespace.into(),
            },
        )
        .unwrap();
    shell
        .request(id.0, zwlr_layer_surface_v1::Request::SetSize { width: 10, height: 10 })
        .unwrap();
    shell.request(surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    id.0
}

#[test]
fn a_layer_on_an_output_that_goes_is_closed() {
    let compositor = Compositor::start();
    let second = compositor.with(|state| state.add_output("TEST-2", OUTPUT_SIZE, 60_000));
    let mut shell = compositor.shell();
    let output = bind_the_last_output(&mut shell);
    let layer = open_on(&mut shell, output, "second-bar");
    compositor.with(move |state| state.remove_output(second));
    shell.roundtrip().unwrap();
    assert!(shell.take_event(layer, "closed").is_some());
}

#[test]
fn a_click_gives_the_keyboard_to_a_layer_only_if_the_layer_takes_keys() {
    use crowbar_probe::KeyEvent;
    const KEY_A: u32 = 30;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let mut layer = |name, anchor, keyboard| {
        shell
            .open_layer(
                LayerRequest {
                    namespace: name,
                    layer: TOP_LAYER,
                    anchor,
                    size: (0, 44),
                    exclusive_zone: 44,
                    keyboard,
                },
                0xff20_4060,
            )
            .unwrap();
    };
    layer("test-bar", TOP | LEFT | RIGHT, 0);
    layer("test-on-demand", BOTTOM | LEFT | RIGHT, ON_DEMAND);

    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert!(shell.take_keys().unwrap().is_empty());

    compositor.click(600, 20);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(
        shell.take_keys().unwrap(),
        [],
        "a layer that takes no keys got the keyboard"
    );

    compositor.click(600, OUTPUT_SIZE.1 - 20);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    let seen = shell.take_keys().unwrap();
    assert!(
        seen.contains(&KeyEvent::Key {
            key: KEY_A,
            pressed: true
        }),
        "{seen:?}"
    );
}

#[test]
fn an_exclusive_overlay_takes_the_keyboard_until_it_unmaps() {
    use crowbar_probe::KeyEvent;
    const KEY_A: u32 = 30;
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("app", "test.app", (300, 200), 0xffc0_2020).unwrap();
    app.take_keys().unwrap();
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let overlay = shell
        .open_layer(
            LayerRequest {
                namespace: "test-launcher",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (40, 40),
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff20_4060,
        )
        .unwrap();

    let key = KeyEvent::Key {
        key: KEY_A,
        pressed: true,
    };
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert!(
        shell.take_keys().unwrap().contains(&key),
        "mapping did not focus the overlay"
    );
    assert_eq!(app.take_keys().unwrap(), [KeyEvent::Leave]);

    compositor.click(100, 100);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert!(shell.take_keys().unwrap().contains(&key), "a click outside took focus");
    assert!(app.take_keys().unwrap().is_empty());

    shell.show(overlay.surface, None).unwrap();
    shell.roundtrip().unwrap();
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(shell.take_keys().unwrap(), [KeyEvent::Leave]);
    assert!(
        app.take_keys().unwrap().contains(&key),
        "unmapping did not restore focus"
    );
}

#[test]
fn an_exclusive_overlay_precedes_a_top_layer_and_defers_new_window_focus() {
    use crowbar_probe::KeyEvent::{Enter, Leave};
    let compositor = Compositor::start();
    let mut overlay = compositor.shell();
    let mut top = compositor.shell();
    let mut app = compositor.app();
    overlay.listen_to_keyboard().unwrap();
    top.listen_to_keyboard().unwrap();
    app.listen_to_keyboard().unwrap();
    let request = LayerRequest {
        namespace: "test-exclusive",
        layer: OVERLAY,
        anchor: TOP | LEFT,
        size: (40, 40),
        exclusive_zone: 0,
        keyboard: EXCLUSIVE,
    };
    let overlay_window = overlay.open_layer(request, 0xff20_4060).unwrap();
    let top_window = top
        .open_layer(
            LayerRequest {
                layer: TOP_LAYER,
                ..request
            },
            0xff40_6020,
        )
        .unwrap();
    assert_eq!(overlay.take_keys().unwrap(), [Enter { keys: vec![] }]);
    assert!(top.take_keys().unwrap().is_empty());

    app.open_toplevel("app", "test.app", (300, 200), 0xffc0_2020).unwrap();
    assert!(overlay.take_keys().unwrap().is_empty());
    assert!(app.take_keys().unwrap().is_empty());

    overlay
        .request(overlay_window.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    assert_eq!(overlay.take_keys().unwrap(), [Leave]);
    assert_eq!(top.take_keys().unwrap(), [Enter { keys: vec![] }]);

    top.request(top_window.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    assert_eq!(top.take_keys().unwrap(), [Leave]);
    assert_eq!(app.take_keys().unwrap(), [Enter { keys: vec![] }]);
}

#[test]
fn the_editor_gets_the_keyboard_back_after_the_launcher_or_clipboard_picker_closes() {
    use crowbar_probe::KeyEvent::{Enter, Leave};

    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let mut editor = compositor.shell();
    let mut popover = compositor.shell();
    editor.listen_to_keyboard().unwrap();
    popover.listen_to_keyboard().unwrap();
    assert!(
        control
            .ask(r#"{"op":"prepare_screenshot"}"#)
            .contains(r#""reply":"screenshot""#)
    );
    let request = LayerRequest {
        namespace: "crowbaros-capture",
        layer: OVERLAY,
        anchor: TOP | BOTTOM | LEFT | RIGHT,
        size: (0, 0),
        exclusive_zone: -1,
        keyboard: EXCLUSIVE,
    };
    editor.open_layer(request, 0xff55_3322).unwrap();
    assert_eq!(editor.take_keys().unwrap(), [Enter { keys: vec![] }]);
    for namespace in ["crowbaros-launcher", "crowbaros-picker"] {
        let layer = popover
            .open_layer(LayerRequest { namespace, ..request }, 0xff55_6677)
            .unwrap();
        assert_eq!(popover.take_keys().unwrap(), [Enter { keys: vec![] }]);
        assert_eq!(editor.take_keys().unwrap(), [Leave]);
        popover.show(layer.surface, None).unwrap();
        popover.roundtrip().unwrap();
        assert_eq!(popover.take_keys().unwrap(), [Leave]);
        assert_eq!(editor.take_keys().unwrap(), [Enter { keys: vec![] }]);
    }
}

#[test]
fn screenshot_layer_stays_on_its_prepared_fractionally_scaled_output() {
    let compositor = Compositor::start();
    compositor.with(|state| {
        let number = state.add_output("TEST-2", (900, 600), 60_000);
        state.set_output_scale(number, 150).unwrap();
    });
    let mut control = common::control::Control::connect(&compositor);
    let mut shell = compositor.shell();
    compositor.with(|state| state.pointer_moved(1300.25, 30.5));
    let reply = control.ask(r#"{"op":"prepare_screenshot"}"#);
    assert!(reply.contains(r#""pointer":[20.25,30.5]"#), "{reply}");
    assert!(
        reply.contains(r#""output":"TEST-2","width":720,"height":480,"scale_120":150"#),
        "{reply}"
    );
    compositor.pointer(0, 0);
    let overlay = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-capture",
                layer: OVERLAY,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            0xff123456,
        )
        .unwrap();
    assert_eq!(overlay.size, (720, 480));
    compositor.pointer(1300, 30);
    compositor.chord(&[42, 99]);
    assert_eq!(control.message(), r#"{"event":"edit_last_screenshot"}"#);
    compositor.pointer(0, 0);
    shell
        .request(overlay.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    let preview = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-capture-notice",
                layer: OVERLAY,
                anchor: BOTTOM | RIGHT,
                size: (368, 82),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xff66aaee,
        )
        .unwrap();
    assert_eq!(preview.size, (368, 82));
    let secondary = compositor.screen(1);
    assert_eq!(
        secondary.pixel(secondary.width - 5, secondary.height - 5),
        Some(0xff66aaee)
    );
}

const CARD: LayerRequest<'static> = LayerRequest {
    namespace: "crowbaros-capture-notice",
    layer: OVERLAY,
    anchor: BOTTOM | RIGHT,
    size: (368, 82),
    exclusive_zone: -1,
    keyboard: 0,
};
const OVERLAY_OF_SCREENSHOT: LayerRequest<'static> = LayerRequest {
    namespace: "crowbaros-capture",
    layer: OVERLAY,
    anchor: TOP | BOTTOM | LEFT | RIGHT,
    size: (0, 0),
    exclusive_zone: -1,
    keyboard: EXCLUSIVE,
};
const CARD_COLOR: u32 = 0xff66aaee;

fn has_card(compositor: &Compositor, index: usize) -> bool {
    let screen = compositor.screen(index);
    screen.pixel(screen.width - 5, screen.height - 5) == Some(CARD_COLOR)
}

#[test]
fn a_result_card_for_a_display_that_went_opens_where_a_window_would() {
    let compositor = Compositor::start();
    let second = compositor.with(|state| state.add_output("TEST-2", OUTPUT_SIZE, 60_000));
    let mut control = common::control::Control::connect(&compositor);
    let mut shell = compositor.shell();
    compositor.pointer(OUTPUT_SIZE.0 + 120, 80);
    let reply = control.ask(r#"{"op":"prepare_screenshot"}"#);
    assert!(reply.contains(r#""output":"TEST-2""#), "{reply}");
    compositor.with(move |state| state.remove_output(second));
    let card = shell.open_layer(CARD, CARD_COLOR).unwrap();
    assert_eq!(card.size, CARD.size);
    assert!(has_card(&compositor, 0));
}

/// Opens Screenshot's overlay on the first of two displays, a card that names
/// the second, and then a card that names none with the pointer on the second.
/// Returns whether that last card is on each display.
fn a_card_during_screenshot(closes_the_overlay_first: bool) -> [bool; 2] {
    let compositor = Compositor::start();
    compositor.with(|state| state.add_output("TEST-2", OUTPUT_SIZE, 60_000));
    let mut control = common::control::Control::connect(&compositor);
    let mut shell = compositor.shell();
    compositor.pointer(120, 80);
    let reply = control.ask(r#"{"op":"prepare_screenshot"}"#);
    assert!(reply.contains(r#""reply":"screenshot""#), "{reply}");
    let overlay = shell.open_layer(OVERLAY_OF_SCREENSHOT, 0xff123456).unwrap();
    let close = |shell: &mut Client| {
        shell
            .request(overlay.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
            .unwrap();
    };
    if closes_the_overlay_first {
        close(&mut shell);
    }
    let output = bind_the_last_output(&mut shell);
    open_on(&mut shell, output, CARD.namespace);
    if !closes_the_overlay_first {
        close(&mut shell);
    }
    compositor.pointer(OUTPUT_SIZE.0 + 120, 80);
    shell.open_layer(CARD, CARD_COLOR).unwrap();
    [0, 1].map(|index| has_card(&compositor, index))
}

#[test]
fn a_result_card_that_names_its_display_leaves_none_for_the_next() {
    assert_eq!(a_card_during_screenshot(true), [false, true]);
}

#[test]
fn a_recordings_card_leaves_an_open_screenshot_the_display_for_its_own() {
    assert_eq!(a_card_during_screenshot(false), [true, false]);
}

#[test]
fn a_screenshots_card_that_opens_before_its_overlay_goes_leaves_none_for_the_next() {
    let compositor = Compositor::start();
    compositor.with(|state| state.add_output("TEST-2", OUTPUT_SIZE, 60_000));
    let mut control = common::control::Control::connect(&compositor);
    let mut shell = compositor.shell();
    compositor.pointer(120, 80);
    control.ask(r#"{"op":"prepare_screenshot"}"#);
    let overlay = shell.open_layer(OVERLAY_OF_SCREENSHOT, 0xff123456).unwrap();
    compositor.pointer(OUTPUT_SIZE.0 + 120, 80);
    let own = shell.open_layer(CARD, CARD_COLOR).unwrap();
    for layer in [overlay.layer_surface, own.layer_surface] {
        shell.request(layer, zwlr_layer_surface_v1::Request::Destroy).unwrap();
    }
    shell.open_layer(CARD, CARD_COLOR).unwrap();
    assert!(has_card(&compositor, 1));
}

#[test]
fn a_result_card_leaves_screenshot_the_display_it_is_about_to_cover() {
    for names_its_display in [true, false] {
        let compositor = Compositor::start();
        compositor.with(|state| state.add_output("TEST-2", (900, 600), 60_000));
        let mut control = common::control::Control::connect(&compositor);
        let mut shell = compositor.shell();
        compositor.pointer(OUTPUT_SIZE.0 + 120, 80);
        let reply = control.ask(r#"{"op":"prepare_screenshot"}"#);
        assert!(reply.contains(r#""output":"TEST-2""#), "{reply}");
        if names_its_display {
            let output = bind_the_last_output(&mut shell);
            open_on(&mut shell, output, CARD.namespace);
        } else {
            shell.open_layer(CARD, CARD_COLOR).unwrap();
        }
        let overlay = shell.open_layer(OVERLAY_OF_SCREENSHOT, 0xff123456).unwrap();
        assert_eq!(overlay.size, (900, 600), "names its display {names_its_display}");
    }
}

#[test]
fn a_layer_for_a_display_that_has_just_gone_is_closed_and_a_result_card_moves() {
    for (namespace, closed) in [("second-bar", true), (CARD.namespace, false)] {
        let compositor = Compositor::start();
        let second = compositor.with(|state| state.add_output("TEST-2", OUTPUT_SIZE, 60_000));
        let mut shell = compositor.shell();
        let output = bind_the_last_output(&mut shell);
        shell.roundtrip().unwrap();
        compositor.with(move |state| state.remove_output(second));
        let layer = open_on(&mut shell, output, namespace);
        assert_eq!(shell.take_event(layer, "closed").is_some(), closed, "{namespace}");
        assert!(closed || shell.take_event(layer, "configure").is_some(), "{namespace}");
    }
}

#[test]
fn screenshot_status_follows_the_pointer_after_cancelling_on_another_display() {
    let compositor = Compositor::start();
    compositor.with(|state| state.add_output("TEST-2", OUTPUT_SIZE, 60_000));
    let mut control = common::control::Control::connect(&compositor);
    let mut shell = compositor.shell();
    compositor.pointer(120, 80);
    assert!(
        control
            .ask(r#"{"op":"prepare_screenshot"}"#)
            .contains(r#""reply":"screenshot""#)
    );
    let capture = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-capture",
                layer: OVERLAY,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            0xff123456,
        )
        .unwrap();
    shell
        .request(capture.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    compositor.pointer(OUTPUT_SIZE.0 + 120, 80);
    shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-capture-status",
                layer: OVERLAY,
                anchor: BOTTOM | RIGHT,
                size: (368, 82),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xff66aaee,
        )
        .unwrap();
    let corner = |index| {
        let screen = compositor.screen(index);
        screen.pixel(screen.width - 5, screen.height - 5)
    };
    assert_eq!(corner(1), Some(0xff66aaee));
    assert_ne!(corner(0), Some(0xff66aaee));
}

#[test]
fn a_layer_that_maps_under_a_still_pointer_gets_the_pointer_and_its_click() {
    const BTN_LEFT: u32 = 0x110;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    compositor.pointer(600, 20);
    assert!(shell.take_pointer_events().unwrap().is_empty());

    shell.open_layer(bar("test-card"), 0xff20_4060).unwrap();
    let names = |client: &mut Client| -> Vec<&'static str> {
        client
            .take_pointer_events()
            .unwrap()
            .into_iter()
            .map(|event| event.name)
            .collect()
    };
    assert_eq!(
        names(&mut shell),
        ["enter"],
        "the new layer was not told the pointer is on it"
    );

    compositor.with(|state| state.pointer_button(BTN_LEFT, true, 1));
    assert_eq!(
        names(&mut shell),
        ["button"],
        "the click missed the layer under the pointer"
    );
}

#[test]
fn a_layer_that_unmaps_under_a_still_pointer_gives_the_pointer_to_what_is_below() {
    use fulcrum_wire::{ObjectId, codec::Arg};
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    let wallpaper = shell
        .open_layer(
            LayerRequest {
                namespace: "test-wallpaper",
                layer: BACKGROUND,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xff11_2233,
        )
        .unwrap();
    let card = shell.open_layer(bar("test-card"), 0xff20_4060).unwrap();
    compositor.pointer(600, 20);
    let crossings = |client: &mut Client| -> Vec<(&'static str, u32)> {
        client
            .take_pointer_events()
            .unwrap()
            .into_iter()
            .filter_map(|event| match (event.name, event.args.get(1)) {
                ("enter" | "leave", Some(Arg::Object(Some(ObjectId(surface))))) => Some((event.name, *surface)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(crossings(&mut shell).last(), Some(&("enter", card.surface)));

    shell.show(card.surface, None).unwrap();
    assert_eq!(
        crossings(&mut shell),
        [("leave", card.surface), ("enter", wallpaper.surface)],
        "the pointer stayed on a layer that unmapped"
    );
}

#[test]
fn a_client_that_asks_for_its_pointer_after_mapping_under_it_is_entered() {
    const BTN_LEFT: u32 = 0x110;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    compositor.pointer(600, 20);
    shell.open_layer(bar("test-card"), 0xff20_4060).unwrap();
    compositor.wait_until_still();
    compositor.with(|state| {
        state.pointer_button(BTN_LEFT, true, 1);
        state.pointer_button(BTN_LEFT, false, 2);
    });
    shell.listen_to_pointer().unwrap();
    let names = |client: &mut Client| -> Vec<&'static str> {
        client
            .take_pointer_events()
            .unwrap()
            .into_iter()
            .map(|event| event.name)
            .collect()
    };
    assert_eq!(names(&mut shell), ["enter"], "the new pointer was not entered");

    compositor.with(|state| state.pointer_button(BTN_LEFT, true, 3));
    assert_eq!(names(&mut shell), ["button"]);
}

#[test]
fn a_pointer_asked_for_with_a_surface_that_covers_it_enters_only_that_surface() {
    use fulcrum_wire::{ObjectId, codec::Arg, protocol::wayland};
    use std::sync::mpsc;
    let compositor = Compositor::start();
    let mut app = compositor.shell();
    let window = app.open_layer(bar("test-bar"), 0xff20_4060).unwrap();
    compositor.pointer(20, 20);
    let covering = app.create_surface().unwrap();
    app.subsurface(covering, window.surface).unwrap();
    let buffer = app.shm_buffer((100, 40), 0xff00_ff00).unwrap();
    app.show(covering, Some(&buffer)).unwrap();
    let seat = app.bind(wayland::wl_seat::NAME, 7).unwrap();
    app.roundtrip().unwrap();

    let (held_tx, held_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let release = go_tx;
        scope.spawn(|| {
            compositor.with(move |_| {
                held_tx.send(()).unwrap();
                let _ = go_rx.recv();
            });
        });
        held_rx.recv().unwrap();
        app.request(window.surface, wayland::wl_surface::Request::Commit)
            .unwrap();
        let pointer = app.new_id(wayland::wl_pointer::NAME);
        app.request(seat, wayland::wl_seat::Request::GetPointer { id: pointer })
            .unwrap();
        release.send(()).unwrap();
    });

    let entered: Vec<_> = app
        .take_pointer_events()
        .unwrap()
        .into_iter()
        .filter_map(|event| match (event.name, event.args.get(1)) {
            ("enter" | "leave", Some(Arg::Object(Some(ObjectId(surface))))) => Some((event.name, *surface)),
            _ => None,
        })
        .collect();
    assert_eq!(entered, [("enter", covering)]);
}

#[test]
fn the_launcher_keeps_the_desktop_until_the_incoming_drawer_can_replace_it() {
    use fulcrum_wire::{ObjectId, codec::Arg};
    const SEARCH: u32 = 0xff22_44aa;
    const DRAWER: u32 = 0xffaa_4422;
    for (incoming, keep_launcher) in [(true, false), (true, true), (false, false)] {
        let compositor = Compositor::start();
        let mut shell = compositor.shell();
        shell.listen_to_pointer().unwrap();
        let show = |shell: &mut Client, namespace, width, keyboard, color| {
            shell
                .open_layer(
                    LayerRequest {
                        namespace,
                        layer: OVERLAY,
                        anchor: TOP | LEFT,
                        size: (width, 200),
                        exclusive_zone: -1,
                        keyboard,
                    },
                    color,
                )
                .unwrap()
        };
        let drawer = |shell: &mut Client| show(shell, "crowbaros-agent", 300, ON_DEMAND, DRAWER);
        let first = (!incoming).then(|| drawer(&mut shell));
        let launcher = show(&mut shell, "crowbaros-launcher", 200, EXCLUSIVE, SEARCH);
        compositor.wait_until_still();
        let beside = compositor.screen(0).pixel(250, 50);
        let agent = first.unwrap_or_else(|| drawer(&mut shell));
        compositor.wait_until_still();
        let over_both = |shell: &mut Client, x, surface| {
            compositor.pointer(x, 50);
            let target = shell
                .take_pointer_events()
                .unwrap()
                .into_iter()
                .rev()
                .find_map(|event| match (event.name, event.args.get(1)) {
                    ("enter", Some(Arg::Object(Some(ObjectId(id))))) => Some(*id),
                    _ => None,
                });
            assert_eq!(target, Some(surface));
        };
        assert_eq!(compositor.screen(0).pixel(50, 50), Some(SEARCH));
        assert_eq!(compositor.screen(0).pixel(250, 50), beside);
        assert_eq!(beside == Some(DRAWER), !incoming);
        over_both(&mut shell, 50, launcher.surface);
        if keep_launcher {
            shell
                .request(
                    launcher.layer_surface,
                    zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                        keyboard_interactivity: ON_DEMAND,
                    },
                )
                .unwrap();
            shell.request(launcher.surface, wl_surface::Request::Commit).unwrap();
        } else {
            shell.show(launcher.surface, None).unwrap();
        }
        shell.roundtrip().unwrap();
        compositor.wait_until_still();
        assert_eq!(compositor.screen(0).pixel(50, 50), Some(DRAWER));
        over_both(&mut shell, 60, agent.surface);
    }
}

#[test]
fn a_remapped_kept_overlay_draws_above_and_wins_pointer_over_a_newer_overlay() {
    use fulcrum_wire::{
        ObjectId,
        codec::Arg,
        protocol::{wayland::wl_surface, wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1},
    };

    const LAUNCHER_COLOR: u32 = 0xff22_44aa;
    const NEWER_OVERLAY_COLOR: u32 = 0xffaa_4422;

    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();

    let launcher = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-launcher",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (200, 200),
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            LAUNCHER_COLOR,
        )
        .unwrap();
    compositor.wait_until_still();

    shell
        .request(
            launcher.layer_surface,
            zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                keyboard_interactivity: 0,
            },
        )
        .unwrap();
    shell.show(launcher.surface, None).unwrap();
    shell.roundtrip().unwrap();
    compositor.wait_until_still();

    let newer_overlay = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-osd",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (200, 200),
                exclusive_zone: -1,
                keyboard: 0,
            },
            NEWER_OVERLAY_COLOR,
        )
        .unwrap();
    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(50, 50), Some(NEWER_OVERLAY_COLOR));

    compositor.pointer(50, 50);
    let _ = shell.take_pointer_events().unwrap();

    shell.layer_sizes.remove(&launcher.layer_surface);
    shell
        .request(
            launcher.layer_surface,
            zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                keyboard_interactivity: EXCLUSIVE,
            },
        )
        .unwrap();
    shell.request(launcher.surface, wl_surface::Request::Commit).unwrap();
    shell
        .wait_until(|client| client.layer_sizes.contains_key(&launcher.layer_surface))
        .unwrap();
    let size = shell.layer_sizes[&launcher.layer_surface];
    let remapped_buffer = shell
        .shm_buffer((size.0 as i32, size.1 as i32), LAUNCHER_COLOR)
        .unwrap();
    shell.show(launcher.surface, Some(&remapped_buffer)).unwrap();
    shell.roundtrip().unwrap();
    compositor.wait_until_still();

    assert_eq!(
        compositor.screen(0).pixel(50, 50),
        Some(LAUNCHER_COLOR),
        "remapping a kept overlay must stack and draw it above a newer overlay"
    );

    compositor.pointer(60, 60);
    let entered_surface = shell
        .take_pointer_events()
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|event| match (event.name, event.args.get(1)) {
            ("enter", Some(Arg::Object(Some(ObjectId(surface))))) => Some(*surface),
            _ => None,
        });
    assert_eq!(
        entered_surface,
        Some(launcher.surface),
        "remapped kept overlay must win pointer hit-testing over the newer overlay (other surface={})",
        newer_overlay.surface
    );
}

pub(super) fn pin_layer() -> LayerRequest<'static> {
    LayerRequest {
        namespace: "crowbaros-capture-pins",
        layer: OVERLAY,
        anchor: TOP | BOTTOM | LEFT | RIGHT,
        size: (0, 0),
        exclusive_zone: -1,
        keyboard: ON_DEMAND,
    }
}

#[test]
fn screenshot_pins_share_the_desktop_without_taking_input_outside_the_cards() {
    use fulcrum_wire::protocol::wayland::{wl_compositor, wl_region};
    use rustix::event::{EventfdFlags, eventfd};
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("App", "test.app", (350, 250), 0xff20_6040).unwrap();
    compositor.click(80, 80);
    let before = compositor.with(|state| state.window_rects());
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let pin = shell.open_layer(pin_layer(), 0xff20_4060).unwrap();
    let global = shell.bind(wl_compositor::NAME, 6).unwrap();
    let set_card = |shell: &mut Client, x| {
        let region = shell.new_id(wl_region::NAME);
        shell
            .request(global, wl_compositor::Request::CreateRegion { id: region })
            .unwrap();
        if let Some(x) = x {
            shell
                .request(
                    region.0,
                    wl_region::Request::Add {
                        x,
                        y: 60,
                        width: 100,
                        height: 100,
                    },
                )
                .unwrap();
        }
        shell
            .request(
                pin.surface,
                wl_surface::Request::SetInputRegion {
                    region: Some(fulcrum_wire::ObjectId(region.0)),
                },
            )
            .unwrap();
        shell.request(region.0, wl_region::Request::Destroy).unwrap();
        shell.request(pin.surface, wl_surface::Request::Commit).unwrap();
        shell.roundtrip().unwrap();
    };
    let tap = || {
        compositor.key(30, true);
        compositor.key(30, false);
    };
    set_card(&mut shell, Some(60));
    assert_eq!(compositor.with(|state| state.window_rects()), before);
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
    assert!(common::keys_heard(&mut shell).is_empty());
    for key in [3, 2] {
        compositor.chord(&[125, key]);
        tap();
        assert!(common::keys_heard(&mut shell).is_empty());
    }
    compositor.click(200, 180);
    app.take_keys().unwrap();
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
    compositor.click(80, 80);
    tap();
    assert_eq!(common::keys_heard(&mut shell), [30, 30]);
    set_card(&mut shell, Some(190));
    compositor.click(80, 80);
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
    compositor.click(210, 80);
    tap();
    assert_eq!(common::keys_heard(&mut shell), [30, 30]);
    set_card(&mut shell, None);
    set_card(&mut shell, Some(60));
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
    assert!(common::keys_heard(&mut shell).is_empty());
    compositor.click(80, 80);
    tap();
    assert_eq!(common::keys_heard(&mut shell), [30, 30]);
    let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
    let trigger = fence.try_clone().unwrap();
    assert!(compositor.with(move |state| state.hold_focused_commit_for_test(fence)));
    set_card(&mut shell, None);
    set_card(&mut shell, Some(190));
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
    assert!(common::keys_heard(&mut shell).is_empty());
    rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
    compositor.wait_until_still();
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
    compositor.click(210, 80);
    tap();
    assert_eq!(common::keys_heard(&mut shell), [30, 30]);
    shell
        .request(pin.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.roundtrip().unwrap();
    tap();
    assert_eq!(common::keys_heard(&mut app), [30, 30]);
}

#[test]
fn screenshot_pins_follow_workspace_switches_and_captures_below_shell_controls_and_the_lock() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-launcher",
                anchor: TOP | LEFT,
                size: (80, 80),
                keyboard: 0,
                ..pin_layer()
            },
            0xff00_00ff,
        )
        .unwrap();
    let color = 0xff20_4060;
    shell.open_layer(pin_layer(), color).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(compositor.screen(0).pixel(20, 20), Some(0xff00_00ff));
    assert_eq!(compositor.screen(0).pixel(100, 100), Some(color));
    compositor.chord(&[125, 3]);
    assert_eq!(compositor.with(|state| state.workspace()), 2);
    let mut app = compositor.app();
    app.open_toplevel("App", "test.app", (350, 250), 0xff20_6040).unwrap();
    assert_eq!(compositor.screen(0).pixel(100, 100), Some(color));
    assert_eq!(super::ask::screencopy(&compositor, Rect::new(100, 100, 1, 1)), [color]);
    compositor.with(|state| state.lock("test"));
    assert_eq!(
        compositor.screen(0).pixel(100, 100),
        Some(crowbar_compositor::lock::LOCKED_BACKGROUND)
    );
    compositor.with(crowbar_compositor::State::unlock);
    assert_eq!(compositor.screen(0).pixel(100, 100), Some(color));
}

/// The shell drags the camera's preview by moving its layer under a pointer
/// that is held. Were the pointer told from where the layer is now, each step
/// would count twice until the layer has moved.
#[test]
fn a_held_pointer_is_told_from_where_its_layer_was_at_the_press_however_that_moves() {
    const BTN_LEFT: u32 = 0x110;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    let layer = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-recording-camera",
                layer: OVERLAY,
                anchor: TOP | LEFT,
                size: (100, 100),
                exclusive_zone: 0,
                keyboard: 0,
            },
            0xff20_4060,
        )
        .unwrap();
    let place = |shell: &mut Client, left: i32, top: i32| {
        let margin = zwlr_layer_surface_v1::Request::SetMargin {
            top,
            right: 0,
            bottom: 0,
            left,
        };
        shell.request(layer.layer_surface, margin).unwrap();
        shell.request(layer.surface, wl_surface::Request::Commit).unwrap();
        shell.roundtrip().unwrap();
    };
    let told = |shell: &mut Client| {
        let events = shell.take_pointer_events().unwrap();
        let last = events
            .iter()
            .rev()
            .find(|event| matches!(event.name, "motion" | "enter"))
            .unwrap_or_else(|| panic!("{events:?}"));
        let fixed: Vec<f64> = last
            .args
            .iter()
            .filter_map(|arg| match arg {
                Arg::Fixed(at) => Some(at.to_f64()),
                _ => None,
            })
            .collect();
        (fixed[0], fixed[1])
    };
    place(&mut shell, 200, 100);
    compositor.pointer(230, 140);
    assert_eq!(told(&mut shell), (30., 40.));
    compositor.with(|state| state.pointer_button(BTN_LEFT, true, 0));
    for (x, y) in [(260, 150), (400, 300), (90, 60)] {
        compositor.pointer(x, y);
        assert_eq!(told(&mut shell), (f64::from(x) - 200., f64::from(y) - 100.));
        place(&mut shell, x - 30, y - 40);
    }
    compositor.with(|state| state.pointer_button(BTN_LEFT, false, 0));
    compositor.pointer(91, 61);
    assert_eq!(
        told(&mut shell),
        (31., 41.),
        "a pointer that let go is told from the old place"
    );
}

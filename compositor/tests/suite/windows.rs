//! xdg-shell windows and popups: the configure handshake, where windows open,
//! what an output shows, and the errors the protocol gives.

use crate::common;

use common::{Compositor, control::Control};
use crowbar_compositor::{NEW_WINDOW_OFFSET, identity::Identity};
use crowbar_probe::{Client, LayerRequest, Toplevel};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        wayland::{wl_output, wl_surface},
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            self,
            anchor::{BOTTOM, LEFT, RIGHT, TOP},
            keyboard_interactivity::EXCLUSIVE,
        },
        xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};

const RED: u32 = 0xffff_0000;
const BLUE: u32 = 0xff00_00ff;
const GREEN: u32 = 0xff00_ff00;
const KEY_SUPER: u32 = 125;
const KEY_RIGHT_SUPER: u32 = 126;
const KEY_SHIFT: u32 = 42;
const KEY_CTRL: u32 = 29;
const KEY_ALT: u32 = 56;
const KEY_W: u32 = 17;

fn client(compositor: &Compositor) -> Client {
    compositor.app()
}

#[test]
fn a_window_opens_inside_the_usable_area_and_the_next_one_steps_down() {
    let compositor = Compositor::start();
    let mut client = client(&compositor);
    client.open_toplevel("one", "test.one", (100, 60), RED).unwrap();
    client.open_toplevel("two", "test.two", (100, 60), BLUE).unwrap();
    compositor.wait_until_still();

    let screen = compositor.screen(0);
    let (x, y) = NEW_WINDOW_OFFSET;
    assert_eq!(screen.pixel(x, y), Some(RED));
    assert_eq!(
        screen.pixel(x + 32, y + 32),
        Some(BLUE),
        "the second window was not on top, 32 down"
    );
    // The frame, then the background.
    assert_eq!(screen.pixel(x - 1, y), Some(crowbar_compositor::FRAME_UNFOCUSED));
    assert_eq!(
        screen.pixel(x - crowbar_compositor::FRAME_WIDTH - 1, y),
        Some(crowbar_compositor::BACKGROUND)
    );
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [
            crowbar_compositor::geometry::Rect::new(x, y, 100, 60),
            crowbar_compositor::geometry::Rect::new(x + 32, y + 32, 100, 60)
        ]
    );
}

/// A client shadow outside its window geometry is drawn, and the geometry,
/// not the shadow, is what is placed.
#[test]
fn the_window_geometry_is_what_is_placed() {
    let compositor = Compositor::start();
    let mut client = client(&compositor);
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
            xdg.0,
            xdg_surface::Request::SetWindowGeometry {
                x: 10,
                y: 10,
                width: 80,
                height: 40,
            },
        )
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    let buffer = client.shm_buffer((100, 60), GREEN).unwrap();
    client.show(surface, Some(&buffer)).unwrap();
    client.roundtrip().unwrap();

    let (x, y) = NEW_WINDOW_OFFSET;
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [crowbar_compositor::geometry::Rect::new(x, y, 80, 40)]
    );
    let screen = compositor.screen(0);
    // The shadow, outside the geometry, is drawn too.
    assert_eq!(screen.pixel(x - 10, y - 10), Some(GREEN));
    assert_eq!(screen.pixel(x - 11, y - 10), Some(crowbar_compositor::BACKGROUND));
}

#[test]
fn a_window_is_told_which_output_it_is_on() {
    let compositor = Compositor::start();
    let mut client = client(&compositor);
    let output = client.bind(wl_output::NAME, 4).unwrap();
    let window = client.open_toplevel("enter", "test.enter", (50, 50), RED).unwrap();
    client.roundtrip().unwrap();
    let enter = client.take_event(window.surface, "enter").expect("no wl_surface.enter");
    assert!(matches!(enter.args.as_slice(), [fulcrum_wire::Arg::Object(Some(ObjectId(id)))] if *id == output));
}

#[test]
fn a_null_buffer_unmaps_and_the_client_starts_again_from_its_first_commit() {
    let compositor = Compositor::start();
    let mut client = client(&compositor);
    let window = client.open_toplevel("gone", "test.gone", (50, 50), RED).unwrap();
    client.show(window.surface, None).unwrap();
    client.roundtrip().unwrap();
    assert!(compositor.with(|state| state.window_rects()).is_empty());

    // A buffer straight away is a buffer before a configure.
    let buffer = client.shm_buffer((50, 50), RED).unwrap();
    client.show(window.surface, Some(&buffer)).unwrap();
    assert!(client.roundtrip().is_err());
    assert_eq!(
        client.error.as_ref().unwrap().code,
        xdg_surface::error::UNCONFIGURED_BUFFER
    );
}

/// A window belongs to an app because its client came through the apps'
/// socket, and nothing the client calls itself changes that.
#[test]
fn a_window_belongs_to_an_app_whatever_it_calls_itself() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    client
        .open_toplevel("Shell", "org.crowbaros.Shell", (50, 50), RED)
        .unwrap();

    let owners = compositor.with(|state| state.window_owners());
    assert_eq!(owners, [Identity::App]);
    let asked = compositor.with(|state| state.window_requests());
    assert_eq!(
        asked[0].app_id, "org.crowbaros.Shell",
        "the window's own name is kept, as a name"
    );
}

/// Expects the compositor to refuse what `send` does with `code`.
fn refused(compositor: &Compositor, code: u32, send: impl FnOnce(&mut Client)) {
    let mut client = client(compositor);
    send(&mut client);
    assert!(client.roundtrip().is_err(), "the compositor accepted it");
    let error = client.error.clone().expect("a protocol error");
    assert_eq!(error.code, code, "{error:?}");
    compositor.shell().roundtrip().unwrap();
}

/// An `xdg_surface` and its toplevel, not yet committed.
fn bare_toplevel(client: &mut Client) -> Toplevel {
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
    Toplevel {
        surface,
        xdg_surface: xdg.0,
        toplevel: toplevel.0,
    }
}

#[test]
fn the_xdg_shell_errors() {
    let compositor = Compositor::start();
    // A buffer before the first configure.
    refused(&compositor, xdg_surface::error::UNCONFIGURED_BUFFER, |client| {
        let window = bare_toplevel(client);
        let buffer = client.shm_buffer((10, 10), RED).unwrap();
        client.show(window.surface, Some(&buffer)).unwrap();
    });
    // A commit before the xdg_surface has a role.
    refused(&compositor, xdg_surface::error::NOT_CONSTRUCTED, |client| {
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
        client.request(surface, wl_surface::Request::Commit).unwrap();
    });
    // An acknowledgement of a serial never sent.
    refused(&compositor, xdg_surface::error::INVALID_SERIAL, |client| {
        let window = bare_toplevel(client);
        client
            .request(
                window.xdg_surface,
                xdg_surface::Request::AckConfigure { serial: 999_999 },
            )
            .unwrap();
    });
    // The xdg_surface destroyed before its toplevel.
    refused(&compositor, xdg_surface::error::DEFUNCT_ROLE_OBJECT, |client| {
        let window = bare_toplevel(client);
        client
            .request(window.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
    });
    // The wm_base destroyed before its surfaces.
    refused(&compositor, xdg_wm_base::error::DEFUNCT_SURFACES, |client| {
        bare_toplevel(client);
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
        client.request(wm_base, xdg_wm_base::Request::Destroy).unwrap();
    });
    // A surface with a role already.
    refused(&compositor, xdg_wm_base::error::ROLE, |client| {
        let parent = client.create_surface().unwrap();
        let child = client.create_surface().unwrap();
        client.subsurface(child, parent).unwrap();
        let wm_base = client.bind(xdg_wm_base::NAME, 6).unwrap();
        let xdg = client.new_id(xdg_surface::NAME);
        client
            .request(
                wm_base,
                xdg_wm_base::Request::GetXdgSurface {
                    id: xdg,
                    surface: ObjectId(child),
                },
            )
            .unwrap();
    });
    // A toplevel as its own ancestor.
    refused(&compositor, xdg_toplevel::error::INVALID_PARENT, |client| {
        let a = bare_toplevel(client);
        let b = bare_toplevel(client);
        client
            .request(
                a.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(b.toplevel)),
                },
            )
            .unwrap();
        client
            .request(
                b.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(a.toplevel)),
                },
            )
            .unwrap();
    });
}

/// A popup with its positioner's size and anchor rectangle, from its
/// parent.
fn popup(client: &mut Client, parent: &Toplevel, anchor: (i32, i32, i32, i32), size: (i32, i32)) -> (u32, u32, u32) {
    let wm_base = client.bind(xdg_wm_base::NAME, 6).unwrap();
    let positioner = client.new_id(xdg_positioner::NAME);
    client
        .request(wm_base, xdg_wm_base::Request::CreatePositioner { id: positioner })
        .unwrap();
    client
        .request(
            positioner.0,
            xdg_positioner::Request::SetSize {
                width: size.0,
                height: size.1,
            },
        )
        .unwrap();
    client
        .request(
            positioner.0,
            xdg_positioner::Request::SetAnchorRect {
                x: anchor.0,
                y: anchor.1,
                width: anchor.2,
                height: anchor.3,
            },
        )
        .unwrap();
    client
        .request(
            positioner.0,
            xdg_positioner::Request::SetAnchor {
                anchor: xdg_positioner::anchor::BOTTOM_LEFT,
            },
        )
        .unwrap();
    client
        .request(
            positioner.0,
            xdg_positioner::Request::SetGravity {
                gravity: xdg_positioner::gravity::BOTTOM_RIGHT,
            },
        )
        .unwrap();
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
    let popup = client.new_id(xdg_popup::NAME);
    client
        .request(
            xdg.0,
            xdg_surface::Request::GetPopup {
                id: popup,
                parent: Some(ObjectId(parent.xdg_surface)),
                positioner: ObjectId(positioner.0),
            },
        )
        .unwrap();
    client.request(surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    (surface, xdg.0, popup.0)
}

#[test]
fn a_popup_shows_where_its_positioner_puts_it_and_goes_with_its_parent() {
    let compositor = Compositor::start();
    let mut client = client(&compositor);
    let window = client.open_toplevel("menu", "test.menu", (200, 100), RED).unwrap();
    // Anchored at the bottom-left corner of a 20x10 rectangle at (30,40), and
    // laid out down and to the right from it.
    let (surface, _, popup_object) = popup(&mut client, &window, (30, 40, 20, 10), (60, 30));
    let configure = client
        .take_event(popup_object, "configure")
        .expect("the popup was configured");
    assert!(matches!(
        configure.args.as_slice(),
        [
            fulcrum_wire::Arg::Int(30),
            fulcrum_wire::Arg::Int(50),
            fulcrum_wire::Arg::Int(60),
            fulcrum_wire::Arg::Int(30)
        ]
    ));
    let buffer = client.shm_buffer((60, 30), BLUE).unwrap();
    client.show(surface, Some(&buffer)).unwrap();
    client.roundtrip().unwrap();

    let (x, y) = NEW_WINDOW_OFFSET;
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(x + 30, y + 50), Some(BLUE));
    assert_eq!(screen.pixel(x + 29, y + 50), Some(RED));

    // The window goes: its popup is told it is done.
    client.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    client
        .request(window.xdg_surface, xdg_surface::Request::Destroy)
        .unwrap();
    client.request(window.surface, wl_surface::Request::Destroy).unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(popup_object, "popup_done").is_some());
}

#[test]
fn a_popup_below_another_cannot_be_destroyed_first() {
    let compositor = Compositor::start();
    refused(&compositor, xdg_wm_base::error::NOT_THE_TOPMOST_POPUP, |client| {
        let window = client.open_toplevel("menus", "test.menus", (200, 100), RED).unwrap();
        let (_, first_xdg, first) = popup(client, &window, (0, 0, 10, 10), (20, 20));
        let parent = Toplevel {
            surface: 0,
            xdg_surface: first_xdg,
            toplevel: 0,
        };
        popup(client, &parent, (0, 0, 10, 10), (20, 20));
        client.request(first, xdg_popup::Request::Destroy).unwrap();
    });
}

#[test]
fn super_w_asks_only_the_focused_window_to_close() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);

    let mut first = client(&compositor);
    first.listen_to_keyboard().unwrap();
    let one = first.open_toplevel("one", "test.one", (120, 80), RED).unwrap();

    let mut second = client(&compositor);
    second.listen_to_keyboard().unwrap();
    let two = second.open_toplevel("two", "test.two", (120, 80), BLUE).unwrap();

    first.roundtrip().unwrap();
    second.roundtrip().unwrap();
    first.take_keys().unwrap();
    second.take_keys().unwrap();

    compositor.chord(&[KEY_SUPER, KEY_W]);
    first.roundtrip().unwrap();
    second.roundtrip().unwrap();

    assert!(
        second.take_event(two.toplevel, "close").is_some(),
        "the focused window was not asked to close"
    );
    assert!(
        first.take_event(one.toplevel, "close").is_none(),
        "an unfocused window was asked to close"
    );
    assert!(
        !common::keys_heard(&mut second).contains(&KEY_W),
        "the focused window heard W from Super+W"
    );
    assert_eq!(
        control.ask(r#"{"op":"launching"}"#),
        r#"{"reply":"ok"}"#,
        "Super+W also sent a launcher event"
    );
    // Asking a window to close does not forcibly unmap it before the client responds.
    assert_eq!(compositor.with(|state| state.window_rects().len()), 2);

    // Once the client closes its window, the previous window regains focus,
    // so Right Super + W asks it to close without clicking it first.
    second.request(two.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    second.request(two.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    second.request(two.surface, wl_surface::Request::Destroy).unwrap();
    second.roundtrip().unwrap();
    assert_eq!(compositor.with(|state| state.window_rects().len()), 1);

    compositor.chord(&[KEY_RIGHT_SUPER, KEY_W]);
    first.roundtrip().unwrap();
    assert!(
        first.take_event(one.toplevel, "close").is_some(),
        "Right Super+W did not ask the newly focused previous window to close"
    );

    // Once no window remains, Super+W does nothing.
    first.request(one.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    first.request(one.xdg_surface, xdg_surface::Request::Destroy).unwrap();
    first.request(one.surface, wl_surface::Request::Destroy).unwrap();
    first.roundtrip().unwrap();
    assert_eq!(compositor.with(|state| state.window_rects().len()), 0);
    compositor.chord(&[KEY_SUPER, KEY_W]);
    first.roundtrip().unwrap();
}

#[test]
fn super_w_ignored_on_layer_focus_or_lock() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = client(&compositor);
    app.listen_to_keyboard().unwrap();
    let window = app.open_toplevel("app", "test.app", (120, 80), RED).unwrap();
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    // While an exclusive layer (e.g. launcher) holds the keyboard, Super+W does not close
    // the window underneath or the layer itself.
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let launcher = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-launcher",
                layer: 3,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (200, 200),
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            GREEN,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    shell.take_keys().unwrap();

    compositor.chord(&[KEY_SUPER, KEY_W]);
    app.roundtrip().unwrap();
    shell.roundtrip().unwrap();
    assert!(
        app.take_event(window.toplevel, "close").is_none(),
        "Super+W closed a window behind an exclusive layer"
    );
    assert!(
        shell.take_event(launcher.layer_surface, "closed").is_none(),
        "Super+W closed a layer surface"
    );
    assert!(
        !common::keys_heard(&mut shell).contains(&KEY_W),
        "the layer surface heard W"
    );

    // Closing the layer returns focus to the window.
    shell
        .request(launcher.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.request(launcher.surface, wl_surface::Request::Destroy).unwrap();
    shell.roundtrip().unwrap();

    // While locked, Super+W is withheld and does not close the window underneath.
    assert_eq!(control.ask(r#"{"op":"lock"}"#), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    let _lock = shell
        .open_layer(
            LayerRequest {
                namespace: crowbar_compositor::lock::LOCK_NAMESPACE,
                layer: 3,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            BLUE,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    shell.take_keys().unwrap();

    compositor.chord(&[KEY_SUPER, KEY_W]);
    app.roundtrip().unwrap();
    shell.roundtrip().unwrap();
    assert!(
        app.take_event(window.toplevel, "close").is_none(),
        "Super+W closed a window while locked"
    );
    assert!(
        !common::keys_heard(&mut shell).contains(&KEY_W),
        "the lock screen heard W"
    );

    assert_eq!(control.ask(r#"{"op":"unlock"}"#), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    compositor.chord(&[KEY_SUPER, KEY_W]);
    app.roundtrip().unwrap();
    assert!(
        app.take_event(window.toplevel, "close").is_some(),
        "Super+W did not close the focused window after unlock"
    );
}

#[test]
fn super_w_asks_the_window_to_close_with_another_modifier_held_too() {
    let compositor = Compositor::start();
    let mut app = client(&compositor);
    app.listen_to_keyboard().unwrap();
    let window = app.open_toplevel("app", "test.app", (120, 80), RED).unwrap();
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    for modifier in [KEY_SHIFT, KEY_CTRL, KEY_ALT] {
        compositor.chord(&[KEY_SUPER, modifier, KEY_W]);
        app.roundtrip().unwrap();
        assert!(
            app.take_event(window.toplevel, "close").is_some(),
            "Super+{modifier}+W did not ask the window to close"
        );
        assert!(
            !common::keys_heard(&mut app).contains(&KEY_W),
            "the window heard W from Super+{modifier}+W"
        );
    }
}

/// The width and height of a toplevel's last `xdg_toplevel.configure`.
fn last_configure_size(client: &mut Client, window: &Toplevel) -> (i32, i32) {
    client.roundtrip().unwrap();
    let event = client
        .events
        .iter()
        .rev()
        .find(|event| event.object == window.toplevel && event.name == "configure")
        .expect("a configure");
    match event.args.as_slice() {
        [fulcrum_wire::Arg::Int(width), fulcrum_wire::Arg::Int(height), _] => (*width, *height),
        other => panic!("unexpected configure args: {other:?}"),
    }
}

/// Opens a top bar reserving `height` pixels along the top edge.
fn open_top_bar(shell: &mut Client, height: u32) {
    shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-bar",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, height),
                exclusive_zone: height as i32,
                keyboard: 0,
            },
            0xff10_1820,
        )
        .unwrap();
}

/// Asserts that `rect`, together with its outer compositor frame, lies
/// completely inside `usable`.
fn assert_inside_usable(rect: crowbar_compositor::geometry::Rect, usable: crowbar_compositor::geometry::Rect) {
    let frame = crowbar_compositor::FRAME_WIDTH;
    assert!(
        rect.x - frame >= usable.x
            && rect.y - frame >= usable.y
            && rect.x + rect.width + frame <= usable.x + usable.width
            && rect.y + rect.height + frame <= usable.y + usable.height,
        "window {rect:?} (with frame {frame}) escaped usable area {usable:?}"
    );
}

#[test]
fn a_new_window_whose_offset_would_cross_an_edge_opens_fully_inside_the_usable_area() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));
    let frame = crowbar_compositor::FRAME_WIDTH;

    let mut app = client(&compositor);
    // Open several windows so the cascade offset pushes the next window well
    // past the top-left corner of the usable area.
    for i in 0..5 {
        app.open_toplevel(&format!("w{i}"), "test.cascade", (100, 60), RED)
            .unwrap();
    }
    // At the 6th cascade step (48 + 32 * 5 = 208), a 1150x650 window would
    // reach x = 1358 (> 1280) and y = 902 (> 800) without clamping.
    app.open_toplevel("picker", "test.picker", (1150, 650), BLUE).unwrap();

    let rects = compositor.with(|state| state.window_rects());
    let picker = *rects.last().unwrap();
    assert_inside_usable(picker, usable);
    assert_eq!(
        picker,
        crowbar_compositor::geometry::Rect::new(
            usable.x + usable.width - frame - 1150,
            usable.y + usable.height - frame - 650,
            1150,
            650,
        )
    );
}

#[test]
fn a_dialog_whose_parent_is_near_an_edge_opens_fully_inside_the_usable_area() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));

    let mut app = client(&compositor);
    let parent = app.open_toplevel("parent", "test.parent", (200, 120), RED).unwrap();

    // Drag the parent near the bottom-right edge of the display.
    let start = compositor.with(|state| state.window_rects()[0]);
    compositor.pointer(start.x + 10, start.y + 10);
    compositor.key(KEY_SUPER, true);
    compositor.with(|state| state.pointer_button(0x110, true, 0));
    compositor.pointer(usable.width - 40, usable.y + usable.height - 40);
    compositor.with(|state| state.pointer_button(0x110, false, 0));
    compositor.key(KEY_SUPER, false);

    // Centering a 500x400 dialog over the parent would cross both the right
    // and bottom edges.
    app.open_toplevel_then("dialog", "test.dialog", (500, 400), BLUE, |client, window| {
        client.request(
            window.toplevel,
            xdg_toplevel::Request::SetParent {
                parent: Some(ObjectId(parent.toplevel)),
            },
        )
    })
    .unwrap();

    let dialog = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_inside_usable(dialog, usable);
}

#[test]
fn a_new_window_larger_than_the_usable_area_opens_at_its_top_left_and_is_sized_to_fit() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));
    let frame = crowbar_compositor::FRAME_WIDTH;
    let fit_w = usable.width - 2 * frame;
    let fit_h = usable.height - 2 * frame;

    let mut app = client(&compositor);
    // Larger on both axes: placed at the top-left of the usable area (inside
    // its frame) and configured to fit.
    let both = app.open_toplevel("both", "test.both", (1400, 900), RED).unwrap();
    let bounds = app
        .take_event(both.toplevel, "configure_bounds")
        .expect("configure_bounds was not sent");
    assert!(
        matches!(
            bounds.args.as_slice(),
            [fulcrum_wire::Arg::Int(w), fulcrum_wire::Arg::Int(h)] if *w == fit_w && *h == fit_h
        ),
        "unexpected configure_bounds: {bounds:?}"
    );
    assert_eq!(last_configure_size(&mut app, &both), (fit_w, fit_h));
    app.redraw(&both, (1400, 900), RED).unwrap();
    let both_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(
        both_rect,
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame, fit_w, fit_h)
    );
    assert_inside_usable(both_rect, usable);

    // Taller only: pinned to the top edge of the usable area and sized to fit
    // vertically while keeping its width.
    let tall = app.open_toplevel("tall", "test.tall", (500, 900), GREEN).unwrap();
    assert_eq!(last_configure_size(&mut app, &tall), (500, fit_h));
    app.redraw(&tall, (500, 900), GREEN).unwrap();
    let tall_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(tall_rect.y, usable.y + frame);
    assert_eq!((tall_rect.width, tall_rect.height), (500, fit_h));
    assert_inside_usable(tall_rect, usable);

    // Wider only: pinned to the left edge of the usable area and sized to fit
    // horizontally while keeping its height.
    let wide = app.open_toplevel("wide", "test.wide", (1400, 300), BLUE).unwrap();
    assert_eq!(last_configure_size(&mut app, &wide), (fit_w, 300));
    app.redraw(&wide, (1400, 300), BLUE).unwrap();
    let wide_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(wide_rect.x, usable.x + frame);
    assert_eq!((wide_rect.width, wide_rect.height), (fit_w, 300));
    assert_inside_usable(wide_rect, usable);

    // An oversized dialog whose parent does not have focus is still placed at
    // the top-left of the usable area and configured to fit.
    let unfocused_parent = both;
    let dialog = app
        .open_toplevel_then("big-dialog", "test.dialog", (1400, 900), RED, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(unfocused_parent.toplevel)),
                },
            )
        })
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &dialog), (fit_w, fit_h));
    app.redraw(&dialog, (1400, 900), RED).unwrap();
    let dialog_rect = compositor.with(|state| {
        state
            .window_requests()
            .into_iter()
            .zip(state.window_rects())
            .find(|(req, _)| req.title == "big-dialog")
            .unwrap()
            .1
    });
    assert_eq!(
        dialog_rect,
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame, fit_w, fit_h)
    );
}

#[test]
fn an_oversized_new_window_respects_min_and_max_size_hints_and_handles_refusal() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));
    let frame = crowbar_compositor::FRAME_WIDTH;
    let fit_h = usable.height - 2 * frame;

    let mut app = client(&compositor);

    // Minimum width larger than usable area, minimum height smaller: shrink
    // width down to min_width (not below it) and fit height to the usable area.
    let partial_min = app
        .open_toplevel_then("partial-min", "test.min", (1500, 900), RED, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetMinSize {
                    width: 1350,
                    height: 300,
                },
            )
        })
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &partial_min), (1350, fit_h));
    let rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!((rect.x, rect.y), (usable.x + frame, usable.y + frame));

    // Minimum larger than usable area on both axes and already at its minimum:
    // kept at the top-left of the usable area and not asked to shrink below
    // its minimum.
    let fixed_large = app
        .open_toplevel_then("fixed-large", "test.min", (1400, 900), GREEN, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetMinSize {
                    width: 1400,
                    height: 900,
                },
            )
        })
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &fixed_large), (0, 0));
    let rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(
        rect,
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame, 1400, 900)
    );

    // Maximum size smaller than usable area: the fitted configure honours
    // max_size instead of exceeding it.
    let capped_max = app
        .open_toplevel_then("capped-max", "test.max", (1400, 900), BLUE, |client, window| {
            client.request(
                window.toplevel,
                xdg_toplevel::Request::SetMaxSize {
                    width: 1000,
                    height: 600,
                },
            )
        })
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &capped_max), (1000, 600));

    // A client that refuses the resize configure stays anchored at the
    // top-left of the usable area and remains served.
    let stubborn = app
        .open_toplevel("stubborn", "test.stubborn", (1400, 900), RED)
        .unwrap();
    let buffer = app.shm_buffer((1400, 900), RED).unwrap();
    app.show(stubborn.surface, Some(&buffer)).unwrap();
    app.roundtrip().unwrap();
    assert!(app.error.is_none());
    let rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(
        rect,
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame, 1400, 900)
    );
}

/// Whether Fulcrum asked the shell to put the Agent's drawer away, of what
/// it sent before the reply to a request made now.
fn asked_to_put_agent_away(control: &mut Control) -> bool {
    control.send(r#"{"op":"snapshot"}"#);
    let mut asked = false;
    loop {
        let message = control.message();
        asked |= message == r#"{"event":"put_agent_away"}"#;
        if message.starts_with(r#"{"reply":"#) {
            return asked;
        }
    }
}

#[test]
fn lever_settings_opens_beside_the_drawer_or_has_it_put_away() {
    use zwlr_layer_surface_v1::keyboard_interactivity::ON_DEMAND;
    const OVERLAY: u32 = 3;
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let drawer_width = 400;
    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size: (drawer_width, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));
    let beside =
        crowbar_compositor::geometry::Rect::new(usable.x, usable.y, usable.width - drawer_width as i32, usable.height);
    compositor.pointer(200, 200);
    let mut app = client(&compositor);

    // It fits beside the drawer: it opens centred there, and the drawer stays.
    app.open_toplevel(
        "Lever Settings",
        crowbar_compositor::LEVER_SETTINGS_APP_ID,
        (640, 480),
        BLUE,
    )
    .unwrap();
    let rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_inside_usable(rect, beside);
    assert_eq!(
        rect,
        crowbar_compositor::geometry::Rect::new(
            beside.x + (beside.width - 640) / 2,
            beside.y + (beside.height - 480) / 2,
            640,
            480,
        )
    );
    assert!(
        !asked_to_put_agent_away(&mut control),
        "the drawer stays where the window fits beside it"
    );

    // Too wide for the room beside the drawer: it opens centred on the
    // display, and the shell is asked to put the drawer away.
    let wide = beside.width + 40;
    app.open_toplevel(
        "Lever Settings",
        crowbar_compositor::LEVER_SETTINGS_APP_ID,
        (wide, 480),
        GREEN,
    )
    .unwrap();
    let rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_inside_usable(rect, usable);
    assert_eq!(
        rect,
        crowbar_compositor::geometry::Rect::new(
            usable.x + (usable.width - wide) / 2,
            usable.y + (usable.height - 480) / 2,
            wide,
            480,
        )
    );
    assert!(
        asked_to_put_agent_away(&mut control),
        "the drawer must not cover the window"
    );

    // Another app's window leaves the drawer be.
    app.open_toplevel("Other", "test.other", (1100, 480), RED).unwrap();
    assert!(!asked_to_put_agent_away(&mut control));
}

#[test]
fn lever_settings_opens_centred_on_the_display_the_pointer_is_on() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let (first_usable, second_usable) = compositor.with(|state| {
        state.add_output("TEST-2", (1024, 768), 60_000);
        let first = state.usable_area(state.outputs()[0].number);
        let second = state.usable_area(state.outputs()[1].number);
        (first, second)
    });

    // Pointer on the first display: opens centred in its usable area.
    compositor.pointer(200, 200);
    let mut app = client(&compositor);
    app.open_toplevel(
        "Lever Settings",
        crowbar_compositor::LEVER_SETTINGS_APP_ID,
        (640, 480),
        BLUE,
    )
    .unwrap();
    let first_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_inside_usable(first_rect, first_usable);
    assert_eq!(
        first_rect,
        crowbar_compositor::geometry::Rect::new(
            first_usable.x + (first_usable.width - 640) / 2,
            first_usable.y + (first_usable.height - 480) / 2,
            640,
            480,
        )
    );

    // Pointer on the second display: opens centred on that display instead.
    compositor.pointer(1280 + 300, 200);
    app.open_toplevel(
        "Lever Settings",
        crowbar_compositor::LEVER_SETTINGS_APP_ID,
        (500, 400),
        GREEN,
    )
    .unwrap();
    let second_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_inside_usable(second_rect, second_usable);
    assert_eq!(
        second_rect,
        crowbar_compositor::geometry::Rect::new(
            second_usable.x + (second_usable.width - 500) / 2,
            second_usable.y + (second_usable.height - 400) / 2,
            500,
            400,
        )
    );

    // Other windows still cascade normally on the pointer's display.
    app.open_toplevel("Other", "test.other", (200, 120), RED).unwrap();
    let other_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_ne!(other_rect.x, second_usable.x + (second_usable.width - 200) / 2);
}

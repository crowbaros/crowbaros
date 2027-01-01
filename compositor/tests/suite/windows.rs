//! xdg-shell windows and popups: the configure handshake, where windows open,
//! what an output shows, and the errors the protocol gives.

use crate::common;

use common::{
    Compositor,
    control::{Control, launch_token},
};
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
    refused(&compositor, xdg_surface::error::UNCONFIGURED_BUFFER, |client| {
        let window = bare_toplevel(client);
        let buffer = client.shm_buffer((10, 10), RED).unwrap();
        client.show(window.surface, Some(&buffer)).unwrap();
    });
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
    refused(&compositor, xdg_surface::error::INVALID_SERIAL, |client| {
        let window = bare_toplevel(client);
        client
            .request(
                window.xdg_surface,
                xdg_surface::Request::AckConfigure { serial: 999_999 },
            )
            .unwrap();
    });
    refused(&compositor, xdg_surface::error::DEFUNCT_ROLE_OBJECT, |client| {
        let window = bare_toplevel(client);
        client
            .request(window.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
    });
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
    refused(&compositor, xdg_toplevel::error::INVALID_PARENT, |client| {
        let a = client.open_toplevel("a", "test.a", (50, 50), RED).unwrap();
        let b = client.open_toplevel("b", "test.b", (50, 50), RED).unwrap();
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
pub(crate) fn popup(
    client: &mut Client,
    parent: &Toplevel,
    anchor: (i32, i32, i32, i32),
    size: (i32, i32),
) -> (u32, u32, u32) {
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
    launch_token(&control.ask(r#"{"op":"launching"}"#));
    assert_eq!(compositor.with(|state| state.window_rects().len()), 2);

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

    shell
        .request(launcher.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.request(launcher.surface, wl_surface::Request::Destroy).unwrap();
    shell.roundtrip().unwrap();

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
            && rect.y - frame - 30 >= usable.y
            && rect.x + rect.width + frame <= usable.x + usable.width
            && rect.y + rect.height + frame <= usable.y + usable.height,
        "window {rect:?} (with frame {frame}) escaped usable area {usable:?}"
    );
}

#[test]
fn a_new_window_whose_next_step_would_cross_an_edge_wraps_to_the_first_slot() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));

    let mut app = client(&compositor);
    for i in 0..5 {
        app.open_toplevel(&format!("w{i}"), "test.cascade", (100, 60), RED)
            .unwrap();
    }
    app.open_toplevel("picker", "test.picker", (1150, 650), BLUE).unwrap();

    let rects = compositor.with(|state| state.window_rects());
    let picker = *rects.last().unwrap();
    assert_inside_usable(picker, usable);
    assert_eq!(
        picker,
        crowbar_compositor::geometry::Rect::new(
            usable.x + NEW_WINDOW_OFFSET.0,
            usable.y + NEW_WINDOW_OFFSET.1,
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

    let start = compositor.with(|state| state.window_rects()[0]);
    compositor.pointer(start.x + 10, start.y + 10);
    compositor.key(KEY_SUPER, true);
    compositor.with(|state| state.pointer_button(0x110, true, 0));
    compositor.pointer(usable.width - 40, usable.y + usable.height - 40);
    compositor.with(|state| state.pointer_button(0x110, false, 0));
    compositor.key(KEY_SUPER, false);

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
    let fit_h = usable.height - 2 * frame - 30;

    let mut app = client(&compositor);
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
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame + 30, fit_w, fit_h)
    );
    assert_inside_usable(both_rect, usable);

    let tall = app.open_toplevel("tall", "test.tall", (500, 900), GREEN).unwrap();
    assert_eq!(last_configure_size(&mut app, &tall), (500, fit_h));
    app.redraw(&tall, (500, 900), GREEN).unwrap();
    let tall_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(tall_rect.y, usable.y + frame + 30);
    assert_eq!((tall_rect.width, tall_rect.height), (500, fit_h));
    assert_inside_usable(tall_rect, usable);

    let wide = app.open_toplevel("wide", "test.wide", (1400, 300), BLUE).unwrap();
    assert_eq!(last_configure_size(&mut app, &wide), (fit_w, 300));
    app.redraw(&wide, (1400, 300), BLUE).unwrap();
    let wide_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_eq!(wide_rect.x, usable.x + frame);
    assert_eq!((wide_rect.width, wide_rect.height), (fit_w, 300));
    assert_inside_usable(wide_rect, usable);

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
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame + 30, fit_w, fit_h)
    );
}

#[test]
fn an_oversized_new_window_respects_min_and_max_size_hints_and_handles_refusal() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 44);
    let usable = compositor.with(|state| state.usable_area(state.outputs()[0].number));
    let frame = crowbar_compositor::FRAME_WIDTH;
    let fit_h = usable.height - 2 * frame - 30;

    let mut app = client(&compositor);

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
    assert_eq!((rect.x, rect.y), (usable.x + frame, usable.y + frame + 30));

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
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame + 30, 1400, 900)
    );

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
        crowbar_compositor::geometry::Rect::new(usable.x + frame, usable.y + frame + 30, 1400, 900)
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

    app.open_toplevel("Other", "test.other", (200, 120), RED).unwrap();
    let other_rect = compositor.with(|state| *state.window_rects().last().unwrap());
    assert_ne!(other_rect.x, second_usable.x + (second_usable.width - 200) / 2);
}

#[test]
fn saved_outer_frame_sizes_the_first_configure_and_the_guide_does_not_occupy_a_slot() {
    use crowbar_compositor::geometry::Rect;
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    open_top_bar(&mut shell, 40);
    assert_eq!(
        control.ask(r#"{"op":"configure_window_default","x_bp":2500,"y_bp":2500,"width_bp":5000,"height_bp":5000}"#),
        r#"{"reply":"ok"}"#
    );
    let mut app = client(&compositor);
    let guide = app
        .open_toplevel("Guide", "com.crowbaros.StudioSettings.PlacementGuide", (100, 60), RED)
        .unwrap();
    let first = app.open_toplevel("First", "org.example.One", (100, 60), BLUE).unwrap();
    app.open_toplevel("Second", "org.example.Two", (100, 60), GREEN)
        .unwrap();
    for window in [&guide, &first] {
        let event = app.take_event(window.toplevel, "configure").unwrap();
        assert!(matches!(
            event.args.as_slice(),
            [fulcrum_wire::Arg::Int(636), fulcrum_wire::Arg::Int(346), _]
        ));
    }
    let base = Rect::new(322, 262, 636, 346);
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [base, base, Rect::new(354, 294, 636, 346)]
    );
    super::focus::close_window(&mut app, &first);
    app.open_toplevel("Next", "org.example.Three", (200, 120), BLUE)
        .unwrap();
    assert_eq!(compositor.with(|state| *state.window_rects().last().unwrap()), base);
}

#[test]
fn a_saved_rule_respects_client_hints_and_position_only_and_app_default_overrides() {
    use crowbar_compositor::geometry::Rect;
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = client(&compositor);
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(
        control.ask(r#"{"op":"configure_window_default","x_bp":5000,"y_bp":5000,"width_bp":5000,"height_bp":5000}"#),
        ok
    );
    let fixed = app
        .open_toplevel_then("Fixed", "org.example.Fixed", (160, 110), RED, |app, w| {
            app.request(
                w.toplevel,
                xdg_toplevel::Request::SetMinSize {
                    width: 160,
                    height: 110,
                },
            )?;
            app.request(
                w.toplevel,
                xdg_toplevel::Request::SetMaxSize {
                    width: 160,
                    height: 110,
                },
            )
        })
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &fixed), (160, 110));
    assert_eq!(
        control.ask(r#"{"op":"configure_window_app","app_id":"org.example.OptOut","mode":"app_default"}"#),
        ok
    );
    let opt_out = app
        .open_toplevel("Opt out", "org.example.OptOut", (300, 200), BLUE)
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &opt_out), (0, 0));
    assert_eq!(control.ask(r#"{"op":"configure_window_app","app_id":"org.example.Custom","mode":"custom","x_bp":1250,"y_bp":1250,"width_bp":6500,"height_bp":7000,"apply_size":false}"#),ok);
    let custom = app
        .open_toplevel("Custom", "org.example.Custom", (200, 180), GREEN)
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &custom), (0, 0));
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [
            Rect::new(642, 432, 160, 110),
            Rect::new(48, 48, 300, 200),
            Rect::new(162, 132, 200, 180)
        ]
    );
    assert_eq!(
        control.ask(r#"{"op":"clear_window_placement","app_id":"org.example.Custom"}"#),
        ok
    );
    app.open_toplevel("Inherits", "org.example.Custom", (100, 60), BLUE)
        .unwrap();
    assert_eq!(
        compositor.with(|state| *state.window_rects().last().unwrap()),
        Rect::new(610, 400, 636, 366)
    );
}

#[test]
fn defaults_leave_children_lever_settings_and_initial_modes_alone() {
    use crowbar_compositor::geometry::Rect;
    let compositor = Compositor::start();
    let mut app = client(&compositor);
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.ask(r#"{"op":"configure_window_default","x_bp":0,"y_bp":0,"width_bp":5000,"height_bp":5000}"#),
        r#"{"reply":"ok"}"#
    );
    let first = app.open_toplevel("Parent", "org.example.One", (80, 50), RED).unwrap();
    let dialog = app
        .open_toplevel_then("Child", "org.example.One", (200, 100), BLUE, |app, w| {
            app.request(
                w.toplevel,
                xdg_toplevel::Request::SetParent {
                    parent: Some(ObjectId(first.toplevel)),
                },
            )
        })
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &dialog), (0, 0));
    let lever = app
        .open_toplevel("Lever Settings", "com.crowbaros.LeverSettings", (300, 240), RED)
        .unwrap();
    assert_eq!(last_configure_size(&mut app, &lever), (0, 0));
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [
            Rect::new(2, 32, 636, 366),
            Rect::new(220, 165, 200, 100),
            Rect::new(490, 280, 300, 240)
        ]
    );
    for (title, request, leave, expected) in [
        (
            "Maximized",
            xdg_toplevel::Request::SetMaximized,
            xdg_toplevel::Request::UnsetMaximized,
            (1276, 766),
        ),
        (
            "Fullscreen",
            xdg_toplevel::Request::SetFullscreen { output: None },
            xdg_toplevel::Request::UnsetFullscreen,
            (1280, 800),
        ),
    ] {
        let window = app
            .open_toplevel_then(title, "org.example.Mode", (80, 50), BLUE, |app, w| {
                app.request(w.toplevel, request)
            })
            .unwrap();
        assert_eq!(last_configure_size(&mut app, &window), expected);
        app.request(window.toplevel, leave).unwrap();
        app.roundtrip().unwrap();
        app.redraw(&window, (80, 50), BLUE).unwrap();
        assert_inside_usable(
            compositor.with(|state| *state.window_rects().last().unwrap()),
            Rect::new(0, 0, 1280, 800),
        );
    }
}

#[test]
fn the_agents_window_opens_where_the_rules_say_each_time_it_opens() {
    use crowbar_compositor::{agent::AGENT_APP_ID, geometry::Rect};
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    let ok = r#"{"reply":"ok"}"#;
    let default = r#"{"op":"configure_window_default","x_bp":2500,"y_bp":2500,"width_bp":5000,"height_bp":5000}"#;
    let custom = r#"{"op":"configure_window_app","app_id":"com.crowbaros.Agent","mode":"custom","x_bp":5000,"y_bp":5000,"width_bp":4000,"height_bp":4000,"apply_size":true}"#;
    let opt_out = r#"{"op":"configure_window_app","app_id":"com.crowbaros.Agent","mode":"app_default"}"#;
    for (rule, size, rect) in [
        (default, (636, 366), Rect::new(322, 232, 636, 366)),
        (custom, (508, 286), Rect::new(642, 432, 508, 286)),
        (opt_out, (0, 0), Rect::new(48, 48, 300, 200)),
    ] {
        assert_eq!(control.ask(rule), ok);
        for _ in 0..2 {
            shell.events.clear();
            let agent = shell.open_toplevel("Agent", AGENT_APP_ID, (300, 200), RED).unwrap();
            let first = shell.take_event(agent.toplevel, "configure").unwrap();
            assert!(
                matches!(first.args.as_slice(), [fulcrum_wire::Arg::Int(w), fulcrum_wire::Arg::Int(h), _] if (*w, *h) == size),
                "{first:?}"
            );
            assert_eq!(compositor.with(|state| state.window_rects()), [rect]);
            super::focus::close_window(&mut shell, &agent);
        }
    }
    let other = shell
        .open_toplevel("Shell", "com.crowbaros.Shell", (300, 200), RED)
        .unwrap();
    assert_eq!(last_configure_size(&mut shell, &other), (0, 0));
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [Rect::new(48, 48, 300, 200)]
    );
}

#[test]
fn placement_uses_the_pointers_logical_display_and_only_its_occupied_slots() {
    use crowbar_compositor::geometry::Rect;
    let compositor = Compositor::start();
    compositor.with(|state| {
        let second = state.add_output("TEST-2", (1920, 1200), 60_000);
        state.set_output_scale(second, 240).unwrap();
    });
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.ask(r#"{"op":"configure_window_default","x_bp":2500,"y_bp":2500,"width_bp":5000,"height_bp":5000}"#),
        r#"{"reply":"ok"}"#
    );
    let mut app = client(&compositor);
    compositor.pointer(10, 10);
    app.open_toplevel("A", "org.example.App", (80, 50), RED).unwrap();
    compositor.pointer(1350, 100);
    app.open_toplevel("B", "org.example.App", (80, 50), BLUE).unwrap();
    app.open_toplevel("C", "org.example.App", (80, 50), GREEN).unwrap();
    assert_eq!(
        compositor.with(|state| state.window_rects()),
        [
            Rect::new(322, 232, 636, 366),
            Rect::new(1522, 182, 476, 266),
            Rect::new(1554, 214, 476, 266)
        ]
    );
}

fn finish_opening_after(
    minimum: (i32, i32),
    occupied: usize,
    change: impl FnOnce(&Compositor),
) -> crowbar_compositor::geometry::Rect {
    use crowbar_compositor::geometry::Rect;
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.ask(r#"{"op":"configure_window_default","x_bp":7500,"y_bp":7500,"width_bp":2500,"height_bp":2500}"#),
        r#"{"reply":"ok"}"#
    );
    let mut app = client(&compositor);
    let target = (316.max(minimum.0), 166.max(minimum.1));
    let hints = || xdg_toplevel::Request::SetMinSize {
        width: minimum.0,
        height: minimum.1,
    };
    for _ in 0..occupied {
        app.open_toplevel_then("Earlier", "org.example.Earlier", target, RED, |app, w| {
            app.request(w.toplevel, hints())
        })
        .unwrap();
    }
    let wm_base = app.bind(xdg_wm_base::NAME, 6).unwrap();
    let surface = app.create_surface().unwrap();
    let xdg = app.new_id(xdg_surface::NAME);
    app.request(
        wm_base,
        xdg_wm_base::Request::GetXdgSurface {
            id: xdg,
            surface: ObjectId(surface),
        },
    )
    .unwrap();
    let toplevel = app.new_id(xdg_toplevel::NAME);
    app.request(xdg.0, xdg_surface::Request::GetToplevel { id: toplevel })
        .unwrap();
    app.request(toplevel.0, hints()).unwrap();
    app.request(surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    let configured = |app: &mut Client| {
        let event = app.take_event(toplevel.0, "configure").unwrap();
        assert!(matches!(
            event.args.as_slice(),
            [fulcrum_wire::Arg::Int(w), fulcrum_wire::Arg::Int(h), _] if (*w, *h) == target
        ));
    };
    configured(&mut app);
    let initial = app.shm_buffer((780, 380), BLUE).unwrap();
    app.show(surface, Some(&initial)).unwrap();
    app.roundtrip().unwrap();
    let windows = compositor.with(|state| state.window_rects());
    assert_eq!(windows.len(), occupied + 1);
    assert_eq!(windows[occupied], Rect::new(498, 418, 780, 380));
    configured(&mut app);
    change(&compositor);
    let requested = app.shm_buffer(target, BLUE).unwrap();
    app.show(surface, Some(&requested)).unwrap();
    app.roundtrip().unwrap();
    let (rect, area) = compositor.with(move |state| {
        (
            state.window_rects()[occupied],
            state.usable_area(state.outputs()[0].number),
        )
    });
    assert_inside_usable(rect, area);
    rect
}

#[test]
fn a_client_that_commits_a_different_opening_size_stays_inside_the_screen() {
    use crowbar_compositor::geometry::Rect;
    assert_eq!(finish_opening_after((0, 0), 0, |_| {}), Rect::new(962, 632, 316, 166));
}

#[test]
fn a_late_opening_commit_staggers_from_the_current_limit_for_the_client_minimum() {
    use crowbar_compositor::geometry::Rect;
    for occupied in 0..=2 {
        for (size, x, y) in [
            ((1280, 800), 878, 552),
            ((1440, 960), 1038, 712),
            ((1920, 1200), 1442, 932),
        ] {
            let actual = finish_opening_after((400, 246), occupied, |compositor| {
                compositor.with(move |state| state.resize_output(state.outputs()[0].number, size));
            });
            let step = 32 * occupied as i32;
            assert_eq!(actual, Rect::new(x - step, y - step, 400, 246));
        }
    }
}

#[test]
fn a_late_opening_commit_uses_the_current_size_and_origin_of_the_opening_display() {
    use crowbar_compositor::geometry::Rect;
    for (size, scale, position, expected) in [
        ((1280, 800), 240, (0, 0), Rect::new(322, 232, 316, 166)),
        ((1280, 800), 120, (-1280, 100), Rect::new(-318, 732, 316, 166)),
        ((1280, 800), 180, (200, -50), Rect::new(735, 315, 316, 166)),
        ((1920, 1200), 120, (0, 0), Rect::new(1442, 932, 316, 166)),
    ] {
        let actual = finish_opening_after((0, 0), 0, |compositor| {
            compositor.with(move |state| {
                let first = state.outputs()[0].number;
                state.resize_output(first, size);
                state.set_output_scale(first, scale).unwrap();
                state.set_output_position(first, position);
                let second = state.add_output("TEST-2", (1280, 800), 60_000);
                state.set_output_position(second, (2000, 0));
            });
            compositor.pointer(2120, 70);
        });
        assert_eq!(actual, expected);
    }
}

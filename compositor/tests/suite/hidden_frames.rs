//! A surface that is hidden before its frame was drawn: what it waits for is
//! answered, since a client's driver may wait for that before its next frame.

use crate::{common, evidence::FlipBackend, windows::popup};

use common::{Compositor, OUTPUT_SIZE, own_uid};
use crowbar_probe::{Client, LayerRequest, LayerWindow, Toplevel};
use fulcrum_wire::protocol::{
    wayland::{wl_callback, wl_subsurface, wl_surface},
    wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        self,
        anchor::{LEFT, RIGHT, TOP},
    },
    xdg_shell::{xdg_popup, xdg_toplevel},
};

const COLOR: u32 = 0xff20_3040;

/// A compositor whose display has not shown its last frame, so that no
/// surface is told to draw the next.
fn waiting() -> Compositor {
    let backend = FlipBackend::default();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(backend);
    });
    compositor.with(|_| {});
    compositor
}

fn layer(compositor: &Compositor) -> (Client, LayerWindow) {
    let mut shell = compositor.shell();
    let layer = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-agent",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 200),
                exclusive_zone: 0,
                keyboard: 0,
            },
            COLOR,
        )
        .unwrap();
    (shell, layer)
}

fn window(compositor: &Compositor) -> (Client, Toplevel) {
    let mut app = compositor.app();
    let window = app.open_toplevel("Hides", "test.hides", (50, 50), COLOR).unwrap();
    (app, window)
}

fn child(app: &mut Client, parent: u32) -> (u32, u32) {
    let child = app.create_surface().unwrap();
    let subsurface = app.subsurface(child, parent).unwrap();
    (child, subsurface)
}

/// Commits a frame on `surface`, and on the `root` that holds it, and
/// returns the callback it waits for.
fn draws(client: &mut Client, surface: u32, root: u32) -> u32 {
    let buffer = client.shm_buffer((50, 50), COLOR).unwrap();
    let callback = client.new_id(wl_callback::NAME);
    client
        .request(surface, wl_surface::Request::Frame { callback })
        .unwrap();
    client.show(surface, Some(&buffer)).unwrap();
    client.request(root, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    assert!(!client.callback_done(callback.0), "surface {surface} was not drawn yet");
    callback.0
}

fn hidden(client: &mut Client, callback: u32, how: &str) {
    client.roundtrip().unwrap();
    assert!(client.callback_done(callback), "{how} left a frame that never comes");
}

#[test]
fn a_layer_that_goes_away_is_told_to_draw_the_next_frame() {
    for how in ["a null buffer", "destroying its role", "unplugging its display"] {
        let compositor = waiting();
        let (mut shell, layer) = layer(&compositor);
        let callback = draws(&mut shell, layer.surface, layer.surface);
        match how {
            "a null buffer" => shell.show(layer.surface, None).unwrap(),
            "destroying its role" => shell
                .request(layer.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
                .unwrap(),
            _ => compositor.with(|state| state.remove_output(1)),
        }
        hidden(&mut shell, callback, how);
    }
}

#[test]
fn a_window_that_goes_away_is_told_with_all_it_holds() {
    for how in ["a null buffer", "destroying its role"] {
        for drawn in ["the window", "its subsurface", "its popup"] {
            let compositor = waiting();
            let (mut app, window) = window(&compositor);
            let (surface, root) = match drawn {
                "the window" => (window.surface, window.surface),
                "its subsurface" => (child(&mut app, window.surface).0, window.surface),
                _ => {
                    let (surface, _, _) = popup(&mut app, &window, (10, 10, 10, 10), (50, 50));
                    (surface, surface)
                }
            };
            let callback = draws(&mut app, surface, root);
            if how == "a null buffer" {
                app.show(window.surface, None).unwrap();
            } else {
                app.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
            }
            hidden(&mut app, callback, &format!("{how}, with {drawn} drawn,"));
        }
    }
}

#[test]
fn a_popup_or_subsurface_that_goes_away_alone_is_told_to_draw_the_next_frame() {
    for how in ["a null buffer", "destroying its role"] {
        let compositor = waiting();
        let (mut app, window) = window(&compositor);
        let (menu, _, menu_role) = popup(&mut app, &window, (10, 10, 10, 10), (50, 50));
        let waits = draws(&mut app, menu, menu);
        if how == "a null buffer" {
            app.show(menu, None).unwrap();
        } else {
            app.request(menu_role, xdg_popup::Request::Destroy).unwrap();
        }
        hidden(&mut app, waits, how);

        let (child, subsurface) = child(&mut app, window.surface);
        let waits = draws(&mut app, child, window.surface);
        if how == "a null buffer" {
            app.show(child, None).unwrap();
            app.roundtrip().unwrap();
            assert!(!app.callback_done(waits), "its parent has not taken the change");
            app.request(window.surface, wl_surface::Request::Commit).unwrap();
        } else {
            app.request(subsurface, wl_subsurface::Request::Destroy).unwrap();
        }
        hidden(&mut app, waits, how);
    }
}

#[test]
fn a_subsurface_waits_for_its_parent_no_longer_once_that_is_hidden() {
    for mapped in [true, false] {
        let compositor = waiting();
        let (mut app, window) = window(&compositor);
        let (child, _) = child(&mut app, window.surface);
        if !mapped {
            app.show(window.surface, None).unwrap();
            app.request(window.surface, wl_surface::Request::Commit).unwrap();
        }
        let buffer = app.shm_buffer((50, 50), COLOR).unwrap();
        let callback = app.new_id(wl_callback::NAME);
        app.request(child, wl_surface::Request::Frame { callback }).unwrap();
        app.show(child, Some(&buffer)).unwrap();
        app.roundtrip().unwrap();
        assert!(!app.callback_done(callback.0));
        app.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
        hidden(
            &mut app,
            callback.0,
            &format!("a parent that went away, mapped: {mapped},"),
        );
    }
}

#[test]
fn a_subsurface_hidden_before_its_parent_took_its_first_frame_is_told_to_draw_the_next() {
    let compositor = waiting();
    let (mut app, window) = window(&compositor);
    let (child, _) = child(&mut app, window.surface);
    let buffer = app.shm_buffer((50, 50), COLOR).unwrap();
    let callback = app.new_id(wl_callback::NAME);
    app.request(child, wl_surface::Request::Frame { callback }).unwrap();
    app.show(child, Some(&buffer)).unwrap();
    app.roundtrip().unwrap();
    assert!(!app.callback_done(callback.0));
    app.show(child, None).unwrap();
    hidden(&mut app, callback.0, "a null buffer before its parent's commit");
}

#[test]
fn a_client_that_stays_hidden_is_not_told_to_draw_again_and_again() {
    let compositor = waiting();
    let (mut app, window) = window(&compositor);
    app.show(window.surface, None).unwrap();
    app.roundtrip().unwrap();
    for _ in 0..2 {
        let callback = app.new_id(wl_callback::NAME);
        app.request(window.surface, wl_surface::Request::Frame { callback })
            .unwrap();
        app.show(window.surface, None).unwrap();
        app.roundtrip().unwrap();
        assert!(
            !app.callback_done(callback.0),
            "a hidden client could draw without pause"
        );
    }
}

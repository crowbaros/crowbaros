//! Moving and resizing windows with the pointer.

use crate::common;

use common::{Compositor, control::Control};
use crowbar_compositor::geometry::Rect;
use crowbar_probe::{Client, Toplevel};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{wayland::wl_seat, xdg_shell::xdg_toplevel},
};

const KEY_SUPER: u32 = 125;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const COLOUR: u32 = 0xff30_c030;

fn window(compositor: &Compositor) -> (Client, Toplevel) {
    let mut client = compositor.app();
    client.listen_to_pointer().unwrap();
    let window = client.open_toplevel("app", "test.app", (200, 100), COLOUR).unwrap();
    (client, window)
}

fn rect(compositor: &Compositor) -> Rect {
    compositor.with(|state| state.window_rects()[0])
}

fn button(compositor: &Compositor, button: u32, pressed: bool) {
    compositor.with(move |state| state.pointer_button(button, pressed, 0));
}

fn last_configure(client: &mut Client, window: &Toplevel) -> (i32, i32, Vec<u32>) {
    client.roundtrip().unwrap();
    let event = client
        .events
        .iter()
        .rev()
        .find(|event| event.object == window.toplevel && event.name == "configure")
        .expect("a configure");
    match event.args.as_slice() {
        [Arg::Int(width), Arg::Int(height), Arg::Array(states)] => (
            *width,
            *height,
            states
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_ne_bytes(*bytes))
                .collect(),
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn super_and_the_left_button_move_a_window_and_the_client_hears_no_button() {
    let compositor = Compositor::start();
    let (mut client, _window) = window(&compositor);
    compositor.pointer(60, 60);
    client.take_pointer_events().unwrap();

    compositor.key(KEY_SUPER, true);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(160, 110);
    button(&compositor, BTN_LEFT, false);
    compositor.key(KEY_SUPER, false);

    assert_eq!(rect(&compositor), Rect::new(148, 98, 200, 100));
    let events = client.take_pointer_events().unwrap();
    assert!(
        !events.iter().any(|event| event.name == "button"),
        "the client heard the button: {events:?}"
    );
}

#[test]
fn a_client_moves_its_window_while_a_button_is_held_on_it() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    compositor.pointer(60, 60);
    button(&compositor, BTN_LEFT, true);

    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::Move {
                seat: ObjectId(seat),
                serial: 0,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.pointer(100, 100);
    button(&compositor, BTN_LEFT, false);

    assert_eq!(rect(&compositor), Rect::new(88, 88, 200, 100));
}

#[test]
fn a_move_asked_for_with_no_button_held_does_nothing() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    compositor.pointer(60, 60);

    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::Move {
                seat: ObjectId(seat),
                serial: 0,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.pointer(100, 100);

    assert_eq!(rect(&compositor), Rect::new(48, 48, 200, 100));
}

#[test]
fn super_and_the_right_button_resize_from_the_nearest_corner() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    compositor.pointer(200, 130);

    compositor.key(KEY_SUPER, true);
    button(&compositor, BTN_RIGHT, true);
    compositor.pointer(250, 180);
    let (width, height, states) = last_configure(&mut client, &window);
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    button(&compositor, BTN_RIGHT, false);
    compositor.key(KEY_SUPER, false);
    let (_, _, after) = last_configure(&mut client, &window);

    assert_eq!((width, height), (250, 150));
    assert!(states.contains(&xdg_toplevel::state::RESIZING), "{states:?}");
    assert!(!after.contains(&xdg_toplevel::state::RESIZING), "{after:?}");
    assert_eq!(rect(&compositor), Rect::new(48, 48, 250, 150));
}

#[test]
fn super_right_drag_on_the_titlebar_resizes_the_nearest_corner() {
    let compositor = Compositor::start();
    let (mut client, win) = window(&compositor);
    compositor.pointer(100, 33);
    compositor.key(KEY_SUPER, true);
    button(&compositor, BTN_RIGHT, true);
    compositor.pointer(80, 23);
    let (width, height, states) = last_configure(&mut client, &win);
    assert_eq!((width, height), (220, 110));
    assert!(states.contains(&xdg_toplevel::state::RESIZING));
    button(&compositor, BTN_RIGHT, false);
    compositor.key(KEY_SUPER, false);
}

#[test]
fn a_resize_from_the_left_keeps_the_right_edge_where_it_was() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    compositor.pointer(50, 100);
    button(&compositor, BTN_LEFT, true);
    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::Resize {
                seat: ObjectId(seat),
                serial: 0,
                edges: xdg_toplevel::resize_edge::LEFT,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();

    compositor.pointer(20, 100);
    let (width, height, _) = last_configure(&mut client, &window);
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    button(&compositor, BTN_LEFT, false);

    assert_eq!((width, height), (230, 100));
    assert_eq!(rect(&compositor), Rect::new(18, 48, 230, 100));
}

#[test]
fn a_resize_stays_within_the_size_the_client_can_take() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::SetMinSize { width: 150, height: 80 },
        )
        .unwrap();
    client.redraw(&window, (200, 100), COLOUR).unwrap();
    compositor.pointer(200, 130);

    compositor.key(KEY_SUPER, true);
    button(&compositor, BTN_RIGHT, true);
    compositor.pointer(50, 50);

    let (width, height, _) = last_configure(&mut client, &window);
    assert_eq!((width, height), (150, 80));
}

#[test]
fn dragging_a_fitted_titlebar_keeps_the_restored_bar_under_the_pointer() {
    for key in [106, 103] {
        let compositor = Compositor::start();
        let (mut client, win) = window(&compositor);
        compositor.click(100, 100);
        compositor.chord(&[KEY_SUPER, key]);
        client.roundtrip().unwrap();
        client.redraw(&win, (1, 1), COLOUR).unwrap();
        compositor.pointer(900, 17);
        button(&compositor, BTN_LEFT, true);
        compositor.pointer(400, 130);
        button(&compositor, BTN_LEFT, false);
        client.roundtrip().unwrap();
        client.redraw(&win, (1, 1), COLOUR).unwrap();
        let restored = rect(&compositor);
        assert_eq!((restored.width, restored.height), (200, 100));
        assert_eq!(restored.y, 145);
        assert!((restored.x..restored.x + restored.width).contains(&400), "{restored:?}");
    }
}

#[test]
fn unplugging_a_display_during_resize_keeps_the_pending_commit_on_screen() {
    let compositor = Compositor::start();
    let extra = compositor.with(|s| s.add_output("TEST-2", (1600, 1000), 60_000));
    compositor.pointer(1600, 100);
    let (mut client, win) = window(&compositor);
    let before = rect(&compositor);
    assert!(before.x >= 1280);
    compositor.pointer(before.x + before.width, before.y + 50);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(before.x + before.width + 40, before.y + 50);
    let (width, height, states) = last_configure(&mut client, &win);
    assert!(states.contains(&xdg_toplevel::state::RESIZING));
    compositor.with(move |s| s.remove_output(extra));
    let pending = client.shm_buffer((width, height), COLOUR).unwrap();
    client.show(win.surface, Some(&pending)).unwrap();
    let (_, _, states) = last_configure(&mut client, &win);
    let after = rect(&compositor);
    assert!(after.x >= 0 && after.x + after.width <= 1280, "{after:?}");
    assert!(!states.contains(&xdg_toplevel::state::RESIZING));
    button(&compositor, BTN_LEFT, false);
}

#[test]
fn unplugging_a_display_moves_the_tile_and_its_controls_to_the_surviving_split() {
    let compositor = Compositor::start();
    let (mut left, a) = window(&compositor);
    compositor.click(200, 33);
    left.roundtrip().unwrap();
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    drag_split(&compositor, 640, 580);
    left.roundtrip().unwrap();
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    let extra = compositor.with(|s| s.add_output("TEST-2", (1600, 1000), 60_000));
    compositor.pointer(1600, 100);
    let (mut client, win) = window(&compositor);
    compositor.click(1400, 110);
    compositor.chord(&[KEY_SUPER, 106]);
    assert_eq!(last_configure(&mut client, &win).0, 796);
    client.redraw(&win, (1, 1), COLOUR).unwrap();
    compositor.with(move |s| s.remove_output(extra));
    assert_eq!(last_configure(&mut client, &win).0, 696);
    client.redraw(&win, (1, 1), COLOUR).unwrap();
    assert_eq!(compositor.screen(0).pixel(600, 100), Some(COLOUR));
    compositor.click(1230, 17);
    assert_eq!(last_configure(&mut client, &win).0, 200);
    client.redraw(&win, (1, 1), COLOUR).unwrap();
    let restored = compositor.with(|s| *s.window_rects().last().unwrap());
    assert!(restored.x >= 0 && restored.x + restored.width <= 1280);
}

#[test]
fn moving_a_maximized_window_floats_it() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    client
        .request(window.toplevel, xdg_toplevel::Request::SetMaximized)
        .unwrap();
    client.roundtrip().unwrap();
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    compositor.pointer(300, 300);

    compositor.key(KEY_SUPER, true);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(310, 310);
    let (width, height, states) = last_configure(&mut client, &window);
    button(&compositor, BTN_LEFT, false);
    compositor.key(KEY_SUPER, false);

    assert_eq!((width, height), (200, 100));
    assert!(!states.contains(&xdg_toplevel::state::MAXIMIZED));
}

#[test]
fn stationary_move_click_keeps_maximized_window_maximized_until_dragged_past_threshold() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    let seat = client.bind(wl_seat::NAME, 7).unwrap();
    client
        .request(window.toplevel, xdg_toplevel::Request::SetMaximized)
        .unwrap();
    client.roundtrip().unwrap();
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    compositor.pointer(300, 300);

    button(&compositor, BTN_LEFT, true);
    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::Move {
                seat: ObjectId(seat),
                serial: 0,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.pointer(302, 301);
    button(&compositor, BTN_LEFT, false);
    let (_, _, states) = last_configure(&mut client, &window);
    assert!(states.contains(&xdg_toplevel::state::MAXIMIZED), "{states:?}");

    button(&compositor, BTN_LEFT, true);
    client
        .request(
            window.toplevel,
            xdg_toplevel::Request::Move {
                seat: ObjectId(seat),
                serial: 0,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.pointer(312, 300);
    let (width, height, states) = last_configure(&mut client, &window);
    button(&compositor, BTN_LEFT, false);
    assert_eq!((width, height), (200, 100));
    assert!(!states.contains(&xdg_toplevel::state::MAXIMIZED), "{states:?}");
}

#[test]
fn frame_edges_and_corners_resize_without_forwarding_the_press() {
    for (x, y, w, h) in [
        (47, 90, 180, 100),
        (257, 90, 220, 100),
        (90, 16, 200, 90),
        (90, 148, 200, 110),
        (39, 9, 180, 90),
        (248, 17, 220, 90),
        (47, 149, 180, 110),
        (253, 153, 220, 110),
    ] {
        let compositor = Compositor::start();
        let (mut client, window) = window(&compositor);
        compositor.pointer(x, y);
        button(&compositor, BTN_LEFT, true);
        compositor.pointer(x + 20, y + 10);
        let (width, height, states) = last_configure(&mut client, &window);
        assert_eq!((width, height), (w, h), "{x}, {y}");
        assert!(states.contains(&xdg_toplevel::state::RESIZING));
        client.redraw(&window, (1, 1), COLOUR).unwrap();
        button(&compositor, BTN_LEFT, false);
        assert_eq!(
            rect(&compositor),
            Rect::new(if w == 180 { 68 } else { 48 }, if h == 90 { 58 } else { 48 }, w, h)
        );
        assert!(!client.take_pointer_events().unwrap().iter().any(|e| e.name == "button"));
    }
}

#[test]
fn a_clients_input_band_keeps_its_buttons_outside_the_geometry() {
    use fulcrum_wire::protocol::xdg_shell::xdg_surface;
    let compositor = Compositor::start();
    let mut client = compositor.app();
    client.listen_to_pointer().unwrap();
    let window = client
        .open_toplevel_then("app", "app", (220, 120), COLOUR, |c, w| {
            c.request(
                w.xdg_surface,
                xdg_surface::Request::SetWindowGeometry {
                    x: 10,
                    y: 10,
                    width: 200,
                    height: 100,
                },
            )
        })
        .unwrap();
    for x in [39, 48, 247, 251] {
        compositor.click(x, 90);
        let events = client.take_pointer_events().unwrap();
        assert_eq!(events.iter().filter(|e| e.name == "button").count(), 2);
    }
    assert!(
        !last_configure(&mut client, &window)
            .2
            .contains(&xdg_toplevel::state::RESIZING)
    );
}

#[test]
fn frame_controls_use_the_clients_normal_close_and_restore_the_floating_geometry() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(120, 18), Some(0xff18_1d22));
    assert_eq!(screen.pixel(120, 47), Some(0xff18_1d22));
    assert_eq!(screen.pixel(120, 48), Some(COLOUR));
    assert_eq!(screen.pixel(144, 33), Some(0xffe5_e5e5));
    compositor.click(172, 33);
    let (width, height, states) = last_configure(&mut client, &window);
    assert!(states.contains(&xdg_toplevel::state::MAXIMIZED));
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    assert_eq!(rect(&compositor), Rect::new(2, 32, width, height));
    compositor.pointer(1, 100);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(100, 100);
    button(&compositor, BTN_LEFT, false);
    assert_eq!(rect(&compositor), Rect::new(2, 32, width, height));
    compositor.click(width + 2 - 48, 17);
    assert_eq!(last_configure(&mut client, &window).0, 200);
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    assert_eq!(rect(&compositor), Rect::new(48, 48, 200, 100));
    compositor.pointer(228, 33);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(100, 70);
    button(&compositor, BTN_LEFT, false);
    client.roundtrip().unwrap();
    assert!(client.take_event(window.toplevel, "close").is_none());
    compositor.click(228, 33);
    client.roundtrip().unwrap();
    assert!(client.take_event(window.toplevel, "close").is_some());
    compositor.click(144, 33);
    assert!(compositor.with(|s| s.window_rects().is_empty()));
}

#[test]
fn clicking_close_on_the_popped_out_agent_window_sends_xdg_close() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let mut shell = compositor.shell();
    let window = shell
        .open_toplevel("Agent", crowbar_compositor::agent::AGENT_APP_ID, (200, 100), COLOUR)
        .unwrap();
    let rect = rect(&compositor);
    compositor.click(rect.x + rect.width - 20, rect.y - 15);
    shell.roundtrip().unwrap();
    assert!(
        shell.take_event(window.toplevel, "close").is_some(),
        "clicking Close on the popped-out Agent window must send xdg_toplevel.close"
    );
    control.send(r#"{"op":"snapshot"}"#);
    loop {
        let message = control.message();
        assert_ne!(
            message, r#"{"event":"put_agent_away"}"#,
            "clicking Close on the popped-out Agent window must not emit put_agent_away"
        );
        if message.starts_with(r#"{"reply":"#) {
            break;
        }
    }
}

#[test]
fn dragging_the_tile_seam_resizes_both_clients_and_keeps_them_tiled() {
    let compositor = Compositor::start();
    let (mut left, a) = window(&compositor);
    compositor.click(200, 33);
    assert!(
        last_configure(&mut left, &a)
            .2
            .contains(&xdg_toplevel::state::TILED_LEFT)
    );
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    let (mut right, b) = window(&compositor);
    compositor.click(100, 100);
    compositor.key(KEY_SUPER, true);
    compositor.key(106, true);
    compositor.key(106, false);
    compositor.key(KEY_SUPER, false);
    assert!(
        last_configure(&mut right, &b)
            .2
            .contains(&xdg_toplevel::state::TILED_RIGHT)
    );
    right.redraw(&b, (1, 1), COLOUR).unwrap();
    left.take_pointer_events().unwrap();
    compositor.click(635, 200);
    assert_eq!(
        left.take_pointer_events()
            .unwrap()
            .iter()
            .filter(|e| e.name == "button")
            .count(),
        2
    );
    compositor.pointer(640, 200);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(730, 200);
    button(&compositor, BTN_LEFT, false);
    for (client, w, expected, side) in [
        (&mut left, &a, 726, xdg_toplevel::state::TILED_LEFT),
        (&mut right, &b, 546, xdg_toplevel::state::TILED_RIGHT),
    ] {
        let (width, _, states) = last_configure(client, w);
        assert!(states.contains(&side));
        assert_eq!(width, expected);
        client.redraw(w, (1, 1), COLOUR).unwrap();
    }
    let mut rects = compositor.with(|s| s.window_rects());
    rects.sort_by_key(|r| r.x);
    assert_eq!(rects, [Rect::new(2, 32, 726, 766), Rect::new(732, 32, 546, 766)]);

    use fulcrum_wire::protocol::wayland::{wl_compositor, wl_region, wl_surface};
    let global = right.bind(wl_compositor::NAME, 6).unwrap();
    let region = right.new_id(wl_region::NAME);
    right
        .request(global, wl_compositor::Request::CreateRegion { id: region })
        .unwrap();
    right
        .request(
            b.surface,
            wl_surface::Request::SetInputRegion {
                region: Some(ObjectId(region.0)),
            },
        )
        .unwrap();
    right.request(b.surface, wl_surface::Request::Commit).unwrap();
    right.roundtrip().unwrap();
    drag_split(&compositor, 735, 755);
    assert_eq!(last_configure(&mut left, &a).0, 746);
}

#[test]
fn a_client_drawing_past_its_tile_cannot_cover_the_divider_or_the_next_tile() {
    let compositor = Compositor::start();
    let (mut left, a) = window(&compositor);
    compositor.click(200, 33);
    assert_eq!(last_configure(&mut left, &a).0, 636);
    let wide = left.shm_buffer((800, 766), COLOUR).unwrap();
    left.show(a.surface, Some(&wide)).unwrap();
    left.roundtrip().unwrap();
    let (mut right, b) = window(&compositor);
    compositor.click(100, 100);
    compositor.chord(&[KEY_SUPER, 106]);
    assert_eq!(last_configure(&mut right, &b).0, 636);
    let blue = 0xff20_30c0;
    right.redraw(&b, (1, 1), blue).unwrap();
    drag_split(&compositor, 640, 660);
    assert_eq!(last_configure(&mut left, &a).0, 656);
    assert_eq!(last_configure(&mut right, &b).0, 616);
    right.redraw(&b, (1, 1), blue).unwrap();
    compositor.click(300, 200);
    assert_eq!(compositor.screen(0).pixel(720, 200), Some(blue));
    drag_split(&compositor, 660, 640);
    assert_eq!(last_configure(&mut left, &a).0, 636);
    assert_eq!(last_configure(&mut right, &b).0, 636);
}

#[test]
fn dragging_off_a_control_does_not_highlight_another_action() {
    let compositor = Compositor::start();
    let (_client, _) = window(&compositor);
    compositor.pointer(144, 33);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(228, 33);
    assert_eq!(compositor.screen(0).pixel(220, 25), Some(0xff18_1d22));
    button(&compositor, BTN_LEFT, false);
    assert_eq!(compositor.screen(0).pixel(220, 25), Some(0xffbf_3844));
}

#[test]
fn restoring_after_tile_then_maximize_requests_the_original_floating_size() {
    let compositor = Compositor::start();
    let (mut client, win) = window(&compositor);
    for (x, y, expected) in [(200, 33, (636, 766)), (562, 17, (1276, 766)), (1230, 17, (200, 100))] {
        compositor.click(x, y);
        let (width, height, _) = last_configure(&mut client, &win);
        assert_eq!((width, height), expected);
        client.redraw(&win, (1, 1), COLOUR).unwrap();
    }
    assert_eq!(rect(&compositor), Rect::new(48, 48, 200, 100));
}

fn drag_split(compositor: &Compositor, from: i32, to: i32) {
    compositor.pointer(from, 200);
    button(compositor, BTN_LEFT, true);
    compositor.pointer(to, 200);
    button(compositor, BTN_LEFT, false);
}

#[test]
fn the_only_split_that_fits_both_tiles_is_respected() {
    let compositor = Compositor::start();
    let (mut left, a) = window(&compositor);
    compositor.click(200, 33);
    left.request(
        a.toplevel,
        xdg_toplevel::Request::SetMinSize {
            width: 700,
            height: 200,
        },
    )
    .unwrap();
    left.roundtrip().unwrap();
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    let (mut right, b) = window(&compositor);
    compositor.click(100, 100);
    compositor.chord(&[KEY_SUPER, 106]);
    right
        .request(
            b.toplevel,
            xdg_toplevel::Request::SetMinSize {
                width: 572,
                height: 200,
            },
        )
        .unwrap();
    right.roundtrip().unwrap();
    right.redraw(&b, (1, 1), COLOUR).unwrap();
    drag_split(&compositor, 640, 800);
    assert_eq!(last_configure(&mut left, &a).0, 700);
    assert_eq!(last_configure(&mut right, &b).0, 572);
}

#[test]
fn the_split_moves_when_native_minimums_conflict_and_ignores_minimized_constraints() {
    let compositor = Compositor::start();
    let (mut left, a) = window(&compositor);
    compositor.click(200, 33);
    left.request(
        a.toplevel,
        xdg_toplevel::Request::SetMinSize {
            width: 800,
            height: 640,
        },
    )
    .unwrap();
    assert_eq!(last_configure(&mut left, &a).0, 636);
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    let (mut right, b) = window(&compositor);
    compositor.click(100, 100);
    compositor.chord(&[KEY_SUPER, 106]);
    right
        .request(
            b.toplevel,
            xdg_toplevel::Request::SetMinSize {
                width: 780,
                height: 500,
            },
        )
        .unwrap();
    assert_eq!(last_configure(&mut right, &b).0, 636);
    right.redraw(&b, (1, 1), COLOUR).unwrap();
    drag_split(&compositor, 640, 720);
    assert_eq!(last_configure(&mut left, &a).0, 716);
    assert_eq!(last_configure(&mut right, &b).0, 556);
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    right.redraw(&b, (1, 1), COLOUR).unwrap();
    right.request(b.toplevel, xdg_toplevel::Request::SetMinimized).unwrap();
    right.roundtrip().unwrap();
    drag_split(&compositor, 720, 750);
    assert_eq!(last_configure(&mut left, &a).0, 800);
}

#[test]
fn a_tile_moved_to_another_workspace_joins_its_existing_split() {
    let compositor = Compositor::start();
    let (mut right, b) = window(&compositor);
    compositor.click(90, 80);
    compositor.chord(&[KEY_SUPER, 106]);
    assert_eq!(last_configure(&mut right, &b).0, 636);
    right.redraw(&b, (1, 1), COLOUR).unwrap();
    drag_split(&compositor, 640, 580);
    assert_eq!(last_configure(&mut right, &b).0, 696);
    right.redraw(&b, (1, 1), COLOUR).unwrap();
    compositor.chord(&[KEY_SUPER, 3]);
    let (mut left, a) = window(&compositor);
    compositor.click(100, 100);
    compositor.chord(&[KEY_SUPER, 105]);
    assert_eq!(last_configure(&mut left, &a).0, 636);
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    drag_split(&compositor, 640, 730);
    assert_eq!(last_configure(&mut left, &a).0, 726);
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    compositor.chord(&[KEY_SUPER, 42, 2]);
    compositor.chord(&[KEY_SUPER, 2]);
    assert_eq!(last_configure(&mut left, &a).0, 576);
    left.redraw(&a, (1, 1), COLOUR).unwrap();
    let mut rects = compositor.with(|s| s.window_rects());
    rects.sort_by_key(|r| r.x);
    assert_eq!(rects, [Rect::new(2, 32, 576, 766), Rect::new(582, 32, 696, 766)]);
}

#[test]
fn requesting_a_decoration_negotiates_one_server_frame_before_configure() {
    use fulcrum_wire::protocol::xdg_decoration_unstable_v1::{
        zxdg_decoration_manager_v1 as manager, zxdg_toplevel_decoration_v1 as decoration,
    };
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let manager = app.bind(manager::NAME, 1).unwrap();
    let id = app.new_id(decoration::NAME);
    let window = app
        .open_toplevel_then("app", "app", (200, 100), COLOUR, |c, w| {
            c.request(
                manager,
                manager::Request::GetToplevelDecoration {
                    id,
                    toplevel: ObjectId(w.toplevel),
                },
            )?;
            c.request(
                id.0,
                decoration::Request::SetMode {
                    mode: decoration::mode::CLIENT_SIDE,
                },
            )
        })
        .unwrap();
    let event = app.take_event(id.0, "configure").unwrap();
    assert!(matches!(
        event.args.as_slice(),
        [Arg::Uint(decoration::mode::SERVER_SIDE)]
    ));
    app.request(id.0, decoration::Request::Destroy).unwrap();
    app.request(window.toplevel, xdg_toplevel::Request::Destroy).unwrap();
    app.roundtrip().unwrap();
}

#[test]
fn the_final_resize_commit_after_release_keeps_the_opposite_corner_fixed() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    compositor.pointer(47, 17);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(27, 7);
    button(&compositor, BTN_LEFT, false);
    let (width, height, states) = last_configure(&mut client, &window);
    assert_eq!((width, height), (220, 110));
    assert!(!states.contains(&xdg_toplevel::state::RESIZING));
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    assert_eq!(rect(&compositor), Rect::new(28, 38, 220, 110));
}

#[test]
fn the_bar_moves_on_drag_and_maximizes_on_double_click() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    compositor.pointer(100, 30);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(150, 80);
    button(&compositor, BTN_LEFT, false);
    assert_eq!(rect(&compositor), Rect::new(98, 98, 200, 100));
    client.take_pointer_events().unwrap();
    compositor.click(150, 80);
    compositor.click(150, 80);
    assert!(client.take_pointer_events().unwrap().iter().any(|e| e.name == "enter"));
    assert!(
        last_configure(&mut client, &window)
            .2
            .contains(&xdg_toplevel::state::MAXIMIZED)
    );
}

#[test]
fn fullscreen_has_no_bar_or_resize_grab() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    client
        .request(window.toplevel, xdg_toplevel::Request::SetFullscreen { output: None })
        .unwrap();
    client.roundtrip().unwrap();
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    assert_eq!(compositor.screen(0).pixel(80, 17), Some(COLOUR));
    compositor.pointer(1, 100);
    button(&compositor, BTN_LEFT, true);
    compositor.pointer(100, 120);
    button(&compositor, BTN_LEFT, false);
    assert!(
        last_configure(&mut client, &window)
            .2
            .contains(&xdg_toplevel::state::FULLSCREEN)
    );
    assert_eq!(
        client
            .take_pointer_events()
            .unwrap()
            .iter()
            .filter(|e| e.name == "button")
            .count(),
        2
    );
}

#[test]
fn kde_decoration_defaults_to_server_and_refits_a_window_when_the_client_takes_the_bar() {
    use decoration::mode::{CLIENT, NONE, SERVER};
    use fulcrum_wire::protocol::server_decoration::{
        org_kde_kwin_server_decoration as decoration, org_kde_kwin_server_decoration_manager as manager,
    };

    let compositor = Compositor::start();
    let mut app = compositor.app();
    let manager = app.bind(manager::NAME, 1).unwrap();
    app.roundtrip().unwrap();
    assert!(matches!(
        app.take_event(manager, "default_mode").unwrap().args.as_slice(),
        [Arg::Uint(SERVER)]
    ));
    let id = app.new_id(decoration::NAME);
    let window = app
        .open_toplevel_then("app", "test.app", (200, 100), COLOUR, |c, w| {
            c.request(
                manager,
                manager::Request::Create {
                    id,
                    surface: ObjectId(w.surface),
                },
            )?;
            c.request(w.toplevel, xdg_toplevel::Request::SetMaximized)
        })
        .unwrap();
    let mode = |app: &mut Client| match app.take_event(id.0, "mode").unwrap().args.as_slice() {
        [Arg::Uint(mode)] => *mode,
        _ => panic!("expected a decoration mode"),
    };
    assert_eq!(mode(&mut app), SERVER);
    assert_eq!(rect(&compositor).y, 32);
    for (requested, expected, height) in [(CLIENT, CLIENT, 796), (SERVER, SERVER, 766), (NONE, NONE, 796)] {
        app.request(id.0, decoration::Request::RequestMode { mode: requested })
            .unwrap();
        assert_eq!(last_configure(&mut app, &window).1, height);
        assert_eq!(mode(&mut app), expected);
    }
    app.request(id.0, decoration::Request::Release).unwrap();
    assert_eq!(last_configure(&mut app, &window).1, 766);
    assert_eq!(rect(&compositor).y, 32);
}

#[test]
fn kde_server_mode_restores_the_bar_after_xdg_decoration_is_destroyed() {
    use fulcrum_wire::protocol::{
        server_decoration::{org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager},
        wayland::wl_surface,
        xdg_decoration_unstable_v1::{zxdg_decoration_manager_v1 as xdg_manager, zxdg_toplevel_decoration_v1 as xdg},
    };
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let xdg_manager = app.bind(xdg_manager::NAME, 1).unwrap();
    let manager = app.bind(manager::NAME, 1).unwrap();
    let id = app.new_id(xdg::NAME);
    let window = app
        .open_toplevel_then("app", "test.app", (200, 100), COLOUR, |c, w| {
            c.request(
                xdg_manager,
                xdg_manager::Request::GetToplevelDecoration {
                    id,
                    toplevel: ObjectId(w.toplevel),
                },
            )?;
            c.request(w.toplevel, xdg_toplevel::Request::SetMaximized)
        })
        .unwrap();
    app.request(id.0, xdg::Request::Destroy).unwrap();
    app.request(window.surface, wl_surface::Request::Commit).unwrap();
    assert_eq!(last_configure(&mut app, &window).1, 796);
    let id = app.new_id(kde::NAME);
    app.request(
        manager,
        manager::Request::Create {
            id,
            surface: ObjectId(window.surface),
        },
    )
    .unwrap();
    app.request(
        id.0,
        kde::Request::RequestMode {
            mode: kde::mode::SERVER,
        },
    )
    .unwrap();
    assert_eq!(last_configure(&mut app, &window).1, 766);
}

#[test]
fn xdg_decoration_overrides_an_existing_kde_client_frame_and_later_requests() {
    use fulcrum_wire::protocol::{
        server_decoration::{org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager},
        xdg_decoration_unstable_v1::{zxdg_decoration_manager_v1 as xdg_manager, zxdg_toplevel_decoration_v1 as xdg},
    };
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let xdg_manager = app.bind(xdg_manager::NAME, 1).unwrap();
    let manager = app.bind(manager::NAME, 1).unwrap();
    let id = app.new_id(kde::NAME);
    let xdg_id = app.new_id(xdg::NAME);
    let request = || kde::Request::RequestMode {
        mode: kde::mode::CLIENT,
    };
    app.open_toplevel_then("app", "test.app", (200, 100), COLOUR, |c, w| {
        c.request(
            manager,
            manager::Request::Create {
                id,
                surface: ObjectId(w.surface),
            },
        )?;
        c.request(id.0, request())?;
        c.request(w.toplevel, xdg_toplevel::Request::SetMaximized)?;
        c.request(w.surface, fulcrum_wire::protocol::wayland::wl_surface::Request::Commit)?;
        assert_eq!(last_configure(c, w).1, 796);
        let start = c.events.len();
        c.request(
            xdg_manager,
            xdg_manager::Request::GetToplevelDecoration {
                id: xdg_id,
                toplevel: ObjectId(w.toplevel),
            },
        )?;
        assert_eq!(last_configure(c, w).1, 766);
        let configured: Vec<_> = c
            .events
            .iter()
            .skip(start)
            .filter(|e| e.name == "configure")
            .map(|e| e.object)
            .collect();
        assert_eq!(configured, [xdg_id.0, w.toplevel, w.xdg_surface]);
        c.request(id.0, request())
    })
    .unwrap();
    for mode in [
        kde::mode::SERVER,
        kde::mode::CLIENT,
        kde::mode::SERVER,
        kde::mode::SERVER,
    ] {
        assert!(matches!(app.take_event(id.0, "mode").unwrap().args.as_slice(), [Arg::Uint(value)] if *value == mode));
    }
    assert_eq!(rect(&compositor).y, 32);
}

#[test]
fn releasing_an_older_kde_decoration_keeps_the_current_client_frame() {
    use fulcrum_wire::protocol::server_decoration::{
        org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager,
    };
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let manager = app.bind(manager::NAME, 1).unwrap();
    let older = app.new_id(kde::NAME);
    let current = app.new_id(kde::NAME);
    app.open_toplevel_then("app", "test.app", (200, 100), COLOUR, |c, w| {
        for id in [older, current] {
            c.request(
                manager,
                manager::Request::Create {
                    id,
                    surface: ObjectId(w.surface),
                },
            )?;
            c.request(
                id.0,
                kde::Request::RequestMode {
                    mode: kde::mode::CLIENT,
                },
            )?;
        }
        c.request(older.0, kde::Request::Release)?;
        c.request(w.toplevel, xdg_toplevel::Request::SetMaximized)
    })
    .unwrap();
    for mode in [kde::mode::SERVER, kde::mode::CLIENT, kde::mode::SERVER] {
        assert!(
            matches!(app.take_event(older.0, "mode").unwrap().args.as_slice(), [Arg::Uint(value)] if *value == mode)
        );
    }
    assert_eq!(rect(&compositor).y, 2);
}

#[test]
fn kde_mode_change_before_mapping_updates_the_initial_maximized_size() {
    use fulcrum_wire::protocol::{
        server_decoration::{org_kde_kwin_server_decoration as kde, org_kde_kwin_server_decoration_manager as manager},
        wayland::wl_surface,
    };
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let manager = app.bind(manager::NAME, 1).unwrap();
    let id = app.new_id(kde::NAME);
    app.open_toplevel_then("app", "test.app", (200, 100), COLOUR, |c, w| {
        c.request(
            manager,
            manager::Request::Create {
                id,
                surface: ObjectId(w.surface),
            },
        )?;
        c.request(w.toplevel, xdg_toplevel::Request::SetMaximized)?;
        c.request(w.surface, wl_surface::Request::Commit)?;
        assert_eq!(last_configure(c, w).1, 766);
        c.request(
            id.0,
            kde::Request::RequestMode {
                mode: kde::mode::CLIENT,
            },
        )?;
        assert_eq!(last_configure(c, w).1, 796);
        Ok(())
    })
    .unwrap();
}

#[test]
fn styled_windows_keep_square_tiles_and_no_shadow_across_the_shared_edge() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    let (mut client, window) = window(&compositor);
    let request = include_str!("../fixtures/shell-control/set_frame_style.request.json");
    assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
    compositor.click(200, 33);
    let (width, height, states) = last_configure(&mut client, &window);
    assert!(states.contains(&xdg_toplevel::state::TILED_LEFT));
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    assert_eq!(rect(&compositor), Rect::new(2, 32, width, height));
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(2, 2), screen.pixel(80, 2));
    assert_eq!(screen.pixel(1, 1), Some(0xff49_d7e8));
    assert_eq!(screen.pixel(width + 4, 80), Some(0xff11_161c));
    compositor.click(width + 2 - 48, 17);
    assert_eq!(last_configure(&mut client, &window).0, 200);
    client.redraw(&window, (1, 1), COLOUR).unwrap();
    assert_eq!(rect(&compositor), Rect::new(48, 48, 200, 100));
    let restored = compositor.screen(0);
    assert_ne!(restored.pixel(48, 18), restored.pixel(100, 18));
}

/// The last place told of the window that is followed, as it is on the wire,
/// or nothing where none was told since the last time. Events are sent once the
/// requests before them are answered.
fn told_bounds(control: &mut Control) -> Option<String> {
    let mut last = None;
    for _ in 0..2 {
        control.send(r#"{"op":"snapshot"}"#);
        loop {
            let message = control.frame().expect("the compositor sent no frame");
            if message.starts_with(r#"{"reply":"snapshot""#) {
                break;
            }
            if message.starts_with(r#"{"event":"window_bounds""#) {
                let (place, displays) = message.split_once(r#","displays":["#).unwrap();
                assert!(
                    displays.starts_with(r#"{"output":"TEST-1","bounds":[0,0,"#),
                    "{displays}"
                );
                last = place.split_once(r#""output":"#).map(|(_, rest)| rest.to_owned());
            }
        }
    }
    last
}

#[test]
fn who_follows_a_window_is_told_where_it_is_as_it_moves_resizes_hides_and_closes() {
    let compositor = Compositor::start();
    let (mut client, window) = window(&compositor);
    let mut control = Control::connect(&compositor);
    let id = {
        let snapshot = control.ask(r#"{"op":"snapshot"}"#);
        let (_, after) = snapshot.split_once(r#""windows":[{"id":""#).unwrap();
        after.split_once('"').unwrap().0.to_owned()
    };
    let at = |rect: Rect| {
        let Rect { x, y, width, height } = rect;
        Some(format!("\"TEST-1\",\"bounds\":[{x},{y},{width},{height}]"))
    };
    let follow = format!(r#"{{"op":"follow_window","id":"{id}"}}"#);
    assert_eq!(
        told_bounds(&mut control),
        None,
        "it is told of a window it does not follow"
    );
    control.send(&follow);
    assert_eq!(told_bounds(&mut control), at(rect(&compositor)));
    assert_eq!(told_bounds(&mut control), None, "it is told twice");

    compositor.pointer(60, 60);
    compositor.key(KEY_SUPER, true);
    button(&compositor, BTN_LEFT, true);
    for step in 1..4 {
        compositor.pointer(60 + step * 30, 60 + step * 10);
        assert_eq!(told_bounds(&mut control), at(rect(&compositor)));
    }
    button(&compositor, BTN_LEFT, false);
    compositor.key(KEY_SUPER, false);
    client.redraw(&window, (150, 90), COLOUR).unwrap();
    client.roundtrip().unwrap();
    let small = rect(&compositor);
    assert_eq!((small.width, small.height), (150, 90));
    assert_eq!(told_bounds(&mut control), at(small));

    control.send(&format!(r#"{{"op":"minimize_window","id":"{id}"}}"#));
    assert_eq!(told_bounds(&mut control), None, "a hidden window is where it was");
    control.send(r#"{"op":"follow_window","id":null}"#);
    control.send(&follow);
    assert_eq!(told_bounds(&mut control), at(small));
    drop(client);
    compositor.wait_until_still();
    assert_eq!(told_bounds(&mut control), Some("\"\",\"bounds\":null".to_owned()));
    let refused = control.ask(&follow);
    assert!(refused.contains("no such window"), "{refused}");
}

#[test]
fn who_follows_a_window_is_told_of_every_display_and_where_it_is_on_the_desktop() {
    let compositor = Compositor::start();
    let (_client, _window) = window(&compositor);
    let mut control = Control::connect(&compositor);
    let first = compositor.with(|state| state.outputs()[0].rect());
    let mut displays = vec![("TEST-1", first)];
    let told = |control: &mut Control, displays: &[(&str, Rect)]| {
        let displays: Vec<String> = displays
            .iter()
            .map(|(name, Rect { x, y, width, height })| {
                format!(r#"{{"output":"{name}","bounds":[{x},{y},{width},{height}]}}"#)
            })
            .collect();
        let wanted = format!(r#","displays":[{}]}}"#, displays.join(","));
        let message = control.message();
        assert!(message.ends_with(&wanted), "{message} is without {wanted}");
    };
    control.ask(r#"{"op":"follow_window","id":"0x1"}"#);
    told(&mut control, &displays);
    let second = compositor.with(|state| {
        let number = state.add_output("TEST-2", crate::common::OUTPUT_SIZE, 60_000);
        let output = state.outputs().iter().find(|output| output.number == number);
        output.unwrap().rect()
    });
    assert_eq!(second.x, first.width);
    displays.push(("TEST-2", second));
    loop {
        let message = control.message();
        if message.contains(r#""event":"window_bounds""#) {
            assert!(message.contains(r#""output":"TEST-2","bounds":["#), "{message}");
            break;
        }
    }
}

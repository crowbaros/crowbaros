//! Output scale: from 1 to 3 in steps of 0.05 (5%), for each
//! display. The desktop is in logical units, an output covers its pixels
//! over its scale, and what it shows is drawn at its pixels.

use std::time::{Duration, Instant};

use crate::common;

use common::{Compositor, WAIT, control::Control, json::Json, own_uid};
use crowbar_compositor::{InputSource, geometry::Rect};
use crowbar_probe::{Client, LayerRequest};
use fulcrum_wire::{
    Arg, Fixed, ObjectId,
    protocol::{
        fractional_scale_v1::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
        wayland::{wl_compositor, wl_output, wl_region, wl_subsurface, wl_surface},
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::anchor::{BOTTOM, LEFT, RIGHT, TOP},
        xdg_shell::{xdg_positioner, xdg_surface, xdg_wm_base},
    },
};

const GREEN: u32 = 0xff20_c020;
const KEY_LEFTMETA: u32 = 125;
const BTN_LEFT: u32 = 0x110;
const BACKGROUND: u32 = 0;
const BOTTOM_LAYER: u32 = 1;
const TOP_LAYER: u32 = 2;
const OVERLAY: u32 = 3;

/// A compositor with one output of `size` pixels at `scale_120`.
fn scaled(size: (i32, i32), scale_120: u32) -> Compositor {
    Compositor::start_with(own_uid(), own_uid(), move |state| {
        let output = state.add_output("TEST-1", size, 60_000);
        state.set_output_scale(output, scale_120).unwrap();
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    })
}

fn screen(compositor: &Compositor) -> crowbar_compositor::image::Image {
    compositor.with(|state| {
        let number = state.outputs()[0].number;
        state.render_output(number).unwrap()
    })
}

/// The last value of an event's one argument on an object.
fn last(client: &mut Client, object: u32, name: &str) -> Option<i64> {
    client.roundtrip().unwrap();
    client
        .events
        .iter()
        .rev()
        .find(|event| event.object == object && event.name == name)
        .and_then(|event| match event.args.as_slice() {
            [Arg::Int(value)] => Some(i64::from(*value)),
            [Arg::Uint(value)] => Some(i64::from(*value)),
            _ => None,
        })
}

fn fractional_scale(client: &mut Client, surface: u32) -> u32 {
    let manager = client.bind(wp_fractional_scale_manager_v1::NAME, 1).unwrap();
    let scale = client.new_id(wp_fractional_scale_v1::NAME);
    client
        .request(
            manager,
            wp_fractional_scale_manager_v1::Request::GetFractionalScale {
                id: scale,
                surface: ObjectId(surface),
            },
        )
        .unwrap();
    scale.0
}

#[test]
fn an_output_at_scale_two_covers_half_its_pixels_and_draws_at_all_of_them() {
    let compositor = scaled((2560, 1600), 240);
    let mut client = compositor.app();
    client.open_toplevel("app", "test.app", (200, 100), GREEN).unwrap();
    client.roundtrip().unwrap();

    let output = compositor.with(|state| state.outputs()[0].rect());
    assert_eq!(output, Rect::new(0, 0, 1280, 800));
    let window = compositor.with(|state| state.window_rects()[0]);
    assert_eq!(
        window,
        Rect::new(48, 48, 200, 100),
        "the window is placed in logical units"
    );

    let screen = screen(&compositor);
    assert_eq!((screen.width, screen.height), (2560, 1600));
    // 200x100 logical at (48, 48) is 400x200 physical from (96, 96) at 2x scale.
    assert_eq!(screen.pixel(96, 96), Some(GREEN));
    assert_eq!(screen.pixel(495, 295), Some(GREEN));
    assert_ne!(screen.pixel(497, 297), Some(GREEN));
    // Its frame of 2 is 4 pixels wide.
    assert_eq!(screen.pixel(92, 120), Some(crowbar_compositor::FRAME_FOCUSED));
}

#[test]
fn a_client_hears_the_scale_rounded_up_and_its_surface_the_scale_itself() {
    let compositor = scaled((1920, 1200), 180);
    let mut client = compositor.app();
    let output = client.bind(wl_output::NAME, 4).unwrap();
    let window = client.open_toplevel("app", "test.app", (200, 100), GREEN).unwrap();
    let scale = fractional_scale(&mut client, window.surface);

    assert_eq!(last(&mut client, output, "scale"), Some(2));
    assert_eq!(last(&mut client, scale, "preferred_scale"), Some(180));

    compositor.with(|state| {
        let number = state.outputs()[0].number;
        state.set_output_scale(number, 300).unwrap();
    });

    assert_eq!(last(&mut client, output, "scale"), Some(3));
    assert_eq!(last(&mut client, scale, "preferred_scale"), Some(300));
    let rect = compositor.with(|state| state.outputs()[0].rect());
    assert_eq!(rect, Rect::new(0, 0, 768, 480));
}

#[test]
fn a_scale_is_from_one_to_three_in_five_percent_steps() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _ = control.frame();
    let invalid = [0, 114, 119, 121, 125, 133, 165, 361, 366, 390, 3600];
    let refused = compositor.with(move |state| {
        let number = state.outputs()[0].number;
        invalid
            .into_iter()
            .filter(|scale| state.set_output_scale(number, *scale).is_err())
            .count()
    });
    assert_eq!(refused, invalid.len());
    let taken = compositor.with(|state| {
        let number = state.outputs()[0].number;
        (120..=360)
            .step_by(6)
            .filter(|scale| state.set_output_scale(number, *scale).is_ok())
            .count()
    });
    assert_eq!(taken, 41);

    let name = compositor.with(|state| state.outputs()[0].name.clone());
    for scale in (120..=360).step_by(6) {
        control.send(&format!(
            r#"{{"op":"configure_output","name":"{name}","scale":{scale}}}"#
        ));
        let reply = control.frame().expect("configure_output reply");
        assert_eq!(
            Json::read(&reply).field("reply"),
            &Json::String("ok".into()),
            "scale={scale}"
        );
        assert_eq!(compositor.with(|state| state.outputs()[0].scale_120), scale);
    }
    for scale in invalid {
        control.send(&format!(
            r#"{{"op":"configure_output","name":"{name}","scale":{scale}}}"#
        ));
        let reply = control.frame().expect("configure_output error reply");
        assert_eq!(
            Json::read(&reply).field("reply"),
            &Json::String("error".into()),
            "scale={scale}"
        );
    }
}

#[test]
fn outputs_side_by_side_meet_at_their_logical_edges() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        let first = state.add_output("TEST-1", (2560, 1600), 60_000);
        state.set_output_scale(first, 240).unwrap();
        state.add_output("TEST-2", (1920, 1080), 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });

    let rects: Vec<Rect> =
        compositor.with(|state| state.outputs().iter().map(crowbar_compositor::Output::rect).collect());

    assert_eq!(rects, [Rect::new(0, 0, 1280, 800), Rect::new(1280, 0, 1920, 1080)]);

    compositor.with(|state| {
        let number = state.outputs()[0].number;
        state.set_output_scale(number, 120).unwrap();
    });
    let second = compositor.with(|state| state.outputs()[1].rect());
    assert_eq!(second, Rect::new(2560, 0, 1920, 1080));
}

#[test]
fn the_gpu_draws_a_scaled_output_as_the_cpu_does() {
    let compositor = scaled((1600, 1000), 150);
    let mut client = compositor.app();
    client.open_toplevel("app", "test.app", (200, 100), GREEN).unwrap();
    client.roundtrip().unwrap();

    let both = compositor.with(|state| {
        let gles = fulcrum_sys::skip::surfaceless_gles()?;
        let mut renderer = crowbar_compositor::render::Renderer::new(gles);
        let number = state.outputs()[0].number;
        let cpu = state.render_output(number).unwrap();
        let gpu = crowbar_compositor::render::render_output_offscreen(state, number, &mut renderer).unwrap();
        Some((cpu, gpu))
    });
    let Some((cpu, gpu)) = both else {
        return;
    };

    assert_eq!((gpu.width, gpu.height), (1600, 1000));
    // Window pixels span 60..310 x 60..185 at 1.25x scale, frame outside.
    for (x, y) in [(100, 100), (300, 180), (58, 100), (20, 20)] {
        assert_eq!(gpu.pixel(x, y), cpu.pixel(x, y), "at {x},{y}");
    }
    assert_eq!(gpu.pixel(100, 100), Some(GREEN));
}

fn wallpaper(shell: &mut Client) -> crowbar_probe::LayerWindow {
    shell
        .open_layer(
            LayerRequest {
                namespace: "wallpaper",
                layer: BACKGROUND,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 0,
            },
            GREEN,
        )
        .unwrap()
}

#[test]
fn the_far_corner_of_the_wallpaper_survives_every_scale_step_before_redraw() {
    let compositor = scaled((600, 300), 120);
    let mut shell = compositor.shell();
    let layer = wallpaper(&mut shell);
    let marker = shell
        .painted_buffer(
            (600, 300),
            |x, y| {
                if x >= 588 && y >= 288 { GREEN } else { 0xff11_2233 }
            },
        )
        .unwrap();
    shell.show(layer.surface, Some(&marker)).unwrap();
    shell.roundtrip().unwrap();
    let output = compositor.with(|state| state.outputs()[0].number);
    for step in (0..=40).chain((0..40).rev()) {
        let scale = 120 + step * 6;
        compositor.with(move |state| state.set_output_scale(output, scale).unwrap());
        let image = screen(&compositor);
        assert_eq!(image.pixel(594, 294), Some(GREEN), "scale {scale}/120");
        assert_eq!(image.pixel(580, 280), Some(0xff11_2233), "scale {scale}/120");
    }
}

#[test]
fn a_layer_keeps_covering_the_output_until_the_latest_resize_gets_a_buffer() {
    let compositor = scaled((600, 300), 240);
    let mut shell = compositor.shell();
    let layer = wallpaper(&mut shell);
    let output = compositor.with(|state| state.outputs()[0].number);
    compositor.with(move |state| state.set_output_scale(output, 180).unwrap());
    shell.roundtrip().unwrap();
    assert_eq!(shell.layer_sizes[&layer.layer_surface], (400, 200));
    compositor.with(move |state| state.set_output_scale(output, 120).unwrap());
    assert_eq!(screen(&compositor).pixel(599, 299), Some(GREEN));

    let intermediate = shell.shm_buffer((400, 200), GREEN).unwrap();
    shell.show(layer.surface, Some(&intermediate)).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(shell.layer_sizes[&layer.layer_surface], (600, 300));
    assert_eq!(screen(&compositor).pixel(599, 299), Some(GREEN));

    shell.request(layer.surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(screen(&compositor).pixel(599, 299), Some(GREEN));

    let smaller = shell.shm_buffer((500, 250), GREEN).unwrap();
    shell.show(layer.surface, Some(&smaller)).unwrap();
    shell.roundtrip().unwrap();
    let image = screen(&compositor);
    assert_eq!(image.pixel(499, 249), Some(GREEN));
    assert_ne!(image.pixel(500, 250), Some(GREEN));
}

#[test]
fn layer_input_tracks_the_shown_buffer_even_when_the_pointer_stays_still() {
    let compositor = scaled((600, 300), 240);
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    let layer = wallpaper(&mut shell);
    compositor.pointer(200, 100);
    shell.take_pointer_events().unwrap();
    let output = compositor.with(|state| state.outputs()[0].number);
    compositor.with(move |state| state.set_output_scale(output, 120).unwrap());
    let events = shell.take_pointer_events().unwrap();
    assert!(
        events.iter().any(|event| matches!(
            event.args.as_slice(),
            [_, Arg::Fixed(x), Arg::Fixed(y)] if *x == Fixed::from_int(100) && *y == Fixed::from_int(50)
        )),
        "{events:?}"
    );

    let wl_comp = shell.bind(wl_compositor::NAME, 4).unwrap();
    let region = shell.new_id(wl_region::NAME);
    shell
        .request(wl_comp, wl_compositor::Request::CreateRegion { id: region })
        .unwrap();
    shell
        .request(
            region.0,
            wl_region::Request::Add {
                x: 290,
                y: 140,
                width: 10,
                height: 10,
            },
        )
        .unwrap();
    shell
        .request(
            layer.surface,
            wl_surface::Request::SetInputRegion {
                region: Some(ObjectId(region.0)),
            },
        )
        .unwrap();
    shell.request(layer.surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    shell.take_pointer_events().unwrap();
    compositor.pointer(579, 280);
    assert!(shell.take_pointer_events().unwrap().is_empty());
    compositor.pointer(580, 280);
    compositor.pointer(598, 298);
    compositor.with(|state| state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 1));
    let events = shell.take_pointer_events().unwrap();
    assert!(
        events.iter().any(|event| matches!(
            event.args.as_slice(),
            [_, Arg::Object(Some(ObjectId(surface))), Arg::Fixed(x), Arg::Fixed(y)]
                if *surface == layer.surface && *x == Fixed::from_int(290) && *y == Fixed::from_int(140)
        )),
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event.args.as_slice(),
            [_, Arg::Fixed(x), Arg::Fixed(y)] if *x == Fixed::from_int(299) && *y == Fixed::from_int(149)
        )),
        "{events:?}"
    );
    assert!(events.iter().any(|event| event.name == "button"));
}

#[test]
fn adjacent_layer_children_share_edges_and_receive_their_own_coordinates() {
    let compositor = scaled((600, 300), 180);
    let mut shell = compositor.shell();
    shell.listen_to_pointer().unwrap();
    let layer = wallpaper(&mut shell);
    let mut children = Vec::new();
    for (x, colour) in [(101, 0xff11_2233), (102, 0xff44_5566)] {
        let child = shell.create_surface().unwrap();
        let sub = shell.subsurface(child, layer.surface).unwrap();
        shell
            .request(sub, wl_subsurface::Request::SetPosition { x, y: 20 })
            .unwrap();
        let buffer = shell.shm_buffer((1, 10), colour).unwrap();
        shell.show(child, Some(&buffer)).unwrap();
        children.push(child);
    }
    shell.request(layer.surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    let output = compositor.with(|state| state.outputs()[0].number);
    compositor.with(move |state| state.set_output_scale(output, 120).unwrap());
    shell.roundtrip().unwrap();
    shell.take_pointer_events().unwrap();
    let image = screen(&compositor);
    assert_eq!(image.pixel(151, 33), Some(0xff11_2233));
    assert_eq!(image.pixel(152, 33), Some(0xff11_2233));
    assert_eq!(image.pixel(153, 33), Some(0xff44_5566));
    compositor.pointer(152, 33);
    let events = shell.take_pointer_events().unwrap();
    assert!(
        events.iter().any(|event| matches!(
            event.args.as_slice(),
            [_, Arg::Object(Some(ObjectId(surface))), Arg::Fixed(x), Arg::Fixed(y)]
                if *surface == children[0] && *x == Fixed::from_f64(0.5) && *y == Fixed::from_int(2)
        )),
        "{events:?}"
    );
}

fn next_event(control: &mut Control, name: &str) -> Json {
    loop {
        let frame = control.frame().unwrap_or_else(|| panic!("missing {name} event"));
        let json = Json::read(&frame);
        if json.get("event") == Some(&Json::String(name.into())) {
            return json;
        }
    }
}

#[test]
fn super_scroll_on_bare_desktop_scales_pins_pointer_clears_launcher_and_persists() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        let first = state.add_output("DP-1", (1920, 1080), 60_000);
        state.identify_output(first, "MON-A", vec![(1920, 1080, 60_000)], (0, 0));
        let second = state.add_output("HDMI-A-1", (1920, 1080), 60_000);
        state.identify_output(second, "MON-B", vec![(1920, 1080, 60_000)], (0, 0));
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let layout_path = compositor.dir.join("super-scroll.layout");
    let path_for_init = layout_path.clone();
    compositor.with(move |state| {
        state.keep_layout_in(&path_for_init);
        state.set_layout_save_debounce_for_tests(Some(Duration::from_secs(60)));
    });
    let mut control = Control::connect(&compositor);
    let _ = control.frame();

    compositor.pointer(960, 540);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 1);
        state.pointer_axis_from(InputSource::Human, 0.0, -5.0, 2);
        state.pointer_axis_from(InputSource::Human, 0.0, -5.0, 3);
    });
    assert_eq!(compositor.with(|state| state.outputs()[0].scale_120), 120);

    compositor.with(|state| {
        state.pointer_axis_from(InputSource::Human, 0.0, -5.0, 4);
    });
    assert_eq!(compositor.with(|state| state.outputs()[0].scale_120), 126);
    let ev = next_event(&mut control, "display_scale");
    assert_eq!(ev.field("output"), &Json::String("DP-1".into()));
    assert_eq!(ev.field("scale_120"), &Json::Number(126));

    compositor.with(|state| {
        for i in 0..19 {
            state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 10 + i);
        }
    });
    assert_eq!(compositor.with(|state| state.outputs()[0].scale_120), 240);
    let pointer = compositor.with(|state| state.pointer_position_for_tests());
    assert!((pointer.0 - 480.0).abs() < 0.01, "pointer.x drifted: {pointer:?}");
    assert!((pointer.1 - 270.0).abs() < 0.01, "pointer.y drifted: {pointer:?}");

    for _ in 0..3 {
        compositor.with(|_| ());
    }
    assert!(
        !layout_path.exists(),
        "rapid scrolling must not write layout before debounce or Super release"
    );
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 40);
        state.set_layout_save_debounce_for_tests(None);
    });
    let saved = std::fs::read_to_string(&layout_path).expect("layout flushed on Super release");
    assert!(
        saved.contains(r#""identity":"MON-A""#) && saved.contains(r#""scale":240"#),
        "{saved}"
    );

    control.send(r#"{"op":"snapshot"}"#);
    loop {
        let frame = control.frame().expect("snapshot reply");
        let json = Json::read(&frame);
        assert_ne!(
            json.get("event"),
            Some(&Json::String("launcher".into())),
            "Super release after Super+scroll must not open launcher"
        );
        if json.get("reply") == Some(&Json::String("snapshot".into())) {
            break;
        }
    }

    let second_origin = compositor.with(|state| state.outputs()[1].position);
    compositor.pointer(second_origin.0 + 400, second_origin.1 + 300);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 50);
        for i in 0..50 {
            state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 51 + i);
        }
    });
    assert_eq!(compositor.with(|state| state.outputs()[1].scale_120), 360);
    assert_eq!(compositor.with(|state| state.outputs()[0].scale_120), 240);

    let deadline = Instant::now() + WAIT;
    loop {
        let text = std::fs::read_to_string(&layout_path).unwrap_or_default();
        if text.contains(r#""identity":"MON-B""#) && text.contains(r#""scale":360"#) {
            break;
        }
        assert!(Instant::now() < deadline, "debounced layout save did not fire: {text}");
        std::thread::sleep(Duration::from_millis(25));
    }

    compositor.with(|state| {
        for i in 0..50 {
            state.pointer_axis_from(InputSource::Human, 0.0, 15.0, 120 + i);
        }
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 200);
    });
    assert_eq!(compositor.with(|state| state.outputs()[1].scale_120), 120);
}

#[test]
fn super_scroll_works_on_background_and_bottom_layers_and_ignores_non_desktop_surfaces_and_states() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let mut app = compositor.app();

    shell
        .open_layer(
            LayerRequest {
                namespace: "wallpaper",
                layer: BACKGROUND,
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xff11_2233,
        )
        .unwrap();
    shell
        .open_layer(
            LayerRequest {
                namespace: "bottom-widget",
                layer: BOTTOM_LAYER,
                anchor: BOTTOM | RIGHT,
                size: (200, 120),
                exclusive_zone: 0,
                keyboard: 0,
            },
            0xff22_3344,
        )
        .unwrap();
    shell
        .open_layer(
            LayerRequest {
                namespace: "top-bar",
                layer: TOP_LAYER,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 32),
                exclusive_zone: 32,
                keyboard: 0,
            },
            0xff33_4455,
        )
        .unwrap();
    shell
        .open_layer(
            LayerRequest {
                namespace: "overlay-card",
                layer: OVERLAY,
                anchor: TOP | RIGHT,
                size: (180, 120),
                exclusive_zone: 0,
                keyboard: 0,
            },
            0xff44_5566,
        )
        .unwrap();

    let window = app.open_toplevel("app", "test.app", (400, 300), GREEN).unwrap();
    app.roundtrip().unwrap();
    let win_rect = compositor.with(|state| state.window_rects()[0]);

    let try_scroll = |x: i32, y: i32, source: InputSource| -> u32 {
        compositor.pointer(x, y);
        compositor.with(move |state| {
            state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 10);
            state.pointer_axis_from(source, 0.0, -15.0, 11);
            state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 12);
            state.outputs()[0].scale_120
        })
    };

    assert_eq!(try_scroll(700, 400, InputSource::Human), 126);
    let output_rect = compositor.with(|state| state.outputs()[0].rect());
    assert_eq!(
        try_scroll(output_rect.width - 40, output_rect.height - 40, InputSource::Human),
        132
    );

    assert_eq!(try_scroll(win_rect.x + 100, win_rect.y + 100, InputSource::Human), 132);
    assert_eq!(try_scroll(win_rect.x + 100, win_rect.y - 10, InputSource::Human), 132);
    assert_eq!(try_scroll(200, 10, InputSource::Human), 132);
    let output_rect = compositor.with(|state| state.outputs()[0].rect());
    assert_eq!(try_scroll(output_rect.width - 40, 60, InputSource::Human), 132);
    assert_eq!(try_scroll(700, 400, InputSource::Agent), 132);
    assert_eq!(try_scroll(700, 400, InputSource::Virtual), 132);

    let wm_base = app.bind(xdg_wm_base::NAME, 2).unwrap();
    let positioner = app.new_id(xdg_positioner::NAME);
    app.request(wm_base, xdg_wm_base::Request::CreatePositioner { id: positioner })
        .unwrap();
    app.request(
        positioner.0,
        xdg_positioner::Request::SetSize {
            width: 200,
            height: 150,
        },
    )
    .unwrap();
    app.request(
        positioner.0,
        xdg_positioner::Request::SetAnchorRect {
            x: 380,
            y: 50,
            width: 10,
            height: 10,
        },
    )
    .unwrap();
    let popup_surface = app.create_surface().unwrap();
    let popup_xdg = app.new_id(xdg_surface::NAME);
    app.request(
        wm_base,
        xdg_wm_base::Request::GetXdgSurface {
            id: popup_xdg,
            surface: ObjectId(popup_surface),
        },
    )
    .unwrap();
    let popup = app.new_id(fulcrum_wire::protocol::xdg_shell::xdg_popup::NAME);
    app.request(
        popup_xdg.0,
        xdg_surface::Request::GetPopup {
            id: popup,
            parent: Some(ObjectId(window.xdg_surface)),
            positioner: ObjectId(positioner.0),
        },
    )
    .unwrap();
    app.request(popup_surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    let popup_buf = app.shm_buffer((200, 150), 0xffaa_bbcc).unwrap();
    app.show(popup_surface, Some(&popup_buf)).unwrap();
    app.roundtrip().unwrap();
    assert_eq!(try_scroll(win_rect.x + 420, win_rect.y + 90, InputSource::Human), 132);

    compositor.with(|state| state.lock("test"));
    assert_eq!(try_scroll(700, 400, InputSource::Human), 132);
    compositor.with(crowbar_compositor::State::unlock);

    compositor.pointer(700, 400);
    let during_button = compositor.with(|state| {
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 20);
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 21);
        state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 22);
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 23);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 24);
        state.outputs()[0].scale_120
    });
    assert_eq!(during_button, 132);

    let socket = compositor.dir.join("root-helper-scale");
    let listen_at = socket.clone();
    compositor.with(move |state| state.listen_for_root_helper(&listen_at, own_uid()).unwrap());
    let mut helper = super::ask::RootHelperClient::connect(&socket);
    helper.send(
        r#"{"op":"ask","id":"rh-scale-1","caller":"person","act":{"title":"Test ask","rows":[{"label":"Command","value":"/usr/bin/true","machine":true}]}}"#,
    );
    super::ask::wait_for_ask(&compositor);
    assert_eq!(try_scroll(700, 400, InputSource::Human), 132);
    helper.send(r#"{"op":"cancel","id":"rh-scale-1"}"#);
    let _ = helper.recv();
    super::ask::wait_for_no_ask(&compositor);

    assert_eq!(try_scroll(700, 400, InputSource::Human), 138);

    compositor.pointer(700, 400);
    let synthetic_super = compositor.with(|state| {
        state.handle_key_from(InputSource::Agent, KEY_LEFTMETA, true, 30);
        state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 31);
        state.handle_key_from(InputSource::Agent, KEY_LEFTMETA, false, 32);
        state.outputs()[0].scale_120
    });
    assert_eq!(synthetic_super, 138);

    let passthrough_osd = shell
        .open_layer(
            LayerRequest {
                namespace: "osd",
                layer: OVERLAY,
                anchor: BOTTOM,
                size: (380, 44),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xff55_6677,
        )
        .unwrap();
    let wl_comp = shell.bind(wl_compositor::NAME, 4).unwrap();
    let empty_region = shell.new_id(wl_region::NAME);
    shell
        .request(wl_comp, wl_compositor::Request::CreateRegion { id: empty_region })
        .unwrap();
    shell
        .request(
            passthrough_osd.surface,
            wl_surface::Request::SetInputRegion {
                region: Some(ObjectId(empty_region.0)),
            },
        )
        .unwrap();
    shell
        .request(passthrough_osd.surface, wl_surface::Request::Commit)
        .unwrap();
    shell.roundtrip().unwrap();
    let output_rect = compositor.with(|state| state.outputs()[0].rect());
    assert_eq!(
        try_scroll(output_rect.width / 2, output_rect.height - 20, InputSource::Human),
        144
    );

    let mut control = Control::connect(&compositor);
    let _ = control.frame();
    control.send(r#"{"op":"configure_input","natural_scroll":true}"#);
    loop {
        let frame = control.frame().expect("configure_input reply");
        if Json::read(&frame).get("reply") == Some(&Json::String("ok".into())) {
            break;
        }
    }
    compositor.pointer(700, 400);
    let after_natural_up = compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 40);
        state.pointer_axis_from(InputSource::Human, 0.0, 15.0, 41);
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 42);
        state.outputs()[0].scale_120
    });
    assert_eq!(after_natural_up, 150);
    let after_natural_down = compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 43);
        state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 44);
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 45);
        state.outputs()[0].scale_120
    });
    assert_eq!(after_natural_down, 144);
}

#[test]
fn disconnecting_one_pending_output_preserves_other_pending_saves_and_configure_output_clears_pending() {
    for remove_first in [true, false] {
        let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
            let first = state.add_output("DP-1", (1920, 1080), 60_000);
            state.identify_output(first, "MON-A", vec![(1920, 1080, 60_000)], (0, 0));
            let second = state.add_output("HDMI-A-1", (1920, 1080), 60_000);
            state.identify_output(second, "MON-B", vec![(1920, 1080, 60_000)], (0, 0));
            state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        });
        let layout_path = compositor.dir.join("pending.layout");
        let path_for_init = layout_path.clone();
        compositor.with(move |state| state.keep_layout_in(&path_for_init));

        compositor.pointer(400, 400);
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 1);
            state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 2);
        });
        let second_origin = compositor.with(|state| state.outputs()[1].position);
        compositor.pointer(second_origin.0 + 400, second_origin.1 + 400);
        compositor.with(|state| {
            state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 3);
            state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 4);
        });

        let (remove_idx, keep_id, keep_scale) = if remove_first {
            (0, "MON-B", 132)
        } else {
            (1, "MON-A", 126)
        };
        let remove_num = compositor.with(move |state| state.outputs()[remove_idx].number);
        compositor.with(move |state| state.remove_output(remove_num));

        let saved_after_remove = std::fs::read_to_string(&layout_path).expect("removed output flushed");
        let removed_id = if remove_first { "MON-A" } else { "MON-B" };
        assert!(saved_after_remove.contains(removed_id), "{saved_after_remove}");

        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 10);
        });
        let saved_after_release = std::fs::read_to_string(&layout_path).expect("remaining output flushed");
        assert!(
            saved_after_release.contains(&format!(r#""identity":"{keep_id}""#))
                && saved_after_release.contains(&format!(r#""scale":{keep_scale}"#)),
            "remove_first={remove_first}: {saved_after_release}"
        );
    }

    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        let first = state.add_output("DP-1", (1920, 1080), 60_000);
        state.identify_output(first, "MON-A", vec![(1920, 1080, 60_000)], (0, 0));
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let layout_path = compositor.dir.join("configure-clears-pending.layout");
    let path_for_init = layout_path.clone();
    compositor.with(move |state| state.keep_layout_in(&path_for_init));
    let mut control = Control::connect(&compositor);
    let _ = control.frame();

    compositor.pointer(400, 400);
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, true, 1);
        state.pointer_axis_from(InputSource::Human, 0.0, -15.0, 2);
    });
    assert_eq!(compositor.with(|state| state.outputs()[0].scale_120), 126);

    control.send(r#"{"op":"configure_output","name":"DP-1","scale":180}"#);
    loop {
        let frame = control.frame().expect("configure_output reply");
        if Json::read(&frame).get("reply") == Some(&Json::String("ok".into())) {
            break;
        }
    }
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_LEFTMETA, false, 10);
    });
    let saved = std::fs::read_to_string(&layout_path).expect("configure_output persisted");
    assert!(
        saved.contains(r#""identity":"MON-A""#) && saved.contains(r#""scale":180"#),
        "{saved}"
    );
}

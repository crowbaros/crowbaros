//! Cursor shapes: a client names its cursor's shape, and the compositor
//! draws the cursor theme's image of it, as it draws its own pointer.

use crate::common;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use common::Compositor;
use crowbar_compositor::{
    backend::{
        POINTER_COLOUR,
        headless::{Headless, PlaneLog},
    },
    image::Image,
    xcursor_file_for_tests,
};
use crowbar_probe::{Client, Toplevel};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        cursor_shape_v1::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1},
        wayland::wl_pointer,
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1},
    },
};

use wp_cursor_shape_device_v1::shape;

const ARROW: u32 = 0xff10_2030;
const TEXT: u32 = 0xff40_5060;
const GREEN: u32 = 0xff20_c020;

/// A theme of two cursors, 16 square with their hotspots in the middle: the
/// arrow, and the I-beam under its older name.
fn theme() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fulcrum-cursor-theme-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let cursors = dir.join("Test/cursors");
    std::fs::create_dir_all(&cursors).unwrap();
    std::fs::write(cursors.join("default"), xcursor_file_for_tests(&[(16, ARROW)])).unwrap();
    std::fs::write(cursors.join("xterm"), xcursor_file_for_tests(&[(16, TEXT)])).unwrap();
    std::fs::write(cursors.join("ew-resize"), xcursor_file_for_tests(&[(16, 0xff12_3456)])).unwrap();
    std::fs::write(cursors.join("pointer"), xcursor_file_for_tests(&[(16, 0xff32_1654)])).unwrap();
    dir
}

fn themed() -> (Compositor, PathBuf) {
    let dir = theme();
    let path = dir.clone();
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), move |state| {
        state.add_output("TEST-1", common::OUTPUT_SIZE, 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        state.use_cursor_theme(vec![path], "Test", 16);
    });
    (compositor, dir)
}

fn screen(compositor: &Compositor) -> Image {
    compositor.with(|state| {
        let number = state.outputs()[0].number;
        state.render_output_with_cursor(number).unwrap()
    })
}

/// A client with a window at 48,48 of 200x100, its pointer, and a cursor
/// shape device for it.
fn window(compositor: &Compositor) -> (Client, Toplevel, u32) {
    let mut client = compositor.app();
    let pointer = client.listen_to_pointer().unwrap();
    let window = client.open_toplevel("app", "test.app", (200, 100), GREEN).unwrap();
    let manager = client.bind(wp_cursor_shape_manager_v1::NAME, 2).unwrap();
    let device = client.new_id(wp_cursor_shape_device_v1::NAME);
    client
        .request(
            manager,
            wp_cursor_shape_manager_v1::Request::GetPointer {
                cursor_shape_device: device,
                pointer: ObjectId(pointer),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    (client, window, device.0)
}

fn set_shape(client: &mut Client, device: u32, shape: u32) {
    client
        .request(
            device,
            wp_cursor_shape_device_v1::Request::SetShape { serial: 0, shape },
        )
        .unwrap();
}

#[test]
fn the_compositor_draws_the_themes_arrow_as_its_own_pointer() {
    let (compositor, dir) = themed();
    compositor.pointer(300, 300);

    let screen = screen(&compositor);

    assert_eq!(screen.pixel(293, 293), Some(ARROW));
    assert_eq!(screen.pixel(306, 306), Some(ARROW));
    assert_ne!(screen.pixel(309, 309), Some(ARROW));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_shape_the_client_names_is_drawn_while_the_pointer_is_on_it() {
    let (compositor, dir) = themed();
    let (mut client, _window, device) = window(&compositor);
    compositor.pointer(100, 100);
    client.roundtrip().unwrap();

    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();
    assert_eq!(screen(&compositor).pixel(100, 100), Some(TEXT), "the I-beam");

    set_shape(&mut client, device, shape::ZOOM_IN);
    client.roundtrip().unwrap();
    assert_eq!(screen(&compositor).pixel(100, 100), Some(ARROW));

    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();
    compositor.pointer(600, 600);
    assert_eq!(screen(&compositor).pixel(600, 600), Some(ARROW));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_client_the_pointer_is_not_on_cannot_name_the_shape() {
    let (compositor, dir) = themed();
    let (mut client, _window, device) = window(&compositor);
    compositor.pointer(600, 600);
    client.roundtrip().unwrap();

    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();

    assert_eq!(screen(&compositor).pixel(600, 600), Some(ARROW));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn with_no_theme_a_shape_is_the_compositors_square() {
    let compositor = Compositor::start();
    let (mut client, _window, device) = window(&compositor);
    compositor.pointer(100, 100);
    client.roundtrip().unwrap();

    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();

    assert_eq!(screen(&compositor).pixel(105, 105), Some(POINTER_COLOUR));
}

#[test]
fn a_shape_that_is_not_one_is_refused() {
    for (version, bad) in [(2, 0), (2, shape::ALL_RESIZE + 1), (1, shape::DND_ASK)] {
        let compositor = Compositor::start();
        let mut client = compositor.app();
        let pointer = client.listen_to_pointer().unwrap();
        let manager = client.bind(wp_cursor_shape_manager_v1::NAME, version).unwrap();
        let device = client.new_id(wp_cursor_shape_device_v1::NAME);
        client
            .request(
                manager,
                wp_cursor_shape_manager_v1::Request::GetPointer {
                    cursor_shape_device: device,
                    pointer: ObjectId(pointer),
                },
            )
            .unwrap();
        set_shape(&mut client, device.0, bad);

        assert!(
            client.roundtrip().is_err(),
            "shape {bad} of version {version} was taken"
        );
        assert_eq!(
            client.error.clone().unwrap().code,
            wp_cursor_shape_device_v1::error::INVALID_SHAPE
        );
    }
}

#[test]
fn the_gpu_draws_a_shape_as_the_cpu_does() {
    let (compositor, dir) = themed();
    let (mut client, _window, device) = window(&compositor);
    compositor.pointer(100, 100);
    client.roundtrip().unwrap();
    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();

    let both = compositor.with(|state| {
        let gles = fulcrum_sys::skip::surfaceless_gles()?;
        let mut renderer = crowbar_compositor::render::Renderer::new(gles);
        let number = state.outputs()[0].number;
        let cpu = state.render_output_with_cursor(number).unwrap();
        let gpu =
            crowbar_compositor::render::render_output_with_cursor_offscreen(state, number, &mut renderer).unwrap();
        Some((cpu, gpu))
    });
    let Some((cpu, gpu)) = both else {
        return;
    };

    assert_eq!(gpu.pixel(100, 100), Some(TEXT));
    assert_eq!(gpu.pixel(93, 93), cpu.pixel(93, 93));
    assert_eq!(gpu.pixel(109, 109), cpu.pixel(109, 109));
    let _ = std::fs::remove_dir_all(dir);
}

const ARROW_24: u32 = 0xff70_8090;
const RED: u32 = 0xffc0_2020;

fn themed_with_plane_size(
    images: &[(u32, u32)],
    theme_size: u32,
    scale_120: u32,
    plane_size: (u32, u32),
) -> (Compositor, Arc<Mutex<PlaneLog>>, u64, PathBuf) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fulcrum-cursor-plane-theme-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let cursors = dir.join("Test/cursors");
    std::fs::create_dir_all(&cursors).unwrap();
    std::fs::write(cursors.join("default"), xcursor_file_for_tests(images)).unwrap();
    std::fs::write(cursors.join("xterm"), xcursor_file_for_tests(&[(theme_size, TEXT)])).unwrap();
    std::fs::write(cursors.join("ew-resize"), xcursor_file_for_tests(&[(16, 0xff12_3456)])).unwrap();
    let log = Arc::new(Mutex::new(PlaneLog::default()));
    let backend_log = Arc::clone(&log);
    let path = dir.clone();
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), move |state| {
        let output = state.add_output("TEST-1", (1200, 900), 60_000);
        state.set_output_scale(output, scale_120).unwrap();
        state.set_backend(Headless::with_cursor_plane(plane_size, backend_log));
        state.use_cursor_theme(vec![path], "Test", theme_size);
    });
    let output = compositor.with(|state| state.outputs()[0].number);
    (compositor, log, output, dir)
}

fn themed_with_plane(
    images: &[(u32, u32)],
    scale_120: u32,
    plane_size: (u32, u32),
) -> (Compositor, Arc<Mutex<PlaneLog>>, u64, PathBuf) {
    themed_with_plane_size(images, 16, scale_120, plane_size)
}

#[test]
fn at_scale_one_and_a_half_pointer_motion_uses_the_cursor_plane_without_drawing_a_frame() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW)], 180, (64, 64));
    compositor.pointer(100, 100);
    compositor.wait_until_still();

    let before = log.lock().unwrap().clone();
    assert!(before.frames_drawn >= 1);
    let initial = before.showing.get(&output).expect("pointer should be on cursor plane");
    assert_eq!((initial.image.width, initial.image.height), (24, 24));
    assert_eq!(initial.image.pixels[0], ARROW);
    assert_eq!(initial.hotspot, (12, 12));
    assert_eq!(initial.at, (138, 138));

    compositor.pointer(0, 0);
    compositor.wait_until_still();
    let corner = log
        .lock()
        .unwrap()
        .showing
        .get(&output)
        .cloned()
        .expect("corner on plane");
    assert_eq!(corner.at, (-12, -12));

    compositor.pointer(200, 150);
    compositor.wait_until_still();
    compositor.pointer(750, 550);
    compositor.wait_until_still();

    let after = log.lock().unwrap().clone();
    assert_eq!(
        after.frames_drawn, before.frames_drawn,
        "pointer motion at scale 1.5 drew a frame instead of moving the cursor plane"
    );
    assert!(after.plane_commits >= before.plane_commits + 3);
    assert_eq!(after.plane_uploads, before.plane_uploads);
    let shown = after.showing.get(&output).expect("pointer should stay on cursor plane");
    assert_eq!((shown.image.width, shown.image.height), (24, 24));
    assert_eq!(shown.hotspot, (12, 12));
    assert_eq!(shown.at, (1113, 813));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_scaled_cursor_plane_uses_matching_theme_size_and_updates_on_scale_and_shape_changes() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW), (24, ARROW_24)], 120, (64, 64));
    compositor.pointer(100, 100);
    compositor.wait_until_still();

    let at_one = log.lock().unwrap().showing.get(&output).cloned().unwrap();
    assert_eq!((at_one.image.width, at_one.image.height), (16, 16));
    assert_eq!(at_one.image.pixels[0], ARROW);
    assert_eq!(at_one.hotspot, (8, 8));

    compositor.with(move |state| {
        state.set_output_scale(output, 180).unwrap();
    });
    compositor.wait_until_still();

    let at_one_and_half = log.lock().unwrap().showing.get(&output).cloned().unwrap();
    assert_eq!((at_one_and_half.image.width, at_one_and_half.image.height), (24, 24));
    assert_eq!(at_one_and_half.image.pixels[0], ARROW_24);
    assert_eq!(at_one_and_half.hotspot, (12, 12));
    assert_eq!(at_one_and_half.at, (138, 138));

    let (mut client, _window, device) = window(&compositor);
    compositor.pointer(100, 100);
    client.roundtrip().unwrap();
    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();
    compositor.wait_until_still();

    let before = log.lock().unwrap().clone();
    let text = before.showing.get(&output).expect("shape cursor should use plane");
    assert_eq!((text.image.width, text.image.height), (24, 24));
    assert_eq!(text.image.pixels[0], TEXT);
    assert_eq!(text.hotspot, (12, 12));

    compositor.pointer(140, 120);
    compositor.wait_until_still();

    let after = log.lock().unwrap().clone();
    assert_eq!(after.frames_drawn, before.frames_drawn);
    assert!(after.plane_commits > before.plane_commits);
    assert_eq!(after.plane_uploads, before.plane_uploads);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn moving_across_outputs_with_different_scales_hands_off_the_cursor_plane_without_drawing() {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fulcrum-cursor-multi-output-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let cursors = dir.join("Test/cursors");
    std::fs::create_dir_all(&cursors).unwrap();
    std::fs::write(
        cursors.join("default"),
        xcursor_file_for_tests(&[(16, ARROW), (24, ARROW_24)]),
    )
    .unwrap();
    let log = Arc::new(Mutex::new(PlaneLog::default()));
    let backend_log = Arc::clone(&log);
    let path = dir.clone();
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), move |state| {
        let first = state.add_output("TEST-1", (1200, 900), 60_000);
        let second = state.add_output("TEST-2", (1200, 900), 60_000);
        state.set_output_scale(first, 120).unwrap();
        state.set_output_scale(second, 180).unwrap();
        state.set_backend(Headless::with_cursor_plane((64, 64), backend_log));
        state.use_cursor_theme(vec![path], "Test", 16);
    });
    let (first, second) = compositor.with(|state| (state.outputs()[0].number, state.outputs()[1].number));

    compositor.pointer(100, 100);
    compositor.wait_until_still();
    let before = log.lock().unwrap().clone();
    let on_first = before.showing.get(&first).expect("cursor on first output");
    assert_eq!((on_first.image.width, on_first.image.height), (16, 16));
    assert_eq!(on_first.image.pixels[0], ARROW);
    assert_eq!(on_first.at, (92, 92));
    assert!(!before.showing.contains_key(&second));

    compositor.pointer(1300, 100);
    compositor.wait_until_still();
    let handoff = log.lock().unwrap().clone();
    assert_eq!(handoff.frames_drawn, before.frames_drawn);
    assert!(!handoff.showing.contains_key(&first));
    let on_second = handoff.showing.get(&second).expect("cursor on second output");
    assert_eq!((on_second.image.width, on_second.image.height), (24, 24));
    assert_eq!(on_second.image.pixels[0], ARROW_24);
    assert_eq!(on_second.hotspot, (12, 12));
    assert_eq!(on_second.at, (138, 138));

    compositor.pointer(1400, 150);
    compositor.wait_until_still();
    let moved = log.lock().unwrap().clone();
    assert_eq!(moved.frames_drawn, before.frames_drawn);
    assert_eq!(moved.plane_uploads, handoff.plane_uploads);
    assert_eq!(moved.showing.get(&second).unwrap().at, (288, 213));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_scaled_cursor_larger_than_the_plane_still_composites() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW)], 180, (20, 20));
    compositor.pointer(100, 100);
    compositor.wait_until_still();

    let before = log.lock().unwrap().clone();
    assert!(!before.showing.contains_key(&output));

    compositor.pointer(200, 200);
    compositor.wait_until_still();
    assert!(log.lock().unwrap().frames_drawn > before.frames_drawn);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_client_cursor_surface_at_fractional_scale_still_composites() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW)], 180, (64, 64));
    let mut client = compositor.app();
    let pointer = client.listen_to_pointer().unwrap();
    let _window = client.open_toplevel("app", "test.app", (200, 100), GREEN).unwrap();
    compositor.pointer(120, 90);
    client.take_pointer_events().unwrap();
    let surface = client.create_surface().unwrap();
    let buffer = client.shm_buffer((16, 16), RED).unwrap();
    client.show(surface, Some(&buffer)).unwrap();
    client
        .request(
            pointer,
            wl_pointer::Request::SetCursor {
                serial: 0,
                surface: Some(ObjectId(surface)),
                hotspot_x: 2,
                hotspot_y: 2,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    compositor.wait_until_still();

    let before = log.lock().unwrap().clone();
    assert!(!before.showing.contains_key(&output));
    compositor.pointer(150, 95);
    compositor.wait_until_still();
    assert!(log.lock().unwrap().frames_drawn > before.frames_drawn);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn screencopy_with_cursor_at_scale_one_and_a_half_matches_composited_and_plane_position() {
    for (images, theme_size, expected_colour, expected_side, expected_hotspot, expected_at) in [
        (
            &[(16, ARROW), (24, ARROW_24)][..],
            16,
            ARROW_24,
            24,
            (12, 12),
            (138, 138),
        ),
        (&[(14, ARROW)][..], 14, ARROW, 21, (11, 11), (139, 139)),
    ] {
        let (compositor, log, output_id, dir) = themed_with_plane_size(images, theme_size, 180, (64, 64));
        compositor.pointer(100, 100);
        compositor.wait_until_still();

        let plane = log
            .lock()
            .unwrap()
            .showing
            .get(&output_id)
            .cloned()
            .expect("pointer on cursor plane");
        assert_eq!((plane.image.width, plane.image.height), (expected_side, expected_side));
        assert_eq!(plane.hotspot, expected_hotspot);
        assert_eq!(plane.at, expected_at);

        let mut client = compositor.app();
        let manager = client.bind(zwlr_screencopy_manager_v1::NAME, 1).unwrap();
        let output = client.bind("wl_output", 4).unwrap();
        let frame = client.new_id(zwlr_screencopy_frame_v1::NAME);
        client
            .request(
                manager,
                zwlr_screencopy_manager_v1::Request::CaptureOutput {
                    frame,
                    overlay_cursor: 1,
                    output: ObjectId(output),
                },
            )
            .unwrap();
        client.roundtrip().unwrap();
        assert!(client.take_event(frame.0, "buffer").is_some());

        let buffer = client.shm_buffer((1200, 900), 0).unwrap();
        client
            .request(
                frame.0,
                zwlr_screencopy_frame_v1::Request::Copy {
                    buffer: ObjectId(buffer.buffer),
                },
            )
            .unwrap();
        client.roundtrip().unwrap();
        assert!(client.take_event(frame.0, "ready").is_some());

        let mut bytes = vec![0_u8; 1200 * 900 * 4];
        assert_eq!(rustix::io::pread(&buffer.file, &mut bytes, 0).unwrap(), bytes.len());
        let captured = Image::from_shm(
            &bytes,
            0,
            1200,
            900,
            1200 * 4,
            crowbar_compositor::image::format::ARGB8888,
        );
        let composited = compositor.with(|state| {
            let number = state.outputs()[0].number;
            state.render_output_with_cursor(number).unwrap()
        });
        assert_eq!(captured.pixels, composited.pixels);

        let (x0, y0) = plane.at;
        let (x1, y1) = (x0 + plane.image.width - 1, y0 + plane.image.height - 1);
        assert_eq!(captured.pixel(x0, y0), Some(expected_colour));
        assert_eq!(captured.pixel(x1, y1), Some(expected_colour));
        assert_ne!(captured.pixel(x0 - 1, y0 - 1), Some(expected_colour));
        assert_ne!(captured.pixel(x1 + 1, y1 + 1), Some(expected_colour));
        drop(compositor);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn pressing_a_titlebar_button_keeps_the_pointing_hand() {
    let (compositor, dir) = themed();
    let (_client, _, _) = window(&compositor);
    compositor.pointer(228, 33);
    assert_eq!(screen(&compositor).pixel(228, 33), Some(0xff32_1654));
    compositor.with(|s| s.pointer_button(0x110, true, 0));
    assert_eq!(screen(&compositor).pixel(228, 33), Some(0xff32_1654));
    compositor.with(|s| s.pointer_button(0x110, false, 0));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn hovering_the_frame_and_dragging_away_keep_the_resize_shape() {
    let (compositor, dir) = themed();
    let (_client, _, _) = window(&compositor);
    compositor.pointer(247, 90);
    assert_eq!(screen(&compositor).pixel(247, 90), Some(ARROW));
    compositor.pointer(249, 90);
    assert_eq!(screen(&compositor).pixel(249, 90), Some(0xff12_3456));
    compositor.with(|s| s.pointer_button(0x110, true, 0));
    compositor.pointer(310, 140);
    assert_eq!(screen(&compositor).pixel(310, 140), Some(0xff12_3456));
    compositor.with(|s| s.pointer_button(0x110, false, 0));
    assert_eq!(screen(&compositor).pixel(310, 140), Some(ARROW));
    std::fs::remove_dir_all(dir).unwrap();
}

fn cursor_request(family: &str, size: u32) -> String {
    include_str!("../fixtures/shell-control/set_frame_style.request.json")
        .replace(
            "\"cursor_family\": \"outline\"",
            &format!("\"cursor_family\": \"{family}\""),
        )
        .replace("\"cursor_size\": 24", &format!("\"cursor_size\": {size}"))
}

#[test]
fn a_live_cursor_change_repaints_the_active_shape_once_and_respects_the_plane_limit() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW)], 180, (64, 64));
    let mut control = common::control::Control::connect(&compositor);
    let (mut client, _window, device) = window(&compositor);
    compositor.pointer(100, 100);
    client.roundtrip().unwrap();
    set_shape(&mut client, device, shape::TEXT);
    client.roundtrip().unwrap();
    let shown = || {
        compositor.wait_until_still();
        log.lock().unwrap().showing.get(&output).cloned()
    };
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(control.ask(&cursor_request("solid", 32)), ok);
    let first = shown().unwrap();
    assert_eq!(first.image.width, 48);
    assert_eq!(first.hotspot, (24, 24));
    assert_eq!(first.at, (126, 126));
    assert_eq!(first.image.pixel(24, 24), Some(0xff10_151a));
    assert_eq!(control.ask(&cursor_request("outline", 32)), ok);
    let second = shown().unwrap();
    assert_eq!(second.hotspot, first.hotspot);
    assert_eq!(second.image.pixel(24, 24), Some(0xffff_ffff));
    let settled = compositor.wait_until_still();
    let uploads = log.lock().unwrap().plane_uploads;
    assert_eq!(control.ask(&cursor_request("outline", 32)), ok);
    assert_eq!(compositor.wait_until_still(), settled);
    assert_eq!(log.lock().unwrap().plane_uploads, uploads);
    assert_eq!(control.ask(&cursor_request("duotone", 48)), ok);
    assert!(shown().is_none());
    assert_eq!(screen(&compositor).pixel(150, 150), Some(0xff94_9ca4));
    compositor.pointer(320, 260);
    assert_eq!(
        control.ask(include_str!("../fixtures/shell-control/set_theme.request.json")),
        ok
    );
    let recovered = shown().unwrap();
    assert_eq!(recovered.image.width, 36);
    assert_eq!(recovered.hotspot, (5, 3));
    assert_eq!(recovered.at, (475, 387));
    assert!(recovered.image.pixels.contains(&0xffff_ffff));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_missing_broken_or_invisible_startup_arrow_uses_the_readable_bundled_cursor() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW)], 150, (128, 128));
    compositor.pointer(100, 100);
    let shown = || {
        compositor.wait_until_still();
        log.lock().unwrap().showing.get(&output).cloned().unwrap()
    };
    let mut control = common::control::Control::connect(&compositor);
    assert_eq!(control.ask(&cursor_request("outline", 24)), r#"{"reply":"ok"}"#);
    let bundled = shown();
    let arrow = dir.join("Test/cursors/default");
    for bytes in [
        None,
        Some(b"damaged".to_vec()),
        Some(xcursor_file_for_tests(&[(24, 0)])),
    ] {
        if let Some(bytes) = bytes {
            std::fs::write(&arrow, bytes).unwrap();
        } else {
            std::fs::remove_file(&arrow).unwrap();
        }
        let path = dir.clone();
        compositor.with(move |state| state.use_cursor_theme(vec![path], "Test", 42));
        let fallback = shown();
        assert_eq!((fallback.image.width, fallback.image.height), (30, 30));
        assert_eq!(fallback.hotspot, (4, 3));
        assert_eq!(fallback.image, bundled.image);
        assert!(fallback.image.pixels.contains(&0xff10_151a));
        assert!(fallback.image.pixels.contains(&0xffff_ffff));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn losing_a_system_arrow_on_a_scale_change_preserves_a_readable_cursor_when_switching_back() {
    let (compositor, log, output, dir) = themed_with_plane(&[(16, ARROW)], 120, (128, 128));
    compositor.pointer(100, 100);
    let shown = || {
        compositor.wait_until_still();
        log.lock().unwrap().showing.get(&output).cloned().unwrap()
    };
    assert_eq!(shown().image.pixels[0], ARROW);
    std::fs::remove_file(dir.join("Test/cursors/default")).unwrap();
    for scale in [150, 360, 180, 120] {
        compositor.with(move |state| state.set_output_scale(output, scale).unwrap());
        let fallback = shown();
        let side = (scale / 5) as i32;
        assert_eq!((fallback.image.width, fallback.image.height), (side, side));
        assert_eq!(fallback.hotspot, ((3 * side + 12) / 24, (2 * side + 12) / 24));
        assert!(fallback.image.pixels.contains(&0xff10_151a));
        assert!(fallback.image.pixels.contains(&0xffff_ffff));
    }
    let _ = std::fs::remove_dir_all(dir);
}

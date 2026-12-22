use crate::common::{Compositor, OUTPUT_SIZE};
use crowbar_probe::{Client, LayerRequest};
use fulcrum_wire::{
    ObjectId,
    protocol::{
        wlr_layer_shell_unstable_v1::{zwlr_layer_shell_v1, zwlr_layer_surface_v1::anchor},
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager},
    },
};

fn region(client: &mut Client, manager: u32, output: u32, rect: (i32, i32, i32, i32)) -> u32 {
    let frame = client.new_id(frame::NAME);
    let (x, y, width, height) = rect;
    client
        .request(
            manager,
            manager::Request::CaptureOutputRegion {
                frame,
                overlay_cursor: 0,
                output: ObjectId(output),
                x,
                y,
                width,
                height,
            },
        )
        .unwrap();
    frame.0
}

#[test]
fn a_clipped_region_copies_native_pixels_at_fractional_scale() {
    let compositor = Compositor::start();
    compositor.with(|s| s.set_output_scale(s.outputs()[0].number, 150).unwrap());
    let mut client = compositor.app();
    let manager = client.bind(manager::NAME, 1).unwrap();
    let output = client.bind("wl_output", 4).unwrap();
    let _window = client
        .open_toplevel("region", "probe", (100, 100), 0xff12_3456)
        .unwrap();
    let frame = region(&mut client, manager, output, (-8, 80, 88, 8));
    client.roundtrip().unwrap();
    assert!(client.take_event(frame, "buffer").is_some());
    let buffer = client.shm_buffer((100, 10), 0).unwrap();
    client.request(manager, manager::Request::Destroy).unwrap();
    client
        .request(
            frame,
            frame::Request::Copy {
                buffer: ObjectId(buffer.buffer),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(frame, "flags").is_some());
    assert!(client.take_event(frame, "ready").is_some());
    let mut bytes = [0_u8; 4000];
    assert_eq!(rustix::io::pread(&buffer.file, &mut bytes[..], 0).unwrap(), bytes.len());
    let expected = compositor.with(|s| s.render_output(s.outputs()[0].number).unwrap());
    assert_ne!(expected.pixel(0, 100), expected.pixel(99, 100));
    for (i, pixel) in bytes.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(
            u32::from_le_bytes(*pixel),
            expected.pixel((i % 100) as i32, 100 + (i / 100) as i32).unwrap()
        );
    }
    client
        .request(
            frame,
            frame::Request::Copy {
                buffer: ObjectId(buffer.buffer),
            },
        )
        .unwrap();
    assert!(client.roundtrip().is_err());
    assert_eq!(client.error.unwrap().code, frame::error::ALREADY_USED);
}

#[test]
fn locking_between_offer_and_copy_leaves_the_destination_untouched() {
    let compositor = Compositor::start();
    let mut client = compositor.shell();
    let manager = client.bind(manager::NAME, 1).unwrap();
    let output = client.bind("wl_output", 4).unwrap();
    let first = region(&mut client, manager, output, (0, 0, 1, 1));
    let buffer = client.shm_buffer((1, 1), 0x12345678).unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(first, "buffer").is_some());
    compositor.with(|s| s.lock("test"));
    client
        .request(
            first,
            frame::Request::Copy {
                buffer: ObjectId(buffer.buffer),
            },
        )
        .unwrap();
    let second = region(&mut client, manager, output, (0, 0, 1, 1));
    client.roundtrip().unwrap();
    assert!(client.take_event(first, "failed").is_some());
    assert!(client.take_event(second, "failed").is_some());
    assert!(client.take_event(second, "buffer").is_none());
    let mut bytes = [0; 4];
    assert_eq!(rustix::io::pread(&buffer.file, &mut bytes[..], 0).unwrap(), 4);
    assert_eq!(u32::from_le_bytes(bytes), 0x12345678);
}

#[test]
fn outstanding_frames_are_bounded_per_client() {
    let compositor = Compositor::start();
    let mut client = compositor.app();
    let manager = client.bind(manager::NAME, 1).unwrap();
    let output = client.bind("wl_output", 4).unwrap();
    for _ in 0..crowbar_compositor::limits::CLIENT_SCREENCOPY_FRAMES {
        region(&mut client, manager, output, (0, 0, 1, 1));
    }
    client.roundtrip().unwrap();
    region(&mut client, manager, output, (0, 0, 1, 1));
    assert!(client.roundtrip().is_err());
    assert_eq!(
        client.error.unwrap().code,
        fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY
    );
    compositor.app().roundtrip().unwrap();
}

#[test]
#[ignore = "requires grim on the host"]
fn grim_captures_a_mapped_window_on_the_apps_socket() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let _window = app
        .open_toplevel("capture target", "probe", (300, 200), 0xff12_3456)
        .unwrap();
    app.roundtrip().unwrap();
    let result = std::process::Command::new("timeout")
        .args(["10", "grim", "-t", "ppm", "-"])
        .env("WAYLAND_DISPLAY", &compositor.parts.apps.socket)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let (w, h) = OUTPUT_SIZE;
    let header = format!("P6\n{w} {h}\n255\n");
    let rgb = result
        .stdout
        .strip_prefix(header.as_bytes())
        .expect("grim must report the native output dimensions");
    assert_eq!(rgb.len(), (w * h * 3) as usize);
    let pos = ((100 * w + 100) * 3) as usize;
    assert_eq!(&rgb[pos..pos + 3], &[0x12, 0x34, 0x56]);
}

#[test]
fn an_apps_picture_of_the_display_leaves_out_the_camera_and_what_may_show_it() {
    const CAMERA: u32 = 0xffc8_6410;
    const CARD: u32 = 0xff66_aaee;
    const BAR: u32 = 0xff22_4466;
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    for (namespace, colour, anchor) in [
        ("crowbaros-bar", BAR, anchor::TOP),
        ("crowbaros-recording-camera", CAMERA, anchor::BOTTOM),
        ("crowbaros-capture-notice", CARD, anchor::BOTTOM | anchor::RIGHT),
    ] {
        let request = LayerRequest {
            layer: zwlr_layer_shell_v1::layer::OVERLAY,
            namespace,
            size: (64, 64),
            anchor,
            exclusive_zone: 0,
            keyboard: 0,
        };
        shell.open_layer(request, colour).unwrap();
    }
    shell.roundtrip().unwrap();
    let mut client = compositor.app();
    let manager = client.bind(manager::NAME, 1).unwrap();
    let output = client.bind("wl_output", 4).unwrap();
    let (width, height) = OUTPUT_SIZE;
    let frame = region(&mut client, manager, output, (0, 0, width, height));
    client.roundtrip().unwrap();
    let picture = client.shm_buffer(OUTPUT_SIZE, 0).unwrap();
    let buffer = ObjectId(picture.buffer);
    client.request(frame, frame::Request::Copy { buffer }).unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(frame, "ready").is_some());
    let mut bytes = vec![0_u8; (width * height * 4) as usize];
    assert_eq!(
        rustix::io::pread(&picture.file, &mut bytes[..], 0).unwrap(),
        bytes.len()
    );
    let holds = |colour: u32| {
        let pixels = bytes.as_chunks::<4>().0;
        pixels
            .iter()
            .any(|pixel| u32::from_le_bytes(*pixel) << 8 == colour << 8)
    };
    for colour in [BAR, CAMERA, CARD] {
        assert!(compositor.screen(0).pixels.contains(&colour));
    }
    assert!(holds(BAR));
    assert!(!holds(CAMERA), "an app was given the camera's picture");
    assert!(
        !holds(CARD),
        "an app was given a card, whose picture may hold the camera"
    );
}

use super::*;
use crate::fulcrum::{FulcrumError, decode_base64, encode_png_with};
use fulcrum_wire::{
    ArgReader, ArgWriter, Connection, Encode, Incoming, NewId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_thread_socket_v1},
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::ext_foreign_toplevel_image_capture_source_manager_v1,
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        wayland::{wl_callback, wl_display, wl_output, wl_registry, wl_shm, wl_shm_pool},
    },
};
use rustix::io::pwrite;
use std::{
    collections::{HashMap, VecDeque},
    os::{
        fd::OwnedFd,
        unix::net::{UnixListener, UnixStream},
    },
    sync::Arc,
    time::{Duration, Instant},
};

fn context_window(id: &str, workspace: u32, thread: Option<&str>) -> crowbar_agent_context_v1::Event {
    crowbar_agent_context_v1::Event::Window {
        id: id.to_string(),
        app_id: "foot".to_string(),
        title: "t".to_string(),
        workspace,
        display: None,
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        attention: 0,
        thread: thread.map(str::to_string),
    }
}

#[test]
fn context_cache_tracks_minimized_across_snapshots_and_diffs_while_preserving_mode() {
    let mut cache = ContextCache::default();
    let window = |id: &str, title: &str, mode: u32| crowbar_agent_context_v1::Event::Window {
        id: id.to_string(),
        app_id: "foot".to_string(),
        title: title.to_string(),
        workspace: 1,
        display: Some("DP-1".to_string()),
        mode,
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        attention: 0,
        thread: None,
    };
    let minimized = |id: &str, flag: u32| crowbar_agent_context_v1::Event::WindowMinimized {
        id: id.to_string(),
        minimized: flag,
    };
    cache.apply(window("0x1", "0x1", crowbar_agent_context_v1::window_mode::FLOATING));
    cache.apply(minimized("0x1", 0));
    cache.apply(window("0x2", "0x2", crowbar_agent_context_v1::window_mode::MAXIMIZED));
    cache.apply(minimized("0x2", 1));
    cache.apply(minimized("0x3", 1));
    cache.apply(window("0x3", "0x3", crowbar_agent_context_v1::window_mode::FULLSCREEN));
    cache.apply(window("0x4", "0x4", crowbar_agent_context_v1::window_mode::TILED));
    cache.apply(crowbar_agent_context_v1::Event::Done);

    let snap = cache.to_desktop_context();
    let by_id =
        |ctx: &crate::fulcrum::DesktopContext, id: &str| ctx.windows.iter().find(|w| w.id == id).unwrap().clone();
    assert_eq!(by_id(&snap, "0x1").mode.as_deref(), Some("floating"));
    assert!(!by_id(&snap, "0x1").minimized);
    assert_eq!(by_id(&snap, "0x2").mode.as_deref(), Some("maximized"));
    assert!(by_id(&snap, "0x2").minimized);
    assert_eq!(by_id(&snap, "0x3").mode.as_deref(), Some("fullscreen"));
    assert!(by_id(&snap, "0x3").minimized);
    assert_eq!(by_id(&snap, "0x4").mode.as_deref(), Some("tiled"));
    assert!(!by_id(&snap, "0x4").minimized);

    cache.apply(minimized("0x4", 1));
    cache.apply(minimized("0x2", 0));
    cache.apply(window(
        "0x3",
        "0x3-renamed",
        crowbar_agent_context_v1::window_mode::FULLSCREEN,
    ));
    cache.apply(crowbar_agent_context_v1::Event::Done);

    let after = cache.to_desktop_context();
    assert_eq!(by_id(&after, "0x4").mode.as_deref(), Some("tiled"));
    assert!(by_id(&after, "0x4").minimized);
    assert_eq!(by_id(&after, "0x2").mode.as_deref(), Some("maximized"));
    assert!(!by_id(&after, "0x2").minimized);
    assert_eq!(by_id(&after, "0x3").title, "0x3-renamed");
    assert!(
        by_id(&after, "0x3").minimized,
        "window metadata update must preserve minimized state when window_minimized is unchanged"
    );

    let delta = crate::fulcrum::compute_delta(&snap, &after);
    assert_eq!(delta.minimized.len(), 1);
    assert_eq!(delta.minimized[0].id, "0x4");
    assert_eq!(delta.unminimized.len(), 1);
    assert_eq!(delta.unminimized[0].id, "0x2");
    assert_eq!(delta.retitled.len(), 1);
    assert_eq!(delta.retitled[0].window.id, "0x3");
    assert!(delta.retitled[0].window.minimized);
    assert!(delta.opened.is_empty());
    assert!(delta.closed.is_empty());
}

#[test]
fn context_cache_reads_the_thread_that_opened_a_window() {
    let mut cache = ContextCache::default();
    cache.apply(context_window("0x7", 0, Some("t-1")));
    cache.apply(context_window("0x1", 1, None));
    cache.apply(context_window("0x2", 1, Some("")));
    let ctx = cache.to_desktop_context();
    let find = |id: &str| ctx.windows.iter().find(|w| w.id == id).unwrap().clone();
    assert_eq!(find("0x7").thread.as_deref(), Some("t-1"));
    assert!(find("0x7").in_agent_workspace());
    assert_eq!(find("0x1").thread, None);
    assert_eq!(find("0x2").thread, None, "an empty thread is no thread");
}

#[test]
fn context_cache_computes_window_scale_from_overlapping_displays() {
    let mut cache = ContextCache::default();
    cache.apply(crowbar_agent_context_v1::Event::Display {
        name: "DP-1".into(),
        width: 3840,
        height: 2160,
        x: 0,
        y: 0,
        scale: 240,
    });
    cache.apply(crowbar_agent_context_v1::Event::Display {
        name: "DP-2".into(),
        width: 2560,
        height: 1440,
        x: 1920,
        y: 0,
        scale: 150,
    });
    cache.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x1".into(),
        app_id: "com.crowbaros.StudioSettings".into(),
        title: "Studio Settings".into(),
        workspace: 1,
        display: Some("DP-2".into()),
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 2000,
        y: 100,
        width: 980,
        height: 720,
        attention: 0,
        thread: None,
    });
    cache.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x2".into(),
        app_id: "com.crowbaros.StudioSettings".into(),
        title: "Studio Settings".into(),
        workspace: 1,
        display: Some("DP-2".into()),
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 1500,
        y: 100,
        width: 980,
        height: 720,
        attention: 0,
        thread: None,
    });
    cache.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x3".into(),
        app_id: "com.crowbaros.StudioSettings".into(),
        title: "Studio Settings".into(),
        workspace: 0,
        display: None,
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 0,
        y: 0,
        width: 980,
        height: 720,
        attention: 0,
        thread: Some("t-1".into()),
    });
    cache.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x4".into(),
        app_id: "com.crowbaros.StudioSettings".into(),
        title: "Studio Settings".into(),
        workspace: 0,
        display: Some("DP-2".into()),
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 1500,
        y: 100,
        width: 980,
        height: 720,
        attention: 0,
        thread: Some("t-2".into()),
    });
    cache.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x5".into(),
        app_id: "com.crowbaros.StudioSettings".into(),
        title: "Studio Settings".into(),
        workspace: 1,
        display: Some("DP-2".into()),
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 1500,
        y: 100,
        width: 980,
        height: 720,
        attention: 0,
        thread: Some("t-3".into()),
    });
    cache.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x6".into(),
        app_id: "com.crowbaros.StudioSettings".into(),
        title: "Studio Settings".into(),
        workspace: 0,
        display: None,
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 5000,
        y: 5000,
        width: 980,
        height: 720,
        attention: 0,
        thread: Some("t-4".into()),
    });
    assert_eq!(cache.window_scale_120("0x1"), 150);
    assert_eq!(cache.window_scale_120("0x2"), 240);
    assert_eq!(cache.window_scale_120("0x3"), 240);
    assert_eq!(cache.window_scale_120("0x4"), 150);
    assert_eq!(cache.window_scale_120("0x5"), 240);
    assert_eq!(cache.window_scale_120("0x6"), 120);
    assert_eq!(cache.window_scale_120("0x99"), 120);
}

#[test]
fn a_refusal_on_a_window_the_thread_opened_is_never_locked_or_not_shared() {
    let mut cache = ContextCache::default();
    cache.apply(context_window("0x7", 0, Some("t-1")));
    cache.apply(context_window("0x1", 1, None));
    let mut ctx = cache.to_desktop_context();
    ctx.locked = true;
    let own = CaptureTarget::Window { id: "0x7".to_string() };
    let person = CaptureTarget::Window { id: "0x1".to_string() };
    assert!(matches!(
        classify_capture_refusal(&own, Some(&ctx), Some("t-1")),
        FulcrumError::NotFound(_)
    ));
    assert_eq!(
        classify_capture_refusal(&own, Some(&ctx), Some("t-2")),
        FulcrumError::Locked
    );
    assert_eq!(
        classify_capture_refusal(&person, Some(&ctx), Some("t-1")),
        FulcrumError::Locked
    );
    ctx.locked = false;
    assert!(matches!(
        classify_capture_refusal(&own, Some(&ctx), Some("t-1")),
        FulcrumError::NotFound(_)
    ));
    assert_eq!(
        classify_capture_refusal(&own, Some(&ctx), Some("t-2")),
        FulcrumError::NotShared
    );
}

fn decode_png(bytes: &[u8]) -> (u32, u32, png::ColorType, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().expect("valid PNG header");
    let mut buf = vec![0u8; reader.output_buffer_size().expect("buffer size")];
    let info = reader.next_frame(&mut buf).expect("valid PNG frame");
    buf.truncate(info.buffer_size());
    (info.width, info.height, info.color_type, buf)
}

#[test]
fn encode_capture_unpremultiplies_argb_handles_xrgb_and_scales_above_1920() {
    let w = 2560u32;
    let h = 1440u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for px in pixels.as_chunks_mut::<4>().0 {
        px[0] = 0;
        px[1] = 0;
        px[2] = 128;
        px[3] = 128;
    }
    let frame = RawFrame {
        width: w,
        height: h,
        format: wl_shm::format::ARGB8888,
        pixels,
        title: Some("Big".into()),
        app_id: Some("editor".into()),
    };
    let encoded = encode_capture_frame(&frame, None).expect("encode 2560x1440");
    assert_eq!((encoded.width, encoded.height), (1920, 1080));
    assert_eq!(encoded.mime, "image/png");
    let png = decode_base64(&encoded.data_base64).expect("base64");
    assert_eq!(png.len(), encoded.bytes);
    let (dw, dh, color, rgba) = decode_png(&png);
    assert_eq!((dw, dh), (1920, 1080));
    assert_eq!(
        color,
        png::ColorType::Rgba,
        "transparent capture must keep alpha channel"
    );
    assert_eq!(&rgba[0..4], &[255, 0, 0, 128]);

    let xrgb = RawFrame {
        width: 4,
        height: 2,
        format: wl_shm::format::XRGB8888,
        pixels: [0x33, 0x22, 0x11, 0x00].repeat(8),
        title: None,
        app_id: None,
    };
    let enc_xrgb = encode_capture_frame(&xrgb, None).expect("encode XRGB8888");
    assert_eq!((enc_xrgb.width, enc_xrgb.height), (4, 2));
    assert_eq!(enc_xrgb.mime, "image/png");
    let (_, _, xcolor, xrgb_out) = decode_png(&decode_base64(&enc_xrgb.data_base64).unwrap());
    assert_eq!(xcolor, png::ColorType::Rgb, "opaque capture must omit alpha channel");
    assert_eq!(&xrgb_out[0..3], &[0x11, 0x22, 0x33]);
}

#[test]
fn encode_capture_omits_alpha_when_opaque_and_keeps_alpha_when_transparent() {
    let opaque_frame = RawFrame {
        width: 8,
        height: 8,
        format: wl_shm::format::ARGB8888,
        pixels: [0x10, 0x20, 0x30, 0xff].repeat(64),
        title: None,
        app_id: None,
    };
    let enc_opaque = encode_capture_frame(&opaque_frame, None).expect("encode opaque");
    assert_eq!(enc_opaque.mime, "image/png");
    let (w, h, color, data) = decode_png(&decode_base64(&enc_opaque.data_base64).unwrap());
    assert_eq!((w, h), (8, 8));
    assert_eq!(color, png::ColorType::Rgb);
    assert_eq!(data.len(), 8 * 8 * 3);
    assert_eq!(&data[0..3], &[0x30, 0x20, 0x10]);

    let mut semi_pixels = [0x10, 0x20, 0x30, 0xff].repeat(64);
    semi_pixels[3 * 4 + 3] = 0x80;
    semi_pixels[3 * 4 + 2] = 0x40;
    let semi_frame = RawFrame {
        width: 8,
        height: 8,
        format: wl_shm::format::ARGB8888,
        pixels: semi_pixels,
        title: None,
        app_id: None,
    };
    let enc_semi = encode_capture_frame(&semi_frame, None).expect("encode transparent");
    assert_eq!(enc_semi.mime, "image/png");
    let (_, _, semi_color, semi_data) = decode_png(&decode_base64(&enc_semi.data_base64).unwrap());
    assert_eq!(semi_color, png::ColorType::Rgba);
    assert_eq!(semi_data.len(), 8 * 8 * 4);
    assert_eq!(semi_data[3 * 4 + 3], 0x80);
}

#[test]
fn encode_capture_uses_png_under_budget_and_lossy_jpeg_above_budget() {
    let w = 1024u32;
    let h = 768u32;
    let mut ui_pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let colour = if y < 32 {
            [0x1a, 0x14, 0x0e, 0xff]
        } else {
            [0x12, 0x0d, 0x08, 0xff]
        };
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            ui_pixels[i..i + 4].copy_from_slice(&colour);
        }
    }
    let ui_frame = RawFrame {
        width: w,
        height: h,
        format: wl_shm::format::ARGB8888,
        pixels: ui_pixels,
        title: None,
        app_id: None,
    };
    let enc_ui = encode_capture_frame(&ui_frame, None).expect("encode UI under budget");
    assert_eq!(enc_ui.mime, "image/png", "under-budget capture must stay PNG");
    assert!(enc_ui.bytes <= CAPTURE_LOSSLESS_BUDGET_BYTES);

    let mut noise_pixels = vec![0u8; (w * h * 4) as usize];
    let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
    for px in noise_pixels.as_chunks_mut::<4>().0 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        px[0] = (rng & 0xff) as u8;
        px[1] = ((rng >> 8) & 0xff) as u8;
        px[2] = ((rng >> 16) & 0xff) as u8;
        px[3] = 0xff;
    }
    let noise_frame = RawFrame {
        width: w,
        height: h,
        format: wl_shm::format::ARGB8888,
        pixels: noise_pixels,
        title: None,
        app_id: None,
    };
    let enc_over = encode_capture_frame(&noise_frame, None).expect("encode over-budget capture");
    assert_eq!(
        enc_over.mime, "image/jpeg",
        "capture over 512 KiB lossless budget must switch to lossy JPEG"
    );
    let raw_jpeg = decode_base64(&enc_over.data_base64).expect("valid base64");
    assert_eq!(raw_jpeg.len(), enc_over.bytes);
    assert!(
        raw_jpeg.starts_with(&[0xff, 0xd8, 0xff]),
        "over-budget output must have a valid JPEG SOI header"
    );
    let enc_high_budget =
        encode_capture_frame_with_budget(&noise_frame, None, 4 * 1024 * 1024).expect("high budget PNG");
    assert_eq!(enc_high_budget.mime, "image/png");
    assert!(enc_high_budget.bytes > CAPTURE_LOSSLESS_BUDGET_BYTES);
    assert!(
        enc_over.bytes < enc_high_budget.bytes / 2,
        "JPEG encoding ({} bytes) should be much smaller than lossless PNG ({} bytes)",
        enc_over.bytes,
        enc_high_budget.bytes
    );
    let (_, _, color, _) = decode_png(&decode_base64(&enc_high_budget.data_base64).unwrap());
    assert_eq!(color, png::ColorType::Rgb);

    let mut trans_noise = noise_frame.clone();
    trans_noise.pixels[3] = 0x80;
    trans_noise.pixels[7] = 0x00;
    let enc_trans_over = encode_capture_frame(&trans_noise, None).expect("encode transparent over-budget");
    assert_eq!(enc_trans_over.mime, "image/jpeg");
    assert!(
        decode_base64(&enc_trans_over.data_base64)
            .unwrap()
            .starts_with(&[0xff, 0xd8, 0xff])
    );

    let mut grad_bgra = vec![0u8; (w * h * 4) as usize];
    let mut grad_rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let r = ((x * 3 + y * 5) & 0xff) as u8;
            let g = (((x * 7) ^ (y * 11)) & 0xff) as u8;
            let b = ((x.wrapping_mul(13).wrapping_add(y.wrapping_mul(17))) & 0xff) as u8;
            grad_bgra[i..i + 4].copy_from_slice(&[b, g, r, 0xff]);
            grad_rgb.extend_from_slice(&[r, g, b]);
        }
    }
    let fast_len = encode_png_with(
        w,
        h,
        &grad_rgb,
        png::ColorType::Rgb,
        png::Compression::Fast,
        Some(png::Filter::Sub),
    )
    .unwrap()
    .len();
    let bal_len = encode_png_with(
        w,
        h,
        &grad_rgb,
        png::ColorType::Rgb,
        png::Compression::Balanced,
        Some(png::Filter::Adaptive),
    )
    .unwrap()
    .len();
    assert!(
        bal_len < fast_len,
        "expected balanced PNG ({bal_len}) < fast PNG ({fast_len})"
    );
    let mid_budget = bal_len + (fast_len - bal_len) / 2;
    let grad_frame = RawFrame {
        width: w,
        height: h,
        format: wl_shm::format::ARGB8888,
        pixels: grad_bgra,
        title: None,
        app_id: None,
    };
    let rescued = encode_capture_frame_with_budget(&grad_frame, None, mid_budget).expect("balanced rescue");
    assert_eq!(
        rescued.mime, "image/png",
        "frame rescued by balanced adaptive PNG must stay lossless PNG"
    );
    assert_eq!(rescued.bytes, bal_len);
}

#[test]
fn encode_capture_crops_zoom_before_downscaling_at_hidpi() {
    let w = 5760u32;
    let h = 1800u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for px in pixels.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0x11, 0x22, 0xcc, 0xff]);
    }
    for y in 450..675 {
        for x in 3600..3900 {
            let i = (y as usize * w as usize + x as usize) * 4;
            pixels[i..i + 4].copy_from_slice(&[0x33, 0xaa, 0x11, 0xff]);
        }
    }
    let frame = RawFrame {
        width: w,
        height: h,
        format: wl_shm::format::ARGB8888,
        pixels,
        title: None,
        app_id: None,
    };
    let crop = LogicalCrop {
        x: 2400,
        y: 300,
        width: 200,
        height: 150,
        logical_width: 3840,
        logical_height: 1200,
    };
    let zoomed = encode_capture_frame(&frame, Some(crop)).expect("zoom crop");
    assert_eq!(
        (zoomed.width, zoomed.height),
        (300, 225),
        "zoom must preserve native 1.5x physical pixels without pre-downscaling"
    );
    let (_, _, color, rgb) = decode_png(&decode_base64(&zoomed.data_base64).unwrap());
    assert_eq!(color, png::ColorType::Rgb);
    let center = ((112 * 300 + 150) * 3) as usize;
    assert_eq!(&rgb[center..center + 3], &[0x11, 0xaa, 0x33]);

    let oob = LogicalCrop {
        x: 3700,
        y: 0,
        width: 200,
        height: 100,
        logical_width: 3840,
        logical_height: 1200,
    };
    assert!(encode_capture_frame(&frame, Some(oob)).is_err());
}

fn send_msg(conn: &mut Connection, object: u32, msg: impl Encode) {
    let mut writer = ArgWriter::default();
    let opcode = msg.opcode();
    msg.encode(&mut writer);
    let (bytes, fds) = writer.finish(object, opcode).unwrap();
    conn.queue(bytes, fds).unwrap();
    while !conn.flush().unwrap() {
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn next_msg(conn: &mut Connection) -> Option<Incoming> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(Some(msg)) = conn.next_message() {
            return Some(msg);
        }
        match conn.fill() {
            Ok(0) => {
                if Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

#[test]
fn wayland_manager_capture_client_and_off_loop_worker_roundtrip_against_fake_fulcrum() {
    let dir = std::env::temp_dir().join(format!(
        "lever-wl-test-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr_path = dir.join("agent-wl");
    let mgr_listener = UnixListener::bind(&mgr_path).unwrap();
    let thread_dir = dir.join("threads");
    std::fs::create_dir_all(&thread_dir).unwrap();

    let thread_dir_srv = thread_dir.clone();
    let server = std::thread::spawn(move || {
        let (stream, _) = mgr_listener.accept().unwrap();
        let mut conn = Connection::new(stream).unwrap();
        let mut registry_id = 0u32;
        let mut manager_id = 0u32;
        let mut child_threads = Vec::new();
        let mut sock_counter = 0u32;

        while let Some(msg) = next_msg(&mut conn) {
            let mut reader = ArgReader::new(&msg.body, conn.fds());
            if msg.header.object == DISPLAY_ID {
                match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                    wl_display::Request::GetRegistry { registry } => {
                        registry_id = registry.0;
                        send_msg(
                            &mut conn,
                            registry_id,
                            wl_registry::Event::Global {
                                name: 1,
                                interface: crowbar_agent_manager_v1::NAME.into(),
                                version: 1,
                            },
                        );
                    }
                    wl_display::Request::Sync { callback } => {
                        send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                    }
                }
            } else if msg.header.object == registry_id {
                let wl_registry::Request::Bind { id, .. } =
                    wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
                manager_id = id.id;
            } else if msg.header.object == manager_id {
                if let crowbar_agent_manager_v1::Request::CreateThreadSocket { id, thread_id } =
                    crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader).unwrap()
                {
                    sock_counter += 1;
                    let sock_path = thread_dir_srv.join(format!("t-{sock_counter}"));
                    let t_listener = UnixListener::bind(&sock_path).unwrap();
                    t_listener.set_nonblocking(true).unwrap();
                    let path_str = sock_path.to_string_lossy().into_owned();
                    send_msg(
                        &mut conn,
                        id.0,
                        crowbar_thread_socket_v1::Event::Ready { path: path_str },
                    );

                    let tid = thread_id.clone();
                    let sp = sock_path.clone();
                    child_threads.push(std::thread::spawn(move || {
                        let deadline = Instant::now() + Duration::from_secs(3);
                        let stream = loop {
                            match t_listener.accept() {
                                Ok((s, _)) => break s,
                                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                    if Instant::now() >= deadline {
                                        let _ = std::fs::remove_file(&sp);
                                        return;
                                    }
                                    std::thread::sleep(Duration::from_millis(5));
                                }
                                Err(_) => return,
                            }
                        };
                        serve_fake_thread_socket(stream, &tid);
                        let _ = std::fs::remove_file(&sp);
                    }));
                }
            } else if let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
            {
            }
        }
        for h in child_threads {
            let _ = h.join();
        }
    });

    let mut mgr = FulcrumWaylandManager::new(mgr_path.clone());
    let sock_a = mgr
        .ensure_thread_socket("t-alpha", Duration::from_secs(2))
        .expect("sock alpha");
    let sock_b = mgr
        .ensure_thread_socket("t-beta", Duration::from_secs(2))
        .expect("sock beta");
    assert_ne!(sock_a, sock_b);

    let worker = CaptureWorker::start().expect("start worker");
    let job_id = worker
        .submit(vec![CaptureSpec {
            socket_path: sock_a.clone(),
            alias_socket_path: None,
            target: CaptureTarget::Window { id: "0x2".into() },
            crop: None,
            timeout: Duration::from_secs(2),
            snapshot: None,
            damage_mode: DamageMode::OneShot,
            thread: None,
        }])
        .expect("submit job");

    let mut pfd = [libc::pollfd {
        fd: worker.fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    let polled = crate::sys::poll(&mut pfd, 3000).expect("poll capture wake pipe");
    assert!(polled > 0 && pfd[0].revents & libc::POLLIN != 0);
    let done = worker.drain();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].id, job_id);
    let CaptureOutcome::Captured(cap) = done[0].results[0].result.as_ref().expect("window capture payload") else {
        panic!("expected captured frame");
    };
    assert_eq!(cap.kind, "window");
    assert_eq!(cap.target, "0x2");
    assert_eq!(cap.title.as_deref(), Some("notes.md"));
    assert_eq!(cap.app_id.as_deref(), Some("com.crowbaros.Editor"));
    assert_eq!((cap.width, cap.height), (16, 12));
    let (_, _, color, rgb) = decode_png(&decode_base64(&cap.data_base64).unwrap());
    assert_eq!(color, png::ColorType::Rgb);
    assert_eq!(&rgb[0..3], &[0xee, 0x44, 0x22]);

    let job_b = worker
        .submit(vec![CaptureSpec {
            socket_path: sock_b.clone(),
            alias_socket_path: None,
            target: CaptureTarget::Window { id: "0x2".into() },
            crop: None,
            timeout: Duration::from_secs(2),
            snapshot: None,
            damage_mode: DamageMode::OneShot,
            thread: None,
        }])
        .unwrap();
    let _ = crate::sys::poll(&mut pfd, 3000).unwrap();
    let done_b = worker.drain();
    assert_eq!(done_b[0].id, job_b);
    assert_eq!(done_b[0].results[0].result, Err(FulcrumError::NotShared));

    mgr.destroy_thread_socket("t-alpha");
    mgr.destroy_thread_socket("t-beta");
    mgr.shutdown();
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn capture_worker_reuses_session_and_reports_unchanged_until_source_damages() {
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

    let dir = std::env::temp_dir().join(format!(
        "lever-wl-damage-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let sock_path = dir.join("thread-wl");
    let listener = UnixListener::bind(&sock_path).unwrap();
    listener.set_nonblocking(true).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let color_gen = Arc::new(AtomicU8::new(1));
    let force_stop_next = Arc::new(AtomicBool::new(false));
    let race_discarded_ready_next = Arc::new(AtomicBool::new(false));
    let title_update_next = Arc::new(AtomicBool::new(false));
    let slow_mode_next = Arc::new(AtomicBool::new(false));
    let hotplug_output_next = Arc::new(AtomicBool::new(false));
    let sessions_opened = Arc::new(AtomicUsize::new(0));

    let stop_bg = Arc::clone(&stop);
    let color_bg = Arc::clone(&color_gen);
    let force_stop_bg = Arc::clone(&force_stop_next);
    let race_bg = Arc::clone(&race_discarded_ready_next);
    let title_bg = Arc::clone(&title_update_next);
    let slow_mode_bg = Arc::clone(&slow_mode_next);
    let hotplug_bg = Arc::clone(&hotplug_output_next);
    let sessions_bg = Arc::clone(&sessions_opened);
    let server = std::thread::spawn(move || {
        let mut conns = Vec::new();
        while !stop_bg.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let stop_c = Arc::clone(&stop_bg);
                    let color_c = Arc::clone(&color_bg);
                    let force_stop_c = Arc::clone(&force_stop_bg);
                    let race_c = Arc::clone(&race_bg);
                    let title_c = Arc::clone(&title_bg);
                    let slow_mode_c = Arc::clone(&slow_mode_bg);
                    let hotplug_c = Arc::clone(&hotplug_bg);
                    let sessions_c = Arc::clone(&sessions_bg);
                    conns.push(std::thread::spawn(move || {
                        let mut conn = Connection::new(stream).unwrap();
                        let mut registry_id = 0u32;
                        let mut shm_id = 0u32;
                        let mut output_id = 0u32;
                        let mut toplevel_list_id = 0u32;
                        let mut toplevel_list_destroyed = false;
                        let mut toplevel_src_mgr = 0u32;
                        let mut cap_mgr = 0u32;
                        let mut pools: HashMap<u32, OwnedFd> = HashMap::new();
                        let mut buffers: HashMap<u32, u32> = HashMap::new();
                        let mut session_id = 0u32;
                        let mut last_sent_gen: Option<u8> = None;
                        let mut last_parked_frame: Option<u32> = None;
                        let mut frames: HashMap<u32, Option<u32>> = HashMap::new();

                        while !stop_c.load(Ordering::Relaxed) {
                            let Some(msg) = next_msg(&mut conn) else {
                                break;
                            };
                            let mut reader = ArgReader::new(&msg.body, conn.fds());
                            let obj = msg.header.object;
                            if obj == DISPLAY_ID {
                                match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                                    wl_display::Request::GetRegistry { registry } => {
                                        registry_id = registry.0;
                                        for (name, iface, ver) in [
                                            (1, wl_shm::NAME, 1),
                                            (2, ext_foreign_toplevel_list_v1::NAME, 1),
                                            (3, ext_foreign_toplevel_image_capture_source_manager_v1::NAME, 1),
                                            (4, ext_image_copy_capture_manager_v1::NAME, 1),
                                            (5, wl_output::NAME, 4),
                                        ] {
                                            send_msg(
                                                &mut conn,
                                                registry_id,
                                                wl_registry::Event::Global {
                                                    name,
                                                    interface: iface.into(),
                                                    version: ver,
                                                },
                                            );
                                        }
                                    }
                                    wl_display::Request::Sync { callback } => {
                                        send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                                    }
                                }
                            } else if obj == registry_id {
                                let wl_registry::Request::Bind { id, .. } =
                                    wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
                                match id.interface.as_str() {
                                    wl_shm::NAME => shm_id = id.id,
                                    wl_output::NAME => {
                                        output_id = id.id;
                                        send_msg(
                                            &mut conn,
                                            output_id,
                                            wl_output::Event::Mode {
                                                flags: wl_output::mode::CURRENT,
                                                width: 1920,
                                                height: 1080,
                                                refresh: 60_000,
                                            },
                                        );
                                        send_msg(&mut conn, output_id, wl_output::Event::Done);
                                    }
                                    ext_foreign_toplevel_list_v1::NAME => {
                                        let list_id = id.id;
                                        toplevel_list_id = list_id;
                                        let handle_id = 0xff00_0001;
                                        send_msg(
                                            &mut conn,
                                            list_id,
                                            ext_foreign_toplevel_list_v1::Event::Toplevel {
                                                toplevel: NewId(handle_id),
                                            },
                                        );
                                        send_msg(
                                            &mut conn,
                                            handle_id,
                                            ext_foreign_toplevel_handle_v1::Event::Identifier {
                                                identifier: "0x7".into(),
                                            },
                                        );
                                        send_msg(
                                            &mut conn,
                                            handle_id,
                                            ext_foreign_toplevel_handle_v1::Event::Title {
                                                title: "Terminal".into(),
                                            },
                                        );
                                        send_msg(
                                            &mut conn,
                                            handle_id,
                                            ext_foreign_toplevel_handle_v1::Event::AppId { app_id: "foot".into() },
                                        );
                                        send_msg(&mut conn, handle_id, ext_foreign_toplevel_handle_v1::Event::Done);
                                    }
                                    ext_foreign_toplevel_image_capture_source_manager_v1::NAME => {
                                        toplevel_src_mgr = id.id;
                                    }
                                    ext_image_copy_capture_manager_v1::NAME => cap_mgr = id.id,
                                    _ => {}
                                }
                            } else if obj == shm_id {
                                if let wl_shm::Request::CreatePool { id, fd, .. } =
                                    wl_shm::Request::decode(msg.header.opcode, &mut reader).unwrap()
                                {
                                    pools.insert(id.0, fd);
                                }
                            } else if pools.contains_key(&obj) {
                                if let Ok(wl_shm_pool::Request::CreateBuffer { id, .. }) =
                                    wl_shm_pool::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    buffers.insert(id.0, obj);
                                }
                            } else if obj == toplevel_list_id {
                                if let Ok(ext_foreign_toplevel_list_v1::Request::Destroy) =
                                    ext_foreign_toplevel_list_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    toplevel_list_destroyed = true;
                                }
                            } else if obj == toplevel_src_mgr {
                                let _ = ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(
                                    msg.header.opcode,
                                    &mut reader,
                                );
                            } else if obj == cap_mgr {
                                if let ext_image_copy_capture_manager_v1::Request::CreateSession { session, .. } =
                                    ext_image_copy_capture_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                                        .unwrap()
                                {
                                    session_id = session.0;
                                    sessions_c.fetch_add(1, Ordering::SeqCst);
                                    send_msg(
                                        &mut conn,
                                        session_id,
                                        ext_image_copy_capture_session_v1::Event::BufferSize { width: 8, height: 8 },
                                    );
                                    send_msg(
                                        &mut conn,
                                        session_id,
                                        ext_image_copy_capture_session_v1::Event::ShmFormat {
                                            format: wl_shm::format::ARGB8888,
                                        },
                                    );
                                    send_msg(&mut conn, session_id, ext_image_copy_capture_session_v1::Event::Done);
                                }
                            } else if obj == session_id {
                                if let Ok(ext_image_copy_capture_session_v1::Request::CreateFrame { frame }) =
                                    ext_image_copy_capture_session_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    frames.insert(frame.0, None);
                                }
                            } else if let Some(attached) = frames.get_mut(&obj)
                                && let Ok(req) =
                                    ext_image_copy_capture_frame_v1::Request::decode(msg.header.opcode, &mut reader)
                            {
                                match req {
                                    ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                                        *attached = Some(buffer.0);
                                    }
                                    ext_image_copy_capture_frame_v1::Request::Capture => {
                                        if race_c.swap(false, Ordering::SeqCst)
                                            && let Some(prev_fid) = last_parked_frame.take()
                                        {
                                            send_msg(
                                                &mut conn,
                                                prev_fid,
                                                ext_image_copy_capture_frame_v1::Event::Ready,
                                            );
                                            continue;
                                        }
                                        if force_stop_c.swap(false, Ordering::SeqCst) {
                                            send_msg(
                                                &mut conn,
                                                session_id,
                                                ext_image_copy_capture_session_v1::Event::Stopped,
                                            );
                                            send_msg(
                                                &mut conn,
                                                obj,
                                                ext_image_copy_capture_frame_v1::Event::Failed {
                                                    reason: ext_image_copy_capture_frame_v1::failure_reason::STOPPED,
                                                },
                                            );
                                            continue;
                                        }
                                        let cur = color_c.load(Ordering::SeqCst);
                                        if last_sent_gen == Some(cur) {
                                            if !toplevel_list_destroyed && title_c.swap(false, Ordering::SeqCst) {
                                                send_msg(
                                                    &mut conn,
                                                    0xff00_0001,
                                                    ext_foreign_toplevel_handle_v1::Event::Title {
                                                        title: "Terminal — ~/proj".into(),
                                                    },
                                                );
                                                send_msg(
                                                    &mut conn,
                                                    0xff00_0001,
                                                    ext_foreign_toplevel_handle_v1::Event::Done,
                                                );
                                            }
                                            if output_id != 0 && slow_mode_c.swap(false, Ordering::SeqCst) {
                                                send_msg(
                                                    &mut conn,
                                                    output_id,
                                                    wl_output::Event::Mode {
                                                        flags: wl_output::mode::CURRENT,
                                                        width: 1920,
                                                        height: 1080,
                                                        refresh: 20_000,
                                                    },
                                                );
                                                send_msg(&mut conn, output_id, wl_output::Event::Done);
                                            }
                                            if hotplug_c.swap(false, Ordering::SeqCst) {
                                                send_msg(
                                                    &mut conn,
                                                    registry_id,
                                                    wl_registry::Event::Global {
                                                        name: 6,
                                                        interface: wl_output::NAME.into(),
                                                        version: 4,
                                                    },
                                                );
                                            }
                                            last_parked_frame = Some(obj);
                                            continue;
                                        }
                                        last_sent_gen = Some(cur);
                                        last_parked_frame = None;
                                        let buf_id = attached.unwrap();
                                        let pool = buffers[&buf_id];
                                        let fd = &pools[&pool];
                                        let bgra = if cur == 1 {
                                            [0x10u8, 0x20, 0x30, 0xff]
                                        } else {
                                            [0x40u8, 0x80, 0xc0, 0xff]
                                        };
                                        pwrite(fd, &bgra.repeat(8 * 8), 0).unwrap();
                                        send_msg(&mut conn, obj, ext_image_copy_capture_frame_v1::Event::Ready);
                                    }
                                    ext_image_copy_capture_frame_v1::Request::Destroy => {
                                        frames.remove(&obj);
                                    }
                                    ext_image_copy_capture_frame_v1::Request::DamageBuffer { .. } => {}
                                }
                            }
                        }
                    }));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
        for h in conns {
            let _ = h.join();
        }
    });

    let worker = CaptureWorker::start().expect("start worker");
    let mut pfd = [libc::pollfd {
        fd: worker.fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    let mut run_one = |damage_mode: DamageMode| {
        worker
            .submit(vec![CaptureSpec {
                socket_path: sock_path.clone(),
                alias_socket_path: None,
                target: CaptureTarget::Window { id: "0x7".into() },
                crop: None,
                timeout: Duration::from_secs(2),
                snapshot: None,
                damage_mode,
                thread: None,
            }])
            .unwrap();
        let polled = crate::sys::poll(&mut pfd, 3000).unwrap();
        assert!(polled > 0);
        worker.drain().pop().unwrap().results.pop().unwrap().result
    };

    let CaptureOutcome::Captured(first) = run_one(DamageMode::ReuseIfUnchanged).expect("first capture") else {
        panic!("first capture must return image");
    };
    assert_eq!(first.target, "0x7");
    assert_eq!(sessions_opened.load(Ordering::SeqCst), 1);

    let CaptureOutcome::Unchanged(unchanged) = run_one(DamageMode::ReuseIfUnchanged).expect("unchanged capture") else {
        panic!("second capture without damage must return Unchanged");
    };
    assert_eq!(unchanged.kind, "window");
    assert_eq!(unchanged.target, "0x7");
    assert_eq!(unchanged.title.as_deref(), Some("Terminal"));
    assert_eq!(unchanged.app_id.as_deref(), Some("foot"));
    assert_eq!(sessions_opened.load(Ordering::SeqCst), 1);

    title_update_next.store(true, Ordering::SeqCst);
    let CaptureOutcome::Unchanged(renamed) = run_one(DamageMode::ReuseIfUnchanged).expect("renamed unchanged") else {
        panic!("renamed window without pixel damage must still return Unchanged");
    };
    assert_eq!(renamed.title.as_deref(), Some("Terminal — ~/proj"));
    assert_eq!(sessions_opened.load(Ordering::SeqCst), 1);

    slow_mode_next.store(true, Ordering::SeqCst);
    assert!(matches!(
        run_one(DamageMode::ReuseIfUnchanged),
        Ok(CaptureOutcome::Unchanged(_))
    ));
    color_gen.store(3, Ordering::SeqCst);
    let CaptureOutcome::Captured(_) = run_one(DamageMode::ReuseIfUnchanged).expect("capture at 20 Hz") else {
        panic!("damaged capture at 20 Hz must return image");
    };
    let t_before = Instant::now();
    assert!(matches!(
        run_one(DamageMode::ReuseIfUnchanged),
        Ok(CaptureOutcome::Unchanged(_))
    ));
    assert!(
        t_before.elapsed() >= Duration::from_millis(45),
        "cached session must apply updated 20 Hz pacing guard (~55 ms), took {:?}",
        t_before.elapsed()
    );
    hotplug_output_next.store(true, Ordering::SeqCst);
    assert!(matches!(
        run_one(DamageMode::ReuseIfUnchanged),
        Ok(CaptureOutcome::Captured(_))
    ));
    assert_eq!(sessions_opened.load(Ordering::SeqCst), 2);
    color_gen.store(1, Ordering::SeqCst);
    assert!(matches!(
        run_one(DamageMode::ReuseIfUnchanged),
        Ok(CaptureOutcome::Captured(_))
    ));

    let CaptureOutcome::Captured(_) = run_one(DamageMode::OneShot).expect("one-shot zoom") else {
        panic!("one-shot capture must return image");
    };
    assert!(matches!(
        run_one(DamageMode::ReuseIfUnchanged),
        Ok(CaptureOutcome::Unchanged(_))
    ));

    race_discarded_ready_next.store(true, Ordering::SeqCst);
    let CaptureOutcome::Captured(_) = run_one(DamageMode::ReuseIfUnchanged).expect("race recovery") else {
        panic!("delayed Ready on discarded probe frame must trigger fresh capture");
    };
    assert_eq!(sessions_opened.load(Ordering::SeqCst), 4);

    color_gen.store(2, Ordering::SeqCst);
    let CaptureOutcome::Captured(updated) = run_one(DamageMode::ReuseIfUnchanged).expect("damaged capture") else {
        panic!("damaged source must return new image");
    };
    let (_, _, color, rgb) = decode_png(&decode_base64(&updated.data_base64).unwrap());
    assert_eq!(color, png::ColorType::Rgb);
    assert_eq!(&rgb[0..3], &[0xc0, 0x80, 0x40]);

    force_stop_next.store(true, Ordering::SeqCst);
    let CaptureOutcome::Captured(_) = run_one(DamageMode::ReuseIfUnchanged).expect("recovery after stop") else {
        panic!("fresh session after Stopped must deliver frame");
    };

    worker.drop_socket(sock_path.clone());
    drop(worker);
    stop.store(true, Ordering::SeqCst);
    let _ = server.join();
    let _ = std::fs::remove_dir_all(&dir);
}

fn serve_fake_thread_socket(stream: UnixStream, thread_id: &str) {
    let mut conn = Connection::new(stream).unwrap();
    let mut registry_id = 0u32;
    let mut shm_id = 0u32;
    let mut toplevel_src_mgr = 0u32;
    let mut cap_mgr = 0u32;
    let mut pools: HashMap<u32, OwnedFd> = HashMap::new();
    let mut buffers: HashMap<u32, u32> = HashMap::new();
    let mut session_id = 0u32;
    let mut frame_id = 0u32;
    let mut attached_buf = 0u32;
    let mut fail_constraints_once = true;

    while let Some(msg) = next_msg(&mut conn) {
        let mut reader = ArgReader::new(&msg.body, conn.fds());
        let obj = msg.header.object;
        if obj == DISPLAY_ID {
            match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                wl_display::Request::GetRegistry { registry } => {
                    registry_id = registry.0;
                    for (name, iface) in [
                        (1, wl_shm::NAME),
                        (2, ext_foreign_toplevel_list_v1::NAME),
                        (3, ext_foreign_toplevel_image_capture_source_manager_v1::NAME),
                        (4, ext_image_copy_capture_manager_v1::NAME),
                    ] {
                        send_msg(
                            &mut conn,
                            registry_id,
                            wl_registry::Event::Global {
                                name,
                                interface: iface.into(),
                                version: 1,
                            },
                        );
                    }
                }
                wl_display::Request::Sync { callback } => {
                    send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                }
            }
        } else if obj == registry_id {
            let wl_registry::Request::Bind { id, .. } =
                wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
            match id.interface.as_str() {
                wl_shm::NAME => shm_id = id.id,
                ext_foreign_toplevel_list_v1::NAME => {
                    let list_id = id.id;
                    if thread_id == "t-alpha" {
                        let handle_id = 0xff00_0001;
                        send_msg(
                            &mut conn,
                            list_id,
                            ext_foreign_toplevel_list_v1::Event::Toplevel {
                                toplevel: NewId(handle_id),
                            },
                        );
                        send_msg(
                            &mut conn,
                            handle_id,
                            ext_foreign_toplevel_handle_v1::Event::Identifier {
                                identifier: "0x2".into(),
                            },
                        );
                        send_msg(
                            &mut conn,
                            handle_id,
                            ext_foreign_toplevel_handle_v1::Event::Title {
                                title: "notes.md".into(),
                            },
                        );
                        send_msg(
                            &mut conn,
                            handle_id,
                            ext_foreign_toplevel_handle_v1::Event::AppId {
                                app_id: "com.crowbaros.Editor".into(),
                            },
                        );
                        send_msg(&mut conn, handle_id, ext_foreign_toplevel_handle_v1::Event::Done);
                    }
                }
                ext_foreign_toplevel_image_capture_source_manager_v1::NAME => toplevel_src_mgr = id.id,
                ext_image_copy_capture_manager_v1::NAME => cap_mgr = id.id,
                _ => {}
            }
        } else if obj == shm_id {
            if let wl_shm::Request::CreatePool { id, fd, .. } =
                wl_shm::Request::decode(msg.header.opcode, &mut reader).unwrap()
            {
                pools.insert(id.0, fd);
            }
        } else if pools.contains_key(&obj) {
            if let Ok(wl_shm_pool::Request::CreateBuffer { id, .. }) =
                wl_shm_pool::Request::decode(msg.header.opcode, &mut reader)
            {
                buffers.insert(id.0, obj);
            }
        } else if obj == toplevel_src_mgr {
            let _ =
                ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(msg.header.opcode, &mut reader);
        } else if obj == cap_mgr {
            if let ext_image_copy_capture_manager_v1::Request::CreateSession { session, .. } =
                ext_image_copy_capture_manager_v1::Request::decode(msg.header.opcode, &mut reader).unwrap()
            {
                session_id = session.0;
                send_msg(
                    &mut conn,
                    session_id,
                    ext_image_copy_capture_session_v1::Event::BufferSize { width: 8, height: 8 },
                );
                send_msg(
                    &mut conn,
                    session_id,
                    ext_image_copy_capture_session_v1::Event::ShmFormat {
                        format: wl_shm::format::ARGB8888,
                    },
                );
                send_msg(&mut conn, session_id, ext_image_copy_capture_session_v1::Event::Done);
            }
        } else if obj == session_id {
            if let Ok(ext_image_copy_capture_session_v1::Request::CreateFrame { frame }) =
                ext_image_copy_capture_session_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                frame_id = frame.0;
            }
        } else if obj == frame_id
            && let Ok(req) = ext_image_copy_capture_frame_v1::Request::decode(msg.header.opcode, &mut reader)
        {
            match req {
                ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => attached_buf = buffer.0,
                ext_image_copy_capture_frame_v1::Request::Capture => {
                    if fail_constraints_once {
                        fail_constraints_once = false;
                        send_msg(
                            &mut conn,
                            session_id,
                            ext_image_copy_capture_session_v1::Event::BufferSize { width: 16, height: 12 },
                        );
                        send_msg(&mut conn, session_id, ext_image_copy_capture_session_v1::Event::Done);
                        send_msg(
                            &mut conn,
                            frame_id,
                            ext_image_copy_capture_frame_v1::Event::Failed {
                                reason: ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                            },
                        );
                    } else {
                        let pool = buffers[&attached_buf];
                        let fd = &pools[&pool];
                        let pixels = [0x22u8, 0x44, 0xee, 0xff].repeat(16 * 12);
                        pwrite(fd, &pixels, 0).unwrap();
                        send_msg(&mut conn, frame_id, ext_image_copy_capture_frame_v1::Event::Ready);
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn disconnected_starts_share_one_reconnect_attempt_when_fulcrum_does_not_answer() {
    let path = std::env::temp_dir().join(format!("lever-reconnect-{}", crate::sys::random_hex(8)));
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut mgr = FulcrumWaylandManager::new(path.clone());
    let interval = Duration::from_secs(2);
    for tid in ["one", "two", "three"] {
        assert!(mgr.poll_thread_socket(tid, Duration::from_secs(1)).is_pending());
        assert!(!mgr.reconnect_if_needed(Duration::from_millis(20), interval, false));
    }
    assert!(listener.accept().is_ok());
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    assert!(
        mgr.next_reconnect_wait(interval)
            .is_some_and(|wait| !wait.is_zero() && wait < Duration::from_secs(1))
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn refused_thread_socket_keeps_manager_connection_and_destroys_refused_object() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let dir = std::env::temp_dir().join(format!(
        "lever-wl-refuse-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr_path = dir.join("mgr");
    let t1_path = dir.join("t1");
    let t3_path = dir.join("t3");
    let t_slow_path = dir.join("t-slow");
    std::fs::write(&t1_path, b"").unwrap();
    std::fs::write(&t3_path, b"").unwrap();
    std::fs::write(&t_slow_path, b"").unwrap();
    let mgr_listener = std::os::unix::net::UnixListener::bind(&mgr_path).unwrap();

    let connects = Arc::new(AtomicUsize::new(0));
    let destroyed_refused = Arc::new(AtomicUsize::new(0));
    let destroyed_timed_out = Arc::new(AtomicUsize::new(0));
    let connects_bg = Arc::clone(&connects);
    let destroyed_bg = Arc::clone(&destroyed_refused);
    let destroyed_timeout_bg = Arc::clone(&destroyed_timed_out);
    let t1_str = t1_path.to_string_lossy().into_owned();
    let t3_str = t3_path.to_string_lossy().into_owned();
    let t_slow_str = t_slow_path.to_string_lossy().into_owned();
    let (release, delayed) = std::sync::mpsc::channel();
    let (resume, stalled) = std::sync::mpsc::channel();

    let server = std::thread::spawn(move || {
        let (stream, _) = mgr_listener.accept().unwrap();
        connects_bg.fetch_add(1, Ordering::SeqCst);
        let mut conn = Connection::new(stream).unwrap();
        let mut mgr_id = 0u32;
        let mut reg_id = 0u32;
        let mut refused_obj_id = 0u32;
        let mut timed_out_obj_id = 0u32;
        let mut cancelled = 0;
        let mut ended = false;
        let mut opening = None;
        while let Some(msg) = next_msg(&mut conn) {
            let mut reader = ArgReader::new(&msg.body, conn.fds());
            let obj = msg.header.object;
            if obj == 1 {
                if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                    match req {
                        wl_display::Request::Sync { callback } => {
                            send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                        }
                        wl_display::Request::GetRegistry { registry } => {
                            reg_id = registry.0;
                            send_msg(
                                &mut conn,
                                reg_id,
                                wl_registry::Event::Global {
                                    name: 1,
                                    interface: crowbar_agent_manager_v1::NAME.to_string(),
                                    version: 1,
                                },
                            );
                        }
                    }
                }
            } else if obj == reg_id {
                if let Ok(wl_registry::Request::Bind { id, .. }) =
                    wl_registry::Request::decode(msg.header.opcode, &mut reader)
                {
                    mgr_id = id.id;
                }
            } else if obj == mgr_id {
                let Ok(request) = crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader) else {
                    continue;
                };
                if let crowbar_agent_manager_v1::Request::EndTurn { thread_id } = &request {
                    assert_eq!(thread_id, "t-cancel");
                    assert!(opening.is_some());
                    ended = true;
                }
                if let crowbar_agent_manager_v1::Request::CreateThreadSocket { id, thread_id } = request {
                    match thread_id.as_str() {
                        "t-1" => send_msg(
                            &mut conn,
                            id.0,
                            crowbar_thread_socket_v1::Event::Ready { path: t1_str.clone() },
                        ),
                        "t-2-over-limit" => {
                            refused_obj_id = id.0;
                            send_msg(
                                &mut conn,
                                id.0,
                                crowbar_thread_socket_v1::Event::Failed {
                                    reason: "thread socket limit reached".to_string(),
                                },
                            );
                        }
                        "t-slow" => {
                            timed_out_obj_id = id.0;
                            std::thread::sleep(Duration::from_millis(120));
                            send_msg(
                                &mut conn,
                                id.0,
                                crowbar_thread_socket_v1::Event::Ready {
                                    path: t_slow_str.clone(),
                                },
                            );
                        }
                        "t-3" => {
                            delayed.recv_timeout(Duration::from_secs(3)).unwrap();
                            send_msg(
                                &mut conn,
                                id.0,
                                crowbar_thread_socket_v1::Event::Ready { path: t3_str.clone() },
                            );
                            stalled.recv_timeout(Duration::from_secs(3)).unwrap();
                        }
                        "t-cancel" => assert!(opening.replace(id.0).is_none()),
                        _ => {}
                    }
                }
            } else if obj == refused_obj_id
                && let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                    crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                destroyed_bg.fetch_add(1, Ordering::SeqCst);
            } else if obj == timed_out_obj_id
                && let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                    crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                destroyed_timeout_bg.fetch_add(1, Ordering::SeqCst);
            } else if opening == Some(obj)
                && let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                    crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                opening = None;
                cancelled += 1;
            }
        }
        assert!(ended);
        assert_eq!(opening, None);
        cancelled
    });

    let mut mgr = FulcrumWaylandManager::new(mgr_path);
    let timeout = Duration::from_secs(2);
    mgr.try_connect(timeout);
    assert!(mgr.poll_thread_socket("t-1", timeout).is_pending());
    assert!(!mgr.socket_wait("t-1").is_zero());
    let refused = mgr.ensure_thread_socket("t-2-over-limit", timeout);
    assert!(refused.is_err(), "t-2 must fail with refusal");

    assert_eq!(mgr.ensure_thread_socket("t-1", timeout).unwrap(), t1_path);
    mgr.cancel_socket_request("t-1");
    assert_eq!(mgr.thread_socket_path("t-1"), Some(t1_path.clone()));
    assert_eq!(
        mgr.poll_thread_socket("t-1", timeout),
        std::task::Poll::Ready(Ok(t1_path.clone()))
    );

    let poll_socket = |mgr: &mut FulcrumWaylandManager, tid: &str, wait: Duration| {
        let deadline = Instant::now() + timeout;
        assert!(mgr.poll_thread_socket(tid, wait).is_pending());
        loop {
            if let std::task::Poll::Ready(reply) = mgr.poll_thread_socket(tid, wait) {
                return reply;
            }
            assert!(Instant::now() < deadline, "socket request for {tid} did not settle");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    assert!(
        poll_socket(&mut mgr, "t-2-over-limit", timeout)
            .unwrap_err()
            .contains("thread socket limit reached")
    );
    assert!(
        poll_socket(&mut mgr, "t-slow", Duration::from_millis(40))
            .unwrap_err()
            .contains("Timed out")
    );

    let timed_out = mgr.ensure_thread_socket("t-slow", Duration::from_millis(40));
    assert!(timed_out.is_err(), "t-slow must fail with timeout");

    assert_eq!(
        mgr.ensure_thread_socket("t-1", Duration::from_secs(2)).unwrap(),
        t1_path
    );
    assert!(mgr.poll_thread_socket("t-3", timeout).is_pending());
    assert!(
        mgr.ensure_thread_socket("t-3", Duration::from_millis(10))
            .unwrap_err()
            .contains("Timed out")
    );
    assert!(!mgr.socket_wait("t-3").is_zero());
    release.send(()).unwrap();
    assert_eq!(mgr.ensure_thread_socket("t-3", timeout).unwrap(), t3_path);
    assert_eq!(
        mgr.poll_thread_socket("t-3", timeout),
        std::task::Poll::Ready(Ok(t3_path))
    );
    let mut requests = 0;
    while !mgr.wants_write() {
        assert!(requests < 100_000);
        assert!(mgr.poll_thread_socket("t-cancel", Duration::from_secs(1)).is_pending());
        mgr.cancel_socket_request("t-cancel");
        requests += 1;
    }
    assert!(mgr.poll_thread_socket("t-cancel", timeout).is_pending());
    let asked = Instant::now();
    assert!(mgr.end_turn("t-cancel", Duration::from_secs(1)));
    mgr.cancel_socket_request("t-cancel");
    requests += 1;
    assert!(asked.elapsed() < Duration::from_millis(500));
    assert!(
        mgr.next_reconnect_wait(timeout)
            .is_some_and(|wait| wait <= Duration::from_secs(1))
    );
    resume.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while mgr.wants_write() {
        assert!(Instant::now() < deadline);
        mgr.drain_events();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(mgr.thread_socket_path("t-1"), Some(t1_path));
    assert_eq!(mgr.next_reconnect_wait(timeout), None);
    mgr.shutdown();
    assert_eq!(server.join().unwrap(), requests);

    assert_eq!(
        connects.load(Ordering::SeqCst),
        1,
        "refusal or timeout must NOT drop and reconnect the manager connection"
    );
    assert_eq!(
        destroyed_refused.load(Ordering::SeqCst),
        2,
        "Lever must destroy refused crowbar_thread_socket_v1 object"
    );
    assert_eq!(
        destroyed_timed_out.load(Ordering::SeqCst),
        2,
        "Lever must destroy timed-out crowbar_thread_socket_v1 object to avoid leaking slots"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn expected_window_capture_pixel_size_matches_fulcrum_and_detects_resize() {
    assert_eq!(expected_window_capture_pixel_size(800, 600, 120), (800, 600));
    assert_eq!(expected_window_capture_pixel_size(800, 600, 180), (1200, 900));
    assert_ne!(expected_window_capture_pixel_size(800, 600, 180), (600, 450));
    assert_eq!(expected_window_capture_pixel_size(4000, 2000, 240), (4096, 2048));
}

#[test]
fn reconnecting_advances_the_generation_and_preserves_the_socket_deadline() {
    let dir = std::env::temp_dir().join(format!(
        "lever-wl-gen-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr_path = dir.join("mgr");
    let listener = std::os::unix::net::UnixListener::bind(&mgr_path).unwrap();

    let server = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            let mut conn = Connection::new(stream).unwrap();
            let mut reg_id = 0u32;
            let mut manager = 0u32;
            while let Some(msg) = next_msg(&mut conn) {
                let mut reader = ArgReader::new(&msg.body, conn.fds());
                let obj = msg.header.object;
                if obj == 1 {
                    if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                        match req {
                            wl_display::Request::Sync { callback } => {
                                send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                send_msg(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_manager_v1::NAME.to_string(),
                                        version: 1,
                                    },
                                );
                            }
                        }
                    }
                } else if obj == reg_id
                    && let Ok(wl_registry::Request::Bind { id, .. }) =
                        wl_registry::Request::decode(msg.header.opcode, &mut reader)
                {
                    manager = id.id;
                } else if obj == manager && attempt == 0 {
                    assert!(matches!(
                        crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader),
                        Ok(crowbar_agent_manager_v1::Request::CreateThreadSocket { .. })
                    ));
                    break;
                }
            }
        }
    });

    let mut mgr = FulcrumWaylandManager::new(mgr_path);
    assert_eq!(mgr.reconnect_generation(), 0);
    mgr.try_connect(Duration::from_secs(2));
    let gen1 = mgr.reconnect_generation();
    assert!(gen1 > 0, "initial connect must advance reconnect_generation");

    let timeout = Duration::from_secs(2);
    assert!(mgr.poll_thread_socket("t", timeout).is_pending());
    let deadline = Instant::now() + timeout;
    while mgr.is_connected() {
        assert!(Instant::now() < deadline);
        mgr.drain_events();
        std::thread::sleep(Duration::from_millis(1));
    }
    let remaining = mgr.socket_wait("t");
    assert!(mgr.reconnect_if_needed(Duration::from_secs(2), Duration::ZERO, true));
    assert!(
        mgr.reconnect_generation() > gen1,
        "reconnecting after Fulcrum restart must advance reconnect_generation"
    );
    assert!(mgr.poll_thread_socket("t", Duration::from_secs(10)).is_pending());
    let wait = mgr.socket_wait("t");
    assert!(!wait.is_zero() && wait <= remaining);
    mgr.shutdown();
    server.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_pushed_context_is_read_without_asking_fulcrum_and_a_turn_ends_without_its_answer() {
    let dir = std::env::temp_dir().join(format!(
        "lever-wl-pushed-{}-{}",
        std::process::id(),
        crate::sys::random_hex(4)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mgr_path = dir.join("mgr");
    let listener = UnixListener::bind(&mgr_path).unwrap();
    let (go, step) = std::sync::mpsc::channel::<()>();
    let (wrote, written) = std::sync::mpsc::channel::<()>();

    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut conn = Connection::new(stream).unwrap();
        let mut reg_id = 0u32;
        let mut ctx_id = 0u32;
        while let Some(msg) = next_msg(&mut conn) {
            let mut reader = ArgReader::new(&msg.body, conn.fds());
            let obj = msg.header.object;
            if obj == 1 {
                match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                    wl_display::Request::Sync { callback } => {
                        send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                    }
                    wl_display::Request::GetRegistry { registry } => {
                        reg_id = registry.0;
                        for (name, interface) in
                            [(1, crowbar_agent_manager_v1::NAME), (2, crowbar_agent_context_v1::NAME)]
                        {
                            send_msg(
                                &mut conn,
                                reg_id,
                                wl_registry::Event::Global {
                                    name,
                                    interface: interface.to_string(),
                                    version: 1,
                                },
                            );
                        }
                    }
                }
            } else if obj == reg_id
                && let Ok(wl_registry::Request::Bind { id, .. }) =
                    wl_registry::Request::decode(msg.header.opcode, &mut reader)
                && id.interface == crowbar_agent_context_v1::NAME
            {
                ctx_id = id.id;
                send_msg(
                    &mut conn,
                    ctx_id,
                    crowbar_agent_context_v1::Event::State {
                        workspace: 3,
                        active_window: Some("0x1".to_string()),
                        locked: 0,
                        pointer_display: None,
                    },
                );
                send_msg(&mut conn, ctx_id, context_window("0x1", 3, None));
                wrote.send(()).unwrap();
                break;
            }
        }
        step.recv().unwrap();
        send_msg(&mut conn, ctx_id, crowbar_agent_context_v1::Event::Done);
        step.recv().unwrap();
        send_msg(&mut conn, ctx_id, context_window("0x2", 3, None));
        wrote.send(()).unwrap();
        step.recv().unwrap();
        send_msg(&mut conn, ctx_id, crowbar_agent_context_v1::Event::Done);
        step.recv().unwrap();
        conn
    });

    let mut mgr = FulcrumWaylandManager::new(mgr_path);
    mgr.try_connect(Duration::from_secs(2));
    assert!(mgr.is_connected());
    let drained_until = |mgr: &mut FulcrumWaylandManager, met: &dyn Fn(&FulcrumWaylandManager) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            mgr.drain_events();
            if met(mgr) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    };

    written.recv().unwrap();
    mgr.drain_events();
    assert!(
        mgr.cached_snapshot().is_none(),
        "a context Fulcrum has not finished sending is not read"
    );

    go.send(()).unwrap();
    assert!(drained_until(&mut mgr, &|m| m.cached_snapshot().is_some()));
    let ctx = mgr.cached_snapshot().unwrap();
    assert_eq!(ctx.workspace, 3);
    assert_eq!(ctx.windows.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["0x1"]);

    go.send(()).unwrap();
    written.recv().unwrap();
    mgr.drain_events();
    assert_eq!(
        mgr.cached_snapshot().unwrap().windows.len(),
        1,
        "a batch Fulcrum has not finished is not read"
    );
    go.send(()).unwrap();
    assert!(drained_until(&mut mgr, &|m| {
        m.cached_snapshot().is_some_and(|c| c.windows.len() == 2)
    }));

    let asked = Instant::now();
    assert!(mgr.end_turn("thread-1", Duration::from_secs(2)));
    assert!(
        asked.elapsed() < Duration::from_millis(500),
        "ending a turn waited on a Fulcrum that does not answer: {:?}",
        asked.elapsed()
    );
    assert!(mgr.is_connected());

    go.send(()).unwrap();
    let peer = server.join().unwrap();
    assert!(mgr.cached_snapshot().is_some());
    peer.stream().shutdown(std::net::Shutdown::Both).unwrap();
    assert!(
        mgr.cached_snapshot().is_none(),
        "a connection Fulcrum closed gives no context"
    );
    mgr.shutdown();

    let mut away = FulcrumWaylandManager::new(dir.join("missing"));
    assert!(away.end_turn("thread-1", Duration::from_secs(2)));
    assert!(!away.is_connected(), "ending a turn does not connect to Fulcrum");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn refresh_tree_watch_scales_emits_updated_watch_when_display_scale_changes() {
    let mut context = ContextCache::default();
    context.apply(crowbar_agent_context_v1::Event::Display {
        name: "DP-1".into(),
        width: 1920,
        height: 1080,
        x: 0,
        y: 0,
        scale: 120,
    });
    context.apply(crowbar_agent_context_v1::Event::Window {
        id: "0x1".into(),
        app_id: "studio-settings".into(),
        title: "Studio Settings".into(),
        workspace: 1,
        display: Some("DP-1".into()),
        mode: crowbar_agent_context_v1::window_mode::FLOATING,
        x: 100,
        y: 100,
        width: 980,
        height: 720,
        attention: 0,
        thread: None,
    });
    context.apply(crowbar_agent_context_v1::Event::Done);

    let watch = crate::tree::bridge::Watch {
        window_id: "0x1".into(),
        pid: 42,
        title: "Studio Settings".into(),
        alike: 1,
        geometry: (0, 0, 980, 720),
        surface: (980, 720),
        scale_120: context.window_scale_120("0x1"),
    };
    assert_eq!(watch.scale_120, 120);

    let mut watches = HashMap::from([("0x1".to_string(), watch)]);
    let mut events = VecDeque::new();

    refresh_tree_watch_scales(&context, &mut watches, &mut events);
    assert!(events.is_empty());

    context.apply(crowbar_agent_context_v1::Event::Display {
        name: "DP-1".into(),
        width: 1920,
        height: 1080,
        x: 0,
        y: 0,
        scale: 180,
    });
    context.apply(crowbar_agent_context_v1::Event::Done);
    refresh_tree_watch_scales(&context, &mut watches, &mut events);

    assert_eq!(events.len(), 1);
    match events.pop_front().unwrap() {
        TreeBridgeEvent::Watch(updated) => {
            assert_eq!(updated.window_id, "0x1");
            assert_eq!(updated.scale_120, 180);
        }
        other => panic!("expected updated Watch event, got {other:?}"),
    }
    assert_eq!(watches["0x1"].scale_120, 180);

    refresh_tree_watch_scales(&context, &mut watches, &mut events);
    assert!(events.is_empty());
}

#[test]
fn manager_binds_agent_context_v1_and_v2_and_decodes_window_minimized() {
    for offered_version in [1u32, crowbar_agent_context_v1::VERSION] {
        let dir = std::env::temp_dir().join(format!(
            "lever-wl-ctx-v{offered_version}-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mgr_path = dir.join("mgr");
        let listener = UnixListener::bind(&mgr_path).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut conn = Connection::new(stream).unwrap();
            let mut reg_id = 0u32;
            let mut ctx_id = 0u32;
            let mut bound_version = 0u32;
            while let Some(msg) = next_msg(&mut conn) {
                let mut reader = ArgReader::new(&msg.body, conn.fds());
                let obj = msg.header.object;
                if obj == 1 {
                    if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                        match req {
                            wl_display::Request::Sync { callback } => {
                                send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                send_msg(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_manager_v1::NAME.to_string(),
                                        version: 1,
                                    },
                                );
                                send_msg(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 2,
                                        interface: crowbar_agent_context_v1::NAME.to_string(),
                                        version: offered_version,
                                    },
                                );
                            }
                        }
                    }
                } else if obj == reg_id {
                    if let Ok(wl_registry::Request::Bind { id, .. }) =
                        wl_registry::Request::decode(msg.header.opcode, &mut reader)
                        && id.interface == crowbar_agent_context_v1::NAME
                    {
                        ctx_id = id.id;
                        bound_version = id.version;
                        send_msg(
                            &mut conn,
                            ctx_id,
                            crowbar_agent_context_v1::Event::State {
                                workspace: 1,
                                active_window: None,
                                locked: 0,
                                pointer_display: None,
                            },
                        );
                        send_msg(
                            &mut conn,
                            ctx_id,
                            crowbar_agent_context_v1::Event::Window {
                                id: "0x5".into(),
                                app_id: "foot".into(),
                                title: "shell".into(),
                                workspace: 1,
                                display: Some("DP-1".into()),
                                mode: crowbar_agent_context_v1::window_mode::MAXIMIZED,
                                x: 0,
                                y: 24,
                                width: 1280,
                                height: 700,
                                attention: 0,
                                thread: None,
                            },
                        );
                        if bound_version >= 2 {
                            send_msg(
                                &mut conn,
                                ctx_id,
                                crowbar_agent_context_v1::Event::WindowMinimized {
                                    id: "0x5".into(),
                                    minimized: 1,
                                },
                            );
                        }
                        send_msg(&mut conn, ctx_id, crowbar_agent_context_v1::Event::Done);
                    }
                } else if obj == ctx_id
                    && let Ok(crowbar_agent_context_v1::Request::Refresh) =
                        crowbar_agent_context_v1::Request::decode(msg.header.opcode, &mut reader)
                {
                    send_msg(&mut conn, ctx_id, crowbar_agent_context_v1::Event::Done);
                }
            }
            bound_version
        });

        let mut mgr = FulcrumWaylandManager::new(mgr_path);
        let snap = mgr
            .fetch_snapshot(Duration::from_secs(2))
            .expect("snapshot over agent context");
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].id, "0x5");
        assert_eq!(snap.windows[0].mode.as_deref(), Some("maximized"));
        assert_eq!(snap.windows[0].minimized, offered_version >= 2);

        mgr.shutdown();
        let bound_version = server.join().unwrap();
        assert_eq!(bound_version, offered_version);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

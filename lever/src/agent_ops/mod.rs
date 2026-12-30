//! Thread-socket Wayland client for `crowbar_agent_ops_v1` (input ops and
//! raw-descriptor clipboard / primary selection reads) and clipboard PNG
//! validation/bounding inside Lever (CrowbarOS #540).

mod clipboard;
mod input;

#[cfg(test)]
pub(crate) use clipboard::decode_and_bound_png;
pub(crate) use clipboard::{read_clipboard_on_socket, read_selection_on_socket};
pub(crate) use input::PendingDrawWait;
pub use input::{ThreadInputOp, send_input_op_on_socket, send_input_op_with_pump};

use crate::{
    fulcrum::FulcrumError,
    wayland::{DISPLAY_ID, RawWayland, WireError},
};
use fulcrum_wire::{
    NewId,
    protocol::{crowbar_agent_v1::crowbar_agent_ops_v1, wayland::wl_display},
};
use std::{path::Path, time::Instant};

pub(crate) fn connect_thread_ops(socket_path: &Path, deadline: Instant) -> Result<(RawWayland, u32), FulcrumError> {
    let mut raw = RawWayland::connect(socket_path, deadline).map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    let sync_id = raw.alloc_id();
    raw.send(
        DISPLAY_ID,
        wl_display::Request::Sync {
            callback: NewId(sync_id),
        },
        deadline,
    )
    .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
        else {
            return Err(FulcrumError::Unavailable(
                "Timed out waiting for thread Wayland socket registry.".to_string(),
            ));
        };
        if msg.header.object == sync_id {
            break;
        }
    }
    let ops_id = raw
        .bind_global(crowbar_agent_ops_v1::NAME, crowbar_agent_ops_v1::VERSION, deadline)
        .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
    Ok((raw, ops_id))
}

pub(crate) fn map_wire_send_error(err: WireError) -> FulcrumError {
    match err {
        WireError::MessageTooLong => FulcrumError::InvalidRequest(err.to_string()),
        other => FulcrumError::Unavailable(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fulcrum::ClipboardPayload;
    use clipboard::{PNG_MIME, encode_rgba_png_with, truncate_utf8};
    use fulcrum_wire::ArgReader;
    use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_clipboard_read_v1, crowbar_agent_op_v1};
    use std::{io::Cursor, time::Duration};

    #[test]
    fn utf8_truncation_respects_multibyte_boundaries() {
        let s = "🦀🦀".as_bytes().to_vec();
        let (text, truncated) = truncate_utf8(s, 6, true).unwrap();
        assert!(truncated);
        assert_eq!(text, "🦀");

        let exact = "hello".as_bytes().to_vec();
        let (text, truncated) = truncate_utf8(exact, 5, false).unwrap();
        assert!(!truncated);
        assert_eq!(text, "hello");

        assert!(truncate_utf8(vec![0xff, 0xfe, b'a'], 10, false).is_err());
    }

    #[test]
    fn decode_and_bound_png_rejects_corrupt_and_downscales_oversized() {
        let fake = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        assert!(decode_and_bound_png(fake).is_err());

        let small_rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
        let small = encode_rgba_png_with(&small_rgba, 2, 2, png::Compression::Fast).unwrap();
        assert_eq!(decode_and_bound_png(&small).unwrap(), small);

        let truncated_tail = &small[..small.len() - 4];
        assert!(
            decode_and_bound_png(truncated_tail).is_err(),
            "PNG with truncated IEND tail must be rejected"
        );

        let mut gray_small = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_small, 2, 2);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[10, 80, 160, 240])
                .unwrap();
        }
        assert_eq!(decode_and_bound_png(&gray_small).unwrap(), gray_small);

        let mut gray_big = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut gray_big, 2400, 1200);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(png::Compression::Fast);
            enc.write_header()
                .unwrap()
                .write_image_data(&vec![128u8; 2400 * 1200])
                .unwrap();
        }
        let gray_bounded = decode_and_bound_png(&gray_big).unwrap();
        let gray_reader = png::Decoder::new(Cursor::new(&gray_bounded)).read_info().unwrap();
        assert_eq!(gray_reader.info().width, 1920);
        assert_eq!(gray_reader.info().height, 960);

        let big_w = 2400u32;
        let big_h = 1200u32;
        let big_rgba = vec![0x40u8; (big_w * big_h * 4) as usize];
        let big_png = encode_rgba_png_with(&big_rgba, big_w, big_h, png::Compression::Fast).unwrap();
        let bounded = decode_and_bound_png(&big_png).unwrap();
        let reader = png::Decoder::new(Cursor::new(&bounded)).read_info().unwrap();
        assert_eq!(reader.info().width, 1920);
        assert_eq!(reader.info().height, 960);
    }

    fn wl_send(conn: &mut fulcrum_wire::Connection, object: u32, msg: impl fulcrum_wire::Encode) {
        let mut w = fulcrum_wire::ArgWriter::default();
        let op = msg.opcode();
        msg.encode(&mut w);
        let (bytes, fds) = w.finish(object, op).unwrap();
        conn.queue(bytes, fds).unwrap();
        while !conn.flush().unwrap() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wl_next(conn: &mut fulcrum_wire::Connection, timeout: Duration) -> Option<fulcrum_wire::Incoming> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(msg) = conn.next_message().unwrap() {
                return Some(msg);
            }
            if conn.fill().ok()? > 0 {
                continue;
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn unconfirmed_revoke_drops_wayland_connection_fail_closed_and_reconnects() {
        use crate::wayland::FulcrumWaylandManager;
        use fulcrum_wire::protocol::{
            crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1},
            wayland::{wl_callback, wl_display, wl_registry},
        };
        use std::os::unix::net::UnixListener;

        let sock = std::path::PathBuf::from(format!("/tmp/lever-wl-revoke-fail-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let handshake = |stream: std::os::unix::net::UnixStream| {
                let mut conn = fulcrum_wire::Connection::new(stream).unwrap();
                let mut mgr_id = 0u32;
                let mut ctx_id = 0u32;
                let mut reg_id = 0u32;
                while mgr_id == 0 || ctx_id == 0 {
                    let msg = wl_next(&mut conn, Duration::from_secs(20)).unwrap();
                    let mut r = ArgReader::new(&msg.body, conn.fds());
                    if msg.header.object == 1 {
                        match wl_display::Request::decode(msg.header.opcode, &mut r).unwrap() {
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                wl_send(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_manager_v1::NAME.into(),
                                        version: 1,
                                    },
                                );
                                wl_send(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 2,
                                        interface: crowbar_agent_context_v1::NAME.into(),
                                        version: crowbar_agent_context_v1::VERSION,
                                    },
                                );
                            }
                            wl_display::Request::Sync { callback } => {
                                wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                        }
                    } else if msg.header.object == reg_id {
                        let wl_registry::Request::Bind { name, id } =
                            wl_registry::Request::decode(msg.header.opcode, &mut r).unwrap();
                        if name == 1 {
                            mgr_id = id.id;
                        } else if name == 2 {
                            ctx_id = id.id;
                        }
                    }
                }
                (conn, mgr_id)
            };

            let (stream1, _) = listener.accept().unwrap();
            let (mut conn1, mgr1) = handshake(stream1);
            let mut saw_revoke = false;
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                if let Some(msg) = wl_next(&mut conn1, Duration::from_millis(50)) {
                    if msg.header.object == mgr1 {
                        let mut r = ArgReader::new(&msg.body, conn1.fds());
                        if matches!(
                            crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut r),
                            Ok(crowbar_agent_manager_v1::Request::RevokeThreadShares { .. })
                        ) {
                            saw_revoke = true;
                        }
                    }
                } else if saw_revoke {
                    break;
                }
            }
            assert!(saw_revoke);
            let (stream2, _) = listener.accept().unwrap();
            let (_conn2, _) = handshake(stream2);
        });

        let mut mgr = FulcrumWaylandManager::new(sock.clone());
        mgr.revoke_reconnect = Duration::from_secs(20);
        mgr.try_connect(Duration::from_secs(20));
        assert!(!mgr.revoke_thread_shares("t-1", Duration::from_millis(300)));
        assert!(
            mgr.is_connected(),
            "after fail-closed drop, manager should immediately establish a fresh connection"
        );
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }

    #[test]
    fn earlier_ops_versions_handle_clicks_and_the_clipboard_but_receive_no_tree_acts() {
        use fulcrum_wire::protocol::wayland::{wl_callback, wl_display, wl_registry};
        use rustix::pipe::pipe;
        use std::{io::Write, os::unix::net::UnixListener};

        let sock = std::path::PathBuf::from(format!("/tmp/lever-wl-thread-ops-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let valid_png = encode_rgba_png_with(&[255, 0, 0, 255], 1, 1, png::Compression::Fast).unwrap();
        let png_for_server = valid_png.clone();

        let server = std::thread::spawn(move || {
            for turn in 0..3 {
                let (stream, _) = listener.accept().unwrap();
                let mut conn = fulcrum_wire::Connection::new(stream).unwrap();
                let mut reg_id = 0u32;
                let mut ops_id = 0u32;
                while let Some(msg) = wl_next(&mut conn, Duration::from_secs(20)) {
                    let mut r = ArgReader::new(&msg.body, conn.fds());
                    if msg.header.object == 1 {
                        match wl_display::Request::decode(msg.header.opcode, &mut r).unwrap() {
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                wl_send(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_ops_v1::NAME.into(),
                                        version: if turn == 2 { 4 } else { 1 },
                                    },
                                );
                            }
                            wl_display::Request::Sync { callback } => {
                                wl_send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                        }
                    } else if msg.header.object == reg_id {
                        let wl_registry::Request::Bind { id, .. } =
                            wl_registry::Request::decode(msg.header.opcode, &mut r).unwrap();
                        ops_id = id.id;
                    } else if msg.header.object == ops_id {
                        match crowbar_agent_ops_v1::Request::decode(msg.header.opcode, &mut r).unwrap() {
                            crowbar_agent_ops_v1::Request::Click { id, .. } => {
                                assert_eq!(turn, 0);
                                wl_send(&mut conn, id.0, crowbar_agent_op_v1::Event::Done { drawn: 1 });
                                break;
                            }
                            crowbar_agent_ops_v1::Request::ReadClipboard { id, .. } => {
                                assert_eq!(turn, 1);
                                let (read_fd, write_fd) = pipe().unwrap();
                                wl_send(
                                    &mut conn,
                                    id.0,
                                    crowbar_agent_clipboard_read_v1::Event::Clipboard {
                                        mime_type: PNG_MIME.into(),
                                        fd: read_fd,
                                    },
                                );
                                wl_send(&mut conn, id.0, crowbar_agent_clipboard_read_v1::Event::Done);
                                let mut f = std::fs::File::from(write_fd);
                                f.write_all(&png_for_server).unwrap();
                                break;
                            }
                            other => panic!("unexpected op {other:?}"),
                        }
                    }
                }
            }
        });

        let done = send_input_op_on_socket(
            &sock,
            &ThreadInputOp::Click {
                window_id: "0x1",
                x: 10,
                y: 20,
                button: "left",
                count: 1,
                wait_ms: 0,
            },
            Duration::from_secs(20),
        )
        .unwrap();
        assert!(done.drawn);

        let clip = read_clipboard_on_socket(&sock, false, None, None, Duration::from_secs(20)).unwrap();
        match clip.clipboard {
            ClipboardPayload::Image {
                mime,
                data_base64,
                bytes,
            } => {
                assert_eq!(mime, "image/png");
                assert_eq!(bytes, valid_png.len());
                assert_eq!(crate::fulcrum::decode_base64(&data_base64).unwrap(), valid_png);
            }
            other => panic!("expected image payload, got {other:?}"),
        }

        let tree = ThreadInputOp::Tree {
            window_id: "0x1",
            revision: "0123456789abcdef0123456789abcdef",
            command: "notes::Save",
            node: 0,
            action: 0,
            wait_ms: 0,
        };
        assert!(matches!(
            send_input_op_on_socket(&sock, &tree, Duration::from_secs(20)),
            Err(FulcrumError::Unavailable(message)) if message.contains("does not support")
        ));
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);
    }
}

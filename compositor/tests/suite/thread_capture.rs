//! Per-thread Wayland sockets (`crowbar_agent_manager_v1`), share-filtered
//! `ext_foreign_toplevel_list_v1`, `ext_image_copy_capture_v1` damage/format/
//! lifecycle, and client/socket limits (CrowbarOS #531).

use std::{
    os::unix::fs::PermissionsExt,
    time::{Duration, Instant},
};

use crate::common::{
    Compositor,
    capture::{CaptureFailure, ThreadWayland, WireFailure},
    control::Control,
};
use crowbar_compositor::{InputSource, agent::AGENT_NAMESPACE, limits};
use crowbar_probe::LayerRequest;
use fulcrum_wire::{
    NewId, ObjectId,
    protocol::{
        ext_foreign_toplevel_list_v1::ext_foreign_toplevel_list_v1,
        ext_image_capture_source_v1::ext_output_image_capture_source_manager_v1,
        ext_image_copy_capture_v1::{ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1},
        wayland::{wl_buffer, wl_shm, wl_shm_pool, wl_surface},
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{RIGHT, TOP},
            keyboard_interactivity::ON_DEMAND,
        },
        xdg_shell::xdg_toplevel,
    },
};

const OVERLAY: u32 = 3;
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};

use super::agent_socket::ask_reply;

fn open_drawer(compositor: &Compositor, control: &mut Control) -> crowbar_probe::Client {
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (400, 300),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: ON_DEMAND,
            },
            0xff10_1018,
        )
        .unwrap();
    assert_eq!(ask_reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    shell
}

fn human_key(compositor: &Compositor) {
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
}

fn window_ids(lever: &mut crate::common::capture::LeverWayland) -> Vec<String> {
    let ctx = lever.desktop_context().expect("desktop_context");
    let mut ids: Vec<String> = ctx.windows.keys().cloned().collect();
    ids.sort_by_key(|id| {
        id.strip_prefix("0x")
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
            .unwrap_or(u64::MAX)
    });
    ids
}

#[test]
fn two_threads_get_two_distinct_sockets_isolated_by_shares_and_cleaned_up_on_destroy_or_disconnect() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();

    let mut app_a = compositor.app();
    let win_a = app_a
        .open_toplevel("Alpha Doc", "com.crowbaros.Editor", (300, 200), 0xffee_3322)
        .unwrap();
    app_a.roundtrip().unwrap();
    let mut app_b = compositor.app();
    let _win_b = app_b
        .open_toplevel("Beta Term", "foot", (300, 200), 0xff22_cc44)
        .unwrap();
    app_b.roundtrip().unwrap();

    let _drawer = open_drawer(&compositor, &mut control);
    let ids = window_ids(&mut lever);
    assert_eq!(ids.len(), 2, "expected 2 windows: {ids:?}");
    let (id_a, id_b) = (&ids[0], &ids[1]);

    // Two threads get two distinct sockets inside the threads directory with 0660 permissions.
    let sock_a = lever.create_thread_socket("thread-alpha").expect("alpha socket");
    let sock_b = lever.create_thread_socket("thread-beta").expect("beta socket");
    assert_ne!(sock_a.path, sock_b.path);
    assert!(sock_a.path.exists() && sock_b.path.exists());
    assert_eq!(
        std::fs::metadata(&sock_a.path).unwrap().permissions().mode() & 0o777,
        0o660
    );
    assert_eq!(
        std::fs::metadata(&sock_b.path).unwrap().permissions().mode() & 0o777,
        0o660
    );

    let mut client_a = ThreadWayland::connect(&sock_a.path).expect("connect alpha");
    let mut client_b = ThreadWayland::connect(&sock_b.path).expect("connect beta");

    // Neither thread sees any window before shares are granted.
    assert!(client_a.visible_window_ids().unwrap().is_empty());
    assert!(client_b.visible_window_ids().unwrap().is_empty());

    // Grant window A to thread-alpha and window B to thread-beta.
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"thread-alpha","kind":"window","scope":"allowance","target":"{id_a}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"thread-beta","kind":"window","scope":"allowance","target":"{id_b}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    // Each thread's ext_foreign_toplevel_list_v1 holds ONLY the window it may see.
    assert_eq!(client_a.visible_window_ids().unwrap(), vec![id_a.clone()]);
    assert_eq!(client_b.visible_window_ids().unwrap(), vec![id_b.clone()]);
    assert_eq!(
        client_a.toplevel_by_id(id_a).unwrap().title.as_deref(),
        Some("Alpha Doc")
    );
    assert!(client_a.toplevel_by_id(id_b).is_none());
    assert!(client_b.toplevel_by_id(id_a).is_none());

    // Live title update reaches thread-alpha without leaking window A to thread-beta.
    app_a
        .request(
            win_a.toplevel,
            xdg_toplevel::Request::SetTitle {
                title: "Alpha Renamed".into(),
            },
        )
        .unwrap();
    app_a.roundtrip().unwrap();
    client_a.roundtrip().unwrap();
    client_b.roundtrip().unwrap();
    assert_eq!(
        client_a.toplevel_by_id(id_a).unwrap().title.as_deref(),
        Some("Alpha Renamed")
    );
    assert_eq!(client_b.visible_window_ids().unwrap(), vec![id_b.clone()]);

    // bind_share promotes a pending share onto thread-alpha and exposes window B there immediately.
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"pending:42","kind":"window","scope":"allowance","target":"{id_b}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        ask_reply(
            &mut control,
            r#"{"op":"bind_share","from":"pending:42","thread":"thread-alpha"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let mut expected_both = vec![id_a.clone(), id_b.clone()];
    expected_both.sort();
    assert_eq!(client_a.visible_window_ids().unwrap(), expected_both);

    // Destroying thread-beta's socket removes its path and disconnects its client, while alpha keeps working.
    lever.destroy_thread_socket(&sock_b).unwrap();
    assert!(!sock_b.path.exists(), "destroying thread socket must unlink its file");
    assert!(
        client_b.roundtrip().is_err(),
        "clients on a destroyed thread socket must be disconnected"
    );
    let cap_a = client_a
        .capture_window(id_a)
        .expect("alpha still captures after beta closes");
    assert_eq!(
        cap_a.pixel_rgba(cap_a.width / 2, cap_a.height / 2),
        [0xee, 0x33, 0x22, 0xff]
    );

    // Disconnecting Lever removes all remaining thread sockets and disconnects their clients.
    let alpha_path = sock_a.path.clone();
    drop(lever);
    let deadline = Instant::now() + Duration::from_secs(2);
    while alpha_path.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !alpha_path.exists(),
        "Lever disconnect must unlink all remaining thread sockets"
    );
    assert!(
        client_a.roundtrip().is_err(),
        "Lever disconnect must disconnect clients on its thread sockets"
    );
}

#[test]
fn capture_session_reports_full_then_partial_then_empty_damage_and_handles_bad_buffer_and_revoke() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();

    let mut app = compositor.app();
    let win = app
        .open_toplevel("DamageWin", "com.crowbaros.Editor", (300, 200), 0xff10_2030)
        .unwrap();
    app.roundtrip().unwrap();
    let _drawer = open_drawer(&compositor, &mut control);

    let win_id = window_ids(&mut lever)[0].clone();

    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-dmg","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    let sock = lever.create_thread_socket("t-dmg").unwrap();
    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    let mut session = client.open_window_session(&win_id).expect("open window session");
    assert_eq!((session.width, session.height), (300, 200));
    assert!(session.shm_formats.contains(&wl_shm::format::ARGB8888));
    assert!(session.shm_formats.contains(&wl_shm::format::XRGB8888));

    // Frame 1: first frame reports full damage and transform NORMAL (0).
    let frame1 = client.take_frame(&mut session).expect("frame 1");
    assert_eq!(frame1.transform, 0);
    assert_eq!(frame1.damage, vec![(0, 0, 300, 200)]);
    assert_eq!(frame1.pixel_rgba(50, 50), [0x10, 0x20, 0x30, 0xff]);

    // Commit a partial damage update to (10, 20, 40, 30) with a new color.
    let buf = app.shm_buffer((300, 200), 0xff44_88cc).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 10,
            y: 20,
            width: 40,
            height: 30,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();

    // Frame 2 reports partial damage covering (10, 20, 40, 30), not the whole 300x200 window.
    let frame2 = client.take_frame(&mut session).expect("frame 2");
    assert_eq!(
        frame2.damage,
        vec![(10, 20, 40, 30)],
        "expected partial damage rect (10,20,40,30)"
    );
    assert_eq!(frame2.pixel_rgba(25, 35), [0x44, 0x88, 0xcc, 0xff]);

    // Commit a fresh update and verify Frame 3 in XRGB8888 succeeds cleanly.
    let buf2 = app.shm_buffer((300, 200), 0xff55_99dd).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf2.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    let frame3 = client
        .take_frame_format(&mut session, wl_shm::format::XRGB8888)
        .expect("XRGB8888 frame");
    assert_eq!(frame3.pixel_rgba(25, 35), [0x55, 0x99, 0xdd, 0xff]);

    // A wrongly sized buffer returns BUFFER_CONSTRAINTS without closing the session.
    let bad_fd = memfd_create("bad-cap", MemfdFlags::CLOEXEC).unwrap();
    ftruncate(&bad_fd, 16).unwrap();
    let bad_pool = client.raw.alloc_id();
    client
        .raw
        .send(
            client.shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(bad_pool),
                fd: bad_fd,
                size: 16,
            },
        )
        .unwrap();
    let bad_buf = client.raw.alloc_id();
    client
        .raw
        .send(
            bad_pool,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(bad_buf),
                offset: 0,
                width: 2,
                height: 2,
                stride: 8,
                format: wl_shm::format::ARGB8888,
            },
        )
        .unwrap();
    let bad_frame = client.raw.alloc_id();
    client
        .raw
        .send(
            session.session_id,
            fulcrum_wire::protocol::ext_image_copy_capture_v1::ext_image_copy_capture_session_v1::Request::CreateFrame {
                frame: NewId(bad_frame),
            },
        )
        .unwrap();
    client
        .raw
        .send(
            bad_frame,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                buffer: ObjectId(bad_buf),
            },
        )
        .unwrap();
    client
        .raw
        .send(bad_frame, ext_image_copy_capture_frame_v1::Request::Capture)
        .unwrap();
    let mut saw_constraints_err = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(msg) = client.raw.next_event(Duration::from_millis(100)).unwrap()
            && msg.header.object == bad_frame
        {
            let mut reader = fulcrum_wire::ArgReader::new(&msg.body, client.raw.fds());
            if let Ok(ext_image_copy_capture_frame_v1::Event::Failed { reason }) =
                ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
            {
                assert_eq!(
                    reason,
                    ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS
                );
                saw_constraints_err = true;
                break;
            }
        }
    }
    assert!(
        saw_constraints_err,
        "wrong-sized buffer must fail with BUFFER_CONSTRAINTS"
    );
    client
        .raw
        .send(bad_frame, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(bad_buf, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(bad_pool, wl_shm_pool::Request::Destroy).unwrap();

    // Revoking the share stops the active session immediately.
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(r#"{{"op":"revoke_share","thread":"t-dmg","kind":"window","target":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let after_revoke = client.take_frame(&mut session);
    assert!(
        matches!(
            after_revoke,
            Err(CaptureFailure::SessionStopped)
                | Err(CaptureFailure::FrameFailed(
                    ext_image_copy_capture_frame_v1::failure_reason::STOPPED
                ))
        ),
        "revoking share must stop active capture session, got {after_revoke:?}"
    );
}

#[test]
fn capture_client_limits_cap_sessions_sources_toplevel_lists_and_thread_sockets() {
    let compositor = Compositor::start();
    let mut lever = compositor.lever_wayland();

    // 1. Thread socket cap (MAX_THREAD_SOCKETS = 64): creating 64 succeeds, 65th gets Failed,
    //    destroying one frees room for a new socket, and Lever stays connected throughout.
    let mut sockets = Vec::new();
    for i in 0..limits::MAX_THREAD_SOCKETS {
        sockets.push(
            lever
                .create_thread_socket(&format!("t-cap-{i}"))
                .unwrap_or_else(|e| panic!("thread socket {i} failed: {e:?}")),
        );
    }
    let over = lever.create_thread_socket("t-cap-overflow");
    assert!(
        matches!(over, Err(Ok(ref reason)) if reason.contains("thread sockets")),
        "65th thread socket must fail with limit error, got {over:?}"
    );
    let freed = sockets.pop().unwrap();
    lever.destroy_thread_socket(&freed).unwrap();
    let replacement = lever
        .create_thread_socket("t-cap-replacement")
        .expect("destroying one thread socket must free a slot");
    sockets.push(replacement);

    let test_path = sockets[0].path.clone();

    // 2. Client session cap (CLIENT_CAPTURE_SESSIONS = 16).
    {
        compositor.with(|s| s.set_yolo_mode(true));
        let mut client = ThreadWayland::connect(&test_path).unwrap();
        let output_id = *client.outputs.keys().next().unwrap();
        let source_id = client.raw.alloc_id();
        client
            .raw
            .send(
                client.output_source_mgr_id,
                ext_output_image_capture_source_manager_v1::Request::CreateSource {
                    source: NewId(source_id),
                    output: ObjectId(output_id),
                },
            )
            .unwrap();
        for _ in 0..limits::CLIENT_CAPTURE_SESSIONS {
            let sid = client.raw.alloc_id();
            client
                .raw
                .send(
                    client.capture_mgr_id,
                    ext_image_copy_capture_manager_v1::Request::CreateSession {
                        session: NewId(sid),
                        source: ObjectId(source_id),
                        options: 0,
                    },
                )
                .unwrap();
        }
        client.roundtrip().expect("up to CLIENT_CAPTURE_SESSIONS must succeed");
        let extra = client.raw.alloc_id();
        let err = client
            .raw
            .send(
                client.capture_mgr_id,
                ext_image_copy_capture_manager_v1::Request::CreateSession {
                    session: NewId(extra),
                    source: ObjectId(source_id),
                    options: 0,
                },
            )
            .and_then(|_| client.roundtrip());
        assert!(
            matches!(
                err,
                Err(WireFailure::ProtocolError { .. }) | Err(WireFailure::Connection(_))
            ),
            "exceeding CLIENT_CAPTURE_SESSIONS must be refused, got {err:?}"
        );
    }

    // 3. Client source cap (CLIENT_CAPTURE_SOURCES = 64).
    {
        let mut client = ThreadWayland::connect(&test_path).unwrap();
        let output_id = *client.outputs.keys().next().unwrap();
        for _ in 0..limits::CLIENT_CAPTURE_SOURCES {
            let sid = client.raw.alloc_id();
            client
                .raw
                .send(
                    client.output_source_mgr_id,
                    ext_output_image_capture_source_manager_v1::Request::CreateSource {
                        source: NewId(sid),
                        output: ObjectId(output_id),
                    },
                )
                .unwrap();
        }
        client.roundtrip().expect("up to CLIENT_CAPTURE_SOURCES must succeed");
        let extra = client.raw.alloc_id();
        let err = client
            .raw
            .send(
                client.output_source_mgr_id,
                ext_output_image_capture_source_manager_v1::Request::CreateSource {
                    source: NewId(extra),
                    output: ObjectId(output_id),
                },
            )
            .and_then(|_| client.roundtrip());
        assert!(
            matches!(
                err,
                Err(WireFailure::ProtocolError { .. }) | Err(WireFailure::Connection(_))
            ),
            "exceeding CLIENT_CAPTURE_SOURCES must be refused, got {err:?}"
        );
    }

    // 4. Client toplevel list cap (CLIENT_TOPLEVEL_LISTS = 16; ThreadWayland already bound 1).
    {
        let mut client = ThreadWayland::connect(&test_path).unwrap();
        for _ in 1..limits::CLIENT_TOPLEVEL_LISTS {
            let _ = client.raw.bind_global(ext_foreign_toplevel_list_v1::NAME, 1).unwrap();
        }
        client.roundtrip().expect("up to CLIENT_TOPLEVEL_LISTS must succeed");
        let err = client
            .raw
            .bind_global(ext_foreign_toplevel_list_v1::NAME, 1)
            .and_then(|_| client.roundtrip());
        assert!(
            matches!(
                err,
                Err(WireFailure::ProtocolError { .. }) | Err(WireFailure::Connection(_))
            ),
            "exceeding CLIENT_TOPLEVEL_LISTS must be refused, got {err:?}"
        );
    }

    // Fulcrum remains healthy and serves both shell and other clients after all limit hits.
    compositor.shell().roundtrip().unwrap();
    let mut healthy = ThreadWayland::connect(&test_path).unwrap();
    healthy.roundtrip().unwrap();
}

#[test]
fn session_cap_holds_when_session_is_destroyed_with_live_frame_and_toplevel_destroy_not_reemitted() {
    use fulcrum_wire::protocol::{
        ext_foreign_toplevel_list_v1::ext_foreign_toplevel_handle_v1,
        ext_image_copy_capture_v1::ext_image_copy_capture_session_v1,
    };

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("Paced", "org.crowbaros.Paced", (160, 120), 0xff22_44aa)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-cap-regress").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-cap-regress","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    // 1. Destroying a session while holding its active frame must NOT bypass CLIENT_CAPTURE_SESSIONS.
    {
        let mut client = ThreadWayland::connect(&sock.path).unwrap();
        let output_id = *client.outputs.keys().next().unwrap();
        let source_id = client.raw.alloc_id();
        client
            .raw
            .send(
                client.output_source_mgr_id,
                ext_output_image_capture_source_manager_v1::Request::CreateSource {
                    source: NewId(source_id),
                    output: ObjectId(output_id),
                },
            )
            .unwrap();
        for _ in 0..limits::CLIENT_CAPTURE_SESSIONS {
            let sid = client.raw.alloc_id();
            client
                .raw
                .send(
                    client.capture_mgr_id,
                    ext_image_copy_capture_manager_v1::Request::CreateSession {
                        session: NewId(sid),
                        source: ObjectId(source_id),
                        options: 0,
                    },
                )
                .unwrap();
            let fid = client.raw.alloc_id();
            client
                .raw
                .send(
                    sid,
                    ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(fid) },
                )
                .unwrap();
            client
                .raw
                .send(sid, ext_image_copy_capture_session_v1::Request::Destroy)
                .unwrap();
        }
        client.roundtrip().expect("16 destroyed-with-frame sessions fit in cap");
        let extra = client.raw.alloc_id();
        let err = client
            .raw
            .send(
                client.capture_mgr_id,
                ext_image_copy_capture_manager_v1::Request::CreateSession {
                    session: NewId(extra),
                    source: ObjectId(source_id),
                    options: 0,
                },
            )
            .and_then(|_| client.roundtrip());
        assert!(
            matches!(
                err,
                Err(WireFailure::ProtocolError { .. }) | Err(WireFailure::Connection(_))
            ),
            "destroying sessions while holding frames must not bypass CLIENT_CAPTURE_SESSIONS: {err:?}"
        );
    }

    // 2. Destroying an ext_foreign_toplevel_handle_v1 must NOT cause Fulcrum to
    //    re-emit a handle while the window remains shared; only after unshare + re-share.
    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    client.roundtrip().unwrap();
    let handle_obj = client
        .toplevels
        .iter()
        .find_map(|(&id, t)| (!t.closed && t.identifier.as_deref() == Some(win_id.as_str())).then_some(id))
        .expect("initial handle must be present");
    client
        .raw
        .send(handle_obj, ext_foreign_toplevel_handle_v1::Request::Destroy)
        .unwrap();
    client.toplevels.remove(&handle_obj);
    client.roundtrip().unwrap();
    client.roundtrip().unwrap();
    assert!(
        client.visible_window_ids().unwrap().is_empty(),
        "destroyed handle must not be re-emitted while window remains visible"
    );

    // Revoking and re-granting makes the window leave and re-enter visibility, so a new handle arrives.
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(r#"{{"op":"revoke_share","thread":"t-cap-regress","kind":"window","target":"{win_id}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    client.roundtrip().unwrap();
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-cap-regress","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        client.visible_window_ids().unwrap(),
        vec![win_id.clone()],
        "re-shared window must emit a new handle"
    );

    // 3. Second capture frame on the same session waits until source changes,
    //    then completes with Ready once the app commits new content.
    let mut session = client.open_window_session(&win_id).unwrap();
    let first = client
        .take_frame(&mut session)
        .expect("first frame must complete immediately");
    assert!(!first.damage.is_empty());

    // Queue a second frame with no changes to the window: it must stay parked.
    let stride = session.width * 4;
    let byte_len = (stride * session.height) as usize;
    let file = memfd_create("cap-pace", MemfdFlags::CLOEXEC).unwrap();
    ftruncate(&file, byte_len as u64).unwrap();
    let pool = client.raw.alloc_id();
    client
        .raw
        .send(
            client.shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool),
                fd: file,
                size: byte_len as i32,
            },
        )
        .unwrap();
    let buf = client.raw.alloc_id();
    client
        .raw
        .send(
            pool,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(buf),
                offset: 0,
                width: session.width as i32,
                height: session.height as i32,
                stride: stride as i32,
                format: wl_shm::format::ARGB8888,
            },
        )
        .unwrap();
    let frame2 = client.raw.alloc_id();
    client
        .raw
        .send(
            session.session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame2) },
        )
        .unwrap();
    client
        .raw
        .send(
            frame2,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer: ObjectId(buf) },
        )
        .unwrap();
    client
        .raw
        .send(frame2, ext_image_copy_capture_frame_v1::Request::Capture)
        .unwrap();
    client.roundtrip().unwrap();
    assert!(
        client.raw.next_event(Duration::from_millis(60)).unwrap().is_none(),
        "second frame on unchanged source must wait for damage rather than completing immediately"
    );

    // Now commit a new solid colour in the app: the parked frame must wake and emit Ready.
    let new_buf = app.shm_buffer((160, 120), 0xff44_cc55).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(new_buf.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 160,
            height: 120,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    let mut saw_ready = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(msg) = client.raw.next_event(Duration::from_millis(100)).unwrap()
            && msg.header.object == frame2
        {
            let mut reader = fulcrum_wire::ArgReader::new(&msg.body, client.raw.fds());
            if let Ok(ext_image_copy_capture_frame_v1::Event::Ready) =
                ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
            {
                saw_ready = true;
                break;
            }
        }
    }
    assert!(
        saw_ready,
        "parked capture frame must complete once window commits new pixels"
    );
    client
        .raw
        .send(frame2, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool, wl_shm_pool::Request::Destroy).unwrap();
}

#[test]
fn two_concurrent_parked_sessions_each_receive_exactly_one_ready_without_reentrancy() {
    use fulcrum_wire::protocol::ext_image_copy_capture_v1::ext_image_copy_capture_session_v1;

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("DualPark", "org.crowbaros.DualPark", (160, 120), 0xff22_4488)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-dual-park").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-dual-park","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    let mut client = ThreadWayland::connect(&sock.path).unwrap();

    // Open two concurrent capture sessions on the same shared window and take
    // frame 1 on each so frame 2 on both sessions parks for pacing.
    let mut sess1 = client.open_window_session(&win_id).unwrap();
    let _f1 = client.take_frame(&mut sess1).expect("sess1 frame 1");

    let mut sess2 = client.open_window_session(&win_id).unwrap();
    let _f2 = client.take_frame(&mut sess2).expect("sess2 frame 1");

    let mut queue_frame = |sess_id: u32, width: u32, height: u32| -> (u32, u32, u32) {
        let stride = width * 4;
        let byte_len = (stride * height) as usize;
        let file = memfd_create("cap-dual", MemfdFlags::CLOEXEC).unwrap();
        ftruncate(&file, byte_len as u64).unwrap();
        let pool = client.raw.alloc_id();
        client
            .raw
            .send(
                client.shm_id,
                wl_shm::Request::CreatePool {
                    id: NewId(pool),
                    fd: file,
                    size: byte_len as i32,
                },
            )
            .unwrap();
        let buf = client.raw.alloc_id();
        client
            .raw
            .send(
                pool,
                wl_shm_pool::Request::CreateBuffer {
                    id: NewId(buf),
                    offset: 0,
                    width: width as i32,
                    height: height as i32,
                    stride: stride as i32,
                    format: wl_shm::format::ARGB8888,
                },
            )
            .unwrap();
        let frame = client.raw.alloc_id();
        client
            .raw
            .send(
                sess_id,
                ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame) },
            )
            .unwrap();
        client
            .raw
            .send(
                frame,
                ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer: ObjectId(buf) },
            )
            .unwrap();
        client
            .raw
            .send(frame, ext_image_copy_capture_frame_v1::Request::Capture)
            .unwrap();
        (frame, buf, pool)
    };

    let (frame_a, buf_a, pool_a) = queue_frame(sess1.session_id, sess1.width, sess1.height);
    let (frame_b, buf_b, pool_b) = queue_frame(sess2.session_id, sess2.width, sess2.height);
    client.roundtrip().unwrap();

    // Commit a new colour: both parked frames must complete once.
    let commit_colour = |app: &mut crowbar_probe::Client, colour: u32| {
        let b = app.shm_buffer((160, 120), colour).unwrap();
        app.request(
            win.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(b.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
        app.request(
            win.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: 160,
                height: 120,
            },
        )
        .unwrap();
        app.request(win.surface, wl_surface::Request::Commit).unwrap();
        app.roundtrip().unwrap();
        b
    };

    let _c1 = commit_colour(&mut app, 0xff33_aa55);

    let mut ready_a = 0usize;
    let mut ready_b = 0usize;
    let mut failed_any = 0usize;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && (ready_a == 0 || ready_b == 0) {
        if let Some(msg) = client.raw.next_event(Duration::from_millis(100)).unwrap()
            && (msg.header.object == frame_a || msg.header.object == frame_b)
        {
            let mut reader = fulcrum_wire::ArgReader::new(&msg.body, client.raw.fds());
            if let Ok(ev) = ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader) {
                match ev {
                    ext_image_copy_capture_frame_v1::Event::Ready => {
                        if msg.header.object == frame_a {
                            ready_a += 1;
                        } else {
                            ready_b += 1;
                        }
                    }
                    ext_image_copy_capture_frame_v1::Event::Failed { .. } => {
                        failed_any += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    assert_eq!(ready_a, 1, "frame A must receive Ready once");
    assert_eq!(ready_b, 1, "frame B must receive Ready once");
    assert_eq!(failed_any, 0, "neither frame may fail");

    // Deliberately keep frame_a and frame_b alive and commit another change
    // plus revoke the share: neither completed frame may receive a second
    // Ready or a post-Ready Failed event.
    let _c2 = commit_colour(&mut app, 0xffcc_6622);
    lever.revoke_thread_shares("t-dual-park").unwrap();
    client.roundtrip().unwrap();
    while let Some(msg) = client.raw.next_event(Duration::from_millis(80)).unwrap() {
        if msg.header.object == frame_a || msg.header.object == frame_b {
            let mut reader = fulcrum_wire::ArgReader::new(&msg.body, client.raw.fds());
            if let Ok(ev) = ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader) {
                match ev {
                    ext_image_copy_capture_frame_v1::Event::Ready => {
                        if msg.header.object == frame_a {
                            ready_a += 1;
                        } else {
                            ready_b += 1;
                        }
                    }
                    ext_image_copy_capture_frame_v1::Event::Failed { .. } => {
                        failed_any += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    assert_eq!(ready_a, 1, "frame A must NOT receive a second Ready after completion");
    assert_eq!(ready_b, 1, "frame B must NOT receive a second Ready after completion");
    assert_eq!(failed_any, 0, "completed frames must NOT receive Failed after Ready");

    client
        .raw
        .send(frame_a, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client
        .raw
        .send(frame_b, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf_a, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool_a, wl_shm_pool::Request::Destroy).unwrap();
    client.raw.send(buf_b, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool_b, wl_shm_pool::Request::Destroy).unwrap();
}

#[test]
fn open_capture_stream_keeps_standing_outline_and_paint_cursors_draws_person_cursor_on_window_capture() {
    use fulcrum_wire::protocol::ext_image_copy_capture_v1::ext_image_copy_capture_manager_v1;

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("Streamed", "org.crowbaros.Streamed", (200, 160), 0xff11_3377)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-stream-outline").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-stream-outline","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    assert!(
        !compositor.with(|s| s.has_active_capture_outline()),
        "no capture outline before a stream opens"
    );

    // 1. Opening a session alone or taking a single capture does NOT become a
    //    stream: frame 1 draws only the brief outline, while a 2nd frame within
    //    the cadence window promotes to a stream (standing outline + active_streams),
    //    and closing the session removes both immediately.
    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    let mut sess = client.open_window_session(&win_id).unwrap();
    client.roundtrip().unwrap();
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "opening a session before capturing must not start a stream"
    );
    assert!(
        !compositor.with(|s| s.has_active_capture_outline()),
        "opening a session before capturing must not draw an outline"
    );
    let _frame1 = client.take_frame(&mut sess).expect("frame 1");
    assert!(
        compositor.with(|s| s.has_active_capture_outline()),
        "one capture must draw the brief capture outline"
    );
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "one capture alone must not become a stream"
    );
    let shares_after_one = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        !shares_after_one.contains("active_streams"),
        "one capture must not report active_streams: {shares_after_one}"
    );

    // Commit a change and take frame 2 within the cadence window -> promotes to stream.
    let buf2 = app.shm_buffer((200, 160), 0xff44_88bb).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf2.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 200,
            height: 160,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    let _frame2 = client.take_frame(&mut sess).expect("frame 2 promotes to stream");
    assert!(
        compositor.with(|s| s.has_open_capture_stream()),
        "second frame within the cadence window must promote the session to a stream"
    );
    let shares_during_stream = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        shares_during_stream.contains(&format!(
            r#""active_streams":[{{"thread":"t-stream-outline","kind":"window","target":"{win_id}"}}]"#
        )),
        "open stream must report active_streams to the shell: {shares_during_stream}"
    );
    client.close_session(&sess).unwrap();
    client.roundtrip().unwrap();
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "closing the capture stream must clear its standing stream state immediately"
    );
    assert!(
        !compositor.with(|s| s.has_active_capture_outline()),
        "closing the capture stream must clear its standing outline immediately"
    );
    let shares_after_close = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        !shares_after_close.contains("active_streams"),
        "closing the capture stream must clear active_streams immediately: {shares_after_close}"
    );

    // 2. Honoring PAINT_CURSORS on a window capture composites the person's
    //    pointer when over the window, while options=0 omits it.
    compositor.pointer(120, 100);
    let mut sess_no_cursor = client.open_window_session_with_options(&win_id, 0).unwrap();
    let frame_no_cursor = client.take_frame(&mut sess_no_cursor).expect("capture without cursor");
    client.close_session(&sess_no_cursor).unwrap();

    let mut sess_with_cursor = client
        .open_window_session_with_options(&win_id, ext_image_copy_capture_manager_v1::options::PAINT_CURSORS)
        .unwrap();
    let frame_with_cursor = client
        .take_frame(&mut sess_with_cursor)
        .expect("capture with PAINT_CURSORS");
    client.close_session(&sess_with_cursor).unwrap();

    assert_ne!(
        frame_no_cursor.pixels, frame_with_cursor.pixels,
        "PAINT_CURSORS must composite the person's cursor into a window capture"
    );
}

#[test]
fn display_capture_replaces_wallpaper_with_flat_canvas_colour_and_keeps_windows_and_top_layers() {
    use fulcrum_wire::protocol::{
        ext_image_copy_capture_v1::ext_image_copy_capture_session_v1,
        wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
            anchor::{BOTTOM, LEFT, RIGHT, TOP},
            keyboard_interactivity::NONE,
        },
    };

    const BACKGROUND_LAYER: u32 = 0;
    const TOP_LAYER: u32 = 2;
    const WALLPAPER_COLOUR: u32 = 0xffdd_3399;
    const BAR_COLOUR: u32 = 0xff22_4466;
    const WINDOW_COLOUR: u32 = 0xff33_cc55;

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();

    // Shell mounts a full-output BACKGROUND wallpaper layer and a TOP bar layer.
    let wallpaper = shell
        .open_layer(
            LayerRequest {
                layer: BACKGROUND_LAYER,
                namespace: "crowbaros-wallpaper",
                size: (0, 0),
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                exclusive_zone: -1,
                keyboard: NONE,
            },
            WALLPAPER_COLOUR,
        )
        .unwrap();
    let _bar = shell
        .open_layer(
            LayerRequest {
                layer: TOP_LAYER,
                namespace: "crowbaros-bar",
                size: (0, 32),
                anchor: TOP | LEFT | RIGHT,
                exclusive_zone: 32,
                keyboard: NONE,
            },
            BAR_COLOUR,
        )
        .unwrap();
    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (200, 200),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: ON_DEMAND,
            },
            0xff10_1018,
        )
        .unwrap();
    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();

    // Open an app window on the display.
    let mut app = compositor.app();
    let win = app
        .open_toplevel("FlatWallApp", "com.crowbaros.Editor", (200, 140), WINDOW_COLOUR)
        .unwrap();
    app.roundtrip().unwrap();

    // Confirm the live output shows the wallpaper at an uncovered bottom-right pixel.
    let live = compositor.screen(0);
    let wall_x = live.width - 10;
    let wall_y = live.height - 10;
    assert_eq!(
        live.pixel(wall_x, wall_y),
        Some(WALLPAPER_COLOUR),
        "live display must render the shell's wallpaper layer"
    );

    // Grant display allowance and capture the display on a thread socket.
    let disp_name = compositor.with(|s| s.outputs()[0].name.clone());
    let mut lever = compositor.lever_wayland();
    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-flat-wall","kind":"display","scope":"allowance","target":"{disp_name}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let sock = lever.create_thread_socket("t-flat-wall").unwrap();
    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    let mut session = client.open_display_session(&disp_name).expect("open display session");
    let frame = client.take_frame(&mut session).expect("display capture frame");

    // Wallpaper region is drawn with Fulcrum's flat canvas colour, never the wallpaper pixels.
    let expected_bg = [
        ((crowbar_compositor::BACKGROUND >> 16) & 0xff) as u8,
        ((crowbar_compositor::BACKGROUND >> 8) & 0xff) as u8,
        (crowbar_compositor::BACKGROUND & 0xff) as u8,
        0xff,
    ];
    assert_eq!(
        frame.pixel_rgba(wall_x as u32, wall_y as u32),
        expected_bg,
        "display capture must replace the wallpaper with the flat canvas colour"
    );

    // Top bar layer and app window remain visible in the capture.
    assert_eq!(
        frame.pixel_rgba(20, 10),
        [0x22, 0x44, 0x66, 0xff],
        "display capture must keep the TOP bar layer"
    );
    let mut saw_window_pixel = false;
    for y in 0..frame.height {
        for x in 0..frame.width {
            if frame.pixel_rgba(x, y) == [0x33, 0xcc, 0x55, 0xff] {
                saw_window_pixel = true;
                break;
            }
        }
        if saw_window_pixel {
            break;
        }
    }
    assert!(saw_window_pixel, "display capture must keep the app window pixels");

    // Updating the wallpaper surface must NOT trigger damage on an open display capture session.
    let buf2 = shell.shm_buffer((live.width, live.height), 0xffaa_bb11).unwrap();
    shell
        .request(
            wallpaper.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buf2.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    shell
        .request(
            wallpaper.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: live.width,
                height: live.height,
            },
        )
        .unwrap();
    shell.request(wallpaper.surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();

    // Queue a second frame on the same session: because only the excluded wallpaper changed,
    // Fulcrum's damage tracker sees no change and keeps the frame parked.
    let stride = session.width * 4;
    let byte_len = (stride * session.height) as usize;
    let file = memfd_create("cap-wall-noop", MemfdFlags::CLOEXEC).unwrap();
    ftruncate(&file, byte_len as u64).unwrap();
    let pool = client.raw.alloc_id();
    client
        .raw
        .send(
            client.shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool),
                fd: file,
                size: byte_len as i32,
            },
        )
        .unwrap();
    let buf = client.raw.alloc_id();
    client
        .raw
        .send(
            pool,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(buf),
                offset: 0,
                width: session.width as i32,
                height: session.height as i32,
                stride: stride as i32,
                format: wl_shm::format::ARGB8888,
            },
        )
        .unwrap();
    let frame2 = client.raw.alloc_id();
    client
        .raw
        .send(
            session.session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame2) },
        )
        .unwrap();
    client
        .raw
        .send(
            frame2,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer: ObjectId(buf) },
        )
        .unwrap();
    client
        .raw
        .send(frame2, ext_image_copy_capture_frame_v1::Request::Capture)
        .unwrap();
    client.roundtrip().unwrap();
    assert!(
        client.raw.next_event(Duration::from_millis(60)).unwrap().is_none(),
        "changing only the excluded wallpaper must not damage an open display capture session"
    );

    // Now commit a real change to the app window: the parked frame must wake and deliver `Ready`.
    let updated_win_buf = app.shm_buffer((200, 140), 0xff22_ee88).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(updated_win_buf.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 200,
            height: 140,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();

    let mut frame2_ready = false;
    let wait_deadline = std::time::Instant::now() + Duration::from_secs(1);
    while !frame2_ready && std::time::Instant::now() < wait_deadline {
        if let Some(msg) = client.raw.next_event(Duration::from_millis(50)).unwrap()
            && msg.header.object == frame2
        {
            let mut r = fulcrum_wire::ArgReader::new(&msg.body, client.raw.fds());
            if let Ok(ext_image_copy_capture_frame_v1::Event::Ready) =
                ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)
            {
                frame2_ready = true;
            }
        }
    }
    assert!(
        frame2_ready,
        "a real window change must release the parked display capture frame"
    );

    client
        .raw
        .send(frame2, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool, wl_shm_pool::Request::Destroy).unwrap();
    client.close_session(&session).unwrap();
}

#[test]
fn capture_sync_contract_and_idle_session_standing_outline() {
    use crate::common::capture::OpenCaptureSession;
    use fulcrum_wire::{
        ArgReader,
        protocol::{
            ext_image_copy_capture_v1::ext_image_copy_capture_session_v1,
            wayland::{wl_callback, wl_display},
        },
    };

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("SyncContract", "org.crowbaros.SyncContract", (180, 120), 0xff33_6699)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-sync-contract").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-sync-contract","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    let mut sess = client.open_window_session(&win_id).unwrap();
    // 1. Frame 1 delivers immediately, and once its frame object is destroyed,
    //    the idle session no longer holds a standing stream outline (#538).
    let _frame1 = client.take_frame(&mut sess).expect("first frame");
    client.roundtrip().unwrap();
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "an idle session left open after Frame 1 with no active frame must not hold a standing outline"
    );

    // Wait past Fulcrum's pacing interval so any real change renders immediately.
    std::thread::sleep(Duration::from_millis(30));

    let submit_probe = |client: &mut ThreadWayland, sess: &OpenCaptureSession| -> (u32, u32, u32, u32) {
        let stride = sess.width * 4;
        let byte_len = (stride * sess.height) as usize;
        let file = memfd_create("cap-sync-probe", MemfdFlags::CLOEXEC).unwrap();
        ftruncate(&file, byte_len as u64).unwrap();
        let pool = client.raw.alloc_id();
        client
            .raw
            .send(
                client.shm_id,
                wl_shm::Request::CreatePool {
                    id: NewId(pool),
                    fd: file,
                    size: byte_len as i32,
                },
            )
            .unwrap();
        let buf = client.raw.alloc_id();
        client
            .raw
            .send(
                pool,
                wl_shm_pool::Request::CreateBuffer {
                    id: NewId(buf),
                    offset: 0,
                    width: sess.width as i32,
                    height: sess.height as i32,
                    stride: stride as i32,
                    format: wl_shm::format::ARGB8888,
                },
            )
            .unwrap();
        let frame = client.raw.alloc_id();
        client
            .raw
            .send(
                sess.session_id,
                ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame) },
            )
            .unwrap();
        client
            .raw
            .send(
                frame,
                ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer: ObjectId(buf) },
            )
            .unwrap();
        client
            .raw
            .send(frame, ext_image_copy_capture_frame_v1::Request::Capture)
            .unwrap();
        let sync = client.raw.alloc_id();
        client
            .raw
            .send(1, wl_display::Request::Sync { callback: NewId(sync) })
            .unwrap();
        (pool, buf, frame, sync)
    };

    // 2. With no damage: `wl_display.sync` Done arrives BEFORE any `Ready`, and
    //    Lever's instant probe (destroying before STREAM_PARK_GRACE) NEVER
    //    triggers a stream. Waiting past STREAM_PARK_GRACE DOES promote a
    //    parked watcher to a stream until destroyed/closed.
    let (pool2, buf2, frame2, sync2) = submit_probe(&mut client, &sess);
    loop {
        let msg = client
            .raw
            .next_event(Duration::from_secs(1))
            .unwrap()
            .expect("sync event");
        if msg.header.object == sync2 {
            let mut r = ArgReader::new(&msg.body, client.raw.fds());
            let _ = wl_callback::Event::decode(msg.header.opcode, &mut r);
            break;
        }
        if msg.header.object == frame2 {
            panic!("unchanged probe must not receive frame events before sync.Done");
        }
    }
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "Lever's immediate unchanged probe must not become a stream before the park grace elapses"
    );
    client
        .raw
        .send(frame2, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf2, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool2, wl_shm_pool::Request::Destroy).unwrap();
    client.roundtrip().unwrap();
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "an idle session after Lever's unchanged probe must not hold a standing stream"
    );

    // Leaving a parked frame open past STREAM_PARK_GRACE promotes the session to a stream.
    let (pool_p, buf_p, frame_p, sync_p) = submit_probe(&mut client, &sess);
    loop {
        let msg = client
            .raw
            .next_event(Duration::from_secs(1))
            .unwrap()
            .expect("sync event");
        if msg.header.object == sync_p {
            let mut r = ArgReader::new(&msg.body, client.raw.fds());
            let _ = wl_callback::Event::decode(msg.header.opcode, &mut r);
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(170));
    assert!(
        compositor.with(|s| s.has_open_capture_stream()),
        "a parked frame waiting past STREAM_PARK_GRACE must promote to a live stream"
    );
    client
        .raw
        .send(frame_p, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf_p, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool_p, wl_shm_pool::Request::Destroy).unwrap();
    client.roundtrip().unwrap();

    // 3. After a real window commit + pacing interval: `Ready` arrives strictly BEFORE `sync.Done`.
    let new_buf = app.shm_buffer((180, 120), 0xffaa_5522).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(new_buf.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 180,
            height: 120,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(30));

    let (pool3, buf3, frame3, sync3) = submit_probe(&mut client, &sess);
    let mut saw_ready_before_sync = false;
    loop {
        let msg = client
            .raw
            .next_event(Duration::from_secs(1))
            .unwrap()
            .expect("frame or sync event");
        if msg.header.object == frame3 {
            let mut r = ArgReader::new(&msg.body, client.raw.fds());
            if let Ok(ext_image_copy_capture_frame_v1::Event::Ready) =
                ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)
            {
                saw_ready_before_sync = true;
            }
        } else if msg.header.object == sync3 {
            let mut r = ArgReader::new(&msg.body, client.raw.fds());
            let _ = wl_callback::Event::decode(msg.header.opcode, &mut r);
            break;
        }
    }
    assert!(
        saw_ready_before_sync,
        "changed capture past the pacing interval must deliver Ready before trailing wl_display.sync Done"
    );

    client
        .raw
        .send(frame3, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf3, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool3, wl_shm_pool::Request::Destroy).unwrap();
    client.close_session(&sess).unwrap();
}

/// Opens a render node GBM device + GLES context when available on this machine.
fn render_node_gpu() -> Option<(fulcrum_sys::gbm::Device, fulcrum_sys::gles::Gles)> {
    let path = std::fs::read_dir("/dev/dri")
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("renderD"))
        })?;
    let fd: std::os::fd::OwnedFd = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .ok()?
        .into();
    let device = fulcrum_sys::gbm::Device::new(fd).ok()?;
    let gles = fulcrum_sys::gles::Gles::on_gbm(&device).ok()?;
    Some((device, gles))
}

#[test]
fn dmabuf_capture_session_offers_device_and_formats_and_draws_without_cpu_readback() {
    use crate::common::{OUTPUT_SIZE, TEST_DEVICE, own_uid};
    use fulcrum_sys::{
        gbm,
        gles::{Dmabuf, DmabufPlane, Gles},
    };
    use fulcrum_wire::{
        ArgReader,
        protocol::{
            ext_image_copy_capture_v1::ext_image_copy_capture_session_v1,
            linux_dmabuf_v1::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1},
        },
    };

    const XR24: u32 = u32::from_le_bytes(*b"XR24");
    const AR24: u32 = u32::from_le_bytes(*b"AR24");
    const COLOR_A: u32 = 0xff22_66cc;
    const COLOR_B: u32 = 0xffcc_5533;

    // Prefer a real render node (GBM + hardware/Mesa GPU); fall back to surfaceless
    // Mesa with memfds for headless CI runners without /dev/dri/renderD*.
    let use_render_node = render_node_gpu().is_some();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        if use_render_node {
            if let Some((_dev, gles)) = render_node_gpu() {
                state.offer_dmabuf_on_gpu(TEST_DEVICE, gles);
            }
        } else if let Ok(gles) = Gles::surfaceless() {
            let test_fd = memfd_create("probe-dmabuf", MemfdFlags::CLOEXEC).unwrap();
            let init = vec![0u8; 64 * 48 * 4];
            let _ = rustix::io::write(&test_fd, &init);
            let ok = gles
                .import(&Dmabuf {
                    width: 64,
                    height: 48,
                    format: XR24,
                    modifier: 0,
                    planes: vec![DmabufPlane {
                        fd: test_fd,
                        offset: 0,
                        stride: 64 * 4,
                    }],
                })
                .is_ok();
            if ok {
                state.offer_dmabuf_on_gpu(TEST_DEVICE, gles);
                state.import_memfds_for_tests();
            }
        }
    });
    if compositor.with(|s| s.dmabuf_gpu().is_none()) {
        eprintln!("no GPU/EGL dma-buf support: skipped");
        return;
    }

    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let mut app = compositor.app();
    let win = app
        .open_toplevel("DmabufTarget", "com.crowbaros.Editor", (160, 120), COLOR_A)
        .unwrap();
    app.roundtrip().unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");

    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-dmabuf","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    let sock = lever.create_thread_socket("t-dmabuf").unwrap();
    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    let sess = client.open_window_session(&win_id).expect("open session");
    assert_eq!((sess.width, sess.height), (160, 120));
    assert_eq!(
        sess.dmabuf_device.as_deref(),
        Some(TEST_DEVICE.to_ne_bytes().as_slice()),
        "capture session must advertise the GPU dmabuf device"
    );
    let &(chosen_fourcc, ref chosen_mods) = sess
        .dmabuf_formats
        .iter()
        .find(|(fmt, mods)| (*fmt == XR24 || *fmt == AR24) && !mods.is_empty())
        .expect("capture session must advertise XR24 or AR24 dmabuf formats with modifiers");

    let dmabuf_global = client
        .raw
        .bind_global(zwp_linux_dmabuf_v1::NAME, 4)
        .expect("thread socket offers zwp_linux_dmabuf_v1");

    // Allocate a client dmabuf matching the advertised constraints.
    enum ClientDmabuf {
        Gbm {
            _device: gbm::Device,
            gles: Gles,
            buffer: gbm::Buffer,
            fourcc: u32,
        },
        Memfd {
            fd: std::os::fd::OwnedFd,
            stride: u32,
        },
    }
    impl ClientDmabuf {
        fn read_pixel(&self, x: i32, y: i32, width: i32, height: i32) -> u32 {
            match self {
                ClientDmabuf::Gbm {
                    gles, buffer, fourcc, ..
                } => {
                    let dmabuf = Dmabuf {
                        width,
                        height,
                        format: *fourcc,
                        modifier: buffer.modifier(),
                        planes: buffer
                            .planes()
                            .iter()
                            .enumerate()
                            .map(|(idx, p)| DmabufPlane {
                                fd: buffer.export(idx).unwrap(),
                                offset: p.offset,
                                stride: p.stride,
                            })
                            .collect(),
                    };
                    let tex = gles.import(&dmabuf).expect("client imports captured dmabuf");
                    let target = gles.offscreen(width, height).unwrap();
                    let mut frame = gles.frame(&target);
                    frame.draw(
                        &tex,
                        (0.0, 0.0, width as f32, height as f32),
                        (0, 0, width, height),
                        (0, 0, width, height),
                        true,
                        1.0,
                    );
                    let pixels = frame.read((x, y, 1, 1));
                    frame.finish();
                    pixels[0]
                }
                ClientDmabuf::Memfd { fd, stride } => {
                    let mut bytes = [0u8; 4];
                    let off = (y as u64) * (*stride as u64) + (x as u64) * 4;
                    rustix::io::pread(fd, &mut bytes, off).unwrap();
                    u32::from_le_bytes(bytes) | 0xff00_0000
                }
            }
        }
    }

    let make_client_buf = |client: &mut ThreadWayland| -> (ClientDmabuf, u32) {
        if use_render_node {
            let (device, gles) = render_node_gpu().unwrap();
            let gbm_buf = device
                .create_buffer(160, 120, chosen_fourcc, chosen_mods, gbm::USE_RENDERING)
                .expect("allocate GBM renderable buffer");
            let params_id = client.raw.alloc_id();
            client
                .raw
                .send(
                    dmabuf_global,
                    zwp_linux_dmabuf_v1::Request::CreateParams {
                        params_id: NewId(params_id),
                    },
                )
                .unwrap();
            let modifier = gbm_buf.modifier();
            for (idx, plane) in gbm_buf.planes().iter().enumerate() {
                client
                    .raw
                    .send(
                        params_id,
                        zwp_linux_buffer_params_v1::Request::Add {
                            fd: gbm_buf.export(idx).unwrap(),
                            plane_idx: idx as u32,
                            offset: plane.offset,
                            stride: plane.stride,
                            modifier_hi: (modifier >> 32) as u32,
                            modifier_lo: modifier as u32,
                        },
                    )
                    .unwrap();
            }
            let buf_id = client.raw.alloc_id();
            client
                .raw
                .send(
                    params_id,
                    zwp_linux_buffer_params_v1::Request::CreateImmed {
                        buffer_id: NewId(buf_id),
                        width: 160,
                        height: 120,
                        format: chosen_fourcc,
                        flags: 0,
                    },
                )
                .unwrap();
            client
                .raw
                .send(params_id, zwp_linux_buffer_params_v1::Request::Destroy)
                .unwrap();
            (
                ClientDmabuf::Gbm {
                    _device: device,
                    gles,
                    buffer: gbm_buf,
                    fourcc: chosen_fourcc,
                },
                buf_id,
            )
        } else {
            let fd = memfd_create("client-capture-dmabuf", MemfdFlags::CLOEXEC).unwrap();
            let stride = 160u32 * 4;
            ftruncate(&fd, u64::from(stride) * 120).unwrap();
            let params_id = client.raw.alloc_id();
            client
                .raw
                .send(
                    dmabuf_global,
                    zwp_linux_dmabuf_v1::Request::CreateParams {
                        params_id: NewId(params_id),
                    },
                )
                .unwrap();
            client
                .raw
                .send(
                    params_id,
                    zwp_linux_buffer_params_v1::Request::Add {
                        fd: fd.try_clone().unwrap(),
                        plane_idx: 0,
                        offset: 0,
                        stride,
                        modifier_hi: 0,
                        modifier_lo: 0,
                    },
                )
                .unwrap();
            let buf_id = client.raw.alloc_id();
            client
                .raw
                .send(
                    params_id,
                    zwp_linux_buffer_params_v1::Request::CreateImmed {
                        buffer_id: NewId(buf_id),
                        width: 160,
                        height: 120,
                        format: chosen_fourcc,
                        flags: 0,
                    },
                )
                .unwrap();
            client
                .raw
                .send(params_id, zwp_linux_buffer_params_v1::Request::Destroy)
                .unwrap();
            (ClientDmabuf::Memfd { fd, stride }, buf_id)
        }
    };
    let (client_buf, wl_buf_id) = make_client_buf(&mut client);
    let (client_buf2, wl_buf_id2) = make_client_buf(&mut client);

    let capture_into = |client: &mut ThreadWayland,
                        buf_id: u32,
                        buffer_damage: &[(i32, i32, i32, i32)]|
     -> Result<Vec<(i32, i32, i32, i32)>, u32> {
        let frame_id = client.raw.alloc_id();
        client
            .raw
            .send(
                sess.session_id,
                ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame_id) },
            )
            .unwrap();
        client
            .raw
            .send(
                frame_id,
                ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                    buffer: ObjectId(buf_id),
                },
            )
            .unwrap();
        for &(x, y, width, height) in buffer_damage {
            client
                .raw
                .send(
                    frame_id,
                    ext_image_copy_capture_frame_v1::Request::DamageBuffer { x, y, width, height },
                )
                .unwrap();
        }
        client
            .raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Capture)
            .unwrap();
        let mut damage = Vec::new();
        let outcome = loop {
            let msg = client
                .raw
                .next_event(Duration::from_secs(2))
                .unwrap()
                .expect("capture frame event");
            if msg.header.object == frame_id {
                let mut reader = ArgReader::new(&msg.body, client.raw.fds());
                let ev = ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader).unwrap();
                match ev {
                    ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => {
                        damage.push((x, y, width, height));
                    }
                    ext_image_copy_capture_frame_v1::Event::Ready => break Ok(damage),
                    ext_image_copy_capture_frame_v1::Event::Failed { reason } => break Err(reason),
                    ext_image_copy_capture_frame_v1::Event::Transform { .. }
                    | ext_image_copy_capture_frame_v1::Event::PresentationTime { .. } => {}
                }
            }
        };
        client
            .raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Destroy)
            .unwrap();
        outcome
    };

    // Frame 1: drawn straight into the client's dmabuf with full damage and ZERO CPU readback.
    let dmg1 = capture_into(&mut client, wl_buf_id, &[]).expect("frame 1 into dmabuf");
    assert_eq!(dmg1, vec![(0, 0, 160, 120)]);
    assert_eq!(
        compositor.with(|s| s.capture_draw_counts()),
        (1, 0, 0),
        "dmabuf capture must draw on GPU with zero SHM draws and zero CPU readbacks"
    );
    assert_eq!(
        client_buf.read_pixel(80, 60, 160, 120),
        COLOR_A,
        "client dmabuf must hold the window's pixels drawn directly by Fulcrum"
    );

    // Commit a partial damage update to (10, 20, 40, 30) in COLOR_B and capture Frame 2
    // into the SAME dmabuf.
    let updated_buf = app.shm_buffer((160, 120), COLOR_B).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(updated_buf.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 10,
            y: 20,
            width: 40,
            height: 30,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));

    let dmg2 = capture_into(&mut client, wl_buf_id, &[]).expect("frame 2 into dmabuf");
    assert_eq!(dmg2, vec![(10, 20, 40, 30)]);
    assert_eq!(
        compositor.with(|s| s.capture_draw_counts()),
        (2, 0, 0),
        "second dmabuf capture must also perform zero CPU readbacks"
    );
    assert_eq!(
        client_buf.read_pixel(25, 35, 160, 120),
        COLOR_B,
        "damaged rectangle must reflect the new colour"
    );
    assert_eq!(
        client_buf.read_pixel(120, 90, 160, 120),
        COLOR_A,
        "undamaged region of the reused dmabuf must keep previous frame pixels"
    );

    // Frame 3: switch to a fresh second dmabuf with NO client damage_buffer ->
    // Fulcrum must draw the whole buffer so regions from previous frames appear too.
    const COLOR_C: u32 = 0xff22_aa66;
    let updated_buf3 = app.shm_buffer((160, 120), COLOR_C).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(updated_buf3.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 90,
            y: 70,
            width: 30,
            height: 20,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));

    let dmg3 = capture_into(&mut client, wl_buf_id2, &[]).expect("frame 3 into second dmabuf");
    assert_eq!(dmg3, vec![(90, 70, 30, 20)]);
    assert_eq!(compositor.with(|s| s.capture_draw_counts()), (3, 0, 0));
    assert_eq!(
        client_buf2.read_pixel(100, 80, 160, 120),
        COLOR_C,
        "second dmabuf must contain the new damaged region"
    );
    assert_eq!(
        client_buf2.read_pixel(25, 35, 160, 120),
        COLOR_B,
        "switching to a new buffer with no damage_buffer must redraw the whole surface (including Frame 2's region)"
    );
    assert_eq!(
        client_buf2.read_pixel(140, 100, 160, 120),
        COLOR_A,
        "switching to a new buffer with no damage_buffer must also redraw Frame 1's untouched region"
    );

    // Frame 4: switch back to the first dmabuf WITH a partial client damage_buffer
    // covering Frame 3's rect (90, 70, 30, 20) while the window damages (120, 90, 20, 20)
    // -> Fulcrum draws the union (updating (100, 80) to Frame 3's COLOR_C and (130, 100)
    // to Frame 4's COLOR_D while leaving (25, 35) at Frame 2's COLOR_B).
    const COLOR_D: u32 = 0xffcc_3399;
    let updated_buf4 = app.shm_buffer((160, 120), COLOR_D).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(updated_buf4.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 120,
            y: 90,
            width: 20,
            height: 20,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));

    let dmg4 = capture_into(&mut client, wl_buf_id, &[(90, 70, 30, 20)])
        .expect("frame 4 switching back with partial client damage_buffer");
    assert_eq!(dmg4, vec![(120, 90, 20, 20)]);
    assert_eq!(compositor.with(|s| s.capture_draw_counts()), (4, 0, 0));
    assert_eq!(
        client_buf.read_pixel(100, 80, 160, 120),
        COLOR_C,
        "client-supplied damage_buffer region must be redrawn with Frame 3's pixels"
    );
    assert_eq!(
        client_buf.read_pixel(130, 100, 160, 120),
        COLOR_D,
        "compositor-damaged region must be redrawn"
    );
    assert_eq!(
        client_buf.read_pixel(25, 35, 160, 120),
        COLOR_B,
        "region outside compositor damage union client damage_buffer must stay intact"
    );

    // A dmabuf currently held by a live wl_surface must be rejected cleanly with
    // BUFFER_CONSTRAINTS (preventing a GLES read/write feedback loop).
    let held_compositor = client.raw.bind_global("wl_compositor", 6).unwrap();
    let held_surface = client.raw.alloc_id();
    client
        .raw
        .send(
            held_compositor,
            fulcrum_wire::protocol::wayland::wl_compositor::Request::CreateSurface {
                id: NewId(held_surface),
            },
        )
        .unwrap();
    client
        .raw
        .send(
            held_surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(wl_buf_id2)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client.raw.send(held_surface, wl_surface::Request::Commit).unwrap();
    client.roundtrip().unwrap();
    let held_err = capture_into(&mut client, wl_buf_id2, &[]).unwrap_err();
    assert_eq!(
        held_err,
        ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
        "a buffer held by a live wl_surface must not be used as a capture target"
    );
    client.raw.send(held_surface, wl_surface::Request::Destroy).unwrap();

    // Wrong-sized dmabuf fails cleanly with BUFFER_CONSTRAINTS without crashing or closing client.
    if use_render_node {
        let (device, _gles) = render_node_gpu().unwrap();
        let bad_gbm = device
            .create_buffer(32, 32, chosen_fourcc, chosen_mods, gbm::USE_RENDERING)
            .unwrap();
        let params_id = client.raw.alloc_id();
        client
            .raw
            .send(
                dmabuf_global,
                zwp_linux_dmabuf_v1::Request::CreateParams {
                    params_id: NewId(params_id),
                },
            )
            .unwrap();
        let modifier = bad_gbm.modifier();
        for (idx, plane) in bad_gbm.planes().iter().enumerate() {
            client
                .raw
                .send(
                    params_id,
                    zwp_linux_buffer_params_v1::Request::Add {
                        fd: bad_gbm.export(idx).unwrap(),
                        plane_idx: idx as u32,
                        offset: plane.offset,
                        stride: plane.stride,
                        modifier_hi: (modifier >> 32) as u32,
                        modifier_lo: modifier as u32,
                    },
                )
                .unwrap();
        }
        let bad_buf_id = client.raw.alloc_id();
        client
            .raw
            .send(
                params_id,
                zwp_linux_buffer_params_v1::Request::CreateImmed {
                    buffer_id: NewId(bad_buf_id),
                    width: 32,
                    height: 32,
                    format: chosen_fourcc,
                    flags: 0,
                },
            )
            .unwrap();
        let err = capture_into(&mut client, bad_buf_id, &[]).unwrap_err();
        assert_eq!(err, ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS);
        client.raw.send(bad_buf_id, wl_buffer::Request::Destroy).unwrap();
    }

    client.raw.send(wl_buf_id2, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(wl_buf_id, wl_buffer::Request::Destroy).unwrap();
    client.close_session(&sess).unwrap();
}

#[test]
fn stream_excludes_agent_layers_reports_display_and_window_streams_and_stops_on_lock_revoke_close_and_idle() {
    use crowbar_compositor::agent::{ASK_NAMESPACE, MARK_NAMESPACE};
    use fulcrum_wire::{
        ArgReader,
        protocol::{
            ext_image_copy_capture_v1::ext_image_copy_capture_session_v1,
            wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
                anchor::{LEFT, RIGHT, TOP},
                keyboard_interactivity::NONE,
            },
        },
    };

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();

    // Open the Agent's surface, floating mark overlay, and an ask surface, each
    // in a distinct bright colour, to verify a stream leaves every one of them out.
    const DRAWER_COLOR: u32 = 0xffff_00aa;
    const MARK_COLOR: u32 = 0xffaa_ff00;
    const ASK_COLOR: u32 = 0xff00_aaff;
    const WIN_COLOR_1: u32 = 0xff20_4080;
    const WIN_COLOR_2: u32 = 0xff30_9060;

    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (200, 200),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: ON_DEMAND,
            },
            DRAWER_COLOR,
        )
        .unwrap();
    let _mark = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: MARK_NAMESPACE,
                size: (120, 40),
                anchor: TOP | LEFT,
                exclusive_zone: 0,
                keyboard: NONE,
            },
            MARK_COLOR,
        )
        .unwrap();
    let _ask = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: ASK_NAMESPACE,
                size: (160, 120),
                anchor: TOP,
                exclusive_zone: 0,
                keyboard: NONE,
            },
            ASK_COLOR,
        )
        .unwrap();
    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();

    let mut app = compositor.app();
    let win = app
        .open_toplevel("StreamWin", "com.crowbaros.Editor", (220, 160), WIN_COLOR_1)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");
    let sock = lever.create_thread_socket("t-stream").unwrap();
    let mut client = ThreadWayland::connect(&sock.path).unwrap();

    // 1. Without a share, opening a display stream is refused immediately with Stopped.
    assert!(matches!(
        client.open_display_session("TEST-1"),
        Err(CaptureFailure::SessionStopped)
    ));

    // 2. Grant display allowance -> open display stream, verify frame 1 + frame 2
    //    promote to a live display stream, report `active_streams` for display,
    //    draw the standing display outline on screen, and exclude Agent surface,
    //    mark overlay, ask surface, and the standing outline from stream frames.
    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            r#"{"op":"grant_share","thread":"t-stream","kind":"display","scope":"allowance","target":"TEST-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let mut disp_sess = client.open_display_session("TEST-1").expect("open display session");
    let disp_f1 = client.take_frame(&mut disp_sess).expect("display frame 1");
    assert!(!compositor.with(|s| s.has_open_capture_stream()));

    // Update the window so frame 2 renders within cadence and promotes to a stream.
    let buf2 = app.shm_buffer((220, 160), WIN_COLOR_2).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf2.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 220,
            height: 160,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));

    let disp_f2 = client
        .take_frame(&mut disp_sess)
        .expect("display frame 2 promotes stream");
    assert!(compositor.with(|s| s.has_open_capture_stream()));
    let shares = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        shares.contains(r#""active_streams":[{"thread":"t-stream","kind":"display","target":"TEST-1"}]"#),
        "display stream must report active_streams to shell: {shares}"
    );
    // Live compositor output shows the standing accent outline at (0, 0).
    let screen = compositor.screen(0);
    assert_eq!(
        screen.pixel(0, 0),
        Some(crowbar_compositor::FRAME_FOCUSED),
        "watched display must show its standing outline on screen"
    );
    // Stream frames must leave out Agent surface, mark, ask, and the standing outline itself.
    for frame in [&disp_f1, &disp_f2] {
        let mut saw_forbidden = false;
        for &chunk in frame.pixels.as_chunks::<4>().0 {
            let argb = u32::from_le_bytes(chunk);
            if argb == DRAWER_COLOR || argb == MARK_COLOR || argb == ASK_COLOR {
                saw_forbidden = true;
                break;
            }
        }
        assert!(
            !saw_forbidden,
            "stream frame must exclude Agent surface, mark overlay, and ask cards"
        );
        // Top-left corner (0, 0) in the captured frame must be flat canvas, not the standing outline.
        let tl = frame.pixel_rgba(0, 0);
        let bg = crowbar_compositor::BACKGROUND;
        assert_eq!(
            tl,
            [
                ((bg >> 16) & 0xff) as u8,
                ((bg >> 8) & 0xff) as u8,
                (bg & 0xff) as u8,
                0xff
            ],
            "stream frame must not include its own standing capture outline"
        );
    }

    // 3. Desktop lock stops the display stream immediately and clears outline + active_streams.
    assert_eq!(ask_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "desktop lock must stop open capture streams"
    );
    let shares_locked = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        !shares_locked.contains("active_streams"),
        "desktop lock must clear active_streams: {shares_locked}"
    );
    assert!(matches!(
        client.take_frame(&mut disp_sess),
        Err(CaptureFailure::SessionStopped
            | CaptureFailure::FrameFailed(ext_image_copy_capture_frame_v1::failure_reason::STOPPED))
    ));
    client.close_session(&disp_sess).unwrap();

    // Unlock and verify revoke + window close + idle timeout each end a window stream cleanly.
    assert_eq!(ask_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(
        ask_reply(
            &mut control,
            r#"{"op":"revoke_share","thread":"t-stream","kind":"display"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-stream","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );

    // 4. Parked frame promoted to stream -> share revocation fails parked frame with STOPPED and clears stream.
    let mut win_sess = client.open_window_session(&win_id).expect("open window session");
    let _wf1 = client.take_frame(&mut win_sess).expect("window frame 1");
    let stride = win_sess.width * 4;
    let byte_len = (stride * win_sess.height) as usize;
    let fd = memfd_create("park-revoke", MemfdFlags::CLOEXEC).unwrap();
    ftruncate(&fd, byte_len as u64).unwrap();
    let pool = client.raw.alloc_id();
    client
        .raw
        .send(
            client.shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool),
                fd,
                size: byte_len as i32,
            },
        )
        .unwrap();
    let buf = client.raw.alloc_id();
    client
        .raw
        .send(
            pool,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(buf),
                offset: 0,
                width: win_sess.width as i32,
                height: win_sess.height as i32,
                stride: stride as i32,
                format: wl_shm::format::ARGB8888,
            },
        )
        .unwrap();
    let parked_frame = client.raw.alloc_id();
    client
        .raw
        .send(
            win_sess.session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame {
                frame: NewId(parked_frame),
            },
        )
        .unwrap();
    client
        .raw
        .send(
            parked_frame,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer: ObjectId(buf) },
        )
        .unwrap();
    client
        .raw
        .send(parked_frame, ext_image_copy_capture_frame_v1::Request::Capture)
        .unwrap();
    std::thread::sleep(Duration::from_millis(170));
    assert!(compositor.with(|s| s.has_open_capture_stream()));

    assert_eq!(
        ask_reply(
            &mut control,
            r#"{"op":"revoke_share","thread":"t-stream","kind":"window"}"#
        ),
        r#"{"reply":"ok"}"#
    );
    let mut saw_failed_stopped = false;
    let mut saw_session_stopped = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !(saw_failed_stopped && saw_session_stopped) && Instant::now() < deadline {
        let Some(msg) = client.raw.next_event(Duration::from_millis(200)).unwrap() else {
            continue;
        };
        let mut r = ArgReader::new(&msg.body, client.raw.fds());
        if msg.header.object == parked_frame {
            if let Ok(ext_image_copy_capture_frame_v1::Event::Failed { reason }) =
                ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)
            {
                assert_eq!(reason, ext_image_copy_capture_frame_v1::failure_reason::STOPPED);
                saw_failed_stopped = true;
            }
        } else if msg.header.object == win_sess.session_id
            && let Ok(ext_image_copy_capture_session_v1::Event::Stopped) =
                ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut r)
        {
            saw_session_stopped = true;
        } else {
            client.handle_shared_event(&msg);
        }
    }
    assert!(saw_failed_stopped && saw_session_stopped);
    assert!(!compositor.with(|s| s.has_open_capture_stream()));
    assert!(!compositor.with(|s| s.has_active_capture_outline()));
    client
        .raw
        .send(parked_frame, ext_image_copy_capture_frame_v1::Request::Destroy)
        .unwrap();
    client.raw.send(buf, wl_buffer::Request::Destroy).unwrap();
    client.raw.send(pool, wl_shm_pool::Request::Destroy).unwrap();
    client.close_session(&win_sess).unwrap();
    client.roundtrip().unwrap();

    // 5. Re-grant window share, promote a new stream, and verify closing the window
    //    stops the stream and clears active_streams immediately.
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-stream","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    client.roundtrip().unwrap();
    let mut win_sess2 = client.open_window_session(&win_id).expect("reopen window session");
    let _ = client.take_frame(&mut win_sess2).unwrap();
    let buf3 = app.shm_buffer((220, 160), 0xff88_44aa).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf3.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 220,
            height: 160,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let _ = client.take_frame(&mut win_sess2).unwrap();
    assert!(compositor.with(|s| s.has_open_capture_stream()));

    drop(app);
    let deadline = Instant::now() + Duration::from_secs(2);
    while compositor.with(|s| s.has_open_capture_stream()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "closing the watched window must end the stream immediately"
    );
    assert!(!ask_reply(&mut control, r#"{"op":"list_shares"}"#).contains("active_streams"));
    client.close_session(&win_sess2).unwrap();

    // 6. Idle timeout: an open stream that stops asking for frames clears its
    //    standing outline and active_streams after STREAM_IDLE_TIMEOUT (2s).
    let mut app2 = compositor.app();
    let win2 = app2
        .open_toplevel("IdleStreamWin", "com.crowbaros.Editor", (180, 120), WIN_COLOR_1)
        .unwrap();
    app2.roundtrip().unwrap();
    let win2_id = window_ids(&mut lever).into_iter().next().expect("win2 id");
    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-stream","kind":"window","scope":"allowance","target":"{win2_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let mut idle_sess = client.open_window_session(&win2_id).unwrap();
    let _ = client.take_frame(&mut idle_sess).unwrap();
    let buf4 = app2.shm_buffer((180, 120), WIN_COLOR_2).unwrap();
    app2.request(
        win2.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf4.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app2.request(
        win2.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 180,
            height: 120,
        },
    )
    .unwrap();
    app2.request(win2.surface, wl_surface::Request::Commit).unwrap();
    app2.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let _ = client.take_frame(&mut idle_sess).unwrap();
    assert!(compositor.with(|s| s.has_open_capture_stream()));

    std::thread::sleep(Duration::from_millis(2250));
    assert!(
        !compositor.with(|s| s.has_open_capture_stream()),
        "a stream left idle with no waiting frame must clear after STREAM_IDLE_TIMEOUT"
    );
    assert!(!ask_reply(&mut control, r#"{"op":"list_shares"}"#).contains("active_streams"));
    client.close_session(&idle_sess).unwrap();
}

#[test]
fn abrupt_watcher_or_watched_app_disconnect_immediately_notifies_shell_and_stops_stream() {
    use fulcrum_wire::{ArgReader, protocol::ext_image_copy_capture_v1::ext_image_copy_capture_session_v1};

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor, &mut control);

    let wait_control_event = |control: &mut Control, pred: &dyn Fn(&str) -> bool| -> String {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(frame) = control.frame()
                && pred(&frame)
            {
                return frame;
            }
        }
        panic!("timed out waiting for expected control event");
    };

    // Open a window on workspace 1, then switch to workspace 2 so the watched window
    // lives on a hidden workspace (no screen redraws to wake the event loop).
    let mut app = compositor.app();
    let win = app
        .open_toplevel("HiddenWatch", "com.crowbaros.Editor", (160, 120), 0xff22_5588)
        .unwrap();
    app.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");
    assert_eq!(
        ask_reply(&mut control, r#"{"op":"focus_workspace","id":2}"#),
        r#"{"reply":"ok"}"#
    );

    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-abrupt","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let sock = lever.create_thread_socket("t-abrupt").unwrap();

    // 1. Watcher promotes a stream on the hidden window, then drops its socket abruptly
    //    without sending session.destroy. Fulcrum must push `shares_changed` clearing
    //    `active_streams` without waiting for any unrelated event.
    let mut watcher = ThreadWayland::connect(&sock.path).unwrap();
    let mut sess = watcher.open_window_session(&win_id).unwrap();
    let _ = watcher.take_frame(&mut sess).unwrap();
    let buf2 = app.shm_buffer((160, 120), 0xff88_5522).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf2.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 160,
            height: 120,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let _ = watcher.take_frame(&mut sess).unwrap();
    let saw_active = wait_control_event(&mut control, &|m| {
        m.contains(r#""event":"shares_changed""#) && !m.contains(r#""active_streams":[]"#)
    });
    assert!(
        saw_active.contains(&win_id),
        "expected active_streams event: {saw_active}"
    );

    drop(watcher);
    let saw_cleared = wait_control_event(&mut control, &|m| {
        m.contains(r#""event":"shares_changed""#) && m.contains(r#""active_streams":[]"#)
    });
    assert!(
        saw_cleared.contains(r#""active_streams":[]"#),
        "abrupt watcher disconnect must immediately push shares_changed clearing active_streams: {saw_cleared}"
    );

    // 2. Open a second watcher stream on the hidden window, then drop the watched app
    //    abruptly. Fulcrum must immediately send `Stopped` to the watcher AND push
    //    `shares_changed` clearing `active_streams` to the shell.
    let mut watcher2 = ThreadWayland::connect(&sock.path).unwrap();
    let mut sess2 = watcher2.open_window_session(&win_id).unwrap();
    let _ = watcher2.take_frame(&mut sess2).unwrap();
    let buf3 = app.shm_buffer((160, 120), 0xff44_aa44).unwrap();
    app.request(
        win.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf3.buffer)),
            x: 0,
            y: 0,
        },
    )
    .unwrap();
    app.request(
        win.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: 160,
            height: 120,
        },
    )
    .unwrap();
    app.request(win.surface, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let _ = watcher2.take_frame(&mut sess2).unwrap();
    let _ = wait_control_event(&mut control, &|m| {
        m.contains(r#""event":"shares_changed""#) && !m.contains(r#""active_streams":[]"#)
    });

    drop(app);
    let mut saw_stopped = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !saw_stopped && Instant::now() < deadline {
        if let Some(msg) = watcher2.raw.next_event(Duration::from_millis(200)).unwrap()
            && msg.header.object == sess2.session_id
        {
            let mut r = ArgReader::new(&msg.body, watcher2.raw.fds());
            if matches!(
                ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut r),
                Ok(ext_image_copy_capture_session_v1::Event::Stopped)
            ) {
                saw_stopped = true;
            }
        }
    }
    assert!(
        saw_stopped,
        "abrupt disconnect of watched hidden-workspace app must immediately stop the watcher session"
    );
    let saw_app_cleared = wait_control_event(&mut control, &|m| {
        m.contains(r#""event":"shares_changed""#) && m.contains(r#""active_streams":[]"#)
    });
    assert!(
        saw_app_cleared.contains(r#""active_streams":[]"#),
        "abrupt watched-app disconnect must immediately clear active_streams on shell control: {saw_app_cleared}"
    );
}

/// A turn takes the timers that ran out before it reads its clients. A frame
/// that completes in the turn the stream's idle timer runs out has renewed the
/// stream, so the old timer must not end it.
#[test]
fn a_frame_completed_in_the_turn_the_idle_timer_runs_out_keeps_the_stream() {
    // Fulcrum's `STREAM_IDLE_TIMEOUT`, and a little more.
    const PAST_IDLE: Duration = Duration::from_millis(2300);

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor, &mut control);

    let mut app = compositor.app();
    let win = app
        .open_toplevel("RenewedWatch", "com.crowbaros.Editor", (160, 120), 0xff22_5588)
        .unwrap();
    app.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let win_id = window_ids(&mut lever).into_iter().next().expect("window id");

    assert_eq!(ask_reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    human_key(&compositor);
    assert_eq!(
        ask_reply(
            &mut control,
            &format!(
                r#"{{"op":"grant_share","thread":"t-renew","kind":"window","scope":"allowance","target":"{win_id}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
    let sock = lever.create_thread_socket("t-renew").unwrap();

    let redraw = |app: &mut crowbar_probe::Client, colour: u32| {
        let buffer = app.shm_buffer((160, 120), colour).unwrap();
        app.request(
            win.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
        app.request(
            win.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: 160,
                height: 120,
            },
        )
        .unwrap();
        app.request(win.surface, wl_surface::Request::Commit).unwrap();
        app.roundtrip().unwrap();
        std::thread::sleep(Duration::from_millis(25));
    };

    // Two frames close together make the session a stream, and the second
    // sets its idle timer.
    let mut watcher = ThreadWayland::connect(&sock.path).unwrap();
    let mut sess = watcher.open_window_session(&win_id).unwrap();
    let _ = watcher.take_frame(&mut sess).unwrap();
    redraw(&mut app, 0xff88_5522);
    let _ = watcher.take_frame(&mut sess).unwrap();
    let streaming = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        streaming.contains(r#""active_streams":[{"thread":"t-renew""#),
        "two frames close together must make a stream: {streaming}"
    );

    // The window changes, so the next frame completes as soon as it is asked
    // for. Fulcrum is then held past the idle timer's deadline while the
    // watcher asks, so one turn finds both the request and the timer.
    redraw(&mut app, 0xff44_aa44);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let frame = std::thread::scope(|scope| {
        let (watcher, sess) = (&mut watcher, &mut sess);
        let asking = scope.spawn(move || {
            held_rx.recv().unwrap();
            watcher.take_frame(sess)
        });
        compositor.with(move |_| {
            held_tx.send(()).unwrap();
            std::thread::sleep(PAST_IDLE);
        });
        asking.join().unwrap()
    });
    frame.expect("the frame asked for while Fulcrum was held completes");

    let renewed = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        renewed.contains(r#""active_streams":[{"thread":"t-renew""#),
        "the idle timer the new frame replaced must not end the stream: {renewed}"
    );

    // The renewed stream still ends once it has been idle for its timeout.
    std::thread::sleep(PAST_IDLE);
    let ended = ask_reply(&mut control, r#"{"op":"list_shares"}"#);
    assert!(
        !ended.contains("active_streams"),
        "an idle stream ends after its timeout: {ended}"
    );
}

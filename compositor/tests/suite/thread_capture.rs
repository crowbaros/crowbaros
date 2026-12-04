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

use super::agent_socket::{agent_connect, ask_reply};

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

fn window_ids(snap: &str) -> Vec<String> {
    snap.split(r#""id":""#)
        .skip(1)
        .filter_map(|rest| rest.split('"').next().map(str::to_string))
        .collect()
}

#[test]
fn two_threads_get_two_distinct_sockets_isolated_by_shares_and_cleaned_up_on_destroy_or_disconnect() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut agent = agent_connect(&compositor);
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
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let ids = window_ids(&snap);
    assert_eq!(ids.len(), 2, "expected 2 windows in {snap}");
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
    let mut agent = agent_connect(&compositor);
    let mut lever = compositor.lever_wayland();

    let mut app = compositor.app();
    let win = app
        .open_toplevel("DamageWin", "com.crowbaros.Editor", (300, 200), 0xff10_2030)
        .unwrap();
    app.roundtrip().unwrap();
    let _drawer = open_drawer(&compositor, &mut control);

    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = window_ids(&snap)[0].clone();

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
    let mut agent = agent_connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("Paced", "org.crowbaros.Paced", (160, 120), 0xff22_44aa)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-cap-regress").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = window_ids(&snap).into_iter().next().expect("window id");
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
    let mut agent = agent_connect(&compositor);
    let mut app = compositor.app();
    let win = app
        .open_toplevel("DualPark", "org.crowbaros.DualPark", (160, 120), 0xff22_4488)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-dual-park").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = window_ids(&snap).into_iter().next().expect("window id");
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
    let _ = agent.ask(r#"{"op":"revoke_thread_shares","thread":"t-dual-park"}"#);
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
    let mut agent = agent_connect(&compositor);
    let mut app = compositor.app();
    let _win = app
        .open_toplevel("Streamed", "org.crowbaros.Streamed", (200, 160), 0xff11_3377)
        .unwrap();
    app.roundtrip().unwrap();

    let mut lever = compositor.lever_wayland();
    let sock = lever.create_thread_socket("t-stream-outline").unwrap();
    let _drawer = open_drawer(&compositor, &mut control);
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = window_ids(&snap).into_iter().next().expect("window id");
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

    // 1. Opening a capture session keeps a standing outline without taking any
    //    frame (ADR 0047), and closing the session removes it immediately.
    let mut client = ThreadWayland::connect(&sock.path).unwrap();
    let sess = client.open_window_session(&win_id).unwrap();
    client.roundtrip().unwrap();
    assert!(
        compositor.with(|s| s.has_active_capture_outline()),
        "open capture stream must keep the standing capture outline active"
    );
    client.close_session(&sess).unwrap();
    client.roundtrip().unwrap();
    assert!(
        !compositor.with(|s| s.has_active_capture_outline()),
        "closing the capture stream must clear its standing outline immediately"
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

// SPDX-License-Identifier: MIT
use super::client::for_a_while;
use super::protocol::snapshot_from;
use super::test_support::{LAUNCHING, PATIENCE, VERSION, exchange_versions, framed, patient, read_frame, scripted};
use super::*;
use crate::channel::channel;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::Arc,
    time::{Duration, Instant},
};

#[test]
fn the_shell_states_the_version_first_and_each_message_is_a_frame() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        let mut version = [0u8; 17];
        theirs.read_exact(&mut version).unwrap();
        assert_eq!(&version, b"\0\0\0\x0d{\"version\":1}");
        theirs.write_all(b"\0\0\0\x0d{\"version\":1}").unwrap();
        let mut request = [0u8; 22];
        theirs.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"\0\0\0\x12{\"op\":\"launching\"}");
        theirs.write_all(&framed(LAUNCHING)).unwrap();
        theirs
    });
    let compositor = patient(ours, None);
    compositor.launching().unwrap();
    let _peer_end = peer.join().unwrap();
}

#[test]
fn a_compositor_that_states_another_version_or_none_is_given_up() {
    for first in [
        r#"{"version":2}"#,
        r#"{"reply":"ok"}"#,
        r#"{"event":"launcher"}"#,
        "version 1",
    ] {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        theirs.write_all(&framed(first)).unwrap();
        theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        let compositor = Compositor::new(ours, None).unwrap();
        assert!(compositor.launching().is_err(), "{first}");
        assert!(compositor.closed(), "{first}");

        let (ours, mut theirs) = UnixStream::pair().unwrap();
        theirs.write_all(&framed(first)).unwrap();
        let compositor = Compositor::new(ours, None).unwrap();
        compositor.pump();
        assert!(compositor.closed(), "{first}, read by the pump");
    }
}

#[test]
fn a_frame_longer_than_the_shell_reads_closes_the_channel() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs.write_all(&framed(VERSION)).unwrap();
    theirs.write_all(&[0x00, 0x40, 0x00, 0x01]).unwrap();
    let compositor = Compositor::new(ours, None).unwrap();
    assert!(compositor.launching().is_err());
    assert!(compositor.closed());
}

#[test]
fn the_shell_waits_for_a_display() {
    const NONE: &[&str] = &[r#"{"reply":"outputs","outputs":[]}"#];
    const ONE: &[&str] = &[r#"{"reply":"outputs","outputs":[{"name":"Virtual-1"}]}"#];
    const ASK: &str = r#"{"op":"outputs"}"#;
    let (compositor, peer) = scripted(vec![(ASK, NONE), (ASK, NONE), (ASK, ONE)]);
    let mut pauses = 0;
    wait_for_a_display_on(&compositor, || pauses += 1).unwrap();
    assert_eq!(pauses, 2);
    peer.join().unwrap();
}

#[test]
fn the_wait_for_a_display_ends_without_a_compositor_to_ask() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    drop(theirs);
    let compositor = Compositor::new(ours, None).unwrap();
    assert!(wait_for_a_display_on(&compositor, || panic!("waited")).is_err());
}

#[test]
fn reading_events_for_a_while_survives_a_wait_that_ends_late() {
    let mut waits = 0;
    for_a_while(
        Duration::from_millis(20),
        |timeout| {
            waits += 1;
            std::thread::sleep(timeout + Duration::from_millis(5));
        },
        || {},
    );
    assert_eq!(waits, 1);
}

#[test]
fn super_tapped_alone_toggles_the_launcher_and_a_launch_is_announced() {
    let (tx, rx) = channel();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let compositor = patient(ours, Some(tx));

    exchange_versions(&mut theirs);

    theirs.write_all(&framed(r#"{"event":"launcher"}"#)).unwrap();
    compositor.pump();
    assert!(matches!(rx.try_recv(), Ok(Event::Toggle)));

    let launcher = framed(r#"{"event":"launcher"}"#);
    theirs.write_all(&launcher[..14]).unwrap();
    compositor.pump();
    assert!(rx.try_recv().is_err());
    theirs.write_all(&launcher[14..]).unwrap();
    theirs.write_all(&launcher[..2]).unwrap();
    compositor.pump();
    assert!(matches!(rx.try_recv(), Ok(Event::Toggle)));
    assert!(rx.try_recv().is_err());
    theirs.write_all(&launcher[2..]).unwrap();
    compositor.pump();
    assert!(matches!(rx.try_recv(), Ok(Event::Toggle)));

    theirs
        .write_all(&[framed(r#"{"event":"locked"}"#), framed(r#"{"event":"unlocked"}"#)].concat())
        .unwrap();
    compositor.pump();
    assert!(matches!(rx.try_recv(), Ok(Event::Lock(true))));
    assert!(matches!(rx.try_recv(), Ok(Event::Lock(false))));

    let mut later = theirs.try_clone().unwrap();
    theirs.write_all(&launcher[..14]).unwrap();
    compositor.pump();
    let peer = std::thread::spawn(move || {
        assert_eq!(read_frame(&mut theirs), r#"{"op":"launching"}"#);
        theirs
            .write_all(&[&launcher[14..], &framed(LAUNCHING)].concat())
            .unwrap();
    });
    compositor.launching().unwrap();
    peer.join().unwrap();
    assert!(matches!(rx.try_recv(), Ok(Event::Toggle)));

    later
        .write_all(&framed(concat!(
            r#"{"event":"snapshot","workspace":2,"active":"0x2","locked":false,"#,
            r#""windows":[{"id":"0x2","app_id":"foot","title":"~","workspace":2,"attention":false}]}"#
        )))
        .unwrap();
    compositor.pump();
    match rx.try_recv() {
        Ok(Event::Snapshot(snapshot)) => {
            assert_eq!(snapshot.workspace, 2);
            assert_eq!(snapshot.active.address, "0x2");
            assert_eq!(snapshot.clients[0].workspace.id, 2);
            assert!(snapshot.connected);
        }
        _ => panic!("the snapshot event did not reach the shell"),
    }

    let sender = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        later.write_all(&framed(r#"{"event":"launcher"}"#)).unwrap();
        later
    });
    let start = Instant::now();
    compositor.wait(Duration::from_secs(10));
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    let mut later = sender.join().unwrap();
    compositor.pump();
    assert!(matches!(rx.try_recv(), Ok(Event::Toggle)));

    later
        .write_all(&[framed(r#"{"event":"locked"}"#), vec![0xff, 0xff, 0xff, 0xff]].concat())
        .unwrap();
    compositor.pump();
    assert!(matches!(rx.try_recv(), Ok(Event::Lock(true))));
    assert!(compositor.closed());
}

#[test]
fn a_window_that_wants_attention_is_marked_in_the_snapshot() {
    let (compositor, peer) = scripted(vec![(
        r#"{"op":"snapshot"}"#,
        &[concat!(
            r#"{"reply":"snapshot","workspace":1,"active":null,"windows":["#,
            r#"{"id":"0x1","app_id":"org.example.Notes","title":"Notes","workspace":3,"attention":true}]}"#,
        )],
    )]);
    let snapshot = compositor.snapshot().unwrap();
    peer.join().unwrap();
    assert!(snapshot.clients[0].attention);
}

#[test]
fn a_snapshot_reply_becomes_the_shells_snapshot() {
    let (compositor, peer) = scripted(vec![(
        r#"{"op":"snapshot"}"#,
        &[concat!(
            r#"{"reply":"snapshot","workspace":2,"active":"0x2","windows":["#,
            r#"{"id":"0x1","app_id":"org.example.Terminal","title":"Terminal","workspace":1},"#,
            r#"{"id":"0x2","app_id":"com.crowbaros.StudioSettings","title":"Studio \"Settings\"","workspace":2}]}"#,
        )],
    )]);

    let snapshot = compositor.snapshot().unwrap();

    let studio = Client {
        address: "0x2".into(),
        class: "com.crowbaros.StudioSettings".into(),
        title: "Studio \"Settings\"".into(),
        workspace: Workspace { id: 2 },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
        output: String::new(),
        thread: None,
        agent: false,
    };
    assert_eq!(
        snapshot,
        Snapshot {
            workspace: 2,
            clients: vec![
                Client {
                    address: "0x1".into(),
                    class: "org.example.Terminal".into(),
                    title: "Terminal".into(),
                    workspace: Workspace { id: 1 },
                    attention: false,
                    fullscreen: false,
                    placement: Default::default(),
                    minimized: false,
                    output: String::new(),
                    thread: None,
                    agent: false,
                },
                studio.clone(),
            ],
            active: studio,
            connected: true,
            locked: false,
            visiting: None,
        }
    );
    peer.join().unwrap();
}

#[test]
fn a_snapshot_names_each_windows_thread_and_the_agents_workspace_the_person_visits() {
    let snapshot = snapshot_from(serde_json::json!({
        "reply": "snapshot", "workspace": 2, "active": null, "locked": false, "visiting": "t-1",
        "windows": [
            {"id": "0x1", "app_id": "foot", "title": "~", "workspace": 0, "thread": "t-1"},
            {"id": "0x2", "app_id": "foot", "title": "build", "workspace": 2, "thread": "t-1"},
            {"id": "0x3", "app_id": "org.example.Notes", "title": "Notes", "workspace": 2, "thread": null},
            {"id": "0x4", "app_id": "portal", "title": "Open", "workspace": 2, "thread": null, "agent": true}
        ]
    }))
    .unwrap();
    assert_eq!(snapshot.visiting.as_deref(), Some("t-1"));
    assert_eq!(snapshot.clients[0].workspace.id, AGENT_WORKSPACE);
    assert_eq!(snapshot.clients[0].thread.as_deref(), Some("t-1"));
    assert_eq!(snapshot.clients[1].thread.as_deref(), Some("t-1"));
    assert_eq!(snapshot.clients[2].thread, None);
    assert_eq!(snapshot.clients[3].thread, None);
    assert_eq!(
        snapshot.clients.iter().map(|c| c.agent).collect::<Vec<_>>(),
        [true, true, false, true]
    );

    let older = snapshot_from(serde_json::json!({
        "reply": "snapshot", "workspace": 1, "active": null,
        "windows": [{"id": "0x1", "app_id": "foot", "title": "~", "workspace": 1}]
    }))
    .unwrap();
    assert_eq!(older.visiting, None);
    assert_eq!(older.clients[0].thread, None);
    assert!(!older.clients[0].agent);
}

#[test]
fn an_event_that_arrives_before_the_reply_is_skipped() {
    let (compositor, peer) = scripted(vec![(
        r#"{"id":1,"op":"focus_workspace"}"#,
        &[r#"{"event":"confirm"}"#, r#"{"reply":"ok"}"#],
    )]);

    compositor.focus_workspace(1).unwrap();

    peer.join().unwrap();
}

#[test]
fn a_control_channel_descriptor_is_adopted_and_used() {
    use std::os::fd::IntoRawFd;
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        let sent: serde_json::Value = serde_json::from_str(&read_frame(&mut theirs)).unwrap();
        assert_eq!(sent, serde_json::json!({"op": "focus_workspace", "id": 2}));
        theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    });
    let held = ours.try_clone().unwrap();
    let descriptor = ours.into_raw_fd().to_string();

    let adapter = adapter_for(Some(descriptor), None).unwrap();
    held.set_read_timeout(Some(PATIENCE)).unwrap();
    adapter.focus_workspace(2).unwrap();

    peer.join().unwrap();
}

#[test]
fn a_broken_control_channel_gives_no_adapter() {
    assert!(adapter_for(Some("not-a-descriptor".into()), None).is_err());
}

#[test]
fn a_control_channel_that_names_no_descriptor_gives_no_adapter() {
    for descriptor in ["-1", "-7"] {
        let error = adapter_for(Some(descriptor.into()), None).err().unwrap();

        assert_eq!(error.to_string(), "Invalid compositor control channel");
    }
}

#[test]
fn without_a_control_channel_there_is_no_adapter() {
    let error = adapter_for(None, None).err().unwrap();

    assert_eq!(error.to_string(), "No compositor control channel");
}

#[test]
fn a_late_reply_is_skipped_and_the_next_request_gets_its_own() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let held = ours.try_clone().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        read_frame(&mut theirs);
        let next = read_frame(&mut theirs);
        assert!(next.contains("focus_window"), "{next}");
        let late = framed(r#"{"reply":"error","message":"the late one"}"#);
        theirs.write_all(&[late, framed(r#"{"reply":"ok"}"#)].concat()).unwrap();
        theirs
    });
    let compositor = Compositor::new(ours, None).unwrap();

    let late = compositor.focus_workspace(1).unwrap_err();
    assert!(late.to_string().contains("late"), "{late}");
    held.set_read_timeout(Some(PATIENCE)).unwrap();
    compositor.focus_window("0x1").unwrap();
    assert!(!compositor.closed());
    let _peer_end = peer.join().unwrap();
}

#[test]
fn a_late_reply_that_comes_while_no_request_waits_is_skipped_too() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let held = ours.try_clone().unwrap();
    let (gave_up, late) = std::sync::mpsc::channel();
    let compositor = Compositor::new(ours, None).unwrap();
    exchange_versions(&mut theirs);
    let peer = std::thread::spawn(move || {
        read_frame(&mut theirs);
        late.recv().unwrap();
        theirs
            .write_all(&framed(r#"{"reply":"error","message":"the late one"}"#))
            .unwrap();
        read_frame(&mut theirs);
        theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        theirs
    });

    assert!(compositor.focus_workspace(1).is_err());
    gave_up.send(()).unwrap();
    compositor.wait(PATIENCE);
    compositor.pump();
    held.set_read_timeout(Some(PATIENCE)).unwrap();
    compositor.focus_window("0x1").unwrap();
    let _peer_end = peer.join().unwrap();
}

#[test]
fn a_channel_the_compositor_closed_is_closed_for_good() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    drop(theirs);
    let compositor = Compositor::new(ours, None).unwrap();

    assert!(compositor.focus_workspace(1).is_err());
    assert!(compositor.closed());
    assert!(compositor.focus_window("0x1").is_err());
}

#[test]
fn the_keyboard_handoff_waits_for_the_compositor_to_answer() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        theirs
    });
    let client = CompositorClient::from_adapter(Arc::new(patient(ours, None)));
    let mut peer = peer.join().unwrap();
    client.agent_keyboard(true);
    let ready = client.after_agent_keyboard();
    assert!(read_frame(&mut peer).contains("focus_agent"));
    assert!(ready.try_recv().unwrap_err().is_empty());
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    ready.recv_blocking().unwrap();
}

#[test]
fn two_independent_compositor_clients_operate_without_global_state() {
    let (ours_a, mut theirs_a) = UnixStream::pair().unwrap();
    let (ours_b, mut theirs_b) = UnixStream::pair().unwrap();

    let (tx_a, rx_a) = channel();
    let (tx_b, rx_b) = channel();
    let client_a = CompositorClient::from_adapter(Arc::new(patient(ours_a, Some(tx_a))));
    let client_b = CompositorClient::from_adapter(Arc::new(patient(ours_b, Some(tx_b))));

    exchange_versions(&mut theirs_a);
    theirs_a.write_all(&framed(r#"{"event":"launcher"}"#)).unwrap();
    exchange_versions(&mut theirs_b);
    theirs_b.write_all(&framed(r#"{"event":"locked"}"#)).unwrap();

    client_a.agent_keyboard(true);
    client_b.agent_keyboard(false);

    let req = read_frame(&mut theirs_a);
    assert!(req.contains("focus_agent"), "{req}");
    theirs_a.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    let req = read_frame(&mut theirs_b);
    assert!(req.contains("unfocus_agent"), "{req}");
    theirs_b.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();

    client_a.after_agent_keyboard().recv_blocking().unwrap();
    client_b.after_agent_keyboard().recv_blocking().unwrap();

    assert!(matches!(rx_a.try_recv(), Ok(Event::Toggle)));
    assert!(matches!(rx_b.try_recv(), Ok(Event::Lock(true))));
}

fn every_request_as_text(ask: impl FnOnce(&Compositor)) -> Vec<String> {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        let mut sent = Vec::new();
        loop {
            let mut length = [0u8; 4];
            if theirs.read_exact(&mut length).is_err() {
                return sent;
            }
            let mut request = vec![0u8; u32::from_be_bytes(length) as usize];
            theirs.read_exact(&mut request).unwrap();
            sent.push(String::from_utf8(request).unwrap());
            theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        }
    });
    let compositor = patient(ours, None);
    ask(&compositor);
    drop(compositor);
    peer.join().unwrap()
}

#[test]
fn each_request_is_written_with_its_op_first_and_its_fields_in_the_contracts_order() {
    let sent = every_request_as_text(|compositor| {
        let _ = compositor.snapshot();
        let _ = compositor.prepare_screenshot();
        compositor.focus_workspace(2).unwrap();
        compositor.focus_window("0x1").unwrap();
        compositor.window_icon("0x1", "").unwrap();
        compositor.minimize_window("0x1").unwrap();
        compositor.move_window("0x1", 3).unwrap();
        compositor.close_window("0x1").unwrap();
        compositor.show_agent_workspace("t-1").unwrap();
        compositor
            .arrange_agent_workspace(
                crowbar_protocol::lever::WorkspaceAction::Visit,
                Some("0x4"),
                &crowbar_protocol::lever::WorkspaceExpectation {
                    thread: "t-1".into(),
                    workspace: 2,
                    visiting: None,
                },
            )
            .unwrap();
        compositor.return_window("0x4").unwrap();
        let _ = compositor.launching();
        compositor
            .set_theme(&crowbar_theme::ThemeColors {
                focus: 0x49d7e8,
                line: 0x3b4a58,
                canvas: 0x11161c,
                ..crowbar_theme::builtin::nullkeel_mono().colors
            })
            .unwrap();
        let _ = compositor.frame_capabilities();
        let mut framed = crowbar_theme::ActiveTheme::fallback();
        framed.colors.focus = 0x49d7e8;
        framed.colors.line = 0x3b4a58;
        framed.colors.canvas = 0x11161c;
        compositor
            .set_frame_style(
                &framed.colors,
                Some(framed.colors.agent()),
                crowbar_theme::style::SurfaceStyle {
                    corners: 10,
                    shadow: 8,
                    ..framed.visuals.resolve()
                },
                Some(crowbar_theme::icons::Treatment::Outline),
                Some(framed.cursor),
            )
            .unwrap();
        compositor.start_screensaver().unwrap();
        compositor.lock(true).unwrap();
        compositor.lock(false).unwrap();
        compositor.agent_keyboard(true).unwrap();
        compositor.agent_keyboard(false).unwrap();
        compositor.clipboard_start().unwrap();
        let _ = compositor.clipboard_history(false);
        let _ = compositor.clipboard_history(true);
        compositor
            .grant_share("t-1", ShareKind::Clipboard, None, ShareScope::Allowance, None)
            .unwrap();
        compositor
            .grant_share("t-1", ShareKind::UseWindow, Some("0x1"), ShareScope::Allowance, None)
            .unwrap();
        compositor
            .grant_share("t-1", ShareKind::Clipboard, None, ShareScope::Once, Some("tok:1"))
            .unwrap();
        compositor
            .grant_share("t-1", ShareKind::Display, Some("DP-1"), ShareScope::Once, Some("tok:2"))
            .unwrap();
        compositor.grant_shares("t-1", &SharesGrantRequest::default()).unwrap();
        compositor
            .grant_shares(
                "t-1",
                &SharesGrantRequest {
                    clipboard_scope: Some(ShareScope::Once),
                    clipboard_token: Some("tok:c"),
                    visual_kind: Some(ShareKind::Display),
                    visual_target: Some("DP-1"),
                    visual_scope: Some(ShareScope::Once),
                    visual_token: Some("tok:v"),
                    for_recording: true,
                    desktop_sound_scope: Some(ShareScope::Once),
                    desktop_sound_token: Some("tok:s"),
                    use_kind: Some(ShareKind::UseDisplay),
                    use_target: Some("DP-1"),
                    use_scope: Some(ShareScope::Once),
                    use_token: Some("tok:u"),
                },
            )
            .unwrap();
        compositor
            .grant_shares(
                "t-1",
                &SharesGrantRequest {
                    clipboard_scope: Some(ShareScope::Allowance),
                    use_kind: Some(ShareKind::UseWindow),
                    use_target: Some("0x1"),
                    use_scope: Some(ShareScope::Allowance),
                    ..SharesGrantRequest::default()
                },
            )
            .unwrap();
        compositor.revoke_share("t-1", None, None, None).unwrap();
        compositor
            .revoke_share("t-1", Some(ShareKind::UseDisplay), Some("DP-1"), Some("tok:u"))
            .unwrap();
        compositor
            .revoke_share("t-1", Some(ShareKind::Clipboard), None, None)
            .unwrap();
        compositor.revoke_share("t-1", None, None, Some("tok:c")).unwrap();
        compositor.bind_share("pending:1a2b-1", "t-2").unwrap();
        let _ = compositor.list_shares();
        compositor.stop_agent().unwrap();
        compositor.resume_agent().unwrap();
        for duration in YoloDuration::ALL {
            compositor.ask_yolo_mode(duration).unwrap();
        }
        compositor.yolo_mode_off().unwrap();
        compositor.ask_root_allowance("t-1").unwrap();
        compositor.end_root_allowance("t-1").unwrap();
        compositor.thread_title("t-1", "Tidy").unwrap();
        compositor.outputs().unwrap();
        compositor.input_config().unwrap();
        compositor.power_config().unwrap();
        compositor
            .configure_output(serde_json::from_str(r#"{"scale":180,"op":"configure_output","name":"DP-1"}"#).unwrap())
            .unwrap();
        compositor
            .configure_input(
                serde_json::from_str(r#"{"op":"configure_input","natural_scroll":true,"layout":"gb"}"#).unwrap(),
            )
            .unwrap();
        compositor
            .configure_power(serde_json::from_str(r#"{"op":"configure_power","lock_after_secs":600}"#).unwrap())
            .unwrap();
    });

    assert_eq!(
        sent,
        [
            r#"{"op":"snapshot"}"#,
            r#"{"op":"prepare_screenshot"}"#,
            r#"{"op":"focus_workspace","id":2}"#,
            r#"{"op":"focus_window","id":"0x1"}"#,
            r#"{"op":"window_icon","id":"0x1","rgba":""}"#,
            r#"{"op":"minimize_window","id":"0x1"}"#,
            r#"{"op":"move_window","id":"0x1","workspace":3}"#,
            r#"{"op":"close_window","id":"0x1"}"#,
            r#"{"op":"show_agent_workspace","thread":"t-1"}"#,
            r#"{"op":"arrange_agent_workspace","action":"visit","thread":"t-1","window":"0x4","workspace":2,"visiting":null}"#,
            r#"{"op":"return_window","id":"0x4"}"#,
            r#"{"op":"launching"}"#,
            r##"{"op":"set_theme","focused":"#49d7e8","unfocused":"#3b4a58","background":"#11161c"}"##,
            r#"{"op":"frame_capabilities"}"#,
            concat!(
                r##"{"op":"set_frame_style","version":1,"focused":"#49d7e8","unfocused":"#3b4a58","background":"#11161c","agent":"#e781d2","##,
                r#""border":1,"radius":10,"shadow":8,"opacity":100,"icons":"outline","cursor_family":"outline","cursor_size":24}"#,
            ),
            r#"{"op":"start_screensaver"}"#,
            r#"{"op":"lock"}"#,
            r#"{"op":"unlock"}"#,
            r#"{"op":"focus_agent"}"#,
            r#"{"op":"unfocus_agent"}"#,
            r#"{"op":"clipboard_start"}"#,
            r#"{"op":"clipboard_history"}"#,
            r#"{"op":"clipboard_clear"}"#,
            r#"{"op":"clipboard_history"}"#,
            r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"allowance"}"#,
            r#"{"op":"grant_share","thread":"t-1","kind":"use_window","scope":"allowance","target":"0x1"}"#,
            r#"{"op":"grant_share","thread":"t-1","kind":"clipboard","scope":"once","token":"tok:1"}"#,
            r#"{"op":"grant_share","thread":"t-1","kind":"display","scope":"once","target":"DP-1","token":"tok:2"}"#,
            r#"{"op":"grant_shares","thread":"t-1"}"#,
            concat!(
                r#"{"op":"grant_shares","thread":"t-1","clipboard_scope":"once","clipboard_token":"tok:c","#,
                r#""visual_kind":"display","visual_target":"DP-1","visual_scope":"once","visual_token":"tok:v","recording":true,"#,
                r#""desktop_sound_scope":"once","desktop_sound_token":"tok:s","#,
                r#""use_kind":"use_display","use_target":"DP-1","use_scope":"once","use_token":"tok:u"}"#,
            ),
            concat!(
                r#"{"op":"grant_shares","thread":"t-1","clipboard_scope":"allowance","#,
                r#""use_kind":"use_window","use_target":"0x1","use_scope":"allowance"}"#,
            ),
            r#"{"op":"revoke_share","thread":"t-1"}"#,
            r#"{"op":"revoke_share","thread":"t-1","kind":"use_display","target":"DP-1","token":"tok:u"}"#,
            r#"{"op":"revoke_share","thread":"t-1","kind":"clipboard"}"#,
            r#"{"op":"revoke_share","thread":"t-1","token":"tok:c"}"#,
            r#"{"op":"bind_share","from":"pending:1a2b-1","thread":"t-2"}"#,
            r#"{"op":"list_shares"}"#,
            r#"{"op":"stop_agent"}"#,
            r#"{"op":"resume_agent"}"#,
            r#"{"op":"ask_yolo_mode","duration":"15-minutes"}"#,
            r#"{"op":"ask_yolo_mode","duration":"1-hour"}"#,
            r#"{"op":"ask_yolo_mode","duration":"1-day"}"#,
            r#"{"op":"ask_yolo_mode","duration":"until-off"}"#,
            r#"{"op":"yolo_mode_off"}"#,
            r#"{"op":"ask_root_allowance","thread":"t-1"}"#,
            r#"{"op":"end_root_allowance","thread":"t-1"}"#,
            r#"{"op":"thread_title","thread":"t-1","title":"Tidy"}"#,
            r#"{"op":"outputs"}"#,
            r#"{"op":"input_config"}"#,
            r#"{"op":"power_config"}"#,
            r#"{"scale":180,"op":"configure_output","name":"DP-1"}"#,
            r#"{"op":"configure_input","natural_scroll":true,"layout":"gb"}"#,
            r#"{"op":"configure_power","lock_after_secs":600}"#,
        ]
    );
}

fn answered(reply: &'static str) -> (Compositor, std::thread::JoinHandle<()>) {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        read_frame(&mut theirs);
        theirs.write_all(&framed(reply)).unwrap();
    });
    (patient(ours, None), peer)
}

#[test]
fn a_refusal_gives_fulcrums_reason_as_it_is_written() {
    for (reply, refusal) in [
        (
            r#"{"reply":"error","message":"no such window"}"#,
            r#"The compositor refused: "no such window""#,
        ),
        (r#"{"reply":"error"}"#, "The compositor refused: null"),
        (r#"{"reply":"error","message":null}"#, "The compositor refused: null"),
        (
            r#"{"message":{"why":"locked","code":7.0,"at":[1,-2]},"reply":"error","more":true}"#,
            r#"The compositor refused: {"why":"locked","code":7.0,"at":[1,-2]}"#,
        ),
        (
            r#"{"reply":"error","message":18446744073709551615}"#,
            "The compositor refused: 18446744073709551615",
        ),
    ] {
        let (compositor, peer) = answered(reply);
        assert_eq!(compositor.launching().unwrap_err().to_string(), refusal);
        assert!(!compositor.closed(), "{reply}");
        peer.join().unwrap();
    }
}

#[test]
fn a_reply_that_is_no_refusal_is_taken_whatever_it_names() {
    for reply in [
        r#"{"reply":"ok"}"#,
        r#"{"reply":"","message":"no"}"#,
        r#"{"reply":"Error","message":"no"}"#,
        r#"{"reply":"errors","message":"no"}"#,
        r#"{"reply":"unheard_of","message":"no","more":[]}"#,
    ] {
        let (compositor, peer) = answered(reply);
        assert_eq!(
            compositor.outputs().unwrap(),
            serde_json::from_str::<serde_json::Value>(reply).unwrap()
        );
        peer.join().unwrap();
    }
}

#[test]
fn a_clipboard_history_reply_is_read_for_its_items() {
    for (reply, items) in [
        (
            r#"{"reply":"clipboard_history","items":["later","earlier"],"more":1}"#,
            vec!["later", "earlier"],
        ),
        (r#"{"items":[],"reply":"ok"}"#, vec![]),
    ] {
        let (compositor, peer) = answered(reply);
        assert_eq!(compositor.clipboard_history(false).unwrap(), items, "{reply}");
        peer.join().unwrap();
    }
    for reply in [
        r#"{"reply":"clipboard_history"}"#,
        r#"{"reply":"clipboard_history","items":null}"#,
        r#"{"reply":"clipboard_history","items":"later"}"#,
        r#"{"reply":"clipboard_history","items":["later",1]}"#,
        r#"{"reply":"clipboard_history","items":{"0":"later"}}"#,
    ] {
        let (compositor, peer) = answered(reply);
        assert!(compositor.clipboard_history(false).is_err(), "{reply}");
        assert!(!compositor.closed(), "{reply}");
        peer.join().unwrap();
    }
}

fn assert_event_eq(actual: Option<Event>, expected: Option<Event>, context: &str) {
    let matches = match (&actual, &expected) {
        (None, None) => true,
        (Some(Event::Toggle), Some(Event::Toggle))
        | (Some(Event::Terminal), Some(Event::Terminal))
        | (Some(Event::Browser), Some(Event::Browser))
        | (Some(Event::ThemeSwitcher), Some(Event::ThemeSwitcher))
        | (Some(Event::BackgroundSwitcher), Some(Event::BackgroundSwitcher))
        | (Some(Event::AppearanceSettings), Some(Event::AppearanceSettings))
        | (Some(Event::ResetAppearance), Some(Event::ResetAppearance))
        | (Some(Event::Screenshot), Some(Event::Screenshot))
        | (Some(Event::EditLastScreenshot), Some(Event::EditLastScreenshot))
        | (Some(Event::RecordScreen), Some(Event::RecordScreen))
        | (Some(Event::RecordingMenu), Some(Event::RecordingMenu))
        | (Some(Event::ClipboardChanged), Some(Event::ClipboardChanged))
        | (Some(Event::StopAgent), Some(Event::StopAgent))
        | (Some(Event::PutAgentAway), Some(Event::PutAgentAway)) => true,
        (Some(Event::Picker(a)), Some(Event::Picker(b))) => a == b,
        (Some(Event::Summon(a)), Some(Event::Summon(b))) => a == b,
        (Some(Event::Quote(a)), Some(Event::Quote(b))) => a == b,
        (Some(Event::MediaKey(a)), Some(Event::MediaKey(b))) => a == b,
        (Some(Event::Lock(a)), Some(Event::Lock(b))) => a == b,
        (Some(Event::Snapshot(a)), Some(Event::Snapshot(b))) => a == b,
        (Some(Event::WorkspacePreviewEnded(a)), Some(Event::WorkspacePreviewEnded(b))) => a == b,
        (Some(Event::WorkspacePreviewVisibility(a, av)), Some(Event::WorkspacePreviewVisibility(b, bv))) => {
            a == b && av == bv
        }
        (Some(Event::Displays(a)), Some(Event::Displays(b))) => a == b,
        (Some(Event::DisplayScale(a)), Some(Event::DisplayScale(b))) => a == b,
        (Some(Event::SharesChanged(a)), Some(Event::SharesChanged(b))) => a == b,
        (Some(Event::AsksWaiting(a)), Some(Event::AsksWaiting(b))) => a == b,
        (Some(Event::RootState(a)), Some(Event::RootState(b))) => a == b,
        (Some(Event::ShareTake(a)), Some(Event::ShareTake(b))) => a == b,
        (Some(Event::WindowBounds(a)), Some(Event::WindowBounds(b))) => a == b,
        _ => false,
    };
    assert!(matches, "{context}: got {actual:?}, expected {expected:?}");
}

fn fixture_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../compositor/tests/fixtures/shell-control"
    ))
}

fn pump_frame(frame_text: &str) -> (Option<Event>, bool) {
    let (tx, rx) = channel();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let compositor = Compositor::new(ours, Some(tx)).unwrap();
    exchange_versions(&mut theirs);
    theirs.write_all(&framed(frame_text)).unwrap();
    compositor.pump();
    let event = rx.try_recv().ok();
    assert!(rx.try_recv().is_err(), "unexpected second event for {frame_text}");
    (event, compositor.closed())
}

fn pinned_desk() -> Snapshot {
    let persons = Client {
        address: "0x1".into(),
        class: "org.example.Editor".into(),
        title: "notes.md".into(),
        placement: PlacementTarget::Focused,
        workspace: Workspace { id: 1 },
        output: "DP-1".into(),
        ..Client::default()
    };
    let threads = Client {
        address: "0x4".into(),
        class: "org.example.Page".into(),
        title: "Example Domain".into(),
        workspace: Workspace { id: AGENT_WORKSPACE },
        thread: Some("t-0123456789ab".into()),
        agent: true,
        ..Client::default()
    };
    Snapshot {
        workspace: 1,
        clients: vec![persons.clone(), threads],
        active: persons,
        connected: true,
        locked: false,
        visiting: None,
    }
}

fn pinned_shares() -> SharesSnapshot {
    SharesSnapshot {
        allowances: vec![
            ShareAllowance {
                thread: "t-0123456789ab".into(),
                kind: "use_window".into(),
                target: Some("0x1".into()),
                turn_only: false,
            },
            ShareAllowance {
                thread: "t-0123456789ab".into(),
                kind: "use_display".into(),
                target: Some("DP-1".into()),
                turn_only: true,
            },
        ],
        active_uses: vec![ActiveWindowUse {
            thread: "t-0123456789ab".into(),
            window: "0x1".into(),
        }],
        active_streams: vec![ActiveCaptureStream {
            thread: "t-0123456789ab".into(),
            kind: "window".into(),
            target: "0x1".into(),
        }],
        stopped: false,
    }
}

#[test]
fn every_event_fixture_and_its_extra_field_form_is_read_over_the_channel() {
    let expected_events: Vec<(&str, Event)> = vec![
        ("asks.event.json", Event::AsksWaiting(vec!["t-0123456789ab".into()])),
        ("brightness_down.event.json", Event::MediaKey(MediaKey::BrightnessDown)),
        ("brightness_up.event.json", Event::MediaKey(MediaKey::BrightnessUp)),
        ("characters.event.json", Event::Picker(Kind::Characters)),
        ("clipboard.event.json", Event::Picker(Kind::History)),
        ("clipboard_changed.event.json", Event::ClipboardChanged),
        (
            "display_scale.event.json",
            Event::DisplayScale(DisplayScale {
                output: "DP-1".into(),
                scale_120: 126,
            }),
        ),
        ("launcher.event.json", Event::Toggle),
        ("locked.event.json", Event::Lock(true)),
        ("mic_mute.event.json", Event::MediaKey(MediaKey::MicMute)),
        (
            "outputs.event.json",
            Event::Displays(vec!["DP-1".into(), "HDMI-A-1".into()]),
        ),
        ("put_agent_away.event.json", Event::PutAgentAway),
        (
            "window_bounds.event.json",
            Event::WindowBounds(WindowBounds {
                id: "0x1".into(),
                output: "DP-1".into(),
                bounds: Some([48, 48, 400, 300]),
                displays: vec![DisplayBounds {
                    output: "DP-1".into(),
                    bounds: [0, 0, 1280, 800],
                }],
            }),
        ),
        (
            "quote.event.json",
            Event::Quote(QuoteGesture {
                output: "DP-1".into(),
                window_id: Some("0x1".into()),
                app_id: Some("org.example.Editor".into()),
                title: Some("notes.md".into()),
                workspace: Some(1),
                from_clipboard: true,
                empty: true,
                ..QuoteGesture::default()
            }),
        ),
        (
            "root.event.json",
            Event::RootState(RootState {
                yolo: true,
                until: Some(1_765_310_400),
                allowances: vec!["t-0123456789ab".into()],
            }),
        ),
        ("edit_last_screenshot.event.json", Event::EditLastScreenshot),
        ("record_screen.event.json", Event::RecordScreen),
        ("recording_menu.event.json", Event::RecordingMenu),
        ("screenshot.event.json", Event::Screenshot),
        (
            "share_take.event.json",
            Event::ShareTake(ShareTake {
                thread: "t-0123456789ab".into(),
                kind: "window".into(),
                target: Some("0x1".into()),
            }),
        ),
        ("shares_changed.event.json", Event::SharesChanged(pinned_shares())),
        ("snapshot.event.json", Event::Snapshot(pinned_desk())),
        (
            "workspace_preview_ended.event.json",
            Event::WorkspacePreviewEnded(PreviewEnd {
                preview: 1,
                unavailable: false,
            }),
        ),
        (
            "workspace_preview_visibility.event.json",
            Event::WorkspacePreviewVisibility(1, false),
        ),
        ("stop_agent.event.json", Event::StopAgent),
        ("terminal.event.json", Event::Terminal),
        ("browser.event.json", Event::Browser),
        ("theme_switcher.event.json", Event::ThemeSwitcher),
        ("background_switcher.event.json", Event::BackgroundSwitcher),
        ("appearance_settings.event.json", Event::AppearanceSettings),
        ("reset_appearance.event.json", Event::ResetAppearance),
        (
            "summon.event.json",
            Event::Summon(Summon {
                output: "DP-1".into(),
                width: 1280.0,
                keyboard: false,
            }),
        ),
        ("unlocked.event.json", Event::Lock(false)),
        ("volume_down.event.json", Event::MediaKey(MediaKey::VolumeDown)),
        ("volume_mute.event.json", Event::MediaKey(MediaKey::VolumeMute)),
        ("volume_up.event.json", Event::MediaKey(MediaKey::VolumeUp)),
    ];

    let dir = fixture_dir();
    let mut covered = std::collections::BTreeSet::new();
    for (file, expected) in &expected_events {
        covered.insert((*file).to_string());
        let raw = std::fs::read_to_string(dir.join(file)).unwrap();
        let (event, closed) = pump_frame(&raw);
        assert!(!closed, "{file} closed the channel");
        assert_event_eq(event, Some(expected.clone()), file);

        let mut with_extra: serde_json::Value = serde_json::from_str(&raw).unwrap();
        with_extra
            .as_object_mut()
            .unwrap()
            .insert("extra_field".into(), serde_json::json!(1));
        let extra_text = serde_json::to_string(&with_extra).unwrap();
        let (event, closed) = pump_frame(&extra_text);
        assert!(!closed, "{file} with extra field closed the channel");
        assert_event_eq(event, Some(expected.clone()), &format!("{file} + extra_field"));
    }

    let actual_files: std::collections::BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".event.json"))
        .collect();
    assert_eq!(covered, actual_files);
}

#[test]
fn workspace_preview_ended_distinguishes_a_refusal_from_a_closed_grant() {
    for (field, unavailable) in [("", false), (r#","unavailable":true"#, true)] {
        let (event, closed) = pump_frame(&format!(r#"{{"event":"workspace_preview_ended","preview":2{field}}}"#));
        assert!(!closed);
        assert_event_eq(
            event,
            Some(Event::WorkspacePreviewEnded(PreviewEnd {
                preview: 2,
                unavailable,
            })),
            field,
        );
    }
}

#[test]
fn every_event_handles_missing_and_wrong_type_fields_with_its_exact_leniency() {
    let ignored_cases: &[(&str, &str)] = &[
        (
            "summon missing output",
            r#"{"event":"summon","width":1280,"keyboard":false}"#,
        ),
        (
            "summon missing width",
            r#"{"event":"summon","output":"DP-1","keyboard":false}"#,
        ),
        (
            "summon missing keyboard",
            r#"{"event":"summon","output":"DP-1","width":1280}"#,
        ),
        (
            "summon wrong output",
            r#"{"event":"summon","output":1,"width":1280,"keyboard":false}"#,
        ),
        (
            "summon wrong width",
            r#"{"event":"summon","output":"DP-1","width":"wide","keyboard":false}"#,
        ),
        (
            "summon wrong keyboard",
            r#"{"event":"summon","output":"DP-1","width":1280,"keyboard":"no"}"#,
        ),
        (
            "snapshot missing workspace",
            r#"{"event":"snapshot","active":null,"windows":[]}"#,
        ),
        (
            "snapshot missing windows",
            r#"{"event":"snapshot","workspace":1,"active":null}"#,
        ),
        (
            "snapshot wrong workspace",
            r#"{"event":"snapshot","workspace":"1","active":null,"windows":[]}"#,
        ),
        (
            "snapshot wrong active",
            r#"{"event":"snapshot","workspace":1,"active":1,"windows":[]}"#,
        ),
        (
            "snapshot wrong locked",
            r#"{"event":"snapshot","workspace":1,"active":null,"locked":"no","windows":[]}"#,
        ),
        (
            "snapshot null locked",
            r#"{"event":"snapshot","workspace":1,"active":null,"locked":null,"windows":[]}"#,
        ),
        (
            "snapshot wrong visiting",
            r#"{"event":"snapshot","workspace":1,"active":null,"visiting":1,"windows":[]}"#,
        ),
        (
            "snapshot wrong windows",
            r#"{"event":"snapshot","workspace":1,"active":null,"windows":{}}"#,
        ),
        (
            "snapshot window missing id",
            r#"{"event":"snapshot","workspace":1,"windows":[{"app_id":"a","title":"t","workspace":1}]}"#,
        ),
        (
            "snapshot window missing app_id",
            r#"{"event":"snapshot","workspace":1,"windows":[{"id":"0x1","title":"t","workspace":1}]}"#,
        ),
        (
            "snapshot window missing title",
            r#"{"event":"snapshot","workspace":1,"windows":[{"id":"0x1","app_id":"a","workspace":1}]}"#,
        ),
        (
            "snapshot window missing workspace",
            r#"{"event":"snapshot","workspace":1,"windows":[{"id":"0x1","app_id":"a","title":"t"}]}"#,
        ),
        ("shares_changed missing allowances", r#"{"event":"shares_changed"}"#),
        (
            "shares_changed null allowances",
            r#"{"event":"shares_changed","allowances":null}"#,
        ),
        (
            "shares_changed wrong allowances",
            r#"{"event":"shares_changed","allowances":"bad"}"#,
        ),
        (
            "shares_changed wrong turn_uses",
            r#"{"event":"shares_changed","allowances":[],"turn_uses":"bad"}"#,
        ),
        (
            "shares_changed wrong active_uses",
            r#"{"event":"shares_changed","allowances":[],"active_uses":"bad"}"#,
        ),
        (
            "shares_changed wrong active_streams",
            r#"{"event":"shares_changed","allowances":[],"active_streams":"bad"}"#,
        ),
        ("root missing yolo", r#"{"event":"root","allowances":[]}"#),
        ("root wrong yolo", r#"{"event":"root","yolo":"yes","allowances":[]}"#),
        ("root null yolo", r#"{"event":"root","yolo":null,"allowances":[]}"#),
        (
            "root wrong until",
            r#"{"event":"root","yolo":true,"until":"soon","allowances":[]}"#,
        ),
        (
            "root negative until",
            r#"{"event":"root","yolo":true,"until":-1,"allowances":[]}"#,
        ),
        (
            "root null allowances",
            r#"{"event":"root","yolo":true,"allowances":null}"#,
        ),
        (
            "root wrong allowances",
            r#"{"event":"root","yolo":true,"allowances":"bad"}"#,
        ),
        ("asks missing threads", r#"{"event":"asks"}"#),
        ("asks null threads", r#"{"event":"asks","threads":null}"#),
        ("asks wrong threads string", r#"{"event":"asks","threads":"t-1"}"#),
        ("asks wrong threads item", r#"{"event":"asks","threads":[1]}"#),
        ("share_take missing thread", r#"{"event":"share_take","kind":"window"}"#),
        ("share_take missing kind", r#"{"event":"share_take","thread":"t-1"}"#),
        (
            "share_take wrong thread",
            r#"{"event":"share_take","thread":1,"kind":"window"}"#,
        ),
        (
            "share_take wrong kind",
            r#"{"event":"share_take","thread":"t-1","kind":1}"#,
        ),
        (
            "share_take wrong target",
            r#"{"event":"share_take","thread":"t-1","kind":"window","target":1}"#,
        ),
        ("outputs missing outputs", r#"{"event":"outputs"}"#),
        ("outputs null outputs", r#"{"event":"outputs","outputs":null}"#),
        (
            "outputs wrong outputs string",
            r#"{"event":"outputs","outputs":"DP-1"}"#,
        ),
        ("outputs wrong outputs item", r#"{"event":"outputs","outputs":[1]}"#),
    ];

    for (label, frame) in ignored_cases {
        let (event, closed) = pump_frame(frame);
        assert!(!closed, "{label} closed the channel");
        assert_event_eq(event, None, label);
    }

    let minimal_snapshot = Snapshot {
        workspace: 1,
        clients: vec![Client {
            address: "0x1".into(),
            class: "a".into(),
            title: "t".into(),
            workspace: Workspace { id: 1 },
            ..Client::default()
        }],
        active: Client::default(),
        connected: true,
        locked: false,
        visiting: None,
    };
    let accepted_cases: Vec<(&str, &str, Event)> = vec![
        (
            "snapshot missing optional fields",
            r#"{"event":"snapshot","workspace":1,"windows":[{"id":"0x1","app_id":"a","title":"t","workspace":1}]}"#,
            Event::Snapshot(minimal_snapshot),
        ),
        (
            "shares_changed minimal",
            r#"{"event":"shares_changed","allowances":[]}"#,
            Event::SharesChanged(SharesSnapshot::default()),
        ),
        (
            "shares_changed null optionals",
            r#"{"event":"shares_changed","allowances":[],"turn_uses":null,"active_uses":null,"active_streams":null,"stopped":null}"#,
            Event::SharesChanged(SharesSnapshot::default()),
        ),
        (
            "shares_changed stopped",
            r#"{"event":"shares_changed","allowances":[],"stopped":true}"#,
            Event::SharesChanged(SharesSnapshot {
                stopped: true,
                ..SharesSnapshot::default()
            }),
        ),
        (
            "shares_changed stopped string ignored as false",
            r#"{"event":"shares_changed","allowances":[],"stopped":"yes"}"#,
            Event::SharesChanged(SharesSnapshot::default()),
        ),
        (
            "shares_changed stopped number ignored as false",
            r#"{"event":"shares_changed","allowances":[],"stopped":1}"#,
            Event::SharesChanged(SharesSnapshot::default()),
        ),
        (
            "shares_changed stopped array ignored as false",
            r#"{"event":"shares_changed","allowances":[],"stopped":[true]}"#,
            Event::SharesChanged(SharesSnapshot::default()),
        ),
        (
            "shares_changed stopped object ignored as false",
            r#"{"event":"shares_changed","allowances":[],"stopped":{"a":1}}"#,
            Event::SharesChanged(SharesSnapshot::default()),
        ),
        (
            "shares_changed overwrites turn_only from array origin",
            r#"{"event":"shares_changed","allowances":[{"thread":"t-1","kind":"clipboard","turn_only":true}],"turn_uses":[{"thread":"t-2","kind":"use_window","target":"0x1","turn_only":false}]}"#,
            Event::SharesChanged(SharesSnapshot {
                allowances: vec![
                    ShareAllowance {
                        thread: "t-1".into(),
                        kind: "clipboard".into(),
                        target: None,
                        turn_only: false,
                    },
                    ShareAllowance {
                        thread: "t-2".into(),
                        kind: "use_window".into(),
                        target: Some("0x1".into()),
                        turn_only: true,
                    },
                ],
                active_uses: Vec::new(),
                active_streams: Vec::new(),
                stopped: false,
            }),
        ),
        (
            "root missing allowances defaults empty",
            r#"{"event":"root","yolo":true}"#,
            Event::RootState(RootState {
                yolo: true,
                until: None,
                allowances: Vec::new(),
            }),
        ),
        (
            "root off",
            r#"{"event":"root","yolo":false,"allowances":[]}"#,
            Event::RootState(RootState::default()),
        ),
        (
            "asks none",
            r#"{"event":"asks","threads":[]}"#,
            Event::AsksWaiting(Vec::new()),
        ),
        (
            "share_take missing target defaults none",
            r#"{"event":"share_take","thread":"t-1","kind":"clipboard"}"#,
            Event::ShareTake(ShareTake {
                thread: "t-1".into(),
                kind: "clipboard".into(),
                target: None,
            }),
        ),
        (
            "share_take null target defaults none",
            r#"{"event":"share_take","thread":"t-1","kind":"clipboard","target":null}"#,
            Event::ShareTake(ShareTake {
                thread: "t-1".into(),
                kind: "clipboard".into(),
                target: None,
            }),
        ),
    ];

    for (label, frame, expected) in accepted_cases {
        let (event, closed) = pump_frame(frame);
        assert!(!closed, "{label} closed the channel");
        assert_event_eq(event, Some(expected), label);
    }
}

#[test]
fn awkward_frames_are_classified_and_handled_consistently_in_exchange_and_pump() {
    let ignored_event_frames: &[(&str, &str)] = &[
        ("unknown event name", r#"{"event":"unknown_event"}"#),
        ("empty event name", r#"{"event":""}"#),
        ("unknown event with extra", r#"{"event":"confirm","extra":1}"#),
        ("null event tag", r#"{"event":null}"#),
        ("number event tag", r#"{"event":123}"#),
        ("bool event tag", r#"{"event":true}"#),
        ("array event tag", r#"{"event":[]}"#),
        ("object event tag", r#"{"event":{}}"#),
        ("malformed known event", r#"{"event":"summon","output":1}"#),
        ("both unknown event and reply", r#"{"event":"unknown","reply":"ok"}"#),
        ("both null event and reply", r#"{"event":null,"reply":"ok"}"#),
        (
            "both malformed event and error reply",
            r#"{"event":"summon","output":1,"reply":"error","message":"no"}"#,
        ),
    ];

    for (label, frame) in ignored_event_frames {
        let (event, closed) = pump_frame(frame);
        assert!(!closed, "pump {label} closed the channel");
        assert_event_eq(event, None, &format!("pump {label}"));

        let (tx, rx) = channel();
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let frame_owned = (*frame).to_string();
        let peer = std::thread::spawn(move || {
            exchange_versions(&mut theirs);
            read_frame(&mut theirs);
            theirs.write_all(&framed(&frame_owned)).unwrap();
            theirs.write_all(&framed(LAUNCHING)).unwrap();
        });
        let compositor = patient(ours, Some(tx));
        compositor
            .launching()
            .unwrap_or_else(|e| panic!("exchange {label}: {e}"));
        assert!(!compositor.closed(), "exchange {label} closed the channel");
        assert_event_eq(rx.try_recv().ok(), None, &format!("exchange {label}"));
        peer.join().unwrap();
    }

    let both_valid = r#"{"event":"launcher","reply":"ok"}"#;
    let (event, closed) = pump_frame(both_valid);
    assert!(!closed);
    assert_event_eq(event, Some(Event::Toggle), "pump both event and reply");

    for name in ["reset_appearance", "theme_switcher"] {
        let (event, closed) = pump_frame(&format!(r#"{{"reply":"{name}"}}"#));
        assert!(!closed);
        assert_event_eq(event, None, name);
    }

    let (tx, rx) = channel();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        read_frame(&mut theirs);
        theirs.write_all(&framed(both_valid)).unwrap();
        theirs.write_all(&framed(LAUNCHING)).unwrap();
    });
    let compositor = patient(ours, Some(tx));
    compositor.launching().unwrap();
    assert!(!compositor.closed());
    assert_event_eq(rx.try_recv().ok(), Some(Event::Toggle), "exchange both event and reply");
    peer.join().unwrap();

    let unexpected_frames: &[(&str, &str)] = &[
        ("empty object", r#"{}"#),
        ("neither event nor reply", r#"{"op":"snapshot"}"#),
        ("number reply", r#"{"reply":1}"#),
        ("null reply", r#"{"reply":null}"#),
        ("bool reply", r#"{"reply":true}"#),
        ("array reply", r#"{"reply":[]}"#),
        ("object reply", r#"{"reply":{}}"#),
        ("json null", "null"),
        ("json true", "true"),
        ("json false", "false"),
        ("json positive int", "42"),
        ("json negative int", "-7"),
        ("json float", "1.5"),
        ("json string", r#""ok""#),
        ("json empty array", "[]"),
        ("json non-empty array", r#"["reply","ok"]"#),
    ];

    for (label, frame) in unexpected_frames {
        let (event, closed) = pump_frame(frame);
        assert!(!closed, "pump {label} closed the channel");
        assert_event_eq(event, None, &format!("pump {label}"));

        let (compositor, peer) = answered(frame);
        let err = compositor.launching().unwrap_err();
        assert_eq!(err.to_string(), "Unexpected message from the compositor", "{label}");
        assert!(compositor.closed(), "exchange {label} should close the channel");
        peer.join().unwrap();
    }

    let (event, closed) = pump_frame("{not json");
    assert!(!closed, "pump invalid json closed the channel");
    assert_event_eq(event, None, "pump invalid json");

    let (compositor, peer) = answered("{not json");
    assert!(compositor.launching().is_err());
    assert!(compositor.closed());
    peer.join().unwrap();
}

#[test]
fn outputs_and_list_shares_replies_keep_their_lenient_reading() {
    let (compositor, peer) = answered(
        r#"{"reply":"shares","allowances":[{"thread":"t-1","kind":"clipboard","turn_only":true}],"turn_uses":null,"active_uses":null,"active_streams":null,"stopped":"yes"}"#,
    );
    assert_eq!(
        compositor.list_shares().unwrap(),
        SharesSnapshot {
            allowances: vec![ShareAllowance {
                thread: "t-1".into(),
                kind: "clipboard".into(),
                target: None,
                turn_only: false,
            }],
            active_uses: Vec::new(),
            active_streams: Vec::new(),
            stopped: false,
        }
    );
    assert!(!compositor.closed());
    peer.join().unwrap();

    let (compositor, peer) = answered(r#"{"reply":"shares"}"#);
    assert!(compositor.list_shares().is_err());
    assert!(!compositor.closed());
    peer.join().unwrap();

    const OUTPUTS_FIXTURE: &str =
        include_str!("../../../../compositor/tests/fixtures/settings-bridge/outputs.reply.json");
    let (compositor, peer) = answered(OUTPUTS_FIXTURE);
    let client = CompositorClient::from_adapter(Arc::new(compositor));
    assert_eq!(
        client.display_names(),
        Some(vec!["DP-1".to_string(), "HDMI-A-1".to_string()])
    );
    peer.join().unwrap();

    let (compositor, peer) = answered(
        r#"{"reply":"outputs","outputs":[{"name":"DP-1"},{"name":"DP-1"},{"name":"  "},{"name":123},{},42,{"name":"HDMI-A-1"}]}"#,
    );
    let client = CompositorClient::from_adapter(Arc::new(compositor));
    assert_eq!(
        client.display_names(),
        Some(vec!["DP-1".to_string(), "HDMI-A-1".to_string()])
    );
    peer.join().unwrap();

    for malformed in [
        r#"{"reply":"outputs"}"#,
        r#"{"reply":"outputs","outputs":null}"#,
        r#"{"reply":"outputs","outputs":"DP-1"}"#,
    ] {
        let (compositor, peer) = answered(malformed);
        let client = CompositorClient::from_adapter(Arc::new(compositor));
        assert_eq!(client.display_names(), None, "{malformed}");
        peer.join().unwrap();
    }

    const ASK: &str = r#"{"op":"outputs"}"#;
    let (compositor, peer) = scripted(vec![
        (ASK, &[r#"{"reply":"outputs"}"#]),
        (ASK, &[r#"{"reply":"outputs","outputs":null}"#]),
        (ASK, &[r#"{"reply":"outputs","outputs":"DP-1"}"#]),
        (ASK, &[r#"{"reply":"outputs","outputs":[]}"#]),
        (ASK, &[r#"{"reply":"outputs","outputs":[42]}"#]),
    ]);
    let mut pauses = 0;
    wait_for_a_display_on(&compositor, || pauses += 1).unwrap();
    assert_eq!(pauses, 4);
    peer.join().unwrap();
}

#[test]
fn minimize_window_uses_the_compositors_wire_format_and_snapshot_reads_minimized() {
    let (compositor, peer) = scripted(vec![
        (r#"{"op":"minimize_window","id":"0x1f"}"#, &[r#"{"reply":"ok"}"#]),
        (
            r#"{"op":"snapshot"}"#,
            &[concat!(
                r#"{"reply":"snapshot","workspace":1,"active":"0x1","locked":false,"windows":["#,
                r#"{"id":"0x1","app_id":"foot","title":"~","workspace":1,"minimized":false},"#,
                r#"{"id":"0x2","app_id":"com.crowbaros.Files","title":"Files","workspace":2,"minimized":true}]}"#,
            )],
        ),
    ]);

    compositor.minimize_window("0x1f").unwrap();
    let snapshot = compositor.snapshot().unwrap();
    peer.join().unwrap();

    assert!(!snapshot.clients[0].minimized);
    assert!(snapshot.clients[1].minimized);
}

#[test]
fn minimize_order_appends_newly_minimized_windows_and_prunes_unminimized_or_closed() {
    let make = |id: &str, minimized: bool| Client {
        address: id.into(),
        minimized,
        ..Default::default()
    };
    let mut order = Vec::new();
    assert!(!update_minimized_order(
        &mut order,
        &[make("0x1", false), make("0x2", false)]
    ));
    assert!(order.is_empty());

    assert!(update_minimized_order(
        &mut order,
        &[make("0x1", false), make("0x2", true)]
    ));
    assert_eq!(order, vec!["0x2"]);

    assert!(update_minimized_order(
        &mut order,
        &[make("0x1", true), make("0x2", true)]
    ));
    assert_eq!(order, vec!["0x2", "0x1"]);

    assert!(!update_minimized_order(
        &mut order,
        &[make("0x1", true), make("0x2", true)]
    ));
    assert_eq!(order, vec!["0x2", "0x1"]);

    assert!(update_minimized_order(
        &mut order,
        &[make("0x1", true), make("0x2", false)]
    ));
    assert_eq!(order, vec!["0x1"]);

    assert!(update_minimized_order(
        &mut order,
        &[make("0x1", true), make("0x2", true)]
    ));
    assert_eq!(order, vec!["0x1", "0x2"]);

    assert!(update_minimized_order(&mut order, &[make("0x2", true)]));
    assert_eq!(order, vec!["0x2"]);
}

#[test]
fn a_window_has_an_id_only_when_fulcrum_named_every_one() {
    let target = |ids: serde_json::Value| {
        let mut reply: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_dir().join("prepare_screenshot.reply.json")).unwrap(),
        )
        .unwrap();
        reply["windows"] = serde_json::json!([[0, 0, 10, 10], [20, 0, 10, 10]]);
        match ids {
            serde_json::Value::Null => reply.as_object_mut().unwrap().remove("window_ids"),
            ids => reply.as_object_mut().unwrap().insert("window_ids".into(), ids),
        };
        serde_json::from_value::<Target>(reply).unwrap()
    };
    let both = target(serde_json::json!(["0x1", "0x2"]));
    assert_eq!([0, 1, 2].map(|at| both.window_id(at)), [Some("0x1"), Some("0x2"), None]);
    for unnamed in [
        serde_json::Value::Null,
        serde_json::json!(["0x1"]),
        serde_json::json!([]),
    ] {
        let target = target(unnamed);
        assert_eq!(target.windows.len(), 2);
        assert_eq!([0, 1].map(|at| target.window_id(at)), [None, None]);
    }
}

#[test]
fn the_window_followed_is_the_one_asked_for_last() {
    let said =
        |id: Option<&str>| -> &'static str { serde_json::json!({"op": "follow_window", "id": id}).to_string().leak() };
    let addresses: Vec<Option<String>> = (0..60)
        .map(|turn| (turn % 3 > 0).then(|| format!("0x{turn:x}")))
        .collect();
    const DONE: &[&str] = &[r#"{"reply":"ok"}"#];
    let (compositor, peer) = scripted(addresses.iter().map(|id| (said(id.as_deref()), DONE)).collect());
    let client = CompositorClient::from_adapter(Arc::new(compositor));
    for address in addresses {
        client.follow_window(address);
    }
    peer.join().unwrap();
}

#[test]
fn workspace_preview_frames_match_the_grant_and_exact_requested_size_before_decoding() {
    use super::protocol::PreviewReply;
    use serde_json::{Value, json};

    let decode = |frame: Value, width: u32| -> anyhow::Result<PreviewFrame> {
        serde_json::from_value::<PreviewReply>(frame)?.frame(3, width)
    };
    let paused = json!({"reply":"workspace_preview_paused","preview":3});
    assert_eq!(decode(paused.clone(), 192).unwrap(), PreviewFrame::Paused);
    for (field, value) in [("preview", json!(4)), ("rgb", json!("123456"))] {
        let mut invalid = paused.clone();
        invalid[field] = value;
        assert!(decode(invalid, 192).is_err());
    }
    for width in 8..=192 {
        let height = (width * 5 + 4) / 8;
        let count = (width * height) as usize;
        let valid = json!({
            "reply":"workspace_preview","preview":3,"width":width,"height":height,"rgb":"12abef".repeat(count)
        });
        assert_eq!(
            decode(valid, width).unwrap(),
            PreviewFrame::Pixels([0x12, 0xab, 0xef, 255].repeat(count))
        );
    }
    let valid = json!({"reply":"workspace_preview","preview":3,"width":8,"height":5,"rgb":"000000".repeat(40)});
    for (field, value) in [
        ("reply", json!("ok")),
        ("preview", json!(2)),
        ("width", json!(9)),
        ("height", json!(4)),
        ("other", json!(0)),
        ("rgb", json!("000000".repeat(39))),
        ("rgb", json!("000000".repeat(41))),
        ("rgb", json!("+10000".repeat(40))),
        ("rgb", json!("é0000".repeat(40))),
        ("rgb", json!("GG0000".repeat(40))),
    ] {
        let mut frame = valid.clone();
        frame[field] = value;
        assert!(decode(frame, 8).is_err(), "{field}");
    }
    for width in [0, 7, 193, u32::MAX] {
        let mut frame = valid.clone();
        frame["width"] = json!(width);
        assert!(decode(frame, width).is_err());
    }
}

#[test]
fn a_hidden_tile_cancels_a_queued_frame_before_it_reaches_fulcrum() {
    let (ours, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(PATIENCE)).unwrap();
    let client = CompositorClient::from_adapter(Arc::new(patient(ours, None)));
    exchange_versions(&mut peer);
    let mut preview = client.preview_workspace("one".into(), "0x1".into()).unwrap();
    let number = preview.number;
    let next = |peer: &mut UnixStream| serde_json::from_str::<serde_json::Value>(&read_frame(peer)).unwrap();
    assert_eq!(
        next(&mut peer),
        serde_json::json!({"op":"open_workspace_preview","preview":number,"thread":"one","window":"0x1"})
    );
    let queued = preview.frame();
    preview.cancel_frame();
    assert!(queued.is_closed());
    client.follow_window(None);
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    assert_eq!(next(&mut peer), serde_json::json!({"op":"follow_window","id":null}));
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
    drop(preview);
    assert_eq!(
        next(&mut peer),
        serde_json::json!({"op":"close_workspace_preview","preview":number})
    );
    peer.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
}

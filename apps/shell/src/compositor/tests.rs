// SPDX-License-Identifier: MIT
use super::client::for_a_while;
use super::hyprland::Hyprland;
use super::protocol::snapshot_from;
use super::test_support::{VERSION, exchange_versions, framed, read_frame, scripted};
use super::*;
use crate::events::{Event, channel};
use std::{
    fs,
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[test]
fn clipboard_events_open_the_right_picker_without_carrying_contents() {
    use crate::clipboard_picker::Kind;
    assert!(matches!(
        shell_event(&serde_json::json!({"event":"clipboard"})),
        Some(Event::Picker(Kind::History))
    ));
    assert!(matches!(
        shell_event(&serde_json::json!({"event":"characters"})),
        Some(Event::Picker(Kind::Characters))
    ));
    assert!(matches!(
        shell_event(&serde_json::json!({"event":"clipboard_changed"})),
        Some(Event::ClipboardChanged)
    ));
}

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
        theirs.write_all(b"\0\0\0\x0e{\"reply\":\"ok\"}").unwrap();
        theirs
    });
    let compositor = Compositor::new(ours, None).unwrap();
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
    let start = Instant::now();
    assert!(compositor.launching().is_err());
    assert!(compositor.closed());
    assert!(start.elapsed() < Duration::from_millis(400), "{:?}", start.elapsed());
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
    let hyprland = Hyprland {
        socket: PathBuf::from("/nonexistent"),
    };
    wait_for_a_display_on(&hyprland, || panic!("waited")).unwrap();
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
    let (tx, mut rx) = channel();
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let compositor = Compositor::new(ours, Some(tx)).unwrap();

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
            .write_all(&[&launcher[14..], &framed(r#"{"reply":"ok"}"#)].concat())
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
        output: String::new(),
        thread: None,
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
                    output: String::new(),
                    thread: None,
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
fn focus_requests_use_the_compositors_wire_format() {
    let (compositor, peer) = scripted(vec![
        (r#"{"id":3,"op":"focus_workspace"}"#, &[r#"{"reply":"ok"}"#]),
        (r#"{"id":"0x1f","op":"focus_window"}"#, &[r#"{"reply":"ok"}"#]),
    ]);

    compositor.focus_workspace(3).unwrap();
    compositor.focus_window("0x1f").unwrap();

    peer.join().unwrap();
}

#[test]
fn agent_workspace_requests_use_the_compositors_wire_format() {
    let (compositor, peer) = scripted(vec![
        (
            r#"{"op":"show_agent_workspace","thread":"t-1"}"#,
            &[r#"{"reply":"ok"}"#],
        ),
        (
            r#"{"id":"0x2","op":"move_window","workspace":3}"#,
            &[r#"{"reply":"ok"}"#],
        ),
        (r#"{"id":"0x2","op":"return_window"}"#, &[r#"{"reply":"ok"}"#]),
    ]);

    compositor.show_agent_workspace("t-1").unwrap();
    compositor.move_window("0x2", 3).unwrap();
    compositor.return_window("0x2").unwrap();

    peer.join().unwrap();
}

#[test]
fn a_snapshot_names_each_windows_thread_and_the_agents_workspace_the_person_visits() {
    let snapshot = snapshot_from(serde_json::json!({
        "reply": "snapshot", "workspace": 2, "active": null, "locked": false, "visiting": "t-1",
        "windows": [
            {"id": "0x1", "app_id": "foot", "title": "~", "workspace": 0, "thread": "t-1"},
            {"id": "0x2", "app_id": "foot", "title": "build", "workspace": 2, "thread": "t-1"},
            {"id": "0x3", "app_id": "org.example.Notes", "title": "Notes", "workspace": 2, "thread": null}
        ]
    }))
    .unwrap();
    assert_eq!(snapshot.visiting.as_deref(), Some("t-1"));
    assert_eq!(snapshot.clients[0].workspace.id, AGENT_WORKSPACE);
    assert_eq!(snapshot.clients[0].thread.as_deref(), Some("t-1"));
    assert_eq!(snapshot.clients[1].thread.as_deref(), Some("t-1"));
    assert_eq!(snapshot.clients[2].thread, None);

    let older = snapshot_from(serde_json::json!({
        "reply": "snapshot", "workspace": 1, "active": null,
        "windows": [{"id": "0x1", "app_id": "foot", "title": "~", "workspace": 1}]
    }))
    .unwrap();
    assert_eq!(older.visiting, None);
    assert_eq!(older.clients[0].thread, None);
}

#[test]
fn the_summon_gesture_reaches_the_shell_with_its_display_and_the_keyboard() {
    let message: serde_json::Value =
        serde_json::from_str(r#"{"event":"summon","output":"HDMI-A-1","width":2560,"keyboard":false}"#).unwrap();
    match shell_event(&message) {
        Some(Event::Summon(summon)) => assert_eq!(
            summon,
            Summon {
                output: "HDMI-A-1".into(),
                width: 2560.,
                keyboard: false,
            }
        ),
        other => panic!("{other:?}"),
    }
    for other in [r#"{"event":"summon"}"#, r#"{"event":"summon","output":1}"#] {
        let message: serde_json::Value = serde_json::from_str(other).unwrap();
        assert!(shell_event(&message).is_none(), "{other}");
    }
    let launcher = serde_json::json!({"event": "launcher"});
    assert!(matches!(shell_event(&launcher), Some(Event::Toggle)));
}

#[test]
fn the_agents_surface_asks_for_the_keyboard_and_gives_it_back_in_the_compositors_wire_format() {
    let (compositor, peer) = scripted(vec![
        (r#"{"op":"focus_agent"}"#, &[r#"{"reply":"ok"}"#]),
        (r#"{"op":"unfocus_agent"}"#, &[r#"{"reply":"ok"}"#]),
    ]);

    compositor.agent_keyboard(true).unwrap();
    compositor.agent_keyboard(false).unwrap();

    peer.join().unwrap();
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
fn a_refusal_from_the_compositor_is_an_error() {
    let (compositor, peer) = scripted(vec![(
        r#"{"id":"0x99","op":"focus_window"}"#,
        &[r#"{"reply":"error","message":"no such window"}"#],
    )]);

    let error = compositor.focus_window("0x99").unwrap_err();

    assert!(error.to_string().contains("no such window"), "{error}");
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
    let descriptor = ours.into_raw_fd().to_string();

    let adapter = adapter_for(
        Some(descriptor),
        Err(anyhow::anyhow!("No Hyprland session signature")),
        None,
    )
    .unwrap();
    adapter.focus_workspace(2).unwrap();

    peer.join().unwrap();
}

fn scripted_hyprland(script: Vec<(&'static str, &'static str)>) -> (PathBuf, JoinHandle<()>) {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let base = std::env::temp_dir();
    let root = if base.as_os_str().len() > 48 {
        PathBuf::from("/tmp")
    } else {
        base
    };
    let dir = root.join(format!(
        "crowbaros-shell-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("hyprland.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let peer = std::thread::spawn(move || {
        for (expected, reply) in script {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = [0u8; 256];
            let n = stream.read(&mut bytes).unwrap();
            assert_eq!(std::str::from_utf8(&bytes[..n]).unwrap(), expected);
            stream.write_all(reply.as_bytes()).unwrap();
        }
        let _ = fs::remove_dir_all(dir);
    });
    (path, peer)
}

#[test]
fn without_a_control_channel_the_shell_reads_its_snapshot_from_hyprland() {
    let (socket, peer) = scripted_hyprland(vec![
        ("j/activeworkspace", r#"{"id":2,"name":"2"}"#),
        (
            "j/clients",
            r#"[{"address":"0x1","class":"org.example.Terminal","title":"Terminal","workspace":{"id":1,"name":"1"}}]"#,
        ),
        (
            "j/activewindow",
            r#"{"address":"0x1","class":"org.example.Terminal","title":"Terminal","workspace":{"id":1,"name":"1"}}"#,
        ),
    ]);

    let adapter = adapter_for(None, Ok(socket), None).unwrap();
    let snapshot = adapter.snapshot().unwrap();

    let terminal = Client {
        address: "0x1".into(),
        class: "org.example.Terminal".into(),
        title: "Terminal".into(),
        workspace: Workspace { id: 1 },
        attention: false,
        fullscreen: false,
        output: String::new(),
        thread: None,
    };
    assert_eq!(
        snapshot,
        Snapshot {
            workspace: 2,
            clients: vec![terminal.clone()],
            active: terminal,
            connected: true,
            locked: false,
            visiting: None,
        }
    );
    peer.join().unwrap();
}

#[test]
fn a_hyprland_window_whose_workspace_has_no_id_does_not_lose_the_snapshot() {
    let (socket, peer) = scripted_hyprland(vec![
        ("j/activeworkspace", r#"{"id":1,"name":"1"}"#),
        (
            "j/clients",
            concat!(
                r#"[{"address":"0x1","class":"org.example.Terminal","title":"Terminal","workspace":{"id":1,"name":"1"}},"#,
                r#"{"address":"0x2","class":"org.example.Notes","title":"Notes","workspace":{"address":"0x0","type":"special","name":"notes"}}]"#
            ),
        ),
        (
            "j/activewindow",
            r#"{"address":"0x1","class":"org.example.Terminal","title":"Terminal","workspace":{"id":1,"name":"1"}}"#,
        ),
    ]);

    let snapshot = adapter_for(None, Ok(socket), None).unwrap().snapshot().unwrap();

    assert_eq!(snapshot.workspace, 1);
    assert_eq!(
        snapshot.clients,
        vec![
            Client {
                address: "0x1".into(),
                class: "org.example.Terminal".into(),
                title: "Terminal".into(),
                workspace: Workspace { id: 1 },
                attention: false,
                fullscreen: false,
                output: String::new(),
                thread: None,
            },
            Client {
                address: "0x2".into(),
                class: "org.example.Notes".into(),
                title: "Notes".into(),
                workspace: Workspace { id: 0 },
                attention: false,
                fullscreen: false,
                output: String::new(),
                thread: None,
            },
        ]
    );
    peer.join().unwrap();
}

#[test]
fn without_a_control_channel_focus_requests_go_to_hyprland() {
    let (socket, peer) = scripted_hyprland(vec![
        (r#"/eval hl.dispatch(hl.dsp.focus({workspace="3"}))"#, "ok"),
        (r#"/eval hl.dispatch(hl.dsp.focus({window="address:0x1f"}))"#, "ok"),
    ]);

    let adapter = adapter_for(None, Ok(socket), None).unwrap();
    adapter.focus_workspace(3).unwrap();
    adapter.focus_window("0x1f").unwrap();

    peer.join().unwrap();
}

#[test]
fn a_broken_control_channel_does_not_fall_back_to_hyprland() {
    let (socket, _peer) = scripted_hyprland(vec![]);

    assert!(adapter_for(Some("not-a-descriptor".into()), Ok(socket), None).is_err());
}

#[test]
fn with_neither_a_control_channel_nor_hyprland_there_is_no_adapter() {
    assert!(adapter_for(None, Err(anyhow::anyhow!("No Hyprland session signature")), None).is_err());
}

#[test]
fn a_late_reply_is_skipped_and_the_next_request_gets_its_own() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        read_frame(&mut theirs);
        std::thread::sleep(Duration::from_millis(800));
        theirs
            .write_all(&framed(r#"{"reply":"error","message":"the late one"}"#))
            .unwrap();
        let next = read_frame(&mut theirs);
        assert!(next.contains("focus_window"), "{next}");
        theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        theirs
    });
    let compositor = Compositor::new(ours, None).unwrap();

    let late = compositor.focus_workspace(1).unwrap_err();
    assert!(late.to_string().contains("late"), "{late}");
    compositor.focus_window("0x1").unwrap();
    assert!(!compositor.closed());
    let _peer_end = peer.join().unwrap();
}

#[test]
fn a_late_reply_that_comes_while_no_request_waits_is_skipped_too() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let peer = std::thread::spawn(move || {
        exchange_versions(&mut theirs);
        read_frame(&mut theirs);
        std::thread::sleep(Duration::from_millis(800));
        theirs
            .write_all(&framed(r#"{"reply":"error","message":"the late one"}"#))
            .unwrap();
        read_frame(&mut theirs);
        theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        theirs
    });
    let compositor = Compositor::new(ours, None).unwrap();

    assert!(compositor.focus_workspace(1).is_err());
    std::thread::sleep(Duration::from_millis(500));
    compositor.pump();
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
fn two_independent_compositor_clients_operate_without_global_state() {
    let (ours_a, mut theirs_a) = UnixStream::pair().unwrap();
    let (ours_b, mut theirs_b) = UnixStream::pair().unwrap();

    let peer_a = std::thread::spawn(move || {
        exchange_versions(&mut theirs_a);
        theirs_a.write_all(&framed(r#"{"event":"launcher"}"#)).unwrap();
        let req = read_frame(&mut theirs_a);
        assert!(req.contains("focus_agent"), "{req}");
        theirs_a.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        theirs_a
    });
    let peer_b = std::thread::spawn(move || {
        exchange_versions(&mut theirs_b);
        theirs_b.write_all(&framed(r#"{"event":"locked"}"#)).unwrap();
        let req = read_frame(&mut theirs_b);
        assert!(req.contains("unfocus_agent"), "{req}");
        theirs_b.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
        theirs_b
    });

    let (tx_a, mut rx_a) = crate::events::channel();
    let (tx_b, mut rx_b) = crate::events::channel();
    let client_a = CompositorClient::from_adapter(Arc::new(Compositor::new(ours_a, Some(tx_a)).unwrap()));
    let client_b = CompositorClient::from_adapter(Arc::new(Compositor::new(ours_b, Some(tx_b)).unwrap()));

    client_a.agent_keyboard(true);
    client_b.agent_keyboard(false);

    let _end_a = peer_a.join().unwrap();
    let _end_b = peer_b.join().unwrap();

    fn recv_within(rx: &mut crate::events::Receiver, timeout: Duration) -> Event {
        let deadline = Instant::now() + timeout;
        loop {
            match rx.try_recv() {
                Ok(event) => return event,
                Err(e) if e.is_empty() => {
                    assert!(Instant::now() < deadline, "timed out waiting for compositor event");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("compositor event channel closed before event arrived: {e}"),
            }
        }
    }

    assert!(matches!(recv_within(&mut rx_a, Duration::from_secs(2)), Event::Toggle));
    assert!(matches!(
        recv_within(&mut rx_b, Duration::from_secs(2)),
        Event::Lock(true)
    ));
}

#[test]
fn outputs_event_pushes_updated_displays_list() {
    let msg = serde_json::json!({
        "event": "outputs",
        "outputs": ["DP-1", "HDMI-A-1"]
    });
    match shell_event(&msg) {
        Some(Event::Displays(displays)) => {
            assert_eq!(displays, vec!["DP-1".to_string(), "HDMI-A-1".to_string()]);
        }
        other => panic!("expected Event::Displays, got {other:?}"),
    }
}

#[test]
fn shares_changed_parses_allowances_turn_uses_active_uses_and_active_streams() {
    let msg = serde_json::json!({
        "event": "shares_changed",
        "allowances": [
            { "thread": "t-1", "kind": "use_window", "target": "0x2" }
        ],
        "turn_uses": [
            { "thread": "t-1", "kind": "use_display", "target": "DP-1" }
        ],
        "active_uses": [
            { "thread": "t-1", "window": "0x2" }
        ],
        "active_streams": [
            { "thread": "t-1", "kind": "window", "target": "0x2" },
            { "thread": "t-2", "kind": "display", "target": "DP-1" }
        ],
        "stopped": true
    });
    match shell_event(&msg) {
        Some(Event::SharesChanged(shares)) => {
            assert_eq!(shares.allowances.len(), 2);
            assert_eq!(shares.allowances[0].kind, "use_window");
            assert!(!shares.allowances[0].turn_only);
            assert_eq!(shares.allowances[1].kind, "use_display");
            assert!(shares.allowances[1].turn_only);
            assert_eq!(
                shares.active_uses,
                vec![ActiveWindowUse {
                    thread: "t-1".into(),
                    window: "0x2".into(),
                }]
            );
            assert_eq!(
                shares.active_streams,
                vec![
                    ActiveCaptureStream {
                        thread: "t-1".into(),
                        kind: "window".into(),
                        target: "0x2".into(),
                    },
                    ActiveCaptureStream {
                        thread: "t-2".into(),
                        kind: "display".into(),
                        target: "DP-1".into(),
                    },
                ]
            );
            assert!(shares.stopped);
        }
        other => panic!("expected Event::SharesChanged, got {other:?}"),
    }
    assert!(matches!(
        shell_event(&serde_json::json!({"event": "stop_agent"})),
        Some(Event::StopAgent)
    ));
    assert!(matches!(
        shell_event(&serde_json::json!({"event": "put_agent_away"})),
        Some(Event::PutAgentAway)
    ));
}

#[test]
fn root_event_says_whether_yolo_mode_is_on_and_which_threads_hold_a_root_allowance() {
    match shell_event(&serde_json::json!({"event": "root", "yolo": true, "allowances": ["t-1"]})) {
        Some(Event::RootState(root)) => assert_eq!(
            root,
            RootState {
                yolo: true,
                allowances: vec!["t-1".into()]
            }
        ),
        other => panic!("expected Event::RootState, got {other:?}"),
    }
    match shell_event(&serde_json::json!({"event": "root", "yolo": false, "allowances": []})) {
        Some(Event::RootState(root)) => assert_eq!(root, RootState::default()),
        other => panic!("expected Event::RootState, got {other:?}"),
    }
    assert!(shell_event(&serde_json::json!({"event": "root", "yolo": "yes"})).is_none());
}

#[test]
fn asks_event_names_the_threads_whose_asks_wait() {
    match shell_event(&serde_json::json!({"event": "asks", "threads": ["t-1", "t-2"]})) {
        Some(Event::AsksWaiting(threads)) => assert_eq!(threads, vec!["t-1".to_string(), "t-2".into()]),
        other => panic!("expected Event::AsksWaiting, got {other:?}"),
    }
    match shell_event(&serde_json::json!({"event": "asks", "threads": []})) {
        Some(Event::AsksWaiting(threads)) => assert!(threads.is_empty()),
        other => panic!("expected Event::AsksWaiting, got {other:?}"),
    }
}

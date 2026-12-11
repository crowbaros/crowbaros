//! OS seams: Unix sockets, SO_PEERCRED, framing, backpressure, signals, and connection limits.

use crate::common;

use common::*;
use serde_json::json;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[test]
fn both_sockets_speak_version_one_and_answer_status() {
    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    for path in [&lever.surface, &lever.person] {
        let mut peer = handshake(path);
        write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
        let reply = read_frame(&mut peer).unwrap();
        assert_eq!(
            reply,
            json!({
                "reply": "status",
                "version": env!("CARGO_PKG_VERSION"),
                "harness_started": false,
                "harnesses": [],
                "free_hosted_models": false,
                "models_chosen": false,
                "default_mode": "ask-first"
            })
        );
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn peer_uid_is_checked_on_each_socket_independently() {
    let uid = my_uid();
    let wrong_uid = uid.checked_add(1).unwrap();

    let dir1 = TempDir::new();
    let mut lever1 = RunningLever::start(&dir1.0, wrong_uid, uid);
    {
        let mut surface = connect(&lever1.surface);
        let _ = write_frame(&mut surface, &json!({ "version": 1 }));
        assert_closed_without_reply(surface);

        let mut person = handshake(&lever1.person);
        write_frame(&mut person, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(&mut person).unwrap()["reply"], "status");
    }
    lever1.signal(libc::SIGTERM);
    assert_eq!(lever1.wait().code(), Some(0));
    assert!(
        lever1.log_text().contains(&format!("refused user ID {uid}")),
        "expected refusal in log: {}",
        lever1.log_text()
    );

    let dir2 = TempDir::new();
    let mut lever2 = RunningLever::start(&dir2.0, uid, wrong_uid);
    {
        let mut person = connect(&lever2.person);
        let _ = write_frame(&mut person, &json!({ "version": 1 }));
        assert_closed_without_reply(person);

        let mut surface = handshake(&lever2.surface);
        write_frame(&mut surface, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(&mut surface).unwrap()["reply"], "status");
    }
    lever2.signal(libc::SIGTERM);
    assert_eq!(lever2.wait().code(), Some(0));
    assert!(
        lever2.log_text().contains(&format!("refused user ID {uid}")),
        "expected refusal in log: {}",
        lever2.log_text()
    );
}

#[test]
fn framing_handles_split_writes_pipelining_bad_version_and_oversized_frames() {
    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    {
        let mut peer = connect(&lever.surface);
        let mut bytes = encode_frame(&json!({ "version": 1 }));
        bytes.extend_from_slice(&encode_frame(&json!({ "op": "status" })));
        bytes.extend_from_slice(&encode_frame(&json!({ "op": "status" })));
        for chunk in bytes.chunks(1) {
            peer.write_all(chunk).unwrap();
        }
        assert_eq!(read_frame(&mut peer).unwrap(), json!({ "version": 1 }));
        assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");
        assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");
    }

    for bad in [
        json!({ "version": 2 }),
        json!({ "version": 1, "extra": true }),
        json!([1]),
        json!({ "op": "status" }),
    ] {
        let mut peer = connect(&lever.person);
        write_frame(&mut peer, &bad).unwrap();
        assert_closed_without_reply(peer);
    }

    {
        let mut peer = handshake(&lever.surface);
        let mut payload = encode_frame(&json!({ "op": "status" }));
        payload.extend_from_slice(&((MAX_FRAME as u32) + 1).to_be_bytes());
        peer.write_all(&payload).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");
        assert_closed_without_reply(peer);
    }

    {
        let mut peer = handshake(&lever.person);
        write_frame(
            &mut peer,
            &json!({ "op": "unknown-secret-op", "text": "DO_NOT_LOG_THIS_SECRET" }),
        )
        .unwrap();
        let err = read_frame(&mut peer).unwrap();
        assert_eq!(err["reply"], "error");
        assert_eq!(err["code"], "unsupported");

        write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");
    }

    {
        let mut peer = handshake(&lever.person);
        for bad in [
            json!(["status"]),
            json!({ "op": 7 }),
            json!({ "text": "DO_NOT_LOG_THIS_SECRET" }),
        ] {
            write_frame(&mut peer, &bad).unwrap();
            let err = read_frame(&mut peer).unwrap();
            assert_eq!(err["reply"], "error");
            assert_eq!(err["code"], "invalid-request");
        }
        write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");
    }

    {
        let mut peer = handshake(&lever.surface);
        let body = b"DO_NOT_LOG_THIS_SECRET";
        let mut payload = (body.len() as u32).to_be_bytes().to_vec();
        payload.extend_from_slice(body);
        peer.write_all(&payload).unwrap();
        assert_closed_without_reply(peer);
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let log = lever.log_text();
    assert!(
        !log.contains("DO_NOT_LOG_THIS_SECRET"),
        "peer payload leaked into log: {log}"
    );
    assert!(!log.contains("unknown-secret-op"), "peer op leaked into log: {log}");
    assert!(
        !log.contains(&(MAX_FRAME + 1).to_string()),
        "peer length header leaked into log: {log}"
    );
}

#[test]
fn state_is_private_database_is_wal_and_clean_stop_removes_sockets() {
    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    let state_meta = std::fs::metadata(&lever.state).unwrap();
    assert_eq!(state_meta.permissions().mode() & 0o777, 0o700);
    assert_eq!(state_meta.uid(), uid);

    let mut names = Vec::new();
    for entry in std::fs::read_dir(&lever.state).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "{} must be mode 600",
            entry.path().display()
        );
        assert_eq!(meta.uid(), uid);
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    assert!(
        names.iter().any(|n| n == "lever.sqlite"),
        "missing lever.sqlite in {names:?}"
    );
    assert!(names.iter().any(|n| n == "lever.log"), "missing lever.log in {names:?}");
    assert!(
        names.iter().any(|n| n == "running"),
        "missing running marker in {names:?}"
    );

    assert_eq!(
        std::fs::metadata(lever.person.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(&lever.person).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&lever.surface).unwrap().permissions().mode() & 0o777,
        0o660
    );

    let active = handshake(&lever.surface);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert_closed_without_reply(active);
    assert!(!lever.surface.exists(), "surface socket must be removed on clean stop");
    assert!(!lever.person.exists(), "person socket must be removed on clean stop");
    assert!(
        !lever.state.join("running").exists(),
        "running marker must be removed on clean stop"
    );

    let log = lever.log_text();
    assert!(log.contains("start:"), "missing start event: {log}");
    assert!(log.contains("listening:"), "missing listening event: {log}");
    assert!(log.contains("connection:"), "missing connection event: {log}");
    assert!(log.contains("stop: SIGTERM"), "missing stop event: {log}");
    assert!(!log.contains("restart:"), "clean start should not log restart: {log}");

    let conn = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    let mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0)).unwrap();
    assert_eq!(mode.to_ascii_lowercase(), "wal");
}

#[test]
fn restart_after_kill_replaces_stale_sockets_and_logs_restart_and_sigint_stops_cleanly() {
    let dir = TempDir::new();
    let uid = my_uid();
    let mut first = RunningLever::start(&dir.0, uid, uid);
    let old_pid = first.pid();
    first.kill_and_wait();
    assert!(first.surface.exists(), "SIGKILL leaves stale socket behind");
    let lock = first.state.join("lock");
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o640)).unwrap();

    let mut second = RunningLever::start(&dir.0, uid, uid);
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600,
        "the Lever that takes the lock makes its file private"
    );
    let mut peer = handshake(&second.surface);
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");

    second.signal(libc::SIGINT);
    assert_eq!(second.wait().code(), Some(0));

    let log = second.log_text();
    assert!(
        log.contains(&format!(
            "restart: the Lever before this one, process {old_pid}, ended without stopping"
        )),
        "expected restart entry for {old_pid}: {log}"
    );
    assert!(log.contains("stop: SIGINT"), "expected SIGINT stop entry: {log}");
}

#[test]
fn a_second_lever_on_the_same_state_exits_and_leaves_the_first_answering() {
    let dir = TempDir::new();
    let uid = my_uid();
    let first = RunningLever::start(&dir.0, uid, uid);
    let lock = first.state.join("lock");
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o640)).unwrap();
    let marker_before = std::fs::read_to_string(first.state.join("running")).unwrap();

    let (mut cmd, ..) = RunningLever::command(&dir.0, uid, uid, &[], &[]);
    let mut second = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn a second crowbar-lever");
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = second.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = second.kill();
            let _ = second.wait();
            panic!("a second Lever on the same state directory kept running");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(1), "second Lever must fail: {status:?}");
    let mut stderr = String::new();
    second.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert!(
        stderr.contains("another Lever is running"),
        "unexpected stderr: {stderr}"
    );

    let second_start = format!("start: process {},", second.id());
    let log = first.log_text();
    assert!(
        !log.contains(&second_start) && !log.contains("another Lever is running"),
        "second Lever must not write the first's log: {log}"
    );
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o640,
        "second Lever must not change the first's lock file"
    );
    assert_eq!(
        std::fs::read_to_string(first.state.join("running")).unwrap(),
        marker_before,
        "second Lever must not rewrite the running marker"
    );
    for path in [&first.surface, &first.person] {
        let mut peer = handshake(path);
        write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");
    }
}

#[test]
fn replies_reach_a_peer_that_has_sent_all_it_will() {
    // Above socket buffer capacity and below Lever's read-pause watermark so replies queue before half-close.
    const REQUESTS: usize = 7_000;

    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    let mut peer = connect(&lever.person);
    let mut bytes = encode_frame(&json!({ "version": 1 }));
    let request = encode_frame(&json!({ "op": "status" }));
    for _ in 0..REQUESTS {
        bytes.extend_from_slice(&request);
    }
    peer.write_all(&bytes).unwrap();
    peer.shutdown(std::net::Shutdown::Write).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while !lever.log_text().contains("connection: the person left") {
        assert!(
            Instant::now() < deadline,
            "Lever did not see the peer stop sending: {}",
            lever.log_text()
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(read_frame(&mut peer).unwrap(), json!({ "version": 1 }));
    for n in 0..REQUESTS {
        let reply = read_frame(&mut peer).unwrap_or_else(|err| panic!("reply {n} of {REQUESTS} was lost: {err}"));
        assert_eq!(reply["reply"], "status");
    }
    assert_closed_without_reply(peer);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_peer_that_reads_nothing_is_held_and_loses_nothing_it_sent() {
    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    let mut peer = handshake(&lever.person);
    let request = encode_frame(&json!({ "op": "status" }));

    // Unread replies fill Lever's queue and pause peer reads, stalling writes instead of looping.
    let sent = send_until_stalled(&mut peer, &request);

    let mut next = handshake(&lever.person);
    write_frame(&mut next, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut next).unwrap()["reply"], "status");

    for n in 0..sent / request.len() {
        let reply = read_frame(&mut peer).unwrap_or_else(|err| panic!("reply {n} was lost: {err}"));
        assert_eq!(reply["reply"], "status");
    }

    peer.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
    peer.write_all(&request[sent % request.len()..]).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["reply"], "status");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(
        !lever.log_text().contains("connection: closed"),
        "a peer that read nothing was closed: {}",
        lever.log_text()
    );
}

#[test]
fn a_peer_that_keeps_sending_and_reading_is_answered_beside_the_others() {
    const REQUESTS: usize = 400_000;

    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    let busy = handshake(&lever.person);
    busy.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    busy.set_write_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut busy_writer = busy.try_clone().unwrap();
    let mut busy_reader = busy;

    // Exceeds one wake's capacity so the shell request below is served concurrently.
    let writer = std::thread::spawn(move || {
        let request = encode_frame(&json!({ "op": "status" }));
        let chunk: Vec<u8> = request.iter().copied().cycle().take(request.len() * 1000).collect();
        for _ in 0..REQUESTS / 1000 {
            busy_writer.write_all(&chunk)?;
        }
        Ok::<(), io::Error>(())
    });
    let answered = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = answered.clone();
    let reader = std::thread::spawn(move || {
        for _ in 0..REQUESTS {
            let reply = read_frame(&mut busy_reader)?;
            assert_eq!(reply["reply"], "status");
            counted.fetch_add(1, Ordering::Relaxed);
        }
        Ok::<UnixStream, io::Error>(busy_reader)
    });

    let deadline = Instant::now() + Duration::from_secs(20);
    while answered.load(Ordering::Relaxed) < 1000 {
        assert!(Instant::now() < deadline, "the busy peer was not answered");
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut shell = handshake(&lever.surface);
    write_frame(&mut shell, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut shell).unwrap()["reply"], "status");

    writer.join().unwrap().expect("the busy peer's requests were all taken");
    let mut busy = reader.join().unwrap().expect("the busy peer's replies all came");

    write_frame(&mut busy, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut busy).unwrap()["reply"], "status");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(
        !lever.log_text().contains("connection: closed"),
        "a peer that read its replies was closed: {}",
        lever.log_text()
    );
}

#[test]
fn each_socket_keeps_its_own_count_of_connections() {
    const MAX_PEERS: usize = 64;

    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);

    let mut held: Vec<UnixStream> = (0..MAX_PEERS).map(|_| handshake(&lever.person)).collect();

    let mut extra = connect(&lever.person);
    let _ = write_frame(&mut extra, &json!({ "version": 1 }));
    assert_closed_without_reply(extra);

    let mut shell = handshake(&lever.surface);
    write_frame(&mut shell, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut shell).unwrap()["reply"], "status");
    for peer in &mut held {
        write_frame(peer, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(peer).unwrap()["reply"], "status");
    }

    drop(held.pop());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut peer = connect(&lever.person);
        let _ = write_frame(&mut peer, &json!({ "version": 1 }));
        if matches!(read_frame(&mut peer), Ok(reply) if reply == json!({ "version": 1 })) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the person socket took no connection after one left"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(
        lever.log_text().contains(&format!(
            "refused the person, which already has {MAX_PEERS} connections open"
        )),
        "expected the refusal in the log: {}",
        lever.log_text()
    );
}

fn start_with_short_deadlines(dir: &std::path::Path) -> RunningLever {
    start_with_deadlines(dir, 500)
}

fn start_with_deadlines(dir: &std::path::Path, ms: u64) -> RunningLever {
    let uid = my_uid();
    let ms = ms.to_string();
    let extra: Vec<String> = vec![
        "--version-deadline-ms".into(),
        ms.clone(),
        "--stall-deadline-ms".into(),
        ms,
    ];
    RunningLever::start_with_extra(dir, uid, uid, &extra)
}

#[test]
fn a_peer_that_sends_nothing_is_closed_after_the_version_deadline_with_one_line_saying_why() {
    let dir = TempDir::new();
    let mut lever = start_with_short_deadlines(&dir.0);

    let connected = Instant::now();
    let silent = connect(&lever.person);
    assert_closed_without_reply(silent);
    assert!(
        connected.elapsed() >= Duration::from_millis(500),
        "closed before the deadline"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let log = lever.log_text();
    let about_it: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("connection: ") && !line.ends_with("connection: the person connected"))
        .collect();
    assert_eq!(
        about_it,
        log.lines()
            .filter(|line| line.ends_with("connection: closed, the person stated no version within 500 ms"))
            .collect::<Vec<_>>(),
        "{log}"
    );
    assert_eq!(about_it.len(), 1, "{log}");
}

#[test]
fn silent_peers_that_fill_the_person_socket_give_way_once_the_deadline_clears_them() {
    const MAX_PEERS: usize = 64;

    let dir = TempDir::new();
    let mut lever = start_with_deadlines(&dir.0, 2000);

    let silent: Vec<UnixStream> = (0..MAX_PEERS)
        .map(|_| {
            let peer = connect(&lever.person);
            peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            peer
        })
        .collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    while lever
        .log_text()
        .lines()
        .filter(|line| line.ends_with("connection: the person connected"))
        .count()
        < MAX_PEERS
    {
        assert!(Instant::now() < deadline, "Lever did not take the silent peers");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut refused = connect(&lever.person);
    let _ = write_frame(&mut refused, &json!({ "version": 1 }));
    assert_closed_without_reply(refused);

    for peer in silent {
        assert_closed_without_reply(peer);
    }
    let mut taken = handshake(&lever.person);
    write_frame(&mut taken, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut taken).unwrap()["reply"], "status");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let log = lever.log_text();
    assert!(
        log.contains(&format!(
            "refused the person, which already has {MAX_PEERS} connections open"
        )),
        "{log}"
    );
    assert_eq!(
        log.lines()
            .filter(|line| line.ends_with("connection: closed, the person stated no version within 2 s"))
            .count(),
        MAX_PEERS,
        "{log}"
    );
}

#[test]
fn a_peer_that_stated_its_version_and_sends_nothing_more_stays_connected_past_every_deadline() {
    let dir = TempDir::new();
    let mut lever = start_with_short_deadlines(&dir.0);

    let mut person = handshake(&lever.person);
    let mut shell = handshake(&lever.surface);
    std::thread::sleep(Duration::from_millis(1500));
    for peer in [&mut person, &mut shell] {
        write_frame(peer, &json!({ "op": "status" })).unwrap();
        assert_eq!(read_frame(peer).unwrap()["reply"], "status");
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(!lever.log_text().contains("connection: closed"), "{}", lever.log_text());
}

#[test]
fn a_peer_that_stops_partway_through_a_frame_is_closed_after_the_stall_deadline() {
    let dir = TempDir::new();
    let mut lever = start_with_short_deadlines(&dir.0);

    let mut person = handshake(&lever.person);
    let frame = serde_json::to_vec(&json!({ "op": "status" })).unwrap();
    let begun = Instant::now();
    person.write_all(&(frame.len() as u32).to_be_bytes()).unwrap();
    person.write_all(&frame[..frame.len() / 2]).unwrap();
    assert_closed_without_reply(person);
    assert!(
        begun.elapsed() >= Duration::from_millis(500),
        "closed before the deadline"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(
        lever
            .log_text()
            .contains("connection: closed, the person left a frame unfinished for 500 ms"),
        "{}",
        lever.log_text()
    );
}

/// How many times Lever's log says one of the person's connections went.
fn departures(lever: &RunningLever) -> usize {
    lever
        .log_text()
        .lines()
        .filter(|line| {
            line.ends_with("connection: the person left") || line.ends_with("connection: the person disconnected")
        })
        .count()
}

fn wait_for_departures(lever: &RunningLever, wanted: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while departures(lever) < wanted {
        assert!(
            Instant::now() < deadline,
            "expected {wanted} departures in the log: {}",
            lever.log_text()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn each_peer_that_goes_is_logged_once() {
    let dir = TempDir::new();
    let uid = my_uid();
    let mut lever = RunningLever::start(&dir.0, uid, uid);
    let request = encode_frame(&json!({ "op": "status" }));

    {
        let mut held = handshake(&lever.person);
        send_until_stalled(&mut held, &request);
    }
    wait_for_departures(&lever, 1);

    {
        let mut hasty = handshake(&lever.person);
        let requests: Vec<u8> = request.iter().copied().cycle().take(request.len() * 100).collect();
        hasty.write_all(&requests).unwrap();
    }
    wait_for_departures(&lever, 2);

    drop(handshake(&lever.person));
    wait_for_departures(&lever, 3);

    let mut next = handshake(&lever.person);
    write_frame(&mut next, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut next).unwrap()["reply"], "status");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert_eq!(departures(&lever), 3, "{}", lever.log_text());
}

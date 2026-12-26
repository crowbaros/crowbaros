//! Waits on a service, a notification, or a file in the thread's project,
//! against `crowbar-stub-harness` (#591).
//!
//! None of these needs the session bus, the notification service, or a
//! running service: Base's service report is a file the test writes, the
//! shell is a peer on Lever's surface socket, and a project is a folder.

use crate::common;

use common::*;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const CAME: &str = "A wait you set came";

/// Lever with the stub harness and a service report at `report`.
fn start_lever(dir: &Path, script: &Path, report: &Path) -> RunningLever {
    let stub = Stub::opencode(script).lever_args(&[
        "--cgroup-dir",
        dir.join("no-cgroups").to_str().unwrap(),
        "--services-report",
        report.to_str().unwrap(),
    ]);
    stub.start(dir, my_uid())
}

/// Puts a report in place as `crowbar-monitor-status` does: whole, with a rename.
fn write_report(report: &Path, text: &str) {
    let tmp = report.with_extension("tmp");
    std::fs::write(&tmp, text).unwrap();
    std::fs::rename(&tmp, report).unwrap();
}

fn report_path(dir: &Path) -> PathBuf {
    let monitor = dir.join("monitor");
    std::fs::create_dir_all(&monitor).unwrap();
    monitor.join("services")
}

/// A project folder of its own.
fn project(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(path.join("src")).unwrap();
    path.canonicalize().unwrap()
}

fn send_in(peer: &mut UnixStream, thread: Option<&str>, text: &str, cwd: &Path) -> (String, u64) {
    write_frame(
        peer,
        &json!({ "op": "send", "thread": thread, "text": text, "cwd": cwd, "mode": "full-access" }),
    )
    .unwrap();
    let sent = read_until(peer, |frame| frame.get("reply").is_some());
    assert_eq!(sent["reply"], "sent", "{sent}");
    (
        sent["thread"].as_str().unwrap().to_string(),
        sent["turn"].as_u64().unwrap(),
    )
}

/// Reads until the thread's wait is parked, its act working, and keeps what
/// it read in `seen`.
fn wait_parked(peer: &mut UnixStream, thread: &str, seen: &mut Vec<Value>) {
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    loop {
        let frame = read_frame(peer).unwrap();
        let parked = frame["event"] == "act"
            && frame["thread"] == thread
            && frame["kind"] == "wait"
            && frame["state"] == "working";
        seen.push(frame);
        if parked {
            return;
        }
    }
}

fn wait_step(id: &str, arguments: Value, label: &str) -> Value {
    json!({
        "kind": "mcp_call",
        "id": id,
        "tool": "wait",
        "arguments": arguments,
        "reply": format!("{label}={{mcp_result}}\n|")
    })
}

fn set_wait_step(id: &str, arguments: Value, label: &str) -> Value {
    json!({
        "kind": "mcp_call",
        "id": id,
        "tool": "set_wait",
        "arguments": arguments,
        "reply": format!("{label}={{mcp_result}}\n|")
    })
}

/// The JSON a tool call's result was said in, after `prefix`.
fn tool_result(events: &[Value], prefix: &str) -> Value {
    let text = text_of(events);
    let at = text.find(prefix).unwrap_or_else(|| panic!("no {prefix} in {text}"));
    let rest = &text[at + prefix.len()..];
    let end = rest.find("\n|").unwrap_or(rest.len());
    serde_json::from_str(&rest[..end]).unwrap_or_else(|_| Value::String(rest[..end].to_string()))
}

/// The next turn of `thread` that a wait started: its `message` event.
fn next_wait_turn(peer: &mut UnixStream, thread: &str) -> Value {
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    read_until(peer, |frame| {
        frame["event"] == "message" && frame["thread"] == thread && frame["origin"] == "wait"
    })
}

/// Whether a turn begins on `thread` within `for_ms`.
fn a_turn_begins_within(peer: &mut UnixStream, thread: &str, for_ms: u64) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_millis(for_ms);
    let began = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            break false;
        }
        peer.set_read_timeout(Some(left.max(Duration::from_millis(1)))).unwrap();
        match read_frame(peer) {
            Ok(frame) if frame["event"] == "message" && frame["thread"] == thread => break true,
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    peer.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    began
}

fn came_turn() -> Value {
    json!({ "match": CAME, "steps": [ { "kind": "text", "text": "Seen it." } ] })
}

const REPORT_BEFORE: &str = "\
run: /var/service/sshd: (pid 812) 4021s; run: log: (pid 811) 4021s
down: /var/service/bluetoothd: 12s, normally up
run: /var/service/cups: (pid 900) 30s
";

#[test]
fn a_wait_returns_when_a_service_fails_and_when_one_starts() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    write_report(&report, REPORT_BEFORE);
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{ "match": "services", "steps": [
                wait_step("c1", json!({ "on": "service_failed", "service": "sshd", "timeout_ms": 10000 }), "FAILED"),
                wait_step("c2", json!({ "on": "service_started", "service": "bluetoothd", "timeout_ms": 10000 }), "STARTED"),
                wait_step("c3", json!({ "on": "service_started", "service": "no such", "timeout_ms": 100 }), "BAD")
            ] }]
        }),
    );
    let project_dir = project(&dir.0, "p");
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "services", &project_dir);

    let mut seen = Vec::new();
    wait_parked(&mut peer, &tid, &mut seen);
    write_report(
        &report,
        "run: /var/service/sshd: (pid 4410) 1s; run: log: (pid 811) 4026s\n\
         down: /var/service/bluetoothd: 17s, normally up\n\
         down: /var/service/cups: 1s, normally up\n",
    );
    wait_parked(&mut peer, &tid, &mut seen);
    write_report(
        &report,
        "run: /var/service/sshd: (pid 4410) 6s\n\
         run: /var/service/bluetoothd: (pid 4500) 2s\n\
         down: /var/service/cups: 6s, normally up\n",
    );
    let mut events: Vec<Value> = seen
        .into_iter()
        .filter(|f| f["thread"] == tid.as_str() && f["turn"] == turn)
        .collect();
    events.extend(turn_events(&mut peer, &tid, turn));
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    let failed = tool_result(&events, "FAILED=");
    assert_eq!(
        failed,
        json!({ "matched": true, "event": "service_failed", "service": { "name": "sshd" } })
    );
    let started = tool_result(&events, "STARTED=");
    assert_eq!(
        started,
        json!({ "matched": true, "event": "service_started", "service": { "name": "bluetoothd" } })
    );
    let bad = tool_result(&events, "BAD=");
    assert!(
        bad.as_str().is_some_and(|t| t.contains("not the name of a service")),
        "{bad}"
    );
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_service_fails_closed_when_lever_has_no_report() {
    let dir = TempDir::new();
    let report = dir.0.join("nowhere/services");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{ "match": "services", "steps": [
                wait_step("c1", json!({ "on": "service_failed", "timeout_ms": 5000 }), "IN_TURN"),
                set_wait_step("c2", json!({ "on": "service_failed" }), "LATER")
            ] }]
        }),
    );
    let project_dir = project(&dir.0, "p");
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "services", &project_dir);
    let events = turn_events(&mut peer, &tid, turn);
    for label in ["IN_TURN=", "LATER="] {
        let said = tool_result(&events, label);
        assert!(
            said.as_str()
                .is_some_and(|t| t.contains("Service events are not available")),
            "{label} {said}"
        );
    }
    lever.kill_and_wait();
}

#[test]
fn a_notification_event_says_which_app_and_when_and_never_its_text() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    write_report(&report, REPORT_BEFORE);
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{ "match": "notified", "steps": [
                wait_step("c1", json!({ "on": "notification_arrived", "app": "firefox", "timeout_ms": 10000 }), "NOTE")
            ] }]
        }),
    );
    let project_dir = project(&dir.0, "project-4821");
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);

    let refused = ask_lever(&mut peer, json!({ "op": "notified", "app": "Firefox" }));
    assert_eq!(refused["code"], "unsupported", "{refused}");

    let (tid, turn) = send_in(&mut peer, None, "notified", &project_dir);
    wait_parked(&mut peer, &tid, &mut Vec::new());
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut shell = handshake(&lever.surface);
    let other = ask_lever(&mut shell, json!({ "op": "notified", "app": "Editor" }));
    assert_eq!(other["reply"], "ok", "{other}");
    let said = ask_lever(
        &mut shell,
        json!({ "op": "notified", "app": "Firefox", "summary": "Your code is example-code-4821", "body": "secret words" }),
    );
    assert_eq!(said["reply"], "ok", "{said}");

    let events = turn_events(&mut peer, &tid, turn);
    let note = tool_result(&events, "NOTE=");
    assert_eq!(note["matched"], true, "{note}");
    assert_eq!(note["event"], "notification_arrived");
    let carried = note["notification"].as_object().unwrap();
    assert_eq!(carried.len(), 2, "the app and the time, nothing else: {note}");
    assert_eq!(carried["app"], "Firefox");
    let at = carried["at"].as_i64().unwrap();
    assert!(at >= before && at <= before + 30, "{note}");
    let record = resume(&mut peer, &tid);
    assert_eq!(record["cwd"], json!(project_dir));
    let record = record.to_string();
    for word in ["example-code-4821", "secret", "Your code"] {
        assert!(!record.contains(word), "{word} in the thread's record: {record}");
    }
    lever.kill_and_wait();
}

#[test]
fn a_file_event_reaches_a_thread_only_from_its_own_project_folder() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    write_report(&report, REPORT_BEFORE);
    let mine = project(&dir.0, "mine");
    let theirs = project(&dir.0, "theirs");
    let outside = project(&dir.0, "outside");
    std::os::unix::fs::symlink(&outside, mine.join("away")).unwrap();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                { "match": "files", "steps": [
                    wait_step("c1", json!({ "on": "file_changed", "timeout_ms": 10000 }), "FILE"),
                    wait_step("c2", json!({ "on": "file_changed", "path": "../theirs", "timeout_ms": 100 }), "UP"),
                    wait_step("c3", json!({ "on": "file_changed", "path": theirs.join("src"), "timeout_ms": 100 }), "ABS"),
                    wait_step("c4", json!({ "on": "file_changed", "path": "away", "timeout_ms": 100 }), "LINK")
                ] },
                came_turn(),
                { "match": "theirs", "steps": [ set_wait_step("t1", json!({ "on": "file_changed", "repeat": true }), "THEIRS") ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (other, other_turn) = send_in(&mut peer, None, "theirs", &theirs);
    let set = turn_events(&mut peer, &other, other_turn);
    assert!(tool_result(&set, "THEIRS=")["wait"].is_string(), "{set:?}");

    let (tid, turn) = send_in(&mut peer, None, "files", &mine);
    wait_parked(&mut peer, &tid, &mut Vec::new());
    std::fs::write(theirs.join("src/theirs.rs"), "x").unwrap();
    std::fs::write(outside.join("src/secret"), "x").unwrap();
    std::fs::write(mine.join("away/src/through-the-link"), "x").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    std::fs::write(mine.join("src/main.rs"), "fn main() {}").unwrap();

    let events = turn_events(&mut peer, &tid, turn);
    let file = tool_result(&events, "FILE=");
    assert_eq!(
        file,
        json!({ "matched": true, "event": "file_changed", "file": { "path": "src/main.rs", "change": "created" } })
    );
    for label in ["UP=", "ABS="] {
        let said = tool_result(&events, label);
        assert!(
            said.as_str()
                .is_some_and(|t| t.contains("must be in this thread's project folder")),
            "{label} {said}"
        );
    }
    let link = tool_result(&events, "LINK=");
    assert!(link.as_str().is_some_and(|t| t.contains("link")), "{link}");
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_file_needs_a_project_folder() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{ "match": "files", "steps": [
                wait_step("c1", json!({ "on": "file_changed", "timeout_ms": 100 }), "FILE")
            ] }]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "files", Path::new("/"));
    let events = turn_events(&mut peer, &tid, turn);
    let said = tool_result(&events, "FILE=");
    assert!(said.as_str().is_some_and(|t| t.contains("no project folder")), "{said}");
    lever.kill_and_wait();
}

#[test]
fn waits_that_outlast_the_turn_start_it_on_a_file_a_service_and_a_notification() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    write_report(&report, REPORT_BEFORE);
    let mine = project(&dir.0, "mine");
    let theirs = project(&dir.0, "theirs");
    std::fs::create_dir_all(mine.join("out")).unwrap();
    std::fs::create_dir_all(theirs.join("out")).unwrap();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [
                    set_wait_step("c1", json!({ "on": "file_changed", "path": "out" }), "FILE"),
                    set_wait_step("c2", json!({ "on": "service_failed", "service": "cups" }), "SERVICE"),
                    set_wait_step("c3", json!({ "on": "notification_arrived", "app": "Builder", "repeat": true }), "NOTE")
                ] },
                { "match": "theirs", "steps": [ set_wait_step("t1", json!({ "on": "file_changed", "path": "out" }), "THEIRS") ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (other, other_turn) = send_in(&mut peer, None, "theirs", &theirs);
    turn_events(&mut peer, &other, other_turn);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    let events = turn_events(&mut peer, &tid, turn);
    let file = tool_result(&events, "FILE=");
    assert_eq!(file["what"], "out changes", "{file}");
    assert_eq!(file["on"], "file_changed");
    assert_eq!(tool_result(&events, "SERVICE=")["what"], "Service cups fails");
    assert_eq!(
        tool_result(&events, "NOTE=")["what"],
        "A notification comes from Builder"
    );

    std::fs::write(theirs.join("out/app"), "x").unwrap();
    let theirs_came = next_wait_turn(&mut peer, &other);
    assert!(theirs_came["text"].as_str().unwrap().contains(r#""path":"out/app""#));
    assert!(!a_turn_begins_within(&mut peer, &tid, 500));

    std::fs::write(mine.join("out/app"), "x").unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains("[A wait you set came: out changes.]"), "{text}");
    assert!(text.contains(r#""path":"out/app""#), "{text}");
    assert!(text.contains("has ended"), "{text}");
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());

    write_report(
        &report,
        "run: /var/service/sshd: (pid 812) 4026s\n\
         down: /var/service/bluetoothd: 17s, normally up\n\
         down: /var/service/cups: 0s, normally up, want up\n",
    );
    let message = next_wait_turn(&mut peer, &tid);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(r#""event":"service_failed""#), "{text}");
    assert!(text.contains(r#""name":"cups""#), "{text}");
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());

    let mut shell = handshake(&lever.surface);
    assert_eq!(
        ask_lever(
            &mut shell,
            json!({ "op": "notified", "app": "Builder", "body": "Build 12 passed" })
        )["reply"],
        "ok"
    );
    let message = next_wait_turn(&mut peer, &tid);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(r#""event":"notification_arrived""#), "{text}");
    assert!(text.contains(r#""app":"Builder""#), "{text}");
    assert!(!text.contains("Build 12"), "{text}");
    assert!(text.contains("waits again"), "{text}");
    lever.kill_and_wait();
}

#[test]
fn a_busy_thread_keeps_the_first_notification_for_once_and_the_latest_for_a_repeating_wait() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    let go = dir.0.join("go");
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            came_turn(),
            { "match": "set", "steps": [
                set_wait_step("a", json!({ "on": "notification_arrived" }), "ONCE"),
                set_wait_step("b", json!({ "on": "notification_arrived", "repeat": true }), "AGAIN")
            ] },
            { "match": "busy", "steps": [
                { "kind": "await_file", "path": go },
                { "kind": "text", "text": "Ready." }
            ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    let set = turn_events(&mut peer, &tid, turn);
    let once = tool_result(&set, "ONCE=");
    let again = tool_result(&set, "AGAIN=");
    let (_, busy) = send_in(&mut peer, Some(&tid), "busy", &mine);
    let mut shell = handshake(&lever.surface);
    for app in ["First", "Middle", "Last"] {
        assert_eq!(
            ask_lever(
                &mut shell,
                json!({ "op": "notified", "app": app, "body": "Private body" })
            )["reply"],
            "ok"
        );
    }
    std::fs::write(&go, "").unwrap();
    turn_events(&mut peer, &tid, busy);
    let mut seen = Vec::new();
    for _ in 0..2 {
        let event = next_wait_turn(&mut peer, &tid);
        let expected = if event["wait"] == once["wait"] {
            "First"
        } else {
            assert_eq!(event["wait"], again["wait"]);
            "Last"
        };
        let text = event["text"].as_str().unwrap();
        assert!(text.contains(expected) && !text.contains("Private body"), "{text}");
        seen.push(expected);
        turn_events(&mut peer, &tid, event["turn"].as_u64().unwrap());
    }
    seen.sort_unstable();
    assert_eq!(seen, ["First", "Last"]);
    lever.kill_and_wait();
}

#[test]
fn an_in_turn_wait_on_a_file_hears_only_what_changes_once_it_waits() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    let early = mine.join("early.txt");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "file_changed" }), "SET") ] },
                { "match": "late", "steps": [
                    { "kind": "spawn", "pid_file": dir.0.join("pid").to_str().unwrap(),
                      "command": format!("echo x > '{}'", early.display()) },
                    { "kind": "pause_ms", "ms": 500 },
                    wait_step("c2", json!({ "on": "file_changed", "path": "early.txt", "timeout_ms": 800 }), "LATE")
                ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    turn_events(&mut peer, &tid, turn);
    let (_, turn) = send_in(&mut peer, Some(&tid), "late", &mine);
    let events = turn_events(&mut peer, &tid, turn);
    assert!(early.exists());
    let late = tool_result(&events, "LATE=");
    assert_eq!(late["timed_out"], true, "the write came before the wait: {late}");
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_file_follows_its_thread_to_a_new_project() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                came_turn(),
                { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "file_changed" }), "SET") ] },
                { "match": "move", "steps": [ {
                    "kind": "mcp_call", "id": "c2", "tool": "make_project",
                    "arguments": { "name": "moved" }, "reply": "MOVED={mcp_result}\n|"
                } ] }
            ]
        }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    turn_events(&mut peer, &tid, turn);
    let (_, turn) = send_in(&mut peer, Some(&tid), "move", &mine);
    let events = turn_events(&mut peer, &tid, turn);
    assert!(text_of(&events).contains("MOVED="), "{events:?}");
    let moved = PathBuf::from(resume(&mut peer, &tid)["cwd"].as_str().unwrap().to_string());
    assert_ne!(moved, mine);

    std::fs::write(mine.join("src/old.rs"), "x").unwrap();
    assert!(!a_turn_begins_within(&mut peer, &tid, 600));
    std::fs::write(moved.join("new.rs"), "x").unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(r#""path":"new.rs""#), "{text}");
    lever.kill_and_wait();
}

#[test]
fn a_repeating_file_wait_is_not_held_for_what_changes_while_its_own_turn_works() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    std::fs::create_dir_all(mine.join("out")).unwrap();
    let go = dir.0.join("go");
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            { "match": CAME, "steps": [ { "kind": "await_file", "path": go }, { "kind": "text", "text": "Seen it." } ] },
            { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "file_changed", "path": "out", "repeat": true }), "FILE") ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    turn_events(&mut peer, &tid, turn);
    std::fs::write(mine.join("out/a"), "x").unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    std::fs::write(mine.join("out/b"), "x").unwrap();
    assert_eq!(ask_lever(&mut peer, json!({ "op": "status" }))["reply"], "status");
    std::fs::write(&go, "").unwrap();
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());
    assert!(
        !a_turn_begins_within(&mut peer, &tid, 800),
        "that change starts no turn"
    );
    let waits = ask_lever(&mut peer, json!({ "op": "waits" }));
    let wait = &waits["waits"][0];
    assert!(wait.get("held").is_none_or(Value::is_null), "{waits}");
    assert_eq!(wait["turns"], 1, "{waits}");
    assert_ne!(wait["came"], true, "{waits}");
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_folder_hears_it_removed_and_made_again() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    std::fs::create_dir_all(mine.join("out")).unwrap();
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            came_turn(),
            { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "file_changed", "path": "out" }), "FILE") ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    turn_events(&mut peer, &tid, turn);
    std::fs::remove_dir(mine.join("out")).unwrap();
    std::fs::create_dir(mine.join("out")).unwrap();
    std::fs::write(mine.join("out/app"), "x").unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(r#""path":"out","change":"removed""#), "{text}");
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_service_is_refused_while_no_one_writes_the_report() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    write_report(&report, REPORT_BEFORE);
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            { "match": "fresh", "steps": [ set_wait_step("c1", json!({ "on": "service_failed", "service": "cups" }), "FRESH") ] },
            { "match": "stale", "steps": [
                wait_step("c2", json!({ "on": "service_failed", "timeout_ms": 5000 }), "STALE")
            ] }
        ] }),
    );
    let project_dir = project(&dir.0, "p");
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "fresh", &project_dir);
    let events = turn_events(&mut peer, &tid, turn);
    assert!(tool_result(&events, "FRESH=")["wait"].is_string(), "{events:?}");

    let old = std::time::SystemTime::now() - Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(&report)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let (_, turn) = send_in(&mut peer, Some(&tid), "stale", &project_dir);
    let events = turn_events(&mut peer, &tid, turn);
    let said = tool_result(&events, "STALE=");
    assert!(said.as_str().is_some_and(|t| t.contains("last written")), "{said}");
    lever.kill_and_wait();
}

/// CPU time a process has used, in clock ticks.
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 2..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}

#[test]
fn a_turn_does_not_spin_lever_while_the_service_report_is_not_there() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [{ "match": "pause", "steps": [
            { "kind": "pause_ms", "ms": 2000 }, { "kind": "text", "text": "ok" }
        ] }] }),
    );
    let project_dir = project(&dir.0, "p");
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "pause", &project_dir);
    std::thread::sleep(Duration::from_millis(300));
    let before = cpu_ticks(lever.pid());
    turn_events(&mut peer, &tid, turn);
    let used = cpu_ticks(lever.pid()) - before;
    assert!(used < 40, "Lever used {used} clock ticks in a turn of 2 s");
    lever.kill_and_wait();
}

#[test]
fn a_repeating_wait_on_a_folder_not_there_yet_hears_what_is_written_in_it() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            came_turn(),
            { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "file_changed", "path": "out", "repeat": true }), "FILE") ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    turn_events(&mut peer, &tid, turn);
    std::fs::create_dir(mine.join("out")).unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    assert!(
        message["text"]
            .as_str()
            .unwrap()
            .contains(r#""path":"out","change":"created""#)
    );
    turn_events(&mut peer, &tid, message["turn"].as_u64().unwrap());
    std::fs::write(mine.join("out/app"), "x").unwrap();
    wait_until("the wait to hear the write", || {
        let waits = ask_lever(&mut handshake(&lever.person), json!({ "op": "waits" }));
        waits["waits"][0]["came"] == true && waits["waits"][0]["held"].is_null()
    });
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_file_hears_its_folder_swapped_and_a_folder_it_cannot_read_refuses_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    std::fs::create_dir_all(mine.join("out")).unwrap();
    std::fs::write(mine.join("out/app"), "x").unwrap();
    std::fs::create_dir_all(mine.join("locked")).unwrap();
    std::fs::set_permissions(mine.join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            came_turn(),
            { "match": "set", "steps": [
                set_wait_step("c1", json!({ "on": "file_changed", "path": "out/app" }), "FILE"),
                wait_step("c2", json!({ "on": "file_changed", "timeout_ms": 0 }), "WHOLE")
            ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    let events = turn_events(&mut peer, &tid, turn);
    // Restore 0o755 before asserting so TempDir cleanup succeeds if an assertion fails.
    std::fs::set_permissions(mine.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(tool_result(&events, "FILE=")["wait"].is_string(), "{events:?}");
    assert_eq!(tool_result(&events, "WHOLE=")["timed_out"], true, "{events:?}");
    std::fs::rename(mine.join("out"), mine.join("out.old")).unwrap();
    std::fs::create_dir(mine.join("out")).unwrap();
    let message = next_wait_turn(&mut peer, &tid);
    let text = message["text"].as_str().unwrap();
    assert!(text.contains(r#""path":"out/app","change":"removed""#), "{text}");
    lever.kill_and_wait();
}

#[test]
fn a_wait_on_a_file_not_there_hears_nothing_when_its_folder_goes() {
    let dir = TempDir::new();
    let report = report_path(&dir.0);
    let mine = project(&dir.0, "mine");
    std::fs::create_dir_all(mine.join("out")).unwrap();
    let script = write_script(
        &dir.0,
        &json!({ "modes": true, "turns": [
            came_turn(),
            { "match": "set", "steps": [ set_wait_step("c1", json!({ "on": "file_changed", "path": "out/result.txt" }), "FILE") ] }
        ] }),
    );
    let mut lever = start_lever(&dir.0, &script, &report);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send_in(&mut peer, None, "set", &mine);
    turn_events(&mut peer, &tid, turn);
    std::fs::rename(mine.join("out"), mine.join("out.old")).unwrap();
    assert!(!a_turn_begins_within(&mut peer, &tid, 1000));
    let waits = ask_lever(&mut peer, json!({ "op": "waits" }));
    assert_eq!(waits["waits"].as_array().unwrap().len(), 1, "{waits}");
    std::fs::create_dir(mine.join("out")).unwrap();
    let result = mine.join("out/result.txt");
    let mut other = handshake(&lever.person);
    wait_until("a turn for the new file", || {
        let _ = std::fs::remove_file(&result);
        std::fs::write(&result, "x").unwrap();
        resume(&mut other, &tid)["turns"].as_array().unwrap().len() == 2
    });
    let message = next_wait_turn(&mut peer, &tid);
    assert!(
        message["text"].as_str().unwrap().contains(r#""path":"out/result.txt""#),
        "{message}"
    );
    lever.kill_and_wait();
}

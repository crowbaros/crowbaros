//! End-to-end integration tests for in-turn event waits against
//! `crowbar-stub-harness` (#590).

use crate::common;

use common::fake_fulcrum::*;
use common::*;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

fn start_lever_with_fulcrum(dir: &Path, script: &Path, fulcrum_socket: Option<&Path>) -> RunningLever {
    let mut stub = Stub::opencode(script);
    if let Some(sock) = fulcrum_socket {
        stub = stub.lever_args(&["--fulcrum-wayland-socket", sock.to_str().unwrap()]);
    }
    stub.start(dir, my_uid())
}

#[test]
fn wait_returns_on_window_opened_and_closed_in_ask_first_mode() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "existing".into(),
            title: "already open".into(),
            workspace: 1,
        }],
    );
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "wait-open",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-open",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "foot",
                                "title": "build",
                                "timeout_ms": 5000
                            },
                            "reply": "OPEN={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "wait-close",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-close",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_closed",
                                "app_id": "foot",
                                "timeout_ms": 5000
                            },
                            "reply": "CLOSE={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn1) = send(&mut peer, None, "wait-open");
    wait_for_working_act(&mut peer, &tid, turn1);
    fulcrum.open_window("0x2", "com.crowbaros.Editor", "notes.md", 1);
    fulcrum.wait_thread_told(&tid);
    fulcrum.open_window("0x4", "foot", "cargo build", 2);

    let events1 = turn_events(&mut peer, &tid, turn1);
    assert!(
        !events1.iter().any(|e| e["event"] == "request"),
        "wait must be allowed by default in ask-first mode without a permission request: {events1:?}"
    );
    assert_eq!(events1.last().unwrap()["event"], "done");
    let open_text = text_of(&events1);
    let open_json: Value = serde_json::from_str(open_text.strip_prefix("OPEN=").expect(&open_text)).unwrap();
    assert_eq!(open_json["matched"], true);
    assert_eq!(open_json["event"], "window_opened");
    assert_eq!(
        open_json["window"],
        json!({
            "id": "0x4",
            "app_id": "foot",
            "title": "cargo build",
            "workspace": 2
        })
    );
    assert_eq!(open_json["window"].as_object().unwrap().len(), 4);

    let (_, turn2) = send(&mut peer, Some(&tid), "wait-close");
    wait_for_working_act(&mut peer, &tid, turn2);
    fulcrum.close_window("0x4");

    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let close_text = text_of(&events2);
    let close_json: Value = serde_json::from_str(close_text.strip_prefix("CLOSE=").expect(&close_text)).unwrap();
    assert_eq!(close_json["matched"], true);
    assert_eq!(close_json["event"], "window_closed");
    assert_eq!(
        close_json["window"],
        json!({
            "id": "0x4",
            "app_id": "foot",
            "title": "cargo build",
            "workspace": 2
        })
    );

    lever.kill_and_wait();
}

#[test]
fn wait_returns_on_thread_process_exited_with_status_and_blocks_other_threads() {
    let dir = TempDir::new();
    let pid_exit = dir.0.join("exit.pid");
    let pid_sig = dir.0.join("sig.pid");
    let pid_other = dir.0.join("other.pid");

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "wait-exit-code",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_exit.to_str().unwrap(),
                            "detach": true,
                            "command": "sleep 0.12; exit 42"
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-proc-exit",
                            "tool": "wait",
                            "pid_from_file": pid_exit.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 5000
                            },
                            "reply": "PROC_EXIT={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "wait-signal",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_sig.to_str().unwrap(),
                            "detach": false,
                            "command": "exec sleep 30"
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-proc-sig",
                            "tool": "wait",
                            "pid_from_file": pid_sig.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 5000
                            },
                            "reply": "PROC_SIG={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "spawn-for-a",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_other.to_str().unwrap(),
                            "detach": false,
                            "command": "exec sleep 30"
                        },
                        { "kind": "text", "text": "spawned" }
                    ],
                    "stall": true
                },
                {
                    "match": "peek-other-thread",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-peek",
                            "tool": "wait",
                            "pid_from_file": pid_other.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 2000
                            },
                            "reply": "PEEK={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);

    let (tid, turn1) = send(&mut peer, None, "wait-exit-code");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("PROC_EXIT=").expect(&text1))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text1}"));
    let expected_pid1: u64 = std::fs::read_to_string(&pid_exit).unwrap().trim().parse().unwrap();
    assert_eq!(res1["matched"], true);
    assert_eq!(res1["event"], "process_exited");
    assert_eq!(res1["process"]["pid"], expected_pid1);
    assert_eq!(res1["process"]["exit_code"], 42);
    assert!(res1["process"]["signal"].is_null());

    let (_, turn2) = send(&mut peer, Some(&tid), "wait-signal");
    wait_for_working_act(&mut peer, &tid, turn2);
    let sig_pid = read_pid_file(&pid_sig);
    // SAFETY: sending SIGTERM to our test's spawned child process.
    unsafe {
        libc::kill(sig_pid as libc::pid_t, libc::SIGTERM);
    }
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    let res2: Value = serde_json::from_str(text2.strip_prefix("PROC_SIG=").expect(&text2)).unwrap();
    assert_eq!(res2["matched"], true);
    assert_eq!(res2["event"], "process_exited");
    assert_eq!(res2["process"]["pid"], sig_pid);
    assert!(res2["process"]["exit_code"].is_null());
    assert_eq!(res2["process"]["signal"], libc::SIGTERM);
    assert_eq!(res2["process"]["signal_name"], "SIGTERM");

    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);
    let (tid_a, _) = send(&mut peer_a, None, "spawn-for-a");
    read_until(&mut peer_a, |f| f["event"] == "text" && f["thread"] == tid_a);
    read_pid_file(&pid_other);

    let (tid_b, turn_b) = send(&mut peer_b, None, "peek-other-thread");
    let events_b = turn_events(&mut peer_b, &tid_b, turn_b);
    assert_eq!(events_b.last().unwrap()["event"], "done");
    let peek_text = text_of(&events_b);
    assert!(
        peek_text.contains("not running in this thread's control group"),
        "expected cross-thread process wait to be refused, got: {peek_text}"
    );

    lever.kill_and_wait();
}

#[test]
fn wait_returns_timed_out_and_rejects_above_cap() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "timeout-test",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-timeout",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "never-opens",
                                "timeout_ms": 150
                            },
                            "reply": "TIMEOUT={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "over-cap",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-cap",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "timeout_ms": 180001
                            },
                            "reply": "CAP={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn1) = send(&mut peer, None, "timeout-test");
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("TIMEOUT=").expect(&text1)).unwrap();
    assert_eq!(res1["matched"], false);
    assert_eq!(res1["timed_out"], true);
    assert_eq!(res1["event"], "window_opened");
    assert!(res1["waited_ms"].as_u64().unwrap_or(0) >= 130);

    let (_, turn2) = send(&mut peer, Some(&tid), "over-cap");
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    assert!(
        text2.contains("between 0 and 180000"),
        "expected cap refusal, got: {text2}"
    );

    lever.kill_and_wait();
}

#[test]
fn window_event_does_not_reach_thread_that_cannot_see_that_window() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "wait-secret",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-secret",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x9",
                                "timeout_ms": 450
                            },
                            "reply": "RES={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);

    let (tid_a, turn_a) = send(&mut peer_a, None, "wait-secret");
    let (tid_b, turn_b) = send(&mut peer_b, None, "wait-secret");
    wait_for_working_act(&mut peer_a, &tid_a, turn_a);
    wait_for_working_act(&mut peer_b, &tid_b, turn_b);

    fulcrum.open_window_for_threads("0x9", "private-app", "only-for-a", 3, &[&tid_a]);

    let events_a = turn_events(&mut peer_a, &tid_a, turn_a);
    assert_eq!(events_a.last().unwrap()["event"], "done");
    let text_a = text_of(&events_a);
    let res_a: Value = serde_json::from_str(text_a.strip_prefix("RES=").expect(&text_a)).unwrap();
    assert_eq!(res_a["matched"], true);
    assert_eq!(res_a["event"], "window_opened");
    assert_eq!(res_a["window"]["id"], "0x9");

    let events_b = turn_events(&mut peer_b, &tid_b, turn_b);
    assert_eq!(events_b.last().unwrap()["event"], "done");
    let text_b = text_of(&events_b);
    let res_b: Value = serde_json::from_str(text_b.strip_prefix("RES=").expect(&text_b)).unwrap();
    assert_eq!(
        res_b["matched"], false,
        "thread B must never receive a window event it cannot see in its desktop context: {res_b}"
    );
    assert_eq!(res_b["timed_out"], true);

    lever.kill_and_wait();
}

fn wait_for_working_act(peer: &mut std::os::unix::net::UnixStream, thread: &str, turn: u64) {
    read_until(peer, |e| {
        assert_ne!(e["event"], "request", "a wait must not ask for permission: {e}");
        e["thread"] == thread
            && e["turn"] == turn
            && e["event"] == "act"
            && e["kind"] == "wait"
            && e["state"] == "working"
    });
}

fn assert_wait_stopped(events: &[Value], kind: &str) {
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    assert!(
        events.iter().any(|e| {
            e["event"] == "act"
                && e["kind"] == kind
                && e["state"] == "failed"
                && e["detail"] == "This turn was stopped."
        }),
        "{events:?}"
    );
}

#[test]
fn stop_ends_an_in_progress_wait_immediately() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "long-wait",
                    "stall": true,
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-long",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "never-opens",
                                "timeout_ms": 30000
                            },
                            "reply": "LONG={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "long-wait");
    wait_for_working_act(&mut peer, &tid, turn);

    let waiting = resume(&mut admin, &tid);
    let waits_in_progress: Vec<Value> = waiting["turns"][0]["acts"]
        .as_array()
        .expect("acts array")
        .iter()
        .filter(|a| a["kind"] == "wait")
        .cloned()
        .collect();
    assert_eq!(
        waits_in_progress.len(),
        1,
        "a wait in progress must show as one act: {waiting}"
    );
    assert_eq!(waits_in_progress[0]["state"], "working", "{waiting}");
    assert!(
        waits_in_progress[0]["title"]
            .as_str()
            .unwrap_or("")
            .starts_with("Waiting for window to open"),
        "{waiting}"
    );

    let stop_started = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );

    let events = turn_events(&mut peer, &tid, turn);
    assert_wait_stopped(&events, "wait");
    assert!(
        stop_started.elapsed() < Duration::from_secs(3),
        "Stop must end a 30s wait immediately, took {:?}",
        stop_started.elapsed()
    );

    let rec = resume(&mut peer, &tid);
    assert_eq!(rec["turns"][0]["state"], "stopped");
    let acts = rec["turns"][0]["acts"].as_array().expect("acts array");
    let waits: Vec<&Value> = acts.iter().filter(|a| a["kind"] == "wait").collect();
    assert_eq!(
        waits.len(),
        1,
        "the wait's act ends with it, and no second act is made: {acts:?}"
    );
    assert_eq!(waits[0]["id"], waits_in_progress[0]["id"], "{acts:?}");
    assert_eq!(waits[0]["state"], "failed", "{acts:?}");
    assert!(
        waits[0]["detail"].as_str().unwrap_or("").contains("stopped"),
        "expected stopped wait act in record, got: {acts:?}"
    );
    assert!(
        waits[0]["title"]
            .as_str()
            .unwrap_or("")
            .starts_with("Waited for window to open"),
        "{acts:?}"
    );

    lever.kill_and_wait();
}

#[test]
fn wait_catches_fast_exiting_process_and_unfiltered_process_exit_and_stop_all() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let gate = child_gate(&dir.0);
    let pid_fast = dir.0.join("fast.pid");
    let pid_unfiltered = dir.0.join("unfiltered.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "fast-exit",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_fast.to_str().unwrap(),
                            "detach": true,
                            "command": format!("read go < '{}'; exit 7", gate.display())
                        },
                        { "kind": "ask", "id": "child", "title": "Finish the child process" },
                        {
                            "kind": "mcp_call",
                            "id": "call-fast",
                            "tool": "wait",
                            "pid_from_file": pid_fast.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 3000
                            },
                            "reply": "FAST={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "unfiltered-exit",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_unfiltered.to_str().unwrap(),
                            "detach": true,
                            "command": format!("read go < '{}'; exit 9", gate.display())
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-unfiltered",
                            "tool": "wait",
                            "arguments": {
                                "on": "process_exited",
                                "command": "sh",
                                "timeout_ms": 5000
                            },
                            "reply": "ANY={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "stop-all-wait",
                    "stall": true,
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-stop-all",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "app_id": "never",
                                "timeout_ms": 30000
                            },
                            "reply": "STOPALL={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    let timeout = peer.read_timeout().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    let (tid, turn1) = send(&mut peer, None, "fast-exit");
    let fast_pid = read_pid_file(&pid_fast);
    before_first_wait(&mut peer, &tid, || {
        release_child(&gate);
        wait_until("fast process to exit", || !alive(fast_pid));
    });
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("FAST=").expect(&text1))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text1}"));
    assert_eq!(res1["matched"], true);
    assert_eq!(res1["process"]["pid"], fast_pid);
    assert_eq!(res1["process"]["exit_code"], 7);

    let (_, turn2) = send(&mut peer, Some(&tid), "unfiltered-exit");
    wait_for_working_act(&mut peer, &tid, turn2);
    release_child(&gate);
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    let res2: Value = serde_json::from_str(text2.strip_prefix("ANY=").expect(&text2))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text2}"));
    assert_eq!(res2["matched"], true);
    assert_eq!(res2["process"]["pid"], read_pid_file(&pid_unfiltered));
    assert_eq!(res2["process"]["exit_code"], 9);

    peer.set_read_timeout(timeout).unwrap();
    let (_, turn3) = send(&mut peer, Some(&tid), "stop-all-wait");
    wait_for_working_act(&mut peer, &tid, turn3);
    let started = Instant::now();
    let stop_reply = ask_lever(&mut admin, json!({ "op": "stop-all" }));
    assert_eq!(stop_reply["reply"], "ok");
    let events3 = turn_events(&mut peer, &tid, turn3);
    assert_wait_stopped(&events3, "wait");
    assert!(started.elapsed() < Duration::from_secs(3));

    lever.kill_and_wait();
}

#[test]
fn stop_ends_an_in_progress_window_drawn_wait_immediately() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "foot".into(),
            title: "shared".into(),
            workspace: 1,
        }],
    );
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "draw-legacy",
                    "stall": true,
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-draw-legacy",
                            "tool": "wait",
                            "arguments": {
                                "id": "0x1",
                                "wait_ms": 5000
                            },
                            "reply": "LEGACY={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "draw-explicit",
                    "stall": true,
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-draw-explicit",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_drawn",
                                "id": "0x1",
                                "timeout_ms": 5000
                            },
                            "reply": "EXPLICIT={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);
    let mut admin = handshake(&lever.person);

    let (tid, turn1) = send(&mut peer, None, "draw-legacy");
    fulcrum.wait_draw_waits_started(1);
    let stop1 = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_wait_stopped(&events1, "input");
    assert!(
        stop1.elapsed() < Duration::from_secs(2),
        "Stop must preempt a 5s legacy draw wait immediately, took {:?}",
        stop1.elapsed()
    );
    wait_until("first draw wait destroyed in Fulcrum", || {
        fulcrum.draw_waits_destroyed() >= 1
    });

    let (_, turn2) = send(&mut peer, Some(&tid), "draw-explicit");
    fulcrum.wait_draw_waits_started(2);
    let stop2 = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_wait_stopped(&events2, "input");
    assert!(
        stop2.elapsed() < Duration::from_secs(2),
        "Stop must preempt a 5s explicit window_drawn wait immediately, took {:?}",
        stop2.elapsed()
    );
    wait_until("second draw wait destroyed in Fulcrum", || {
        fulcrum.draw_waits_destroyed() >= 2
    });

    fulcrum.set_stall_thread_handshake(true);
    let (_, turn3) = send(&mut peer, Some(&tid), "draw-explicit");
    fulcrum.wait_stalled_handshake();
    let stop3 = Instant::now();
    assert_eq!(
        ask_lever(&mut admin, json!({ "op": "stop", "thread": tid })),
        json!({ "reply": "ok" })
    );
    let events3 = turn_events(&mut peer, &tid, turn3);
    assert_wait_stopped(&events3, "input");
    assert!(
        stop3.elapsed() < Duration::from_secs(2),
        "Stop must preempt a draw wait stalled in Wayland handshake immediately, took {:?}",
        stop3.elapsed()
    );

    lever.kill_and_wait();
}

fn before_first_wait(peer: &mut std::os::unix::net::UnixStream, thread: &str, change: impl FnOnce()) {
    let request = read_until(peer, |e| {
        e["thread"] == thread && e["event"] == "request" && e["state"] == "waiting"
    });
    change();
    let reply = ask_lever(
        peer,
        json!({"op": "answer", "thread": thread, "request": request["request"], "answer": "once"}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
}

#[test]
fn watcher_failure_fails_closed_and_never_delivers_manager_only_window_event() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    fulcrum.set_omit_thread_context(true);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "fail-closed",
                    "steps": [
                        { "kind": "ask", "id": "launch", "title": "Open a window" },
                        {
                            "kind": "mcp_call",
                            "id": "call-fail-closed",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x88",
                                "timeout_ms": 1500
                            },
                            "reply": "RES={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "fail-closed");
    before_first_wait(&mut peer, &tid, || {
        fulcrum.open_window_for_threads("0x88", "private-app", "manager-only", 1, &[]);
        fulcrum.wait_manager_told();
    });

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    assert!(
        text.contains("Window events are not available right now"),
        "expected fail-closed error when scoped thread watcher cannot be established, got: {text}"
    );
    assert!(
        !text.contains("manager-only") && !text.contains("\"matched\":true"),
        "must never deliver manager-only window event on watcher failure: {text}"
    );

    lever.kill_and_wait();
}

#[test]
fn window_opened_before_first_wait_call_in_turn_still_matches() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "open-then-wait",
                    "steps": [
                        { "kind": "ask", "id": "launch", "title": "Open a window" },
                        {
                            "kind": "mcp_call",
                            "id": "call-late-wait",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x55",
                                "timeout_ms": 0
                            },
                            "reply": "EARLY={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "open-then-wait");
    before_first_wait(&mut peer, &tid, || {
        fulcrum.open_window("0x55", "foot", "launched early in turn", 1);
        fulcrum.wait_thread_told(&tid);
        fulcrum.close_window("0x55");
        fulcrum.wait_thread_told(&tid);
    });

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    let res: Value = serde_json::from_str(text.strip_prefix("EARLY=").expect(&text))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text}"));
    assert_eq!(
        res["matched"], true,
        "window opened earlier in the turn before first wait must still match: {res}"
    );
    assert_eq!(res["event"], "window_opened");
    assert_eq!(res["window"]["id"], "0x55");
    assert_eq!(res["window"]["title"], "launched early in turn");

    lever.kill_and_wait();
}

fn child_gate(dir: &Path) -> std::path::PathBuf {
    let go = dir.join("go.fifo");
    rustix::fs::mkfifoat(rustix::fs::CWD, &go, rustix::fs::Mode::from_raw_mode(0o600)).unwrap();
    go
}

fn release_child(go: &Path) {
    let mut fifo = None;
    wait_until("the process to read its FIFO", || {
        use std::os::unix::fs::OpenOptionsExt;
        fifo = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(go)
            .ok();
        fifo.is_some()
    });
    std::io::Write::write_all(&mut fifo.unwrap(), b"go\n").unwrap();
}

#[test]
fn wait_observes_child_reaped_by_its_own_parent_and_respects_command_filter_on_immediate_exit() {
    let dir = TempDir::new();
    let go = child_gate(&dir.0);
    let pid_reaped = dir.0.join("reaped.pid");
    let pid_zombie = dir.0.join("zombie.pid");

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "start-child",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": dir.0.join("parent.pid").to_str().unwrap(),
                            "detach": false,
                            // Parent reaps $c via `wait` so it never orphans to Lever's subreaper.
                            "command": format!(
                                "(read go < '{}'; exit 33) & c=$!; echo $c > '{}'; wait $c",
                                go.display(),
                                pid_reaped.display()
                            )
                        }
                    ]
                },
                {
                    "match": "parent-reaped",
                    "steps": [
                        {
                            "kind": "mcp_call",
                            "id": "call-parent-reaped",
                            "tool": "wait",
                            "pid_from_file": pid_reaped.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 5000
                            },
                            "reply": "REAPED={mcp_result}"
                        }
                    ]
                },
                {
                    "match": "mismatch-immediate",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": pid_zombie.to_str().unwrap(),
                            "detach": false,
                            "command": "exit 5"
                        },
                        { "kind": "pause_ms", "ms": 120 },
                        {
                            "kind": "mcp_call",
                            "id": "call-mismatch",
                            "tool": "wait",
                            "pid_from_file": pid_zombie.to_str().unwrap(),
                            "arguments": {
                                "on": "process_exited",
                                "command": "cargo-does-not-match",
                                "timeout_ms": 80
                            },
                            "reply": "MISMATCH={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);

    let (tid, start) = send(&mut peer, None, "start-child");
    assert_eq!(turn_events(&mut peer, &tid, start).last().unwrap()["event"], "done");
    let expected_pid = read_pid_file(&pid_reaped);
    let (_, turn1) = send(&mut peer, Some(&tid), "parent-reaped");
    wait_for_working_act(&mut peer, &tid, turn1);
    release_child(&go);
    let events1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(events1.last().unwrap()["event"], "done");
    let text1 = text_of(&events1);
    let res1: Value = serde_json::from_str(text1.strip_prefix("REAPED=").expect(&text1))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text1}"));
    assert_eq!(res1["matched"], true);
    assert_eq!(res1["process"]["pid"], expected_pid);
    assert_eq!(res1["process"]["exit_code"], 33);

    let (_, turn2) = send(&mut peer, Some(&tid), "mismatch-immediate");
    let events2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(events2.last().unwrap()["event"], "done");
    let text2 = text_of(&events2);
    let res2: Value = serde_json::from_str(text2.strip_prefix("MISMATCH=").expect(&text2))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text2}"));
    assert_eq!(
        res2["matched"], false,
        "immediate exit with non-matching command filter must not fabricate a match: {res2}"
    );
    assert_eq!(res2["timed_out"], true);

    lever.kill_and_wait();
}

#[test]
fn a_turn_starts_while_the_threads_socket_takes_no_connection() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    fulcrum.set_new_thread_sockets_take_no_connection();

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "no-room",
                    "steps": [{ "kind": "text", "text": "ready" }]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let started = Instant::now();
    let (tid, turn) = send(&mut peer, None, "no-room");
    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "ready");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the turn must not wait on the thread's socket, took {:?}",
        started.elapsed()
    );

    lever.kill_and_wait();
}

#[test]
fn window_wait_reports_baseline_incomplete_when_turn_priming_failed() {
    let dir = TempDir::new();
    let fulcrum = FakeFulcrum::start(&dir.0, Vec::new());
    fulcrum.set_omit_thread_context(true);

    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "late-bind",
                    "steps": [
                        { "kind": "ask", "id": "launch", "title": "Open a window" },
                        {
                            "kind": "mcp_call",
                            "id": "call-late-bind",
                            "tool": "wait",
                            "arguments": {
                                "on": "window_opened",
                                "id": "0x66",
                                "timeout_ms": 120
                            },
                            "reply": "LATE={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, Some(&fulcrum.socket));
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "late-bind");
    before_first_wait(&mut peer, &tid, || {
        fulcrum.open_window("0x66", "foot", "opened-before-late-bind", 1);
        fulcrum.set_omit_thread_context(false);
    });

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    let res: Value = serde_json::from_str(text.strip_prefix("LATE=").expect(&text))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text}"));
    assert_eq!(res["matched"], false);
    assert_eq!(res["timed_out"], true);
    assert_eq!(
        res["baseline_incomplete"], true,
        "timeout after failed pre-turn priming must report baseline_incomplete: {res}"
    );
    assert!(
        res["note"]
            .as_str()
            .unwrap_or("")
            .contains("not active when this turn started"),
        "expected history-gap note on late-bound timeout: {res}"
    );

    lever.kill_and_wait();
}

/// Whether the kernel sends this account its process events: Linux 6.6 and
/// later do, outside a container.
fn kernel_sends_process_events() -> bool {
    let Ok(events) = crowbar_lever::sys::ProcEvents::open() else {
        return false;
    };
    let Ok(mut child) = std::process::Command::new("true").spawn() else {
        return false;
    };
    let pid = child.id();
    let _ = child.wait();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let batch = events.read();
        if batch
            .events
            .iter()
            .any(|ev| matches!(ev, crowbar_lever::sys::ProcEvent::Exit { pid: ended, .. } if *ended == pid))
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn wait_returns_a_process_that_starts_and_ends_between_two_looks_at_the_thread() {
    if !kernel_sends_process_events() {
        eprintln!("skipped: the kernel does not send this account its process events");
        return;
    }
    let dir = TempDir::new();
    let go = child_gate(&dir.0);
    let short_pid = dir.0.join("short.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [
                {
                    "match": "short-lived",
                    "steps": [
                        {
                            "kind": "spawn",
                            "pid_file": dir.0.join("parent.pid").to_str().unwrap(),
                            "detach": false,
                            // FIFO gates launch until `wait` is parked; parent self-reaps so Lever only sees kernel exit events.
                            "command": format!(
                                "read go < '{}'; sh -c 'echo $$ > \"$1\"; exit 7' sh '{}'; sleep 3",
                                go.display(),
                                short_pid.display()
                            )
                        },
                        {
                            "kind": "mcp_call",
                            "id": "call-short",
                            "tool": "wait",
                            "arguments": {
                                "on": "process_exited",
                                "timeout_ms": 1500
                            },
                            "reply": "SHORT={mcp_result}"
                        }
                    ]
                }
            ]
        }),
    );

    let mut lever = start_lever_with_fulcrum(&dir.0, &script, None);
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "short-lived");
    wait_for_working_act(&mut peer, &tid, turn);
    release_child(&go);

    let events = turn_events(&mut peer, &tid, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    let text = text_of(&events);
    let res: Value = serde_json::from_str(text.strip_prefix("SHORT=").expect(&text))
        .unwrap_or_else(|e| panic!("bad json ({e}): {text}"));
    let expected_pid = read_pid_file(&short_pid);
    assert_eq!(res["matched"], true, "{res}");
    assert_eq!(res["process"]["pid"], expected_pid, "{res}");
    assert_eq!(res["process"]["exit_code"], 7, "{res}");

    lever.kill_and_wait();
}

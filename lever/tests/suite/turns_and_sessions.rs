//! Turn streaming, concurrent threads, session recovery, redaction, DB write-failure retry, and README contract.

mod streaming;

use crate::common;

use common::*;
use crowbar_ipc::frames::DEFAULT_MAX_FRAME;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn thread_streams_answer_and_acts_and_persists_across_restart() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "turns": [{
                "steps": [
                    { "kind": "text", "text": "Checking " },
                    { "kind": "act", "id": "acp-call-1", "tool_kind": "execute", "title": "Run ls", "status": "in_progress" },
                    { "kind": "act_update", "id": "acp-call-1", "status": "completed", "content": "Cargo.toml\nsrc" },
                    { "kind": "text", "text": "done." },
                    { "kind": "title", "title": "Inspect workspace" }
                ]
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);

    let mut peer = handshake(&lever.person);
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    let status = read_frame(&mut peer).unwrap();
    assert_eq!(status["reply"], "status");
    assert_eq!(status["harness_started"], false);
    assert_eq!(status["harnesses"][0]["name"], "Stub");

    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "List the files", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    assert_eq!(sent["reply"], "sent");
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    assert_eq!(sent["turn"], 1);

    let mut events = Vec::new();
    loop {
        let ev = read_frame(&mut peer).unwrap();
        let is_done = ev["event"] == "done";
        events.push(ev);
        if is_done {
            break;
        }
    }
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "message" && e["text"] == "List the files")
    );
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "act" && e["title"] == "Run ls" && e["state"] == "done")
    );
    let combined: String = events
        .iter()
        .filter(|e| e["event"] == "text")
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(combined, "Checking \n\ndone.");

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], true);

    write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
    let listed = read_frame(&mut peer).unwrap();
    assert_eq!(listed["reply"], "list");
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1);
    assert_eq!(listed["threads"][0]["thread"], thread_id);
    assert_eq!(listed["threads"][0]["title"], "Inspect workspace");
    assert_eq!(listed["threads"][0]["state"], "done");
    assert_eq!(listed["threads"][0]["working"], false);

    drop(peer);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let mut restarted = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&restarted.person);
    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    assert_eq!(resumed["reply"], "resumed");
    assert_eq!(resumed["thread"], thread_id);
    assert_eq!(resumed["title"], "Inspect workspace");
    let turn = &resumed["turns"][0];
    assert_eq!(turn["message"], "List the files");
    assert_eq!(turn["answer"], "Checking \n\ndone.");
    assert_eq!(turn["state"], "done");
    assert_eq!(turn["acts"][0]["title"], "Run ls");
    assert_eq!(turn["acts"][0]["state"], "done");
    assert_eq!(turn["acts"][0]["detail"], "Cargo.toml\nsrc");

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], false);

    restarted.signal(libc::SIGTERM);
    assert_eq!(restarted.wait().code(), Some(0));
}

#[test]
fn unknown_update_is_kept_as_json_and_shown_plainly_and_post_turn_updates_are_recorded() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    let during_unknown = json!({
        "sessionUpdate": "vendor_metric",
        "summary": "Index cache warmed",
        "count": 42
    });
    let after_unknown = json!({
        "sessionUpdate": "post_turn_audit",
        "summary": "Background check finished"
    });
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "turns": [{
                "steps": [
                    { "kind": "act", "id": "acp-late-call", "tool_kind": "read", "title": "Read file", "status": "in_progress" },
                    { "kind": "unknown", "update": during_unknown },
                    { "kind": "text", "text": "Primary answer." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 30 },
                    { "kind": "unknown", "update": after_unknown },
                    { "kind": "act_update", "id": "acp-late-call", "status": "completed", "content": "finished after turn" }
                ]
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "Check cache", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    let thread_id = sent["thread"].as_str().unwrap().to_string();

    let mut saw_during_note = false;
    let mut saw_done = false;
    let mut saw_after_note = false;
    let mut saw_after_act = false;
    while !(saw_done && saw_after_note && saw_after_act) {
        let ev = read_frame(&mut peer).unwrap();
        if ev["event"] == "note" && ev["text"] == "Index cache warmed" {
            saw_during_note = true;
        } else if ev["event"] == "done" {
            saw_done = true;
        } else if ev["event"] == "note" && ev["text"] == "Background check finished" {
            assert!(saw_done, "post-turn note arrived before done");
            saw_after_note = true;
        } else if ev["event"] == "act" && ev["detail"] == "finished after turn" && ev["state"] == "done" {
            assert!(saw_done, "post-turn act update arrived before done");
            saw_after_act = true;
        }
    }
    assert!(saw_during_note);

    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    let turn = &resumed["turns"][0];
    assert_eq!(turn["notes"].as_array().unwrap().len(), 2);
    assert_eq!(turn["notes"][0]["text"], "Index cache warmed");
    assert_eq!(turn["notes"][1]["text"], "Background check finished");
    assert_eq!(turn["acts"][0]["state"], "done");
    assert_eq!(turn["acts"][0]["detail"], "finished after turn");

    let conn = rusqlite::Connection::open(lever.database()).unwrap();
    let mut stmt = conn
        .prepare("SELECT raw_json, plain_text, after_turn FROM notes WHERE thread_id = ?1 ORDER BY seq ASC")
        .unwrap();
    let rows: Vec<(String, String, i64)> = stmt
        .query_map([&thread_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(serde_json::from_str::<Value>(&rows[0].0).unwrap(), during_unknown);
    assert_eq!(rows[0].1, "Index cache warmed");
    assert_eq!(rows[0].2, 0);
    assert_eq!(serde_json::from_str::<Value>(&rows[1].0).unwrap(), after_unknown);
    assert_eq!(rows[1].1, "Background check finished");
    assert_eq!(rows[1].2, 1);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn two_threads_work_concurrently_on_two_harnesses_and_stop_cancels_the_turn() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    let rpc_log = dir.0.join("rpc.jsonl");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "turns": [
                {
                    "match": "slow task",
                    "steps": [{ "kind": "text", "text": "Working slowly..." }],
                    "stall": true
                },
                {
                    "match": "fast task",
                    "steps": [{ "kind": "text", "text": "Fast result." }]
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, Some(&rpc_log), None);
    let mut peer_a = handshake(&lever.person);
    let mut peer_b = handshake(&lever.person);

    write_frame(
        &mut peer_a,
        &json!({ "op": "send", "text": "Run slow task", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent_a = read_frame(&mut peer_a).unwrap();
    let thread_a = sent_a["thread"].as_str().unwrap().to_string();
    loop {
        let ev = read_frame(&mut peer_a).unwrap();
        if ev["event"] == "text" && ev["text"] == "Working slowly..." {
            break;
        }
    }

    write_frame(
        &mut peer_b,
        &json!({ "op": "send", "text": "Run fast task", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent_b = read_frame(&mut peer_b).unwrap();
    let thread_b = sent_b["thread"].as_str().unwrap().to_string();
    assert_ne!(thread_a, thread_b);

    let mut b_text = String::new();
    loop {
        let ev = read_frame(&mut peer_b).unwrap();
        if ev["event"] == "text" {
            b_text.push_str(ev["text"].as_str().unwrap());
        }
        if ev["event"] == "done" {
            break;
        }
    }
    assert_eq!(b_text, "Fast result.");

    write_frame(&mut peer_b, &json!({ "op": "list" })).unwrap();
    let listed = read_frame(&mut peer_b).unwrap();
    let threads = listed["threads"].as_array().unwrap();
    let row_a = threads.iter().find(|t| t["thread"] == thread_a).unwrap();
    let row_b = threads.iter().find(|t| t["thread"] == thread_b).unwrap();
    assert_eq!(row_a["working"], true);
    assert_eq!(row_b["working"], false);

    write_frame(&mut peer_a, &json!({ "op": "stop", "thread": thread_a, "turn": 1 })).unwrap();
    let mut saw_ok = false;
    let mut saw_stopped = false;
    while !(saw_ok && saw_stopped) {
        let frame = read_frame(&mut peer_a).unwrap();
        if frame["reply"] == "ok" {
            saw_ok = true;
        } else if frame["event"] == "stopped" && frame["thread"] == thread_a {
            saw_stopped = true;
        }
    }

    let rpc_lines: Vec<Value> = std::fs::read_to_string(&rpc_log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        rpc_lines.iter().filter(|m| m["method"] == "initialize").count(),
        2,
        "each thread must run on a harness process of its own"
    );
    assert_eq!(rpc_lines.iter().filter(|m| m["method"] == "session/new").count(), 2);
    assert_eq!(rpc_lines.iter().filter(|m| m["method"] == "session/prompt").count(), 2);
    assert_eq!(
        rpc_lines.iter().filter(|m| m["method"] == "session/cancel").count(),
        1,
        "stop must send session/cancel to the harness"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn no_harness_id_or_message_type_appears_on_levers_sockets() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    let forbidden = [
        "acp-secret-session-",
        "acp-secret-tool-99",
        "session/update",
        "session/new",
        "session/prompt",
        "session/cancel",
        "sessionUpdate",
        "sessionId",
        "toolCallId",
        "agent_message_chunk",
        "tool_call",
        "tool_call_update",
        "stopReason",
        "end_turn",
        "in_progress",
        "vendor_secret_tag",
        "acp-secret-tool-99-zzz",
        "-zzz",
    ];
    // Non-hex suffix prevents false matches against Lever's dash-hex generated IDs.
    for bad in &forbidden {
        if let Some(rest) = bad.strip_prefix('-') {
            assert!(
                !rest.chars().all(|c| c.is_ascii_hexdigit()),
                "{bad:?} could be part of one of Lever's own IDs"
            );
        }
    }
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "session_prefix": "acp-secret-session-",
            "turns": [
                {
                    "steps": [
                        { "kind": "act", "id": "acp-secret-tool-99", "tool_kind": "execute", "title": "Run check", "status": "in_progress" },
                        { "kind": "act_update", "id": "acp-secret-tool-99", "status": "completed", "content": "ok" },
                        { "kind": "act", "id": "acp-secret-tool-100", "tool_kind": "other", "title": "Probe", "status": "completed",
                          "raw_output": { "sessionId": "acp-secret-session-1", "toolCallId": "acp-secret-tool-100", "exit": 0 } },
                        { "kind": "unknown", "update": { "sessionUpdate": "vendor_secret_tag", "summary": "Plain note" } },
                        { "kind": "unknown", "update": { "sessionUpdate": "vendor_secret_tag", "toolCallId": "acp-secret-tool-99-zzz",
                          "message": "Waiting on acp-secret-tool-99-zzz" } },
                        { "kind": "text", "text": "All good." }
                    ]
                },
                {
                    "error": { "code": -32000, "message": "failed for acp-secret-session-1 and acp-secret-tool-99" }
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let mut seen_frames: Vec<String> = Vec::new();
    let mut record = |frame: Value| -> Value {
        seen_frames.push(frame.to_string());
        frame
    };

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    record(read_frame(&mut peer).unwrap());

    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "First", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = record(read_frame(&mut peer).unwrap());
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    loop {
        let ev = record(read_frame(&mut peer).unwrap());
        if ev["event"] == "done" {
            break;
        }
    }

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Second" }),
    )
    .unwrap();
    record(read_frame(&mut peer).unwrap());
    loop {
        let ev = record(read_frame(&mut peer).unwrap());
        if ev["event"] == "failed" {
            break;
        }
    }

    write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
    record(read_frame(&mut peer).unwrap());

    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    record(read_frame(&mut peer).unwrap());

    assert!(!seen_frames.is_empty());
    assert!(
        seen_frames
            .iter()
            .any(|frame| frame.contains("\"text\":\"Waiting on [redacted]\"")),
        "{seen_frames:?}"
    );
    for frame in &seen_frames {
        for bad in &forbidden {
            assert!(
                !frame.contains(bad),
                "harness token {bad:?} leaked into Lever socket frame: {frame}"
            );
        }
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn harness_starts_on_demand_stops_when_idle_and_restarts_for_next_turn() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    let rpc_log = dir.0.join("rpc.jsonl");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "load_replay": [
                { "kind": "text", "text": "REPLAYED ANSWER" },
                { "kind": "act", "id": "acp-replayed-call", "title": "Replayed act", "status": "completed" },
                { "kind": "unknown", "update": { "sessionUpdate": "replayed_note", "summary": "Replayed note" } }
            ],
            "turns": [
                { "steps": [{ "kind": "text", "text": "First turn." }] },
                { "steps": [{ "kind": "text", "text": "Second turn." }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, Some(&rpc_log), Some(200));
    let mut peer = handshake(&lever.person);

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], false);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "SUPER_SECRET_PERSON_TEXT", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    while read_frame(&mut peer).unwrap()["event"] != "done" {}

    wait_until("the idle harness to stop", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Again" }),
    )
    .unwrap();
    let sent2 = read_frame(&mut peer).unwrap();
    assert_eq!(sent2["turn"], 2);
    while read_frame(&mut peer).unwrap()["event"] != "done" {}

    let rpc_text = std::fs::read_to_string(&rpc_log).unwrap();
    assert_eq!(
        rpc_text.matches("\"method\":\"initialize\"").count(),
        2,
        "harness must have started twice: {rpc_text}"
    );
    assert!(
        rpc_text.contains("\"method\":\"session/load\""),
        "resuming on a restarted harness should call session/load: {rpc_text}"
    );

    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    for turn in resumed["turns"].as_array().unwrap() {
        assert_eq!(turn["answer"], "First turn.", "{resumed}");
        assert_eq!(turn["acts"], json!([]), "{resumed}");
        assert_eq!(turn["notes"], json!([]), "{resumed}");
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let log = lever.log_text();
    assert!(log.contains("after idle timeout"), "expected idle stop in log: {log}");
    assert!(
        !log.contains("SUPER_SECRET_PERSON_TEXT"),
        "person text leaked to log: {log}"
    );
}

#[test]
fn stale_recorded_turn_is_interrupted_and_broadcast_on_idle_stop() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    let rpc_log = dir.0.join("rpc.jsonl");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "load_replay": [
                { "kind": "text", "text": "REPLAYED ANSWER" },
                { "kind": "act", "id": "acp-replayed-call", "title": "Replayed act", "status": "completed" },
                { "kind": "unknown", "update": { "sessionUpdate": "replayed_note", "summary": "Replayed note" } }
            ],
            "turns": [
                { "steps": [{ "kind": "text", "text": "First turn." }] },
                { "steps": [{ "kind": "text", "text": "Second turn." }] }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, Some(&rpc_log), Some(2000));
    let mut peer = handshake(&lever.person);

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], false);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "SUPER_SECRET_PERSON_TEXT", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    while read_frame(&mut peer).unwrap()["event"] != "done" {}

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "UPDATE turns SET state = 'working', ended_at = NULL WHERE thread_id = ?1 AND turn_number = 1",
        [&thread_id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO subagents (id, harness_instance, thread_id, turn_number, harness_session_id, title, state, created_at, seq) \
         VALUES ('stale-subagent', 'opencode', ?1, 1, 'stale-session', 'Stale helper', 'working', 1, 1)",
        [&thread_id],
    )
    .unwrap();
    drop(db);

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], true);

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_interrupted = false;
    let mut saw_subagent_interrupted = false;
    let saw_harness_stopped = 'poll: loop {
        write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
        loop {
            let frame = read_frame(&mut peer).unwrap();
            if frame["event"] == "interrupted" && frame["thread"] == thread_id && frame["turn"] == 1 {
                saw_interrupted = true;
            }
            if frame["event"] == "subagent"
                && frame["thread"] == thread_id
                && frame["state"] == "interrupted"
                && frame["subagent"] == "stale-subagent"
                && frame["title"] == "Stale helper"
            {
                saw_subagent_interrupted = true;
            }
            if frame.get("harness_started").is_some() {
                if frame["harness_started"] == false {
                    break 'poll true;
                }
                break;
            }
        }
        assert!(Instant::now() < deadline, "harness did not stop after idle timeout");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert!(saw_harness_stopped, "idle recovery must stop the harness");
    assert!(saw_interrupted, "idle recovery must broadcast the interrupted turn");
    assert!(
        saw_subagent_interrupted,
        "idle recovery must broadcast interrupted subagents"
    );

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Again" }),
    )
    .unwrap();
    let sent2 = loop {
        let frame = read_frame(&mut peer).unwrap();
        if frame["reply"] == "sent" {
            break frame;
        }
    };
    assert_eq!(sent2["turn"], 2, "{sent2}");
    while read_frame(&mut peer).unwrap()["event"] != "done" {}

    let rpc_text = std::fs::read_to_string(&rpc_log).unwrap();
    assert_eq!(
        rpc_text.matches("\"method\":\"initialize\"").count(),
        2,
        "harness must have started twice: {rpc_text}"
    );
    assert!(
        rpc_text.contains("\"method\":\"session/load\""),
        "resuming on a restarted harness should call session/load: {rpc_text}"
    );

    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    assert_eq!(resumed["turns"][0]["state"], "interrupted", "{resumed}");
    let stale_subagent = resumed["turns"][0]["subagents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|subagent| subagent["subagent"] == "stale-subagent")
        .unwrap_or_else(|| panic!("stale subagent remains in the resumed record: {resumed}"));
    assert_eq!(stale_subagent["state"], "interrupted", "{resumed}");
    for turn in resumed["turns"].as_array().unwrap() {
        assert_eq!(turn["answer"], "First turn.", "{resumed}");
        assert_eq!(turn["acts"], json!([]), "{resumed}");
        assert_eq!(turn["notes"], json!([]), "{resumed}");
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let log = lever.log_text();
    assert!(log.contains("after idle timeout"), "expected idle stop in log: {log}");
    assert!(
        !log.contains("SUPER_SECRET_PERSON_TEXT"),
        "person text leaked to log: {log}"
    );
}

#[test]
fn stale_recorded_turn_is_interrupted_when_harness_settings_stop_an_idle_slot() {
    let dir = TempDir::new();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "turns": [{ "steps": [{ "kind": "text", "text": "First turn." }] }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, Some(5000));
    let mut peer = handshake(&lever.person);
    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "First", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    while read_frame(&mut peer).unwrap()["event"] != "done" {}
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert!(
        read_until(&mut peer, |frame| frame.get("harness_started").is_some())["harness_started"]
            .as_bool()
            .unwrap()
    );

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute(
        "UPDATE turns SET state = 'working', ended_at = NULL WHERE thread_id = ?1 AND turn_number = 1",
        [&thread_id],
    )
    .unwrap();
    drop(db);

    write_frame(&mut peer, &json!({ "op": "instances" })).unwrap();
    let instances = read_until(&mut peer, |frame| frame["reply"] == "instances");
    let mut instance = instances["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|instance| instance["id"] == "opencode")
        .unwrap()
        .clone();
    instance["config_dir"] = json!(dir.0.join("changed-config"));
    write_frame(&mut peer, &json!({ "op": "update-instance", "instance": instance })).unwrap();
    let update = read_frame(&mut peer).unwrap();
    assert_eq!(update["reply"], "instance", "{update}");
    let interrupted = read_frame(&mut peer).unwrap();
    assert_eq!(interrupted["event"], "interrupted", "{interrupted}");
    assert_eq!(interrupted["thread"], thread_id, "{interrupted}");
    assert_eq!(interrupted["turn"], 1, "{interrupted}");

    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_until(&mut peer, |frame| frame["reply"] == "resumed");
    assert_eq!(resumed["turns"][0]["state"], "interrupted", "{resumed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn harness_crash_and_lever_kill_record_interrupted_turns() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "turns": [
                {
                    "match": "crash now",
                    "steps": [{ "kind": "text", "text": "Half" }],
                    "crash": true
                },
                {
                    "match": "stall for kill",
                    "steps": [{ "kind": "text", "text": "Waiting" }],
                    "stall": true
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "Please crash now", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    loop {
        let ev = read_frame(&mut peer).unwrap();
        if ev["event"] == "interrupted" && ev["thread"] == thread_id && ev["turn"] == 1 {
            break;
        }
    }
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], false);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Please stall for kill" }),
    )
    .unwrap();
    let sent2 = read_frame(&mut peer).unwrap();
    assert_eq!(sent2["turn"], 2);
    loop {
        let ev = read_frame(&mut peer).unwrap();
        if ev["event"] == "text" && ev["text"] == "Waiting" {
            break;
        }
    }
    drop(peer);
    lever.kill_and_wait();

    let mut restarted = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&restarted.person);
    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    assert_eq!(resumed["turns"][0]["state"], "interrupted");
    assert_eq!(resumed["turns"][1]["state"], "interrupted");
    assert_eq!(resumed["working"], false);

    restarted.signal(libc::SIGTERM);
    assert_eq!(restarted.wait().code(), Some(0));
}

#[test]
fn a_peer_that_stops_reading_is_told_why_lever_closed_it_and_the_turn_goes_on() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [
            { "match": "Begin", "steps": [{ "kind": "text", "text": "Begun." }] },
            long_answer_turn("Write a lot")
        ] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Begin");
    turn_events(&mut peer, &thread, turn);

    let frames = watch_without_reading(&lever.person, &mut peer, &thread, "Write a lot");

    assert_eq!(
        frames.last().unwrap(),
        &json!({ "event": "closed", "why": "fell-behind", "threads": [thread] })
    );
    let text_read: usize = frames
        .iter()
        .filter(|frame| frame["event"] == "text")
        .filter_map(|frame| frame["text"].as_str())
        .map(str::len)
        .sum();
    assert!(
        text_read < 8 * 1024 * 1024,
        "the watcher was closed before the answer's end"
    );
    let log = lever.log_text();
    assert!(log.contains("left more than 4 MiB of events unread"), "{log}");

    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][1]["answer"].as_str().map(str::len), Some(64 * 1024));
    assert_eq!(
        record["turns"][1]["cut"],
        json!([{ "text": "answer", "bytes": 8 * 1024 * 1024 }])
    );
    let answer = read_whole_text(&mut peer, &thread, 2, &json!({ "text": "answer" }));
    assert_eq!(answer.len(), 8 * 1024 * 1024);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

/// Extracts every fenced ```json block from `lever/README.md`.
fn readme_json_blocks() -> Vec<Value> {
    let readme =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md")).expect("read lever/README.md");
    let mut blocks = Vec::new();
    let mut in_json = false;
    let mut buf = String::new();
    for line in readme.lines() {
        let trimmed = line.trim();
        if !in_json && trimmed == "```json" {
            in_json = true;
            buf.clear();
        } else if in_json && trimmed == "```" {
            in_json = false;
            blocks.push(
                serde_json::from_str::<Value>(&buf)
                    .unwrap_or_else(|e| panic!("invalid JSON block in lever/README.md: {e}\n{buf}")),
            );
        } else if in_json {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    blocks
}

fn compare_documented_versions(blocks: &[Value], mut endings: Value) {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    std::fs::create_dir(&book).unwrap();
    std::fs::write(book.join("chapter.txt"), "A crossing").unwrap();
    let (_lever, mut peer, parent) = crate::codex::delegate_parent_in(&dir.0, Vec::new(), &book);
    let opened = ask_lever(&mut peer, json!({"op":"open-project","path":book}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    wait_until("the parent's project", || {
        let list = ask_lever(&mut peer, json!({"op":"list"}));
        list["threads"][0]["project"] == opened["project"]
    });
    let models = ask_lever(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    assert_eq!(models["reply"], "models", "{models}");
    endings["thread"] = json!(parent);
    endings["turn"] = json!(1);
    for task in endings["assignments"].as_array_mut().unwrap() {
        task["instance"] = json!("fixture");
        task["model"] = json!("fixture");
    }
    let receipt = ask_lever(&mut peer, endings);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    let mut requests = blocks.iter().filter(|block| block["op"] == "versions").cloned();
    let mut inspect = requests.next().unwrap();
    let mut choose = requests.next().unwrap();
    assert!(requests.next().is_none());
    for request in [&mut inspect, &mut choose] {
        request["thread"] = json!(parent);
        request["group"] = receipt["group"].clone();
    }
    let assigned = receipt["tasks"].as_array().unwrap();
    assert_eq!(assigned.len(), 2, "{receipt}");
    wait_until("two finished versions", || {
        let history = ask_lever(&mut peer, json!({"op":"tasks","thread":parent}));
        assert_eq!(history["reply"], "tasks", "{history}");
        let tasks = history["tasks"].as_array().unwrap();
        assigned.iter().all(|member| {
            tasks
                .iter()
                .any(|task| task["id"] == member["task"] && task["state"] == "done")
        })
    });
    let page = ask_lever(&mut peer, inspect);
    assert_eq!(page["reply"], "versions", "{page}");
    let rows = page["versions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{page}");
    for row in rows {
        assert_eq!(row["latest"]["outcome"], "done", "{row}");
        assert!(row.get("blocked").is_none(), "{row}");
    }
    choose["review"] = page["review"].clone();
    for (i, task) in choose["selected"].as_array_mut().unwrap().iter_mut().enumerate() {
        *task = receipt["tasks"][i]["task"].clone();
    }
    let saved = ask_lever(&mut peer, choose);
    assert_eq!(saved["reply"], "versions", "{saved}");
    for i in 0..2 {
        assert_eq!(
            saved["versions"][i]["alternative"]["chosen"]["revision"],
            page["versions"][i]["revision"]
        );
    }
}

#[test]
fn lever_speaks_every_message_documented_in_readme() {
    use std::collections::BTreeSet;

    let blocks = readme_json_blocks();
    let doc_ops: BTreeSet<String> = blocks
        .iter()
        .filter_map(|v| v.get("op").and_then(Value::as_str).map(str::to_string))
        .collect();
    let doc_replies: BTreeSet<String> = blocks
        .iter()
        .filter_map(|v| v.get("reply").and_then(Value::as_str).map(str::to_string))
        .collect();
    let doc_events: BTreeSet<String> = blocks
        .iter()
        .filter_map(|v| v.get("event").and_then(Value::as_str).map(str::to_string))
        .collect();

    assert!(
        blocks.contains(&json!({ "version": 1 })),
        "README must document version 1"
    );
    assert_eq!(
        doc_ops,
        BTreeSet::from(
            [
                "add-provider",
                "agent-home",
                "answer",
                "answer-closing",
                "archive",
                "cancel-project-copy",
                "cancel-project-script",
                "check-work-folder",
                "run-project-script",
                "choose-fork-copy",
                "create-project-copy",
                "fork-thread",
                "guidance",
                "delete",
                "commands",
                "efforts",
                "launch-thread",
                "list",
                "list-projects",
                "update-project",
                "projects",
                "project-goals",
                "change-goal",
                "project-notes",
                "keep-note",
                "forget-note",
                "make-project",
                "models",
                "move-to-project",
                "decisions",
                "inspect-activity",
                "open-decision",
                "open-goal-source",
                "open-history",
                "promote",
                "project-capability-status",
                "project-copies",
                "read-changes",
                "preview-recovery-point",
                "restore-recovery-point",
                "read-text",
                "read-turns",
                "recover-project-folder",
                "recover-tasks",
                "delegate",
                "delegate-targets",
                "resolve-draft",
                "resume",
                "tasks",
                "search-history",
                "send",
                "set-capabilities",
                "set-default-mode",
                "set-effort",
                "set-switch",
                "set-free-models",
                "set-mode",
                "set-model",
                "set-project-capabilities",
                "set-project-start",
                "status",
                "stop",
                "stop-command",
                "pause-group",
                "resume-group",
                "stop-group",
                "stop-subagent",
                "steer-subagent",
                "unqueue",
                "versions",
                "watch",
                "waits",
                "end-wait",
                "notified",
            ]
            .map(str::to_string)
        )
    );
    assert_eq!(
        doc_replies,
        BTreeSet::from(
            [
                "activity",
                "activity-report",
                "agent-home",
                "changes",
                "recovery-preview",
                "recovered-files",
                "closing",
                "commands",
                "default-mode",
                "archived",
                "deleted",
                "decisions",
                "decision-source",
                "draft-resolved",
                "effort-set",
                "efforts",
                "error",
                "free-models",
                "forked",
                "fork-folder",
                "guidance",
                "history-results",
                "history-source",
                "list",
                "mode-set",
                "model-set",
                "models",
                "ok",
                "project-copy",
                "work-folder",
                "project-copies",
                "project-list",
                "project-script",
                "project-updated",
                "projects",
                "project-goals",
                "goal-changed",
                "project-notes",
                "note-kept",
                "note-changed",
                "note-forgotten",
                "project-made",
                "project-saved",
                "queued",
                "delegated",
                "delegate-targets",
                "resumed",
                "tasks",
                "thread-launched",
                "sent",
                "status",
                "switches-set",
                "text",
                "turns",
                "waits",
            ]
            .map(str::to_string)
        )
    );
    assert_eq!(
        doc_events,
        BTreeSet::from(
            [
                "archived",
                "closed",
                "deleted",
                "threads",
                "thread-changes",
                "act",
                "act-output",
                "activity",
                "commands",
                "compaction",
                "done",
                "failed",
                "files-edited",
                "free-models",
                "instances",
                "interrupted",
                "message",
                "turn-changes",
                "models",
                "note",
                "note-gone",
                "goals-changed",
                "notes-changed",
                "prompt-suggestion",
                "project-script",
                "queued",
                "request",
                "steered",
                "stopped",
                "subagent",
                "subagent-act",
                "subagent-text",
                "task",
                "text",
                "thought",
                "thread-updated",
                "video",
                "wait"
            ]
            .map(str::to_string)
        )
    );

    let dir = TempDir::new();
    std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "models": [
                { "id": "stub/stub-1", "name": "Stub One", "efforts": ["low", "high"] },
                { "id": "stub/stub-2", "name": "Stub Two" }
            ],
            "default_model": "stub/stub-1",
            "modes": true,
            "steering": true,
            "steer_refused_for": "Then run the tests",
            "commands": [{ "name": "review", "description": "review changes", "hint": "commit, branch, or pr" }],
            "turns": [
                long_answer_turn("Write a lot"),
                {
                    "match": "Wait later",
                    "steps": [
                        { "kind": "mcp_call", "id": "cw", "tool": "set_wait",
                          "arguments": { "on": "time", "in_minutes": 600, "note": "Check the build log." }, "reply": "Set." }
                    ]
                },
                {
                    "match": "Ask",
                    "steps": [
                        { "kind": "ask", "id": "c9", "title": "echo hi", "raw_input": { "command": "echo hi" } },
                        { "kind": "text", "text": "Asked." }
                    ]
                },
                {
                    "match": "Correct the ending",
                    "steps": [
                        { "kind": "act", "id": "c3", "tool_kind": "edit", "title": "Edit ending.md", "status": "completed",
                          "raw_input": { "path": "ending.md" } },
                        { "kind": "text", "text": "Corrected." }
                    ]
                },
                {
                    "steps": [
                        { "kind": "act", "id": "c1", "tool_kind": "execute", "title": "Run ls", "status": "completed", "content": "Cargo.toml" },
                        { "kind": "subagent_start", "id": "ses_readme_sub", "title": "Check workspace", "prompt": "Inspect files" },
                        { "kind": "subagent_act", "subagent": "ses_readme_sub", "id": "c2", "tool_kind": "read", "title": "Read README.md", "status": "completed" },
                        { "kind": "subagent_text", "subagent": "ses_readme_sub", "text": "Found two files." },
                        { "kind": "subagent_end", "subagent": "ses_readme_sub", "status": "completed" },
                        { "kind": "unknown", "update": { "sessionUpdate": "extra", "summary": "Cache warm" } },
                        { "kind": "title", "title": "Inspect workspace" },
                        { "kind": "text", "text": "Here are the files.\n\n![Demo](/nonexistent/demo.mp4)" },
                        { "kind": "unknown", "update": {
                            "sessionUpdate": "prompt_suggestions_update",
                            "suggestions": [{ "prompt": [{ "type": "text", "text": "Run the tests" }] }]
                        } }
                    ]
                },
                { "steps": [{ "kind": "text", "text": "Wait" }], "stall": true },
                { "error": { "code": -32000, "message": "boom" } },
                { "steps": [{ "kind": "text", "text": "Crash" }], "crash": true }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let fulcrum = common::fake_fulcrum::FakeFulcrum::start(&dir.0, Vec::new());
    fulcrum.refuse_thread_sockets("unused");
    let stub = Stub::new(&script).lever_args(&["--fulcrum-wayland-socket", fulcrum.socket.to_str().unwrap()]);
    crowbar_lever::settings::write_settings_file(&dir.0.join("lever-settings.json"), &Default::default()).unwrap();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.surface);
    let mut seen_replies: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    let mut seen_events: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    let record = |v: Value,
                  replies: &mut std::collections::BTreeMap<String, Value>,
                  events: &mut std::collections::BTreeMap<String, Value>|
     -> Value {
        if let Some(r) = v.get("reply").and_then(Value::as_str) {
            replies.entry(r.to_string()).or_insert_with(|| v.clone());
        }
        if let Some(e) = v.get("event").and_then(Value::as_str) {
            let as_documented = match e {
                "thread-updated" => v.get("title").is_some(),
                "commands" => v.get("thread").is_some(),
                "compaction" => v.get("ended").is_some(),
                _ => true,
            };
            if as_documented {
                events.entry(e.to_string()).or_insert_with(|| v.clone());
            }
        }
        v
    };

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(&mut peer, &json!({ "op": "unsupported-op" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(&mut peer, &json!({ "op": "set-free-models", "enabled": true })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(&mut peer, &json!({ "op": "models" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    // Poll `commands` until known so a delayed `commands` event does not fire after `watch`.
    write_frame(&mut peer, &json!({ "op": "efforts", "model": "stub/stub-1" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    wait_until("the harness to name its commands", || {
        write_frame(&mut peer, &json!({ "op": "commands" })).unwrap();
        read_frame(&mut peer).unwrap()["known"] == true
    });
    write_frame(&mut peer, &json!({ "op": "commands" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(&mut peer, &json!({ "op": "watch" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(&mut peer, &json!({ "op": "set-free-models", "enabled": false })).unwrap();
    while !seen_events.contains_key("free-models") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(&mut peer, &json!({ "op": "models", "refresh": true })).unwrap();
    while !seen_events.contains_key("models") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }

    let lookup = blocks.iter().find(|block| block["op"] == "resolve-draft").unwrap();
    write_frame(
        &mut peer,
        &json!({
            "op": "send", "thread": null, "text": "List the files", "cwd": dir.0.to_str().unwrap(),
            "draft_key": lookup["key"]
        }),
    )
    .unwrap();
    let sent = loop {
        let frame = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if frame["reply"] == "sent" {
            break frame;
        }
    };
    let thread_id = sent["thread"].as_str().unwrap().to_string();
    loop {
        let ev = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if ev["event"] == "done" {
            break;
        }
    }

    let mut reconnected = handshake(&lever.surface);
    write_frame(&mut reconnected, lookup).unwrap();
    let receipt = record(
        read_frame(&mut reconnected).unwrap(),
        &mut seen_replies,
        &mut seen_events,
    );
    assert_eq!(receipt["reply"], "draft-resolved");
    assert_eq!(receipt["key"], lookup["key"]);
    assert_eq!(receipt["thread"], thread_id);
    for op in ["stop-command", "stop-subagent", "steer-subagent"] {
        let mut request = blocks.iter().find(|b| b["op"] == op).unwrap().clone();
        request["thread"] = json!(thread_id);
        let stale = ask_lever(&mut reconnected, request);
        assert_eq!(stale["code"], "refused", "{stale}");
    }
    drop(reconnected);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "mode": "ask-first", "text": "Ask first" }),
    )
    .unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    let request_id = loop {
        let ev = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if ev["event"] == "request" {
            break ev["request"].as_str().unwrap().to_string();
        }
    };
    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": thread_id, "request": request_id, "answer": "once" }),
    )
    .unwrap();
    loop {
        let ev = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if ev["event"] == "done" {
            break;
        }
    }

    write_frame(
        &mut peer,
        &json!({ "op": "set-effort", "thread": thread_id, "effort": "high" }),
    )
    .unwrap();
    while !seen_replies.contains_key("effort-set") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    record(crate::switches::turned_on(), &mut seen_replies, &mut seen_events);
    write_frame(
        &mut peer,
        &json!({ "op": "set-model", "thread": thread_id, "model": "stub/stub-2" }),
    )
    .unwrap();
    while !seen_replies.contains_key("model-set") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(
        &mut peer,
        &json!({ "op": "set-mode", "thread": thread_id, "mode": "full-access" }),
    )
    .unwrap();
    while !seen_replies.contains_key("mode-set") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(&mut peer, &json!({ "op": "set-default-mode", "mode": "ask-first" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
    while !seen_replies.contains_key("list") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    while !seen_replies.contains_key("resumed") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(&mut peer, &json!({"op":"tasks","thread":thread_id})).unwrap();
    while !seen_replies.contains_key("tasks") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    let delegation = |expected: Value, delegation: Value| {
        let request = json!({"op":"set-delegation","expected":expected,"delegation":delegation});
        let set = ask_lever(&mut handshake(&lever.person), request);
        assert_eq!(set["reply"], "ok", "{set}");
    };
    delegation(json!({}), json!({"disabled":["opencode"]}));
    let unavailable = ask_lever(&mut peer, json!({"op":"delegate-targets","thread":thread_id}));
    assert_eq!(unavailable["reply"], "delegate-targets");
    assert_eq!(unavailable["targets"][0]["status"], "delegation-off", "{unavailable}");
    assert!(unavailable.get("capacity").is_none());
    delegation(json!({"disabled":["opencode"]}), json!({}));
    write_frame(
        &mut peer,
        &json!({ "op": "read-turns", "thread": thread_id, "before": 2 }),
    )
    .unwrap();
    while !seen_replies.contains_key("turns") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(
        &mut peer,
        &json!({ "op": "read-text", "thread": thread_id, "turn": 1, "text": "answer", "offset": 0 }),
    )
    .unwrap();
    while !seen_replies.contains_key("text") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }

    write_frame(&mut peer, &json!({ "op": "waits", "watch": true })).unwrap();
    while !seen_replies.contains_key("waits") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Wait later" }),
    )
    .unwrap();
    while !seen_events.contains_key("wait") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    loop {
        let ev = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if ev["event"] == "done" && ev["thread"] == thread_id {
            break;
        }
    }
    let wait_id = seen_events["wait"]["wait"]["wait"].clone();
    write_frame(&mut peer, &json!({ "op": "end-wait", "wait": wait_id })).unwrap();
    loop {
        let ev = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if ev["event"] == "wait" && ev["state"] == "ended" {
            break;
        }
    }

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Stall" }),
    )
    .unwrap();
    loop {
        let ev = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if ev["event"] == "text" {
            break;
        }
    }
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Also check the docs" }),
    )
    .unwrap();
    while !seen_events.contains_key("steered") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Then run the tests" }),
    )
    .unwrap();
    let queued_id = loop {
        let event = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if event["event"] == "queued" && event["state"] == "queued" {
            break event["queued"].clone();
        }
    };
    write_frame(
        &mut peer,
        &json!({ "op": "unqueue", "thread": thread_id, "queued": queued_id }),
    )
    .unwrap();
    loop {
        let v = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        if v["event"] == "queued" && v["state"] == "removed" {
            break;
        }
    }
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread_id, "turn": 4 })).unwrap();
    while !seen_replies.contains_key("ok") || !seen_events.contains_key("stopped") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }

    write_frame(&mut peer, &json!({ "op": "send", "thread": thread_id, "text": "Fail" })).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    while !seen_events.contains_key("failed") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Crash" }),
    )
    .unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    while !seen_events.contains_key("interrupted") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }

    for frame in watch_without_reading(&lever.surface, &mut peer, &thread_id, "Write a lot") {
        record(frame, &mut seen_replies, &mut seen_events);
    }

    let edition = TempDir::new();
    let mut person = handshake(&lever.person);
    let project = ask_lever(&mut person, json!({"op":"open-project","path":edition.0}))["project"].clone();
    let folders = record(
        ask_lever(
            &mut person,
            blocks.iter().find(|b| b["op"] == "projects").unwrap().clone(),
        ),
        &mut seen_replies,
        &mut seen_events,
    );
    let identity = &folders["projects"][0]["folder_identities"][edition.0.to_str().unwrap()];
    let threads = ask_lever(&mut person, json!({"op":"list"}));
    let source = threads["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == thread_id)
        .unwrap();
    let mut movement = blocks.iter().find(|b| b["op"] == "move-to-project").unwrap().clone();
    movement["thread"] = json!(thread_id);
    movement["turns"] = source["turns"].clone();
    movement["from"]["cwd"] = source["cwd"].clone();
    movement["to"]["cwd"] = json!(edition.0);
    movement["to"]["project"] = project.clone();
    movement["to"]["folder_identity"] = identity.clone();
    let mut recovery = blocks
        .iter()
        .find(|b| b["op"] == "recover-project-folder")
        .unwrap()
        .clone();
    recovery["project"] = project.clone();
    recovery["path"] = json!(edition.0);
    recovery["identity"] = identity.clone();
    for request in [movement, recovery] {
        let saved = ask_lever(&mut person, request);
        assert_eq!(saved["reply"], "project-saved", "{saved}");
        assert_eq!(saved["project"], project);
        record(saved, &mut seen_replies, &mut seen_events);
    }

    write_frame(&mut peer, &json!({"op":"list","watch":true})).unwrap();
    record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    write_frame(
        &mut peer,
        &json!({ "op": "make-project", "thread": thread_id, "name": "readme-check" }),
    )
    .unwrap();
    while !seen_replies.contains_key("project-made") {
        record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
    }
    let owner = ("0x1".to_owned(), thread_id.clone());
    fulcrum.state.lock().unwrap().window_owners.extend([owner]);
    fulcrum.open_window("0x1", "org.example.Editor", "notes.txt — Editor", 1);
    fulcrum.wait_manager_told();
    write_frame(&mut peer, &json!({"op":"archive","thread":thread_id})).unwrap();
    let mut end = blocks.iter().find(|b| b["op"] == "answer-closing").unwrap().clone();
    end["thread"] = json!(thread_id);
    while !seen_replies.contains_key("closing") {
        let reply = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
        end["revision"] = reply["revision"].clone();
    }
    let delete = json!({"op":"delete","thread":thread_id});
    for (request, reply) in [(end, "archived"), (delete, "deleted")] {
        write_frame(&mut peer, &request).unwrap();
        loop {
            let v = record(read_frame(&mut peer).unwrap(), &mut seen_replies, &mut seen_events);
            if v["event"] == "thread-changes" && seen_replies.contains_key(reply) && seen_events.contains_key(reply) {
                break;
            }
        }
        fulcrum.close_window("0x1");
        fulcrum.wait_manager_told();
    }

    let mut parent = handshake(&lever.person);
    seed_task_history(&lever);
    assert_eq!(resume(&mut parent, "parent")["reply"], "resumed");
    let removed = ask_lever(&mut handshake(&lever.person), json!({"op":"delete","thread":"child"}));
    assert_eq!(removed["reply"], "deleted");
    record(read_frame(&mut parent).unwrap(), &mut seen_replies, &mut seen_events);

    let requests: Vec<_> = blocks.iter().filter(|block| block["op"] == "delegate").collect();
    assert_eq!(requests.len(), 3);
    compare_documented_versions(&blocks, requests[2].clone());
    for access in ["parent", "commands"] {
        let fixture = TempDir::new();
        let (_lever, mut peer, owner) = crate::codex::delegate_parent(&fixture.0);
        let mut give = |request: &Value, child: Option<&Value>| {
            let mut request = request.clone();
            request["thread"] = json!(owner);
            request["turn"] = json!(1);
            let task = &mut request["assignments"][0];
            task["instance"] = json!("fixture");
            task["model"] = json!("fixture");
            match child {
                Some(child) => task["continue_child"] = child.clone(),
                None if access != "parent" => task["access"] = json!(access),
                None => {}
            }
            let mut receipt = Value::Null;
            wait_until("the task to be given", || {
                receipt = ask_lever(&mut peer, request.clone());
                receipt["reply"] == "delegated" || child.is_none()
            });
            assert_eq!(receipt["reply"], "delegated", "{receipt}");
            receipt["tasks"][0].clone()
        };
        let first = give(requests[0], None);
        assert_eq!(first["access"], access, "{first}");
        let task = give(requests[1], Some(&first["child"]));
        assert_eq!((&task["child"], &task["access"]), (&first["child"], &first["access"]));
        let mut promote = blocks.iter().find(|block| block["op"] == "promote").unwrap().clone();
        promote["thread"] = task["child"].clone();
        promote["task"] = task["task"].clone();
        let promoted = ask_lever(&mut peer, promote);
        assert_eq!(promoted["reply"], "ok", "{promoted}");
    }
    let group_fixture = TempDir::new();
    let (_groups, mut caller, parent_id) = crate::codex::delegate_parent(&group_fixture.0);
    let available = ask_lever(&mut caller, json!({"op":"delegate-targets","thread":parent_id}));
    assert_eq!(
        available["capacity"],
        json!({"active":0,"limit":3,"available":3,"branch":{"active":0,"limit":8},"level":0,"levels":3})
    );
    let documented = blocks.iter().find(|b| b["reply"] == "delegate-targets").unwrap();
    let keys = |target: &Value| target.as_object().unwrap().keys().cloned().collect::<BTreeSet<_>>();
    let ready = available["targets"].as_array().unwrap();
    let ready = ready.iter().find(|target| target["status"] == "available").unwrap();
    let example = &documented["targets"][0];
    assert_eq!(keys(ready), keys(example));
    assert_eq!(keys(&ready["read_only"]), keys(&example["read_only"]));
    let saved = &available["saved"];
    let mut example = documented["saved"].clone();
    let returning = example.as_object_mut().unwrap().remove("members").unwrap();
    let members: Vec<crowbar_protocol::lever::Teammate> = serde_json::from_value(returning.clone()).unwrap();
    assert_eq!(members.len(), 2);
    assert!(members[0].access.limited() && members[0].messages && members[0].mode.is_none());
    assert!(!members[1].access.limited() && members[1].mode.as_deref() == Some("plan"));
    assert_eq!(json!(members), returning);
    assert_eq!(keys(saved), keys(&example));
    assert_eq!(saved["revision"], example["revision"]);
    assert_eq!(saved["roles"]["fixture"], example["roles"]["work"]);
    assert_eq!(saved["teams"], example["teams"]);
    record(available, &mut seen_replies, &mut seen_events);
    let give_group = |fixture: &Path, caller: &mut UnixStream, parent: &str, group: &Value| {
        std::fs::write(fixture.join("hold-review"), "").unwrap();
        let mut group = group.clone();
        for assignment in group["assignments"].as_array_mut().unwrap() {
            assignment["instance"] = json!("fixture");
            assignment["model"] = json!("fixture");
        }
        let call = json!([{"name":"delegate","arguments":group}]);
        let n = crate::codex::send_calls(fixture, caller, parent, call);
        let results = crate::codex::tool_results(caller, parent, n);
        assert_eq!(results["replies"][0]["reply"], "delegated", "{results}");
        results["replies"][0].clone()
    };
    let waits = |b: &Value| {
        b["assignments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["after"].is_array())
    };
    let (ordered, groups): (Vec<_>, Vec<_>) = blocks
        .iter()
        .filter(|b| b["assignments"].is_array() && b["op"].is_null())
        .partition(|b| waits(b));
    let [ordered] = ordered.as_slice() else {
        panic!("{ordered:?}")
    };
    let delegated = blocks.iter().find(|b| b["reply"] == "delegated").unwrap();
    let group = groups.iter().find(|b| b["key"] == delegated["key"]).unwrap();
    let group_receipt = &give_group(&group_fixture.0, &mut caller, &parent_id, group);
    {
        let team = groups.iter().find(|b| b["team"] == "second-look").unwrap();
        let fixture = TempDir::new();
        let (_lever, mut caller, parent) = crate::codex::delegate_parent(&fixture.0);
        let receipt = give_group(&fixture.0, &mut caller, &parent, team);
        let tasks = ask_lever(&mut caller, json!({"op":"tasks","thread":parent}));
        let tasks = tasks["tasks"].as_array().unwrap();
        let assignments = team["assignments"].as_array().unwrap();
        let given = receipt["tasks"].as_array().unwrap();
        assert_eq!(given.len(), assignments.len());
        assert_eq!(given.len(), 2);
        for (task, assignment) in given.iter().zip(assignments) {
            assert!(task["child"].is_string(), "{task}");
            let summary = tasks.iter().find(|t| t["id"] == task["task"]).unwrap();
            assert_eq!(summary["role"]["team"], team["team"]);
            assert_eq!(summary["role"]["name"], assignment["role"]);
        }
        std::fs::remove_file(fixture.0.join("hold-review")).unwrap();
    }
    {
        let fixture = TempDir::new();
        let (_lever, mut caller, parent) = crate::codex::delegate_parent(&fixture.0);
        let receipt = give_group(&fixture.0, &mut caller, &parent, ordered);
        let [first, second, last] = receipt["tasks"].as_array().unwrap().as_slice() else {
            panic!("{receipt}")
        };
        assert!(first["child"].is_string() && second["child"].is_string(), "{receipt}");
        assert_eq!(last["after"], json!([first["task"], second["task"]]), "{receipt}");
        let documented = blocks.iter().find(|b| b["after"].is_array()).unwrap();
        assert_eq!(keys(last), keys(documented));
        std::fs::remove_file(fixture.0.join("hold-review")).unwrap();
    }
    record(group_receipt.clone(), &mut seen_replies, &mut seen_events);
    for op in ["pause-group", "resume-group", "stop-group"] {
        let mut request = blocks.iter().find(|b| b["op"] == op).unwrap().clone();
        request["thread"] = json!(parent_id);
        request["group"] = group_receipt["group"].clone();
        let reply = ask_lever(&mut caller, request);
        assert_eq!(reply["reply"], "ok", "{op} {reply}");
    }
    std::fs::remove_file(group_fixture.0.join("hold-review")).unwrap();
    let book = TempDir::new();
    std::fs::create_dir(book.0.join("notes")).unwrap();
    std::fs::write(book.0.join("notes/private"), "skip").unwrap();
    std::fs::write(book.0.join("text"), "draft").unwrap();
    let mut person = handshake(&lever.person);
    let opened = ask_lever(&mut person, json!({"op":"open-project","path":book.0}));
    let models = ask_lever(&mut person, json!({"op":"models","instance":"opencode","cwd":book.0}));
    assert_eq!(models["reply"], "models", "{models}");
    let efforts = ask_lever(
        &mut person,
        json!({"op":"efforts","instance":"opencode","cwd":book.0,"model":"stub/stub-1"}),
    );
    assert_eq!(efforts["reply"], "efforts", "{efforts}");
    for op in [
        "set-project-start",
        "project-copies",
        "create-project-copy",
        "cancel-project-copy",
        "launch-thread",
    ] {
        let mut request = blocks.iter().find(|block| block["op"] == op).unwrap().clone();
        request["project"] = opened["project"].clone();
        let reply = ask_lever(&mut person, request);
        match op {
            "set-project-start" => assert_eq!(reply["project"], opened["project"], "{reply}"),
            "project-copies" => assert_eq!(reply["copies"], json!([])),
            "launch-thread" => {
                let example = blocks.iter().find(|block| block["reply"] == "thread-launched").unwrap();
                assert_eq!(reply["cwd"], reply["copy_path"], "{reply}");
                assert_eq!(reply["copy_source"], json!(book.0), "{reply}");
                let mut actual = reply.clone();
                for field in [
                    "thread_id",
                    "project_id",
                    "link",
                    "cwd",
                    "copy_id",
                    "copy_path",
                    "copy_source",
                ] {
                    actual[field] = example[field].clone();
                }
                assert_eq!(&actual, example);
            }
            "create-project-copy" => {
                let example = blocks.iter().find(|block| block["reply"] == "project-copy").unwrap();
                let mut actual = reply["copy"].clone();
                for field in ["id", "project", "source", "working", "created_at"] {
                    actual[field] = example["copy"][field].clone();
                }
                assert_eq!(actual, example["copy"]);
            }
            _ => assert_eq!(reply["code"], "refused"),
        }
        record(reply, &mut seen_replies, &mut seen_events);
    }
    std::fs::write(book.0.join("chapter.txt"), "Draft\n").unwrap();
    std::fs::write(book.0.join(".gitignore"), "drafts\n").unwrap();
    std::fs::create_dir(book.0.join("drafts")).unwrap();
    let sent = ask_lever(
        &mut person,
        json!({"op":"send","text":"Ask first","project":opened["project"],"cwd":book.0}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let request = read_until(&mut person, |v| v["event"] == "request");
    let mut look = blocks.iter().find(|b| b["op"] == "check-work-folder").unwrap().clone();
    look["project"] = opened["project"].clone();
    let mut looked = Value::Null;
    let point = json!({"thread":sent["thread"],"turn":sent["turn"]});
    wait_until("the writer’s recovery point", || {
        looked = ask_lever(&mut person, look.clone());
        looked["recovery_points"][0]["point"] == point
    });
    assert_eq!(looked["writers"][0]["thread"], sent["thread"], "{looked}");
    record(looked, &mut seen_replies, &mut seen_events);
    std::fs::write(book.0.join("chapter.txt"), "Final\n").unwrap();
    std::fs::write(book.0.join("map.png"), b"\0map").unwrap();
    let answer = json!({"op":"answer","thread":sent["thread"],"request":request["request"],"answer":"once"});
    assert_eq!(ask_lever(&mut person, answer)["reply"], "ok");
    let event = read_until(&mut person, |v| v["event"] == "turn-changes");
    assert_eq!(event["changes"], json!({"files":2,"incomplete":false}));
    record(event, &mut seen_replies, &mut seen_events);
    for mut read in blocks.iter().filter(|b| b["op"] == "read-changes").cloned() {
        read["thread"] = sent["thread"].clone();
        read["turn"] = sent["turn"].clone();
        let reply = ask_lever(&mut person, read.clone());
        if read["file"].is_null() {
            let example = blocks.iter().find(|b| b["reply"] == "changes").unwrap();
            assert_eq!(reply["files"], example["files"]);
            record(reply, &mut seen_replies, &mut seen_events);
        } else {
            assert_eq!(reply["diff"], "@@ -1 +1 @@\n-Draft\n+Final\n");
            assert!(reply.get("files").is_none());
        }
    }
    let mut before = blocks
        .iter()
        .find(|b| b["op"] == "preview-recovery-point")
        .unwrap()
        .clone();
    let mut restore = blocks
        .iter()
        .find(|b| b["op"] == "restore-recovery-point")
        .unwrap()
        .clone();
    for request in [&mut before, &mut restore] {
        request["thread"] = sent["thread"].clone();
        request["turn"] = sent["turn"].clone();
    }
    let preview = ask_lever(&mut person, before);
    assert_eq!(preview["files"][1]["conflict"], "unattributed", "{preview}");
    restore["digest"] = preview["digest"].clone();
    record(preview, &mut seen_replies, &mut seen_events);
    let restored = ask_lever(&mut person, restore);
    assert_eq!(restored["restored"], json!(["map.png"]), "{restored}");
    record(restored, &mut seen_replies, &mut seen_events);
    record(list_after_a_missed_change(), &mut seen_replies, &mut seen_events);
    let example = |op: &str| blocks.iter().find(|block| block["op"] == op).unwrap().clone();
    let mut drawer = handshake(&lever.surface);
    let mut search = example("search-history");
    search["project"] = opened["project"].clone();
    let hits = ask_lever(&mut drawer, search);
    let mut expected = blocks.iter().find(|b| b["reply"] == "history-results").unwrap().clone();
    let link = &mut expected["page"]["matches"][0]["link"];
    assert_eq!(*link, example("open-history")["link"]);
    link["project"] = opened["project"].clone();
    link["thread"] = sent["thread"].clone();
    assert_eq!(hits, expected);
    let mut open = example("open-history");
    let stale = ask_lever(&mut drawer, open.clone());
    assert_eq!(&stale, blocks.iter().find(|b| b["reply"] == "history-source").unwrap());
    open["link"] = hits["page"]["matches"][0]["link"].clone();
    let source = ask_lever(&mut drawer, open);
    assert_eq!(source["reply"], "history-source");
    assert_eq!(source["source"]["thread"], sent["thread"]);
    assert_eq!(
        source["source"]["turns"][0]["message"],
        hits["page"]["matches"][0]["excerpt"]
    );
    assert_eq!(source["passage"], json!({"offset":0,"text":"Ask first","bytes":9}));
    record(hits, &mut seen_replies, &mut seen_events);
    record(stale, &mut seen_replies, &mut seen_events);
    let resolved = ask_lever(&mut person, example("agent-home"));
    assert_eq!(
        &resolved,
        blocks.iter().find(|block| block["reply"] == "agent-home").unwrap()
    );
    record(resolved, &mut seen_replies, &mut seen_events);
    let mut inspect = example("guidance");
    inspect["thread"] = sent["thread"].clone();
    let guidance = ask_lever(&mut person, inspect);
    assert_eq!(guidance["reply"], "guidance", "{guidance}");
    record(guidance, &mut seen_replies, &mut seen_events);
    {
        let fixture = TempDir::new();
        let (_lever, mut peer, owner) = crate::codex::delegate_parent(&fixture.0);
        let mut request = example("delegate");
        request["thread"] = json!(owner);
        let task = &mut request["assignments"][0];
        task["instance"] = json!("fixture");
        task["model"] = json!("fixture");
        task["access"] = json!("commands");
        task["brief"] = json!("restart the harness");
        task.as_object_mut().unwrap().remove("done_when");
        let receipt = ask_lever(&mut peer, request);
        assert_eq!(receipt["reply"], "delegated", "{receipt}");
        let mut recover = example("recover-tasks");
        recover["thread"] = json!(owner);
        recover["group"] = receipt["group"].clone();
        wait_until("the interrupted assignment", || {
            let history = ask_lever(&mut peer, json!({"op":"tasks","thread":owner}));
            recover["revision"] = history["tasks"][0]["recovery"]["revision"].clone();
            history["tasks"][0]["recovery"]["state"] == "uncertain"
        });
        let sent = ask_lever(&mut peer, recover);
        assert_eq!(sent["reply"], "ok", "{sent}");
    }
    for op in ["add-provider", "set-capabilities"] {
        let result = ask_lever(&mut person, example(op));
        assert_eq!(result["reply"], "capability-status", "{result}");
        assert_eq!(result["image_generation"]["resolved"]["provider"], "local");
        assert_eq!(result["image_generation"]["resolved"]["model"], "illustrator");
    }
    let mut limits = example("set-project-capabilities");
    limits["projects"][0]["folder"] = json!(book.0);
    let saved = ask_lever(&mut person, limits);
    assert_eq!(saved["reply"], "capability-status", "{saved}");
    let mut preview = example("project-capability-status");
    preview["scope"]["folder"] = json!(book.0);
    let route = ask_lever(&mut person, preview);
    assert_eq!(route["reply"], "project-capability-status", "{route}");
    assert_eq!(route["resolved"]["provider"], "local");
    assert_eq!(route["resolved"]["model"], "illustrator");
    let mut update = example("update-project");
    update["project"] = opened["project"].clone();
    let saved = ask_lever(&mut person, update);
    assert_eq!(saved["reply"], "project-updated", "{saved}");
    let listed = ask_lever(&mut person, example("list-projects"));
    assert_eq!(listed["projects"][0]["revision"], saved["revision"]);
    assert_eq!(listed["projects"][0]["scripts"][0]["name"], "Build PDF");
    record(saved, &mut seen_replies, &mut seen_events);
    record(listed, &mut seen_replies, &mut seen_events);
    let mut watcher = handshake(&lever.surface);
    ask_lever(&mut watcher, json!({"op":"projects","watch":true}));
    let mut note = |op: &str, edits: &[(&str, Value)]| {
        let mut request = example(op);
        request["project"] = opened["project"].clone();
        for (field, value) in edits {
            request[*field] = value.clone();
        }
        let reply = ask_lever(&mut person, request);
        record(reply, &mut seen_replies, &mut seen_events)
    };
    let kept = note("keep-note", &[]);
    let found = note("project-notes", &[]);
    assert_eq!(found["notes"], json!([kept["note"]]), "{found}");
    let id = ("note", kept["note"]["note"].clone());
    assert_eq!(
        note("forget-note", std::slice::from_ref(&id))["reply"],
        "note-forgotten"
    );
    let gone = note("keep-note", &[id, ("expected_revision", json!(1))]);
    assert_eq!(gone["now"], Value::Null, "{gone}");
    assert_eq!(note("keep-note", &[("from_agent", json!(true))])["reply"], "note-kept");
    let changed = read_until(&mut watcher, |v| v["event"] == "notes-changed");
    record(changed, &mut seen_replies, &mut seen_events);
    let (starting, completed) = crate::claude_code::project_actions::exercise_script_examples(
        example("run-project-script"),
        example("cancel-project-script"),
    );
    record(starting, &mut seen_replies, &mut seen_events);
    record(completed, &mut seen_replies, &mut seen_events);
    record(
        crate::codex::exercise_progress_example(),
        &mut seen_replies,
        &mut seen_events,
    );
    for event in crate::codex::exercise_status_examples() {
        record(event, &mut seen_replies, &mut seen_events);
    }
    let sent = ask_lever(
        &mut person,
        json!({"op":"send","project":opened["project"],"conversation":opened["project"],
            "draft_key":"ending","cwd":book.0,"text":"Correct the ending"}),
    );
    let source = sent["thread"].as_str().unwrap();
    turn_events(&mut person, source, 1);
    let edited = read_until(&mut watcher, |v| v["event"] == "files-edited");
    record(edited, &mut seen_replies, &mut seen_events);
    let mut change = example("change-goal");
    change["project"] = opened["project"].clone();
    change["thread"] = json!(source);
    let saved = ask_lever(&mut person, change);
    assert_eq!(saved["reply"], "goal-changed", "{saved}");
    assert_eq!(saved["goal"]["actor"], "terminal");
    assert_eq!(saved["goal"]["source"], "Correct the ending");
    let mut status = example("project-goals");
    status["thread"] = json!(source);
    status["project"] = opened["project"].clone();
    let goals = ask_lever(&mut person, status);
    assert_eq!(goals["goals"], json!([saved["goal"]]), "{goals}");
    let activity = ask_lever(&mut person, example("inspect-activity"));
    assert_eq!(activity["reply"], "activity-report", "{activity}");
    assert_eq!(activity["report"]["view"], "machine");
    assert!(
        activity["report"]["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["thread"] == source)
    );
    record(activity, &mut seen_replies, &mut seen_events);
    let outstanding = ask_lever(&mut person, example("decisions"));
    assert_eq!(outstanding["reply"], "decisions", "{outstanding}");
    assert_eq!(outstanding["version"], 1);
    let review = example("open-decision");
    let stale = ask_lever(&mut drawer, review.clone());
    assert_eq!(stale["reply"], "decision-source", "{stale}");
    assert_eq!(stale["link"], review["link"]);
    assert!(stale.get("source").is_none());
    record(outstanding, &mut seen_replies, &mut seen_events);
    record(stale, &mut seen_replies, &mut seen_events);
    let mut visit = example("open-goal-source");
    visit["project"] = opened["project"].clone();
    visit["thread"] = json!(source);
    visit["link"]["thread"] = json!(source);
    visit["goal"] = saved["goal"]["goal"].clone();
    let denied = ask_lever(&mut person, visit.clone());
    assert_eq!(denied["code"], "unsupported", "{denied}");
    let opened_source = ask_lever(&mut drawer, visit.clone());
    assert_eq!(opened_source["reply"], "history-source", "{opened_source}");
    assert_eq!(opened_source["request"], visit["request"]);
    assert_eq!(opened_source["source"]["thread"], source);
    assert_eq!(opened_source["source"]["turns"][0]["message"], "Correct the ending");
    let changed = read_until(&mut watcher, |v| v["event"] == "goals-changed");
    assert_eq!(changed["project"], opened["project"]);
    assert_eq!(changed["thread"], source);
    for frame in [saved, goals, changed] {
        record(frame, &mut seen_replies, &mut seen_events);
    }
    let mut fork = example("fork-thread");
    fork["thread"] = json!(source);
    fork["point"]["turn"] = json!(1);
    let forked = ask_lever(&mut person, fork);
    assert_eq!(forked["reply"], "forked", "{forked}");
    let mut choose = example("choose-fork-copy");
    choose["thread"] = forked["thread"].clone();
    choose["project"] = opened["project"].clone();
    choose["copy"] = seen_replies["project-copy"]["copy"]["id"].clone();
    let folder = ask_lever(&mut person, choose);
    assert_eq!(folder["reply"], "fork-folder", "{folder}");
    record(forked, &mut seen_replies, &mut seen_events);
    record(folder, &mut seen_replies, &mut seen_events);
    let seen_reply_names: BTreeSet<String> = seen_replies.keys().cloned().collect();
    let seen_event_names: BTreeSet<String> = seen_events.keys().cloned().collect();
    assert_eq!(seen_reply_names, doc_replies);
    assert_eq!(seen_event_names, doc_events);

    for block in &blocks {
        if let Some(name) = block.get("reply").and_then(Value::as_str) {
            let actual = if name == "delegated" {
                let members = group_receipt["tasks"].as_array().unwrap();
                assert_eq!(members.len(), 2);
                assert!(members[0]["child"].is_string());
                assert_eq!(members[1]["refusal"], block["tasks"][1]["refusal"]);
                for (member, example) in members.iter().zip(block["tasks"].as_array().unwrap()) {
                    assert_eq!(
                        member.as_object().unwrap().keys().collect::<BTreeSet<_>>(),
                        example.as_object().unwrap().keys().collect::<BTreeSet<_>>()
                    );
                }
                group_receipt
            } else {
                &seen_replies[name]
            };
            let doc_keys: BTreeSet<&str> = block.as_object().unwrap().keys().map(String::as_str).collect();
            let actual_keys: BTreeSet<&str> = actual
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .filter(|k| !(matches!(*k, "model" | "effort") && name == "resumed"))
                .collect();
            assert_eq!(actual_keys, doc_keys, "reply {name:?} keys drifted from README");
        }
        if let Some(name) = block.get("event").and_then(Value::as_str) {
            let actual = &seen_events[name];
            let doc_keys: BTreeSet<&str> = block.as_object().unwrap().keys().map(String::as_str).collect();
            let mut actual_keys: BTreeSet<&str> = actual.as_object().unwrap().keys().map(String::as_str).collect();
            if name == "subagent" && actual_keys.remove("controls") {
                let controls = &actual["controls"];
                assert!(controls["run"].as_u64().is_some_and(|run| run > 0));
                assert_eq!(
                    controls,
                    &json!({
                        "run": controls["run"], "stop": false, "steer": false,
                        "reason": "This harness hasn’t enabled Stop or messages for this subagent."
                    })
                );
            }
            assert_eq!(actual_keys, doc_keys, "event {name:?} keys drifted from README");
        }
    }

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn reused_tool_call_id_short_id_in_answer_and_error_on_cancel_are_handled_correctly() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "turns": [
                {
                    "steps": [
                        { "kind": "act", "id": "c1", "tool_kind": "execute", "title": "First act", "status": "completed", "content": "one" },
                        { "kind": "text", "text": "Use vec1 here." }
                    ]
                },
                {
                    "steps": [
                        { "kind": "act", "id": "c1", "tool_kind": "read", "title": "Second act", "status": "in_progress" },
                        { "kind": "act_update", "id": "c1", "status": "completed", "content": "two" },
                        { "kind": "text", "text": "Turn two." }
                    ]
                },
                {
                    "steps": [{ "kind": "text", "text": "Cancel me" }],
                    "stall": true,
                    "cancel_with_error": true
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "One", "cwd": dir.0.to_str().unwrap() }),
    )
    .unwrap();
    let sent1 = read_frame(&mut peer).unwrap();
    let thread_id = sent1["thread"].as_str().unwrap().to_string();
    let mut t1_text = String::new();
    let mut t1_act_id = String::new();
    loop {
        let ev = read_frame(&mut peer).unwrap();
        if ev["event"] == "text" {
            t1_text.push_str(ev["text"].as_str().unwrap());
        } else if ev["event"] == "act" {
            t1_act_id = ev["act"].as_str().unwrap().to_string();
        } else if ev["event"] == "done" {
            break;
        }
    }
    assert_eq!(t1_text, "Use vec1 here.");

    write_frame(&mut peer, &json!({ "op": "send", "thread": thread_id, "text": "Two" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["turn"], 2);
    let mut t2_act_id = String::new();
    loop {
        let ev = read_frame(&mut peer).unwrap();
        if ev["event"] == "act" {
            assert_eq!(ev["turn"], 2, "turn 2 act must broadcast under turn 2: {ev}");
            t2_act_id = ev["act"].as_str().unwrap().to_string();
        } else if ev["event"] == "done" {
            break;
        }
    }
    assert_ne!(t1_act_id, t2_act_id, "turn 2 must get its own Lever act ID");

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread_id, "text": "Three" }),
    )
    .unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["turn"], 3);
    loop {
        if read_frame(&mut peer).unwrap()["event"] == "text" {
            break;
        }
    }
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread_id, "turn": 3 })).unwrap();
    let mut saw_stopped = false;
    while !saw_stopped {
        let frame = read_frame(&mut peer).unwrap();
        assert_ne!(
            frame["event"], "failed",
            "cancelled turn must not end as failed: {frame}"
        );
        if frame["event"] == "stopped" && frame["turn"] == 3 {
            saw_stopped = true;
        }
    }

    write_frame(&mut peer, &json!({ "op": "resume", "thread": thread_id })).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    assert_eq!(resumed["turns"][0]["acts"][0]["title"], "First act");
    assert_eq!(resumed["turns"][0]["acts"][0]["detail"], "one");
    assert_eq!(resumed["turns"][1]["acts"][0]["title"], "Second act");
    assert_eq!(resumed["turns"][1]["acts"][0]["detail"], "two");
    assert_eq!(resumed["turns"][2]["state"], "stopped");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_session_id_the_harness_gives_twice_is_one_threads_alone() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "session_prefix": "acp-twice-",
            "turns": [
                { "match": "restart the harness", "crash": true },
                { "match": "A one", "steps": [{ "kind": "text", "text": "A1." }] },
                { "match": "A two", "steps": [{ "kind": "text", "text": "A2." }] },
                { "match": "A three", "steps": [{ "kind": "text", "text": "A3." }] },
                { "match": "B one", "steps": [{ "kind": "text", "text": "B1." }] },
                { "match": "B two", "steps": [{ "kind": "text", "text": "B2." }] },
                { "match": "C one", "steps": [{ "kind": "text", "text": "C1." }] },
                { "match": "D one", "steps": [{ "kind": "text", "text": "D1." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);

    let (a, turn) = send(&mut peer, None, "A one");
    assert_eq!(text_of(&turn_events(&mut peer, &a, turn)), "A1.");
    end_thread_harness(&mut peer, &a);

    let (b, turn) = send(&mut peer, None, "B one");
    assert_eq!(text_of(&turn_events(&mut peer, &b, turn)), "B1.");
    let (_, turn) = send(&mut peer, Some(&a), "A two");
    let events = turn_events(&mut peer, &a, turn);
    let end = events.last().unwrap();
    assert_eq!(end["event"], "failed", "{events:?}");
    assert!(
        end["message"].as_str().unwrap().contains("another thread is using"),
        "{end}"
    );

    let (_, turn) = send(&mut peer, Some(&b), "B two");
    assert_eq!(text_of(&turn_events(&mut peer, &b, turn)), "B2.");
    let record_b = resume(&mut peer, &b);
    assert_eq!(record_b["turns"].as_array().unwrap().len(), 2, "{record_b}");
    assert_eq!(record_b["turns"][1]["answer"], "B2.", "{record_b}");
    assert_eq!(record_b["turns"][1]["notes"], json!([]), "{record_b}");

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": b }))["reply"],
        "archived"
    );
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": a }))["reply"],
        "archived"
    );
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "archive", "thread": a, "archived": false }))["reply"],
        "archived"
    );
    let (_, turn) = send(&mut peer, Some(&a), "A three");
    let events = turn_events(&mut peer, &a, turn);
    assert_eq!(text_of(&events), "A3.", "{events:?}");
    let note = events.iter().find(|event| event["event"] == "note").expect("a note");
    assert!(
        note["text"].as_str().unwrap().contains("began a new one"),
        "the thread must say its harness began afresh: {note}"
    );
    let (c, turn) = send(&mut peer, None, "C one");
    let events = turn_events(&mut peer, &c, turn);
    let end = events.last().unwrap();
    assert_eq!(end["event"], "failed", "{events:?}");
    assert!(
        end["message"].as_str().unwrap().contains("another thread is using"),
        "{end}"
    );
    let record_a = resume(&mut peer, &a);
    assert_eq!(record_a["turns"].as_array().unwrap().len(), 4, "{record_a}");
    assert_eq!(record_a["turns"][3]["answer"], "A3.", "{record_a}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_thread_whose_session_cannot_be_loaded_says_its_harness_began_afresh() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "load_session": false,
            "turns": [
                { "match": "restart the harness", "crash": true },
                { "match": "One", "steps": [{ "kind": "text", "text": "First." }] },
                { "match": "Two", "steps": [{ "kind": "text", "text": "Second." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);

    let (thread, turn) = send(&mut peer, None, "One");
    let events = turn_events(&mut peer, &thread, turn);
    assert!(events.iter().all(|event| event["event"] != "note"), "{events:?}");
    end_thread_harness(&mut peer, &thread);

    let (_, turn) = send(&mut peer, Some(&thread), "Two");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&events), "Second.");
    let said = "The harness could not pick this thread's session up again. \
                It began a new one, which has none of the turns before.";
    assert_eq!(
        events
            .iter()
            .filter(|event| event["event"] == "note")
            .map(|event| event["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [said],
        "{events:?}"
    );
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["notes"], json!([]), "{record}");
    assert_eq!(record["turns"][2]["notes"][0]["text"], said, "{record}");
    assert!(!std::fs::read_to_string(&rpc_log).unwrap().contains("session/load"));

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_session_that_fails_after_its_turn_was_stopped_fails_the_turn_that_waits_and_no_other() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let go = dir.0.join("go");
    let script = write_script(
        &dir.0,
        &json!({
            "new_session_waits_for": go,
            "new_session_error": { "code": -32000, "message": "no sessions today" }
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);
    let session_requests = || {
        std::fs::read_to_string(&rpc_log)
            .unwrap_or_default()
            .matches("\"method\":\"session/new\"")
            .count()
    };

    let (alone, _) = send(&mut peer, None, "Alone");
    wait_until("the harness to be asked for a session", || session_requests() == 1);
    write_frame(&mut peer, &json!({ "op": "stop", "thread": alone, "turn": 1 })).unwrap();
    read_until(&mut peer, |frame| frame["event"] == "stopped" && frame["turn"] == 1);
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(Duration::from_millis(700));
    write_frame(&mut peer, &json!({ "op": "resume", "thread": alone })).unwrap();
    let record = read_until(&mut peer, |frame| {
        assert_ne!(frame["event"], "failed", "a stopped turn was failed: {frame}");
        frame.get("reply").is_some()
    });
    assert_eq!(record["turns"][0]["state"], "stopped", "{record}");

    std::fs::remove_file(&go).unwrap();
    let (thread, _) = send(&mut peer, None, "One");
    wait_until("the harness to be asked for a session", || session_requests() == 2);
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": 1 })).unwrap();
    read_until(&mut peer, |frame| frame["event"] == "stopped" && frame["turn"] == 1);

    let (_, turn) = send(&mut peer, Some(&thread), "Two");
    assert_eq!(turn, 2);
    std::fs::write(&go, "").unwrap();
    let failed = read_until(&mut peer, |frame| frame["event"] == "failed");
    assert_eq!(failed["turn"], 2, "{failed}");
    assert_eq!(failed["message"], "no sessions today");
    assert_eq!(session_requests(), 2, "one thread asks for one session at a time");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["state"], "stopped", "{record}");
    assert_eq!(record["turns"][1]["state"], "failed", "{record}");
    assert_eq!(record["working"], false, "{record}");

    let (_, turn) = send(&mut peer, Some(&thread), "Three");
    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "failed");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_peer_that_reads_none_of_a_threads_events_is_closed_and_the_thread_goes_on() {
    const PIECE: usize = 64 * 1024;
    const PIECES: usize = 96;
    let dir = TempDir::new();
    let mut steps = vec![json!({ "kind": "pause_ms", "ms": 300 })];
    steps.extend((0..PIECES).map(|_| json!({ "kind": "text", "text": "x".repeat(PIECE) })));
    let script = write_script(&dir.0, &json!({ "turns": [{ "steps": steps }] }));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);

    let mut stalled = handshake(&lever.person);
    let (thread, turn) = send(&mut stalled, None, "Say a great deal");
    let mut reader = handshake(&lever.person);
    assert_eq!(resume(&mut reader, &thread)["reply"], "resumed");
    let events = turn_events(&mut reader, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert_eq!(text_of(&events).len(), PIECE * PIECES);

    wait_until("the stalled peer to be closed", || {
        lever
            .log_text()
            .contains("connection: closed, the person left more than 4 MiB of events unread")
    });
    let mut got = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stalled.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(err) if err.kind() == io::ErrorKind::ConnectionReset => break,
            Err(err) => panic!("Lever kept a peer that read nothing, after {got} bytes: {err}"),
        }
    }
    assert!(
        got < PIECE * PIECES,
        "the stalled peer was sent everything: {got} bytes"
    );

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let (state, saved): (String, i64) = db
        .query_row("SELECT state, length(answer) FROM turns", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!((state.as_str(), saved as usize), ("done", PIECE * PIECES));
    drop(db);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_the_database_did_not_take_fails_and_its_end_is_saved_when_the_database_takes_it() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "steps": [
                    { "kind": "text", "text": "Kept. " },
                    { "kind": "pause_ms", "ms": 600 },
                    { "kind": "text", "text": "Lost." }
                ] },
                { "steps": [{ "kind": "text", "text": "Again." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Say two things");
    read_until(&mut peer, |frame| frame["event"] == "text");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("ALTER TABLE turns RENAME TO turns_away").unwrap();

    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&events), "Lost.", "{events:?}");
    let end = events.last().unwrap();
    assert_eq!(end["event"], "failed", "{events:?}");
    assert_eq!(end["message"], "Lever could not save all of this turn.");
    wait_until("the storage failure to be logged", || {
        lever.log_text().contains(" error: storage: ")
    });

    db.execute_batch("ALTER TABLE turns_away RENAME TO turns").unwrap();
    wait_until("the turn's end to be saved", || {
        resume(&mut peer, &thread)["turns"][0]["state"] == "failed"
    });
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["answer"], "Kept. ", "{record}");
    assert_eq!(record["turns"][0]["error"], "Lever could not save all of this turn.");
    assert_eq!(record["working"], false, "{record}");
    let (_, turn) = send(&mut peer, Some(&thread), "Say it again");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let log = lever.log_text();
    assert!(
        !log.contains("Kept.") && !log.contains("Lost."),
        "the answer is in the log: {log}"
    );
}

#[test]
fn a_turn_working_when_lever_is_told_to_stop_is_interrupted_in_the_record_it_leaves() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [{ "steps": [{ "kind": "text", "text": "Waiting" }], "stall": true }] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    send(&mut peer, None, "Wait for me");
    read_until(&mut peer, |frame| frame["event"] == "text");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let (state, ended): (String, Option<i64>) = db
        .query_row("SELECT state, ended_at FROM turns", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(state, "interrupted");
    assert!(ended.is_some());
}

#[test]
fn a_harness_failure_is_a_failure_though_the_person_had_asked_to_stop() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [{ "kind": "text", "text": "Working" }],
                "stall": true,
                "error": { "code": -32000, "message": "The provider went away." }
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Work");
    read_until(&mut peer, |frame| frame["event"] == "text");

    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": turn })).unwrap();
    let end = turn_events(&mut peer, &thread, turn).pop().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], "The provider went away.");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["state"], "failed", "{record}");
    assert_eq!(record["turns"][0]["error"], "The provider went away.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_result_with_a_null_error_is_a_result_and_an_update_with_a_null_id_is_an_update() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "explicit_nulls": true, "turns": [{ "steps": [{ "kind": "text", "text": "Fine." }] }] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Hello");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "Fine.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_session_id_the_record_has_for_two_threads_is_loaded_for_neither() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "session_prefix": "acp-twice-",
            "turns": [
                { "match": "restart the harness", "crash": true },
                { "match": "A one", "steps": [{ "kind": "text", "text": "A1." }] },
                { "match": "A two", "steps": [{ "kind": "text", "text": "A2." }] },
                { "match": "B one", "steps": [{ "kind": "text", "text": "B1." }] },
                { "match": "B two", "steps": [{ "kind": "text", "text": "B2." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);

    let (a, turn) = send(&mut peer, None, "A one");
    assert_eq!(text_of(&turn_events(&mut peer, &a, turn)), "A1.");
    end_thread_harness(&mut peer, &a);
    let (b, turn) = send(&mut peer, None, "B one");
    assert_eq!(text_of(&turn_events(&mut peer, &b, turn)), "B1.");
    end_thread_harness(&mut peer, &b);

    for (thread, message, answer) in [(&a, "A two", "A2."), (&b, "B two", "B2.")] {
        let (_, turn) = send(&mut peer, Some(thread), message);
        let events = turn_events(&mut peer, thread, turn);
        assert_eq!(text_of(&events), answer, "{events:?}");
        assert_eq!(
            events.iter().filter(|event| event["event"] == "note").count(),
            1,
            "the thread must say its harness began afresh: {events:?}"
        );
        end_thread_harness(&mut peer, thread);
    }
    let rpc_text = std::fs::read_to_string(&rpc_log).unwrap();
    assert!(
        !rpc_text.contains("session/load"),
        "a shared session was loaded: {rpc_text}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_session_id_one_thread_is_loading_is_not_given_to_another() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "session_prefix": "acp-twice-",
            "load_delay_ms": 500,
            "turns": [
                { "match": "restart the harness", "crash": true },
                { "match": "A one", "steps": [{ "kind": "text", "text": "A1." }] },
                { "match": "A two", "steps": [{ "kind": "text", "text": "A2." }] },
                { "match": "B one", "steps": [{ "kind": "text", "text": "B1." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);
    let (a, turn) = send(&mut peer, None, "A one");
    assert_eq!(text_of(&turn_events(&mut peer, &a, turn)), "A1.");
    end_thread_harness(&mut peer, &a);

    let (_, turn_a) = send(&mut peer, Some(&a), "A two");
    wait_until("the harness to be asked to load A's session", || {
        std::fs::read_to_string(&rpc_log)
            .unwrap_or_default()
            .contains("session/load")
    });
    let (b, turn_b) = send(&mut peer, None, "B one");
    let mut ends = std::collections::HashMap::new();
    let mut a_text = String::new();
    while ends.len() < 2 {
        let frame = read_frame(&mut peer).unwrap();
        let thread = frame["thread"].as_str().unwrap_or_default().to_string();
        if frame["event"] == "text" && thread == a {
            a_text.push_str(frame["text"].as_str().unwrap());
        }
        if ["done", "failed", "stopped", "interrupted"]
            .iter()
            .any(|end| frame["event"] == *end)
        {
            ends.insert(thread, frame);
        }
    }
    assert_eq!(ends[&b]["event"], "failed", "{ends:?}");
    assert_eq!(ends[&b]["turn"], turn_b);
    assert!(
        ends[&b]["message"]
            .as_str()
            .unwrap()
            .contains("another thread is using"),
        "{ends:?}"
    );
    assert_eq!(ends[&a]["event"], "done", "{ends:?}");
    assert_eq!(ends[&a]["turn"], turn_a);
    assert_eq!(a_text, "A2.");
    let record = resume(&mut peer, &a);
    assert_eq!(
        record["turns"][2]["notes"],
        json!([]),
        "A loaded its own session: {record}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_ends_while_the_database_takes_no_writes_still_interrupts_its_turns() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "crash",
                    "steps": [{ "kind": "text", "text": "Half" }, { "kind": "pause_ms", "ms": 600 }],
                    "crash": true
                },
                { "steps": [{ "kind": "text", "text": "Back." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Now crash");
    read_until(&mut peer, |frame| frame["event"] == "text");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF state ON turns");
    let end = turn_events(&mut peer, &thread, turn).pop().unwrap();
    assert_eq!(end["event"], "interrupted", "who is watching is told all the same");

    db.execute_batch("DROP TRIGGER refused").unwrap();
    wait_until("the turn's end to be saved", || {
        resume(&mut peer, &thread)["turns"][0]["state"] == "interrupted"
    });
    let (_, turn) = send(&mut peer, Some(&thread), "Go on");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Back.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_the_database_takes_only_part_of_begins_no_turn() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({ "turns": [] }));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "First");
    turn_events(&mut peer, &thread, turn);

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF updated_at ON threads");
    for request in [
        json!({ "op": "send", "thread": thread, "text": "Second" }),
        json!({ "op": "send", "text": "Another thread", "cwd": "/tmp" }),
    ] {
        write_frame(&mut peer, &request).unwrap();
        let reply = read_until(&mut peer, |frame| frame.get("reply").is_some());
        assert_eq!(reply["code"], "storage-error", "{reply}");
    }
    db.execute_batch("DROP TRIGGER refused").unwrap();

    write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
    let listed = read_until(&mut peer, |frame| frame.get("reply").is_some());
    assert_eq!(listed["threads"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["threads"][0]["turns"], 1, "{listed}");
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");
    let (_, turn) = send(&mut peer, Some(&thread), "Second, again");
    assert_eq!(turn, 2);
    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(lever.log_text().contains(" error: storage: "), "{}", lever.log_text());
}

/// The memory a process holds, in KiB, as the kernel counts it.
fn resident_kib(pid: u32) -> usize {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kib| kib.parse().ok())
        .expect("VmRSS")
}

#[test]
fn many_requests_for_a_long_record_from_a_peer_that_reads_nothing_are_answered_as_it_reads() {
    const PIECE: usize = 60 * 1024;
    const TURNS: u64 = 24;
    const REQUESTS: usize = 64;
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [{ "match": "Say", "steps": [{ "kind": "text", "text": "x".repeat(PIECE) }] }] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut first = handshake(&lever.person);
    let mut thread: Option<String> = None;
    for _ in 0..TURNS {
        let (id, turn) = send(&mut first, thread.as_deref(), "Say a great deal");
        assert_eq!(turn_events(&mut first, &id, turn).last().unwrap()["event"], "done");
        thread = Some(id);
    }
    let thread = thread.unwrap();
    drop(first);

    let baseline = resident_kib(lever.pid());
    let mut peer = handshake(&lever.person);
    let request = encode_frame(&json!({ "op": "resume", "thread": thread }));
    peer.write_all(&request.repeat(REQUESTS)).unwrap();
    peer.shutdown(std::net::Shutdown::Write).unwrap();
    std::thread::sleep(Duration::from_millis(500));

    let grown = resident_kib(lever.pid()).saturating_sub(baseline);
    assert!(
        grown < 16 * 1024,
        "Lever grew by {grown} KiB for a peer that reads nothing"
    );

    for n in 0..REQUESTS {
        let reply = read_frame(&mut peer).unwrap_or_else(|err| panic!("reply {n} was lost: {err}"));
        assert_eq!(reply["reply"], "resumed", "reply {n}");
        let length = serde_json::to_vec(&reply).unwrap().len();
        assert!(length > 900 * 1024, "reply {n} is {length} bytes");
    }
    assert_closed_without_reply(peer);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_writes_a_line_with_no_end_is_stopped_and_its_turn_interrupted() {
    const MAX_LINE: usize = 16 * 1024 * 1024;
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "Flood",
                    "steps": [
                        { "kind": "text", "text": "Before." },
                        { "kind": "flood", "bytes": MAX_LINE + 1024 * 1024 }
                    ],
                    "stall": true
                },
                {
                    "match": "To the brim",
                    "steps": [
                        { "kind": "flood", "bytes": MAX_LINE },
                        { "kind": "pause_ms", "ms": 400 },
                        { "kind": "text", "text": "After." }
                    ],
                    "stall": true
                }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let stopped_for_it = |lever: &RunningLever| {
        lever
            .log_text()
            .matches("was stopped: it wrote a line longer than 16 MiB")
            .count()
    };

    let baseline = resident_kib(lever.pid());
    let (thread, turn) = send(&mut peer, None, "Flood");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&events), "Before.");
    assert_eq!(events.last().unwrap()["event"], "interrupted", "{events:?}");
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], false);
    let grown = resident_kib(lever.pid()).saturating_sub(baseline);
    assert!(grown < 12 * 1024, "Lever kept the line: it grew by {grown} KiB");
    assert_eq!(stopped_for_it(&lever), 1, "{}", lever.log_text());

    let (thread, turn) = send(&mut peer, None, "To the brim");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "interrupted", "{events:?}");
    assert_eq!(stopped_for_it(&lever), 2, "{}", lever.log_text());

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn large_event_peer(socket: &Path) -> UnixStream {
    let peer = handshake(socket);
    peer.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    peer
}

#[test]
fn one_event_longer_than_the_backlog_reaches_a_peer_that_reads() {
    const LONG: usize = 5 * 1024 * 1024;
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [{ "steps": [{ "kind": "text", "text": "x".repeat(LONG) }] }] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = large_event_peer(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Say it all at once");

    let mut text_events = 0;
    loop {
        let frame = read_frame_up_to(&mut peer, 2 * LONG).expect("read a complete event from Lever");
        if frame["event"] == "text" {
            let text = frame["text"].as_str().unwrap();
            assert_eq!(text.len(), LONG);
            assert!(text.bytes().all(|byte| byte == b'x'));
            text_events += 1;
        }
        if frame["event"] == "done" {
            assert_eq!(
                (frame["thread"].as_str(), frame["turn"].as_u64()),
                (Some(&*thread), Some(turn))
            );
            break;
        }
    }
    assert_eq!(text_events, 1);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    assert!(!lever.log_text().contains("events unread"), "{}", lever.log_text());
}

#[test]
fn a_session_the_record_did_not_take_is_not_used() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "session_prefix": "acp-twice-",
            "turns": [
                { "match": "restart the harness", "crash": true },
                { "match": "A one", "steps": [{ "kind": "text", "text": "A1." }] },
                { "match": "A two", "steps": [{ "kind": "text", "text": "A2." }] },
                { "match": "B unsaved", "steps": [{ "kind": "text", "text": "Never." }] },
                { "match": "B saved", "steps": [{ "kind": "text", "text": "B1." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);
    let (a, turn) = send(&mut peer, None, "A one");
    assert_eq!(text_of(&turn_events(&mut peer, &a, turn)), "A1.");
    end_thread_harness(&mut peer, &a);

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF harness_session_id ON threads");
    let (b, turn) = send(&mut peer, None, "B unsaved");
    let end = turn_events(&mut peer, &b, turn).pop().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], "Lever could not save this thread's session.");
    db.execute_batch("DROP TRIGGER refused").unwrap();
    assert!(!std::fs::read_to_string(&rpc_log).unwrap().contains("B unsaved"));

    let (_, turn) = send(&mut peer, Some(&b), "B saved");
    assert_eq!(text_of(&turn_events(&mut peer, &b, turn)), "B1.");
    end_thread_harness(&mut peer, &b);
    let (_, turn) = send(&mut peer, Some(&a), "A two");
    let events = turn_events(&mut peer, &a, turn);
    assert_eq!(text_of(&events), "A2.", "{events:?}");
    let note = events.iter().find(|event| event["event"] == "note").expect("a note");
    assert!(
        note["text"].as_str().unwrap().contains("began a new one"),
        "the thread must not load a session the record did not settle: {note}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_whose_end_waits_to_be_saved_has_ended_for_whoever_asks() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [{ "steps": [{ "kind": "text", "text": "Waiting" }], "stall": true }] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Wait");
    read_until(&mut peer, |frame| frame["event"] == "text");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF state ON turns");
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": turn })).unwrap();
    assert_eq!(turn_events(&mut peer, &thread, turn).pop().unwrap()["event"], "stopped");

    let mut late = handshake(&lever.person);
    let record = resume(&mut late, &thread);
    assert_eq!(record["turns"][0]["state"], "stopped", "{record}");
    assert_eq!(record["working"], false, "{record}");
    write_frame(&mut late, &json!({ "op": "list" })).unwrap();
    let listed = read_frame(&mut late).unwrap();
    assert_eq!(listed["threads"][0]["state"], "stopped", "{listed}");
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");

    write_frame(&mut late, &json!({ "op": "send", "thread": thread, "text": "Go on" })).unwrap();
    let refused = read_frame(&mut late).unwrap();
    assert_eq!(refused["code"], "storage-error", "{refused}");
    assert_eq!(
        refused["message"],
        "Lever is still saving how this thread's last turn ended."
    );

    db.execute_batch("DROP TRIGGER refused").unwrap();
    let (_, turn) = send(&mut late, Some(&thread), "Go on");
    assert_eq!(turn, 2);
    assert_eq!(turn_events(&mut late, &thread, turn).pop().unwrap()["event"], "done");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_peer_that_sends_and_resumes_at_once_is_told_of_the_new_turn_once() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({ "turns": [] }));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "One");
    turn_events(&mut peer, &thread, turn);

    let mut both = encode_frame(&json!({ "op": "send", "thread": thread, "text": "Two" }));
    both.extend(encode_frame(&json!({ "op": "resume", "thread": thread })));
    peer.write_all(&both).unwrap();
    let mut frames = Vec::new();
    while !(frames.iter().any(|frame: &Value| frame["event"] == "done")
        && frames.iter().any(|frame| frame["reply"] == "resumed"))
    {
        frames.push(read_frame(&mut peer).unwrap());
    }

    let at = |found: &dyn Fn(&Value) -> bool| frames.iter().position(found);
    let messages = frames.iter().filter(|frame| frame["event"] == "message").count();
    let message = at(&|frame| frame["event"] == "message").expect("the message");
    let record = at(&|frame| frame["reply"] == "resumed").expect("the record");
    assert_eq!(messages, 1, "{frames:?}");
    assert!(message < record, "the record came before the event it has: {frames:?}");
    assert_eq!(frames[record]["turns"][1]["message"], "Two", "{frames:?}");

    let after: String = text_of(&frames[record..]);
    let in_record = frames[record]["turns"][1]["answer"].as_str().unwrap();
    assert_eq!(format!("{in_record}{after}"), "stub echo: Two", "{frames:?}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_a_harness_says_when_it_cannot_start_is_the_persons_and_not_the_logs() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "initialize_error": { "code": -32000, "message": "HARNESS_DIAGNOSTIC\n2026 fake: line" } }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Hello");
    let end = turn_events(&mut peer, &thread, turn).pop().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], "HARNESS_DIAGNOSTIC\n2026 fake: line");

    let saved = resume(&mut peer, &thread);
    let turns = saved["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["turn"], turn);
    assert_eq!(turns[0]["message"], "Hello");
    assert_eq!(turns[0]["state"], "failed");
    assert_eq!(saved["working"], false);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let log = lever.log_text();
    assert!(log.contains(" error: the harness could not be initialized"), "{log}");
    assert!(
        !log.contains("HARNESS_DIAGNOSTIC") && !log.contains("fake: line"),
        "{log}"
    );
}

#[test]
fn a_session_with_no_id_is_no_session() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({ "session_id": "" }));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Hello");
    let end = turn_events(&mut peer, &thread, turn).pop().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], "The harness could not start a thread.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_option_given_twice_is_refused() {
    let given_twice = Command::new(BIN)
        .args([
            "--state",
            "/nonexistent",
            "--surface-socket",
            "/nonexistent/s",
            "--shell-uid",
            "1",
        ])
        .args(["--person-socket", "/nonexistent/p", "--person-uid", "1"])
        .args(["--idle-timeout-ms", "1000", "--idle-timeout-ms", "2000"])
        .output()
        .unwrap();
    assert_eq!(given_twice.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&given_twice.stderr).starts_with("usage: crowbar-lever"));
}

#[test]
fn a_long_event_a_peer_has_read_gives_it_no_more_room_to_fall_behind() {
    const MIB: usize = 1024 * 1024;
    let dir = TempDir::new();
    let go = dir.0.join("go");
    let short = || json!({ "kind": "text", "text": "y".repeat(MIB) });
    let mut steps = vec![json!({ "kind": "text", "text": "x".repeat(6 * MIB) })];
    steps.extend((0..3).map(|_| short()));
    steps.push(json!({ "kind": "await_file", "path": go }));
    steps.extend((0..4).map(|_| short()));
    let script = write_script(&dir.0, &json!({ "turns": [{ "steps": steps }] }));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let closed = |lever: &RunningLever| {
        lever
            .log_text()
            .contains("connection: closed, the person left more than 4 MiB of events unread")
    };

    // Within 4 MiB over the longest queued event (6 MiB), so Lever keeps the peer.
    let mut peer = large_event_peer(&lever.person);
    send(&mut peer, None, "Say a great deal");
    std::thread::sleep(Duration::from_millis(700));
    assert!(!closed(&lever), "{}", lever.log_text());

    loop {
        let frame = read_frame_up_to(&mut peer, 8 * MIB).unwrap();
        if frame["event"] == "text" {
            assert_eq!(frame["text"].as_str().unwrap().len(), 6 * MIB);
            break;
        }
    }
    std::fs::write(&go, "").unwrap();

    // Once 6 MiB is read, 7 MiB of 1 MiB events exceeds 4 MiB over the new longest (1 MiB).
    wait_until("the peer that stopped reading to be closed", || closed(&lever));

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_a_peer_sent_before_it_went_is_carried_out() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({ "turns": [] }));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);

    // Longer than a single read chunk so part remains unread when the peer closes.
    let second = format!("second {}", "x".repeat(12 * 1024));
    let mut all = encode_frame(&json!({ "version": 1 }));
    all.extend(encode_frame(&json!({ "op": "send", "text": "first", "cwd": "/tmp" })));
    all.extend(encode_frame(&json!({ "op": "send", "text": second, "cwd": "/tmp" })));
    let mut gone = connect(&lever.person);
    gone.write_all(&all).unwrap();
    drop(gone);

    let mut peer = handshake(&lever.person);
    wait_until("both threads to be done", || {
        write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
        let listed = read_frame(&mut peer).unwrap();
        let threads = listed["threads"].as_array().unwrap();
        threads.len() == 2 && threads.iter().all(|thread| thread["state"] == "done")
    });

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_started_again_has_the_ids_of_earlier_acts_taken_out_of_what_it_says() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "restart the harness", "crash": true },
                {
                    "match": "Act",
                    "steps": [
                        { "kind": "act", "id": "acp-earlier-call-7", "title": "Look", "status": "completed" },
                        { "kind": "text", "text": "Looked." }
                    ]
                },
                { "match": "Fail", "error": { "code": -32000, "message": "Could not go on from acp-earlier-call-7." } }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Act");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Looked.");
    end_thread_harness(&mut peer, &thread);

    let (_, turn) = send(&mut peer, Some(&thread), "Fail");
    let end = turn_events(&mut peer, &thread, turn).pop().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], "Could not go on from [redacted].");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][2]["error"], "Could not go on from [redacted].");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_first_message_before_any_model_is_known_fails_and_leaves_no_thread() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "no_models_when_free_disabled": true,
            "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default_model": "stub/stub-1",
            "turns": [{ "steps": [{ "kind": "text", "text": "on {model}" }] }]
        }),
    );
    let stub = Stub::opencode(&script);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);

    let (tid, turn) = send(&mut peer, None, "hello");
    let ended = turn_events(&mut peer, &tid, turn);
    let failed = ended.last().unwrap();
    assert_eq!(failed["event"], "failed", "{failed}");
    assert!(
        failed["message"].as_str().unwrap().contains("No Model is available"),
        "{failed}"
    );
    let deleted = read_until(&mut peer, |f| f["event"] == "deleted");
    assert_eq!(deleted["thread"], tid);
    assert!(
        deleted["warning"]
            .as_str()
            .unwrap_or_default()
            .contains("No Model is available"),
        "{deleted}"
    );

    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(list["threads"], json!([]), "{list}");

    let models = ask_lever(&mut peer, json!({ "op": "models" }));
    assert_eq!(models["models"], json!([]), "{models}");
    let refused = ask_lever(&mut peer, json!({ "op": "send", "text": "hello" }));
    assert_eq!(refused["code"], "no-model", "{refused}");
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(list["threads"], json!([]), "{list}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn harness_env_disables_autoupdate_and_free_models_until_chosen_and_selects_models() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "no_models_when_free_disabled": true,
            "models": [
                { "id": "stub/stub-1", "name": "Stub One" },
                { "id": "stub/stub-2", "name": "Stub Two" }
            ],
            "default_model": "stub/stub-1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "first on {model}" }] },
                { "steps": [{ "kind": "text", "text": "second on {model}" }] },
                { "steps": [{ "kind": "text", "text": "restarted on {model}" }] }
            ]
        }),
    );
    let env_out = dir.0.join("env.json");
    let stub = Stub::opencode(&script)
        .capture_env(&env_out)
        .env("OPENCODE_DISABLE_MODELS_FETCH", "1");

    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    let status = read_frame(&mut peer).unwrap();
    assert_eq!(status["harness_started"], false);
    assert_eq!(status["free_hosted_models"], false);
    assert!(!env_out.exists(), "idle Lever must not start the harness");

    write_frame(&mut peer, &json!({ "op": "models" })).unwrap();
    let models = read_frame(&mut peer).unwrap();
    assert_eq!(models["reply"], "models");
    assert_eq!(models["supported"], true);
    assert_eq!(models["models"], json!([]));
    assert_eq!(models["free_hosted_models"], false);

    let env1: Value = serde_json::from_str(&std::fs::read_to_string(&env_out).unwrap()).unwrap();
    assert_eq!(env1["OPENCODE_DISABLE_FREE_MODELS"], "1");
    assert_eq!(env1["OPENCODE_DISABLE_MODELS_FETCH"], "1");
    let cfg1: Value = serde_json::from_str(env1["OPENCODE_CONFIG_CONTENT"].as_str().unwrap()).unwrap();
    assert_eq!(cfg1["update"], "disable");

    write_frame(&mut peer, &json!({ "op": "send", "text": "Hello" })).unwrap();
    let refused = read_frame(&mut peer).unwrap();
    assert_eq!(refused["reply"], "error");
    assert_eq!(refused["code"], "no-model");
    assert!(refused["message"].as_str().unwrap().contains("No Model is available"));

    write_frame(&mut peer, &json!({ "op": "set-free-models", "enabled": true })).unwrap();
    let toggled = read_frame(&mut peer).unwrap();
    assert_eq!(
        toggled,
        json!({ "reply": "free-models", "instance": "opencode", "enabled": true, "models_chosen": true })
    );

    write_frame(&mut peer, &json!({ "op": "models" })).unwrap();
    let models = read_frame(&mut peer).unwrap();
    assert_eq!(models["free_hosted_models"], true);
    assert_eq!(models["default"], "stub/stub-1");
    assert_eq!(models["models"].as_array().unwrap().len(), 2);

    let env2: Value = serde_json::from_str(&std::fs::read_to_string(&env_out).unwrap()).unwrap();
    assert!(env2["OPENCODE_DISABLE_FREE_MODELS"].is_null());
    let cfg2: Value = serde_json::from_str(env2["OPENCODE_CONFIG_CONTENT"].as_str().unwrap()).unwrap();
    assert_eq!(cfg2["update"], "disable");

    let (tid, turn1) = send(&mut peer, None, "one");
    let ev1 = turn_events(&mut peer, &tid, turn1);
    assert_eq!(text_of(&ev1), "first on stub/stub-1");

    write_frame(
        &mut peer,
        &json!({ "op": "set-model", "thread": tid, "model": "stub/missing" }),
    )
    .unwrap();
    let bad = read_frame(&mut peer).unwrap();
    assert_eq!(bad["reply"], "error");
    assert_eq!(bad["code"], "invalid-model");

    write_frame(
        &mut peer,
        &json!({ "op": "set-model", "thread": tid, "model": "stub/stub-2" }),
    )
    .unwrap();
    let set_ok = read_frame(&mut peer).unwrap();
    assert_eq!(
        set_ok,
        json!({ "reply": "model-set", "thread": tid, "model": "stub/stub-2" })
    );
    let (_, turn2) = send(&mut peer, Some(&tid), "two");
    let ev2 = turn_events(&mut peer, &tid, turn2);
    assert_eq!(text_of(&ev2), "second on stub/stub-2");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    drop(peer);

    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let rec = resume(&mut peer, &tid);
    assert_eq!(rec["model"], "stub/stub-2");
    let (_, turn3) = send(&mut peer, Some(&tid), "three");
    let ev3 = turn_events(&mut peer, &tid, turn3);
    assert_eq!(text_of(&ev3), "first on stub/stub-2");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn idle_lever_main_poll_loop_wakes_and_reconnects_after_fulcrum_restart() {
    use fulcrum_wire::protocol::{
        crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1},
        wayland::{wl_callback, wl_display, wl_registry},
    };
    use fulcrum_wire::{ArgReader, ArgWriter, Connection, Encode};
    use std::os::unix::net::UnixListener;

    let dir = TempDir::new();
    let uid = my_uid();
    let fulcrum_sock = dir.0.join("fulcrum-wl");
    let listener1 = UnixListener::bind(&fulcrum_sock).unwrap();
    listener1.set_nonblocking(true).unwrap();

    let extra: Vec<String> = vec!["--fulcrum-wayland-socket".into(), fulcrum_sock.to_str().unwrap().into()];
    let mut lever = RunningLever::start_with_extra(&dir.0, uid, uid, &extra);

    let accept_and_handshake = |listener: &UnixListener, label: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline, "timed out waiting for {label}");
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("{label} accept failed: {e}"),
            }
        };
        let mut conn = Connection::new(stream).unwrap();
        fn send(conn: &mut Connection, obj: u32, msg: impl Encode) {
            let mut w = ArgWriter::default();
            let op = msg.opcode();
            msg.encode(&mut w);
            let (bytes, fds) = w.finish(obj, op).unwrap();
            let _ = conn.queue(bytes, fds);
            let _ = conn.flush();
        }
        let mut reg_id = 0u32;
        let mut bound_mgr = false;
        while !bound_mgr {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out during {label} handshake"
            );
            if let Ok(Some(msg)) = conn.next_message() {
                let mut r = ArgReader::new(&msg.body, conn.fds());
                if msg.header.object == 1 {
                    match wl_display::Request::decode(msg.header.opcode, &mut r).unwrap() {
                        wl_display::Request::GetRegistry { registry } => {
                            reg_id = registry.0;
                            send(
                                &mut conn,
                                reg_id,
                                wl_registry::Event::Global {
                                    name: 1,
                                    interface: crowbar_agent_manager_v1::NAME.into(),
                                    version: 1,
                                },
                            );
                            send(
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
                            send(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                        }
                    }
                } else if msg.header.object == reg_id {
                    let wl_registry::Request::Bind { id, .. } =
                        wl_registry::Request::decode(msg.header.opcode, &mut r).unwrap();
                    if id.interface == crowbar_agent_manager_v1::NAME {
                        bound_mgr = true;
                    }
                }
                continue;
            }
            if conn.fill().unwrap() == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        conn
    };

    let conn1 = accept_and_handshake(&listener1, "initial Fulcrum connection");

    std::thread::sleep(Duration::from_millis(80));

    drop(conn1);
    drop(listener1);
    let _ = std::fs::remove_file(&fulcrum_sock);
    let listener2 = UnixListener::bind(&fulcrum_sock).unwrap();
    listener2.set_nonblocking(true).unwrap();

    let conn2 = accept_and_handshake(&listener2, "idle reconnect after Fulcrum restart");
    drop(conn2);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_record_longer_than_a_clients_largest_frame_is_read_whole_in_parts_newest_first() {
    const SHORT: usize = 60 * 1024;
    const TURNS: u64 = 72;
    const LONG_TURN: u64 = 30;
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [
            { "match": "Short", "steps": [{ "kind": "text", "text": "s".repeat(SHORT) }] },
            long_answer_turn("Long")
        ] }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let long_message = format!("Short {}", "m".repeat(100 * 1024));
    let mut thread: Option<String> = None;
    for n in 1..=TURNS {
        let text = match n {
            LONG_TURN => "Long".to_string(),
            2 => long_message.clone(),
            _ => format!("Short {n}"),
        };
        let (id, turn) = send(&mut peer, thread.as_deref(), &text);
        assert_eq!(turn, n);
        assert_eq!(turn_events(&mut peer, &id, turn).last().unwrap()["event"], "done");
        thread = Some(id);
    }
    let thread = thread.unwrap();
    drop(peer);

    let mut reader = handshake(&lever.surface);
    write_frame(&mut reader, &json!({ "op": "resume", "thread": thread })).unwrap();
    let resumed = read_sequenced_up_to(&mut reader, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(resumed["reply"], "resumed", "{resumed}");
    assert_eq!(resumed["more"], true);
    let mut turns: Vec<Value> = resumed["turns"].as_array().unwrap().clone();
    assert_eq!(turns.last().unwrap()["turn"], TURNS, "the newest turns come first");
    let mut parts = 1;
    let mut more = true;
    while more {
        let before = turns[0]["turn"].as_u64().unwrap();
        write_frame(
            &mut reader,
            &json!({ "op": "read-turns", "thread": thread, "before": before }),
        )
        .unwrap();
        let part = read_sequenced_up_to(&mut reader, DEFAULT_MAX_FRAME).unwrap();
        assert_eq!(part["reply"], "turns", "{part}");
        assert!(part["seq"].as_u64().unwrap() >= resumed["seq"].as_u64().unwrap());
        let mut older = part["turns"].as_array().unwrap().clone();
        assert!(!older.is_empty());
        assert_eq!(older.last().unwrap()["turn"], before - 1);
        older.append(&mut turns);
        turns = older;
        more = part["more"] == true;
        parts += 1;
    }
    assert!(parts > 4, "read in {parts} parts");
    assert_eq!(
        turns.iter().map(|t| t["turn"].as_u64().unwrap()).collect::<Vec<_>>(),
        (1..=TURNS).collect::<Vec<_>>()
    );

    let mut whole_bytes = 0;
    for turn in &turns {
        let number = turn["turn"].as_u64().unwrap();
        let mut message = turn["message"].as_str().unwrap().to_string();
        let mut answer = turn["answer"].as_str().unwrap().to_string();
        for cut in turn["cut"].as_array().into_iter().flatten() {
            let whole = read_whole_text(&mut reader, &thread, number, cut);
            assert_eq!(whole.len() as u64, cut["bytes"].as_u64().unwrap());
            match cut["text"].as_str() {
                Some("message") => message = whole,
                Some("answer") => answer = whole,
                other => panic!("an unexpected cut: {other:?}"),
            }
        }
        match number {
            LONG_TURN => assert_eq!(answer, "x".repeat(8 * 1024 * 1024)),
            _ => assert_eq!(answer, "s".repeat(SHORT)),
        }
        if number == 2 {
            assert_eq!(message, long_message);
        }
        whole_bytes += message.len() + answer.len();
    }
    assert!(whole_bytes > 3 * DEFAULT_MAX_FRAME, "the record is {whole_bytes} bytes");

    let mut ask = |request: Value| {
        write_frame(&mut reader, &request).unwrap();
        loop {
            let frame = read_sequenced_up_to(&mut reader, DEFAULT_MAX_FRAME).unwrap();
            if frame.get("reply").is_some() {
                break frame;
            }
        }
    };
    let past_the_end = ask(json!({ "op": "read-turns", "thread": thread, "before": TURNS + 1000 }));
    assert_eq!(past_the_end["reply"], "turns", "{past_the_end}");
    assert_eq!(past_the_end["turns"].as_array().unwrap().last().unwrap()["turn"], TURNS);
    assert_eq!(past_the_end["more"], true);
    let none_older = ask(json!({ "op": "read-turns", "thread": thread, "before": 1 }));
    assert_eq!(none_older["turns"], json!([]), "{none_older}");
    assert_eq!(none_older.get("more"), None, "{none_older}");
    for (request, code) in [
        (
            json!({ "op": "read-turns", "thread": "t-000000000000", "before": 3 }),
            "no-thread",
        ),
        (
            json!({ "op": "read-text", "thread": "t-000000000000", "turn": 1, "text": "answer" }),
            "no-thread",
        ),
        (
            json!({ "op": "read-text", "thread": thread, "turn": TURNS + 1, "text": "answer" }),
            "invalid-request",
        ),
        (
            json!({ "op": "read-text", "thread": thread, "turn": 1, "text": "act", "act": "act-none" }),
            "invalid-request",
        ),
        (
            json!({ "op": "read-text", "thread": thread, "turn": 1, "text": "answer", "offset": SHORT + 1 }),
            "invalid-request",
        ),
    ] {
        let refused = ask(request.clone());
        assert_eq!(refused["reply"], "error", "{request} gave {refused}");
        assert_eq!(refused["code"], code, "{request} gave {refused}");
    }

    let resumed_seq = resumed["seq"].as_u64().unwrap();
    let (_, turn) = send(&mut handshake(&lever.person), Some(&thread), "Short again");
    let event = loop {
        let frame = read_sequenced_up_to(&mut reader, DEFAULT_MAX_FRAME).unwrap();
        if frame["event"] == "message" && frame["turn"] == turn {
            break frame;
        }
    };
    assert!(event["seq"].as_u64().unwrap() > resumed_seq, "{event}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_a_harness_wrote_before_it_exited_is_shown_in_its_thread_and_not_logged() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "fall over", "crash": true, "stderr": "Error: no provider is configured\n" }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "fall over");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "interrupted", "{events:?}");
    let note = events.iter().find(|event| event["event"] == "note").expect("a note");
    assert_eq!(
        note["text"], "The harness ended. The last it wrote:\nError: no provider is configured",
        "{note}"
    );
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["notes"][0]["text"], note["text"], "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let logged = lever.log_text();
    assert!(logged.contains("bytes outside its protocol"), "{logged}");
    assert!(!logged.contains("no provider"), "{logged}");
}

#[test]
fn a_thread_whose_own_session_was_not_saved_once_loads_it_again() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "restart the harness", "crash": true },
                { "match": "A one", "steps": [{ "kind": "text", "text": "A1." }] },
                { "match": "A two", "steps": [{ "kind": "text", "text": "Never." }] },
                { "match": "A three", "steps": [{ "kind": "text", "text": "A3." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (a, turn) = send(&mut peer, None, "A one");
    assert_eq!(text_of(&turn_events(&mut peer, &a, turn)), "A1.");
    end_thread_harness(&mut peer, &a);

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF harness_session_id ON threads");
    let (_, turn) = send(&mut peer, Some(&a), "A two");
    let end = turn_events(&mut peer, &a, turn).pop().unwrap();
    assert_eq!(end["event"], "failed", "{end}");
    db.execute_batch("DROP TRIGGER refused").unwrap();

    let (_, turn) = send(&mut peer, Some(&a), "A three");
    let events = turn_events(&mut peer, &a, turn);
    assert_eq!(text_of(&events), "A3.", "{events:?}");
    assert!(events.iter().all(|event| event["event"] != "note"), "{events:?}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn seed_task_history(lever: &RunningLever) {
    let mut db = rusqlite::Connection::open(lever.database()).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES
           ('parent','opencode','OpenCode','ask-first','Plan','/tmp',1,22), ('child','opencode','OpenCode','ask-first','Review','/tmp',2,3), ('busy','opencode','OpenCode','ask-first','Another','/tmp',3,4);
         INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at) VALUES
           ('child',1,'Private brief','Private answer','done',2,3),
           ('busy',1,'Private request','','working',3,NULL);",
    )
    .unwrap();
    for turn in 1..=22 {
        tx.execute(
            "INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
             VALUES ('parent',?1,'Question',?2,'done',?1,?1)",
            rusqlite::params![turn, "a".repeat(60 * 1024)],
        )
        .unwrap();
    }
    tx.execute_batch(
        "INSERT INTO task_groups (id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at) VALUES
           ('active','folder','parent',1,'a','hash',1), ('past','folder','parent',2,'b','hash',2), ('new','folder','parent',22,'c','hash',22);
         INSERT INTO tasks (id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,ended_at,child_thread,child_turn) VALUES
           ('live','high',0,1,0,'active',0,'one','test','/tmp','read-only','commands','working',3,NULL,'busy',1),
           ('sibling','high',0,1,0,'active',1,'two','test','/tmp','read-only','commands','refused',4,4,NULL,NULL),
           ('old','high',0,1,0,'past',0,'one','test','/tmp','read-only','commands','refused',4,4,NULL,NULL),
           ('check','high',0,1,0,'new',0,'one','test','/tmp','read-only','commands','done',2,3,'child',1);",
    ).unwrap();
    tx.commit().unwrap();
}

#[test]
fn task_links_survive_paging_and_reconnect_with_bounded_excerpt_only() {
    let dir = TempDir::new();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    seed_task_history(&lever);
    let mut parent = handshake(&lever.surface);
    let newest = resume(&mut parent, "parent");
    assert_eq!(newest["more"], true);
    let recent = newest["turns"].as_array().unwrap().last().unwrap();
    assert_eq!(recent["tasks"][0]["id"], "check");
    assert_eq!(recent["tasks"][0]["child"], json!({"thread":"child","turn":1}));
    assert_eq!(recent["tasks"][0]["excerpt"], "Private answer");
    let earlier = newest["earlier_tasks"].as_array().unwrap();
    assert_eq!(earlier.len(), 2);
    assert_eq!(earlier[0]["id"], "live");
    assert_eq!(earlier[1]["id"], "sibling");
    assert!(!newest.to_string().contains("Private brief"));
    assert!(!newest.to_string().contains("Private request"));
    let older = ask_lever(
        &mut parent,
        json!({
            "op":"read-turns", "thread":"parent", "before":newest["turns"][0]["turn"]
        }),
    );
    assert_eq!(older["turns"][0]["tasks"], newest["earlier_tasks"]);
    assert_eq!(older["turns"][1]["tasks"][0]["id"], "old");
    assert!(!older.to_string().contains("Private"));

    let origin =
        json!({"access":"commands","mode":"ask-first","thread":"parent","turn":22,"group":"new","task":"check"});
    let mut child = handshake(&lever.person);
    assert_eq!(resume(&mut child, "child")["parent"], origin);
    let mut watcher = handshake(&lever.surface);
    let list = ask_lever(&mut watcher, json!({"op":"list","watch":true}));
    let listed = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == "child")
        .unwrap();
    assert_eq!(listed["parent"], origin);
    assert!(!list.to_string().contains("Private"));
    assert!(!list.to_string().contains("tasks"));

    let reply = ask_lever(&mut child, json!({"op":"delete","thread":"child"}));
    assert_eq!(reply["reply"], "deleted", "{reply}");
    let event = read_sequenced_up_to(&mut parent, DEFAULT_MAX_FRAME).unwrap();
    assert_eq!(event["event"], "task");
    assert_eq!(event["thread"], "parent");
    assert_eq!(event["task"]["id"], "check");
    assert!(event["task"].get("child").is_none());
    assert!(event["seq"].as_u64().unwrap() > newest["seq"].as_u64().unwrap());
    assert!(!event.to_string().contains("Private"));
    let update = read_frame(&mut watcher).unwrap();
    assert_eq!(update["event"], "thread-changes");
    assert!(!update.to_string().contains("Private"));
    assert!(!update.to_string().contains("tasks"));
    drop(parent);
    let fresh = resume(&mut handshake(&lever.person), "parent");
    assert_eq!(fresh["earlier_tasks"], newest["earlier_tasks"]);
    assert_eq!(
        fresh["turns"].as_array().unwrap().last().unwrap()["tasks"],
        json!([event["task"]])
    );
    lever.kill_and_wait();
}

#[test]
fn one_thread_change_sends_one_summary_to_each_watcher_and_deletion_sends_only_the_id() {
    let dir = TempDir::new();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "WITH RECURSIVE numbers(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM numbers WHERE n<500)
         INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,archived)
         SELECT 'book-' || n,'opencode','OpenCode','ask-first','Book','/tmp',1,2,n%5=0 FROM numbers;
         INSERT INTO turns (thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT id,1,'Question','Answer','done',1,2 FROM threads;",
    )
    .unwrap();
    let mut watchers = [handshake(&lever.person), handshake(&lever.surface)];
    for peer in &mut watchers {
        let list = ask_lever(peer, json!({"op":"list","watch":true}));
        assert_eq!(list["threads"].as_array().unwrap().len(), 500);
        assert_eq!(list["threads"][0]["thread"], "book-500");
    }
    let mut writer = handshake(&lever.person);
    for op in ["mark-unread", "seen", "archive", "delete"] {
        let reply = ask_lever(&mut writer, json!({"op":op,"thread":"book-27"}));
        assert!(
            matches!(reply["reply"].as_str(), Some("ok" | "archived" | "deleted")),
            "{reply}"
        );
        let [one, two] = watchers.each_mut().map(|peer| read_frame(peer).unwrap());
        assert_eq!(one, two);
        let rows = one["threads"].as_array().unwrap();
        assert_eq!(rows.len(), usize::from(op != "delete"));
        assert_eq!(one["event"], "thread-changes");
        if op == "delete" {
            assert_eq!(one["removed"], json!(["book-27"]));
        } else {
            assert_eq!(rows[0]["thread"], "book-27");
            assert_eq!(rows[0]["unread"] == true, op == "mark-unread");
            assert_eq!(rows[0]["archived"], op == "archive");
        }
    }
    let mut again = handshake(&lever.surface);
    let fresh = ask_lever(&mut again, json!({"op":"list","watch":true}));
    let rows = fresh["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 499);
    assert!(!rows.iter().any(|t| t["thread"] == "book-27"));
    lever.kill_and_wait();
}

fn list_after_a_missed_change() -> Value {
    let dir = TempDir::new();
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    seed_task_history(&lever);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let mut watchers = [handshake(&lever.person), handshake(&lever.surface)];
    for peer in &mut watchers {
        assert_eq!(ask_lever(peer, json!({"op":"list","watch":true}))["reply"], "list");
    }
    let mut rewatch = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut rewatch, json!({"op":"list","watch":true}))["reply"],
        "list"
    );
    let mut writer = handshake(&lever.person);
    db.execute_batch("ALTER TABLE promotions RENAME TO missing_promotions")
        .unwrap();
    assert_eq!(
        ask_lever(&mut writer, json!({"op":"mark-unread","thread":"parent"}))["reply"],
        "ok"
    );
    assert_eq!(ask_lever(&mut writer, json!({"op":"status"}))["reply"], "status");
    db.execute_batch("ALTER TABLE missing_promotions RENAME TO promotions")
        .unwrap();
    let refreshed = ask_lever(&mut rewatch, json!({"op":"list","watch":true}));
    assert_eq!(refreshed["reply"], "list");
    let mut current = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut current, json!({"op":"list","watch":true}))["reply"],
        "list"
    );
    assert_eq!(
        ask_lever(&mut writer, json!({"op":"mark-unread","thread":"child"}))["reply"],
        "ok"
    );
    let [one, two] = watchers.each_mut().map(|peer| read_frame(peer).unwrap());
    assert_eq!(one["event"], "threads");
    assert_eq!(one, two);
    let change = read_frame(&mut current).unwrap();
    assert_eq!(read_frame(&mut rewatch).unwrap(), change);
    assert_eq!(change["event"], "thread-changes");
    assert_eq!(change["threads"].as_array().unwrap().len(), 1);
    assert_eq!(change["threads"][0]["thread"], "child");
    let mut again = handshake(&lever.surface);
    let fresh = ask_lever(&mut again, json!({"op":"list","watch":true}));
    let rows = fresh["threads"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(one["threads"], fresh["threads"]);
    assert_eq!(rows.iter().filter(|row| row["unread"] == true).count(), 2);
    lever.kill_and_wait();
    one
}

#[test]
fn a_replacement_list_reports_only_work_that_finished_while_each_peer_watched() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns":[{"steps":[{"kind":"text","text":"Done."}]}]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let watch = || {
        let mut peer = handshake(&lever.surface);
        assert_eq!(ask_lever(&mut peer, json!({"op":"list","watch":true}))["reply"], "list");
        peer
    };
    let mut first = watch();
    db.execute_batch(
        "CREATE TRIGGER unreadable_summary AFTER INSERT ON threads
         BEGIN UPDATE threads SET created_at=X'00' WHERE id=NEW.id; END;",
    )
    .unwrap();
    let mut writer = handshake(&lever.person);
    let (thread, turn) = send(&mut writer, None, "Finish");
    assert_eq!(turn_events(&mut writer, &thread, turn).last().unwrap()["event"], "done");
    assert_eq!(ask_lever(&mut writer, json!({"op":"status"}))["reply"], "status");
    db.execute_batch("DROP TRIGGER unreadable_summary; UPDATE threads SET created_at=1;")
        .unwrap();
    let mut second = watch();
    db.execute_batch("UPDATE threads SET created_at=X'00'").unwrap();
    assert_eq!(
        ask_lever(&mut writer, json!({"op":"seen","thread":thread}))["reply"],
        "ok"
    );
    assert_eq!(ask_lever(&mut writer, json!({"op":"status"}))["reply"], "status");
    db.execute_batch("UPDATE threads SET created_at=1").unwrap();
    assert_eq!(
        ask_lever(&mut writer, json!({"op":"mark-unread","thread":thread}))["reply"],
        "ok"
    );
    let one = read_frame(&mut first).unwrap();
    let two = read_frame(&mut second).unwrap();
    assert_eq!(one["event"], "threads", "{one}");
    assert_eq!(two["event"], "threads", "{two}");
    assert_eq!(one["threads"], two["threads"]);
    assert_eq!(one["finished"], true);
    assert_eq!(two["finished"], false);
    lever.kill_and_wait();
}

#[test]
fn children_that_end_do_not_cost_lever_its_connection_to_fulcrum() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({ "turns": [] }));
    let fulcrum = common::fake_fulcrum::FakeFulcrum::start(&dir.0, Vec::new());
    let lever = Stub::new(&script)
        .lever_args(&["--fulcrum-wayland-socket", fulcrum.socket.to_str().unwrap()])
        .start(&dir.0, my_uid());
    fulcrum.wait_manager_told();
    let connections = || fulcrum.state.lock().unwrap().manager_connections;
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end && connections() == 1 {
        for _ in 0..100 {
            lever.signal(libc::SIGCHLD);
        }
    }
    let mut peer = handshake(&lever.person);
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    read_until(&mut peer, |frame| frame["reply"] == "status");
    assert_eq!(connections(), 1);
}

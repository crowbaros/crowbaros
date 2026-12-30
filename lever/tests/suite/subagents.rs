//! Subagents, harness-started turns, held stops, nested subagents, mode settling, and subagent-request prompt holds.

use crate::common;

use common::*;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[test]
fn subagent_outlives_turn_raises_request_keeps_harness_alive_and_hides_harness_names() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [
                    {
                        "kind": "subagent_start",
                        "id": "ses_child_secret_99",
                        "title": "Check secrets",
                        "prompt": "Read .env and report"
                    },
                    { "kind": "text", "text": "Handed off to a subagent." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 550 },
                    {
                        "kind": "subagent_act",
                        "subagent": "ses_child_secret_99",
                        "id": "call_ls_1",
                        "tool_kind": "read",
                        "title": "List folder",
                        "status": "completed",
                        "content": ".env"
                    },
                    {
                        "kind": "subagent_ask",
                        "subagent": "ses_child_secret_99",
                        "id": "call_env_1",
                        "tool_kind": "read",
                        "title": "Read /tmp/.env",
                        "raw_input": { "path": "/tmp/.env" },
                        "output": "API_MODE=ok"
                    },
                    {
                        "kind": "subagent_text",
                        "subagent": "ses_child_secret_99",
                        "text": "Found API_MODE=ok."
                    },
                    {
                        "kind": "subagent_end",
                        "subagent": "ses_child_secret_99",
                        "status": "completed"
                    }
                ]
            }]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, Some(350));
    let mut watcher = handshake(&lever.surface);
    write_frame(&mut watcher, &json!({ "op": "watch" })).unwrap();
    assert_eq!(read_frame(&mut watcher).unwrap()["reply"], "activity");

    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Check the workspace");
    let mut seen_frames: Vec<Value> = Vec::new();
    let mut subagent_id: Option<String> = None;

    loop {
        let frame = read_frame(&mut peer).unwrap();
        seen_frames.push(frame.clone());
        if frame["event"] == "subagent" {
            subagent_id = frame["subagent"].as_str().map(str::to_string);
        }
        if frame["event"] == "done" && frame["thread"] == thread && frame["turn"] == turn {
            break;
        }
    }
    let sub_id = subagent_id.expect("subagent event before turn ended");
    assert!(sub_id.starts_with("sub-"), "expected Lever sub-... id, got {sub_id}");

    std::thread::sleep(Duration::from_millis(450));

    let mut inspector = handshake(&lever.person);
    write_frame(&mut inspector, &json!({ "op": "status" })).unwrap();
    let status = read_frame(&mut inspector).unwrap();
    assert_eq!(
        status["harness_started"], true,
        "harness must stay running while subagent works past idle timeout"
    );

    write_frame(&mut inspector, &json!({ "op": "list" })).unwrap();
    let listed = read_frame(&mut inspector).unwrap();
    seen_frames.push(listed.clone());
    let threads = listed["threads"].as_array().unwrap();
    assert_eq!(
        threads.len(),
        1,
        "subagent session must never be listed as a thread: {listed}"
    );
    assert_eq!(threads[0]["thread"], thread);
    assert_eq!(threads[0]["working"], true);
    assert_eq!(threads[0]["state"], "working");
    assert_eq!(threads[0]["subagents"], 1);

    let req = loop {
        let frame = read_frame(&mut peer).unwrap();
        seen_frames.push(frame.clone());
        if frame["event"] == "request" && frame["state"] == "waiting" {
            break frame;
        }
    };
    assert_eq!(req["thread"], thread);
    assert_eq!(req["turn"], turn);
    assert_eq!(req["subagent"], sub_id);
    assert_eq!(
        req["title"], "Read /tmp/.env",
        "child title prefix must be stripped: {req}"
    );
    let req_id = req["request"].as_str().unwrap().to_string();

    let waiting_activity = read_until(&mut watcher, |v| {
        v["event"] == "activity" && v["waiting"].as_array().is_some_and(|w| w.iter().any(|t| t == &thread))
    });
    assert!(
        waiting_activity["working"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == &thread),
        "{waiting_activity}"
    );

    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": thread, "request": req_id, "answer": "once" }),
    )
    .unwrap();
    let ans_reply = read_until(&mut peer, |v| v.get("reply").is_some());
    assert_eq!(ans_reply["reply"], "ok", "{ans_reply}");

    let sub_done = loop {
        let frame = read_frame(&mut peer).unwrap();
        seen_frames.push(frame.clone());
        if frame["event"] == "subagent" && frame["state"] == "done" {
            break frame;
        }
    };
    assert_eq!(sub_done["subagent"], sub_id);

    let clear = read_until(&mut watcher, |v| {
        v["event"] == "activity"
            && v["working"].as_array().is_some_and(Vec::is_empty)
            && v["waiting"].as_array().is_some_and(Vec::is_empty)
    });
    assert_eq!(clear["working"], json!([]));

    let rec = resume(&mut inspector, &thread);
    seen_frames.push(rec.clone());
    assert_eq!(rec["working"], false);
    assert_eq!(
        rec["turns"][0]["acts"].as_array().unwrap().len(),
        0,
        "OpenCode subagent wrapper must not appear as parent act: {rec}"
    );
    let subs = rec["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(subs.len(), 1, "{rec}");
    let sub = &subs[0];
    assert_eq!(sub["subagent"], sub_id);
    assert_eq!(sub["title"], "Check secrets");
    assert_eq!(sub["state"], "done");
    assert_eq!(
        sub["messages"],
        json!([
            { "role": "prompt", "text": "Read .env and report", "order": 0 },
            { "role": "answer", "text": "Found API_MODE=ok.", "order": 3 }
        ])
    );
    let sub_acts = sub["acts"].as_array().unwrap();
    assert_eq!(sub_acts.len(), 2, "{sub}");
    assert_eq!(sub_acts[0]["title"], "List folder");
    assert_eq!(sub_acts[1]["title"], "Read /tmp/.env");
    assert_eq!(sub_acts[1]["state"], "done");
    assert_eq!(rec["turns"][0]["requests"][0]["subagent"], sub_id);
    assert_eq!(rec["turns"][0]["requests"][0]["state"], "answered");
    assert_eq!(rec["turns"][0]["requests"][0]["answer"], "once");

    for frame in &seen_frames {
        let raw = frame.to_string();
        for forbidden in [
            "ses_child_secret_99",
            "opencode/",
            "childSessionId",
            "sessionID",
            "call_env_1",
            "call_ls_1",
        ] {
            assert!(
                !raw.contains(forbidden),
                "harness identifier {forbidden:?} leaked onto Lever socket: {raw}"
            );
        }
    }

    wait_until("idle harness to stop after subagent ends", || {
        write_frame(&mut inspector, &json!({ "op": "status" })).unwrap();
        read_frame(&mut inspector).unwrap()["harness_started"] == false
    });

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn acp_v1_subagent_works_and_stop_cancels_subagent_outliving_its_turn() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    {
                        "kind": "subagent_start",
                        "id": "acp-child-42",
                        "title": "Audit tree",
                        "prompt": "Check every file",
                        "protocol": "acp"
                    },
                    { "kind": "text", "text": "Running in background." }
                ],
                "after": [
                    {
                        "kind": "subagent_act",
                        "subagent": "acp-child-42",
                        "id": "child-act-1",
                        "tool_kind": "search",
                        "title": "Search repo",
                        "status": "completed",
                        "content": "3 matches",
                        "protocol": "acp"
                    },
                    {
                        "kind": "subagent_text",
                        "subagent": "acp-child-42",
                        "text": "Partial findings.",
                        "protocol": "acp"
                    },
                    {
                        "kind": "subagent_stall",
                        "subagent": "acp-child-42",
                        "protocol": "acp"
                    }
                ]
            }]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Audit");

    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    read_until(&mut peer, |v| v["event"] == "subagent-text");

    let mut inspector = handshake(&lever.person);
    let rec = resume(&mut inspector, &thread);
    assert_eq!(rec["working"], true);
    assert_eq!(rec["turns"][0]["subagents"][0]["state"], "working");

    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread })).unwrap();
    let stopped_sub = read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
    assert_eq!(stopped_sub["title"], "Audit tree");

    let rec2 = resume(&mut inspector, &thread);
    assert_eq!(rec2["working"], false);
    assert_eq!(rec2["turns"][0]["subagents"][0]["state"], "stopped");
    assert_eq!(
        rec2["turns"][0]["subagents"][0]["messages"],
        json!([
            { "role": "prompt", "text": "Check every file", "order": 0 },
            { "role": "answer", "text": "Partial findings.", "order": 2 }
        ])
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn lever_restart_marks_working_subagent_interrupted_and_withdraws_its_request() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    {
                        "kind": "subagent_start",
                        "id": "ses_sub_restart_1",
                        "title": "Long check"
                    },
                    { "kind": "text", "text": "Started." }
                ],
                "after": [
                    {
                        "kind": "subagent_ask",
                        "subagent": "ses_sub_restart_1",
                        "id": "call_wait_1",
                        "tool_kind": "execute",
                        "title": "uname -a",
                        "raw_input": { "command": "uname -a" }
                    },
                    {
                        "kind": "subagent_stall",
                        "subagent": "ses_sub_restart_1"
                    }
                ]
            }]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, _turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    drop(peer);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let mut lever2 = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer2 = handshake(&lever2.person);
    let rec = resume(&mut peer2, &thread);
    assert_eq!(rec["working"], false);
    assert_eq!(rec["turns"][0]["subagents"][0]["state"], "interrupted");
    assert_eq!(rec["turns"][0]["requests"][0]["state"], "withdrawn");

    lever2.signal(libc::SIGTERM);
    assert_eq!(lever2.wait().code(), Some(0));
}

#[test]
fn subagent_ending_withdraws_waiting_request_and_maps_cancelled_to_stopped() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    {
                        "kind": "subagent_start",
                        "id": "ses_sub_cancel_1",
                        "title": "Check tree"
                    },
                    { "kind": "text", "text": "Dispatched." }
                ],
                "after": [
                    {
                        "kind": "subagent_ask",
                        "subagent": "ses_sub_cancel_1",
                        "id": "call_cancel_1",
                        "tool_kind": "read",
                        "title": "Check tree: Read .env",
                        "raw_input": { "path": "/tmp/.env" },
                        "wait_for_answer": false
                    },
                    {
                        "kind": "pause_ms",
                        "ms": 150
                    },
                    {
                        "kind": "subagent_end",
                        "subagent": "ses_sub_cancel_1",
                        "status": "cancelled"
                    }
                ]
            }]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, Some(300));
    let mut peer = handshake(&lever.person);
    let (thread, _turn) = send(&mut peer, None, "Go");

    let req = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    let req_id = req["request"].as_str().unwrap().to_string();

    let withdrawn = read_until(&mut peer, |v| {
        v["event"] == "request" && v["request"] == req_id && v["state"] == "withdrawn"
    });
    assert_eq!(withdrawn["state"], "withdrawn");
    let ended = read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] != "working");
    assert_eq!(ended["state"], "stopped");

    let mut inspector = handshake(&lever.person);
    let rec = resume(&mut inspector, &thread);
    assert_eq!(rec["working"], false);
    assert_eq!(rec["turns"][0]["subagents"][0]["state"], "stopped");
    assert_eq!(rec["turns"][0]["requests"][0]["state"], "withdrawn");

    wait_until("idle harness stops after cancelled subagent", || {
        write_frame(&mut inspector, &json!({ "op": "status" })).unwrap();
        read_frame(&mut inspector).unwrap()["harness_started"] == false
    });

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_the_harness_says_after_a_subagent_reports_is_a_turn_of_its_own_that_ends_when_quiet() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_wake_1", "title": "Look around", "prompt": "Look around" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 100 },
                    { "kind": "subagent_text", "subagent": "ses_wake_1", "text": "Found it." },
                    { "kind": "subagent_end", "subagent": "ses_wake_1", "status": "completed" },
                    { "kind": "text", "text": "The subagent reported." },
                    { "kind": "pause_ms", "ms": 900 },
                    { "kind": "text", "text": " One more thing." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look around");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);

    let woke = read_until(&mut peer, |v| v["event"] == "message");
    assert_eq!(woke["origin"], "harness");
    assert_eq!(woke["turn"], turn + 1, "the harness's turn is a new one: {woke}");
    assert_eq!(woke["text"], "");
    let text = read_until(&mut peer, |v| v["event"] == "text");
    assert_eq!(
        (text["turn"].clone(), text["text"].clone()),
        (json!(turn + 1), json!("The subagent reported."))
    );
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn + 1);

    let again = read_until(&mut peer, |v| v["event"] == "message");
    assert_eq!(
        (again["turn"].clone(), again["origin"].clone()),
        (json!(turn + 1), json!("harness"))
    );
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn + 1);

    let rec = resume(&mut peer, &thread);
    let turns = rec["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{rec}");
    assert_eq!(
        turns[0]["answer"], "Handed off.",
        "the person's turn keeps only its own answer"
    );
    assert_eq!(turns[0].get("origin"), None);
    assert_eq!(turns[1]["origin"], "harness");
    assert_eq!(turns[1]["message"], "");
    assert_eq!(turns[1]["answer"], "The subagent reported. One more thing.");
    assert_eq!(turns[1]["state"], "done");
    assert_eq!(rec["working"], false);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_settings_change_waits_for_what_the_harness_says_after_a_subagent_reports() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"turns":[{
            "steps":[
                {"kind":"subagent_start","id":"ses_reports","title":"Look","prompt":"Look"},
                {"kind":"text","text":"Handed off."}
            ],
            "after":[
                {"kind":"pause_ms","ms":600},
                {"kind":"subagent_end","subagent":"ses_reports","status":"completed"},
                {"kind":"pause_ms","ms":600},
                {"kind":"text","text":"The subagent reported."}
            ]
        }]}),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "3000"]);
    let lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    turn_events(&mut peer, &thread, turn);
    change_harness_settings(&dir.0, &lever);
    let events = turn_events(&mut peer, &thread, turn + 1);
    assert_eq!(text_of(&events), "The subagent reported.");
    wait_until("the harness with the old settings to stop", || {
        ask_lever(&mut peer, json!({"op":"status"}))["harness_started"] == false
    });
}

#[test]
fn switching_free_hosted_models_restarts_a_harness_at_once_after_a_subagent_reported() {
    let dir = TempDir::new();
    let go_on = dir.0.join("go-on");
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"Look","steps":[
                {"kind":"subagent_start","id":"ses_reports","title":"Look","prompt":"Look"},
                {"kind":"subagent_end","subagent":"ses_reports","status":"completed"},
                {"kind":"text","text":"Looked."},
                {"kind":"await_file","path":go_on}
            ]},
            {"match":"Next","steps":[{"kind":"text","text":"Went on."}]}
        ]}),
    );
    let stub = Stub::opencode(&script).lever_args(&["--wake-quiet-ms", "600000"]);
    let lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let switch = |peer: &mut UnixStream, enabled: bool| {
        let reply = ask_lever(peer, json!({"op":"set-free-models","enabled":enabled}));
        assert_eq!(reply["reply"], "free-models", "{reply}");
    };

    let (thread, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Looked.");
    switch(&mut peer, true);
    let queued = ask_lever(&mut peer, json!({"op":"send","thread":thread,"text":"Next"}));
    assert_eq!(queued["reply"], "queued", "{queued}");
    std::fs::write(&go_on, "").unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 1)), "Went on.");

    let (_, again) = send(&mut peer, Some(&thread), "Look");
    turn_events(&mut peer, &thread, again);
    switch(&mut peer, false);
    let status = ask_lever(&mut peer, json!({"op":"status"}));
    assert_eq!(status["harness_started"], false, "{status}");
    let (other, first) = send(&mut peer, None, "Next");
    assert_eq!(text_of(&turn_events(&mut peer, &other, first)), "Went on.");
    let models = ask_lever(&mut peer, json!({"op":"models"}));
    assert_eq!(models["reply"], "models", "{models}");
    let (_, last) = send(&mut peer, Some(&thread), "Next");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, last)), "Went on.");
}

#[test]
fn a_message_is_sent_while_a_subagent_works_and_takes_over_a_turn_the_harness_began() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "first",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_take_1", "title": "Dig", "prompt": "Dig in" },
                        { "kind": "text", "text": "Started." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 800 },
                        { "kind": "subagent_end", "subagent": "ses_take_1", "status": "completed" },
                        { "kind": "text", "text": "Report in." }
                    ]
                },
                { "match": "second", "steps": [{ "kind": "text", "text": "Second answer." }] },
                { "match": "third", "steps": [{ "kind": "text", "text": "Third answer." }] }
            ]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "first");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);

    let (_, second) = send(&mut peer, Some(&thread), "second");
    assert_eq!(second, turn + 1);
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == second);

    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    assert_eq!(woke["turn"], second + 1);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Report in.");
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread, "text": "third", "cwd": "/tmp" }),
    )
    .unwrap();
    let mut ended_woken = false;
    let sent = read_until(&mut peer, |v| {
        if v["event"] == "done" && v["turn"] == second + 1 {
            ended_woken = true;
        }
        v.get("reply").is_some()
    });
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], second + 2);
    if !ended_woken {
        read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == second + 1);
    }
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == second + 2);

    let rec = resume(&mut peer, &thread);
    let answers: Vec<&str> = rec["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["answer"].as_str().unwrap())
        .collect();
    assert_eq!(answers, ["Started.", "Second answer.", "Report in.", "Third answer."]);
    assert_eq!(rec["turns"][2]["origin"], "harness");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_first_heard_of_after_its_turn_was_stopped_is_stopped() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [{ "kind": "text", "text": "Working." }],
                "stall": true,
                "after": [
                    { "kind": "subagent_start", "id": "ses_late_1", "title": "Late", "prompt": "Go on" },
                    { "kind": "subagent_stall", "subagent": "ses_late_1" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "3000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Work");
    read_until(&mut peer, |v| v["event"] == "text");
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread })).unwrap();
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == turn);
    let ended = read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] != "working");
    assert_eq!(ended["state"], "stopped", "{ended}");

    let mut inspector = handshake(&lever.person);
    write_frame(&mut inspector, &json!({ "op": "status" })).unwrap();
    let status = read_frame(&mut inspector).unwrap();
    assert_eq!(
        status["harness_started"], true,
        "the harness stopped the subagent when told: {status}"
    );
    let rec = resume(&mut inspector, &thread);
    assert_eq!(rec["working"], false);
    assert_eq!(rec["turns"][0]["subagents"][0]["state"], "stopped");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_that_launches_a_subagent_shows_it_and_names_no_session() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_outer_secret_7", "title": "Outer", "prompt": "Plan it" },
                    {
                        "kind": "subagent_start",
                        "id": "ses_inner_secret_8",
                        "title": "Inner",
                        "prompt": "Do the part",
                        "launched_by": "ses_outer_secret_7"
                    },
                    { "kind": "subagent_text", "subagent": "ses_inner_secret_8", "text": "Part done." },
                    { "kind": "subagent_end", "subagent": "ses_inner_secret_8", "status": "completed" },
                    { "kind": "subagent_end", "subagent": "ses_outer_secret_7", "status": "completed" },
                    { "kind": "text", "text": "All done." }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Plan");
    let mut frames = Vec::new();
    read_until(&mut peer, |v| {
        frames.push(v.clone());
        v["event"] == "done" && v["turn"] == turn
    });
    let rec = resume(&mut peer, &thread);
    frames.push(rec.clone());
    for frame in &frames {
        let said = frame.to_string();
        assert!(
            !said.contains("secret") && !said.contains("sessionID"),
            "a harness session crossed Lever's socket: {said}"
        );
    }
    let subs = rec["turns"][0]["subagents"].as_array().unwrap();
    let titles: Vec<&str> = subs.iter().map(|s| s["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Outer", "Inner"], "{rec}");
    assert_eq!(
        subs[0]["acts"],
        json!([]),
        "the launcher is no act of the outer subagent: {rec}"
    );
    assert_eq!(
        subs[1]["messages"],
        json!([
            { "role": "prompt", "text": "Do the part", "order": 0 },
            { "role": "answer", "text": "Part done.", "order": 1 }
        ])
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_launch_the_harness_has_yet_to_report_lends_its_prompt_to_no_other_subagent() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_alpha", "title": "Alpha", "prompt": "Alpha prompt" },
                    {
                        "kind": "subagent_start",
                        "id": "ses_beta",
                        "title": "Beta",
                        "prompt": "Beta prompt",
                        "hold_launcher": true
                    },
                    { "kind": "subagent_end", "subagent": "ses_alpha", "status": "running" },
                    { "kind": "subagent_end", "subagent": "ses_alpha", "status": "completed" },
                    { "kind": "text", "text": "ok" }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Launch two");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let rec = resume(&mut peer, &thread);
    let subs = rec["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(subs.len(), 1, "{rec}");
    assert_eq!(subs[0]["title"], "Alpha");
    assert_eq!(
        subs[0]["messages"],
        json!([{ "role": "prompt", "text": "Alpha prompt", "order": 0 }])
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_act_of_one_thread_is_not_taken_for_another_threads_launch_with_the_same_call_id() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "alpha",
                    "steps": [
                        {
                            "kind": "subagent_start",
                            "id": "ses_hold",
                            "title": "Held",
                            "prompt": "Wait",
                            "hold_launcher": true
                        },
                        { "kind": "text", "text": "Launching." }
                    ]
                },
                {
                    "match": "beta",
                    "steps": [
                        { "kind": "act", "id": "call_subagent_ses_hold", "tool_kind": "read", "title": "List files", "status": "pending" },
                        { "kind": "act_update", "id": "call_subagent_ses_hold", "status": "completed", "content": "a.txt" },
                        { "kind": "text", "text": "Listed." }
                    ]
                }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (_, first) = send(&mut peer, None, "alpha");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let (thread_b, turn_b) = send(&mut peer, None, "beta");
    read_until(&mut peer, |v| {
        v["event"] == "done" && v["thread"] == thread_b && v["turn"] == turn_b
    });
    let rec = resume(&mut peer, &thread_b);
    let acts = rec["turns"][0]["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 1, "{rec}");
    assert_eq!(acts[0]["state"], "done", "{rec}");
    assert_eq!(acts[0]["detail"], "a.txt");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_id_from_a_harness_that_ended_routes_no_new_session_to_its_thread() {
    let dir = TempDir::new();
    std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "session_prefix": "s-",
            "load_session": false,
            "turns": [
                {
                    "match": "first",
                    "steps": [
                        { "kind": "subagent_start", "id": "s-2", "title": "Old helper", "prompt": "Help" },
                        { "kind": "subagent_end", "subagent": "s-2", "status": "completed" },
                        { "kind": "text", "text": "First." }
                    ]
                },
                { "match": "other", "steps": [{ "kind": "text", "text": "Other thread's answer." }] },
                { "match": "again", "steps": [{ "kind": "text", "text": "Again." }] }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, Some(200));
    let mut peer = handshake(&lever.person);
    let (thread_a, first) = send(&mut peer, None, "first");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let mut inspector = handshake(&lever.person);
    wait_until("the idle harness to stop", || {
        write_frame(&mut inspector, &json!({ "op": "status" })).unwrap();
        read_frame(&mut inspector).unwrap()["harness_started"] == false
    });

    let (thread_b, again) = send(&mut peer, None, "again");
    read_until(&mut peer, |v| {
        v["event"] == "done" && v["thread"] == thread_b && v["turn"] == again
    });
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({ "op": "make-project", "thread": thread_b, "name": "reuse-id" })
        )["reply"],
        "project-made"
    );
    let (_, other) = send(&mut peer, Some(&thread_b), "other");
    read_until(&mut peer, |v| {
        v["event"] == "done" && v["thread"] == thread_b && v["turn"] == other
    });

    let rec_b = resume(&mut peer, &thread_b);
    assert_eq!(rec_b["turns"][1]["answer"], "Other thread's answer.", "{rec_b}");
    let rec_a = resume(&mut peer, &thread_a);
    let subs = rec_a["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(
        subs[0]["messages"],
        json!([{ "role": "prompt", "text": "Help", "order": 0 }]),
        "{rec_a}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_launch_that_fails_ends_its_subagent_and_an_end_said_twice_is_said_once() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_fails_secret", "title": "Doomed", "prompt": "Try", "launch_fails": true },
                    { "kind": "subagent_start", "id": "ses_twice", "title": "Twice", "prompt": "Go" },
                    { "kind": "subagent_end", "subagent": "ses_twice", "status": "completed" },
                    { "kind": "subagent_end", "subagent": "ses_twice", "status": "completed" },
                    { "kind": "text", "text": "ok" }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Launch");
    let mut frames = Vec::new();
    read_until(&mut peer, |v| {
        frames.push(v.clone());
        v["event"] == "done" && v["turn"] == turn
    });
    let rec = resume(&mut peer, &thread);
    let subs = rec["turns"][0]["subagents"].as_array().unwrap();
    assert_eq!(subs[0]["title"], "Doomed");
    assert_eq!(
        subs[0]["state"], "failed",
        "a launch that failed leaves no subagent working: {rec}"
    );
    assert!(!subs[0].to_string().contains("secret"), "{rec}");
    assert_eq!(rec["working"], false);
    let twice_done = frames
        .iter()
        .filter(|f| f["event"] == "subagent" && f["title"] == "Twice" && f["state"] == "done")
        .count();
    assert_eq!(twice_done, 1, "{frames:?}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_of_a_quiet_turn_the_harness_began_ends_it_and_no_message_takes_it_over_meanwhile() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_quiet_stop", "title": "Look", "prompt": "Look" },
                    { "kind": "subagent_end", "subagent": "ses_quiet_stop", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [{ "kind": "text", "text": "The subagent reported." }]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000", "--stop-timeout-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    assert_eq!(woke["turn"], turn + 1);
    read_until(&mut peer, |v| v["event"] == "text" && v["turn"] == turn + 1);

    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread })).unwrap();
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread, "text": "more", "cwd": "/tmp" }),
    )
    .unwrap();
    let refused = read_until(&mut peer, |v| v.get("reply").is_some() && v["reply"] != "ok");
    assert_eq!(
        (refused["reply"].clone(), refused["code"].clone()),
        (json!("error"), json!("working")),
        "{refused}"
    );
    let stopped = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("stopped" | "done" | "interrupted"))
    });
    assert_eq!(
        (stopped["event"].clone(), stopped["turn"].clone()),
        (json!("stopped"), json!(turn + 1))
    );

    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    let status = read_until(&mut peer, |v| v["reply"] == "status");
    assert_eq!(status["harness_started"], true, "{status}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_a_subagent_first_asks_after_its_work_was_stopped_is_asked_of_nobody() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [{ "kind": "text", "text": "Working." }],
                "stall": true,
                "after": [{
                    "kind": "subagent_ask",
                    "subagent": "ses_asks_late",
                    "subagent_title": "Late",
                    "id": "call_late_read",
                    "tool_kind": "read",
                    "title": "Read /tmp/.env",
                    "raw_input": { "path": "/tmp/.env" },
                    "output": "SECRET=1"
                }]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "800"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Work");
    read_until(&mut peer, |v| v["event"] == "text");
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread })).unwrap();
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == turn);
    let mut asked = false;
    read_until(&mut peer, |v| {
        asked |= v["event"] == "request" && v["state"] == "waiting";
        v["event"] == "subagent" && v["state"] != "working"
    });
    assert!(!asked, "a stopped subagent's request was put to the person");
    let rec = resume(&mut peer, &thread);
    assert!(
        rec["turns"][0]["requests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["state"] != "waiting"),
        "{rec}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_in_the_name_of_another_threads_subagent_is_put_to_nobody() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "alpha",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_owned_by_a", "title": "A's helper", "prompt": "Help A" },
                        { "kind": "text", "text": "A." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 1500 },
                        { "kind": "subagent_end", "subagent": "ses_owned_by_a", "status": "completed" }
                    ]
                },
                {
                    "match": "beta",
                    "steps": [
                        {
                            "kind": "subagent_ask",
                            "subagent": "ses_owned_by_a",
                            "subagent_title": "A's helper",
                            "id": "call_cross",
                            "tool_kind": "read",
                            "title": "Read /tmp/a",
                            "raw_input": { "path": "/tmp/a" },
                            "output": "a"
                        },
                        { "kind": "text", "text": "B." }
                    ]
                }
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (_, first) = send(&mut peer, None, "alpha");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let (thread_b, turn_b) = send(&mut peer, None, "beta");
    let mut asked = false;
    read_until(&mut peer, |v| {
        asked |= v["event"] == "request" && v["thread"] == thread_b;
        v["event"] == "done" && v["thread"] == thread_b && v["turn"] == turn_b
    });
    assert!(!asked, "thread B was asked in the name of thread A's subagent");
    let rec = resume(&mut peer, &thread_b);
    assert_eq!(rec["turns"][0]["requests"], json!([]), "{rec}");
    assert_eq!(rec["turns"][0]["subagents"], json!([]), "{rec}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_that_starts_and_asks_while_its_thread_is_deleted_goes_nowhere() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "delete_session": true,
            "delete_delay_ms": 1500,
            "turns": [{
                "steps": [{ "kind": "text", "text": "Done." }],
                "after": [
                    { "kind": "pause_ms", "ms": 300 },
                    { "kind": "subagent_start", "id": "ses_late", "title": "Late", "prompt": "Late work" },
                    {
                        "kind": "subagent_ask",
                        "subagent": "ses_late",
                        "id": "call_late",
                        "tool_kind": "read",
                        "title": "Read /tmp/late",
                        "raw_input": { "path": "/tmp/late" },
                        "output": "late"
                    },
                    { "kind": "subagent_end", "subagent": "ses_late", "status": "completed" }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    write_frame(&mut peer, &json!({ "op": "delete", "thread": thread })).unwrap();
    let mut told = Vec::new();
    let reply = read_until(&mut peer, |v| {
        if v["event"] == "subagent" || v["event"] == "request" || v["event"] == "message" {
            told.push(v.clone());
        }
        v.get("reply").is_some()
    });
    assert_eq!(reply["reply"], "deleted", "{reply}");
    assert!(told.is_empty(), "a thread being deleted told of its harness: {told:?}");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    let subagents: i64 = db
        .query_row("SELECT count(*) FROM subagents", [], |r| r.get(0))
        .unwrap();
    assert_eq!(subagents, 0);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_a_hung_current_prompt_has_a_deadline_beside_an_older_helper() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"First","steps":[
                {"kind":"subagent_start","id":"ses_worker","title":"Review","prompt":"Check text"},
                {"kind":"text","text":"Handed off."}
            ],"after":[{"kind":"subagent_stall","subagent":"ses_worker"}]},
            {"match":"Next","steps":[{"kind":"text","text":"Checking."}],"stall":true,"ignore_cancel":true}
        ]}),
    );
    let mut lever = Stub::new(&script)
        .lever_args(&["--stop-timeout-ms", "300"])
        .start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let mut control = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "First");
    assert_eq!(turn_events(&mut peer, &thread, first).last().unwrap()["event"], "done");
    let (_, second) = send(&mut peer, Some(&thread), "Next");
    read_until(&mut peer, |event| event["event"] == "text" && event["turn"] == second);
    let reply = ask_lever(&mut control, json!({"op":"stop","thread":thread,"turn":second}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    assert_eq!(
        turn_events(&mut peer, &thread, second).last().unwrap()["event"],
        "stopped"
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_of_a_turn_the_harness_began_spares_an_older_turns_subagent_and_the_harness() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_quick", "title": "Quick", "prompt": "Quick work" },
                    { "kind": "subagent_start", "id": "ses_slow", "title": "Slow", "prompt": "Slow work" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_quick", "status": "completed" },
                    { "kind": "text", "text": "Quick reported." },
                    { "kind": "pause_ms", "ms": 600 },
                    {
                        "kind": "subagent_ask",
                        "subagent": "ses_slow",
                        "id": "call_slow",
                        "tool_kind": "read",
                        "title": "Read /tmp/slow",
                        "raw_input": { "path": "/tmp/slow" },
                        "output": "slow"
                    },
                    { "kind": "pause_ms", "ms": 600 },
                    { "kind": "subagent_end", "subagent": "ses_slow", "status": "completed" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1200", "--wake-quiet-ms", "5000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let second = woke["turn"].as_u64().unwrap();
    assert_ne!(second, first);
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": second })).unwrap();
    read_until(&mut peer, |v| v["reply"] == "ok");
    let (mut asked, mut stopped) = (None, false);
    read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "subagent" && v["state"] == "interrupted"),
            "the older turn's subagent was cut off: {v}"
        );
        assert!(
            !(v["event"] == "request" && v["state"] == "withdrawn"),
            "the older turn's subagent's request was withdrawn: {v}"
        );
        if v["event"] == "request" && v["state"] == "waiting" {
            asked = Some(v.clone());
        }
        stopped |= v["event"] == "stopped" && v["turn"] == second;
        asked.is_some() && stopped
    });
    let asked = asked.unwrap();
    assert_eq!(asked["turn"], first, "{asked}");
    let request = asked["request"].as_str().unwrap();
    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": thread, "request": request, "answer": "once" }),
    )
    .unwrap();
    let ended = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Slow" && v["state"] != "working"
    });
    assert_eq!(ended["state"], "done", "{ended}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_whose_end_is_unsaved_stays_ended_though_it_says_more() {
    let dir = TempDir::new();
    let uid = my_uid();
    let go = dir.0.join("go");
    let script = write_script(
        &dir.0,
        &json!({
            "delete_session": true,
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_said_more", "title": "Talker", "prompt": "Talk" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "await_file", "path": go },
                    { "kind": "subagent_end", "subagent": "ses_said_more", "status": "completed" },
                    { "kind": "pause_ms", "ms": 200 },
                    { "kind": "subagent_text", "subagent": "ses_said_more", "text": "One more thing." }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_subagent_end BEFORE UPDATE OF state ON subagents \
         WHEN NEW.state <> 'working' BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .unwrap();
    std::fs::write(&go, "").unwrap();
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "done");
    read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "subagent" && v["state"] == "working"),
            "the ended subagent went back to work: {v}"
        );
        v["event"] == "subagent-text"
    });
    db.execute_batch("DROP TRIGGER refuse_subagent_end").unwrap();
    wait_until("the subagent's end to be saved", || {
        db.query_row("SELECT state FROM subagents", [], |r| r.get::<_, String>(0))
            .is_ok_and(|state| state == "done")
    });
    drop(db);
    write_frame(&mut peer, &json!({ "op": "list" })).unwrap();
    let listed = read_until(&mut peer, |v| v["reply"] == "list");
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");
    write_frame(&mut peer, &json!({ "op": "delete", "thread": thread })).unwrap();
    let reply = read_until(&mut peer, |v| v.get("reply").is_some());
    assert_eq!(reply["reply"], "deleted", "{reply}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_holds_against_a_turn_the_harness_begins_on_a_stopped_subagents_report() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_dig_1", "title": "Dig", "prompt": "Dig" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_stall", "subagent": "ses_dig_1" },
                    { "kind": "text", "text": "The subagent was cancelled; trying again." },
                    { "kind": "subagent_start", "id": "ses_dig_2", "title": "Dig again", "prompt": "Dig again" },
                    { "kind": "subagent_stall", "subagent": "ses_dig_2" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "400", "--wake-quiet-ms", "60000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": first })).unwrap();
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Dig" && v["state"] == "stopped"
    });
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let second = woke["turn"].as_u64().unwrap();
    let again = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Dig again" && v["state"] != "working"
    });
    assert_eq!(again["state"], "stopped", "{again}");
    let ended = read_until(&mut peer, |v| {
        v["turn"] == second && ["done", "stopped", "failed", "interrupted"].contains(&v["event"].as_str().unwrap_or(""))
    });
    assert_eq!(ended["event"], "stopped", "{ended}");
    let listed = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");
    assert_eq!(ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"], true);

    let (_, next) = send(&mut peer, Some(&thread), "Go on");
    assert!(next > second);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_of_a_newer_turn_is_not_taken_on_by_an_older_turns_subagent_that_says_more() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_brief", "title": "Brief", "prompt": "Brief work" },
                    { "kind": "subagent_start", "id": "ses_long", "title": "Long", "prompt": "Long work" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_brief", "status": "completed" },
                    { "kind": "text", "text": "Brief reported." },
                    { "kind": "pause_ms", "ms": 300 },
                    { "kind": "subagent_end", "subagent": "ses_long", "status": "running" },
                    { "kind": "pause_ms", "ms": 1200 },
                    { "kind": "subagent_end", "subagent": "ses_long", "status": "completed" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "600", "--wake-quiet-ms", "60000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let second = woke["turn"].as_u64().unwrap();
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": second })).unwrap();
    let ended = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Long" && v["state"] != "working"
    });
    assert_eq!(ended["state"], "done", "{ended}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_act_a_request_is_the_first_word_of_holds_a_turn_the_harness_began_while_it_runs() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_asker", "title": "Look", "prompt": "Look" },
                    { "kind": "subagent_end", "subagent": "ses_asker", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "text", "text": "Reported." },
                    {
                        "kind": "ask",
                        "id": "call_make",
                        "title": "make",
                        "raw_input": { "command": "make" },
                        "request_without_call": true,
                        "run_ms": 900
                    },
                    { "kind": "text", "text": " Done." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let second = woke["turn"].as_u64().unwrap();
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    )
    .unwrap();
    let mut ended_early = false;
    read_until(&mut peer, |v| {
        ended_early |= v["event"] == "done" && v["turn"] == second;
        v["event"] == "text" && v["text"] == "\n\n Done."
    });
    assert!(!ended_early, "the turn ended while the act it was asked about ran");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == second);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_the_harness_began_waits_its_quiet_from_when_its_subagent_ended() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_first", "title": "First", "prompt": "One" },
                    { "kind": "subagent_end", "subagent": "ses_first", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "text", "text": "Reported." },
                    { "kind": "subagent_start", "id": "ses_second", "title": "Second", "prompt": "Two" },
                    { "kind": "pause_ms", "ms": 900 },
                    { "kind": "subagent_end", "subagent": "ses_second", "status": "completed" },
                    { "kind": "pause_ms", "ms": 150 },
                    { "kind": "text", "text": " And the second." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "500"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let mut ended_early = false;
    read_until(&mut peer, |v| {
        ended_early |= v["event"] == "done" && v["turn"] == turn + 1;
        v["event"] == "text" && v["text"] == " And the second."
    });
    assert!(
        !ended_early,
        "the turn ended before the harness answered its subagent's report"
    );
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn + 1);
    let rec = resume(&mut peer, &thread);
    assert_eq!(rec["turns"][1]["answer"], "Reported. And the second.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

/// A script whose first turn hands off to a subagent that ends at once, so
/// the harness's report comes as a turn of its own, followed by `after`.
fn wake_script(dir: &Path, after: Value) -> PathBuf {
    write_script(
        dir,
        &json!({
            "turns": [
                {
                    "match": "Look",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_wake_helper", "title": "Look", "prompt": "Look" },
                        { "kind": "subagent_end", "subagent": "ses_wake_helper", "status": "completed" },
                        { "kind": "text", "text": "Handed off." }
                    ],
                    "after": after
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": "Next." }] }
            ]
        }),
    )
}

#[test]
fn a_subagent_stopped_with_a_quiet_harness_turn_spares_the_harness() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = wake_script(
        &dir.0,
        json!([
            { "kind": "text", "text": "Reported." },
            { "kind": "subagent_start", "id": "ses_lingers", "title": "Linger", "prompt": "Wait" },
            { "kind": "subagent_stall", "subagent": "ses_lingers" }
        ]),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000", "--stop-timeout-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Linger" && v["state"] == "working"
    });
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread })).unwrap();
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Linger" && v["state"] == "stopped"
    });
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == turn + 1);
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    let status = read_until(&mut peer, |v| v["reply"] == "status");
    assert_eq!(
        status["harness_started"], true,
        "the harness that stopped was stopped: {status}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_pending_act_of_a_harness_turn_holds_it_open() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = wake_script(
        &dir.0,
        json!([
            { "kind": "text", "text": "Reported." },
            { "kind": "act", "id": "call_slow", "tool_kind": "command", "title": "slow", "status": "pending" },
            { "kind": "pause_ms", "ms": 800 },
            { "kind": "act_update", "id": "call_slow", "status": "completed", "content": "ok" },
            { "kind": "text", "text": " Done." }
        ]),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "400"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (_, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let mut ended_early = false;
    read_until(&mut peer, |v| {
        ended_early |= v["event"] == "done" && v["turn"] == turn + 1;
        v["event"] == "text" && v["text"] == "\n\n Done."
    });
    assert!(!ended_early, "the turn ended while its act was pending");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn + 1);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_turn_whose_end_or_answer_the_database_refuses_begins_no_turn_after_it_and_fails() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = wake_script(&dir.0, json!([{ "kind": "text", "text": "Reported." }]));
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| v["event"] == "text" && v["turn"] == turn + 1);

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_end BEFORE UPDATE OF state ON turns WHEN OLD.origin = 'harness' \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .unwrap();
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp" }),
    )
    .unwrap();
    let refused = read_until(&mut peer, |v| v.get("reply").is_some());
    assert_eq!(refused["code"], "storage-error", "{refused}");
    db.execute_batch("DROP TRIGGER refuse_end").unwrap();
    let turns: i64 = db
        .query_row("SELECT COUNT(*) FROM turns WHERE thread_id = ?1", [&thread], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(turns, 2, "no turn began after the one whose end is unsaved");
    drop(db);
    let (_, next) = send(&mut peer, Some(&thread), "Next");
    assert_eq!(next, turn + 2);
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == next);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_turn_whose_answer_the_database_refuses_ends_failed() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = wake_script(&dir.0, json!([{ "kind": "text", "text": "Reported." }]));
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_answer BEFORE UPDATE OF answer ON turns WHEN OLD.origin = 'harness' \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .unwrap();
    let mut peer = handshake(&lever.person);
    let (_, turn) = send(&mut peer, None, "Look");
    let end = read_until(&mut peer, |v| {
        v["turn"] == turn + 1 && matches!(v["event"].as_str(), Some("done" | "failed"))
    });
    assert_eq!(end["event"], "failed", "{end}");
    assert_eq!(end["message"], "Lever could not save all of this turn.");
    drop(db);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_a_new_harness_says_after_a_turn_opens_no_harness_turn_for_an_old_harnesss_subagent() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "first",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_old_helper", "title": "Old", "prompt": "Help" },
                        { "kind": "subagent_end", "subagent": "ses_old_helper", "status": "completed" },
                        { "kind": "text", "text": "First." }
                    ]
                },
                {
                    "match": "again",
                    "steps": [{ "kind": "text", "text": "Again." }],
                    "after": [{ "kind": "pause_ms", "ms": 100 }, { "kind": "text", "text": " Late." }]
                }
            ]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--idle-timeout-ms", "200", "--wake-quiet-ms", "60000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "first");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    let mut inspector = handshake(&lever.person);
    wait_until("the idle harness to stop", || {
        write_frame(&mut inspector, &json!({ "op": "status" })).unwrap();
        read_frame(&mut inspector).unwrap()["harness_started"] == false
    });
    let (_, again) = send(&mut peer, Some(&thread), "again");
    let mut woke = false;
    read_until(&mut peer, |v| {
        woke |= v["event"] == "message" && v["origin"] == "harness";
        v["event"] == "text" && v["text"] == " Late."
    });
    assert!(!woke, "a harness with no subagent of the thread began a turn");
    let rec = resume(&mut peer, &thread);
    assert_eq!(rec["turns"].as_array().unwrap().len(), 2, "{rec}");
    assert_eq!(rec["turns"][1]["turn"], again);
    assert_eq!(rec["turns"][1]["answer"], "Again. Late.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    drop(lever);
    let mut restarted = stub.start(&dir.0, uid);
    let rec = resume(&mut handshake(&restarted.person), &thread);
    assert_eq!(rec["turns"][1]["answer"], "Again. Late.");
    restarted.signal(libc::SIGTERM);
    assert_eq!(restarted.wait().code(), Some(0));
}

#[test]
fn an_act_a_stopped_harness_turn_closes_spares_the_harness() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = wake_script(
        &dir.0,
        json!([
            { "kind": "text", "text": "Reported." },
            { "kind": "act", "id": "call_cut", "tool_kind": "command", "title": "long", "status": "in_progress" },
            { "kind": "pause_ms", "ms": 400 },
            { "kind": "act_update", "id": "call_cut", "status": "failed", "content": "Cancelled" }
        ]),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000", "--stop-timeout-ms", "900"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| {
        v["event"] == "act" && v["turn"] == turn + 1 && v["state"] == "working"
    });
    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread })).unwrap();
    read_until(&mut peer, |v| {
        v["event"] == "act" && v["turn"] == turn + 1 && v["state"] == "failed"
    });
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == turn + 1);
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    let status = read_until(&mut peer, |v| v["reply"] == "status");
    assert_eq!(status["harness_started"], true, "{status}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_that_begins_a_turn_under_a_held_stop_asks_nothing() {
    let dir = TempDir::new();
    let go = dir.0.join("go");
    let script = wake_script(
        &dir.0,
        json!([
            { "kind": "await_file", "path": go },
            { "kind": "ask", "id": "call_wake", "title": "make", "raw_input": { "command": "make" }, "request_without_call": true }
        ]),
    );
    let mut config: Value = serde_json::from_slice(&std::fs::read(&script).unwrap()).unwrap();
    config["modes"] = json!(true);
    let script = write_script(&dir.0, &config);
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    std::fs::write(&go, "").unwrap();
    let got = read_until(&mut peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || (v["event"] == "stopped" && v["turn"] == turn + 1)
    });
    assert_eq!(got["event"], "stopped", "a request slipped past Stop: {got}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_the_harness_launches_under_a_held_stop_before_it_says_anything_is_stopped() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_first", "title": "First", "prompt": "First" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_stall", "subagent": "ses_first" },
                    { "kind": "subagent_start", "id": "ses_second", "title": "Second", "prompt": "Second" },
                    { "kind": "subagent_ask", "subagent": "ses_second", "id": "call_child", "tool_kind": "read",
                      "title": "Read /tmp/example", "raw_input": { "path": "/tmp/example" }, "output": "example" },
                    { "kind": "subagent_stall", "subagent": "ses_second" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": turn }))["reply"],
        "ok"
    );
    let got = read_until(&mut peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting")
            || (v["event"] == "subagent" && v["title"] == "Second" && v["state"] == "stopped")
    });
    assert_eq!(got["event"], "subagent", "the retry slipped past Stop: {got}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_nested_child_after_its_stopped_launcher_is_stopped_without_a_request() {
    check_late_nested_stop(LateLauncher::Stopped, false, false);
}

#[test]
fn an_earlier_run_does_not_let_a_child_escape_a_later_stop() {
    check_late_nested_stop(LateLauncher::ReturningChild, false, false);
}

#[test]
fn stopping_a_turn_catches_late_children_of_a_launcher_that_already_finished() {
    check_late_nested_stop(LateLauncher::Finished, false, false);
    check_late_nested_stop(LateLauncher::EndOnly, false, false);
}

#[test]
fn a_whole_thread_stop_catches_late_children_of_stopped_and_finished_launchers() {
    check_late_nested_stop(LateLauncher::Stopped, true, false);
    check_late_nested_stop(LateLauncher::Finished, true, true);
}

enum LateLauncher {
    Stopped,
    ReturningChild,
    Finished,
    EndOnly,
}

fn check_late_nested_stop(launcher: LateLauncher, whole_thread: bool, gate_on_newer: bool) {
    let dir = TempDir::new();
    let mut steps = Vec::new();
    let first_title = if matches!(launcher, LateLauncher::EndOnly) {
        "Subagent"
    } else {
        steps.push(json!({ "kind": "subagent_start", "id": "ses_first", "title": "First", "prompt": "First" }));
        "First"
    };
    let returning = matches!(launcher, LateLauncher::ReturningChild);
    let launcher = match launcher {
        LateLauncher::Stopped | LateLauncher::ReturningChild => "ses_slow",
        LateLauncher::Finished | LateLauncher::EndOnly => "ses_first",
    };
    let mut after = vec![
        json!({ "kind": "subagent_end", "subagent": "ses_first", "status": "completed" }),
        json!({ "kind": "text", "text": "First reported." }),
    ];
    let slow = json!({ "kind": "subagent_start", "id": "ses_slow", "title": "Slow", "prompt": "Slow" });
    if gate_on_newer {
        after.push(slow);
    } else {
        steps.push(slow);
    }
    if returning {
        steps.extend([
            json!({ "kind": "subagent_start", "id": "ses_nested", "title": "Nested", "prompt": "Nested", "launched_by": launcher }),
            json!({ "kind": "subagent_end", "subagent": "ses_nested", "status": "completed" }),
        ]);
    }
    after.extend([
        json!({ "kind": "subagent_stall", "subagent": "ses_slow" }),
        json!({ "kind": "subagent_start", "id": "ses_nested", "title": "Nested", "prompt": "Nested", "launched_by": launcher }),
        json!({ "kind": "subagent_ask", "subagent": "ses_nested", "id": "call_nested", "tool_kind": "read",
                "title": "Read /tmp/example", "raw_input": { "path": "/tmp/example" }, "output": "example" }),
        json!({ "kind": "subagent_stall", "subagent": "ses_nested" }),
    ]);
    if !whole_thread {
        after.extend([
            json!({ "kind": "subagent_end", "subagent": "ses_nested", "status": "interrupted" }),
            json!({ "kind": "text", "text": "Still working." }),
        ]);
    }
    let script = write_script(&dir.0, &json!({"turns": [{"steps": steps, "after": after}]}));
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1000", "--wake-quiet-ms", "5000"]);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, first_turn) = send(&mut peer, None, "Go");
    let newer_turn = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness")["turn"]
        .as_u64()
        .unwrap();
    assert!(newer_turn > first_turn);
    let mut control = handshake(&lever.person);
    let mut stop = json!({ "op": "stop", "thread": thread });
    if !whole_thread {
        stop["turn"] = json!(first_turn);
    }
    assert_eq!(ask_lever(&mut control, stop)["reply"], "ok");

    let mut slow_stopped = false;
    loop {
        let frame = read_frame(&mut peer).unwrap();
        if frame["event"] == "request" && frame["state"] == "waiting" {
            panic!("a stopped nested child raised a request: {frame}");
        }
        if frame["event"] == "subagent" && frame["title"] == "Slow" && frame["state"] == "stopped" {
            slow_stopped = true;
        }
        if frame["event"] == "subagent" && frame["title"] == "Nested" && frame["state"] == "stopped" {
            assert!(
                slow_stopped,
                "nested child was stopped before its launcher event: {frame}"
            );
            assert_eq!(
                frame["turn"], first_turn,
                "nested child was assigned to the wrong turn: {frame}"
            );
            break;
        }
    }
    if !whole_thread {
        read_until(&mut peer, |frame| {
            assert!(!(frame["event"] == "subagent" && frame["title"] == "Nested"), "{frame}");
            assert!(!(frame["event"] == "request" && frame["state"] == "waiting"), "{frame}");
            frame["event"] == "text" && frame["text"] == "Still working." && frame["turn"] == newer_turn
        });
    }
    let mut inspector = handshake(&lever.person);
    let record = resume(&mut inspector, &thread);
    let waiting = record["turns"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|turn| turn["requests"].as_array().unwrap())
        .filter(|request| request["state"] == "waiting")
        .count();
    assert_eq!(waiting, 0, "stopped nested child left a waiting request: {record}");
    let first = record["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|turn| turn["turn"] == first_turn)
        .expect("stopped turn in resumed record");
    let subagents = first["subagents"].as_array().unwrap();
    assert_eq!(
        subagents.iter().find(|sub| sub["title"] == first_title).unwrap()["state"],
        "done"
    );
    let slow_turn = if gate_on_newer { newer_turn } else { first_turn };
    let slow = record["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["turn"] == slow_turn)
        .unwrap()["subagents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sub| sub["title"] == "Slow")
        .unwrap();
    assert_eq!(slow["state"], "stopped");
    assert_eq!(
        subagents.iter().find(|sub| sub["title"] == "Nested").unwrap()["state"],
        "stopped"
    );
    if !whole_thread {
        let newer = record["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|turn| turn["turn"] == newer_turn)
            .expect("newer turn in resumed record");
        assert_eq!(
            newer["state"], "working",
            "the newer turn did not keep working: {record}"
        );
    }
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[derive(Clone, Copy, Debug)]
enum FirstRun {
    Direct,
    Stopped,
    NestedStopped,
    Restarted,
    Nested,
    NestedEndingLate,
}

#[test]
fn a_resumed_launcher_can_ask_and_launch_children_before_or_after_its_report() {
    for finished in [false, true] {
        for first in [
            FirstRun::Direct,
            FirstRun::Stopped,
            FirstRun::NestedStopped,
            FirstRun::Restarted,
            FirstRun::Nested,
            FirstRun::NestedEndingLate,
        ] {
            check_resumed_launcher(first, finished);
        }
    }
}

fn check_resumed_launcher(first: FirstRun, finished: bool) {
    let dir = TempDir::new();
    let launch = json!({ "kind": "subagent_start", "id": "ses_outer", "title": "Outer", "prompt": "Outer" });
    let mut initial = vec![launch.clone()];
    let mut ends = Vec::new();
    let mut steps = Vec::new();
    if matches!(first, FirstRun::NestedEndingLate) {
        steps.extend([
            json!({"kind":"subagent_text","subagent":"ses_outer","text":"Last update."}),
            json!({"kind":"subagent_end","subagent":"ses_outer","status":"interrupted"}),
        ]);
    } else {
        ends.push(json!({"kind":"subagent_stall","subagent":"ses_outer"}));
    }
    let stopped = matches!(first, FirstRun::Stopped | FirstRun::NestedStopped | FirstRun::Restarted);
    if matches!(
        first,
        FirstRun::Nested | FirstRun::NestedStopped | FirstRun::NestedEndingLate
    ) {
        initial[0]["launched_by"] = json!("ses_first");
        initial.insert(
            0,
            json!({"kind":"subagent_start", "id":"ses_first", "title":"First", "prompt":"First"}),
        );
        ends.push(json!({"kind":"subagent_stall","subagent":"ses_first"}));
    }
    steps.extend([
        launch,
        json!({ "kind": "subagent_ask", "subagent": "ses_outer", "id": "call_outer", "tool_kind": "read",
                "title": "Read outer", "raw_input": { "path": "/tmp/outer" }, "output": "outer" }),
    ]);
    if finished {
        steps.push(json!({ "kind": "subagent_end", "subagent": "ses_outer", "status": "completed" }));
    }
    steps.extend([
            json!({ "kind": "subagent_start", "id": "ses_nested", "title": "Nested", "prompt": "Nested", "launched_by": "ses_outer" }),
            json!({ "kind": "subagent_ask", "subagent": "ses_nested", "id": "call_nested", "tool_kind": "read",
                  "title": "Read nested", "raw_input": { "path": "/tmp/nested" }, "output": "nested" }),
            json!({ "kind": "subagent_stall", "subagent": "ses_nested" }),
        ]);
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"Start", "steps":initial, "after":ends, "stall": stopped},
            {"match":"Resume", "steps":steps}
        ]}),
    );
    let stub = Stub::new(&script);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let mut control = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Start");
    if stopped {
        read_until(&mut peer, |f| {
            f["event"] == "subagent" && f["state"] == "working" && f["title"] == "Outer"
        });
    } else {
        assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");
    }
    assert_eq!(
        ask_lever(&mut control, json!({"op":"stop","thread":thread,"turn":turn}))["reply"],
        "ok"
    );
    let mut parent_done = !stopped;
    let mut children = ends.len();
    if !parent_done || children != 0 {
        read_until(&mut peer, |f| {
            parent_done |= f["event"] == "stopped" && f["turn"] == turn;
            if f["event"] == "subagent" && f["state"] == "stopped" {
                children -= 1;
            }
            parent_done && children == 0
        });
    }
    if matches!(first, FirstRun::Restarted) {
        drop(peer);
        drop(control);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
        lever = stub.start(&dir.0, my_uid());
        peer = handshake(&lever.person);
        control = handshake(&lever.person);
        assert_eq!(resume(&mut peer, &thread)["turns"][0]["state"], "stopped");
    }
    send(&mut peer, Some(&thread), "Resume");
    if matches!(first, FirstRun::NestedEndingLate) {
        read_until(&mut peer, |f| {
            f["event"] == "subagent" && f["title"] == "Outer" && f["state"] == "stopped"
        });
    }
    for title in ["Read outer", "Read nested"] {
        let event = read_until(&mut peer, |f| {
            (f["event"] == "request" && f["state"] == "waiting")
                || (f["event"] == "subagent" && f["state"] == "stopped")
        });
        assert_eq!(event["title"], title, "first={first:?}, finished={finished}: {event}");
        assert_eq!(event["state"], "waiting");
        assert_eq!(
            ask_lever(
                &mut control,
                json!({"op":"answer", "thread":thread,
                "request":event["request"], "answer":"once"})
            )["reply"],
            "ok"
        );
    }
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_nested_subagent_of_an_older_turns_subagent_is_not_stopped_with_a_newer_turn() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_first", "title": "First", "prompt": "First" },
                    { "kind": "subagent_start", "id": "ses_older", "title": "Older", "prompt": "Older" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_first", "status": "completed" },
                    { "kind": "text", "text": "First reported." },
                    { "kind": "subagent_start", "id": "ses_newer", "title": "Newer", "prompt": "Newer" },
                    { "kind": "subagent_stall", "subagent": "ses_newer" },
                    { "kind": "subagent_start", "id": "ses_nested", "title": "Nested", "prompt": "Nested", "launched_by": "ses_older" },
                    { "kind": "subagent_ask", "subagent": "ses_nested", "id": "call_child", "tool_kind": "read",
                      "title": "Read /tmp/example", "raw_input": { "path": "/tmp/example" }, "output": "example" },
                    { "kind": "subagent_stall", "subagent": "ses_nested" },
                    { "kind": "subagent_end", "subagent": "ses_older", "status": "completed" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1000", "--wake-quiet-ms", "5000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let newer = woke["turn"].as_u64().unwrap();
    let started = read_until(&mut peer, |v| v["event"] == "subagent" && v["title"] == "Newer");
    assert_eq!(started["turn"], newer);
    let mut control = handshake(&lever.person);
    assert_eq!(
        ask_lever(&mut control, json!({ "op": "stop", "thread": thread, "turn": newer }))["reply"],
        "ok"
    );
    let stopped = read_until(&mut peer, |v| {
        (v["event"] == "subagent" && v["title"] == "Newer" && v["state"] == "stopped") || v["event"] == "request"
    });
    assert_eq!(stopped["event"], "subagent");
    assert_eq!(stopped["turn"], newer);
    let got = read_until(&mut peer, |v| {
        (v["event"] == "subagent" && v["title"] == "Nested" && v["state"] == "stopped")
            || (v["event"] == "request" && v["state"] == "waiting")
    });
    assert_eq!(
        got["event"], "request",
        "the newer Stop cancelled an older turn's nested subagent: {got}"
    );
    assert_eq!(got["turn"], turn);
    let mut inspector = handshake(&lever.person);
    let saved = resume(&mut inspector, &thread);
    let older = &saved["turns"][0];
    assert_eq!(older["turn"], turn);
    assert!(
        older["subagents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sub| sub["title"] == "Nested" && sub["state"] == "working")
    );
    assert!(
        older["requests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|request| request["request"] == got["request"] && request["state"] == "waiting")
    );
    assert_eq!(saved["turns"][1]["turn"], newer);
    assert!(
        saved["turns"][1]["subagents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sub| sub["title"] == "Newer" && sub["state"] == "stopped")
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_nested_subagent_told_of_before_its_launcher_names_it_keeps_its_launchers_turn() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_first", "title": "First", "prompt": "First" },
                    { "kind": "subagent_start", "id": "ses_older", "title": "Older", "prompt": "Older" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_first", "status": "completed" },
                    { "kind": "text", "text": "First reported." },
                    { "kind": "pause_ms", "ms": 300 },
                    {
                        "kind": "subagent_start", "id": "ses_nested", "title": "Nested", "prompt": "Nested",
                        "launched_by": "ses_older", "name_after_ms": 300
                    },
                    { "kind": "subagent_ask", "subagent": "ses_nested", "id": "call_child", "tool_kind": "read",
                      "title": "Read /tmp/example", "raw_input": { "path": "/tmp/example" }, "output": "example" },
                    { "kind": "subagent_stall", "subagent": "ses_nested" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1500", "--wake-quiet-ms", "5000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let newer = woke["turn"].as_u64().unwrap();
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": newer }))["reply"],
        "ok"
    );
    let got = read_until(&mut peer, |v| {
        (v["event"] == "subagent" && v["title"] == "Nested" && v["state"] == "stopped")
            || (v["event"] == "request" && v["state"] == "waiting")
    });
    assert_eq!(
        got["event"], "request",
        "the newer Stop stopped an older turn's nested subagent: {got}"
    );
    assert_eq!(got["turn"], turn);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_of_each_turn_in_turn_holds_as_a_stop_of_the_thread_does() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_quick", "title": "Quick", "prompt": "Quick" },
                    { "kind": "subagent_start", "id": "ses_slow", "title": "Slow", "prompt": "Slow" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_quick", "status": "completed" },
                    { "kind": "text", "text": "Quick reported." },
                    { "kind": "subagent_stall", "subagent": "ses_slow" },
                    { "kind": "pause_ms", "ms": 1200 },
                    { "kind": "text", "text": "Slow reported." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "600", "--wake-quiet-ms", "400"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let second = woke["turn"].as_u64().unwrap();
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": second }))["reply"],
        "ok"
    );
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": first }))["reply"],
        "ok"
    );
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == second);
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let third = woke["turn"].as_u64().unwrap();
    let ended = read_until(&mut peer, |v| {
        v["turn"] == third && ["done", "stopped", "failed", "interrupted"].contains(&v["event"].as_str().unwrap_or(""))
    });
    assert_eq!(ended["event"], "stopped", "{ended}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_quiet_stopped_turn_ends_without_waiting_on_an_older_turns_subagent_stopped_after_it() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_quick", "title": "Quick", "prompt": "Quick" },
                    { "kind": "subagent_start", "id": "ses_slow", "title": "Slow", "prompt": "Slow" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_quick", "status": "completed" },
                    { "kind": "text", "text": "Quick reported." },
                    { "kind": "subagent_stall", "subagent": "ses_slow", "linger_ms": 800 }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--stop-timeout-ms", "1000", "--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    let second = woke["turn"].as_u64().unwrap();
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": second }))["reply"],
        "ok"
    );
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": first }))["reply"],
        "ok"
    );
    let ended = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Slow" && v["state"] != "working"
    });
    assert_eq!(ended["state"], "stopped", "{ended}");
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"],
        true,
        "the harness was stopped before the subagent had its time"
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_of_a_subagent_that_has_ended_is_put_to_nobody() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_done", "title": "Done", "prompt": "Done" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_end", "subagent": "ses_done", "status": "completed" },
                    { "kind": "subagent_ask", "subagent": "ses_done", "id": "call_late", "tool_kind": "read",
                      "title": "Read /tmp/late", "raw_input": { "path": "/tmp/late" }, "output": "late" },
                    { "kind": "text", "text": "Fin." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    send(&mut peer, None, "Go");
    read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "request" && v["state"] == "waiting"),
            "a subagent that ended asked: {v}"
        );
        v["event"] == "text" && v["text"] == "Fin."
    });
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_mode_set_while_a_subagent_works_is_the_sessions_before_the_harness_goes_on() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_waits", "title": "Waits", "prompt": "Wait" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_ask", "subagent": "ses_waits", "id": "call_child", "tool_kind": "read",
                      "title": "Read /tmp/example", "raw_input": { "path": "/tmp/example" }, "output": "example" },
                    { "kind": "subagent_end", "subagent": "ses_waits", "status": "completed" },
                    { "kind": "text", "text": "Reported." },
                    { "kind": "ask", "id": "call_make", "title": "make", "raw_input": { "command": "make" } }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "Go", "cwd": "/tmp", "mode": "full-access" }),
    )
    .unwrap();
    let sent = read_until(&mut peer, |v| v.get("reply").is_some());
    let thread = sent["thread"].as_str().unwrap().to_string();
    let turn = sent["turn"].as_u64().unwrap();
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");

    let set = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": thread, "mode": "ask-first" }),
    );
    assert_eq!(set["reply"], "mode-set", "{set}");
    write_frame(
        &mut peer,
        &json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    )
    .unwrap();
    let make = read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "act" && v["title"] == "make" && v["state"] == "done"),
            "the command ran without asking: {v}"
        );
        v["event"] == "request" && v["state"] == "waiting" && v["title"] == "make"
    });
    assert_eq!(make["turn"], turn + 1, "{make}");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][1]["mode"], "ask-first", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn launch_history(turns: Vec<Value>) -> Value {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &json!({"turns":turns}));
    let mut lever = Stub::new(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let mut thread = None;
    for step in turns {
        let (id, turn) = send(&mut peer, thread.as_deref(), step["match"].as_str().unwrap());
        turn_events(&mut peer, &id, turn);
        thread = Some(id);
    }
    let record = resume(&mut peer, &thread.unwrap());
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    record["turns"].clone()
}

fn ask_again(id: &str, prompt: &str) -> Value {
    json!({"kind":"act","id":id,"title":"subagent","tool_kind":"think","status":"in_progress",
           "raw_input":{"description":"Check","agent":"general","prompt":prompt,"sessionID":"ses_check"}})
}

#[test]
fn goal_shutdown_a_launch_in_a_harness_turn_keeps_its_origin_when_the_reply_is_late() {
    for state in ["completed", "failed"] {
        let dir = TempDir::new();
        let script = write_script(
            &dir.0,
            &json!({"modes":true,"turns":[
                {"match":"Plan","steps":[{"kind":"text","text":"Ready."}]},
                {"match":"Read","steps":[
                  {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read the index"},
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  {"kind":"text","text":"Read."}
                ], "after":[
                  {"kind":"text","text":"Checking the dates."},ask_again("dates","Check dates")
                ]},
                {"match":"Names","steps":[
                    {"kind":"act_update","id":"dates","status":state,"content":"Reply"},
                    {"kind":"text","text":"Names checked."}
                ],"after": [{"kind":"subagent_stall","subagent":"ses_check"}]}
            ]}),
        );
        let mut lever = Stub::new(&script)
            .lever_args(&["--wake-quiet-ms", "200"])
            .start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let mut control = handshake(&lever.person);
        let folder = dir.0.join("book");
        std::fs::create_dir(&folder).unwrap();
        let project = ask_lever(&mut control, json!({"op":"open-project","path":folder}))["project"].clone();
        let sent = ask_lever(
            &mut peer,
            json!({"op":"send","conversation":project,"project":project,"draft_key":"start","instance":"opencode","mode":"ask-first","cwd":folder,"text":"Plan"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        turn_events(&mut peer, thread, 1);
        let [dates, names] = [(1, "Dates"), (2, "Names")].map(|(key, title)| {
            let saved = ask_lever(
                &mut control,
                json!({"op":"change-goal","project":project,"thread":thread,"version":1,
                "key":format!("{key:032x}"),"change":{"kind":"add","turn":1,"text":title}}),
            );
            assert_eq!(saved["reply"], "goal-changed", "{saved}");
            saved["goal"]["goal"].clone()
        });
        let send_for = |peer: &mut UnixStream, goal: &Value, text: &str| {
            let sent = ask_lever(
                peer,
                json!({"op":"send","thread":thread,"conversation":project,
                "draft_key":text,"workspace":{"type":"root","folder":folder},"expected_mode":"ask-first",
                "text":text,"goal":{"goal":goal,"expected_revision":1}}),
            );
            assert_eq!(sent["reply"], "sent", "{sent}");
        };
        send_for(&mut peer, &dates, "Read");
        read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == 3);
        send_for(&mut peer, &names, "Names");
        turn_events(&mut peer, thread, 4);
        let r = resume(&mut control, thread);
        let turns = &r["turns"];
        assert_eq!(turns[2]["origin"], "harness", "{r}");
        assert_eq!(turns[2]["answer"], "Checking the dates.", "{r}");
        assert!(
            turns[3]["subagents"][0].is_null() && turns[3]["acts"][0].is_null(),
            "{r}"
        );
        assert_eq!(turns[1]["subagents"][0]["state"], "done", "{r}");
        let helper = &turns[2]["subagents"][0];
        if state == "completed" {
            assert_eq!(helper["state"], "working", "{r}");
            assert_eq!(helper["messages"][0]["text"], "Check dates", "{r}");
            let stop = |peer: &mut UnixStream, goal: &Value, key: u8| {
                let saved = ask_lever(
                    peer,
                    json!({"op":"change-goal","project":project,"thread":thread,"version":1,
                    "key":format!("{key:032x}"),"change":{"kind":"stop","goal":goal,"expected_revision":1}}),
                );
                assert_eq!(saved["reply"], "goal-changed", "{saved}");
            };
            stop(&mut control, &names, 3);
            let page = ask_lever(
                &mut control,
                json!({"op":"project-goals","project":project,"thread":thread,"version":1}),
            );
            assert_eq!(page["goals"][0]["scope"]["background"], 1, "{page}");
            stop(&mut control, &dates, 4);
            read_until(&mut peer, |v| {
                v["event"] == "subagent" && v["subagent"] == helper["subagent"] && v["state"] == "stopped"
            });
        } else {
            assert_eq!(helper["state"], "failed", "{r}");
        }
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_the_first_request_belongs_to_the_launch_before_its_status() {
    for kind in ["subagent_ask", "subagent_act"] {
        let early = json!({"kind":kind,"subagent":"ses_dates","id":"read","tool_kind":"read","title":"Read index","raw_input":{"path":"/tmp/example"},"wait_for_answer":false,"status":"completed"});
        let turns = launch_history(vec![
            json!({"match":"Dates","steps":[
                {"kind":"subagent_start","id":"ses_dates","title":"Dates","prompt":"Check dates","call":"dates","hold_launcher":true},
                {"kind":"text","text":"Waiting for dates."}
            ]}),
            json!({"match":"Names","steps":[
                early,
                {"kind":"subagent_end","subagent":"ses_dates","status":"created"},
                {"kind":"act_update","id":"dates","status":"completed","raw_output":{"metadata":{"sessionID":"ses_dates","status":"running"}}},
                {"kind":"subagent_end","subagent":"ses_dates","status":"completed"},
                {"kind":"text","text":"Names checked."}
            ]}),
        ]);
        let helper = &turns[0]["subagents"][0];
        assert_eq!(helper["state"], "done", "{kind}: {turns}");
        assert_eq!(helper["acts"][0]["title"], "Read index", "{kind}: {turns}");
        assert!(turns[1]["subagents"][0].is_null(), "{kind}: {turns}");
        if kind == "subagent_ask" {
            assert_eq!(turns[0]["requests"][0]["subagent"], helper["subagent"], "{turns}");
            assert!(turns[1]["requests"][0].is_null(), "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_messages_from_a_new_helper_belong_to_the_call_that_started_it() {
    for with_text in [true, false] {
        let dir = TempDir::new();
        let mut after = vec![];
        if with_text {
            after.push(json!({"kind":"text","text":"Checking."}));
        }
        after.extend([
            json!({"kind":"subagent_start","id":"ses_dates","title":"Dates","prompt":"Check dates","call":"dates","hold_launcher":true}),
            json!({"kind":"subagent_end","subagent":"ses_index","status":"completed"})
        ]);
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"Read","steps":[
                    {"kind":"subagent_start","id":"ses_index","title":"Index","prompt":"Read"},
                    {"kind":"text","text":"Read."}
                ],"after":after},
                {"match":"Names","steps":[
                    {"kind":"subagent_end","subagent":"ses_dates","status":"created"},
                    {"kind":"subagent_text","subagent":"ses_dates","text":"Date found."},
                    {"kind":"subagent_end","subagent":"ses_dates","status":"completed"},
                    {"kind":"act_update","id":"dates","status":"completed","raw_output":{"metadata":{"sessionID":"ses_dates","status":"running"}}},
                    {"kind":"text","text":"Names checked."}
                ]}
            ]}),
        );
        let mut lever = Stub::new(&script)
            .lever_args(&["--wake-quiet-ms", "200"])
            .start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, first) = send(&mut peer, None, "Read");
        read_until(&mut peer, |v| {
            v["event"] == "subagent" && v["title"] == "Index" && v["state"] == "done"
        });
        if with_text {
            read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first + 1);
        }
        let (_, names) = send(&mut peer, Some(&thread), "Names");
        turn_events(&mut peer, &thread, names);
        let r = resume(&mut peer, &thread);
        let turns = r["turns"].as_array().unwrap();
        assert!(turns.last().unwrap()["subagents"][0].is_null(), "{r}");
        let index = &turns[0]["subagents"][0]["subagent"];
        assert!(index.is_string(), "{r}");
        let dates: Vec<_> = turns
            .iter()
            .flat_map(|t| t["subagents"].as_array().unwrap())
            .filter(|s| s["subagent"] != *index)
            .collect();
        assert_eq!(dates.len(), 1, "{r}");
        assert_eq!(dates[0]["state"], "done", "{r}");
        assert_eq!(r["working"], false, "{r}");
        assert_eq!(dates[0]["messages"][0]["text"], "Date found.", "{r}");
        assert_eq!(dates[0]["messages"][1]["text"], "Check dates", "{r}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_a_nested_launch_keeps_the_report_that_started_the_sender() {
    for state in ["completed", "failed"] {
        let dir = TempDir::new();
        let mut inner = ask_again("inner", "Check the day");
        inner["kind"] = json!("subagent_act");
        inner["subagent"] = json!("ses_check");
        inner["raw_input"]["sessionID"] = json!("ses_day");
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"Read","steps":[
                    {"kind":"subagent_start","id":"ses_check","title":"Index","prompt":"Read"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"subagent_start","id":"ses_day","title":"Day","prompt":"Read a page"},
                    {"kind":"subagent_end","subagent":"ses_day","status":"completed"},
                    {"kind":"text","text":"Read."}
                ],"after":[
                    {"kind":"text","text":"Checking."},ask_again("dates","Check dates"),
                    {"kind":"subagent_end","subagent":"ses_check","status":"running"},
                    inner,
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"act_update","id":"dates","status":"completed","content":"Sent"}
                ]},
                {"match":"Names","steps":[
                    ask_again("names","Check names"),
                    {"kind":"act_update","id":"names","status":"completed","content":"Sent"},
                    {"kind":"subagent_act","subagent":"ses_check","id":"inner","update":true,"title":"subagent","tool_kind":"think","status":state,"content":"Reply"},
                    {"kind":"text","text":"Names checked."}
                ]}
            ]}),
        );
        let mut lever = Stub::new(&script)
            .lever_args(&["--wake-quiet-ms", "200"])
            .start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, first) = send(&mut peer, None, "Read");
        read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first + 1);
        let (_, names) = send(&mut peer, Some(&thread), "Names");
        turn_events(&mut peer, &thread, names);
        let r = resume(&mut peer, &thread);
        let turns = &r["turns"];
        let current = &turns[2]["subagents"];
        assert_eq!(current.as_array().unwrap().len(), 1, "{r}");
        assert_eq!(current[0]["messages"][0]["text"], "Check names", "{r}");
        assert!(current[0]["acts"][0].is_null(), "{r}");
        let old = &turns[1]["subagents"];
        assert_eq!(old[0]["state"], "done", "{r}");
        assert_eq!(
            old[1]["state"],
            if state == "completed" { "working" } else { "failed" },
            "{r}"
        );
        if state == "completed" {
            assert_eq!(old[1]["messages"][0]["text"], "Check the day", "{r}");
        }
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_a_new_turn_cannot_release_a_stopped_turns_unreported_launch() {
    for reuse in [false, true] {
        let dir = TempDir::new();
        let child = if reuse { "ses_old" } else { "ses_dates" };
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"Plan","steps":[
                    {"kind":"subagent_start","id":"ses_old","title":"Reader","prompt":"Read"},
                    {"kind":"subagent_end","subagent":"ses_old","status":"completed"},
                    {"kind":"text","text":"Ready."}
                ]},
                {"match":"Dates","stall":true,"steps":[
                    {"kind":"subagent_start","id":child,"title":"Dates","prompt":"Check dates","call":"dates","hold_launcher":true},
                    {"kind":"text","text":"Checking dates."}
                ]},
                {"match":"Names","steps":[
                    {"kind":"subagent_end","subagent":child,"status":"created"},
                    {"kind":"subagent_end","subagent":child,"status":"interrupted"},
                    {"kind":"text","text":"Names checked."}
                ]}
            ]}),
        );
        let mut lever = Stub::new(&script).start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, plan) = send(&mut peer, None, "Plan");
        turn_events(&mut peer, &thread, plan);
        let (_, dates) = send(&mut peer, Some(&thread), "Dates");
        read_until(&mut peer, |v| v["event"] == "text" && v["turn"] == dates);
        write_frame(&mut peer, &json!({"op":"stop","thread":thread,"turn":dates})).unwrap();
        assert_eq!(
            turn_events(&mut peer, &thread, dates).last().unwrap()["event"],
            "stopped"
        );
        let (_, names) = send(&mut peer, Some(&thread), "Names");
        turn_events(&mut peer, &thread, names);
        let turns = &resume(&mut peer, &thread)["turns"];
        assert_eq!(turns[0]["subagents"][0]["state"], "done", "{turns}");
        assert_eq!(turns[1]["subagents"][0]["state"], "stopped", "{turns}");
        assert_eq!(turns[2]["state"], "done", "{turns}");
        assert!(turns[2]["subagents"][0].is_null(), "{turns}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_a_refused_reuse_follows_its_parent_when_confirmed() {
    let mut inner = ask_again("child", "Check the page");
    inner["kind"] = json!("subagent_act");
    inner["subagent"] = json!("ses_check");
    inner["raw_input"]["sessionID"] = json!("ses_inner");
    let turns = launch_history(vec![
        json!({"match":"Plan","steps":[
            {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
            {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
            {"kind":"subagent_start","id":"ses_inner","title":"Pages","prompt":"Read pages"},
            {"kind":"subagent_end","subagent":"ses_inner","status":"completed"},
            {"kind":"text","text":"Ready."}
        ]}),
        json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
        json!({"match":"Names","steps":[
            ask_again("names","Check names"),
            {"kind":"subagent_end","subagent":"ses_check","status":"running"},
            inner,
            {"kind":"subagent_act","subagent":"ses_check","id":"child","title":"subagent","tool_kind":"think","status":"failed","update":true,"content":"Refused"},
            {"kind":"act_update","id":"names","status":"failed","content":"Refused"},
            {"kind":"act_update","id":"dates","status":"completed","content":"ok"},
            {"kind":"text","text":"Names checked."}
        ]}),
    ]);
    assert_eq!(turns[0]["subagents"][1]["state"], "done", "{turns}");
    assert_eq!(turns[1]["subagents"][0]["state"], "working", "{turns}");
    assert_eq!(turns[1]["subagents"][1]["state"], "failed", "{turns}");
    assert!(turns[2]["subagents"][0].is_null(), "{turns}");
}

#[test]
fn goal_shutdown_a_stopped_sender_can_finish_before_its_nested_launch_is_confirmed() {
    let dir = TempDir::new();
    let mut old = ask_again("old", "Read the notes");
    old["raw_input"]["sessionID"] = json!("ses_nested");
    let mut inner = ask_again("inner", "Read the page");
    inner["raw_input"]["sessionID"] = json!("ses_nested");
    inner["kind"] = json!("subagent_act");
    inner["subagent"] = json!("ses_check");
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"Read","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                {"kind":"subagent_start","id":"ses_nested","title":"Details","prompt":"Read details"},
                {"kind":"subagent_end","subagent":"ses_nested","status":"completed"},
                {"kind":"text","text":"Read."}
            ]},
            {"match":"Dates","steps":[ask_again("dates","Check dates"),old,{"kind":"text","text":"Waiting."}]},
            {"match":"Names","steps":[ask_again("names","Check names"),
                {"kind":"subagent_end","subagent":"ses_check","status":"running"},{"kind":"text","text":"Checking."}]},
            {"match":"Pages","steps":[
                inner,{"kind":"subagent_end","subagent":"ses_nested","status":"running"},
                {"kind":"act_update","id":"old","status":"failed","content":"Refused"},
                {"kind":"subagent_end","subagent":"ses_check","status":"interrupted"},
                {"kind":"act_update","id":"names","status":"failed","content":"Refused"},
                {"kind":"act_update","id":"dates","status":"completed","content":"ok"},
                {"kind":"subagent_end","subagent":"ses_nested","status":"interrupted"},
                {"kind":"text","text":"Pages checked."}
            ]}
        ]}),
    );
    let mut lever = Stub::new(&script)
        .lever_args(&["--stop-timeout-ms", "10000"])
        .start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, one) = send(&mut peer, None, "Read");
    turn_events(&mut peer, &thread, one);
    for text in ["Dates", "Names"] {
        let (_, next) = send(&mut peer, Some(&thread), text);
        turn_events(&mut peer, &thread, next);
    }
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"stop","thread":thread}))["reply"],
        "ok"
    );
    let (_, next) = send(&mut peer, Some(&thread), "Pages");
    turn_events(&mut peer, &thread, next);
    let r = resume(&mut peer, &thread);
    let turns = &r["turns"];
    assert_eq!(turns[3]["state"], "done", "{r}");
    assert_eq!(turns[1]["subagents"][0]["state"], "stopped", "{r}");
    assert_eq!(turns[1]["subagents"][1]["state"], "stopped", "{r}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_an_early_nested_launch_stays_with_the_accepted_parent() {
    for (ok, fail, owner) in [("dates", "names", 1), ("names", "dates", 2)] {
        for parent_first in [true, false] {
            let status = json!({"kind":"subagent_end","subagent":"ses_check","status":"running"});
            let nested = json!({"kind":"subagent_start","id":"ses_nested","title":"Nested","prompt":"Read details","launched_by":"ses_check"});
            let [first, second] = if parent_first {
                [status, nested]
            } else {
                [nested, status]
            };
            let turns = launch_history(vec![
                json!({"match":"Read","steps":[
                  {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  {"kind":"text","text":"Read."}
                ]}),
                json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
                json!({"match":"Names","steps":[
                  ask_again("names","Check names"),first,second,
                  {"kind":"act_update","id":fail,"status":"failed","content":"Refused"},
                  {"kind":"act_update","id":ok,"status":"completed","content":"ok"},
                  {"kind":"text","text":"Next."}
                ]}),
            ]);
            assert_eq!(turns[0]["subagents"].as_array().unwrap().len(), 1, "{turns}");
            assert_eq!(turns[owner]["subagents"][1]["title"], "Nested", "{turns}");
            assert_eq!(turns[owner]["subagents"][1]["state"], "working", "{turns}");
            assert_eq!(
                turns[owner]["subagents"][1]["messages"][0]["text"], "Read details",
                "{turns}"
            );
            assert!(turns[3 - owner]["subagents"][0].is_null(), "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_two_competing_launches_stay_with_the_sender_of_the_accepted_branch() {
    for (ok, fail, owner) in [("dates", "names", 1), ("names", "dates", 2)] {
        let rejected = json!({"kind":"act_update","id":fail,"status":"failed","content":"Refused"});
        let accepted = json!({"kind":"act_update","id":ok,"status":"completed","content":"ok"});
        let earlier_call = json!({"kind":"act_update","id":"old","status":"failed","content":"Refused"});
        for [first, second, third] in [
            [&earlier_call, &rejected, &accepted],
            [&earlier_call, &accepted, &rejected],
            [&rejected, &earlier_call, &accepted],
            [&rejected, &accepted, &earlier_call],
            [&accepted, &earlier_call, &rejected],
            [&accepted, &rejected, &earlier_call],
        ] {
            let mut earlier = ask_again("old", "Keep checking");
            earlier["raw_input"]["sessionID"] = json!("ses_nested");
            let mut nested = ask_again("inner", "Check the page");
            nested["raw_input"]["sessionID"] = json!("ses_nested");
            nested["kind"] = json!("subagent_act");
            nested["subagent"] = json!("ses_check");
            let activity = [
                nested,
                json!({"kind":"subagent_end","subagent":"ses_nested","status":"running"}),
                json!({"kind":"subagent_text","subagent":"ses_nested","text":"Verified."}),
            ];
            for at in 0..=3 {
                let mut sequence = vec![
                    ask_again("names", "Check names"),
                    json!({"kind":"subagent_end","subagent":"ses_check","status":"running"}),
                    first.clone(),
                    second.clone(),
                    third.clone(),
                    json!({"kind":"text","text":"Next."}),
                ];
                sequence.splice(2 + at..2 + at, activity.clone());
                let turns = launch_history(vec![
                    json!({"match":"Read","steps":[
                      {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                      {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                      {"kind":"subagent_start","id":"ses_nested","title":"Details","prompt":"Read details"},
                      {"kind":"subagent_end","subagent":"ses_nested","status":"completed"},
                      {"kind":"text","text":"Read."}
                    ]}),
                    json!({"match":"Dates","steps":[ask_again("dates","Check dates"),earlier,{"kind":"text","text":"Waiting."}]}),
                    json!({"match":"Names","steps":sequence}),
                ]);
                let early_refusal = [first, second, third][..at].contains(&&earlier_call);
                assert_eq!(turns[0]["subagents"].as_array().unwrap().len(), 2, "{turns}");
                let mut live = Vec::new();
                let mut failed = Vec::new();
                for turn in [1, 2] {
                    for helper in turns[turn]["subagents"].as_array().unwrap() {
                        match helper["state"].as_str() {
                            Some("working") => live.push((turn, helper)),
                            Some("failed") => failed.push((turn, helper["error"].as_str())),
                            _ => panic!("unexpected helper state: {turns}"),
                        }
                    }
                }
                assert_eq!(
                    failed,
                    if early_refusal {
                        vec![(1, Some("Refused"))]
                    } else {
                        vec![]
                    },
                    "{turns}"
                );
                assert_eq!(live.len(), 2, "{turns}");
                assert_eq!(live[0].0, owner, "{turns}");
                assert_eq!(live[0].1["messages"][0]["text"], format!("Check {ok}"), "{turns}");
                assert_eq!(live[1].0, owner, "{turns}");
                assert_eq!(live[1].1["messages"][0]["text"], "Verified.", "{turns}");
            }
        }
    }
}

fn finished_inner_launch(reuse: bool, same_turn: bool) -> Value {
    let direct = |id, text| {
        let mut call = ask_again(id, text);
        call["raw_input"]["sessionID"] = json!("ses_nested");
        call
    };
    let mut inner = direct("inner", "Read a date");
    inner["kind"] = json!("subagent_act");
    inner["subagent"] = json!("ses_check");
    let mut turns = vec![
        json!({"match":"Read","steps":[
            {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
            {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
            {"kind":"subagent_start","id":"ses_nested","title":"Details","prompt":"Read details"},
            {"kind":"subagent_end","subagent":"ses_nested","status":"completed"},
            {"kind":"text","text":"Read."}
        ]}),
        json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
        json!({"match":"Names","steps":[
           ask_again("names","Check names"),{"kind":"subagent_end","subagent":"ses_check","status":"running"},
           inner,{"kind":"text","text":"Checking."}
        ]}),
    ];
    let mut steps = vec![
        direct("other", "Check details"),
        json!({"kind":"subagent_end","subagent":"ses_nested","status":"running"}),
        json!({"kind":"subagent_text","subagent":"ses_nested","text":"Verified."}),
        json!({"kind":"act_update","id":"other","status":"failed","content":"Refused"}),
        json!({"kind":"subagent_act","subagent":"ses_nested","id":"note","title":"subagent","tool_kind":"think","status":"in_progress","raw_input":{"description":"Read the note","agent":"general","prompt":"Read the note"}}),
        json!({"kind":"subagent_end","subagent":"ses_nested","status":"completed"}),
    ];
    if reuse {
        steps.push(direct("fresh", "Read a page"));
        steps.push(json!({"kind":"act_update","id":"fresh","status":"completed","content":"ok"}));
    }
    steps.extend([
        json!({"kind":"subagent_act","subagent":"ses_nested","id":"note","update":true,"title":"subagent","tool_kind":"think","status":"failed","content":"Refused"}),
        json!({"kind":"subagent_act","subagent":"ses_check","id":"inner","update":true,"title":"subagent","tool_kind":"think","status":"completed"}),
        json!({"kind":"act_update","id":"names","status":"failed","content":"Refused"}),
        json!({"kind":"act_update","id":"dates","status":"completed","content":"ok"}),
        json!({"kind":"text","text":"Next."})
    ]);
    if same_turn {
        let current = turns[2]["steps"].as_array_mut().unwrap();
        current.pop();
        current.extend(steps);
    } else {
        turns.push(json!({"match":"Pages","steps":steps}));
    }
    launch_history(turns)
}

#[test]
fn goal_shutdown_a_delayed_nested_prompt_keeps_its_own_run() {
    let turns = finished_inner_launch(false, false);
    let earlier = &turns[1]["subagents"][1];
    assert_eq!(earlier["state"], "done", "{turns}");
    assert_eq!(earlier["messages"][0]["text"], "Verified.", "{turns}");
    assert_eq!(earlier["messages"][1]["text"], "Read a date", "{turns}");
    assert_eq!(earlier["acts"][0]["state"], "failed", "{turns}");
}

#[test]
fn goal_shutdown_a_fresh_run_cannot_be_claimed_by_a_delayed_signal() {
    for same in [true, false] {
        let turns = finished_inner_launch(true, same);
        let earlier = &turns[1]["subagents"][1];
        let fresh = &turns[if same { 2 } else { 3 }]["subagents"][0];
        assert_eq!(earlier["state"], "done", "{turns}");
        assert_eq!(fresh["state"], "working", "{turns}");
        assert_ne!(earlier["subagent"], fresh["subagent"], "{turns}");
        assert_eq!(earlier["messages"][0]["text"], "Verified.", "{turns}");
        assert_eq!(earlier["messages"][1]["text"], "Read a date", "{turns}");
        assert_eq!(earlier["acts"][0]["state"], "failed", "{turns}");
        assert!(fresh["acts"][0].is_null(), "{turns}");
        assert_eq!(fresh["messages"][0]["text"], "Read a page", "{turns}");
        assert_eq!(fresh["messages"].as_array().unwrap().len(), 1, "{turns}");
    }
}

#[test]
fn goal_shutdown_the_stopped_prompt_catches_only_its_confirmed_nested_work() {
    for (fail, ok, index, expected) in [("dates", "names", 2, "stopped"), ("names", "dates", 1, "interrupted")] {
        let refused = json!({"kind":"act_update","id":"old","status":"failed","content":"Refused"});
        let waiting = json!({"kind":"text","text":""});
        for (before, after) in [(&refused, &waiting), (&waiting, &refused)] {
            for confirmed in [false, true] {
                let evidence = if confirmed {
                    accepted_inner("ses_check", "inner")
                } else {
                    waiting.clone()
                };
                let dir = TempDir::new();
                let gate = dir.0.join("finish");
                let mut old = ask_again("old", "Read the notes");
                old["raw_input"]["sessionID"] = json!("ses_nested");
                let mut inner = ask_again("inner", "Read the page");
                inner["raw_input"]["sessionID"] = json!("ses_nested");
                inner["kind"] = json!("subagent_act");
                inner["subagent"] = json!("ses_check");
                let script = write_script(
                    &dir.0,
                    &json!({"turns":[
                        {"match":"Read","steps":[
                            {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                            {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                            {"kind":"subagent_start","id":"ses_nested","title":"Details","prompt":"Read details"},
                            {"kind":"subagent_end","subagent":"ses_nested","status":"completed"},
                            {"kind":"text","text":"Read."}
                        ]},
                        {"match":"Dates","steps":[ask_again("dates","Check dates"),old,{"kind":"text","text":"Waiting."}]},
                        {"match":"Names","ignore_cancel":true,"steps":[
                            ask_again("names","Check names"),{"kind":"subagent_end","subagent":"ses_check","status":"running"},
                            inner,{"kind":"subagent_end","subagent":"ses_nested","status":"running"},
                            before,
                            {"kind":"text","text":"Checking."},
                            {"kind":"await_file","path":gate},
                            {"kind":"act_update","id":fail,"status":"failed","content":"Refused"},
                            {"kind":"act_update","id":ok,"status":"completed","content":"ok"},
                            after,evidence,
                            {"kind":"subagent_end","subagent":"ses_nested","status":"interrupted"},
                            {"kind":"subagent_end","subagent":"ses_check","status":"interrupted"}
                        ]}
                    ]}),
                );
                let mut lever = Stub::new(&script).start(&dir.0, my_uid());
                let mut peer = handshake(&lever.person);
                let mut control = handshake(&lever.person);
                let (thread, one) = send(&mut peer, None, "Read");
                turn_events(&mut peer, &thread, one);
                let (_, two) = send(&mut peer, Some(&thread), "Dates");
                turn_events(&mut peer, &thread, two);
                let (_, three) = send(&mut peer, Some(&thread), "Names");
                read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Checking.");
                assert_eq!(
                    ask_lever(&mut control, json!({"op":"stop","thread":thread,"turn":three}))["reply"],
                    "ok"
                );
                std::fs::write(gate, b"").unwrap();
                turn_events(&mut peer, &thread, three);
                let record = resume(&mut control, &thread);
                let helpers = &record["turns"][index]["subagents"];
                assert_eq!(helpers[0]["state"], expected, "{record}");
                let nested = if confirmed { expected } else { "interrupted" };
                assert_eq!(helpers[1]["state"], nested, "{confirmed} {record}");
                if confirmed {
                    assert_eq!(helpers[1]["messages"][0]["text"], "Read the page", "{record}");
                } else {
                    assert!(helpers[1]["messages"].as_array().unwrap().is_empty(), "{record}");
                }
                lever.signal(libc::SIGTERM);
                assert_eq!(lever.wait().code(), Some(0));
            }
        }
    }
}

#[test]
fn goal_shutdown_parallel_launches_that_name_helpers_late_keep_their_own_results() {
    for reverse in [false, true] {
        let mut replies = [
            json!({"kind":"act_update","id":"dates","status":"completed","raw_output":{"metadata":{"sessionID":"ses_dates","status":"running"}}}),
            json!({"kind":"act_update","id":"names","status":"completed","raw_output":{"metadata":{"sessionID":"ses_names","status":"running"}}}),
        ];
        if reverse {
            replies.reverse();
        }
        let turns = launch_history(vec![
            json!({"match":"Dates","steps":[
                {"kind":"subagent_start","id":"ses_dates","title":"Check","prompt":"Check dates","call":"dates","hold_launcher":true},
                {"kind":"text","text":"Checking."}
            ]}),
            json!({"match":"Names","steps":[
                {"kind":"subagent_start","id":"ses_names","title":"Check","prompt":"Check names","call":"names","hold_launcher":true},
                {"kind":"subagent_end","subagent":"ses_dates","status":"created"},
                {"kind":"subagent_end","subagent":"ses_names","status":"created"},
                {"kind":"subagent_text","subagent":"ses_dates","text":"Date found."},
                {"kind":"subagent_text","subagent":"ses_names","text":"Name found."},
                {"kind":"subagent_end","subagent":"ses_names","status":"completed"},
                {"kind":"subagent_end","subagent":"ses_dates","status":"completed"},
                replies[0],replies[1],
                {"kind":"text","text":"Checked."}
            ]}),
        ]);
        for (i, answer, prompt) in [(0, "Date found.", "Check dates"), (1, "Name found.", "Check names")] {
            let helpers = turns[i]["subagents"].as_array().unwrap();
            assert_eq!(helpers.len(), 1, "{turns}");
            let helper = &helpers[0];
            assert_eq!(helper["state"], "done", "{turns}");
            assert_eq!(helper["messages"].as_array().unwrap().len(), 2, "{turns}");
            assert_eq!(helper["messages"][0]["text"], answer, "{turns}");
            assert_eq!(helper["messages"][1]["text"], prompt, "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_competing_launches_keep_the_callback_that_started_a_helper() {
    for reuse in [false, true] {
        for with_text in [false, true] {
            for release in [false, true] {
                check_callback_owner(reuse, with_text, release);
            }
        }
    }
}

fn check_callback_owner(reuse: bool, with_text: bool, release: bool) {
    let dir = TempDir::new();
    let first = if reuse { "ses_check" } else { "ses_index" };
    let start = |id, session, prompt| {
        if reuse {
            ask_again(id, prompt)
        } else {
            json!({"kind":"subagent_start","id":session,"title":"Check","prompt":prompt,"call":id,"hold_launcher":true})
        }
    };
    let mut after = Vec::new();
    if with_text {
        after.push(json!({"kind":"text","text":"Checking names."}));
    }
    after.push(start("names", "ses_check", "Check names"));
    after.push(json!({"kind":"subagent_end","subagent":"ses_check","status":if reuse {"running"} else {"created"}}));
    if release {
        after.push(json!({"kind":"act_update","id":"dates","status":"failed","content":"Refused"}));
    }
    after.extend([
        json!({"kind":"act_update","id":"names","status":"completed","raw_output":{"metadata":{"sessionID":"ses_check","status":"running"}}}),
        json!({"kind":"subagent_text","subagent":"ses_check","text":"Name found."}),
        json!({"kind":"subagent_end","subagent":"ses_check","status":"completed"}),
    ]);
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"Read","steps":[
                {"kind":"subagent_start","id":first,"title":"Check","prompt":"Read"},
                {"kind":"subagent_end","subagent":first,"status":"completed"},
                {"kind":"text","text":"Read."}
            ]},
            {"match":"Dates","steps":[start("dates","ses_dates","Check dates"),{"kind":"text","text":"Checking."}]},
            {"match":"Names","steps":[{"kind":"text","text":"Ready."}],"after":after}
        ]}),
    );
    let mut lever = Stub::new(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, read) = send(&mut peer, None, "Read");
    turn_events(&mut peer, &thread, read);
    let (_, dates) = send(&mut peer, Some(&thread), "Dates");
    turn_events(&mut peer, &thread, dates);
    let (_, names) = send(&mut peer, Some(&thread), "Names");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "done");
    let r = resume(&mut peer, &thread);
    let turns = &r["turns"];
    let index = 2 + usize::from(with_text);
    assert_eq!(
        turns[index]["turn"],
        names + u64::from(with_text),
        "reuse {reuse}, text {with_text}, release {release}: {r}"
    );
    assert_eq!(turns[0]["subagents"].as_array().unwrap().len(), 1, "{r}");
    assert!(turns[1]["subagents"][0].is_null(), "{r}");
    let rows = turns[index]["subagents"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "reuse {reuse}, text {with_text}, release {release}: {r}");
    assert_eq!(rows[0]["state"], "done", "{r}");
    assert_eq!(rows[0]["messages"][0]["text"], "Check names", "{r}");
    assert_eq!(rows[0]["messages"][1]["text"], "Name found.", "{r}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_a_delayed_launch_keeps_its_reply_off_the_later_run() {
    for (ok, fail, owner) in [("dates", "names", 1), ("names", "dates", 2)] {
        let turns = launch_history(vec![
            json!({"match":"Read","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
            json!({"match":"Names","steps":[
              ask_again("names","Check names"),{"kind":"subagent_end","subagent":"ses_check","status":"running"},
              {"kind":"subagent_text","subagent":"ses_check","text":"Verified."},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Next."}
            ]}),
            json!({"match":"Pages","steps":[
               {"kind":"subagent_start","id":"ses_check","title":"Pages","prompt":"Check pages","call":"pages"},
               {"kind":"act_update","id":fail,"status":"failed","content":"Refused"},
               {"kind":"act_update","id":ok,"status":"completed","content":"ok"},
               {"kind":"text","text":"Counting."}
            ]}),
        ]);
        assert_eq!(turns[3]["subagents"][0]["state"], "working", "{turns}");
        assert_eq!(
            turns[3]["subagents"][0]["messages"].as_array().unwrap().len(),
            1,
            "{turns}"
        );
        assert_eq!(turns[owner]["subagents"][0]["state"], "done", "{turns}");
        assert!(
            turns[owner]["subagents"][0]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["text"] == "Verified."),
            "{turns}"
        );
        assert!(turns[3 - owner]["subagents"][0].is_null(), "{turns}");
    }
}

#[test]
fn goal_shutdown_only_a_confirmed_follow_up_owns_a_reused_helper() {
    for (anonymous, accepted, failed_first) in [
        (true, 1usize, true),
        (true, 1, false),
        (false, 2, true),
        (false, 2, false),
        (false, 1, true),
        (false, 1, false),
    ] {
        let second = if anonymous {
            json!({"kind":"subagent_start","id":"ses_other","title":"Names","prompt":"Check names","call":"names","hold_launcher":true})
        } else {
            ask_again("names", "Check names")
        };
        let (ok, fail) = if accepted == 1 {
            ("dates", "names")
        } else {
            ("names", "dates")
        };
        let mut answers = [
            json!({"kind":"act_update","id":fail,"status":"failed","content":"Refused"}),
            json!({"kind":"act_update","id":ok,"status":"completed","content":"ok"}),
        ];
        if !failed_first {
            answers.reverse();
        }
        let turns = launch_history(vec![
            json!({"match":"Read","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"First follow-up","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
            json!({"match":"Second follow-up","steps":[
              second,{"kind":"subagent_end","subagent":"ses_check","status": if anonymous {"created"}else{"running"}},
              answers[0],answers[1],{"kind":"text","text":"Next."}
            ]}),
        ]);
        assert_eq!(
            turns[0]["subagents"][0]["state"], "done",
            "{anonymous} {ok} {failed_first}: {turns}"
        );
        assert_eq!(
            turns[accepted]["subagents"][0]["state"], "working",
            "{anonymous} {ok} {failed_first}: {turns}"
        );
        assert_eq!(
            turns[accepted]["subagents"][0]["messages"][0]["text"],
            format!("Check {ok}"),
            "{turns}"
        );
        assert_eq!(turns[3 - accepted]["acts"][0]["state"], "failed", "{turns}");
        assert!(turns[3 - accepted]["subagents"][0].is_null(), "{turns}");
    }
}

#[test]
fn goal_shutdown_a_working_helper_can_ask_before_the_launcher_reports() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"Read","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                {"kind":"text","text":"Read."}
            ]},
            {"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]},
            {"match":"Names","steps":[
                ask_again("names","Check names"),
                {"kind":"subagent_end","subagent":"ses_check","status":"running"},
                {"kind":"subagent_ask","subagent":"ses_check","id":"read","tool_kind":"read","title":"Read chapter","raw_input":{"path":"/tmp/example"},"output":"example"},
                {"kind":"act_update","id":"names","status":"failed","content":"Refused"},
                {"kind":"act_update","id":"dates","status":"completed","content":"ok"},
                {"kind":"text","text":"Checking."}
            ]}
        ]}),
    );
    let mut lever = Stub::new(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Read");
    turn_events(&mut peer, &thread, turn);
    let (_, turn) = send(&mut peer, Some(&thread), "Dates");
    turn_events(&mut peer, &thread, turn);
    let (_, turn) = send(&mut peer, Some(&thread), "Names");
    let req = read_until(&mut peer, |v| {
        (v["event"] == "request" && v["state"] == "waiting") || v["event"] == "done"
    });
    assert_eq!(req["event"], "request", "{req}");
    let reply = ask_lever(
        &mut peer,
        json!({"op":"answer","thread":thread,"request":req["request"],"answer":"once"}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
    turn_events(&mut peer, &thread, turn);
    let record = resume(&mut peer, &thread);
    let turns = &record["turns"];
    assert_eq!(turns[0]["subagents"][0]["state"], "done", "{record}");
    assert_eq!(turns[1]["subagents"][0]["subagent"], req["subagent"], "{record}");
    assert_eq!(turns[1]["requests"][0]["subagent"], req["subagent"], "{record}");
    assert!(turns[2]["subagents"][0].is_null(), "{record}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn accepted_inner(parent: &str, id: &str) -> Value {
    json!({"kind":"subagent_act","subagent":parent,"id":id,"update":true,"title":"subagent","tool_kind":"think","status":"completed","content":"ok"})
}

#[test]
fn goal_shutdown_a_confirmed_parent_cannot_claim_an_unconfirmed_attempt_by_another_goal() {
    for parent_first in [false, true] {
        for ready_first in [false, true] {
            let mut inner = ask_again("inner", "Check the page");
            inner["kind"] = json!("subagent_act");
            inner["subagent"] = json!("ses_parent");
            let running = json!({"kind":"subagent_end","subagent":"ses_check","status":"running"});
            let parent = json!({"kind":"act_update","id":"parent","status":"completed","raw_output":{"metadata":{"sessionID":"ses_parent","status":"running"}}});
            let old = json!({"kind":"act_update","id":"old","status":"failed","content":"No results"});
            let accepted = accepted_inner("ses_parent", "inner");
            let mut steps = vec![
                json!({"kind":"subagent_start","id":"ses_parent","title":"Parent","prompt":"Check chapters","call":"parent","hold_launcher":true}),
            ];
            if parent_first {
                steps.push(parent.clone());
            }
            steps.extend([inner, running.clone(), old]);
            if !parent_first {
                steps.push(parent);
            }
            steps.push(json!({"kind":"subagent_end","subagent":"ses_check","status":"failed","error":"No results"}));
            steps.extend(if ready_first {
                [accepted, running]
            } else {
                [running, accepted]
            });
            steps.push(json!({"kind":"text","text":"Next."}));
            let turns = launch_history(vec![
                json!({"match":"Read","steps":[
                  {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  {"kind":"text","text":"Read."}
                ]}),
                json!({"match":"Dates","steps":[ask_again("old","Check dates"),{"kind":"text","text":"Waiting."}]}),
                json!({"match":"Names","steps":steps}),
            ]);
            let helpers: Vec<_> = turns
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|turn| turn["subagents"].as_array().unwrap())
                .collect();
            assert_eq!(helpers.len(), 4, "{parent_first} {ready_first}: {turns}");
            let failed = helpers.iter().find(|h| h["state"] == "failed").unwrap();
            assert_eq!(failed["error"], "No results", "{turns}");
            assert!(failed["messages"].as_array().unwrap().is_empty(), "{turns}");
            let new = turns[2]["subagents"].as_array().unwrap().last().unwrap();
            assert_eq!(new["state"], "working", "{turns}");
            assert_eq!(new["messages"][0]["text"], "Check the page", "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_a_failed_launcher_cannot_clear_a_stop_before_the_running_helper_is_identified() {
    for nested in [false, true] {
        for first_request in [false, true] {
            let dir = TempDir::new();
            let gate = dir.0.join("confirm");
            let failed = json!({"kind":"act_update","id":"dates","status":"failed","content":"No results"});
            let request = json!({"kind":"subagent_ask","subagent":"ses_check","id":"read","tool_kind":"read","title":"Read chapter","raw_input":{"path":"/tmp/example"},"output":"example","wait_for_answer":false});
            let [first, second] = if first_request {
                [request, failed]
            } else {
                [failed, request]
            };
            let mut names = ask_again("names", "Check names");
            let mut confirm = json!({"kind":"act_update","id":"names","status":"completed","content":"ok"});
            let mut turns = json!({"turns":[
                {"match":"Read","steps":[
                    {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"text","text":"Read."}
                ]},
                {"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]},
                {"match":"Names","steps":[]}
            ]});
            let mut steps = Vec::new();
            if nested {
                steps.push(json!({"kind":"subagent_start","id":"ses_parent","title":"Parent","prompt":"Check chapters","call":"parent"}));
                names["kind"] = json!("subagent_act");
                names["subagent"] = json!("ses_parent");
                confirm = accepted_inner("ses_parent", "names");
            }
            steps.extend([
                names,
                json!({"kind":"subagent_end","subagent":"ses_check","status":"running"}),
                first,
                second,
                json!({"kind":"text","text":"Checking."}),
                json!({"kind":"await_file","path":gate}),
                confirm,
                json!({"kind":"text","text":"Checked."}),
            ]);
            turns["turns"][2]["steps"] = json!(steps);
            let script = write_script(&dir.0, &turns);
            let mut lever = Stub::new(&script).start(&dir.0, my_uid());
            let mut peer = handshake(&lever.person);
            let mut control = handshake(&lever.person);
            let (thread, read) = send(&mut peer, None, "Read");
            turn_events(&mut peer, &thread, read);
            let (_, dates) = send(&mut peer, Some(&thread), "Dates");
            turn_events(&mut peer, &thread, dates);
            let (_, names) = send(&mut peer, Some(&thread), "Names");
            let request = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
            read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Checking.");
            let stopped = ask_lever(&mut control, json!({"op":"stop","thread":thread,"turn":dates}));
            assert_eq!(stopped["reply"], "ok", "{stopped}");
            let allow = json!({"op":"answer","thread":thread,"request":request["request"],"answer":"once"});
            let denied = ask_lever(&mut control, allow.clone());
            assert_eq!(denied["reply"], "error", "{denied}");
            std::fs::write(gate, b"").unwrap();
            turn_events(&mut peer, &thread, names);
            let answered = ask_lever(&mut control, allow);
            assert_eq!(answered["reply"], "ok", "{answered}");
            let turns = resume(&mut peer, &thread);
            assert_eq!(
                turns["turns"][2]["requests"][0]["subagent"], request["subagent"],
                "{turns}"
            );
            lever.signal(libc::SIGTERM);
            assert_eq!(lever.wait().code(), Some(0));
        }
    }
}

#[test]
fn goal_shutdown_another_attempt_in_the_same_turn_preserves_an_unsuccessful_run() {
    for (end, expected) in [
        ("failed", "failed"),
        ("cancelled", "stopped"),
        ("interrupted", "interrupted"),
    ] {
        let turns = launch_history(vec![json!({"match":"Read","steps":[
            {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read the index","call":"first"},
            {"kind":"subagent_text","subagent":"ses_check","text":"Part one."},
            {"kind":"subagent_end","subagent":"ses_check","status":end,"error":"Could not finish"},
            {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Try again","call":"retry"},
            {"kind":"subagent_text","subagent":"ses_check","text":"Part two."},
            {"kind":"text","text":"Reading."}
        ]})]);
        let helpers = turns[0]["subagents"].as_array().unwrap();
        assert_eq!(helpers.len(), 2, "{end}: {turns}");
        assert_eq!(helpers[0]["state"], expected, "{turns}");
        if end == "failed" {
            assert_eq!(helpers[0]["error"], "Could not finish", "{turns}");
        }
        assert_ne!(helpers[0]["subagent"], helpers[1]["subagent"], "{turns}");
        assert_eq!(helpers[1]["state"], "working", "{turns}");
        for (helper, expected) in helpers
            .iter()
            .zip([["Read the index", "Part one."], ["Try again", "Part two."]])
        {
            let messages = helper["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|message| message["text"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(messages, expected, "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_each_unsuccessful_run_survives_until_the_accepted_call_starts() {
    for failures in 2..=4 {
        for reply_after in 0..=failures {
            let mut script = vec![json!({"match":"Read","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]})];
            for id in ["dates", "names", "titles", "footnotes"].into_iter().take(failures) {
                script.push(json!({"match":id,"steps":[ask_again(id,id),{"kind":"text","text":"Waiting."}]}));
            }
            let mut steps = vec![ask_again("pages", "Check pages")];
            let started = json!({"kind":"subagent_end","subagent":"ses_check","status":"running"});
            let accepted = json!({"kind":"act_update","id":"pages","status":"completed","content":"ok"});
            for (i, id) in ["dates", "names", "titles", "footnotes"]
                .into_iter()
                .take(failures)
                .enumerate()
            {
                steps.extend([
                    started.clone(),
                    json!({"kind":"subagent_end","subagent":"ses_check","status":"failed","error":format!("No result for section {i}")}),
                    json!({"kind":"act_update","id":id,"status":"failed","content":"No results"}),
                ]);
                if reply_after == i {
                    steps.push(accepted.clone());
                }
            }
            steps.push(started);
            if reply_after == failures {
                steps.push(accepted);
            }
            steps.push(json!({"kind":"text","text":"Checking."}));
            script.push(json!({"match":"Pages","steps":steps}));
            let turns = launch_history(script);
            let helpers: Vec<_> = turns
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|turn| turn["subagents"].as_array().unwrap())
                .collect();
            assert_eq!(helpers.len(), failures + 2, "{failures} {reply_after}: {turns}");
            assert_eq!(helpers[0]["state"], "done", "{turns}");
            for (i, helper) in helpers[1..=failures].iter().enumerate() {
                assert_eq!(helper["state"], "failed", "{turns}");
                assert_eq!(helper["error"], format!("No result for section {i}"), "{turns}");
            }
            let pages = turns[failures + 1]["subagents"].as_array().unwrap().last().unwrap();
            assert_eq!(pages["state"], "working", "{turns}");
            assert_eq!(pages["messages"][0]["text"], "Check pages", "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_a_failure_with_no_calls_left_cannot_hold_up_new_work() {
    for first in ["pages", "notes"] {
        let second = if first == "pages" { "notes" } else { "pages" };
        let rejected = json!({"kind":"act_update","id":"names","status":"failed","content":"No results"});
        let accepted = json!({"kind":"act_update","id":first,"status":"completed","content":"ok"});
        let running = json!({"kind":"subagent_end","subagent":"ses_check","status":"running"});
        for steps in [
            [&rejected, &running, &accepted],
            [&running, &rejected, &accepted],
            [&running, &accepted, &rejected],
        ] {
            let turns = launch_history(vec![
                json!({"match":"Read","steps":[
                  {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  {"kind":"text","text":"Read."}
                ]}),
                json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
                json!({"match":"Names","steps":[ask_again("names","Check names"),running,
                  {"kind":"subagent_end","subagent":"ses_check","status":"failed","error":"No results"},
                  {"kind":"act_update","id":"dates","status":"failed","content":"No results"},
                  {"kind":"text","text":"Checking."}
                ]}),
                json!({"match":"Pages","steps":[ask_again("pages","pages"),{"kind":"text","text":"Waiting."}]}),
                json!({"match":"Notes","steps":[ask_again("notes","notes"),steps[0],steps[1],steps[2],
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  running,{"kind":"act_update","id":second,"status":"completed","content":"ok"},
                  {"kind":"text","text":"Next."}
                ]}),
            ]);
            for (index, id) in [(3, "pages"), (4, "notes")] {
                let helpers = turns[index]["subagents"].as_array().unwrap();
                assert_eq!(helpers.len(), 1, "{steps:?} {turns}");
                assert_eq!(helpers[0]["messages"][0]["text"], id, "{steps:?} {turns}");
                assert_eq!(
                    helpers[0]["state"],
                    if id == first { "done" } else { "working" },
                    "{steps:?} {turns}"
                );
            }
            assert_eq!(turns[2]["subagents"][0]["error"], "No results", "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_two_accepted_follow_ups_cannot_choose_the_owner_of_a_shared_run() {
    let names = json!({"kind":"act_update","id":"names","status":"completed","content":"ok"});
    let pages = json!({"kind":"act_update","id":"pages","status":"completed","content":"ok"});
    let running = json!({"kind":"subagent_end","subagent":"ses_check","status":"running"});
    let next = ask_again("pages", "Check pages");
    for steps in [
        [&names, &next, &running, &pages],
        [&next, &names, &running, &pages],
        [&next, &running, &names, &pages],
        [&next, &running, &pages, &names],
    ] {
        let answer = json!({"kind":"subagent_text","subagent":"ses_check","text":"Second response."});
        for (first, second) in [(&running, &answer), (&answer, &running)] {
            let turns = launch_history(vec![
                json!({"match":"Read","steps":[
                  {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  {"kind":"text","text":"Read."}
                ]}),
                json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
                json!({"match":"Names","steps":[ask_again("names","Check names"),running,
                  {"kind":"subagent_end","subagent":"ses_check","status":"failed","error":"No results"},
                  {"kind":"act_update","id":"dates","status":"failed","content":"No results"},
                  {"kind":"text","text":"Checking."}
                ]}),
                json!({"match":"Pages","steps":[steps[0],steps[1],steps[2],steps[3],
                  {"kind":"subagent_text","subagent":"ses_check","text":"First response."},
                  {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                  first,second,
                  {"kind":"text","text":"Next."}
                ]}),
            ]);
            let helpers: Vec<_> = turns
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|turn| turn["subagents"].as_array().unwrap())
                .collect();
            assert!(
                helpers
                    .iter()
                    .flat_map(|h| h["messages"].as_array().unwrap())
                    .all(|m| m["text"] != "Check pages" && m["text"] != "Check names"),
                "{steps:?} {turns}"
            );
            assert_eq!(helpers.len(), 4, "{steps:?} {turns}");
            assert_eq!(helpers[1]["state"], "failed", "{turns}");
            assert_eq!(helpers[2]["state"], "done", "{turns}");
            assert_eq!(helpers[2]["messages"][0]["text"], "First response.", "{turns}");
            assert_eq!(helpers[3]["state"], "working", "{turns}");
            assert_eq!(helpers[3]["messages"][0]["text"], "Second response.", "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_a_failed_run_and_the_next_launch_have_separate_records() {
    for (failed, accepted, owner) in [("dates", "names", 2), ("names", "dates", 1)] {
        for (end, state) in [
            ("failed", "failed"),
            ("cancelled", "stopped"),
            ("interrupted", "interrupted"),
        ] {
            let stopped = json!({"kind":"subagent_end","subagent":"ses_check","status":end,"error":"No results"});
            let refused = json!({"kind":"act_update","id":failed,"status":"failed","content":"No results"});
            let confirmed = json!({"kind":"act_update","id":accepted,"status":"completed","content":"ok"});
            let started = json!({"kind":"subagent_end","subagent":"ses_check","status":"running"});
            for order in [
                [&stopped, &refused, &confirmed, &started],
                [&stopped, &refused, &started, &confirmed],
                [&stopped, &confirmed, &refused, &started],
                [&stopped, &confirmed, &started, &refused],
                [&stopped, &started, &refused, &confirmed],
                [&stopped, &started, &confirmed, &refused],
                [&refused, &stopped, &confirmed, &started],
                [&refused, &stopped, &started, &confirmed],
            ] {
                let turns = launch_history(vec![
                    json!({"match":"Read","steps":[
                      {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                      {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                      {"kind":"text","text":"Read."}
                    ]}),
                    json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
                    json!({"match":"Names","steps":[
                      ask_again("names","Check names"),started,order[0],order[1],order[2],order[3],
                      {"kind":"text","text":"Next."}
                    ]}),
                ]);
                let helpers: Vec<_> = turns
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|turn| turn["subagents"].as_array().unwrap())
                    .collect();
                assert_eq!(helpers.len(), 3, "{order:?} {turns}");
                assert_eq!(turns[0]["subagents"][0]["state"], "done", "{order:?} {turns}");
                assert_eq!(
                    helpers.iter().filter(|helper| helper["state"] == state).count(),
                    1,
                    "{order:?} {turns}"
                );
                let working = turns[owner]["subagents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|helper| helper["state"] == "working")
                    .unwrap_or_else(|| panic!("{order:?} {turns}"));
                assert_eq!(
                    working["messages"][0]["text"],
                    format!("Check {accepted}"),
                    "{order:?} {turns}"
                );
            }
        }
    }
}

#[test]
fn goal_shutdown_a_resumed_helper_can_ask_or_act_before_its_status() {
    for kind in ["subagent_ask", "subagent_act"] {
        let turns = launch_history(vec![
            json!({"match":"Read","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
            json!({"match":"Names","steps":[
                {"kind":kind,"subagent":"ses_check","id":"read","tool_kind":"read","title":"Read index","raw_input":{"path":"/tmp/example"},"wait_for_answer":false,"status":"completed"},
                {"kind":"subagent_end","subagent":"ses_check","status":"running"},
                {"kind":"act_update","id":"dates","status":"completed","content":"ok"},
                {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                {"kind":"text","text":"Names checked."}
            ]}),
        ]);
        let helper = &turns[1]["subagents"][0];
        assert_eq!(helper["state"], "done", "{kind}: {turns}");
        assert_eq!(helper["acts"][0]["title"], "Read index", "{kind}: {turns}");
        assert!(turns[0]["subagents"][0]["acts"][0].is_null(), "{turns}");
        assert!(turns[2]["subagents"][0].is_null(), "{kind}: {turns}");
        if kind == "subagent_ask" {
            assert_eq!(turns[1]["requests"][0]["subagent"], helper["subagent"], "{turns}");
            assert!(turns[0]["requests"][0].is_null(), "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_a_competing_refusal_preserves_the_accepted_answer() {
    for (ok, fail, owner) in [("dates", "names", 1), ("names", "dates", 2)] {
        let turns = launch_history(vec![
            json!({"match":"Read","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"Dates","steps":[ask_again("dates","Check dates"),{"kind":"text","text":"Waiting."}]}),
            json!({"match":"Names","steps":[
              ask_again("names","Check names"),{"kind":"subagent_end","subagent":"ses_check","status":"running"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"act_update","id":ok,"status":"completed","content":"ok"},
              {"kind":"act_update","id":fail,"status":"failed","content":"Refused"},
              {"kind":"text","text":"Next."}
            ]}),
        ]);
        assert_eq!(turns[owner]["subagents"][0]["state"], "done", "{turns}");
        assert_eq!(turns[3 - owner]["acts"][0]["state"], "failed", "{turns}");
        assert!(turns[3 - owner]["subagents"][0].is_null(), "{turns}");
    }
}

#[test]
fn goal_shutdown_ambiguous_running_status_cannot_make_every_pending_call_the_launcher() {
    for (refused, accepted) in [("dates", "names"), ("names", "dates")] {
        let turns = launch_history(vec![
            json!({"match":"First","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"Next","steps":[
              ask_again("dates","Check dates"),
              ask_again("names","Check names"),
              {"kind":"subagent_end","subagent":"ses_check","status":"running"},
              {"kind":"act_update","id":refused,"status":"failed","content":"Refused"},
              {"kind":"act_update","id":accepted,"status":"completed","content":"ok"},
              {"kind":"text","text":"Next."}
            ]}),
        ]);
        assert_eq!(turns[1]["subagents"][0]["state"], "working", "{refused}: {turns}");
        assert_eq!(turns[1]["acts"][0]["state"], "failed", "{turns}");
        assert_eq!(
            turns[1]["subagents"][0]["messages"][0]["text"],
            format!("Check {accepted}"),
            "{turns}"
        );
    }
}

#[test]
fn goal_shutdown_each_accepted_follow_up_gets_its_own_run() {
    for (intervening, status_first) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut runs = vec![
            json!({"match":"Read","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"Checks","steps":[
              ask_again("dates","Check dates"),ask_again("names","Check names"),
              {"kind":"subagent_end","subagent":"ses_check","status":"running"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"act_update","id":"dates","status":"completed","content":"ok"},
              {"kind":"text","text":"Waiting."}
            ]}),
        ];
        if intervening {
            runs.push(json!({"match":"Other","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Pages","prompt":"Count pages","call":"pages"},
                {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                {"kind":"text","text":"Counted."}
            ]}));
        }
        let mut last = Vec::new();
        if status_first {
            last.push(json!({"kind":"subagent_end","subagent":"ses_check","status":"running"}));
        }
        last.push(json!({"kind":"act_update","id":"names","status":"completed","content":"ok"}));
        last.push(json!({"kind":"text","text":"Next."}));
        runs.push(json!({"match":"Last","steps":last}));
        let turns = launch_history(runs);
        let checks = turns[1]["subagents"].as_array().unwrap();
        assert_eq!(checks.len(), 1 + usize::from(intervening), "{turns}");
        assert_eq!(
            checks.last().unwrap()["state"],
            "working",
            "{intervening} {status_first}: {turns}"
        );
        let prompts: Vec<_> = checks
            .iter()
            .flat_map(|c| c["messages"].as_array().unwrap())
            .map(|msg| msg["text"].as_str().unwrap())
            .collect();
        assert_eq!(prompts, ["Check dates", "Check names"], "{turns}");
        if intervening {
            assert_eq!(checks[0]["state"], "done", "{turns}");
            assert_eq!(turns[2]["subagents"][0]["state"], "done", "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_an_untaken_follow_up_keeps_the_completed_result_in_its_turn() {
    for across_turns in [false, true] {
        let mut steps = vec![
            json!({"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"}),
            json!({"kind":"subagent_text","subagent":"ses_check","text":"Read."}),
            json!({"kind":"subagent_end","subagent":"ses_check","status":"completed"}),
            ask_again("dates", "Check dates"),
        ];
        let mut script = Vec::new();
        if across_turns {
            steps.push(json!({"kind":"text","text":"Waiting."}));
            script.push(json!({"match":"Read","steps":steps}));
            steps = vec![
                json!({"kind":"subagent_start","id":"ses_check","title":"Pages","prompt":"Check pages","call":"pages"}),
                json!({"kind":"subagent_end","subagent":"ses_check","status":"completed"}),
            ];
        }
        steps.push(json!({"kind":"act_update","id":"dates","status":"failed","content":"Refused"}));
        steps.push(json!({"kind":"text","text":"Done."}));
        script.push(json!({"match":"Last","steps":steps}));
        let turns = launch_history(script);
        let first = &turns[0]["subagents"];
        assert_eq!(first.as_array().unwrap().len(), 1, "{turns}");
        assert_eq!(first[0]["state"], "done", "{turns}");
        assert_eq!(first[0]["title"], "Reader", "{turns}");
        assert_eq!(first[0]["messages"][1]["text"], "Read.", "{turns}");
        assert_eq!(turns[0]["acts"][0]["state"], "failed", "{turns}");
        if across_turns {
            assert_eq!(turns[1]["subagents"][0]["state"], "done", "{turns}");
            assert_eq!(turns[1]["subagents"][0]["title"], "Pages", "{turns}");
        }
    }
}

#[test]
fn goal_shutdown_refusal_of_an_idle_helper_leaves_an_earlier_call_pending() {
    for late in [
        json!({"kind":"subagent_end","subagent":"ses_check","status":"running"}),
        json!({"kind":"act_update","id":"held","status":"completed","content":"ok"}),
    ] {
        let turns = launch_history(vec![
            json!({"match":"First","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
              {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
              {"kind":"text","text":"Read."}
            ]}),
            json!({"match":"Second","steps":[
              ask_again("held","Check dates"),
              {"kind":"text","text":"Waiting."}
            ]}),
            json!({"match":"Third","steps":[
              {"kind":"subagent_start","id":"ses_check","title":"Names","prompt":"Check names","call":"other","launch_fails":true},
              late,{"kind":"text","text":"Next."}
            ]}),
        ]);
        assert_eq!(turns[1]["subagents"][0]["state"], "working", "{late}: {turns}");
        assert_eq!(turns[2]["subagents"][0]["state"], "failed", "{turns}");
    }
}

#[test]
fn goal_shutdown_a_refused_launch_separates_the_thoughts_around_it() {
    let turns = launch_history(vec![json!({"match":"First","steps":[
        {"kind":"thought","text":"Before"},
        {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","call":"held","hold_launcher":true},
        {"kind":"act_update","id":"held","status":"failed","content":"Refused"},
        {"kind":"thought","text":"After"},
        {"kind":"text","text":"Read."}
    ]})]);
    assert_eq!(turns[0]["acts"][0]["state"], "failed", "{turns}");
    assert_eq!(turns[0]["thoughts"][0]["text"], "Before", "{turns}");
    assert_eq!(turns[0]["thoughts"][1]["text"], "After", "{turns}");
}

#[test]
fn goal_shutdown_an_older_refusal_cannot_end_a_newer_run() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"First","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","call":"held","hold_launcher":true},
                {"kind":"subagent_end","subagent":"ses_check","status":"completed"},{"kind":"text","text":"Waiting."}
            ]},
            {"match":"Next","steps":[{"kind":"subagent_start","id":"ses_check","title":"Names","prompt":"Check names","call":"next"},{"kind":"act_update","id":"held","status":"failed","content":"Refused"},{"kind":"text","text":"Next."}]}
        ]}),
    );
    let mut lever = Stub::new(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "First");
    turn_events(&mut peer, &thread, first);
    let (_, next) = send(&mut peer, Some(&thread), "Next");
    turn_events(&mut peer, &thread, next);
    let rec = resume(&mut peer, &thread);
    assert_eq!(rec["turns"][0]["subagents"][0]["state"], "done", "{rec}");
    assert_eq!(rec["turns"][1]["subagents"][0]["state"], "working", "{rec}");
    assert_eq!(rec["turns"][1]["subagents"][0]["title"], "Names", "{rec}");
    assert_eq!(rec["turns"][0]["acts"][0]["state"], "failed", "{rec}");
    assert!(rec["turns"][1]["acts"][0].is_null(), "{rec}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_a_late_refusal_belongs_to_the_parent_call() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"First","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","call":"held","hold_launcher":true},
                {"kind":"text","text":"Waiting."}
            ]},
            {"match":"Next","steps":[{"kind":"act_update","id":"held","status":"failed","content":"Refused"},{"kind":"text","text":"Next."}]}
        ]}),
    );
    let mut lever = Stub::new(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "First");
    turn_events(&mut peer, &thread, first);
    let (_, next) = send(&mut peer, Some(&thread), "Next");
    turn_events(&mut peer, &thread, next);
    let rec = resume(&mut peer, &thread);
    assert_eq!(rec["turns"][0]["subagents"][0]["state"], "working", "{rec}");
    assert_eq!(rec["turns"][0]["acts"][0]["state"], "failed", "{rec}");
    assert!(rec["turns"][1]["acts"][0].is_null(), "{rec}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_a_late_prompt_belongs_to_its_run_even_after_reuse() {
    for finished in [true, false] {
        let dir = TempDir::new();
        let mut steps = vec![
            json!({"kind":"subagent_start","id":"ses_check","title":"Names","prompt":"Check names","call":"next"}),
        ];
        if finished {
            steps.push(json!({"kind":"subagent_end","subagent":"ses_check","status":"completed"}));
        }
        steps.extend([
            json!({"kind":"act_update","id":"held","status":"completed","content":"ok"}),
            json!({"kind":"text","text":"Next."}),
        ]);
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"First","steps":[
                    {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","call":"held","hold_launcher":true},
                    {"kind":"subagent_end","subagent":"ses_check","status":"running"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"text","text":"Waiting."}
                ]},
                {"match":"Next","steps":steps}
            ]}),
        );
        let mut lever = Stub::new(&script).start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, first) = send(&mut peer, None, "First");
        turn_events(&mut peer, &thread, first);
        let (_, next) = send(&mut peer, Some(&thread), "Next");
        turn_events(&mut peer, &thread, next);
        let rec = resume(&mut peer, &thread);
        let old = &rec["turns"][0]["subagents"][0];
        let new = &rec["turns"][1]["subagents"][0];
        assert_eq!(old["state"], "done", "{rec}");
        assert_eq!(old["messages"][1]["text"], "Check dates", "{rec}");
        assert_eq!(new["messages"].as_array().unwrap().len(), 1, "{rec}");
        assert_eq!(new["title"], "Names", "{rec}");
        assert_eq!(new["state"], if finished { "done" } else { "working" }, "{rec}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_a_late_launch_stays_with_the_turn_that_asked() {
    for late in [
        json!({"kind":"subagent_end","subagent":"ses_check","status":"running"}),
        json!({"kind":"act_update","id":"held","status":"completed","content":"ok"}),
    ] {
        let dir = TempDir::new();
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"First","steps":[
                    {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","call":"held","hold_launcher":true},
                    {"kind":"text","text":"Waiting."}
                ]},
                {"match":"Next","steps":[late,{"kind":"text","text":"Next."}]}
            ]}),
        );
        let mut lever = Stub::new(&script).start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, first) = send(&mut peer, None, "First");
        turn_events(&mut peer, &thread, first);
        let (_, next) = send(&mut peer, Some(&thread), "Next");
        turn_events(&mut peer, &thread, next);
        let rec = resume(&mut peer, &thread);
        let past = &rec["turns"][0]["subagents"][0];
        assert_eq!(past["state"], "working", "{late}: {rec}");
        if late["kind"] == "act_update" {
            assert_eq!(past["messages"][1]["text"], "Check dates", "{rec}");
        }
        assert!(rec["turns"][1]["subagents"][0].is_null(), "{rec}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_a_refused_follow_up_cannot_end_an_older_turns_work() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({"turns":[
            {"match":"First","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Read"},
                {"kind":"text","text":"Reading."}
            ]},
            {"match":"Next","steps":[
                {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","call":"refused","launch_fails":true},
                {"kind":"text","text":"Refused."}
            ]}
        ]}),
    );
    let mut lever = Stub::new(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "First");
    turn_events(&mut peer, &thread, first);
    let (_, next) = send(&mut peer, Some(&thread), "Next");
    turn_events(&mut peer, &thread, next);
    let rec = resume(&mut peer, &thread);
    let past = &rec["turns"][0]["subagents"][0];
    assert_eq!(past["state"], "working", "{rec}");
    assert_eq!(past["title"], "Reader", "{rec}");
    assert_eq!(past["messages"].as_array().unwrap().len(), 1, "{rec}");
    assert_eq!(rec["turns"][1]["acts"][0]["state"], "failed", "{rec}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_a_completed_session_belongs_to_its_next_launcher() {
    for (nested, restart) in [(false, false), (true, false), (false, true)] {
        let mut launch =
            json!({"kind":"subagent_start","id":"ses_check","title":"Names","prompt":"Check names","call":"second"});
        let mut second = Vec::new();
        if nested {
            launch["launched_by"] = json!("ses_parent2");
            launch["name_after_ms"] = json!(300);
            second.push(json!({"kind":"subagent_start","id":"ses_parent2","title":"Editor","prompt":"Edit"}));
        }
        second.extend([launch, json!({"kind":"text","text":"Checking."})]);
        let dir = TempDir::new();
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"First","steps":[
                    {"kind":"subagent_start","id":"ses_parent","title":"Reader","prompt":"Read"},
                    {"kind":"subagent_start","id":"ses_check","title":"Dates","prompt":"Check dates","launched_by":"ses_parent"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"},
                    {"kind":"subagent_end","subagent":"ses_parent","status":"completed"},
                    {"kind":"text","text":"Checked."}
                ]},
                {"match":"Next","steps":second,"after":[{"kind":"subagent_stall","subagent":"ses_check"}]}
            ]}),
        );
        let mut lever = Stub::new(&script)
            .lever_args(&["--idle-timeout-ms", if restart { "400" } else { "60000" }])
            .start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, first) = send(&mut peer, None, "First");
        assert_eq!(turn_events(&mut peer, &thread, first).last().unwrap()["event"], "done");
        if restart {
            wait_until("the first harness to stop", || {
                ask_lever(&mut peer, json!({"op":"status"}))["harness_started"] == false
            });
        }
        let (_, next) = send(&mut peer, Some(&thread), "Next");
        assert_eq!(turn_events(&mut peer, &thread, next).last().unwrap()["event"], "done");
        let record = resume(&mut peer, &thread);
        let past = &record["turns"][0]["subagents"][1];
        let current = &record["turns"][1]["subagents"][usize::from(nested)];
        assert_eq!(past["state"], "done", "{record}");
        assert_eq!(past["title"], "Dates", "{record}");
        assert_eq!(current["state"], "working", "{record}");
        assert_eq!(current["title"], "Names", "{record}");
        assert_eq!(current["messages"][0]["text"], "Check names", "{record}");
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn goal_shutdown_equal_launch_failures_on_distinct_turns_each_reach_live_readers() {
    for restart in [false, true] {
        let dir = TempDir::new();
        let launch = |call: &str| {
            json!({"kind":"subagent_start","id":"ses_again","title":"Review","call":call,"prompt":call,
            "launch_fails":!restart,"unfollowed":restart})
        };
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"match":"Read","steps":[
                    {"kind":"subagent_start","id":"ses_again","title":"Review","prompt":"Read"},
                    {"kind":"subagent_end","subagent":"ses_again","status":"completed"},
                    {"kind":"text","text":"Ready."}
                ]},
                {"match":"Dates","steps":[launch("dates"),{"kind":"text","text":"Checking."}]},
                {"match":"Names","steps":[launch("names"),{"kind":"text","text":"Checking."}]}
            ]}),
        );
        let mut lever = Stub::new(&script)
            .lever_args(&["--idle-timeout-ms", if restart { "400" } else { "60000" }])
            .start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, first) = send(&mut peer, None, "Read");
        turn_events(&mut peer, &thread, first);
        if restart {
            wait_until("the first harness to stop", || {
                ask_lever(&mut peer, json!({"op":"status"}))["harness_started"] == false
            });
        }
        let mut last = Value::Null;
        for prompt in ["Dates", "Names"] {
            let (_, turn) = send(&mut peer, Some(&thread), prompt);
            let events = turn_events(&mut peer, &thread, turn);
            let entry = events
                .iter()
                .find(|e| e["event"] == "subagent" && e["state"] == "failed")
                .unwrap_or_else(|| panic!("{prompt}, restart {restart}: {events:?}"));
            assert_ne!(entry["subagent"], last);
            last = entry["subagent"].clone();
            let rec = resume(&mut peer, &thread);
            let helper = &rec["turns"][turn as usize - 1]["subagents"][0];
            assert_eq!(helper["subagent"], last, "{rec}");
            if restart {
                assert_eq!(helper["messages"][0]["text"], prompt.to_lowercase(), "{rec}");
                assert_eq!(rec["turns"][1]["subagents"][0]["messages"].as_array().unwrap().len(), 1);
            }
        }
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn a_subagent_taken_up_again_after_its_harness_restarted_is_not_shown_working_on() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "first",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_again", "title": "Again", "prompt": "Look" },
                        { "kind": "subagent_end", "subagent": "ses_again", "status": "completed" },
                        { "kind": "text", "text": "Looked." }
                    ]
                },
                {
                    "match": "again",
                    "steps": [
                        // Models OpenCode 2.4.1 post-restart behavior where only the launcher names the resumed child.
                        { "kind": "subagent_start", "id": "ses_again", "title": "Again", "prompt": "Look again", "unfollowed": true },
                        { "kind": "text", "text": "Took it up again." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 200 },
                        { "kind": "text", "text": "Late report." }
                    ]
                }
            ]
        }),
    );
    let stub = Stub::new(&script).lever_args(&[
        "--idle-timeout-ms",
        "300",
        "--wake-quiet-ms",
        "60000",
        "--stop-timeout-ms",
        "400",
    ]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "first");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    wait_until("the idle harness to stop", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });

    let (_, again) = send(&mut peer, Some(&thread), "again");
    let shown = read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "done" && v["turn"] == again),
            "the turn ended with no word of its subagent"
        );
        v["event"] == "subagent" && v["title"] == "Again"
    });
    assert_eq!(shown["state"], "failed", "{shown}");
    assert!(
        shown["error"].as_str().unwrap_or("").contains("cannot be followed"),
        "{shown}"
    );
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == again);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );

    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    assert_eq!(woke["turn"], again + 1, "{woke}");
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == again + 1);
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][1]["answer"], "Took it up again.", "{record}");
    assert_eq!(record["turns"][0]["subagents"][0]["state"], "done", "{record}");
    assert_eq!(record["turns"][1]["subagents"][0]["state"], "failed", "{record}");
    let listed = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_a_held_stop_catches_after_a_turn_the_harness_began_ended_is_a_turn_of_its_own() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_told", "title": "Told", "prompt": "Tell" },
                    { "kind": "subagent_end", "subagent": "ses_told", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "text", "text": "Reported." },
                    { "kind": "pause_ms", "ms": 1200 },
                    { "kind": "text", "text": "More." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "300", "--stop-timeout-ms", "400"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first);
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == first + 1);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    assert_eq!(woke["turn"], first + 2, "{woke}");
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == first + 2);
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][1]["state"], "done", "{record}");
    assert_eq!(record["turns"][1]["answer"], "Reported.", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_after_a_stop_of_a_thread_at_rest_is_put_to_nobody() {
    let dir = TempDir::new();
    let go = dir.0.join("go");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [{ "kind": "text", "text": "Done." }],
                "after": [
                    { "kind": "await_file", "path": go },
                    { "kind": "ask", "id": "call_late", "title": "make", "raw_input": { "command": "make" } }
                ]
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::new(&script).log(&stub_log);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    std::fs::write(&go, "").unwrap();
    wait_until("the request to be answered", || !stub_heard(&stub_log).is_empty());
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "request" && v["state"] == "waiting"),
            "a request came to the person under a held Stop: {v}"
        );
        v["reply"] == "status"
    });
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["requests"], json!([]), "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_mode_the_record_does_not_take_is_taken_back_from_the_session() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_waits", "title": "Waits", "prompt": "Wait" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "subagent_ask", "subagent": "ses_waits", "id": "call_child", "tool_kind": "read",
                      "title": "Read /tmp/example", "raw_input": { "path": "/tmp/example" }, "output": "example" },
                    { "kind": "subagent_end", "subagent": "ses_waits", "status": "completed" },
                    { "kind": "text", "text": "Reported." },
                    { "kind": "ask", "id": "call_make", "title": "make", "raw_input": { "command": "make" } }
                ]
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_mode BEFORE UPDATE OF mode ON threads \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .unwrap();
    let set = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": thread, "mode": "full-access" }),
    );
    assert_eq!(set["code"], "storage-error", "{set}");
    wait_until("the session goes back to Ask first", || {
        stub_modes_set(&stub_log) == ["build", "crowbar-ask-first"]
    });
    db.execute_batch("DROP TRIGGER refuse_mode").unwrap();
    drop(db);

    let answered = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    let make = read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "act" && v["title"] == "make" && v["state"] == "done"),
            "the command ran without asking: {v}"
        );
        v["event"] == "request" && v["state"] == "waiting" && v["title"] == "make"
    });
    assert_eq!(make["turn"], turn + 1, "{make}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_mode_the_live_session_refuses_between_turns_leaves_the_thread_as_it_was() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "refuse_mode": "build",
            "turns": [{ "steps": [{ "kind": "text", "text": "Done." }] }]
        }),
    );
    let uid = my_uid();
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let refused = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": thread, "mode": "full-access" }),
    );
    assert_eq!(refused["code"], "harness-error", "{refused}");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["mode"], "ask-first", "{record}");
    let (_, next) = send(&mut peer, Some(&thread), "Again");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == next);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_the_record_cannot_take_under_a_held_stop_stops_the_harness() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_ran", "title": "Ran", "prompt": "Run" },
                    { "kind": "subagent_end", "subagent": "ses_ran", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 800 },
                    { "kind": "text", "text": "Went on." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "INSERT ON turns");

    wait_until("the harness is stopped", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });
    db.execute_batch("DROP TRIGGER refused").unwrap();
    drop(db);
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][0]["answer"], "Handed off.", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_comes_in_one_read_after_the_harness_is_stopped_is_not_taken() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "refuse_mode": "crowbar-ask-first",
            "refusal_rides_with": "ses_bg",
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_bg", "title": "Background", "prompt": "Work" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [{ "kind": "subagent_stall", "subagent": "ses_bg" }]
            }]
        }),
    );
    let stub = Stub::new(&script);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    let mut working = false;
    read_until(&mut peer, |v| {
        working |= v["event"] == "subagent" && v["state"] == "working";
        v["event"] == "done" && v["turn"] == turn
    });
    assert!(working, "the subagent was never told of");
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF mode ON threads");
    let set = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": thread, "mode": "full-access" }),
    );
    assert_eq!(set["code"], "storage-error", "{set}");
    wait_until("the harness is stopped", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });
    db.execute_batch("DROP TRIGGER refused").unwrap();
    drop(db);
    let listed = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");
    let record = resume(&mut peer, &thread);
    assert_ne!(record["turns"][0]["subagents"][0]["state"], "working", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_the_harness_says_of_a_mode_that_settles_is_not_told_until_it_has() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_update_first": true,
            "turns": [{ "steps": [{ "kind": "text", "text": "Done." }] }]
        }),
    );
    let uid = my_uid();
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF mode ON threads");
    write_frame(
        &mut peer,
        &json!({ "op": "set-mode", "thread": thread, "mode": "full-access" }),
    )
    .unwrap();
    let mut told = Vec::new();
    let reply = read_until(&mut peer, |v| {
        if v["event"] == "thread-updated" && v.get("mode").is_some() {
            told.push(v.clone());
        }
        v.get("reply").is_some()
    });
    assert_eq!(reply["code"], "storage-error", "{reply}");
    std::thread::sleep(Duration::from_millis(400));
    write_frame(&mut peer, &json!({ "op": "status" })).unwrap();
    read_until(&mut peer, |v| {
        if v["event"] == "thread-updated" && v.get("mode").is_some() {
            told.push(v.clone());
        }
        v["reply"] == "status"
    });
    assert!(
        told.iter().all(|v| v["mode"] == "ask-first"),
        "a mode the thread does not have was told: {told:?}"
    );
    db.execute_batch("DROP TRIGGER refused").unwrap();
    drop(db);
    assert_eq!(resume(&mut peer, &thread)["mode"], "ask-first");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_the_harness_begins_under_a_held_stop_while_the_last_end_is_unsaved_stops_the_harness() {
    let dir = TempDir::new();
    let script = wake_script(
        &dir.0,
        json!([
            { "kind": "text", "text": "Reported." },
            { "kind": "pause_ms", "ms": 1500 },
            { "kind": "text", "text": "Again." }
        ]),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000", "--stop-timeout-ms", "300"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    read_until(&mut peer, |v| {
        v["event"] == "message" && v["origin"] == "harness" && v["turn"] == turn + 1
    });
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE OF state ON turns");
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == turn + 1);
    wait_until("the harness is stopped", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });
    db.execute_batch("DROP TRIGGER refused").unwrap();
    drop(db);
    std::thread::sleep(Duration::from_millis(400));
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][1]["answer"], "Reported.", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_under_a_held_stop_that_the_record_cannot_take_stops_the_harness() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_first", "title": "First", "prompt": "First" },
                    { "kind": "subagent_end", "subagent": "ses_first", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 800 },
                    { "kind": "subagent_start", "id": "ses_quiet", "title": "Quiet", "prompt": "Quietly" },
                    { "kind": "subagent_stall", "subagent": "ses_quiet" }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "INSERT ON subagents");
    wait_until("the harness is stopped", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });
    db.execute_batch("DROP TRIGGER refused").unwrap();
    drop(db);
    let listed = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(listed["threads"][0]["working"], false, "{listed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_the_harness_begins_under_a_held_stop_when_its_thread_cannot_be_read_stops_the_harness() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "subagent_start", "id": "ses_ran", "title": "Ran", "prompt": "Run" },
                    { "kind": "subagent_end", "subagent": "ses_ran", "status": "completed" },
                    { "kind": "text", "text": "Handed off." }
                ],
                "after": [
                    { "kind": "pause_ms", "ms": 800 },
                    { "kind": "text", "text": "Went on." }
                ]
            }]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }))["reply"],
        "ok"
    );
    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("ALTER TABLE threads RENAME TO threads_away").unwrap();
    wait_until("the harness is stopped", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });
    db.execute_batch("ALTER TABLE threads_away RENAME TO threads").unwrap();
    drop(db);
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][0]["answer"], "Handed off.", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_waits_while_a_subagent_of_its_thread_asks() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "Go",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_asks", "title": "Asks", "prompt": "Ask" },
                        { "kind": "text", "text": "Handed off." }
                    ],
                    "after": [
                        { "kind": "subagent_ask", "subagent": "ses_asks", "id": "call_ask", "tool_kind": "read",
                          "title": "Read /tmp/asked", "raw_input": { "path": "/tmp/asked" }, "output": "asked" },
                        { "kind": "subagent_end", "subagent": "ses_asks", "status": "completed" }
                    ]
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": "Next." }] }
            ]
        }),
    );
    let stub = Stub::new(&script).lever_args(&["--wake-quiet-ms", "300"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");

    let held = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp" }),
    );
    assert_eq!(held["code"], "subagent-asks", "{held}");

    let answered = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "done");
    let (_, next) = send(&mut peer, Some(&thread), "Next");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == next);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_prompt_that_waited_on_a_mode_waits_too_while_a_subagent_asks() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "set_config_delay_ms": 600,
            "turns": [
                {
                    "match": "Go",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_mid", "title": "Mid", "prompt": "Ask" },
                        { "kind": "text", "text": "Handed off." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 250 },
                        { "kind": "subagent_ask", "subagent": "ses_mid", "id": "call_mid", "tool_kind": "read",
                          "title": "Read /tmp/mid", "raw_input": { "path": "/tmp/mid" }, "output": "mid" },
                        { "kind": "subagent_end", "subagent": "ses_mid", "status": "completed" }
                    ]
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": "Next." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "300"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let next = sent["turn"].as_u64().unwrap();
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");

    wait_until("the mode is set", || stub_modes_set(&stub_log) == ["build"]);
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(stub_prompts(&stub_log).len(), 1, "a prompt went while a subagent asked");

    let answered = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == next);
    assert_eq!(stub_prompts(&stub_log).len(), 2);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_prompt_whose_mode_comes_with_a_subagents_request_waits_on_it() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_reply_rides_with_ask": "ses_rides",
            "turns": [
                {
                    "match": "Go",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_rides", "title": "Rides", "prompt": "Ride" },
                        { "kind": "text", "text": "Handed off." }
                    ]
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": "Next." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "300"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(stub_prompts(&stub_log).len(), 1, "a prompt went while a subagent asked");

    let answered = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == sent["turn"]);
    assert_eq!(stub_prompts(&stub_log).len(), 2);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_an_unsent_message_never_owns_the_session_callback() {
    for spoken in [true, false] {
        for stopped in [false, true] {
            check_unsent_launch(spoken, stopped, false);
        }
        check_unsent_launch(spoken, true, true);
    }
}

fn check_unsent_launch(spoken: bool, stopped: bool, another: bool) {
    let dir = TempDir::new();
    let release = dir.0.join("release");
    let mode = dir.0.join("mode");
    let mut after = vec![json!({"kind":"await_file","path":release})];
    if !another {
        after.extend([
            json!({"kind":"subagent_ask","subagent":"ses_asker","id":"ask","tool_kind":"read",
              "title":"Read the index","raw_input":{"path":"/tmp/index"},"output":"index","wait_for_answer":false}),
            json!({"kind":"await_file","path":dir.0.join("continue")}),
        ]);
    }
    after.push(json!({"kind":"subagent_end","subagent":"ses_teller","status":"completed"}));
    if spoken {
        after.push(json!({"kind":"text","text":"Checking dates."}));
    }
    after.extend([
        json!({"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Check dates"}),
        json!({"kind":"subagent_stall","subagent":"ses_check"}),
    ]);
    let script = write_script(
        &dir.0,
        &json!({"modes":true,"set_config_waits_for":mode,"turns":[
            {"match":"Plan","steps":[{"kind":"text","text":"Ready."}]},
            {"match":"Dates","steps":[
                {"kind":"subagent_start","id":"ses_asker","title":"Asker","prompt":"Ask"},
                {"kind":"subagent_start","id":"ses_teller","title":"Teller","prompt":"Tell"},
                {"kind":"text","text":"Handed off."}
            ],"after":after},
            {"steps":[{"kind":"text","text":"Unexpected prompt."}]}
        ]}),
    );
    let log = dir.0.join("stub.log");
    let mut lever = Stub::opencode(&script)
        .log(&log)
        .lever_args(&["--wake-quiet-ms", "60000"])
        .start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let mut control = handshake(&lever.person);
    let folder = dir.0.join("book");
    std::fs::create_dir(&folder).unwrap();
    let project = ask_lever(&mut control, json!({"op":"open-project","path":folder}))["project"].clone();
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","conversation":project,"project":project,
        "draft_key":"start","instance":"opencode","mode":"ask-first","cwd":folder,"text":"Plan"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap();
    turn_events(&mut peer, thread, 1);
    let mut change = |key: u8, action: Value| {
        let result = ask_lever(
            &mut control,
            json!({"op":"change-goal","project":project,"thread":thread,
          "version":1,"key":format!("{key:032x}"),"change":action}),
        );
        assert_eq!(result["reply"], "goal-changed", "{result}");
        result["goal"]["goal"].clone()
    };
    let [dates, names] =
        [(1, "Dates"), (2, "Names")].map(|(key, title)| change(key, json!({"kind":"add","turn":1,"text":title})));
    let stop = |goal: &Value| json!({"kind":"stop","goal":goal,"expected_revision":1});
    let send = |peer: &mut UnixStream, goal: &Value, text: &str, mode: &str| {
        let sent = ask_lever(
            peer,
            json!({"op":"send","thread":thread,"conversation":project,
            "draft_key":text,"workspace":{"type":"root","folder":folder},"mode":mode,"expected_mode":mode,
            "text":text,"goal":{"goal":goal,"expected_revision":1}}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
    };
    send(&mut peer, &dates, "Dates", "ask-first");
    turn_events(&mut peer, thread, 2);
    send(&mut peer, &names, "Names", "full-access");
    wait_until("a pending mode change", || stub_modes_set(&log) == ["build"]);
    if !another {
        std::fs::write(&release, b"").unwrap();
        read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    }
    if stopped {
        change(3, stop(&names));
        read_until(&mut peer, |v| v["event"] == "stopped" && v["turn"] == 3);
    }
    if another {
        std::fs::write(&mode, b"").unwrap();
        wait_until("the first mode change to settle", || {
            ask_lever(&mut peer, json!({"op":"set-mode","thread":thread,"mode":"full-access"}))["reply"] == "mode-set"
        });
        std::fs::rename(&mode, dir.0.join("settled")).unwrap();
        send(&mut peer, &dates, "Continue", "ask-first");
        wait_until("the second mode change", || stub_modes_set(&log).len() == 2);
        std::fs::write(&release, b"").unwrap();
    } else {
        std::fs::write(dir.0.join("continue"), b"").unwrap();
    }
    let helper = read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Reader" && v["state"] == "working"
    });
    assert_eq!(stub_prompts(&log).len(), 2, "the waiting message went out");
    let owner = if spoken { 4 + u64::from(another) } else { 2 };
    let record = resume(&mut peer, thread);
    assert_eq!(
        helper["turn"], owner,
        "spoken {spoken} stopped {stopped} another {another}: {record}"
    );
    if !stopped {
        change(3, stop(&names));
    }
    let page = ask_lever(
        &mut peer,
        json!({"op":"project-goals","project":project,"thread":thread,"version":1}),
    );
    assert_eq!(
        page["goals"][0]["scope"]["background"], 2,
        "spoken {spoken} stopped {stopped} another {another}: {page}"
    );
    change(4, stop(&dates));
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["subagent"] == helper["subagent"] && v["state"] == "stopped"
    });
    std::fs::write(&mode, b"").unwrap();
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn goal_shutdown_a_held_prompt_does_not_own_helpers_started_while_it_waits() {
    let dir = TempDir::new();
    let gate = dir.0.join("ready");
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true, "set_config_delay_ms": 600, "turns": [
                {"match":"Dates","steps":[
                    {"kind":"subagent_start","id":"ses_asker","title":"Asker","prompt":"Ask"},
                    {"kind":"subagent_start","id":"ses_teller","title":"Teller","prompt":"Tell"},
                    {"kind":"text","text":"Handed off."}
                ],"after":[
                    {"kind":"await_file","path":gate},
                    {"kind":"subagent_ask","subagent":"ses_asker","id":"call_asker","tool_kind":"read",
                    "title":"Read the index","raw_input":{"path":"/tmp/index"},"output":"index","wait_for_answer":false},
                    {"kind":"pause_ms","ms":800},
                    {"kind":"subagent_end","subagent":"ses_teller","status":"completed"},
                    {"kind":"subagent_start","id":"ses_check","title":"Reader","prompt":"Check dates"},
                    {"kind":"subagent_end","subagent":"ses_check","status":"completed"}
                ]},
                {"match":"Names","steps":[{"kind":"text","text":"Names done."}]}
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let mut lever = Stub::opencode(&script).log(&stub_log).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "Dates");
    turn_events(&mut peer, &thread, first);
    let sent = ask_lever(
        &mut peer,
        json!({"op":"send","thread":thread,"text":"Names","cwd":"/tmp","mode":"full-access"}),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    std::fs::write(gate, b"").unwrap();
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    read_until(&mut peer, |v| {
        v["event"] == "subagent" && v["title"] == "Reader" && v["state"] == "done"
    });
    let r = resume(&mut peer, &thread);
    assert_eq!(stub_prompts(&stub_log).len(), 1, "{r}");
    assert_eq!(
        r["turns"][0]["subagents"][2]["messages"][0]["text"], "Check dates",
        "{r}"
    );
    assert!(r["turns"][1]["subagents"][0].is_null(), "{r}");
    let answer = ask_lever(
        &mut peer,
        json!({"op":"answer","thread":thread,"request":asked["request"],"answer":"once"}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    turn_events(&mut peer, &thread, sent["turn"].as_u64().unwrap());
    assert_eq!(stub_prompts(&stub_log).len(), 2);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_held_for_a_subagent_ends_unsent_when_the_harness_goes_on_by_itself() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "set_config_delay_ms": 600,
            "turns": [
                {
                    "match": "Go",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_asker", "title": "Asker", "prompt": "Ask" },
                        { "kind": "subagent_start", "id": "ses_teller", "title": "Teller", "prompt": "Tell" },
                        { "kind": "text", "text": "Handed off." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 200 },
                        { "kind": "subagent_ask", "subagent": "ses_asker", "id": "call_asker", "tool_kind": "read",
                          "title": "Read /tmp/asker", "raw_input": { "path": "/tmp/asker" }, "output": "asker",
                          "wait_for_answer": false },
                        { "kind": "pause_ms", "ms": 900 },
                        { "kind": "subagent_end", "subagent": "ses_teller", "status": "completed" },
                        { "kind": "text", "text": "Background report." }
                    ]
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": "Next." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let next = sent["turn"].as_u64().unwrap();
    let failed = read_until(&mut peer, |v| {
        v["turn"] == next && (v["event"] == "failed" || v["event"] == "done")
    });
    assert_eq!(failed["event"], "failed", "{failed}");
    assert!(
        failed["message"].as_str().unwrap_or("").contains("Send it again"),
        "{failed}"
    );
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    assert_eq!(woke["turn"], next + 1, "{woke}");
    read_until(&mut peer, |v| v["event"] == "text" && v["turn"] == next + 1);
    let record = resume(&mut peer, &thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns[1]["answer"], "", "{record}");
    assert_eq!(turns[2]["answer"], "Background report.", "{record}");
    assert_eq!(stub_prompts(&stub_log).len(), 1, "the held message was sent");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_waiting_on_its_mode_ends_unsent_when_the_harness_goes_on_by_itself() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "set_config_delay_ms": 1500,
            "turns": [
                {
                    "match": "Go",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_asker", "title": "Asker", "prompt": "Ask" },
                        { "kind": "subagent_start", "id": "ses_teller", "title": "Teller", "prompt": "Tell" },
                        { "kind": "text", "text": "Handed off." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 200 },
                        { "kind": "subagent_ask", "subagent": "ses_asker", "id": "call_asker", "tool_kind": "read",
                          "title": "Read /tmp/asker", "raw_input": { "path": "/tmp/asker" }, "output": "asker",
                          "wait_for_answer": false },
                        { "kind": "pause_ms", "ms": 900 },
                        { "kind": "subagent_end", "subagent": "ses_teller", "status": "completed" },
                        { "kind": "text", "text": "Background report." }
                    ]
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": "Next." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let next = sent["turn"].as_u64().unwrap();
    let failed = read_until(&mut peer, |v| {
        v["turn"] == next && (v["event"] == "failed" || v["event"] == "done")
    });
    assert_eq!(failed["event"], "failed", "{failed}");
    assert!(
        failed["message"].as_str().unwrap_or("").contains("Send it again"),
        "{failed}"
    );
    let woke = read_until(&mut peer, |v| v["event"] == "message" && v["origin"] == "harness");
    assert_eq!(woke["turn"], next + 1, "{woke}");
    read_until(&mut peer, |v| v["event"] == "text" && v["turn"] == next + 1);
    let record = resume(&mut peer, &thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns[1]["answer"], "", "{record}");
    assert_eq!(turns[2]["answer"], "Background report.", "{record}");
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(stub_prompts(&stub_log).len(), 1, "the unsent message was sent");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_that_takes_over_with_a_mode_keeps_what_the_harness_says_as_its_mode_is_set() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_reply_rides_with_text": " Still reporting.",
            "turns": [
                {
                    "match": "first",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_take_mode", "title": "Dig", "prompt": "Dig in" },
                        { "kind": "subagent_end", "subagent": "ses_take_mode", "status": "completed" },
                        { "kind": "text", "text": "Started." }
                    ],
                    "after": [{ "kind": "text", "text": "Report in." }]
                },
                { "match": "next", "steps": [{ "kind": "text", "text": " Next answer." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "60000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "first");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    read_until(&mut peer, |v| v["event"] == "text" && v["text"] == "Report in.");

    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "next", "cwd": "/tmp", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let next = sent["turn"].as_u64().unwrap();
    let ended = read_until(&mut peer, |v| {
        v["turn"] == next && ["done", "failed", "stopped", "interrupted"].contains(&v["event"].as_str().unwrap_or(""))
    });
    assert_eq!(ended["event"], "done", "{ended}");
    let record = resume(&mut peer, &thread);
    let answer = record["turns"][2]["answer"].as_str().unwrap_or("");
    assert!(answer.contains("Still reporting."), "{record}");
    assert!(answer.contains("Next answer."), "{record}");
    assert_eq!(stub_prompts(&stub_log).len(), 2, "the message was not sent");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_report_the_persons_message_took_over_stays_whole_when_a_subagent_asks_after() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "set_config_delay_ms": 700,
            "turns": [
                {
                    "match": "Go",
                    "steps": [
                        { "kind": "subagent_start", "id": "ses_reporter", "title": "Reporter", "prompt": "Report" },
                        { "kind": "subagent_start", "id": "ses_later", "title": "Later", "prompt": "Ask later" },
                        { "kind": "text", "text": "Handed off." }
                    ],
                    "after": [
                        { "kind": "pause_ms", "ms": 150 },
                        { "kind": "subagent_end", "subagent": "ses_reporter", "status": "completed" },
                        { "kind": "text", "text": "Report part one." },
                        { "kind": "pause_ms", "ms": 150 },
                        { "kind": "subagent_ask", "subagent": "ses_later", "id": "call_later", "tool_kind": "read",
                          "title": "Read /tmp/later", "raw_input": { "path": "/tmp/later" }, "output": "later",
                          "wait_for_answer": false },
                        { "kind": "pause_ms", "ms": 100 },
                        { "kind": "text", "text": " Part two." }
                    ]
                },
                { "match": "Next", "steps": [{ "kind": "text", "text": " Next." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--wake-quiet-ms", "60000"]);
    let uid = my_uid();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Go");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == turn);
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "Next", "cwd": "/tmp", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    let next = sent["turn"].as_u64().unwrap();
    let asked = read_until(&mut peer, |v| v["event"] == "request" && v["state"] == "waiting");
    read_until(&mut peer, |v| {
        assert!(
            !(v["event"] == "failed" && v["turn"] == next),
            "the message ended unsent after it took over the report: {v}"
        );
        v["event"] == "text" && v["text"] == " Part two."
    });
    let answered = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": asked["request"], "answer": "once" }),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    read_until(&mut peer, |v| v["event"] == "done" && v["turn"] == next);
    let record = resume(&mut peer, &thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{record}");
    assert_eq!(turns[1]["answer"], "Report part one. Part two. Next.", "{record}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_subagent_launched_again_shows_each_prompt_where_it_came_in_every_later_reading() {
    let dir = TempDir::new();
    let uid = my_uid();
    let start = |call: &str, prompt: &str| json!({ "kind": "subagent_start", "id": "ses_again", "title": "Checker", "prompt": prompt, "call": call });
    let act = |id: &str| json!({ "kind": "subagent_act", "subagent": "ses_again", "id": id, "tool_kind": "read", "title": id });
    let end = json!({ "kind": "subagent_end", "subagent": "ses_again", "status": "completed" });
    let mut refused = start("call-refused", "Skip the tests");
    refused["launch_fails"] = json!(true);
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    start("call-1", "Check the worker"),
                    { "kind": "subagent_text", "subagent": "ses_again", "text": "Looking." },
                    act("one"),
                    end,
                    start("call-2", "Now run the tests"),
                    end,
                    refused,
                    start("call-3", "Now run the tests"),
                    act("two"),
                    end,
                    { "kind": "text", "text": "Checked." }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Check");
    let mut told = Vec::new();
    read_until(&mut peer, |v| {
        if v["event"] == "subagent-text" {
            told.push(json!({ "role": v["role"], "text": v["text"], "order": v["order"] }));
        }
        v["event"] == "done" && v["turn"] == turn
    });
    let messages = json!([
        { "role": "prompt", "text": "Check the worker", "order": 0 },
        { "role": "answer", "text": "Looking.", "order": 1 },
        { "role": "prompt", "text": "Now run the tests", "order": 3 },
        { "role": "prompt", "text": "Now run the tests", "order": 4 }
    ]);
    assert_eq!(json!(told), messages);
    let rec = resume(&mut peer, &thread);
    let sub = &rec["turns"][0]["subagents"][0];
    assert_eq!(sub["messages"], messages);
    let acts = sub["acts"].as_array().unwrap();
    let places: Vec<_> = acts.iter().map(|act| (&act["title"], &act["order"])).collect();
    assert_eq!(places, [(&json!("one"), &json!(2)), (&json!("two"), &json!(5))]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn native_controls_acp_requires_and_rechecks_the_child_cancel_grant() {
    let dir = TempDir::new();
    let grant = |id: &str, capabilities: Value| {
        json!({"kind":"unknown","update":{
        "sessionUpdate":"subagent_update","sessionId":id,"capabilities":capabilities}})
    };
    let starts = |id: &str| json!({"kind":"subagent_start","protocol":"acp","id":id,"title":id.to_uppercase()});
    let script = write_script(
        &dir.0,
        &json!({"turns":[{"steps":[
        starts("red"),grant("red",json!({"cancel":{}})),
        starts("blue"),grant("blue",json!({"cancel":{}})),grant("blue",Value::Null),
        {"kind":"text","text":"Both reading."}
    ],"after":[{"kind":"subagent_stall","protocol":"acp","subagent":"red"},
    {"kind":"subagent_stall","protocol":"acp","subagent":"blue"}]}]}),
    );
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Check");
    turn_events(&mut peer, &thread, turn);
    let live = resume(&mut peer, &thread);
    let rows = &live["turns"][0]["subagents"];
    assert_eq!(rows[0]["controls"]["stop"], true, "{rows}");
    assert_eq!(rows[1]["controls"]["stop"], false);
    assert!(rows[1]["controls"]["reason"].is_string());
    let stop = |n: usize| json!({"op":"stop-subagent","thread":thread,"subagent":rows[n]["subagent"],"run":rows[n]["controls"]["run"]});
    assert_eq!(ask_lever(&mut peer, stop(1))["reply"], "error");
    assert_eq!(ask_lever(&mut peer, stop(0))["reply"], "ok");
    read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
    let still = resume(&mut peer, &thread);
    assert_eq!(still["turns"][0]["subagents"][1]["state"], "working");
}

#[test]
fn native_controls_acp_waking_without_a_launcher_requires_a_new_stop_target() {
    for stopped in [false, true] {
        let dir = TempDir::new();
        let start = json!({"kind":"subagent_start","protocol":"acp","id":"red","title":"Read"});
        let grant = json!({"kind":"unknown","update":{
            "sessionUpdate":"subagent_update","sessionId":"red","capabilities":{"cancel":{}}}});
        let stall = json!({"kind":"subagent_stall","protocol":"acp","subagent":"red"});
        let mut next = Vec::new();
        if !stopped {
            next.push(json!({"kind":"subagent_end","protocol":"acp","subagent":"red","status":"completed"}));
        }
        next.extend([start.clone(), json!({"kind":"text","text":"Reading again."})]);
        let script = write_script(
            &dir.0,
            &json!({"turns":[
                {"steps":[start,grant,{"kind":"text","text":"Reading."}],
                 "after":stopped.then_some(stall.clone()).into_iter().collect::<Vec<_>>()},
                {"steps":next,"after":[stall]}
            ]}),
        );
        let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
        let mut peer = handshake(&lever.person);
        let (thread, turn) = send(&mut peer, None, "Read");
        turn_events(&mut peer, &thread, turn);
        let live = resume(&mut peer, &thread);
        let row = &live["turns"][0]["subagents"][0];
        assert_eq!(row["controls"]["stop"], true, "{row}");
        let stop = |row: &Value| json!({"op":"stop-subagent","thread":thread,"subagent":row["subagent"],"run":row["controls"]["run"]});
        if stopped {
            assert_eq!(ask_lever(&mut peer, stop(row))["reply"], "ok");
            read_until(&mut peer, |v| v["event"] == "subagent" && v["state"] == "stopped");
        }
        let (_, turn) = send(&mut peer, Some(&thread), "Read again");
        turn_events(&mut peer, &thread, turn);
        let saved = resume(&mut peer, &thread);
        let current = saved["turns"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|turn| turn["subagents"].as_array().into_iter().flatten())
            .find(|row| row["state"] == "working")
            .unwrap();
        assert_eq!(
            ask_lever(&mut peer, stop(row))["reply"],
            "error",
            "stopped={stopped} {current}"
        );
        assert_ne!(current["controls"]["run"], row["controls"]["run"]);
        assert_eq!(current["controls"]["stop"], true, "stopped={stopped} {current}");
        assert_eq!(ask_lever(&mut peer, stop(current))["reply"], "ok");
    }
}

//! Models, free hosted Models, modes, permission requests, efforts, commands, catalog refresh, and transport retry.

use crate::common;

use common::fake_fulcrum::{FakeFulcrum, FakeWindow};
use common::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[test]
fn known_acp_updates_like_thoughts_and_available_commands_do_not_become_notes() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "emit_available_commands": true,
            "turns": [
                {
                    "steps": [
                        { "kind": "thought", "text": "thinking " },
                        { "kind": "thought", "text": "hard" },
                        { "kind": "available_commands" },
                        { "kind": "unknown", "update": { "sessionUpdate": "vendor_real_note", "summary": "Keep me" } },
                        { "kind": "text", "text": "Clean answer." }
                    ]
                }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (tid, turn) = send(&mut peer, None, "go");
    let evs = turn_events(&mut peer, &tid, turn);
    assert_eq!(text_of(&evs), "Clean answer.");

    let notes: Vec<&str> = evs
        .iter()
        .filter(|e| e["event"] == "note")
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(notes, vec!["Keep me"]);

    let rec = resume(&mut peer, &tid);
    let saved_notes: Vec<&str> = rec["turns"][0]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["text"].as_str())
        .collect();
    assert_eq!(saved_notes, vec!["Keep me"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn surface_socket_can_toggle_free_models_and_model_switch_preserves_default() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "models": [
                { "id": "stub/stub-1", "name": "Stub One" },
                { "id": "stub/stub-2", "name": "Stub Two" }
            ],
            "default_model": "stub/stub-1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "on {model}" }] },
                { "steps": [{ "kind": "text", "text": "after {model}" }] }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);

    let mut surface = handshake(&lever.surface);
    write_frame(&mut surface, &json!({ "op": "watch" })).unwrap();
    assert_eq!(read_frame(&mut surface).unwrap()["reply"], "activity");
    write_frame(&mut surface, &json!({ "op": "set-free-models", "enabled": true })).unwrap();
    assert_eq!(
        read_until(&mut surface, |f| f["reply"] == "free-models"),
        json!({ "reply": "free-models", "instance": "opencode", "enabled": true, "models_chosen": true })
    );
    assert_eq!(
        read_until(&mut surface, |f| f["event"] == "free-models"),
        json!({ "event": "free-models", "instance": "opencode", "enabled": true, "models_chosen": true })
    );
    write_frame(&mut surface, &json!({ "op": "set-free-models", "enabled": false })).unwrap();
    assert_eq!(
        read_until(&mut surface, |f| f["reply"] == "free-models"),
        json!({ "reply": "free-models", "instance": "opencode", "enabled": false, "models_chosen": false })
    );
    assert_eq!(
        read_until(&mut surface, |f| f["event"] == "free-models"),
        json!({ "event": "free-models", "instance": "opencode", "enabled": false, "models_chosen": false })
    );

    let mut person = handshake(&lever.person);
    write_frame(&mut person, &json!({ "op": "models" })).unwrap();
    let m1 = read_frame(&mut person).unwrap();
    assert_eq!(m1["default"], "stub/stub-1");

    let (tid, t1) = send(&mut person, None, "hello");
    let ev1 = turn_events(&mut person, &tid, t1);
    assert_eq!(text_of(&ev1), "on stub/stub-1");

    write_frame(
        &mut person,
        &json!({ "op": "set-model", "thread": tid, "model": "stub/stub-2" }),
    )
    .unwrap();
    let set_ok = read_frame(&mut person).unwrap();
    assert_eq!(set_ok["reply"], "model-set");
    assert_eq!(
        read_frame(&mut person).unwrap(),
        json!({ "event": "thread-updated", "thread": tid, "model": "stub/stub-2" })
    );

    write_frame(&mut person, &json!({ "op": "models" })).unwrap();
    let m2 = read_frame(&mut person).unwrap();
    assert_eq!(m2["default"], "stub/stub-1");

    let bad = json!({ "op": "send", "thread": null, "text": "bad model", "model": "stub/nonexistent" });
    let refused = ask_lever(&mut person, bad.clone());
    assert_eq!(refused["code"], "invalid-model", "{refused}");
    let list = ask_lever(&mut person, json!({"op":"list"}));
    assert_eq!(list["threads"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["threads"][0]["thread"], tid);

    let mut uncached = bad;
    uncached["cwd"] = json!(dir.0);
    let sent = ask_lever(&mut person, uncached);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let bad_tid = sent["thread"].as_str().unwrap().to_string();
    let bad_evs = turn_events(&mut person, &bad_tid, 1);
    assert_eq!(bad_evs.last().unwrap()["event"], "failed");
    let rec = resume(&mut person, &bad_tid);
    assert!(rec.get("model").is_none(), "rejected model must not persist: {rec}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn free_models_off_while_working_refuses_new_sends_until_harness_restarts() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "no_models_when_free_disabled": true,
            "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default_model": "stub/stub-1",
            "turns": [
                { "stall": true, "steps": [{ "kind": "text", "text": "working..." }] }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut p1 = handshake(&lever.person);
    write_frame(&mut p1, &json!({ "op": "set-free-models", "enabled": true })).unwrap();
    assert_eq!(read_frame(&mut p1).unwrap()["reply"], "free-models");

    let (tid, t1) = send(&mut p1, None, "hold");
    let ev = read_frame(&mut p1).unwrap();
    assert_eq!(ev["event"], "message");
    read_until(&mut p1, |ev| ev["event"] == "text");

    let mut p2 = handshake(&lever.person);
    write_frame(&mut p2, &json!({ "op": "set-free-models", "enabled": false })).unwrap();
    assert_eq!(
        read_frame(&mut p2).unwrap(),
        json!({ "reply": "free-models", "instance": "opencode", "enabled": false, "models_chosen": false })
    );

    write_frame(
        &mut p2,
        &json!({ "op": "send", "thread": null, "text": "sneak through" }),
    )
    .unwrap();
    let refused = read_frame(&mut p2).unwrap();
    assert_eq!(refused["reply"], "error");
    assert_eq!(refused["code"], "working");

    write_frame(&mut p2, &json!({ "op": "models" })).unwrap();
    let refused_models = read_frame(&mut p2).unwrap();
    assert_eq!(refused_models["reply"], "error");
    assert_eq!(refused_models["code"], "working");

    write_frame(&mut p1, &json!({ "op": "stop", "thread": tid, "turn": t1 })).unwrap();
    let _ = turn_events(&mut p1, &tid, t1);

    write_frame(&mut p2, &json!({ "op": "models" })).unwrap();
    let models = read_frame(&mut p2).unwrap();
    assert_eq!(models["free_hosted_models"], false);
    assert_eq!(models["models"], json!([]));

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn disconnecting_while_waiting_for_models_reply_does_not_stall_lever() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "new_session_waits_for": dir.0.join("never"),
            "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default_model": "stub/stub-1",
            "turns": []
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);

    {
        let mut departing = handshake(&lever.person);
        write_frame(&mut departing, &json!({ "op": "models" })).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }

    wait_until("the disconnect to be logged", || {
        lever.log_text().contains("the person left")
    });

    let mut p2 = handshake(&lever.person);
    write_frame(&mut p2, &json!({ "op": "status" })).unwrap();
    let status = read_frame(&mut p2).unwrap();
    assert_eq!(status["reply"], "status");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn stopping_turn_during_model_switch_locks_thread_and_preserves_saved_model() {
    let dir = TempDir::new();
    let uid = my_uid();
    let rpc_log = dir.0.join("rpc.log");
    let script = write_script(
        &dir.0,
        &json!({
            "set_config_waits_for": dir.0.join("go"),
            "models": [
                { "id": "stub/stub-1", "name": "Stub One" },
                { "id": "stub/stub-2", "name": "Stub Two" }
            ],
            "default_model": "stub/stub-1",
            "turns": [
                { "steps": [{ "kind": "text", "text": "reply on {model}" }] }
            ]
        }),
    );

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": null, "text": "switch and stop", "model": "stub/stub-2" }),
    )
    .unwrap();
    let sent = read_frame(&mut peer).unwrap();
    assert_eq!(sent["reply"], "sent");
    let tid = sent["thread"].as_str().unwrap().to_string();
    let ev_msg = read_frame(&mut peer).unwrap();
    assert_eq!(ev_msg["event"], "message");

    wait_until("the harness to receive session/set_config_option", || {
        std::fs::read_to_string(&rpc_log)
            .unwrap_or_default()
            .contains("session/set_config_option")
    });
    write_frame(&mut peer, &json!({ "op": "stop", "thread": tid, "turn": 1 })).unwrap();
    let stop_reply = read_frame(&mut peer).unwrap();
    assert_eq!(stop_reply["reply"], "ok");
    let ev_stopped = read_frame(&mut peer).unwrap();
    assert_eq!(ev_stopped["event"], "stopped");

    write_frame(&mut peer, &json!({ "op": "send", "thread": tid, "text": "too soon" })).unwrap();
    let busy = read_frame(&mut peer).unwrap();
    assert_eq!(busy["reply"], "error");
    assert_eq!(busy["code"], "working");

    std::fs::write(dir.0.join("go"), "").unwrap();
    std::thread::sleep(Duration::from_millis(550));
    let rec = resume(&mut peer, &tid);
    assert!(rec.get("model").is_none(), "stopped switch must not persist: {rec}");

    let deadline = Instant::now() + Duration::from_secs(10);
    let turn2 = loop {
        write_frame(
            &mut peer,
            &json!({ "op": "send", "thread": tid, "text": "after settle" }),
        )
        .unwrap();
        let reply = read_until(&mut peer, |f| f.get("reply").is_some());
        if reply["reply"] == "sent" {
            break reply["turn"].as_u64().unwrap();
        }
        assert_eq!(reply["code"], "working", "{reply}");
        assert!(Instant::now() < deadline, "the thread stayed held");
        std::thread::sleep(Duration::from_millis(50));
    };
    let evs = turn_events(&mut peer, &tid, turn2);
    assert_eq!(text_of(&evs), "reply on stub/stub-1");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_surface_launch_gets_a_separate_wayland_socket_and_no_desktop_context() {
    let dir = TempDir::new();
    std::fs::create_dir_all(dir.0.join("lever-home")).unwrap();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "foot".into(),
            title: "Private editing session".into(),
            workspace: 1,
        }],
    );
    let script = write_script(
        &dir.0,
        &json!({
            "models":[{"id":"stub/one","name":"One"}],
            "modes":true,
            "turns":[{"match":"","steps":[{"kind":"text","text":"Answered"}]}]
        }),
    );
    let env_out = dir.0.join("env.json");
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::new(&script)
        .log(&stub_log)
        .capture_env(&env_out)
        .lever_args(&["--fulcrum-wayland-socket", fulcrum.socket.to_str().unwrap()]);
    let lever = stub.start_with_env(&dir.0, my_uid(), &[("WAYLAND_DISPLAY", "wayland-0")]);
    let mut surface = handshake(&lever.surface);
    let (parent, n) = send(&mut surface, None, "What is open?");
    let events = turn_events(&mut surface, &parent, n);
    assert!(!events.iter().any(|event| event["event"] == "turn-context"));
    assert_eq!(stub_prompts(&stub_log), ["What is open?"]);
    assert!(resume(&mut surface, &parent)["turns"][0].get("context").is_none());
    let original = fulcrum.thread_socket_path(&parent);
    let harness_env = || serde_json::from_slice::<Value>(&std::fs::read(&env_out).unwrap()).unwrap();
    assert_eq!(harness_env()["WAYLAND_DISPLAY"], json!(original));
    write_frame(
        &mut surface,
        &json!({"op":"launch-thread","plain_talk":true,"message":"Independent question"}),
    )
    .unwrap();
    let launched = read_until(&mut surface, |frame| frame.get("reply").is_some());
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let id = launched["thread_id"].as_str().unwrap();
    assert_ne!(id, parent);
    let mut person = handshake(&lever.person);
    wait_until("the launched session", || {
        resume(&mut person, id)["turns"][0]["state"] != "working"
    });
    let record = resume(&mut person, id);
    let turn = &record["turns"][0];
    assert_eq!(turn["state"], "done", "{record}");
    assert!(turn.get("context").is_none(), "{turn}");
    assert!(!record.to_string().contains("Private editing session"));
    let new_socket = fulcrum.thread_socket_path(id);
    assert_ne!(new_socket, original);
    let env = harness_env();
    assert_eq!(env["WAYLAND_DISPLAY"], json!(new_socket));
    assert_eq!(env[crowbar_ipc::root_helper::ENV_THREAD_ID], id);
}

#[test]
fn a_drawer_send_while_fulcrum_stalls_holds_no_other_thread_and_carries_what_fulcrum_pushed() {
    drawer_send_while_fulcrum_stalls(DrawerSocket::Existing);
}

#[test]
fn a_new_drawer_thread_waiting_for_its_wayland_socket_does_not_interrupt_another_thread() {
    drawer_send_while_fulcrum_stalls(DrawerSocket::Timeout);
}

#[test]
fn a_new_drawer_thread_gets_its_socket_when_fulcrum_recovers_mid_stream() {
    drawer_send_while_fulcrum_stalls(DrawerSocket::Delayed);
}

enum DrawerSocket {
    Existing,
    Delayed,
    Timeout,
}

fn drawer_send_while_fulcrum_stalls(socket: DrawerSocket) {
    let dir = TempDir::new();
    let uid = my_uid();
    let fulcrum = FakeFulcrum::start(
        &dir.0,
        vec![FakeWindow {
            id: "0x1".into(),
            app_id: "foot".into(),
            title: "build".into(),
            workspace: 1,
        }],
    );
    let mut steps = Vec::new();
    for n in 0..30 {
        steps.push(json!({ "kind": "pause_ms", "ms": 50 }));
        steps.push(json!({ "kind": "text", "text": format!("{n} ") }));
    }
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "long", "steps": steps },
                { "match": "", "steps": [{ "kind": "text", "text": "seen" }] }
            ]
        }),
    );
    let env_out = dir.0.join("env.json");
    let stub = Stub::new(&script)
        .capture_env(&env_out)
        .lever_args(&["--fulcrum-wayland-socket", fulcrum.socket.to_str().unwrap()]);
    let mut lever = stub.start_with_env(&dir.0, uid, &[("WAYLAND_DISPLAY", "wayland-0")]);
    let harness_env = || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&env_out).unwrap()).unwrap();
    let mut surface = handshake(&lever.surface);
    let mut person = handshake(&lever.person);

    let existing = matches!(socket, DrawerSocket::Existing).then(|| {
        let (tid, first) = send(&mut surface, None, "what is open?");
        turn_events(&mut surface, &tid, first);
        tid
    });
    let (other_tid, warm) = send(&mut person, None, "warm up");
    turn_events(&mut person, &other_tid, warm);

    assert_eq!(
        harness_env()["WAYLAND_DISPLAY"],
        fulcrum.thread_socket_path(&other_tid).to_str().unwrap()
    );
    fulcrum.open_window("0x2", "org.gnome.TextEditor", "notes", 1);
    fulcrum.wait_manager_told();
    fulcrum.set_stall_manager(true);

    let (_, long_turn) = send(&mut person, Some(&other_tid), "long");
    let mut arrivals = Vec::new();
    let mut drawer_reply_took = None;
    let mut drawer_turn = None;
    loop {
        let frame = read_frame(&mut person).unwrap();
        if frame["thread"] != other_tid.as_str() || frame["turn"] != long_turn {
            continue;
        }
        if frame["event"] == "text" {
            arrivals.push(Instant::now());
            if arrivals.len() == 5 {
                let asked = Instant::now();
                let sent = send(&mut surface, existing.as_deref(), "and now?");
                drawer_reply_took = Some(asked.elapsed());
                drawer_turn = Some(sent);
            } else if arrivals.len() == 9 && matches!(socket, DrawerSocket::Delayed) {
                assert_eq!(harness_env()[crowbar_ipc::root_helper::ENV_THREAD_ID], other_tid);
                fulcrum.set_stall_manager(false);
            }
        }
        if frame["event"] == "done" {
            break;
        }
    }
    let drawer_reply_took = drawer_reply_took.expect("the drawer sent mid-stream");
    assert!(
        drawer_reply_took < Duration::from_millis(900),
        "the drawer's send waited on Fulcrum: {drawer_reply_took:?}"
    );
    let longest_gap = arrivals.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    assert!(
        longest_gap < Duration::from_millis(900),
        "the other thread stopped streaming while Fulcrum stalled: {longest_gap:?}"
    );
    assert_eq!(arrivals.len(), 30);

    let (drawer_tid, turn) = drawer_turn.unwrap();
    let evs = turn_events(&mut surface, &drawer_tid, turn);
    if matches!(socket, DrawerSocket::Delayed) {
        assert_eq!(
            harness_env()["WAYLAND_DISPLAY"],
            fulcrum.thread_socket_path(&drawer_tid).to_str().unwrap()
        );
    }
    if matches!(socket, DrawerSocket::Timeout) {
        let env = harness_env();
        assert_eq!(env[crowbar_ipc::root_helper::ENV_THREAD_ID], drawer_tid);
        assert_eq!(env.get("WAYLAND_DISPLAY"), Some(&serde_json::Value::Null));
        let log = lever.log_text();
        assert!(
            log.contains(&format!("could not create Wayland socket for {drawer_tid}: Timed out")),
            "{log}"
        );
    }
    assert_eq!(text_of(&evs), "seen");

    fulcrum.set_stall_manager(false);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_waits_for_the_person_with_no_time_limit_and_is_answered_once_always_or_no() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--idle-timeout-ms", "200"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let mut shell = handshake(&lever.surface);

    assert_eq!(
        ask_lever(&mut shell, json!({ "op": "watch" })),
        json!({ "reply": "activity", "working": [], "waiting": [] })
    );

    let (thread, _) = send(&mut peer, None, "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(request["state"], "waiting");
    assert_eq!(request["kind"], "command");
    assert_eq!(request["detail"], "echo hi && id -un");
    assert_eq!(
        request["answers"],
        json!([
            { "answer": "once", "name": "Allow once" },
            { "answer": "always", "name": "Always allow" },
            { "answer": "no", "name": "Reject" }
        ])
    );
    assert!(request["act"].as_str().unwrap().starts_with("act-"), "{request}");
    let request_id = request["request"].as_str().unwrap().to_string();
    assert!(request_id.starts_with("r-"), "{request}");
    let activity = read_until(&mut shell, |f| f["event"] == "activity" && f["waiting"] != json!([]));
    assert_eq!(activity["waiting"], json!([thread.clone()]));
    assert_eq!(activity["working"], json!([thread.clone()]));

    std::thread::sleep(Duration::from_millis(700));
    let status = ask_lever(&mut peer, json!({ "op": "status" }));
    assert_eq!(status["harness_started"], true);
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(list["threads"][0]["waiting"], true, "{list}");
    assert_eq!(list["threads"][0]["mode"], "ask-first", "{list}");

    let wrong = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": request_id, "answer": "maybe" }),
    );
    assert_eq!(wrong["code"], "invalid-answer");
    let missing = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": "r-000000000000", "answer": "once" }),
    );
    assert_eq!(missing["code"], "no-request");

    let ok = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": request_id, "answer": "once" }),
    );
    assert_eq!(ok, json!({ "reply": "ok" }));
    let answered = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(
        (answered["state"].as_str(), answered["answer"].as_str()),
        (Some("answered"), Some("once"))
    );
    let act = read_until(&mut peer, |f| f["event"] == "act" && f["state"] == "done");
    assert_eq!(act["detail"], "hi");
    read_until(&mut peer, |f| f["event"] == "done");
    let again = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": request_id, "answer": "once" }),
    );
    assert_eq!(again["code"], "no-request", "an answered request is answered once");

    send(&mut peer, Some(&thread), "please run it again");
    let second = read_until(&mut peer, |f| f["event"] == "request");
    ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": second["request"], "answer": "always" }),
    );
    read_until(&mut peer, |f| f["event"] == "done");
    send(&mut peer, Some(&thread), "please run it a third time");
    let third = read_until(&mut peer, |f| f["event"] == "request" || f["event"] == "done");
    assert_eq!(third["event"], "done", "always is the harness's to keep: {third}");

    send(&mut peer, Some(&thread), "please edit it");
    let edit = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(edit["kind"], "edit");
    assert_eq!(edit["path"], "/w/seed.txt");
    assert_eq!(edit["detail"], "-alpha\n+beta");
    ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": edit["request"], "answer": "no" }),
    );
    let failed = read_until(&mut peer, |f| f["event"] == "act" && f["state"] == "failed");
    assert_eq!(failed["detail"], "The user declined this tool call");
    read_until(&mut peer, |f| f["event"] == "stopped" && f["turn"] == 4);
    assert_eq!(stub_heard(&stub_log), ["once", "always", "reject"]);

    let resumed = ask_lever(&mut peer, json!({ "op": "resume", "thread": thread }));
    let answers: Vec<_> = resumed["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            t["requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["answer"].clone())
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(
        answers,
        vec![vec![json!("once")], vec![json!("always")], vec![], vec![json!("no")]]
    );
    assert_eq!(resumed["turns"][0]["mode"], "ask-first");
    read_until(&mut shell, |f| {
        f["event"] == "activity" && f["waiting"] == json!([]) && f["working"] == json!([])
    });

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn stop_and_the_ends_of_lever_and_its_harness_withdraw_a_waiting_request() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);

    let (thread, _) = send(&mut peer, None, "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread })),
        json!({ "reply": "ok" })
    );
    let withdrawn = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(
        (withdrawn["request"].clone(), withdrawn["state"].as_str()),
        (request["request"].clone(), Some("withdrawn"))
    );
    read_until(&mut peer, |f| f["event"] == "stopped");
    assert_eq!(stub_heard(&stub_log), ["cancelled"]);
    let gone = ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": thread, "request": request["request"], "answer": "once" }),
    );
    assert_eq!(gone["code"], "no-request");

    send(&mut peer, Some(&thread), "please run it again");
    read_until(&mut peer, |f| f["event"] == "request");
    drop(peer);
    lever.kill_and_wait();
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let resumed = ask_lever(&mut peer, json!({ "op": "resume", "thread": thread }));
    assert_eq!(resumed["turns"][1]["state"], "interrupted");
    assert_eq!(resumed["turns"][1]["requests"][0]["state"], "withdrawn");
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(list["threads"][0]["waiting"], false);

    send(&mut peer, Some(&thread), "please run it once more");
    read_until(&mut peer, |f| f["event"] == "request");
    let stub_pid: Vec<u32> = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|c| c.starts_with(&format!("{}\0", stub_bin())) && c.contains(script.to_str().unwrap()))
        })
        .collect();
    assert_eq!(stub_pid.len(), 1, "one stub harness runs");
    unsafe { libc::kill(stub_pid[0] as libc::pid_t, libc::SIGKILL) };
    let withdrawn = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(withdrawn["state"], "withdrawn");
    read_until(&mut peer, |f| f["event"] == "interrupted");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_thread_keeps_its_mode_and_new_threads_start_in_the_mode_the_person_chose() {
    let dir = TempDir::new();
    crowbar_lever::settings::write_settings_file(&dir.0.join("lever-settings.json"), &Default::default()).unwrap();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let mut shell = handshake(&lever.surface);

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "status" }))["default_mode"],
        "full-access"
    );
    let saved = ask_lever(&mut peer, json!({"op":"set-default-mode","mode":"ask-first"}));
    assert_eq!(saved["reply"], "default-mode");
    let models = ask_lever(&mut peer, json!({ "op": "models" }));
    assert_eq!(
        models["modes"],
        json!([
            { "id": "ask-first", "name": "Ask first" },
            { "id": "full-access", "name": "Full access" },
            { "id": "plan", "name": "Plan" }
        ])
    );

    let (first, _) = send(&mut peer, None, "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");
    ask_lever(
        &mut peer,
        json!({ "op": "answer", "thread": first, "request": request["request"], "answer": "once" }),
    );
    read_until(&mut peer, |f| f["event"] == "done");
    assert!(stub_modes_set(&stub_log).is_empty());

    let set = ask_lever(
        &mut shell,
        json!({ "op": "set-mode", "thread": first, "mode": "full-access" }),
    );
    assert_eq!(
        set,
        json!({ "reply": "mode-set", "thread": first, "mode": "full-access" })
    );
    send(&mut peer, Some(&first), "please run it again");
    let next = read_until(&mut peer, |f| f["event"] == "request" || f["event"] == "done");
    assert_eq!(next["event"], "done", "{next}");
    assert_eq!(stub_modes_set(&stub_log), ["build"]);

    let bad = ask_lever(&mut peer, json!({ "op": "set-mode", "thread": first, "mode": "yolo" }));
    assert_eq!(bad["code"], "invalid-mode");
    let bad = ask_lever(&mut peer, json!({ "op": "set-default-mode", "mode": "plan" }));
    assert_eq!(bad["code"], "invalid-mode");
    let bad = ask_lever(&mut peer, json!({ "op": "send", "text": "x", "mode": "yolo" }));
    assert_eq!(bad["code"], "invalid-mode");

    let default = ask_lever(&mut shell, json!({ "op": "set-default-mode", "mode": "full-access" }));
    assert_eq!(default, json!({ "reply": "default-mode", "mode": "full-access" }));
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "status" }))["default_mode"],
        "full-access"
    );
    let (second, _) = send(&mut peer, None, "please run it");
    let next = read_until(&mut peer, |f| f["event"] == "request" || f["event"] == "done");
    assert_eq!(next["event"], "done", "{next}");
    write_frame(
        &mut peer,
        &json!({ "op": "send", "text": "please run it", "cwd": "/tmp", "mode": "ask-first" }),
    )
    .unwrap();
    let third = read_until(&mut peer, |f| f["reply"] == "sent")["thread"]
        .as_str()
        .unwrap()
        .to_string();
    let request = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(request["thread"], third.as_str());

    let busy = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": third, "mode": "full-access" }),
    );
    assert_eq!(busy["code"], "working");
    ask_lever(&mut peer, json!({ "op": "stop", "thread": third }));
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == third.as_str());

    ask_lever(&mut peer, json!({ "op": "set-mode", "thread": first, "mode": "plan" }));
    send(&mut peer, Some(&first), "please edit it");
    let refused = read_until(&mut peer, |f| f["event"] == "act" && f["state"] == "failed");
    assert_eq!(refused["detail"], "Not allowed in this mode");
    read_until(&mut peer, |f| f["event"] == "done");

    ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": second, "mode": "ask-first" }),
    );
    send(&mut peer, Some(&second), "please switch");
    let updated = read_until(&mut peer, |f| f["event"] == "thread-updated");
    assert_eq!(
        updated,
        json!({ "event": "thread-updated", "thread": second, "mode": "full-access" })
    );
    read_until(&mut peer, |f| f["event"] == "done");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    let modes: std::collections::BTreeMap<String, String> = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["thread"].as_str().unwrap().to_string(),
                t["mode"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(modes[&first], "plan");
    assert_eq!(modes[&second], "full-access");
    assert_eq!(modes[&third], "ask-first");
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "resume", "thread": first }))["mode"],
        "plan"
    );
    let before = stub_modes_set(&stub_log).len();
    send(&mut peer, Some(&first), "hello");
    read_until(&mut peer, |f| f["event"] == "done");
    assert_eq!(stub_modes_set(&stub_log)[before..], ["plan"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn lever_adds_ask_first_for_its_own_harness_and_leaves_the_persons_opencode_files_alone() {
    let dir = TempDir::new();
    let uid = my_uid();
    let home = dir.0.join("home");
    let config = home.join(".config/opencode");
    std::fs::create_dir_all(&config).unwrap();
    let mine = b"{\n  // the person's own\n  \"permission\": {\"bash\": {\"*\": \"allow\", \"rm *\": \"deny\"}},\n  \"agent\": {\"mine\": {\"mode\": \"primary\"}},\n}\n";
    std::fs::write(config.join("opencode.jsonc"), mine).unwrap();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let env_out = dir.0.join("env.json");
    let stub = Stub::opencode(&script).log(&stub_log).capture_env(&env_out);
    let xdg = home.join(".config");
    let env = [
        ("HOME", home.to_str().unwrap()),
        ("XDG_CONFIG_HOME", xdg.to_str().unwrap()),
        (
            "OPENCODE_CONFIG_CONTENT",
            r#"{"agent":{"from-env":{"mode":"primary"}}}"#,
        ),
    ];
    let mut lever = stub.start_with_env(&dir.0, uid, &env);
    let mut peer = handshake(&lever.person);
    send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");

    let seen: Value = serde_json::from_str(&std::fs::read_to_string(&env_out).unwrap()).unwrap();
    let content: Value = serde_json::from_str(seen["OPENCODE_CONFIG_CONTENT"].as_str().unwrap()).unwrap();
    assert_eq!(content["default_agent"], "crowbar-ask-first");
    let permission = &content["agent"]["crowbar-ask-first"]["permission"];
    let mut expected = json!({
        "bash": { "*": "ask", "rm *": "deny" },
        "edit": { "*": "ask" },
            "subagent": {
                "*": "ask",
                "general": "deny",
                "explore": "deny",
                "crowbar-ask-first-general": "allow",
                "crowbar-ask-first-explore": "allow"
            }
    });
    for tool in [
        "crowbar_*",
        "crowbar_make_project",
        "crowbar_launch_thread",
        "crowbar_update_project",
        "crowbar_run_project_script",
        "crowbar_generate_image",
        "crowbar_cancel_task",
        "crowbar_integrate_task",
        "crowbar_task_workspace",
        "crowbar_send_thread",
        "crowbar_stop_thread",
        "crowbar_set_wait",
    ] {
        expected[tool] = json!({ "*": "ask" });
    }
    for tool in [
        "crowbar_desktop_context",
        "crowbar_request_secret",
        "crowbar_request_thread",
        "crowbar_find_notes",
        "crowbar_read_personal_skill",
        "crowbar_keep_note",
        "crowbar_project_goal",
        "crowbar_read_clipboard",
        "crowbar_read_selection",
        "crowbar_capture_window",
        "crowbar_capture_display",
        "crowbar_capture",
        "crowbar_act_on_tree",
        "crowbar_click",
        "crowbar_double_click",
        "crowbar_drag",
        "crowbar_scroll",
        "crowbar_type",
        "crowbar_key",
        "crowbar_wait",
        "crowbar_zoom",
        "crowbar_start_recording",
        "crowbar_stop_recording",
        "crowbar_read_terminal",
        "crowbar_read_tree",
        "crowbar_work_limits",
        "crowbar_list_waits",
        "crowbar_end_wait",
        "crowbar_run_as_root",
        "crowbar_run_as_root_in_order",
        "crowbar_read_thread",
        "crowbar_wait_thread",
        "crowbar_list_harnesses",
        "crowbar_list_projects",
        "crowbar_list_threads",
        "crowbar_delegate_targets",
        "crowbar_delegate",
        "crowbar_task_result",
        "crowbar_remove_task_copies",
        "crowbar_task_message",
        "crowbar_task_messages",
    ] {
        expected[tool] = json!({ "*": "allow" });
    }
    assert_eq!(permission, &expected);
    assert_eq!(
        content["agent"]["crowbar-ask-first-general"]["permission"]["bash"],
        json!({ "*": "ask", "rm *": "deny" })
    );
    assert_eq!(
        content["agent"]["crowbar-ask-first-explore"]["permission"]["bash"],
        json!({ "*": "ask", "rm *": "deny" })
    );
    assert_eq!(
        content["agent"]["build"]["permission"]["subagent"]["crowbar-ask-first-*"],
        json!("deny")
    );
    let order: Vec<&String> = permission["bash"].as_object().unwrap().keys().collect();
    assert_eq!(order, ["*", "rm *"], "the person's rule comes after Ask first's");
    assert_eq!(content["agent"]["from-env"], json!({ "mode": "primary" }), "{content}");
    assert_eq!(content["plugins"], json!(["-opencode.tool.automation"]));
    assert!(content.get("automations").is_none());
    assert_eq!(content["update"], "disable");

    assert_eq!(std::fs::read(config.join("opencode.jsonc")).unwrap(), mine);
    let files: Vec<_> = std::fs::read_dir(&config)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(files, vec![std::ffi::OsString::from("opencode.jsonc")]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_the_harness_ignores_ends_the_turn_and_every_command_it_started() {
    let dir = TempDir::new();
    let uid = my_uid();
    let pid_file = dir.0.join("sleep.pid");
    let detached_file = dir.0.join("detached.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "ignore",
                    "steps": [
                        { "kind": "spawn", "pid_file": pid_file.to_str().unwrap() },
                        { "kind": "spawn", "pid_file": detached_file.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "Working" }
                    ],
                    "stall": true,
                    "ignore_cancel": true
                },
                { "match": "other", "steps": [{ "kind": "text", "text": "Other" }], "stall": true },
                { "match": "hello", "steps": [{ "kind": "text", "text": "Hello again" }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--stop-timeout-ms", "500"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);

    let (other, _) = send(&mut peer, None, "other");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == other.as_str());
    let (stuck, _) = send(&mut peer, None, "ignore");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == stuck.as_str());
    let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    assert!(alive(pid), "the turn's command runs");
    let detached: u32 = std::fs::read_to_string(&detached_file).unwrap().trim().parse().unwrap();
    assert!(alive(detached), "the command it left behind runs");

    let asked = Instant::now();
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": stuck })),
        json!({ "reply": "ok" })
    );
    let stopped = read_until(&mut peer, |f| {
        f["thread"] == stuck.as_str() && ["stopped", "interrupted"].contains(&f["event"].as_str().unwrap_or(""))
    });
    let waited = asked.elapsed();
    assert!(
        waited >= Duration::from_millis(450),
        "Lever waited for the harness first: {waited:?}"
    );
    assert_eq!(stopped["event"], "stopped");
    wait_until("the turn's commands to end", || !alive(pid) && !alive(detached));
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    let other_row = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == other.as_str())
        .unwrap();
    assert_eq!(other_row["working"], true, "other thread keeps working: {other_row}");
    assert_eq!(ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"], true);
    assert!(
        lever.log_text().contains("did not stop a turn when asked"),
        "{}",
        lever.log_text()
    );

    let resumed = ask_lever(&mut peer, json!({ "op": "resume", "thread": stuck }));
    assert_eq!(resumed["turns"][0]["state"], "stopped");
    send(&mut peer, Some(&stuck), "hello");
    let text = read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == stuck.as_str());
    assert_eq!(text["text"], "Hello again");
    read_until(&mut peer, |f| f["event"] == "done" && f["thread"] == stuck.as_str());

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": other })),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == other.as_str());

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_the_harness_carries_out_leaves_the_other_threads_working() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "one", "steps": [{ "kind": "text", "text": "One" }], "stall": true },
                { "match": "two", "steps": [{ "kind": "text", "text": "Two" }], "stall": true }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--stop-timeout-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (one, _) = send(&mut peer, None, "one");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == one.as_str());
    let (two, _) = send(&mut peer, None, "two");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == two.as_str());

    ask_lever(&mut peer, json!({ "op": "stop", "thread": two }));
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == two.as_str());
    std::thread::sleep(Duration::from_millis(600));
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    let one_now = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == one.as_str())
        .unwrap();
    assert_eq!(one_now["state"], "working", "{list}");
    assert!(!lever.log_text().contains("did not stop a turn when asked"));

    ask_lever(&mut peer, json!({ "op": "stop", "thread": one }));
    read_until(&mut peer, |f| f["event"] == "stopped" && f["thread"] == one.as_str());
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_after_its_turn_keeps_the_harness_until_stop_withdraws_it() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [{ "kind": "text", "text": "Done here." }],
                "after": [{ "kind": "ask", "id": "c7", "title": "make", "raw_input": { "command": "make" } }]
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--idle-timeout-ms", "300"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut watcher = handshake(&lever.surface);
    assert_eq!(
        ask_lever(&mut watcher, json!({"op":"list","watch":true}))["reply"],
        "list"
    );
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");
    let request = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(
        (request["turn"].as_u64(), request["detail"].as_str()),
        (Some(1), Some("make"))
    );

    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"], true);
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(
        (
            list["threads"][0]["working"].clone(),
            list["threads"][0]["waiting"].clone()
        ),
        (json!(false), json!(true))
    );

    let snapshot = read_until(&mut watcher, |f| {
        f["event"] == "thread-changes" && f["threads"][0]["waiting"] == true
    });
    assert_eq!(snapshot["threads"][0]["working"], false);
    assert_eq!(snapshot["threads"][0]["archived"], false);
    assert_eq!(snapshot["threads"][0]["mode"], "ask-first");
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"delete","thread":thread}))["code"],
        "working"
    );
    assert_eq!(
        ask_lever(&mut peer, json!({"op":"resume","thread":thread}))["reply"],
        "resumed"
    );

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread })),
        json!({ "reply": "ok" })
    );
    let withdrawn = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(withdrawn["state"], "withdrawn");
    wait_until("the idle harness to stop", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });
    assert_eq!(stub_heard(&stub_log), ["cancelled"]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_stop_for_a_turn_that_ended_withdraws_nothing_of_the_turn_after_it() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, first) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");
    send(&mut peer, Some(&thread), "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");

    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread, "turn": first })),
        json!({ "reply": "ok" })
    );
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(list["threads"][0]["waiting"], true, "{list}");
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({ "op": "answer", "thread": thread, "request": request["request"], "answer": "once" })
        ),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "done");
    assert_eq!(stub_heard(&stub_log), ["once"]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_the_person_asked_to_stop_asks_them_nothing_more() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [
                    { "kind": "text", "text": "Working" },
                    { "kind": "pause_ms", "ms": 400 },
                    { "kind": "ask", "id": "c1", "title": "make", "raw_input": { "command": "make" } }
                ],
                "stall": true,
                "ignore_cancel": true
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--stop-timeout-ms", "5000"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "text");
    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));

    let end = read_until(&mut peer, |f| f["event"] == "request" || f["event"] == "stopped");
    assert_eq!(end["event"], "stopped", "{end}");
    assert_eq!(stub_heard(&stub_log), ["cancelled"]);
    let resumed = ask_lever(&mut peer, json!({ "op": "resume", "thread": thread }));
    assert_eq!(resumed["turns"][0]["requests"], json!([]));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_stopped_while_its_mode_is_set_holds_the_thread_until_the_harness_answers() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "set_config_delay_ms": 600,
            "turns": [
                {
                    "match": "please run",
                    "steps": [{ "kind": "ask", "id": "c1", "title": "make", "raw_input": { "command": "make" } }]
                },
                { "steps": [{ "kind": "text", "text": "Hello." }] }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");

    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "hello again", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    wait_until("Lever asks for Full access", || stub_modes_set(&stub_log) == ["build"]);
    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    read_until(&mut peer, |f| f["event"] == "stopped");

    let busy = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": thread, "mode": "ask-first" }),
    );
    assert_eq!(busy["code"], "working", "{busy}");
    let busy = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "please run it" }),
    );
    assert_eq!(busy["code"], "working", "{busy}");

    wait_until("the thread is free", || {
        ask_lever(
            &mut peer,
            json!({ "op": "set-mode", "thread": thread, "mode": "ask-first" }),
        )["reply"]
            == "mode-set"
    });
    send(&mut peer, Some(&thread), "please run it");
    let asked = read_until(&mut peer, |f| f["event"] == "request" || f["event"] == "done");
    assert_eq!(asked["event"], "request", "{asked}");
    assert_eq!(stub_modes_set(&stub_log), ["build", "crowbar-ask-first"]);
    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    read_until(&mut peer, |f| f["event"] == "stopped");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_says_only_what_changed_still_offers_its_modes() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "partial_config_replies": true,
            "models": [{ "id": "m1", "name": "One" }, { "id": "m2", "name": "Two" }],
            "turns": [{ "steps": [{ "kind": "text", "text": "Hello." }] }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "set-model", "thread": thread, "model": "m2" }))["reply"],
        "model-set"
    );
    let models = ask_lever(&mut peer, json!({ "op": "models" }));
    assert_eq!(models["modes"].as_array().map(Vec::len), Some(3), "{models}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_global_starting_choice_is_independent_of_the_modes_offered_for_a_thread() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_values": ["default", "yolo"],
            "turns": [{ "steps": [{ "kind": "text", "text": "Hello." }] }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    send(&mut peer, None, "hello");
    let end = read_until(&mut peer, |f| {
        ["done", "failed"].contains(&f["event"].as_str().unwrap_or(""))
    });
    assert_eq!(end["event"], "done", "{end}");
    assert!(stub_modes_set(&stub_log).is_empty());
    assert_eq!(ask_lever(&mut peer, json!({ "op": "models" }))["modes"], json!([]));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "mode_values": ["crowbar-ask-first", "plan"],
            "turns": [{ "steps": [{ "kind": "text", "text": "Hello." }] }]
        }),
    );
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    ask_lever(&mut peer, json!({ "op": "models" }));
    for mode in ["auto", "full-access"] {
        let saved = ask_lever(&mut peer, json!({"op":"set-default-mode","mode":mode}));
        assert_eq!(saved["reply"], "default-mode", "{saved}");
        assert_eq!(saved["mode"], mode);
    }
    let refused = ask_lever(&mut peer, json!({"op":"send","mode":"full-access","text":"hello"}));
    assert_eq!(refused["code"], "invalid-mode", "{refused}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_answer_the_database_does_not_take_is_kept_and_saved_when_it_does() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    refuse_writes(&db, "UPDATE ON requests");
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({ "op": "answer", "thread": thread, "request": request["request"], "answer": "once" })
        ),
        json!({ "reply": "ok" })
    );
    let answered = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(
        (answered["state"].as_str(), answered["answer"].as_str()),
        (Some("answered"), Some("once"))
    );
    read_until(&mut peer, |f| f["event"] == "done");
    let list = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(list["threads"][0]["waiting"], false, "{list}");
    let resumed = ask_lever(&mut peer, json!({ "op": "resume", "thread": thread }));
    assert_eq!(resumed["turns"][0]["requests"][0]["state"], "answered");

    db.execute_batch("DROP TRIGGER refused").unwrap();
    wait_until("the answer is saved", || {
        db.query_row("SELECT state FROM requests", [], |r| r.get::<_, String>(0))
            .is_ok_and(|state| state == "answered")
    });
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_the_harness_withdraws_is_answered_cancelled_and_withdrawn_for_the_person() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [
                    { "kind": "ask", "id": "c1", "title": "make", "raw_input": { "command": "make" },
                      "withdraw_after_ms": 300 },
                    { "kind": "text", "text": "Done." }
                ]
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "request" && f["state"] == "waiting");
    let withdrawn = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(withdrawn["state"], "withdrawn");
    read_until(&mut peer, |f| f["event"] == "stopped");
    wait_until("the harness has its answer", || stub_heard(&stub_log) == ["cancelled"]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_in_another_mode_tells_who_watches_the_threads_mode() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");
    let mut shell = handshake(&lever.surface);
    ask_lever(&mut shell, json!({ "op": "resume", "thread": thread }));

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread, "text": "hello", "mode": "full-access" }),
    )
    .unwrap();
    let updated = read_until(&mut shell, |f| {
        f["event"] == "thread-updated" || f["event"] == "message"
    });
    assert_eq!(
        updated,
        json!({ "event": "thread-updated", "thread": thread, "mode": "full-access" })
    );
    read_until(&mut shell, |f| f["event"] == "done");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_that_does_not_say_its_kind_leaves_its_acts_kind() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "turns": [{
                "steps": [{ "kind": "ask", "id": "c1", "title": "make", "raw_input": { "command": "make" },
                            "request_without_kind": true }]
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    let act = read_until(&mut peer, |f| f["event"] == "act");
    let request = read_until(&mut peer, |f| f["event"] == "request");
    let resumed = ask_lever(&mut peer, json!({ "op": "resume", "thread": thread }));
    assert_eq!(resumed["turns"][0]["acts"][0]["kind"], act["kind"], "{resumed}");
    assert_eq!(request["kind"], "other");
    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    read_until(&mut peer, |f| f["event"] == "stopped");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn turns_the_person_asked_to_stop_end_as_stopped_when_the_harness_is_ended() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                { "match": "one", "steps": [{ "kind": "text", "text": "One" }], "stall": true, "ignore_cancel": true },
                { "match": "two", "steps": [{ "kind": "text", "text": "Two" }], "stall": true, "ignore_cancel": true }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--stop-timeout-ms", "600"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (one, _) = send(&mut peer, None, "one");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == one.as_str());
    let (two, _) = send(&mut peer, None, "two");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == two.as_str());
    ask_lever(&mut peer, json!({ "op": "stop", "thread": one }));
    std::thread::sleep(Duration::from_millis(200));
    ask_lever(&mut peer, json!({ "op": "stop", "thread": two }));
    let mut ended = std::collections::BTreeMap::new();
    while ended.len() < 2 {
        let frame = read_until(&mut peer, |f| {
            ["stopped", "interrupted"].contains(&f["event"].as_str().unwrap_or(""))
        });
        ended.insert(
            frame["thread"].as_str().unwrap().to_string(),
            frame["event"].as_str().unwrap().to_string(),
        );
    }
    assert_eq!(ended[&one], "stopped");
    assert_eq!(ended[&two], "stopped", "the person asked to stop it too");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_ends_when_told_to_stop_leaves_nothing_of_the_turn_running() {
    let dir = TempDir::new();
    let uid = my_uid();
    let detached_file = dir.0.join("detached.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    { "kind": "spawn", "pid_file": detached_file.to_str().unwrap(), "detach": true },
                    { "kind": "text", "text": "Working" }
                ],
                "stall": true,
                "exit_on_cancel": true
            }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "text");
    let detached: u32 = std::fs::read_to_string(&detached_file).unwrap().trim().parse().unwrap();
    assert!(alive(detached), "the command it left behind runs");

    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    let end = read_until(&mut peer, |f| {
        ["stopped", "interrupted"].contains(&f["event"].as_str().unwrap_or(""))
    });
    assert_eq!(end["event"], "stopped");
    wait_until("the turn's command ends", || !alive(detached));
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

fn lever_with_unanswered_mode_changes(dir: &TempDir) -> RunningLever {
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "modes": true,
            "set_config_delay_ms": 60000,
            "turns": [{ "steps": [{ "kind": "text", "text": "Hello." }] }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script)
        .log(&stub_log)
        .lever_args(&["--stop-timeout-ms", "500"]);
    stub.start(&dir.0, uid)
}

#[test]
fn a_harness_that_never_answers_an_idle_mode_change_leaves_the_thread_free_to_retry() {
    let dir = TempDir::new();
    let mut lever = lever_with_unanswered_mode_changes(&dir);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");

    let change = json!({ "op": "set-mode", "thread": thread, "mode": "full-access" });
    let refused = ask_lever(&mut peer, change.clone());
    assert_eq!(refused["code"], "harness-error", "{refused}");
    assert_eq!(stub_modes_set(&dir.0.join("stub.log")), ["build"]);
    assert!(lever.log_text().contains("did not answer a change of mode"));
    assert_eq!(resume(&mut peer, &thread)["mode"], "ask-first");
    let retry = ask_lever(&mut peer, change);
    assert_eq!(retry["reply"], "mode-set", "{retry}");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_never_answers_a_stopped_turns_mode_is_ended_and_the_thread_is_free() {
    let dir = TempDir::new();
    let stub_log = dir.0.join("stub.log");
    let mut lever = lever_with_unanswered_mode_changes(&dir);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");
    let sent = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "hello again", "mode": "full-access" }),
    );
    assert_eq!(sent["reply"], "sent", "{sent}");
    wait_until("Lever asks for Full access", || stub_modes_set(&stub_log) == ["build"]);
    assert!(
        !lever.log_text().contains("did not answer a change of mode"),
        "{}",
        lever.log_text()
    );
    let stop = ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    assert_eq!(stop["reply"], "ok", "{stop}");
    let events = turn_events(&mut peer, &thread, sent["turn"].as_u64().unwrap());
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");

    wait_until("the unanswered mode change times out", || {
        lever.log_text().contains("did not answer a change of mode")
    });
    let retry = ask_lever(
        &mut peer,
        json!({ "op": "set-mode", "thread": thread, "mode": "full-access" }),
    );
    assert_eq!(retry["reply"], "mode-set", "{retry}");
    assert_eq!(stub_prompts(&stub_log), ["hello"]);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_never_answers_a_change_of_model_leaves_the_thread_free_on_its_model() {
    for by_message in [false, true] {
        let dir = TempDir::new();
        let script = write_script(
            &dir.0,
            &json!({
                "models": [{ "id": "m1", "name": "One" }, { "id": "m2", "name": "Two" }],
                "set_config_delay_ms": 60000,
                "turns": [{ "steps": [{ "kind": "text", "text": "Hello." }] }]
            }),
        );
        let stub_log = dir.0.join("stub.log");
        let stub = Stub::opencode(&script)
            .log(&stub_log)
            .lever_args(&["--stop-timeout-ms", "500"]);
        let mut lever = stub.start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        let (thread, _) = send(&mut peer, None, "hello");
        read_until(&mut peer, |f| f["event"] == "done");
        let before = resume(&mut peer, &thread)["model"].clone();
        assert_ne!(before, "m2");

        let unanswered = "did not answer a change of Model";
        if by_message {
            let sent = ask_lever(
                &mut peer,
                json!({ "op": "send", "thread": thread, "text": "two", "model": "m2" }),
            );
            assert_eq!(sent["reply"], "sent", "{sent}");
            wait_until("Lever asks for the Model", || {
                stub_config_set(&stub_log, "model") == ["m2"]
            });
            ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
            read_until(&mut peer, |f| f["event"] == "stopped");
            wait_until("the unanswered change to end", || lever.log_text().contains(unanswered));
        } else {
            let refused = ask_lever(&mut peer, json!({ "op": "set-model", "thread": thread, "model": "m2" }));
            assert_eq!(refused["code"], "harness-error", "{refused}");
            assert!(lever.log_text().contains(unanswered), "{}", lever.log_text());
        }
        assert_eq!(resume(&mut peer, &thread)["model"], before);
        send(&mut peer, Some(&thread), "three");
        read_until(&mut peer, |f| f["event"] == "done");
        assert_eq!(stub_prompts(&stub_log), ["hello", "three"]);
        assert_eq!(resume(&mut peer, &thread)["model"], before);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn a_stop_the_harness_ignores_ends_what_it_started_and_not_what_an_earlier_harness_left() {
    let dir = TempDir::new();
    let uid = my_uid();
    let earlier_file = dir.0.join("earlier.pid");
    let stuck_file = dir.0.join("stuck.pid");
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [
                {
                    "match": "leave",
                    "steps": [
                        { "kind": "spawn", "pid_file": earlier_file.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "Left a server running." }
                    ]
                },
                {
                    "match": "ignore",
                    "steps": [
                        { "kind": "spawn", "pid_file": stuck_file.to_str().unwrap(), "detach": true },
                        { "kind": "text", "text": "Working" }
                    ],
                    "stall": true,
                    "ignore_cancel": true
                }
            ]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub =
        Stub::opencode(&script)
            .log(&stub_log)
            .lever_args(&["--idle-timeout-ms", "300", "--stop-timeout-ms", "500"]);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);

    send(&mut peer, None, "leave");
    read_until(&mut peer, |f| f["event"] == "done");
    let earlier: u32 = std::fs::read_to_string(&earlier_file).unwrap().trim().parse().unwrap();
    wait_until("the idle harness is stopped", || {
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"] == false
    });

    let (stuck, _) = send(&mut peer, None, "ignore");
    read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == stuck.as_str());
    let mine: u32 = std::fs::read_to_string(&stuck_file).unwrap().trim().parse().unwrap();
    ask_lever(&mut peer, json!({ "op": "stop", "thread": stuck }));
    read_until(&mut peer, |f| f["event"] == "stopped");
    wait_until("the stopped turn's command ends", || !alive(mine));
    let still = alive(earlier);
    unsafe { libc::kill(earlier as libc::pid_t, libc::SIGKILL) };
    assert!(still, "what an earlier harness left is not this one's to end");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn how_a_request_ends_is_told_though_the_database_can_be_neither_read_nor_written() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("ALTER TABLE requests RENAME TO requests_away")
        .unwrap();
    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    let withdrawn = read_until(&mut peer, |f| f["event"] == "request");
    assert_eq!(
        (
            withdrawn["request"].clone(),
            withdrawn["state"].as_str(),
            withdrawn["detail"].as_str()
        ),
        (request["request"].clone(), Some("withdrawn"), Some("echo hi && id -un"))
    );
    db.execute_batch("ALTER TABLE requests_away RENAME TO requests")
        .unwrap();
    wait_until("the end is saved", || {
        db.query_row("SELECT state FROM requests", [], |r| r.get::<_, String>(0))
            .is_ok_and(|state| state == "withdrawn")
    });
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_request_lever_holds_is_answered_and_a_working_thread_stopped_though_its_record_cannot_be_read() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = ask_script(&dir.0);
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, uid);
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "please run it");
    let request = read_until(&mut peer, |f| f["event"] == "request");

    let db = rusqlite::Connection::open(lever.database()).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("ALTER TABLE threads RENAME TO threads_away").unwrap();
    assert_eq!(
        ask_lever(
            &mut peer,
            json!({ "op": "answer", "thread": thread, "request": request["request"], "answer": "once" })
        ),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "request" && f["state"] == "answered");
    db.execute_batch("ALTER TABLE threads_away RENAME TO threads").unwrap();
    read_until(&mut peer, |f| f["event"] == "done" || f["event"] == "failed");

    send(&mut peer, Some(&thread), "please stall");
    read_until(&mut peer, |f| f["event"] == "text");
    db.execute_batch("ALTER TABLE threads RENAME TO threads_away").unwrap();
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "stop", "thread": thread })),
        json!({ "reply": "ok" })
    );
    read_until(&mut peer, |f| f["event"] == "stopped");
    db.execute_batch("ALTER TABLE threads_away RENAME TO threads").unwrap();
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn list_watch_tracks_terminal_work_and_archive_preserves_history_without_a_harness() {
    let dir = TempDir::new();
    let script = dir.0.join("script.json");
    std::fs::write(
        &script,
        r#"{"turns":[{"match":"slow","stall":true,"steps":[{"kind":"text","text":"working"}]}]}"#,
    )
    .unwrap();
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut watcher = handshake(&lever.surface);
    write_frame(&mut watcher, &json!({"op":"list","watch":true})).unwrap();
    assert_eq!(read_frame(&mut watcher).unwrap()["threads"], json!([]));
    let mut terminal = handshake(&lever.person);
    write_frame(&mut terminal, &json!({"op":"send","text":"slow","cwd":"/tmp"})).unwrap();
    let sent = read_until(&mut terminal, |v| v["reply"] == "sent");
    let tid = &sent["thread"];
    let list = read_until(&mut watcher, |v| v["event"] == "thread-changes");
    assert_eq!(list["threads"][0]["thread"], *tid);
    assert_eq!(list["threads"][0]["cwd"], "/tmp");
    assert_eq!(list["threads"][0]["state"], "working");
    let mut admin = handshake(&lever.person);
    write_frame(&mut admin, &json!({"op":"delete","thread":tid})).unwrap();
    assert_eq!(read_frame(&mut admin).unwrap()["code"], "working");
    write_frame(&mut admin, &json!({"op":"archive","thread":tid})).unwrap();
    assert_eq!(read_frame(&mut admin).unwrap()["reply"], "archived");
    let hidden = read_until(&mut watcher, |v| {
        v["event"] == "thread-changes"
            && v["threads"]
                .as_array()
                .and_then(|arr| arr.first())
                .is_some_and(|t| t["archived"] == true && t["working"] == false)
    });
    assert_eq!(hidden["threads"][0]["archived"], true);
    assert_eq!(hidden["threads"][0]["working"], false);
    assert_eq!(hidden["threads"][0]["state"], "interrupted");
    write_frame(&mut admin, &json!({"op":"list"})).unwrap();
    assert_eq!(read_frame(&mut admin).unwrap()["threads"], json!([]));
    write_frame(&mut admin, &json!({"op":"status"})).unwrap();
    assert_eq!(read_frame(&mut admin).unwrap()["harness_started"], false);
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
    let mut lever = RunningLever::start(&dir.0, my_uid(), my_uid());
    let mut peer = handshake(&lever.surface);
    write_frame(&mut peer, &json!({"op":"list"})).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["threads"], json!([]));
    write_frame(&mut peer, &json!({"op":"resume","thread":tid})).unwrap();
    let resumed = read_frame(&mut peer).unwrap();
    assert_eq!(resumed["turns"][0]["message"], "slow");
    write_frame(&mut peer, &json!({"op":"status"})).unwrap();
    assert_eq!(read_frame(&mut peer).unwrap()["harness_started"], false);
    lever.signal(libc::SIGTERM);
    assert!(lever.wait().success());
}

#[test]
fn delete_removes_the_record_and_asks_the_harness_but_keeps_history_on_failure() {
    for fails in [false, true] {
        let dir = TempDir::new();
        let script = dir.0.join("script.json");
        let rpc = dir.0.join("rpc.jsonl");
        let mut spec = json!({"delete_session":true,"turns":[{"steps":[{"kind":"text","text":"answer"}]}]});
        if fails {
            spec["delete_session_error"] = json!({"code":-32603,"message":"Could not delete session"});
        }
        std::fs::write(&script, spec.to_string()).unwrap();
        let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc), None);
        let mut peer = handshake(&lever.person);
        write_frame(&mut peer, &json!({"op":"send","text":"hello","cwd":"/tmp"})).unwrap();
        let sent = read_until(&mut peer, |v| v["reply"] == "sent");
        let tid = sent["thread"].clone();
        read_until(&mut peer, |v| v["event"] == "done");
        lever.signal(libc::SIGTERM);
        assert!(lever.wait().success());
        let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc), None);
        let mut peer = handshake(&lever.person);
        write_frame(&mut peer, &json!({"op":"delete","thread":tid})).unwrap();
        let reply = read_until(&mut peer, |v| v.get("reply").is_some());
        assert_eq!(reply["reply"], if fails { "error" } else { "deleted" });
        write_frame(&mut peer, &json!({"op":"resume","thread":tid})).unwrap();
        let record = read_until(&mut peer, |v| v.get("reply").is_some());
        assert_eq!(record["reply"], if fails { "resumed" } else { "error" });
        assert!(std::fs::read_to_string(&rpc).unwrap().contains("session/delete"));
        let db = rusqlite::Connection::open(lever.database()).unwrap();
        let turns: i64 = db.query_row("SELECT count(*) FROM turns", [], |r| r.get(0)).unwrap();
        assert_eq!(turns, if fails { 1 } else { 0 });
        lever.signal(libc::SIGTERM);
        assert!(lever.wait().success());
    }
}

/// A script with three Models from two providers: one with effort levels,
/// one with fewer, and one with none.
fn effort_script(dir: &Path, more: Value) -> PathBuf {
    let mut script = json!({
        "models": [
            { "id": "stub/stub-1", "name": "stub/Stub One", "efforts": ["low", "high"] },
            { "id": "stub/stub-2", "name": "stub/Stub Two" },
            { "id": "other/stub-3", "name": "other/Stub Three", "efforts": ["low"] }
        ],
        "default_model": "stub/stub-1",
        "turns": [{ "match": "", "steps": [{ "kind": "text", "text": "{model} at {effort}" }] }]
    });
    for (key, value) in more.as_object().unwrap() {
        script[key] = value.clone();
    }
    write_script(dir, &script)
}

#[test]
fn models_say_each_models_provider_apart_from_its_name() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({}));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let models = ask_lever(&mut peer, json!({ "op": "models" }));
    assert_eq!(
        models["models"],
        json!([
            { "id": "stub/stub-1", "name": "Stub One", "provider": "stub", "provider_name": "stub", "switches": [] },
            { "id": "stub/stub-2", "name": "Stub Two", "provider": "stub", "provider_name": "stub", "switches": [] },
            { "id": "other/stub-3", "name": "Stub Three", "provider": "other", "provider_name": "other", "switches": [] }
        ])
    );
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_models_effort_levels_are_read_from_the_harness_and_kept() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({}));
    let stub_log = dir.0.join("stub.log");
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&stub_log), None);
    let mut peer = handshake(&lever.person);

    let levels = ask_lever(&mut peer, json!({ "op": "efforts", "model": "other/stub-3" }));
    assert_eq!(
        levels,
        json!({ "reply": "efforts", "instance": "opencode", "model": "other/stub-3", "efforts": [
            { "id": "low", "name": "Low" },
            { "id": "default", "name": "Default" }
        ]})
    );
    assert_eq!(stub_config_set(&stub_log, "model"), ["other/stub-3"]);
    let methods = |log: &Path| -> Vec<String> {
        live_log_entries(log)
            .into_iter()
            .filter_map(|v| v["method"].as_str().map(str::to_string))
            .collect()
    };
    wait_until("the session to be closed", || {
        methods(&stub_log)
            == [
                "initialize",
                "session/new",
                "session/set_config_option",
                "session/close",
            ]
    });

    let again = ask_lever(&mut peer, json!({ "op": "efforts", "model": "other/stub-3" }));
    assert_eq!(again, levels);
    assert_eq!(methods(&stub_log).len(), 4);

    let default = ask_lever(&mut peer, json!({ "op": "efforts", "model": "stub/stub-1" }));
    assert_eq!(
        default["efforts"],
        json!([
            { "id": "low", "name": "Low" },
            { "id": "high", "name": "High" },
            { "id": "default", "name": "Default" }
        ])
    );
    let none = ask_lever(&mut peer, json!({ "op": "efforts", "model": "stub/stub-2" }));
    assert_eq!(none["efforts"], json!([]));
    assert_eq!(stub_config_set(&stub_log, "model"), ["other/stub-3", "stub/stub-2"]);

    ask_lever(&mut peer, json!({ "op": "models" }));
    let unknown = ask_lever(&mut peer, json!({ "op": "efforts", "model": "stub/none" }));
    assert_eq!(unknown["code"], "invalid-model", "{unknown}");
    let bad = ask_lever(&mut peer, json!({ "op": "efforts" }));
    assert_eq!(bad["code"], "invalid-request", "{bad}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_thread_keeps_its_effort_and_each_turn_runs_at_it() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({}));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": null, "text": "hello", "cwd": "/tmp", "effort": "high" }),
    )
    .unwrap();
    let sent = read_until(&mut peer, |f| f.get("reply").is_some());
    let thread = sent["thread"].as_str().unwrap().to_string();
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(text_of(&events), "stub/stub-1 at high");
    assert_eq!(stub_config_set(&stub_log, "effort"), ["high"]);
    let record = resume(&mut peer, &thread);
    assert_eq!(
        (&record["model"], &record["effort"]),
        (&json!("stub/stub-1"), &json!("high"))
    );
    let listed = ask_lever(&mut peer, json!({ "op": "list" }));
    assert_eq!(listed["threads"][0]["effort"], "high");

    let (_, turn) = send(&mut peer, Some(&thread), "again");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "stub/stub-1 at high");
    assert_eq!(stub_config_set(&stub_log, "effort"), ["high"]);

    let set = ask_lever(
        &mut peer,
        json!({ "op": "set-effort", "thread": thread, "effort": "low" }),
    );
    assert_eq!(set, json!({ "reply": "effort-set", "thread": thread, "effort": "low" }));
    assert_eq!(
        read_frame(&mut peer).unwrap(),
        json!({ "event": "thread-updated", "thread": thread, "effort": "low" })
    );
    let refused = ask_lever(
        &mut peer,
        json!({ "op": "set-effort", "thread": thread, "effort": "max" }),
    );
    assert_eq!(refused["code"], "invalid-effort", "{refused}");
    let refused = ask_lever(
        &mut peer,
        json!({ "op": "send", "thread": thread, "text": "no", "effort": "max" }),
    );
    assert_eq!(refused["code"], "invalid-effort", "{refused}");
    let (_, turn) = send(&mut peer, Some(&thread), "lower");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "stub/stub-1 at low");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    assert_eq!(resume(&mut peer, &thread)["effort"], "low");
    let (_, turn) = send(&mut peer, Some(&thread), "after a restart");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "stub/stub-1 at low");
    assert_eq!(stub_config_set(&stub_log, "effort"), ["high", "low", "low"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_effort_is_one_models_and_a_thread_given_another_model_takes_what_the_harness_has() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({}));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": null, "text": "hello", "cwd": "/tmp", "effort": "high" }),
    )
    .unwrap();
    let thread = read_until(&mut peer, |f| f.get("reply").is_some())["thread"]
        .as_str()
        .unwrap()
        .to_string();
    turn_events(&mut peer, &thread, 1);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread, "text": "on three", "model": "other/stub-3" }),
    )
    .unwrap();
    let mut told = Vec::new();
    let events = loop {
        let frame = read_frame(&mut peer).unwrap();
        if frame["event"] == "thread-updated" {
            told.push(frame);
        } else if frame["event"] == "done" {
            break told;
        } else if frame["event"] == "text" {
            assert_eq!(frame["text"], "other/stub-3 at default");
        }
    };
    assert_eq!(
        events,
        [
            json!({ "event": "thread-updated", "thread": thread, "model": "other/stub-3" }),
            json!({ "event": "thread-updated", "thread": thread, "effort": "default" }),
        ]
    );
    assert_eq!(stub_config_set(&stub_log, "effort"), ["high"]);

    let set = ask_lever(
        &mut peer,
        json!({ "op": "set-model", "thread": thread, "model": "stub/stub-2" }),
    );
    assert_eq!(set["reply"], "model-set", "{set}");
    assert_eq!(
        [read_frame(&mut peer).unwrap(), read_frame(&mut peer).unwrap()],
        [
            json!({ "event": "thread-updated", "thread": thread, "model": "stub/stub-2" }),
            json!({ "event": "thread-updated", "thread": thread, "effort": null }),
        ]
    );
    let record = resume(&mut peer, &thread);
    assert_eq!(record["model"], "stub/stub-2");
    assert!(record.get("effort").is_none(), "{record}");
    let news = |log: &Path| {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .matches("\"session/new\"")
            .count()
    };
    let before = news(&stub_log);
    let none = ask_lever(
        &mut peer,
        json!({ "op": "efforts", "model": "stub/stub-2", "cwd": "/tmp" }),
    );
    assert_eq!(none["efforts"], json!([]));
    assert_eq!(news(&stub_log), before);
    let home = ask_lever(&mut peer, json!({ "op": "efforts", "model": "stub/stub-2" }));
    assert_eq!(home["efforts"], json!([]));
    assert_eq!(news(&stub_log), before + 1);
    let (_, turn) = send(&mut peer, Some(&thread), "on two");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "stub/stub-2 at none");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_thread_with_no_session_given_another_model_has_no_effort_until_its_next_turn() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({}));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": null, "text": "hello", "cwd": "/tmp", "effort": "high" }),
    )
    .unwrap();
    let thread = read_until(&mut peer, |f| f.get("reply").is_some())["thread"]
        .as_str()
        .unwrap()
        .to_string();
    turn_events(&mut peer, &thread, 1);
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    resume(&mut peer, &thread);
    let set = ask_lever(
        &mut peer,
        json!({ "op": "set-model", "thread": thread, "model": "other/stub-3" }),
    );
    assert_eq!(set["reply"], "model-set", "{set}");
    assert_eq!(
        [read_frame(&mut peer).unwrap(), read_frame(&mut peer).unwrap()],
        [
            json!({ "event": "thread-updated", "thread": thread, "model": "other/stub-3" }),
            json!({ "event": "thread-updated", "thread": thread, "effort": null }),
        ]
    );
    let (_, turn) = send(&mut peer, Some(&thread), "on three");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&events), "other/stub-3 at default");
    assert_eq!(resume(&mut peer, &thread)["effort"], "default");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_whose_effort_the_harness_refuses_fails_and_the_thread_goes_back_to_the_sessions() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({ "refuse_effort": "high" }));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": null, "text": "hello", "cwd": "/tmp", "effort": "high" }),
    )
    .unwrap();
    let thread = read_until(&mut peer, |f| f.get("reply").is_some())["thread"]
        .as_str()
        .unwrap()
        .to_string();
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    assert!(stub_prompts(&stub_log).is_empty(), "the prompt was sent");
    assert_eq!(resume(&mut peer, &thread)["effort"], "default");

    let (_, turn) = send(&mut peer, Some(&thread), "again");
    assert_eq!(
        text_of(&turn_events(&mut peer, &thread, turn)),
        "stub/stub-1 at default"
    );
    assert_eq!(stub_config_set(&stub_log, "effort"), ["high"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_turn_stopped_while_its_effort_is_set_holds_the_thread_until_the_harness_answers() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({ "set_config_delay_ms": 600 }));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    let (thread, _) = send(&mut peer, None, "hello");
    read_until(&mut peer, |f| f["event"] == "done");

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": thread, "text": "harder", "effort": "high" }),
    )
    .unwrap();
    wait_until("Lever asks for the effort", || {
        stub_config_set(&stub_log, "effort") == ["high"]
    });
    ask_lever(&mut peer, json!({ "op": "stop", "thread": thread }));
    read_until(&mut peer, |f| f["event"] == "stopped");
    assert_eq!(stub_prompts(&stub_log).len(), 1, "the stopped turn's prompt was sent");

    let busy = ask_lever(&mut peer, json!({ "op": "send", "thread": thread, "text": "now" }));
    assert_eq!(busy["code"], "working", "{busy}");
    let busy = ask_lever(
        &mut peer,
        json!({ "op": "set-effort", "thread": thread, "effort": "low" }),
    );
    assert_eq!(busy["code"], "working", "{busy}");

    wait_until("the thread is free", || {
        ask_lever(
            &mut peer,
            json!({ "op": "set-effort", "thread": thread, "effort": "high" }),
        )["reply"]
            == "effort-set"
    });
    let (_, turn) = send(&mut peer, Some(&thread), "now");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "stub/stub-1 at high");
    assert_eq!(stub_config_set(&stub_log, "effort"), ["high"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn the_harness_s_commands_are_kept_for_each_thread_and_a_command_is_sent_as_a_message() {
    let dir = TempDir::new();
    let commands = json!([
        { "name": "review", "description": "review changes", "hint": "commit, branch, or pr" },
        { "name": "compact", "description": "Compact the session" }
    ]);
    let script = write_script(
        &dir.0,
        &json!({
            "commands": commands,
            "turns": [{ "steps": [{ "kind": "text", "text": "Reviewed." }] }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    assert_eq!(
        ask_lever(&mut peer, json!({ "op": "status" }))["harness_started"],
        false
    );

    ask_lever(&mut peer, json!({ "op": "watch" }));
    let unknown = ask_lever(&mut peer, json!({ "op": "commands" }));
    assert_eq!(
        unknown,
        json!({ "reply": "commands", "instance": "opencode", "known": false, "commands": [] })
    );
    let told = read_until(&mut peer, |f| f["event"] == "commands");
    assert_eq!(
        told,
        json!({ "event": "commands", "instance": "opencode", "commands": commands })
    );
    let known = ask_lever(&mut peer, json!({ "op": "commands" }));
    assert_eq!(
        known,
        json!({ "reply": "commands", "instance": "opencode", "known": true, "commands": commands })
    );

    let (thread, turn) = send(&mut peer, None, "/review the last commit");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&events), "Reviewed.");
    assert_eq!(stub_prompts(&stub_log), ["/review the last commit"]);
    let of_thread = ask_lever(&mut peer, json!({ "op": "commands", "thread": thread }));
    assert_eq!(
        of_thread,
        json!({ "reply": "commands", "instance": "opencode", "known": true, "thread": thread, "commands": commands })
    );
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["message"], "/review the last commit");

    let missing = ask_lever(&mut peer, json!({ "op": "commands", "thread": "t-none" }));
    assert_eq!(missing["code"], "no-thread", "{missing}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_threads_commands_come_as_an_event_to_who_watches_it() {
    let dir = TempDir::new();
    let commands = json!([{ "name": "review", "description": "review changes" }]);
    let script = write_script(
        &dir.0,
        &json!({
            "commands": commands,
            "turns": [{ "steps": [{ "kind": "pause_ms", "ms": 50 }, { "kind": "text", "text": "Hello." }] }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "hello");
    let told = read_until(&mut peer, |f| f["event"] == "commands");
    assert_eq!(
        told,
        json!({ "event": "commands", "instance": "opencode", "thread": thread, "commands": commands })
    );
    let events = turn_events(&mut peer, &thread, turn);
    assert!(events.iter().all(|e| e["event"] != "note"), "{events:?}");
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"][0]["notes"], json!([]));

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_record_says_when_each_turn_began_and_ended() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({ "turns": [
            { "steps": [{ "kind": "text", "text": "Hello." }] },
            { "steps": [{ "kind": "text", "text": "Wait" }], "stall": true }
        ]}),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let before = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let (thread, turn) = send(&mut peer, None, "hello");
    turn_events(&mut peer, &thread, turn);
    send(&mut peer, Some(&thread), "wait");
    read_until(&mut peer, |f| f["event"] == "text");
    let record = resume(&mut peer, &thread);
    let (first, second) = (&record["turns"][0], &record["turns"][1]);
    let began = first["started"].as_u64().unwrap();
    assert!(began >= before && began <= before + 60, "{first}");
    assert!(first["ended"].as_u64().unwrap() >= began, "{first}");
    assert!(second["started"].as_u64().unwrap() >= began, "{second}");
    assert!(second.get("ended").is_none(), "a working turn has not ended: {second}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_effort_answered_with_the_one_before_is_taken_and_the_update_after_says_so() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({ "effort_answer_lags": true }));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);

    write_frame(
        &mut peer,
        &json!({ "op": "send", "thread": null, "text": "hello", "cwd": "/tmp", "model": "other/stub-3", "effort": "low" }),
    )
    .unwrap();
    let thread = read_until(&mut peer, |f| f.get("reply").is_some())["thread"]
        .as_str()
        .unwrap()
        .to_string();
    let events = turn_events(&mut peer, &thread, 1);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(text_of(&events), "other/stub-3 at low");
    assert_eq!(
        stub_config_set(&stub_log, "effort"),
        ["low"],
        "the effort is asked for once"
    );
    let record = resume(&mut peer, &thread);
    assert_eq!(
        (&record["model"], &record["effort"]),
        (&json!("other/stub-3"), &json!("low"))
    );

    let (_, turn) = send(&mut peer, Some(&thread), "again");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "other/stub-3 at low");
    assert_eq!(stub_config_set(&stub_log, "effort"), ["low"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_catalog_update_between_set_effort_and_send_keeps_the_picked_effort() {
    let dir = TempDir::new();
    let script = effort_script(&dir.0, json!({ "emit_catalog_update_on_new_session": true }));
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);

    let (thread, turn) = send(&mut peer, None, "first");
    assert_eq!(
        text_of(&turn_events(&mut peer, &thread, turn)),
        "stub/stub-1 at default"
    );

    write_frame(
        &mut peer,
        &json!({ "op": "set-effort", "thread": thread, "effort": "high" }),
    )
    .unwrap();
    let reply = read_until(&mut peer, |f| f.get("reply").is_some());
    assert_eq!(reply["reply"], "effort-set", "{reply}");
    assert_eq!(reply["effort"], "high", "{reply}");

    write_frame(&mut peer, &json!({ "op": "efforts", "model": "other/stub-3" })).unwrap();
    let efforts_reply = read_until(&mut peer, |f| f.get("reply").is_some());
    assert_eq!(efforts_reply["reply"], "efforts", "{efforts_reply}");

    let record = resume(&mut peer, &thread);
    assert_eq!(record["effort"], "high", "{record}");
    let (_, turn2) = send(&mut peer, Some(&thread), "second");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn2)), "stub/stub-1 at high");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn commands_refuses_with_no_harness_and_does_not_reprobe_when_harness_names_none() {
    let dir_none = TempDir::new();
    let mut lever_none = RunningLever::start(&dir_none.0, my_uid(), my_uid());
    let mut peer_none = handshake(&lever_none.person);
    write_frame(&mut peer_none, &json!({ "op": "commands" })).unwrap();
    let reply = read_frame(&mut peer_none).unwrap();
    assert_eq!(reply["reply"], "error", "{reply}");
    assert_eq!(reply["code"], "no-harness", "{reply}");
    lever_none.signal(libc::SIGTERM);
    assert_eq!(lever_none.wait().code(), Some(0));

    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{ "steps": [{ "kind": "text", "text": "ok" }] }]
        }),
    );
    let stub_log = dir.0.join("stub.log");
    let stub = Stub::opencode(&script).log(&stub_log);
    let mut lever = stub.start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);

    ask_lever(&mut peer, json!({"op":"watch"}));
    let first = ask_lever(&mut peer, json!({"op":"commands"}));
    assert_eq!(first["reply"], "commands", "{first}");
    assert_eq!(first["known"], false, "{first}");
    let empty = read_until(&mut peer, |event| event["event"] == "commands");
    assert_eq!(empty["commands"], json!([]), "{empty}");
    let models = ask_lever(&mut peer, json!({"op":"models"}));
    assert_eq!(models["reply"], "models", "{models}");

    for _ in 0..5 {
        let polled = ask_lever(&mut peer, json!({"op":"commands"}));
        assert_eq!(polled["reply"], "commands", "{polled}");
        assert_eq!(polled["known"], true, "{polled}");
    }
    let log = std::fs::read_to_string(&stub_log).unwrap();
    let new_sessions = log
        .lines()
        .filter(|line| line.contains("\"method\":\"session/new\""))
        .count();
    assert_eq!(new_sessions, 1, "expected exactly one probe session, log:\n{log}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn restart_during_writes_preserves_every_thread_and_loads_sessions_without_replaying_work() {
    for kill_lever in [false, true] {
        let dir = TempDir::new();
        let uid = my_uid();
        let chunk = "recorded ".repeat(64);
        let steps: Vec<_> = (0..1000)
            .flat_map(|_| [json!({"kind":"text","text":chunk}), json!({"kind":"pause_ms","ms":2})])
            .collect();
        let script = write_script(
            &dir.0,
            &json!({
                "modes": true,
                "turns": [
                    {"match":"write continuously", "steps":steps},
                    {"match":"wait for permission", "steps":[
                        {"kind":"ask","id":"waiting","title":"echo allowed","raw_input":{"command":"echo allowed"}},
                        {"kind":"text","text":"Should never run"}
                    ]},
                    {"match":"finish", "steps":[{"kind":"text","text":"Kept answer"}]}
                ]
            }),
        );
        let rpc_log = dir.0.join("rpc.jsonl");
        let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, Some(&rpc_log), None);
        let mut peer = handshake(&lever.person);
        let (finished, _) = send(&mut peer, None, "finish earlier work");
        read_until(&mut peer, |f| f["event"] == "done");
        let earlier = resume(&mut peer, &finished);
        assert_eq!(
            ask_lever(&mut peer, json!({"op":"archive", "thread":finished}))["reply"],
            "archived"
        );
        let (waiting, _) = send(&mut peer, None, "wait for permission");
        let request = read_until(&mut peer, |f| f["event"] == "request");
        let (writing, _) = send(&mut peer, None, "write continuously");
        read_until(&mut peer, |f| f["event"] == "text" && f["thread"] == writing);
        let children = std::fs::read_to_string(format!("/proc/{}/task/{}/children", lever.pid(), lever.pid())).unwrap();
        let children: Vec<u32> = children.split_whitespace().map(|p| p.parse().unwrap()).collect();
        assert_eq!(
            children.len(),
            2,
            "each active thread has its own harness (archived thread's harness ended): {children:?}"
        );
        let original_sessions: Vec<Value> = std::fs::read_to_string(&rpc_log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|rpc| rpc["method"] == "session/prompt")
            .map(|rpc| rpc["params"]["sessionId"].clone())
            .collect();
        assert_eq!(original_sessions.len(), 3);

        if kill_lever {
            lever.kill_and_wait();
        } else {
            // SAFETY: each harness is a direct child of this test's Lever.
            for &harness_pid in &children {
                assert_eq!(unsafe { libc::kill(harness_pid as libc::pid_t, libc::SIGKILL) }, 0);
            }
            let mut interrupted = std::collections::BTreeSet::new();
            while interrupted.len() < 2 {
                let frame = read_until(&mut peer, |f| f["event"] == "interrupted");
                interrupted.insert(frame["thread"].as_str().unwrap().to_string());
            }
            assert!(interrupted.contains(&waiting) && interrupted.contains(&writing));
        }
        for &harness_pid in &children {
            wait_until("the old harness to die", || !alive(harness_pid));
        }
        if kill_lever {
            lever = RunningLever::start_with_stub(&dir.0, uid, &script, Some(&rpc_log), None);
        }
        let mut peer = handshake(&lever.person);
        assert_eq!(ask_lever(&mut peer, json!({"op":"status"}))["harness_started"], false);
        assert_eq!(resume(&mut peer, &finished)["turns"], earlier["turns"]);
        let record = resume(&mut peer, &waiting);
        assert_eq!(record["turns"].as_array().unwrap().len(), 1);
        assert_eq!(record["turns"][0]["state"], "interrupted");
        assert_eq!(record["turns"][0]["requests"][0]["state"], "withdrawn");
        assert_eq!(record["turns"][0]["answer"], "");
        let rejected = ask_lever(
            &mut peer,
            json!({"op":"answer","thread":waiting,"request":request["request"],"answer":"once"}),
        );
        assert_eq!(rejected["code"], "no-request");
        let record = resume(&mut peer, &writing);
        assert_eq!(record["turns"].as_array().unwrap().len(), 1);
        assert_eq!(record["turns"][0]["state"], "interrupted");
        assert!(record["turns"][0]["answer"].as_str().unwrap().starts_with(&chunk));
        let list = ask_lever(&mut peer, json!({"op":"list", "archived":true}));
        assert_eq!(list["threads"].as_array().unwrap().len(), 3);
        assert!(
            list["threads"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["working"] == false && t["waiting"] == false)
        );
        assert_eq!(
            ask_lever(&mut peer, json!({"op":"status"}))["harness_started"],
            false,
            "reading recovered threads must not restart or repeat their work"
        );

        for thread in [&waiting, &writing] {
            assert_eq!(
                send(&mut peer, Some(thread), "finish after restart"),
                (thread.clone(), 2)
            );
            read_until(&mut peer, |f| f["event"] == "done" && f["thread"] == *thread);
            let record = resume(&mut peer, thread);
            assert_eq!(record["turns"].as_array().unwrap().len(), 2);
            assert_eq!(record["turns"][1]["answer"], "Kept answer");
            assert_eq!(record["turns"][1]["notes"], json!([]), "no fresh-session fallback");
        }
        let loaded: Vec<Value> = std::fs::read_to_string(&rpc_log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|rpc| rpc["method"] == "session/load")
            .map(|rpc| rpc["params"]["sessionId"].clone())
            .collect();
        assert_eq!(
            loaded,
            original_sessions[1..],
            "each next message loads its original session"
        );
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn models_refresh_broadcasts_catalog_live_and_persists_signed_in_choice() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");

    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "no_models_when_free_disabled": true,
            "models": [{ "id": "stub/stub-1", "name": "Stub One" }],
            "default_model": "stub/stub-1",
            "modes": true,
            "turns": []
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut surface = handshake(&lever.surface);
    write_frame(&mut surface, &json!({ "op": "status" })).unwrap();
    let status = read_frame(&mut surface).unwrap();
    assert_eq!(status["harness_started"], false);
    assert_eq!(status["free_hosted_models"], false);
    assert_eq!(status["models_chosen"], false);

    write_frame(&mut surface, &json!({ "op": "watch" })).unwrap();
    assert_eq!(read_frame(&mut surface).unwrap()["reply"], "activity");

    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "models": [{ "id": "acme/small", "name": "Small" }],
            "default_model": "acme/small",
            "modes": true,
            "turns": []
        }))
        .unwrap(),
    )
    .unwrap();

    let mut person = handshake(&lever.person);
    write_frame(&mut person, &json!({ "op": "models", "refresh": true })).unwrap();
    let reply1 = read_frame(&mut person).unwrap();
    assert_eq!(reply1["reply"], "models");
    assert_eq!(reply1["models"].as_array().unwrap().len(), 1);

    let event1 = read_until(&mut surface, |v| v["event"] == "models");
    assert_eq!(event1["models"][0]["id"], "acme/small");
    assert_eq!(event1["free_hosted_models"], false);

    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "models": [
                { "id": "acme/small", "name": "Small" },
                { "id": "other/large", "name": "Large" }
            ],
            "default_model": "acme/small",
            "modes": true,
            "turns": []
        }))
        .unwrap(),
    )
    .unwrap();
    write_frame(&mut person, &json!({ "op": "models", "refresh": true })).unwrap();
    let reply2 = read_frame(&mut person).unwrap();
    assert_eq!(reply2["models"].as_array().unwrap().len(), 2);

    let event2 = read_until(&mut surface, |v| v["event"] == "models");
    let ids: Vec<&str> = event2["models"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["acme/small", "other/large"]);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));

    let mut restarted = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut surface2 = handshake(&restarted.surface);
    write_frame(&mut surface2, &json!({ "op": "status" })).unwrap();
    let status2 = read_frame(&mut surface2).unwrap();
    assert_eq!(status2["harness_started"], false);
    assert_eq!(status2["free_hosted_models"], false);
    assert_eq!(status2["models_chosen"], true);

    restarted.signal(libc::SIGTERM);
    assert_eq!(restarted.wait().code(), Some(0));
}

#[test]
fn a_run_of_empty_shell_calls_fails_only_that_prompt_and_leaves_the_next_command_intact() {
    let dir = TempDir::new();
    let pending = |i: usize| {
        json!({"kind":"unknown","update":{
            "sessionUpdate":"tool_call","toolCallId":format!("shell-{i}"),
            "name":"shell","title":"shell","kind":"execute","status":"pending","rawInput":{}
        }})
    };
    let mut replay = (0..72)
        .map(|i| {
            let mut event = pending(i);
            let start = &mut event["update"];
            start["rawInput"] = json!({"cwd":"/work"});
            start["locations"] = json!([{"path":"/work"}]);
            event
        })
        .collect::<Vec<_>>();
    replay.extend((0..72).map(|i| {
        json!({"kind":"unknown","update":{
            "sessionUpdate":"tool_call_update","toolCallId":format!("shell-{i}"),
            "title":"shell","kind":"execute","status":"failed",
            "locations":[{"path":"/work"}],"rawInput":{"cwd":"/work"},
            "content":[{"type":"content","content":{"type":"text","text":"Tool execution interrupted"}}],
            "rawOutput":{"metadata":{},"error":"Tool execution interrupted"}
        }})
    }));
    replay.push(json!({"kind":"unknown","update":{
        "sessionUpdate":"tool_call_update","toolCallId":"shell-0","status":"completed",
        "title":"printf HARBOR","rawInput":{"cwd":"/work","command":"printf HARBOR"},"rawOutput":"HARBOR"
    }}));
    let mut next = vec![pending(100); 80];
    next.extend((101..140).map(pending));
    next.push(json!({"kind":"unknown","update":{
        "sessionUpdate":"tool_call_update","toolCallId":"shell-100","status":"completed",
        "title":"printf lighthouse","rawOutput":"lighthouse"
    }}));
    next.extend((140..180).map(pending));
    next.push(json!({"kind":"text","text":"Finished."}));
    let script = write_script(
        &dir.0,
        &json!({
            "agent_info":{"name":"opencode","version":"1"},
            "turns":[
                {"steps":(0..96).map(pending).collect::<Vec<_>>(),"stall":true,"cancel_with_error":true,
                    "ask_on_cancel":{"id":"shell-1","request_without_call":true,"title":"Late command",
                        "raw_input":{"command":"printf LATE"},"withdraw_after_ms":500,
                        "options":[{"kind":"allow_once","name":"Allow once","optionId":"once"}]}},
                {"steps":replay,"ignore_cancel":true,"stop_reason":"cancelled"},
                {"steps":next}
            ]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Report the output");
    let mut starts = std::collections::HashSet::new();
    let failed = read_until(&mut peer, |event| {
        if event["event"] == "act" && event["state"] == "pending" {
            starts.insert(event["act"].as_str().unwrap().to_owned());
            assert!(starts.len() <= 64, "unbounded empty shell calls");
        }
        assert_ne!(event["event"], "request");
        event["event"] == "failed"
    });
    assert_eq!(failed["thread"], thread);
    assert_eq!(failed["turn"], turn);
    assert_eq!(starts.len(), 64);
    assert!(failed["message"].as_str().unwrap().contains("empty shell calls"));

    let (_, turn) = send(&mut peer, Some(&thread), "Use the working directory");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "failed");
    assert_eq!(events.iter().filter(|e| e["event"] == "act").count(), 65);
    let (_, turn) = send(&mut peer, Some(&thread), "Try with a different command");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "done");
    assert_eq!(text_of(&events), "Finished.");
    let saved = resume(&mut peer, &thread);
    let turns = saved["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0]["acts"].as_array().unwrap().len(), 64);
    let interrupted = turns[1]["acts"].as_array().unwrap();
    assert_eq!(interrupted.len(), 64);
    assert_eq!(interrupted[0]["title"], "printf HARBOR");
    assert_eq!(interrupted[0]["detail"], "HARBOR");
    assert_eq!(interrupted[0]["state"], "done");
    let acts = turns[2]["acts"].as_array().unwrap();
    assert_eq!(acts.len(), 80);
    assert_eq!(acts[0]["state"], "done");
    assert_eq!(acts[0]["title"], "printf lighthouse");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn usage_limit_reset_opencode_delays_belong_only_to_a_named_account_limit() {
    for (name, delay, cause, timed) in [
        ("provider.go-limit", Some(120_000), "usage-limit", true),
        ("provider.free-limit", None, "usage-limit", false),
        ("provider.rate-limit", Some(120_000), "rate-limited", false),
    ] {
        let dir = TempDir::new();
        let script = write_script(
            &dir.0,
            &json!({"turns":[{"error":{
                "code":-32603,"message":"Try later.",
                "data":{"service":"session","errorName":name,"status":429,"retryAfterMs":delay}
            }}]}),
        );
        let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
        let mut peer = handshake(&lever.person);
        let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let start = now();
        let (thread, turn) = send(&mut peer, None, "Find the backup");
        let failed = turn_events(&mut peer, &thread, turn).pop().unwrap();
        let failure = &failed["failure"];
        assert_eq!(failure["cause"], cause, "{failed}");
        if timed {
            let at = failure["resets_at"].as_u64().unwrap();
            assert!((start + 120..=now() + 121).contains(&at), "{failed}");
        } else {
            assert!(failure["resets_at"].is_null(), "{failed}");
        }
        assert_eq!(resume(&mut peer, &thread)["turns"][0]["failure"], *failure);
        lever.signal(libc::SIGTERM);
        assert_eq!(lever.wait().code(), Some(0));
    }
}

#[test]
fn unreachable_model_transport_retry_loop_fails_the_turn_with_reason() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = write_script(
        &dir.0,
        &json!({
            "turns": [{
                "steps": [
                    {
                        "kind": "unknown",
                        "update": {
                            "sessionUpdate": "session_info_update",
                            "_meta": {
                                "opencode/retry": {
                                    "attempt": 2,
                                    "error": {
                                        "type": "provider.transport",
                                        "message": "ECONNREFUSED: Unable to connect."
                                    }
                                }
                            }
                        }
                    },
                    {
                        "kind": "unknown",
                        "update": {
                            "sessionUpdate": "session_info_update",
                            "_meta": {
                                "opencode/retry": {
                                    "attempt": 3,
                                    "error": {
                                        "type": "provider.transport",
                                        "message": "ECONNREFUSED: Unable to connect."
                                    }
                                }
                            }
                        }
                    }
                ],
                "stall": true
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "hello unreachable");
    let failed = read_until(&mut peer, |v| v["event"] == "failed");
    assert_eq!(failed["thread"], thread);
    assert_eq!(failed["turn"], turn);
    assert!(
        failed["message"]
            .as_str()
            .unwrap_or("")
            .contains("ECONNREFUSED: Unable to connect."),
        "{failed}"
    );
    assert_eq!(failed["failure"]["cause"], "unreachable", "{failed}");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn models_refresh_while_busy_defers_harness_restart_until_turn_finishes() {
    let dir = TempDir::new();
    let uid = my_uid();
    let script = dir.0.join("script.json");

    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "models": [{ "id": "acme/small", "name": "Small" }],
            "default_model": "acme/small",
            "modes": true,
            "turns": [{
                "steps": [{ "kind": "text", "text": "working..." }],
                "stall": true
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let mut lever = RunningLever::start_with_stub(&dir.0, uid, &script, None, None);
    let mut surface = handshake(&lever.surface);
    write_frame(&mut surface, &json!({ "op": "watch" })).unwrap();
    assert_eq!(read_frame(&mut surface).unwrap()["reply"], "activity");

    let mut person = handshake(&lever.person);
    let (thread, _) = send(&mut person, None, "keep busy");
    read_until(&mut person, |v| v["event"] == "text");

    std::fs::write(
        &script,
        serde_json::to_string(&json!({
            "models": [
                { "id": "acme/small", "name": "Small" },
                { "id": "other/new", "name": "New" }
            ],
            "default_model": "acme/small",
            "modes": true,
            "turns": []
        }))
        .unwrap(),
    )
    .unwrap();
    write_frame(&mut person, &json!({ "op": "models", "refresh": true })).unwrap();
    let busy_reply = read_frame(&mut person).unwrap();
    assert_eq!(busy_reply["reply"], "models");

    write_frame(&mut person, &json!({ "op": "stop", "thread": thread })).unwrap();
    read_until(&mut person, |v| v["event"] == "stopped");

    let refreshed = read_until(&mut surface, |v| {
        v["event"] == "models"
            && v["models"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|m| m["id"] == "other/new"))
    });
    assert_eq!(refreshed["models"].as_array().unwrap().len(), 2);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn an_acp_picture_lever_cannot_read_leaves_the_row_and_the_turn_alone() {
    let dir = TempDir::new();
    let place = json!([{"path":"/tmp/gone.png"}]);
    let script = write_script(
        &dir.0,
        &json!({"agent_info":{"name":"opencode","version":"1"},"turns":[{"steps":[
            {"kind":"unknown","update":{"sessionUpdate":"tool_call","toolCallId":"r","name":"read","title":"read",
                "kind":"read","status":"pending","locations":[],"rawInput":{}}},
            {"kind":"unknown","update":{"sessionUpdate":"tool_call_update","toolCallId":"r","status":"in_progress",
                "kind":"read","title":"read","locations":place,"rawInput":{"path":"/tmp/gone.png"}}},
            {"kind":"unknown","update":{"sessionUpdate":"tool_call_update","toolCallId":"r","status":"completed",
                "locations":place,"rawOutput":{"metadata":{"truncated":false}},"content":[
                    {"type":"content","content":{"type":"text","text":"Image read successfully"}},
                    {"type":"content","content":{"type":"image","mimeType":"image/png","data":"UNREADABLE-PICTURE"}}]}},
            {"kind":"text","text":"Seen."}
        ]}]}),
    );
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(text_of(&events), "Seen.");
    let record = resume(&mut peer, &thread);
    let act = &record["turns"][0]["acts"][0];
    assert_eq!(
        [&act["kind"], &act["title"], &act["state"], &act["detail"]],
        [
            &json!("read"),
            &json!("read"),
            &json!("done"),
            &json!("Image read successfully")
        ],
        "{record}"
    );
    assert!(!json!([events, record]).to_string().contains("UNREADABLE-PICTURE"));
}

#[test]
fn an_acp_picture_reaches_the_drawer() {
    let dir = TempDir::new();
    let (png, data) = common::plain_png(320, 200, [40, 90, 160]);
    let file = dir.0.join("shot.png");
    std::fs::write(&file, png).unwrap();
    let place = json!([{"path":file}]);
    let script = write_script(
        &dir.0,
        &json!({"agent_info":{"name":"opencode","version":"1"},"turns":[{"steps":[
            {"kind":"unknown","update":{"sessionUpdate":"tool_call","toolCallId":"r","name":"read","title":"read",
                "kind":"read","status":"pending","locations":[],"rawInput":{}}},
            {"kind":"unknown","update":{"sessionUpdate":"tool_call_update","toolCallId":"r","status":"in_progress",
                "kind":"read","title":"read","locations":place,"rawInput":{"path":file}}},
            {"kind":"unknown","update":{"sessionUpdate":"tool_call_update","toolCallId":"r","status":"completed",
                "locations":place,"content":[
                    {"type":"content","content":{"type":"text","text":"Image read successfully"}},
                    {"type":"content","content":{"type":"image","mimeType":"image/png","data":data}}]}},
            {"kind":"text","text":"Seen."}
        ]}]}),
    );
    let lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "Look");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn)), "Seen.");
    common::assert_pictures(&lever, &thread, &[(Some("shot.png"), 320, 200)]);
}

#[test]
fn command_lookup_unsuccessful_or_silent_probes_always_notify_the_drawer() {
    for fails in [false, true] {
        let dir = TempDir::new();
        let mut script = json!({"emit_available_commands":false});
        if fails {
            script["new_session_error"] = json!({"code":-32603,"message":"No catalog available"});
        }
        let script = write_script(&dir.0, &script);
        let lever = Stub::opencode(&script).start(&dir.0, my_uid());
        let mut peer = handshake(&lever.person);
        ask_lever(&mut peer, json!({"op":"watch"}));
        let first = ask_lever(&mut peer, json!({"op":"commands"}));
        assert_eq!(first["known"], false, "{first}");
        let empty = read_until(&mut peer, |event| event["event"] == "commands");
        assert_eq!(empty, json!({"event":"commands","instance":"opencode","commands":[]}));
        let second = ask_lever(&mut peer, json!({"op":"commands"}));
        assert_eq!(second["known"], !fails, "{second}");
    }
}

#[test]
fn command_lookup_a_stalled_probe_releases_waiters_and_still_accepts_a_late_report() {
    let dir = TempDir::new();
    let release = dir.0.join("release");
    let script = write_script(
        &dir.0,
        &json!({
            "new_session_waits_for": release,
            "commands":[{"name":"review","description":"Review changes"}]
        }),
    );
    let lever = Stub::opencode(&script).start(&dir.0, my_uid());
    let mut peer = handshake(&lever.person);
    ask_lever(&mut peer, json!({"op":"watch"}));
    let first = ask_lever(&mut peer, json!({"op":"commands"}));
    assert_eq!(first["known"], false, "{first}");
    let empty = read_until(&mut peer, |event| event["event"] == "commands");
    assert_eq!(empty["commands"], json!([]), "{empty}");
    std::fs::write(release, "").unwrap();
    let offered = read_until(&mut peer, |event| event["event"] == "commands");
    assert_eq!(offered["commands"][0]["name"], "review", "{offered}");
    let current = ask_lever(&mut peer, json!({"op":"commands"}));
    assert_eq!(current["known"], true, "{current}");
    assert_eq!(current["commands"], offered["commands"]);
}

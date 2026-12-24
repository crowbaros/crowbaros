//! Steering and queued-message FIFO drain, unqueue, stop, and interrupt.

use crate::common;

use common::*;
use serde_json::{Value, json};
use std::os::unix::net::UnixStream;
use std::time::Duration;

#[test]
fn a_message_sent_while_a_turn_works_is_steered_into_it_where_the_harness_can() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(
        &dir.0,
        &json!({
            "steering": true,
            "turns": [{
                "match": "long task",
                "steps": [
                    { "kind": "text", "text": "Looking. " },
                    { "kind": "await_steer", "text": "Took: {steer}" }
                ]
            }]
        }),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);
    let mut other = handshake(&lever.person);

    write_frame(&mut other, &json!({ "op": "models" })).unwrap();
    let models = read_until(&mut other, |f| f.get("reply").is_some());
    assert_eq!(models["steering"], true, "{models}");

    let (thread, turn) = send(&mut peer, None, "Do the long task");
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "Looking. ");

    let taken = steer(&mut other, &thread, "Also check the docs");

    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(
        events[0],
        json!({
            "event": "queued", "thread": thread, "turn": turn, "queued": taken["queued"],
            "text": "Also check the docs", "state": "steering",
        }),
        "the message shows before the harness takes it"
    );
    let at = events
        .iter()
        .position(|e| e["event"] == "steered")
        .expect("a steered event");
    let created_at = events[at]["created_at"].as_i64().expect("steered event created_at");
    assert!(created_at > 0);
    assert_eq!(
        events[at],
        json!({
            "event": "steered",
            "thread": thread,
            "turn": turn,
            "queued": taken["queued"],
            "text": "Also check the docs",
            "order": 1,
            "created_at": created_at,
        })
    );
    assert_eq!(text_of(&events[at..]), "Took: Also check the docs");
    assert_eq!(events.last().unwrap()["event"], "done");

    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    let kept = &record["turns"][0];
    assert_eq!(kept["answer"], "Looking. Took: Also check the docs");
    assert_eq!(
        kept["steered"],
        json!([{ "text": "Also check the docs", "at": 9, "order": 1, "created_at": created_at }]),
        "{kept}"
    );

    let sent = live_log_entries(&rpc_log);
    assert_eq!(sent.iter().filter(|m| m["method"] == "session/prompt").count(), 1);
    let steer = sent
        .iter()
        .find(|m| m["method"] == "_session/steering")
        .expect("Lever steers through OpenCode's extension");
    let prompt = sent.iter().find(|m| m["method"] == "session/prompt").unwrap();
    assert_eq!(steer["params"]["sessionId"], prompt["params"]["sessionId"]);
    assert_eq!(
        steer["params"]["prompt"],
        json!([{ "type": "text", "text": "Also check the docs" }])
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

/// A stub script whose first turn works a while and ends on its own, and
/// whose later turns answer with what they were sent.
fn queueing_script(extra: Value) -> Value {
    let mut script = json!({
        "turns": [
            { "match": "slow", "steps": [{ "kind": "text", "text": "Working. " }, { "kind": "pause_ms", "ms": 800 }, { "kind": "text", "text": "Done." }] },
            { "match": "stall", "stall": true, "steps": [{ "kind": "text", "text": "Working. " }] },
            { "match": "Change of plan", "steps": [{ "kind": "text", "text": "Changed." }] },
            { "match": "Then this", "steps": [{ "kind": "text", "text": "This too." }] }
        ]
    });
    for (key, value) in extra.as_object().unwrap() {
        script[key] = value.clone();
    }
    script
}

/// Sends a message while the thread works and reads Lever's reply.
fn send_while_working(peer: &mut UnixStream, thread: &str, text: &str) -> Value {
    write_frame(peer, &json!({ "op": "send", "thread": thread, "text": text })).unwrap();
    read_until(peer, |f| f.get("reply").is_some())
}

#[test]
fn a_message_the_harness_does_not_take_into_its_turn_waits_and_goes_as_the_next_turn() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &queueing_script(json!({ "steering": true, "steer_refused": true })),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let mut other = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "slow work");
    read_until(&mut peer, |f| f["event"] == "text");

    let queued = send_while_working(&mut other, &thread, "Change of plan");
    assert_eq!(queued["reply"], "queued", "{queued}");
    assert_eq!(queued["turn"], turn, "{queued}");
    let id = queued["queued"].as_str().unwrap().to_string();
    assert!(id.starts_with("q-"), "{queued}");
    let pick = json!({ "instance": "other", "model": "other/m2", "effort": "high" });
    let saved = ask_lever(&mut other, json!({ "op": "set-last-pick", "last_pick": pick }));
    assert_eq!(saved["last_pick"], pick);

    let events = turn_events(&mut peer, &thread, turn);
    assert!(
        events.iter().any(|e| *e
            == json!({ "event": "queued", "thread": thread, "turn": turn, "queued": id,
                       "text": "Change of plan", "state": "queued" })),
        "{events:?}"
    );
    assert_eq!(events.last().unwrap()["event"], "done");
    let sent = read_until(&mut peer, |f| f["event"] == "queued" && f["state"] == "sent");
    assert_eq!(sent["queued"], id);
    let next = read_until(&mut peer, |f| f["event"] == "message");
    assert_eq!(next["turn"], turn + 1);
    assert_eq!(next["text"], "Change of plan");
    assert!(next.get("origin").is_none());
    let events = turn_events(&mut peer, &thread, turn + 1);
    assert_eq!(text_of(&events), "Changed.");

    let record = resume(&mut peer, &thread);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2, "{record}");
    assert!(
        turns[0].get("queued").is_none(),
        "what went is no longer queued: {record}"
    );
    assert_eq!(turns[1]["message"], "Change of plan");
    assert!(turns.iter().all(|turn| turn.get("origin").is_none()));
    assert_eq!(ask_lever(&mut other, json!({ "op": "status" }))["last_pick"], pick);

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_harness_that_cannot_steer_is_never_asked_to_and_messages_wait_in_order() {
    let dir = TempDir::new();
    let rpc_log = dir.0.join("rpc.jsonl");
    let script = write_script(&dir.0, &queueing_script(json!({})));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, Some(&rpc_log), None);
    let mut peer = handshake(&lever.person);

    write_frame(&mut peer, &json!({ "op": "models" })).unwrap();
    let models = read_until(&mut peer, |f| f.get("reply").is_some());
    assert_eq!(models["steering"], false, "{models}");

    let (thread, turn) = send(&mut peer, None, "slow work");
    read_until(&mut peer, |f| f["event"] == "text");
    let first = send_while_working(&mut peer, &thread, "Never mind this");
    let second = send_while_working(&mut peer, &thread, "Change of plan");
    let third = send_while_working(&mut peer, &thread, "Then this");
    for q in [&first, &second, &third] {
        assert_eq!(q["reply"], "queued", "{q}");
    }

    write_frame(
        &mut peer,
        &json!({ "op": "unqueue", "thread": thread, "queued": first["queued"] }),
    )
    .unwrap();
    assert_eq!(
        read_until(&mut peer, |f| f.get("reply").is_some()),
        json!({ "reply": "ok" })
    );
    let removed = read_until(&mut peer, |f| f["event"] == "queued");
    assert_eq!(
        (&removed["queued"], &removed["state"]),
        (&first["queued"], &json!("removed"))
    );
    write_frame(
        &mut peer,
        &json!({ "op": "unqueue", "thread": thread, "queued": first["queued"] }),
    )
    .unwrap();
    assert_eq!(read_until(&mut peer, |f| f.get("reply").is_some())["code"], "no-queued");

    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 1)), "Changed.");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 2)), "This too.");
    let record = resume(&mut peer, &thread);
    let messages: Vec<&str> = record["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["message"].as_str().unwrap())
        .collect();
    assert_eq!(messages, ["slow work", "Change of plan", "Then this"], "{record}");
    assert!(
        !live_log_entries(&rpc_log)
            .iter()
            .any(|m| m["method"] == "_session/steering"),
        "a harness that does not say it can steer is never asked to"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn stop_drops_what_waits_behind_the_turn_it_stops() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &queueing_script(json!({})));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "stall here");
    read_until(&mut peer, |f| f["event"] == "text");
    let mut drawer = handshake(&lever.surface);
    let initial = ask_lever(&mut drawer, json!({"op":"list","watch":true}));
    assert!(initial["threads"][0].get("queued").is_none());
    let queued = send_while_working(&mut peer, &thread, "Change of plan");
    assert_eq!(queued["reply"], "queued", "{queued}");
    let waiting = read_until(&mut drawer, |f| {
        f["event"] == "thread-changes" && f["threads"][0]["queued"] == true
    });
    assert_eq!(waiting["threads"][0]["thread"], thread);

    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": turn })).unwrap();
    let dropped = read_until(&mut peer, |f| f["event"] == "queued" && f["state"] != "queued");
    assert_eq!(dropped["state"], "dropped", "{dropped}");
    read_until(&mut peer, |f| f["event"] == "stopped");

    let stopped = read_until(&mut drawer, |f| {
        f["event"] == "thread-changes" && f["threads"][0]["working"] == false
    });
    assert!(stopped["threads"][0].get("queued").is_none());
    let record = resume(&mut peer, &thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["working"], false, "{record}");
    assert_eq!(
        record["turns"][0]["queued"],
        json!([{ "queued": queued["queued"], "text": "Change of plan", "state": "dropped" }])
    );
    let (_, next) = send(&mut peer, Some(&thread), "Then this");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, next)), "This too.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_waits_behind_an_interrupted_turn_waits_for_the_person_and_survives_a_restart() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &queueing_script(json!({ "steering": true, "steer_exits": true })),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let mut other = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "stall here");
    read_until(&mut peer, |f| f["event"] == "text");

    let queued = send_while_working(&mut other, &thread, "Change of plan");
    assert_eq!(queued["reply"], "queued", "{queued}");
    let events = turn_events(&mut peer, &thread, turn);
    assert_eq!(events.last().unwrap()["event"], "interrupted");

    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(resume(&mut peer, &thread)["turns"].as_array().unwrap().len(), 1);
    lever.kill_and_wait();
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let record = resume(&mut peer, &thread);
    assert_eq!(
        record["turns"][0]["queued"],
        json!([{ "queued": queued["queued"], "text": "Change of plan", "state": "queued" }]),
        "{record}"
    );

    let then = send_while_working(&mut peer, &thread, "Then this");
    assert_eq!(then["reply"], "queued", "{then}");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 1)), "Changed.");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 2)), "This too.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn what_waits_behind_a_turn_that_fails_goes_next() {
    let dir = TempDir::new();
    let mut script = queueing_script(json!({}));
    script["turns"].as_array_mut().unwrap().insert(
        0,
        json!({ "match": "fail", "steps": [{ "kind": "text", "text": "Trying. " }, { "kind": "pause_ms", "ms": 500 }],
                "error": { "code": -32603, "message": "boom" } }),
    );
    let script = write_script(&dir.0, &script);
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "fail please");
    read_until(&mut peer, |f| f["event"] == "text");
    assert_eq!(
        send_while_working(&mut peer, &thread, "Change of plan")["reply"],
        "queued"
    );
    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "failed");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 1)), "Changed.");
    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn stop_drops_all_that_waits_on_the_thread_though_it_waited_behind_an_older_turn() {
    let dir = TempDir::new();
    let script = write_script(&dir.0, &queueing_script(json!({})));
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "slow work");
    read_until(&mut peer, |f| f["event"] == "text");
    assert_eq!(send_while_working(&mut peer, &thread, "stall now")["reply"], "queued");
    let behind = send_while_working(&mut peer, &thread, "Then this");
    assert_eq!(behind["turn"], turn, "{behind}");
    read_until(&mut peer, |f| f["event"] == "message" && f["turn"] == turn + 1);
    read_until(&mut peer, |f| f["event"] == "text" && f["turn"] == turn + 1);

    write_frame(&mut peer, &json!({ "op": "stop", "thread": thread, "turn": turn + 1 })).unwrap();
    let dropped = read_until(&mut peer, |f| f["event"] == "queued" && f["state"] != "queued");
    assert_eq!(
        (&dropped["queued"], &dropped["state"]),
        (&behind["queued"], &json!("dropped"))
    );
    read_until(&mut peer, |f| f["event"] == "stopped");
    std::thread::sleep(Duration::from_millis(300));
    let record = resume(&mut peer, &thread);
    assert_eq!(
        record["turns"].as_array().unwrap().len(),
        2,
        "nothing runs after Stop: {record}"
    );

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

#[test]
fn a_message_the_harness_had_yet_to_answer_keeps_its_place_ahead_of_one_sent_after() {
    let dir = TempDir::new();
    let script = write_script(
        &dir.0,
        &queueing_script(json!({ "steering": true, "steer_delay_ms": 1200 })),
    );
    let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
    let mut peer = handshake(&lever.person);
    let mut other = handshake(&lever.person);
    let (thread, turn) = send(&mut peer, None, "slow work");
    read_until(&mut peer, |f| f["event"] == "text");
    write_frame(
        &mut other,
        &json!({ "op": "send", "thread": thread, "text": "Change of plan" }),
    )
    .unwrap();
    assert_eq!(turn_events(&mut peer, &thread, turn).last().unwrap()["event"], "done");
    assert_eq!(send_while_working(&mut peer, &thread, "Then this")["reply"], "queued");
    let first = read_until(&mut other, |f| f.get("reply").is_some());
    assert_eq!(first["state"], "steering", "{first}");
    read_until(&mut other, |f| f["queued"] == first["queued"] && f["state"] == "queued");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 1)), "Changed.");
    assert_eq!(text_of(&turn_events(&mut peer, &thread, turn + 2)), "This too.");

    lever.signal(libc::SIGTERM);
    assert_eq!(lever.wait().code(), Some(0));
}

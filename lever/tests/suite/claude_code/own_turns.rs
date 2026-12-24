//! Turns Claude Code begins itself when its background work reports back.

use super::*;

fn started(dir: &Path, steps: &Value, extra: &[&str]) -> (RunningLever, UnixStream, String, u64) {
    let script = common::write_script(dir, &json!({"rules":[{"contains":"start","steps":steps}]}));
    let config = dir.join("claude-cfg");
    write_stub_account(&config, "person@example.org");
    let settings = write_claude_settings(
        dir,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script,
            None,
            Some(&config)
        )]),
    );
    let mut args = vec!["--settings".to_string(), settings.to_str().unwrap().into()];
    args.extend(extra.iter().map(|arg| (*arg).to_string()));
    let lever = RunningLever::start_raw(dir, my_uid(), my_uid(), &args, &[]);
    let mut person = handshake(&lever.person);
    wait_for_instance_state(&mut person, "claude-code", "signed-in");
    let (thread, turn) = send_to(&mut person, None, Some("claude-code"), "start", dir);
    (lever, person, thread, turn)
}

fn own_turn(person: &mut UnixStream) -> u64 {
    read_until(person, |f| f["event"] == "message" && f["origin"] == "harness")["turn"]
        .as_u64()
        .unwrap()
}

fn background(after_ms: u64, steps: &Value) -> Value {
    json!([
        {"step":"background","task_id":"build","after_ms":after_ms,"steps":steps},
        {"step":"text","text":"Waiting."}
    ])
}

fn stop(person: &mut UnixStream, thread: &str) {
    assert_eq!(call(person, json!({"op":"stop","thread":thread}))["reply"], "ok");
}

#[test]
fn claude_background_work_keeps_the_harness_and_its_report_is_a_turn_of_its_own() {
    let dir = TempDir::new();
    let steps = background(
        1200,
        &json!([
            {"step":"text","text":"Reading the build."},
            {"step":"sleep_ms","ms":1200},
            {"step":"tool_call","id":"read","tool":"Bash","input":{"command":"ls"},"ask":false},
            {"step":"text","text":"All good."}
        ]),
    );
    let (_lever, mut person, thread, first) =
        started(&dir.0, &steps, &["--idle-timeout-ms", "300", "--wake-quiet-ms", "100"]);
    assert_eq!(text_of(&turn_events(&mut person, &thread, first)), "Waiting.");

    let own = own_turn(&mut person);
    assert_ne!(own, first);
    let events = turn_events(&mut person, &thread, own);
    assert_eq!(text_of(&events), "Reading the build.\n\nAll good.");
    assert!(events.iter().any(|e| e["event"] == "act"), "{events:?}");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");

    let record = resume(&mut person, &thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 2, "{record}");
    assert_eq!(record["turns"][1]["origin"], "harness");
    assert_eq!(record["turns"][1]["state"], "done");

    common::wait_until("the idle harness to stop once nothing runs", || {
        call(&mut person, json!({"op":"status"}))["harness_started"] == false
    });
}

#[test]
fn claude_two_reports_are_two_turns() {
    let dir = TempDir::new();
    let steps = json!([
        {"step":"background","task_id":"one","after_ms":50,"steps":[{"step":"text","text":"One."}]},
        {"step":"background","task_id":"two","after_ms":50,"steps":[{"step":"text","text":"Two."}]},
        {"step":"text","text":"Waiting."}
    ]);
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &[]);
    turn_events(&mut person, &thread, first);
    for said in ["One.", "Two."] {
        let own = own_turn(&mut person);
        assert_eq!(text_of(&turn_events(&mut person, &thread, own)), said);
    }
}

#[test]
fn claude_stop_ends_a_turn_it_began_itself() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([{"step":"text","text":"Working."},{"step":"sleep_ms","ms":30000}]),
    );
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &[]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
    stop(&mut person, &thread);
    let events = turn_events(&mut person, &thread, own);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
}

#[test]
fn claude_background_work_that_reports_after_a_stop_does_not_go_on() {
    let dir = TempDir::new();
    let steps = json!([
        {"step":"background","task_id":"build","after_ms":300,"steps":[
            {"step":"text","text":"Going on."},
            {"step":"sleep_ms","ms":30000},
            {"step":"tool_call","id":"late","tool":"Bash","input":{"command":"ls"}}
        ]},
        {"step":"text","text":"Busy."},
        {"step":"sleep_ms","ms":30000}
    ]);
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &[]);
    read_until(&mut person, |f| f["event"] == "text");
    stop(&mut person, &thread);
    assert_eq!(
        turn_events(&mut person, &thread, first).last().unwrap()["event"],
        "stopped"
    );
    let own = own_turn(&mut person);
    let events = turn_events(&mut person, &thread, own);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    assert!(events.iter().all(|e| e["event"] != "request"), "{events:?}");
}

#[test]
fn claude_asks_the_person_in_a_turn_it_began_itself() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([
            {"step":"tool_call","id":"ask","tool":"Bash","input":{"command":"ls"}},
            {"step":"text","text":"Ran it."}
        ]),
    );
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &[]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    let request = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(request["turn"], own);
    let answer = json!({"op":"answer","thread":thread,"request":request["request"],"answer":"once"});
    assert_eq!(call(&mut person, answer)["reply"], "ok");
    let events = turn_events(&mut person, &thread, own);
    assert_eq!(text_of(&events), "Ran it.");
    assert_eq!(events.last().unwrap()["event"], "done");
}

#[test]
fn claude_answers_a_message_it_took_into_a_turn_it_began_itself() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([
            {"step":"text","text":"Working."},
            {"step":"await_steer","timeout_ms":5000,"reply_prefix":"Heard: "}
        ]),
    );
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &[]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
    let (_, mine) = send_to(&mut person, Some(&thread), None, "and the tests?", &dir.0);
    assert_ne!(mine, own);
    let events = turn_events(&mut person, &thread, mine);
    assert_eq!(text_of(&events), "Heard: and the tests?");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
}

//! Turns Claude Code begins itself when its background work reports back.

mod reports;
mod settings;

use super::*;

fn started(dir: &Path, steps: &Value, extra: &[&str]) -> (RunningLever, UnixStream, String, u64) {
    configured(dir, &json!({"rules":[{"contains":"start","steps":steps}]}), extra)
}

pub(super) fn configured(dir: &Path, script: &Value, extra: &[&str]) -> (RunningLever, UnixStream, String, u64) {
    let script = common::write_script(dir, script);
    let config = dir.join("claude-cfg");
    write_stub_account(&config, "person@example.org");
    let settings = write_claude_settings(
        dir,
        json!([claude_instance_json(
            "claude-code",
            "Claude Code",
            &script,
            Some(&dir.join("log")),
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
        !harness_runs(&mut person)
    });
}

fn harness_runs(person: &mut UnixStream) -> bool {
    call(person, json!({"op":"status"}))["harness_started"] == true
}

#[test]
fn claude_two_reports_are_two_turns_and_the_second_holds_the_harness() {
    let dir = TempDir::new();
    let steps = json!([
        {"step":"background","task_id":"one","after_ms":50,"steps":[{"step":"text","text":"One."}]},
        {"step":"background","task_id":"two","after_ms":1200,"steps":[{"step":"text","text":"Two."}]},
        {"step":"text","text":"Waiting."}
    ]);
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &["--idle-timeout-ms", "300"]);
    turn_events(&mut person, &thread, first);
    for (turn, said) in [(first + 1, "One."), (first + 2, "Two.")] {
        assert_eq!(own_turn(&mut person), turn);
        assert_eq!(text_of(&turn_events(&mut person, &thread, turn)), said);
    }
    assert_eq!(resume(&mut person, &thread)["turns"].as_array().unwrap().len(), 3);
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
fn claude_that_ignores_a_stop_in_a_turn_it_began_itself_is_ended() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([{"step":"text","text":"Working."},{"step":"sleep_ms","ms":30000}]),
    );
    let script = json!({"ignore_interrupt":true,"rules":[{"contains":"start","steps":steps}]});
    let (_lever, mut person, thread, first) = configured(&dir.0, &script, &["--stop-timeout-ms", "300"]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
    stop(&mut person, &thread);
    let events = turn_events(&mut person, &thread, own);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    assert!(!harness_runs(&mut person));
}

#[test]
fn claude_background_work_that_reports_after_a_stop_does_not_go_on() {
    let quick = json!([{"step":"text","text":"Going on."}]);
    let slow = json!([
        {"step":"text","text":"Going on."},
        {"step":"sleep_ms","ms":30000},
        {"step":"tool_call","id":"late","tool":"Bash","input":{"command":"ls"}}
    ]);
    for report in [quick, slow] {
        let dir = TempDir::new();
        let steps = json!([
            {"step":"background","task_id":"build","after_ms":300,"steps":report},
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
}

#[test]
fn claude_can_acknowledge_stop_when_its_report_arrives_after_the_original_timeout() {
    let text = json!([{"step":"text","text":"Going on."},{"step":"sleep_ms","ms":30000}]);
    let helper = json!([
        {"step":"subagent","task_id":"helper","tool_use_id":"inspect","description":"Read","prompt":"Read",
         "steps":[{"step":"sleep_ms","ms":30000}]},
        {"step":"sleep_ms","ms":30000}
    ]);
    for report in [text, helper] {
        let dir = TempDir::new();
        let steps = json!([
            {"step":"background","task_id":"build","after_ms":3000,"steps":report},
            {"step":"text","text":"Busy."},
            {"step":"sleep_ms","ms":30000}
        ]);
        let (_lever, mut person, thread, first) = started(&dir.0, &steps, &["--stop-timeout-ms", "1500"]);
        read_until(&mut person, |f| f["event"] == "text");
        stop(&mut person, &thread);
        turn_events(&mut person, &thread, first);
        assert!(harness_runs(&mut person));
        let own = own_turn(&mut person);
        let events = turn_events(&mut person, &thread, own);
        assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
        assert!(harness_runs(&mut person));
    }
}

#[test]
fn claude_stop_before_it_takes_a_message_ends_the_turn_and_keeps_the_harness() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([{"step":"text","text":"Working."},{"step":"sleep_ms","ms":30000}]),
    );
    let script = json!({"rules":[
        {"contains":"start","steps":steps},
        {"contains":"again","steps":[{"step":"text","text":"Here."}]}
    ]});
    let (_lever, mut person, thread, first) = configured(&dir.0, &script, &["--stop-timeout-ms", "60000"]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
    let (_, mine) = send_to(&mut person, Some(&thread), None, "never mind", &dir.0);
    stop(&mut person, &thread);
    let events = turn_events(&mut person, &thread, mine);
    assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
    let (_, again) = send_to(&mut person, Some(&thread), None, "again", &dir.0);
    assert_eq!(text_of(&turn_events(&mut person, &thread, again)), "Here.");
    let log = live_log_entries(&dir.0.join("log"));
    assert!(
        log.iter().all(|e| e["event"] != "spawn" || e["resumed"] != true),
        "{log:?}"
    );
}

#[test]
fn a_request_from_an_agent_lever_does_not_know_leaves_no_turn_working() {
    let dir = TempDir::new();
    let request = json!({"type":"control_request","request_id":"stray","request":{
        "subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},
        "tool_use_id":"unseen","agent_id":"inside-a-workflow"
    }});
    let steps = json!([
        {"step":"background","task_id":"build","after_ms":60000,"meanwhile":request,"steps":[]},
        {"step":"text","text":"Waiting."}
    ]);
    let (_lever, mut person, thread, first) = started(&dir.0, &steps, &[]);
    turn_events(&mut person, &thread, first);
    let asked = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    assert_eq!(asked["turn"], first);
    let answer = json!({"op":"answer","thread":thread,"request":asked["request"],"answer":"once"});
    assert_eq!(call(&mut person, answer)["reply"], "ok");
    let record = resume(&mut person, &thread);
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][0]["state"], "done");
}

#[test]
fn claude_explains_why_an_unverified_background_report_cannot_delegate() {
    let dir = TempDir::new();
    let targets =
        |id: &str| json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"delegate_targets","arguments":{}});
    let steps = json!([
        {"step":"background","task_id":"build","after_ms":50,"steps":[targets("own")]},
        targets("persons")
    ]);
    let script = json!({"version":"2.1.345","rules":[{"contains":"start","steps":steps}]});
    let (_lever, mut person, thread, first) = configured(&dir.0, &script, &[]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    turn_events(&mut person, &thread, own);
    let calls: Vec<_> = live_log_entries(&dir.0.join("log"))
        .iter()
        .filter(|entry| entry["event"] == "mcp")
        .map(|entry| json!([entry["id"], entry["ok"]]))
        .collect();
    assert_eq!(json!(calls), json!([["persons", true], ["own", false]]));
    let log = live_log_entries(&dir.0.join("log"));
    let refusal = log
        .iter()
        .find(|e| e["event"] == "refusal" && e["id"] == "own")
        .unwrap();
    let reason = refusal["reason"].as_str().unwrap();
    assert!(
        reason.contains("background work") && reason.contains("ask the person") && reason.contains("delegate results"),
        "{reason}"
    );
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

#[test]
fn claude_answers_a_message_it_takes_up_after_a_turn_it_began_itself() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([{"step":"text","text":"Working."},{"step":"sleep_ms","ms":600}]),
    );
    let script = json!({"rules":[
        {"contains":"start","steps":steps},
        {"contains":"tests","steps":[{"step":"sleep_ms","ms":200},{"step":"text","text":"They pass."}]}
    ]});
    let (_lever, mut person, thread, first) = configured(&dir.0, &script, &[]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
    let (_, mine) = send_to(&mut person, Some(&thread), None, "and the tests?", &dir.0);
    let events = turn_events(&mut person, &thread, mine);
    assert_eq!(text_of(&events), "They pass.");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
}

fn send_in_mode(person: &mut UnixStream, thread: &str, mode: &str) -> u64 {
    let sent = call(person, json!({"op":"send","thread":thread,"text":"next","mode":mode}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    sent["turn"].as_u64().unwrap()
}

#[test]
fn claude_stop_while_a_message_waits_on_a_mode_ends_the_turn_it_began_itself() {
    for ignores in [false, true] {
        let dir = TempDir::new();
        let steps = background(
            50,
            &json!([{"step":"text","text":"Working."},{"step":"sleep_ms","ms":30000}]),
        );
        let script = json!({"slow_mode":"acceptEdits","ignore_interrupt":ignores,
            "rules":[{"contains":"start","steps":steps}]});
        let (_lever, mut person, thread, first) = configured(&dir.0, &script, &["--stop-timeout-ms", "900"]);
        turn_events(&mut person, &thread, first);
        let own = own_turn(&mut person);
        read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
        let mine = send_in_mode(&mut person, &thread, "accept-edits");
        stop(&mut person, &thread);
        let events = turn_events(&mut person, &thread, mine);
        assert_eq!(events.last().unwrap()["event"], "stopped", "{events:?}");
        if ignores {
            common::wait_until("the harness to be stopped", || !harness_runs(&mut person));
        } else {
            std::thread::sleep(Duration::from_millis(1500));
            assert!(harness_runs(&mut person));
        }
        let record = resume(&mut person, &thread);
        assert_eq!(record["turns"].as_array().unwrap().len(), 3, "{record}");
    }
}

#[test]
fn claude_asks_in_a_turn_of_its_own_after_a_message_that_could_not_be_sent() {
    let dir = TempDir::new();
    let steps = background(
        50,
        &json!([
            {"step":"text","text":"Working."},
            {"step":"sleep_ms","ms":700},
            {"step":"ask_user_question","id":"ask","questions":[{"question":"Which one?","header":"Pick",
                "multiSelect":false,"options":[{"label":"Left","description":""},{"label":"Right","description":""}]}]}
        ]),
    );
    let script = json!({"refused_mode":"plan","rules":[{"contains":"start","steps":steps}]});
    let (_lever, mut person, thread, first) = configured(&dir.0, &script, &[]);
    turn_events(&mut person, &thread, first);
    let own = own_turn(&mut person);
    read_until(&mut person, |f| f["event"] == "text" && f["turn"] == own);
    let mine = send_in_mode(&mut person, &thread, "plan");
    let events = turn_events(&mut person, &thread, mine);
    assert_eq!(events.last().unwrap()["event"], "failed", "{events:?}");
    let asked = read_until(&mut person, |f| f["event"] == "request" && f["state"] == "waiting");
    let later = asked["turn"].as_u64().unwrap();
    assert!(later > mine, "{asked}");
    let answer =
        json!({"op":"answer","thread":thread,"request":asked["request"],"answer":asked["answers"][0]["answer"]});
    assert_eq!(call(&mut person, answer)["reply"], "ok");
    let events = turn_events(&mut person, &thread, later);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
}

#[test]
fn a_settings_change_waits_for_claude_background_work() {
    let dir = TempDir::new();
    let built = dir.0.join("built");
    let none_left = json!({"type":"system","subtype":"background_tasks_changed","tasks":[]});
    let steps = json!([
        {"step":"background","task_id":"build","after_ms":0,"until":built,"begins_ms":300,"steps":[
            {"step":"text","text":"Built."},
            {"step":"emit","message":none_left}
        ]},
        {"step":"background","task_id":"tests","after_ms":0,"begins_ms":300,"steps":[{"step":"text","text":"Tested."}]},
        {"step":"text","text":"Waiting."}
    ]);
    let (lever, mut person, thread, first) = started(&dir.0, &steps, &["--wake-quiet-ms", "3000"]);
    turn_events(&mut person, &thread, first);
    common::change_harness_settings(&dir.0, &lever);
    std::fs::write(built, "").unwrap();
    for said in ["Built.", "Tested."] {
        let own = own_turn(&mut person);
        assert_eq!(text_of(&turn_events(&mut person, &thread, own)), said);
    }
    common::wait_until("the harness with the old settings to stop", || {
        !harness_runs(&mut person)
    });
}

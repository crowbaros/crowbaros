use super::*;

fn command(id: &str, steps: Value) -> Value {
    json!({"step":"background","task_id":id,"tool_use_id":format!("start-{id}"),"after_ms":0,"steps":steps})
}

fn targets(id: &str) -> Value {
    json!({"step":"call_mcp","id":id,"server":"crowbar","tool":"delegate_targets","arguments":{}})
}

fn calls(dir: &Path) -> Vec<Value> {
    live_log_entries(&dir.join("log"))
        .iter()
        .filter(|event| event["event"] == "mcp")
        .map(|event| json!([event["id"], event["ok"]]))
        .collect()
}

fn approval(peer: &mut UnixStream, turn: u64) -> Value {
    let event = read_until(peer, |v| {
        v["turn"] == turn && matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
    });
    assert_eq!(event["state"], "waiting", "{event}");
    event
}

#[test]
fn the_persons_chosen_access_and_confirmation_for_additional_work_span_both_reports() {
    let dir = TempDir::new();
    let mut first = delegation("first");
    first["arguments"]["assignments"][0]
        .as_object_mut()
        .unwrap()
        .remove("access");
    let rules = json!([
        {"contains":"Read the reports","steps":[
            command("one",json!([targets("discover"), first])),
            command("two",json!([delegation("second")]))
        ]},
        {"contains":"Check the fixture","steps":[{"step":"sleep_ms","ms":30000}]}
    ]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"text":"Read the reports",
        "delegate":{"kind":"exact","instance":"claude-code","model":"sonnet","effort":"high","access":"files-only"}}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    turn_events(&mut peer, &parent, 2);
    assert_eq!(own_turn(&mut peer), 3);
    let events = turn_events(&mut peer, &parent, 3);
    assert_eq!(events.last().unwrap()["event"], "done", "{events:?}");
    assert_eq!(json!(calls(&dir.0)), json!([["discover", true], ["first", true]]));
    assert_eq!(own_turn(&mut peer), 4);
    let card = approval(&mut peer, 4);
    assert!(
        card["detail"].as_str().unwrap().contains("additional assignment"),
        "{card}"
    );
    let answer = call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":card["request"],"answer":"no"}),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    turn_events(&mut peer, &parent, 4);
    let tasks = call(&mut person, json!({"op":"tasks","thread":parent}));
    assert_eq!(tasks["tasks"].as_array().unwrap().len(), 1, "{tasks}");
    assert_eq!(tasks["tasks"][0]["access"], "files-only", "{tasks}");
    assert_eq!(
        json!(calls(&dir.0)),
        json!([["discover", true], ["first", true], ["second", false]])
    );
}

#[test]
fn a_stop_retires_a_reports_waiting_approval() {
    let dir = TempDir::new();
    let rules = json!([{"contains":"Review later","steps":[command("draft",json!([delegation("review")]))]}]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(call(&mut person, settings)["reply"], "ok");
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Review later", &dir.0.join("work"));
    turn_events(&mut peer, &parent, turn);
    let own = own_turn(&mut peer);
    let card = approval(&mut peer, own);
    stop(&mut person, &parent);
    let late = call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":card["request"],"answer":"once"}),
    );
    assert_eq!(late["reply"], "error", "{late}");
    assert_eq!(turn_events(&mut peer, &parent, own).last().unwrap()["event"], "stopped");
    assert_eq!(
        call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
}

#[test]
fn stopping_the_persons_turn_prevents_an_approval_on_its_report_from_starting_work() {
    let dir = TempDir::new();
    let rules = json!([{"contains":"Review later","steps":[command("draft",json!([delegation("review")]))]}]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(call(&mut person, settings)["reply"], "ok");
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Review later", &dir.0.join("work"));
    turn_events(&mut peer, &parent, turn);
    let own = own_turn(&mut peer);
    let card = approval(&mut peer, own);
    let stopped = call(&mut person, json!({"op":"stop","thread":parent,"turn":turn}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":card["request"],"answer":"once"}),
    );
    turn_events(&mut peer, &parent, own);
    assert_eq!(json!(calls(&dir.0)), json!([["review", false]]));
    assert_eq!(
        call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
}

#[test]
fn only_the_report_main_session_can_use_the_tools_and_subject_to_the_active_limit() {
    let dir = TempDir::new();
    let mut group = delegation("over-limit");
    let assignments = group["arguments"]["assignments"].as_array_mut().unwrap();
    assignments.push(assignments[0].clone());
    let steps = json!([
        {"step":"subagent","task_id":"helper","tool_use_id":"inspect","description":"Read","prompt":"Read",
            "steps":[targets("inside")]},
        targets("main"), group
    ]);
    let rules = json!([{"contains":"Review later","steps":[command("draft",steps)]}]);
    let (lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let mut person = handshake(&lever.person);
    let settings = json!({"op":"set-delegation","expected":{},"delegation":{"active":1}});
    let saved = call(&mut person, settings);
    assert_eq!(saved["reply"], "ok", "{saved}");
    let (_, turn) = send_to(&mut peer, Some(&parent), None, "Review later", &dir.0.join("work"));
    turn_events(&mut peer, &parent, turn);
    let own = own_turn(&mut peer);
    turn_events(&mut peer, &parent, own);
    assert_eq!(
        json!(calls(&dir.0)),
        json!([["inside", false], ["main", true], ["over-limit", false]])
    );
    assert_eq!(
        call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
}

#[test]
fn a_side_report_cannot_use_the_parent_tools() {
    let dir = TempDir::new();
    let mut launch = command("draft", json!([targets("side"), delegation("give")]));
    let ready = dir.0.join("ready");
    launch["until"] = json!(ready);
    let rules = json!([{"contains":"Which day?","steps":[launch]}]);
    let (lever, mut peer) = configured_parent(&dir.0, json!({"version":"2.1.358","rules":rules}));
    common::check_side_access(&lever, &mut peer, "claude-code", "sonnet", "full-access");
    std::fs::write(ready, "").unwrap();
    common::wait_until("Side's report", || calls(&dir.0).len() == 2);
    assert_eq!(json!(calls(&dir.0)), json!([["side", false], ["give", false]]));
}

#[test]
fn a_new_message_ends_the_authority_of_an_older_background_command() {
    let dir = TempDir::new();
    let mut launch = command("draft", json!([targets("late")]));
    let ready = dir.0.join("ready");
    launch["until"] = json!(ready);
    let rules = json!([{"contains":"Start the draft","steps":[launch]},
        {"contains":"Other work","steps":[targets("other")]}]);
    let (_lever, mut peer, parent) = scripted_parent(&dir.0, rules);
    let cwd = dir.0.join("work");
    for text in ["Start the draft", "Other work"] {
        let (_, turn) = send_to(&mut peer, Some(&parent), None, text, &cwd);
        turn_events(&mut peer, &parent, turn);
    }
    std::fs::write(ready, "").unwrap();
    let own = own_turn(&mut peer);
    turn_events(&mut peer, &parent, own);
    assert_eq!(json!(calls(&dir.0)), json!([["other", true], ["late", false]]));
}

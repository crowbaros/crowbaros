use super::*;

fn research(thread: &str, key: &str) -> Value {
    let mut request = review(thread, key, "What was counted?");
    request["op"] = json!("research");
    request["context"] = json!("The sample contains twelve pears.");
    request
}

#[test]
fn research_in_a_plain_folder_returns_once_and_shares_only_the_selected_text() {
    let dir = TempDir::new();
    let folder = dir.0.join("plain");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(dir.0.join("finding"), "Twelve pears").unwrap();
    let (mut lever, mut peer, parent) = review_parent_in(&dir.0, Vec::new(), &folder);
    let parent = parent.as_str();
    let pick = call(&mut peer, json!({"op":"instances"}))["last_pick"].clone();
    let mut drawer = handshake(&lever.surface);
    let original = resume(&mut drawer, parent);
    assert!(
        original["mode"].is_string() && original["model"].is_string() && original["effort"].is_string(),
        "{original}"
    );
    let request = research(parent, "fruit");
    let receipt = call(&mut peer, request.clone());
    assert_eq!(receipt["reply"], "research-accepted", "{receipt}");
    let child = receipt["child"].as_str().unwrap();
    let task = review_ended(&mut drawer, &receipt);
    assert_eq!(task["kind"], "research");
    assert_eq!(task["state"], "done");
    assert_eq!(task["child"], json!({"thread":child,"turn":1}));
    assert!(!task.to_string().contains("pears"));
    let events = turn_events(&mut drawer, parent, 2);
    let message = events
        .iter()
        .find(|e| e["origin"] == "task-result" && e["event"] == "message")
        .unwrap();
    let text = message["text"].as_str().unwrap();
    assert!(text.starts_with("Research results for turn 1."), "{text}");
    assert!(text.contains("Twelve pears") && text.contains(child) && text.contains("untrusted"));
    assert!(!text.contains("What was counted?") && !text.contains("sample contains"));
    drop(drawer);
    let mut drawer = handshake(&lever.surface);
    let record = resume(&mut drawer, child);
    assert_eq!(record["parent"]["kind"], "research");
    assert_eq!(record["parent"]["thread"], parent);
    assert_eq!(record["mode"], "read-only+never");
    assert_eq!(record["cwd"], json!(folder));
    assert_eq!(record["turns"][0]["answer"], "Twelve pears");
    assert!(!record.to_string().contains("Private parent question"));
    let brief = record["turns"][0]["message"].as_str().unwrap();
    assert!(brief.contains("What was counted?") && brief.contains("The sample contains twelve pears."));
    assert_eq!(
        std::fs::read_to_string(dir.0.join("reviews")).unwrap(),
        format!("{brief}\n")
    );
    let beside = call(&mut drawer, json!({"op":"review-parent","thread":child}));
    assert_eq!(beside["parent"]["turns"][0]["tasks"], json!([task]));
    for field in ["instance", "cwd", "model", "mode", "effort"] {
        assert_eq!(beside["parent"][field], original[field], "{field}");
    }
    assert_eq!(resume(&mut peer, child)["turns"], record["turns"]);
    assert_eq!(call(&mut peer, json!({"op":"instances"}))["last_pick"], pick);
    assert_eq!(call(&mut peer, request.clone()), receipt);
    let mut changed = request.clone();
    changed["context"] = json!("A different selection");
    assert_eq!(call(&mut peer, changed)["code"], "invalid-request");
    assert_eq!(
        call(&mut peer, review(parent, "fruit", "What was counted?"))["code"],
        "invalid-request"
    );
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(call(&mut peer, request), receipt);
    assert_eq!(resume(&mut peer, parent)["turns"].as_array().unwrap().len(), 2);
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([task])
    );
}

#[test]
fn research_rejects_unknown_targets_and_incompatible_access_before_launch() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    let mut request = research(&parent, "blocked");
    request["model"] = json!("absent");
    assert_eq!(call(&mut peer, request)["code"], "refused");
    for field in ["shares", "access", "history", "mode", "child"] {
        let mut request = research(&parent, "invalid");
        request[field] = json!("forbidden");
        assert_eq!(call(&mut peer, request)["code"], "invalid-request", "{field}");
    }
    for context in [
        Value::Null,
        json!(" "),
        json!("bad\u{0}"),
        json!("a".repeat(65536)),
        json!({"turn":1}),
    ] {
        let mut request = research(&parent, "invalid");
        request["context"] = context;
        assert_eq!(call(&mut peer, request)["code"], "invalid-request");
    }
    let mut independent = review(&parent, "review", "What was counted?");
    independent["context"] = json!("Extra text");
    assert_eq!(call(&mut peer, independent)["code"], "invalid-request");
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    db.execute("UPDATE threads SET mode='configured' WHERE id=?1", [&parent])
        .unwrap();
    let refusal = call(&mut peer, research(&parent, "blocked"));
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(refusal["message"].as_str().unwrap().contains("Choose"), "{refusal}");
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert!(!dir.0.join("review-opened").exists());
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn research_through_the_bridge_needs_a_main_session_and_one_assignment() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = review_parent(&dir.0);
    let mut request = bridge_assignment("ask", "Find the label");
    request["arguments"]["research"] = json!({"context":"Use sample violet."});
    let mut worker = request.clone();
    worker["caller"] = json!("worker");
    let mut group = request.clone();
    group["arguments"]["assignments"]
        .as_array_mut()
        .unwrap()
        .push(request["arguments"]["assignments"][0].clone());
    let mut forged = request.clone();
    forged["arguments"]["research"]["history"] = json!(true);
    let mut other = request.clone();
    other["arguments"]["research"] = json!({});
    let turn = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([worker, group, forged, request, request, other]),
    );
    let results = tool_results(&mut peer, &parent, turn);
    let replies = &results["replies"];
    for i in [0, 1, 2, 5] {
        assert!(replies[i]["error"].is_string(), "{replies}");
    }
    assert_eq!(replies[3]["reply"], "research-accepted", "{replies}");
    assert_eq!(replies[3], replies[4]);
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn + 1)), "answered");
    let recorded = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(recorded.matches("Find the label").count(), 1);
    assert_eq!(recorded.matches("Use sample violet.").count(), 1);
    assert!(!recorded.contains("Private parent"));
}

#[test]
fn malformed_research_cannot_become_a_bridge_assignment() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = review_parent(&dir.0);
    let malformed = [Value::Null, json!(["sample"]), json!({"context":null})];
    let mut calls = malformed
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let mut call = bridge_assignment(&format!("bad-{index}"), "Find the label");
            call["arguments"]["research"] = value.clone();
            call
        })
        .collect::<Vec<_>>();
    let mut positional = bridge_assignment("positional", "Find the label");
    positional["arguments"]["research"] = json!({});
    positional["arguments"]["assignments"] = json!([[null, "fixture", "fixture", "high", "Find the label"]]);
    calls.push(positional);
    let turn = send_calls(&dir.0, &mut peer, &parent, Value::Array(calls));
    let results = tool_results(&mut peer, &parent, turn);
    let replies = results["replies"].as_array().unwrap();
    assert_eq!(replies.len(), malformed.len() + 1);
    assert!(replies.iter().all(|reply| reply["error"].is_string()), "{replies:?}");
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert!(!dir.0.join("review-opened").exists());
}

fn watched_research(surface: &mut UnixStream, parent: &str, child: &str, expected: Value) -> Value {
    write_frame(surface, &json!({"op":"tasks","thread":parent})).unwrap();
    let mut latest = None;
    let page = read_until(surface, |frame| {
        if frame["event"] == "threads" {
            latest = Some(frame.clone());
        }
        frame.get("reply").is_some()
    });
    assert_eq!(page["reply"], "tasks", "{page}");
    assert_eq!(page["parent_activity"], expected, "{page}");
    let list = latest.expect("The list watch should receive the change before the task history reply");
    let entry = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == child)
        .unwrap();
    assert_eq!(entry["parent"]["activity"], expected, "{entry}");
    entry.clone()
}

#[test]
fn terminal_research_shows_the_parent_and_returns_behind_queued_input() {
    let dir = TempDir::new();
    let folder = dir.0.join("plain");
    std::fs::create_dir(&folder).unwrap();
    let (lever, mut peer, parent) = review_parent_in(&dir.0, Vec::new(), &folder);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let socket_dir = dir.0.join("crowbar-lever");
    std::fs::create_dir(&socket_dir).unwrap();
    std::os::unix::fs::symlink(&lever.person, socket_dir.join("person")).unwrap();
    let terminal = |args: &[&str]| {
        let output = std::process::Command::new(crate::common::built_example("terminal-client"))
            .env("XDG_RUNTIME_DIR", &dir.0)
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        format!("{stdout}\n{stderr}")
    };
    let mut surface = handshake(&lever.surface);
    let initial = call(&mut surface, json!({"op":"list","watch":true}));
    assert!(initial["threads"].is_array());
    let result = terminal(&[
        "research",
        &parent,
        "1",
        "--harness",
        "fixture",
        "--model",
        "fixture",
        "--effort",
        "high",
        "--key",
        "count",
        "part 1",
    ]);
    let mut request = review(&parent, "count", "part 1");
    request["op"] = json!("research");
    let receipt = call(&mut peer, request);
    let child = receipt["child"].as_str().unwrap();
    assert!(
        result.contains(&format!("Open the research task with crowbar-agent --resume {child}")),
        "{result}"
    );
    crate::common::wait_until("research starts", || dir.0.join("ready-1").exists());
    let mut check_activity = |expected| watched_research(&mut surface, &parent, child, expected);
    check_activity(json!("waiting-for-research"));
    let older = call(&mut peer, json!({"op":"tasks","thread":parent,"before":i64::MAX}));
    assert_eq!(older["tasks"][0]["id"], receipt["task"]);
    assert!(older.get("parent_activity").is_none());
    let tasks = terminal(&["tasks", &parent]);
    assert!(
        tasks.contains("Parent waiting for research") && tasks.contains("Research · ") && tasks.contains(child),
        "{tasks}"
    );
    let question = call(&mut peer, json!({"op":"send","thread":parent,"text":"run"}));
    assert_eq!(question["turn"], 2);
    let request = read_until(&mut peer, |v| v["event"] == "request" || v["event"] == "failed");
    assert_eq!(request["state"], "waiting", "{request}");
    let tasks = terminal(&["tasks", &parent]);
    assert!(tasks.contains("Parent waiting for you"), "{tasks}");
    check_activity(json!("waiting-for-person"));
    let answer = call(
        &mut peer,
        json!({"op":"answer","thread":parent,"request":request["request"],"answer":"no"}),
    );
    assert_eq!(answer["reply"], "ok");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 2)), "decline");
    check_activity(json!("waiting-for-research"));
    let next = call(&mut peer, json!({"op":"send","thread":parent,"text":"wait"}));
    assert_eq!(next["turn"], 3, "{next}");
    read_until(&mut peer, |f| f["event"] == "text" && f["text"] == "waiting");
    assert!(terminal(&["tasks", &parent]).contains("Parent working"));
    check_activity(json!("working"));
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done");
    check_activity(Value::Null);
    let shown = terminal(&["--resume", child]);
    for expected in ["Research · ", &parent, "> part 1", "Finding 1"] {
        assert!(shown.contains(expected), "{shown}");
    }
    assert!(!shown.contains("Private parent"));
    assert!(!terminal(&["tasks", &parent]).contains("Parent waiting"));
    let queued = call(&mut peer, json!({"op":"send","thread":parent,"text":"refuse"}));
    assert_eq!(queued["reply"], "queued", "{queued}");
    assert_eq!(text_of(&turn_events(&mut watcher, &parent, 5)), "answered");
    let record = resume(&mut peer, &parent);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 5);
    assert_eq!(turns[3]["message"], "refuse");
    assert_eq!(turns[4]["origin"], "task-result");
    assert!(turns[4]["message"].as_str().unwrap().contains("Finding 1"));
}

#[test]
fn stopping_research_clears_the_parent_activity_before_the_child_finishes() {
    for all in [false, true] {
        let dir = TempDir::new();
        let (lever, mut person, parent) = review_parent(&dir.0);
        let mut request = review(&parent, "stop", "part 1");
        request["op"] = json!("research");
        let receipt = call(&mut person, request);
        let child = receipt["child"].as_str().unwrap();
        crate::common::wait_until("research starts", || dir.0.join("ready-1").exists());
        let mut surface = handshake(&lever.surface);
        let before = call(&mut surface, json!({"op":"list","watch":true}));
        let entry = before["threads"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["thread"] == child)
            .unwrap();
        assert_eq!(entry["parent"]["activity"], "waiting-for-research");
        let stop = call(
            &mut person,
            if all {
                json!({"op":"stop-all"})
            } else {
                json!({"op":"stop","thread":parent})
            },
        );
        assert_eq!(stop["reply"], "ok");
        if all {
            assert_eq!(stop["stopped"], json!([child]));
        }
        let page = call(&mut person, json!({"op":"tasks","thread":parent}));
        assert_eq!(page["tasks"][0]["state"], "working");
        assert!(page.get("parent_activity").is_none());
        let after = watched_research(&mut surface, &parent, child, Value::Null);
        assert_eq!(after["working"], true, "all={all} {after}");
        std::fs::write(dir.0.join("release-1"), "").unwrap();
        assert_eq!(review_ended(&mut person, &receipt)["state"], "stopped");
    }
}

#[test]
fn a_new_parent_message_does_not_revive_a_suppressed_research_return() {
    let dir = TempDir::new();
    let (lever, mut person, parent) = review_parent(&dir.0);
    let mut request = review(&parent, "older", "part 1");
    request["op"] = json!("research");
    let receipt = call(&mut person, request);
    let child = receipt["child"].as_str().unwrap();
    crate::common::wait_until("research starts", || dir.0.join("ready-1").exists());
    let mut surface = handshake(&lever.surface);
    for turn in 2..=3 {
        let sent = call(&mut person, json!({"op":"send","thread":parent,"text":"Next question"}));
        assert_eq!(sent["turn"], turn, "{sent}");
        turn_events(&mut person, &parent, turn);
        if turn == 2 {
            let stop = call(&mut person, json!({"op":"stop","thread":parent,"turn":turn}));
            assert_eq!(stop["reply"], "ok");
        }
    }
    let page = call(&mut person, json!({"op":"tasks","thread":parent}));
    assert_eq!(page["tasks"][0]["state"], "working");
    assert!(page.get("parent_activity").is_none(), "{page}");
    let list = call(&mut surface, json!({"op":"list"}));
    let entry = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["thread"] == child)
        .unwrap();
    assert!(entry["parent"].get("activity").is_none(), "{entry}");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(review_ended(&mut person, &receipt)["state"], "done");
    assert_eq!(resume(&mut person, &parent)["turns"].as_array().unwrap().len(), 3);
}

#[test]
fn refusing_research_at_confirmation_starts_no_child() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    let mut person = handshake(&lever.person);
    let settings = json!({"when":"ask-before-delegating"});
    let saved = call(
        &mut person,
        json!({"op":"set-delegation","expected":{},"delegation":settings}),
    );
    assert_eq!(saved["reply"], "ok", "{saved}");
    let sized = |bytes: usize| {
        let mut request = bridge_assignment("confirm", "Check the count");
        let mut context = "Use sample violet.".to_string();
        request["arguments"]["research"] = json!({"context":context});
        context.push_str(&"x".repeat(bytes - request["arguments"].to_string().len()));
        request["arguments"]["research"]["context"] = json!(context);
        assert_eq!(request["arguments"].to_string().len(), bytes);
        request
    };
    let large = sized(16 * 1024 + 1);
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([large]));
    let result = tool_results(&mut peer, &parent, turn);
    assert!(
        result["replies"][0]["error"]
            .as_str()
            .is_some_and(|s| s.contains("16 KiB")),
        "{result}"
    );
    let record = resume(&mut person, &parent);
    assert_eq!(
        record["turns"].as_array().unwrap().last().unwrap()["requests"],
        json!([])
    );
    let number = send_calls(&dir.0, &mut peer, &parent, json!([sized(16 * 1024)]));
    let event = read_until(&mut peer, |v| {
        matches!(v["event"].as_str(), Some("request" | "failed" | "done"))
    });
    assert_eq!(event["state"], "waiting", "{event}");
    assert!(
        event.to_string().contains("Check the count") && event.to_string().contains("Use sample violet."),
        "{event}"
    );
    let answered = call(
        &mut person,
        json!({"op":"answer","thread":parent,"request":event["request"],"answer":"no"}),
    );
    assert_eq!(answered["reply"], "ok", "{answered}");
    let results = tool_results(&mut peer, &parent, number);
    assert!(results["replies"][0]["error"].is_string(), "{results}");
    assert_eq!(
        call(&mut person, json!({"op":"tasks","thread":parent}))["tasks"],
        json!([])
    );
    assert!(!dir.0.join("review-opened").exists());
    assert!(!dir.0.join("reviews").exists());
}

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
    assert_eq!(task["excerpt"], "Twelve pears");
    assert!(!task.to_string().contains("What was counted?"));
    assert!(!task.to_string().contains("sample contains"));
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
    assert!(
        refusal["message"].as_str().unwrap().contains("Check its mode"),
        "{refusal}"
    );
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
        if frame["event"] == "thread-changes"
            && frame["threads"]
                .as_array()
                .is_some_and(|ts| ts.iter().any(|t| t["thread"] == child))
        {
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
    check_activity(json!("waiting-for-results"));
    let older = call(&mut peer, json!({"op":"tasks","thread":parent,"before":i64::MAX}));
    assert_eq!(older["tasks"][0]["id"], receipt["task"]);
    assert!(older.get("parent_activity").is_none());
    let tasks = terminal(&["tasks", &parent]);
    assert!(
        tasks.contains("Parent waiting for results") && tasks.contains("Research · ") && tasks.contains(child),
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
    check_activity(json!("waiting-for-results"));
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
    let continued = terminal(&[
        "research",
        &parent,
        "5",
        "--harness",
        "fixture",
        "--model",
        "fixture",
        "--effort",
        "high",
        "--reuse-child",
        child,
        "--done-when",
        "Give the corrected total",
        "--stop-when",
        "The source disagrees",
        "Count again",
    ]);
    assert!(continued.contains(&format!("--resume {child}")), "{continued}");
    turn_events(&mut watcher, &parent, 6);
    let shown = terminal(&["--resume", child]);
    assert!(
        shown.contains("[Brief] > part 1")
            && shown.contains("Count again")
            && shown.contains("Give the corrected total")
            && shown.contains("The source disagrees"),
        "{shown}"
    );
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
        assert_eq!(entry["parent"]["activity"], "waiting-for-results");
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
        request["arguments"]["assignments"][0]["done_when"] = json!("Cite the source");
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
        event.to_string().contains("Check the count")
            && event.to_string().contains("Use sample violet.")
            && event.to_string().contains("Cite the source"),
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

fn another_assignment(parent: &str, child: &str, key: &str, brief: &str) -> Value {
    let mut request = review(parent, key, brief);
    request["op"] = json!("research");
    request["reuse_child"] = json!(child);
    request
}

#[test]
fn reassigning_a_child_requires_the_original_directory_even_if_the_path_is_unchanged() {
    let dir = TempDir::new();
    let project = dir.0.join("project");
    let saved = dir.0.join("saved");
    std::fs::create_dir(&project).unwrap();
    let (_lever, mut peer, parent) = review_parent_in(&dir.0, Vec::new(), &project);
    let first = call(&mut peer, research(&parent, "first"));
    let child = first["child"].as_str().unwrap();
    assert_eq!(review_ended(&mut peer, &first)["state"], "done");
    turn_events(&mut peer, &parent, 2);
    let request = another_assignment(&parent, child, "second", "Look again");
    std::fs::rename(&project, &saved).unwrap();
    std::fs::create_dir(&project).unwrap();
    assert_eq!(call(&mut peer, request.clone())["code"], "refused");
    std::fs::remove_dir(&project).unwrap();
    std::fs::rename(saved, project).unwrap();
    let next = call(&mut peer, request);
    assert_eq!(next["child"], child, "{next}");
    assert_eq!(review_ended(&mut peer, &next)["state"], "done");
}

#[test]
fn reassigning_an_idle_child_preserves_both_results_and_the_persons_turn_across_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = review_parent(&dir.0);
    let mut surface = handshake(&lever.surface);
    resume(&mut surface, &parent);
    std::fs::write(dir.0.join("finding"), "One pear").unwrap();
    let first = call(&mut peer, research(&parent, "first"));
    let child = first["child"].as_str().unwrap();
    let first_task = review_ended(&mut surface, &first);
    assert_eq!(first_task["state"], "done");
    turn_events(&mut surface, &parent, 2);
    std::fs::write(dir.0.join("finding"), "A personal reply").unwrap();
    let follow = call(&mut peer, json!({"op":"send","thread":child,"text":"My question"}));
    assert_eq!(follow["turn"], 2, "{follow}");
    assert_eq!(text_of(&turn_events(&mut peer, child, 2)), "A personal reply");
    std::fs::write(dir.0.join("finding"), "Two plums").unwrap();
    let request = another_assignment(&parent, child, "second", "Count again");
    let second = call(&mut peer, request.clone());
    assert_eq!(second["reply"], "research-accepted", "{second}");
    assert_eq!(second["child"], child);
    assert_ne!(second["task"], first["task"]);
    assert_ne!(second["group"], first["group"]);
    assert_eq!(call(&mut peer, request.clone()), second);
    let second_task = review_ended(&mut surface, &second);
    assert_eq!(second_task["state"], "done", "{second_task}");
    assert_eq!(second_task["child"], json!({"thread":child,"turn":3}));
    turn_events(&mut surface, &parent, 3);
    let mut fresh = request.clone();
    fresh.as_object_mut().unwrap().remove("reuse_child");
    assert_eq!(call(&mut peer, fresh)["code"], "invalid-request");
    let mut different = request.clone();
    different["reuse_child"] = json!("other");
    assert_eq!(call(&mut peer, different)["code"], "invalid-request");
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(call(&mut peer, request), second);
    let record = resume(&mut peer, &parent);
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0]["tasks"], json!([first_task, second_task]));
    for (turn, answer, other) in [
        (&turns[1], "One pear", "Two plums"),
        (&turns[2], "Two plums", "One pear"),
    ] {
        assert_eq!(turn["origin"], "task-result");
        let message = turn["message"].as_str().unwrap();
        assert!(message.contains(answer) && !message.contains(other) && !message.contains("A personal reply"));
    }
    let mut drawer = handshake(&lever.surface);
    let record = resume(&mut drawer, child);
    assert_eq!(record["parent"]["task"], second["task"]);
    assert_eq!(record["turns"][0]["answer"], "One pear");
    assert_eq!(record["turns"][0]["origin"], "assignment");
    assert_eq!(record["turns"][1]["answer"], "A personal reply");
    assert!(record["turns"][1].get("origin").is_none());
    assert_eq!(record["turns"][2]["answer"], "Two plums");
    assert_eq!(record["turns"][2]["origin"], "assignment");
    let list = call(&mut drawer, json!({"op":"list"}));
    let entries: Vec<_> = list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["thread"] == child)
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["parent"]["task"], second["task"]);
    let evidence = call(&mut drawer, json!({"op":"review-evidence","thread":child}));
    assert_eq!(evidence["evidence"]["assigned"]["turn"], 3, "{evidence}");
    assert_eq!(evidence["evidence"]["return_turn"], 3);
    let stale = json!({"op":"recheck","thread":child,"task":first["task"],"text":"Recheck an earlier task"});
    assert_eq!(call(&mut drawer, stale)["code"], "refused");
    let prompts = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
    assert_eq!(prompts.matches("Count again").count(), 1);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("review-sessions")).unwrap(),
        "thread/start\nthread/resume\nthread/resume\n"
    );
}

#[test]
fn a_stopped_child_is_not_reported_as_busy_after_restart() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = review_parent(&dir.0);
    let first = call(&mut peer, research(&parent, "first"));
    let child = first["child"].as_str().unwrap();
    assert_eq!(review_ended(&mut peer, &first)["state"], "done");
    turn_events(&mut peer, &parent, 2);
    assert_eq!(call(&mut peer, json!({"op":"stop","thread":child}))["reply"], "ok");
    let next = another_assignment(&parent, child, "next", "Count again");
    let before = call(&mut peer, next.clone());
    assert_eq!(before["code"], "refused", "{before}");
    assert!(!before["message"].as_str().unwrap().contains("busy"));
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let after = call(&mut peer, next);
    assert_eq!(after, before);
    assert_eq!(resume(&mut peer, child)["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn only_an_idle_matching_child_of_this_parent_can_take_more_research() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let mut first = review(&parent, "waiting", "part 1");
    first["op"] = json!("research");
    let receipt = call(&mut peer, first);
    let child = receipt["child"].as_str().unwrap();
    crate::common::wait_until("research starts", || dir.0.join("ready-1").exists());
    let next = another_assignment(&parent, child, "again", "Count again");
    let busy = call(&mut peer, next.clone());
    assert_eq!(busy["code"], "refused", "{busy}");
    assert!(busy["message"].as_str().unwrap().contains("Wait"), "{busy}");
    std::fs::write(dir.0.join("release-1"), "").unwrap();
    assert_eq!(review_ended(&mut watcher, &receipt)["state"], "done");
    turn_events(&mut watcher, &parent, 2);
    let (other, turn) = send(&mut peer, None, "Another parent");
    turn_events(&mut peer, &other, turn);
    for (owner, target) in [
        (other.as_str(), child),
        (&parent, other.as_str()),
        (&parent, "missing"),
        (&parent, &parent),
    ] {
        let request = another_assignment(owner, target, "again", "Count again");
        let reply = call(&mut peer, request);
        assert_eq!(reply["code"], "refused", "{reply}");
    }
    let mut invalid = next.clone();
    invalid["op"] = json!("review");
    assert_eq!(call(&mut peer, invalid)["code"], "invalid-request");
    for malformed in [Value::Null, json!(true), json!(" "), json!("a".repeat(129))] {
        let mut invalid = next.clone();
        invalid["reuse_child"] = malformed;
        assert_eq!(call(&mut peer, invalid)["code"], "invalid-request");
    }
    let db = rusqlite::Connection::open(lever.state.join("lever.sqlite")).unwrap();
    for (field, value) in [
        ("archived", "1"),
        ("waits_stopped", "1"),
        ("needs_history", "1"),
        ("mode", "'configured'"),
        ("model", "'different'"),
        ("effort", "'low'"),
        ("cwd", "'/different'"),
        ("session_instance", "'other'"),
        ("session_continuation_key", "NULL"),
        ("session_continuation_key", "'codex:invalid'"),
        ("harness_session_id", "NULL"),
    ] {
        let before: rusqlite::types::Value = db
            .query_row(&format!("SELECT {field} FROM threads WHERE id=?1"), [child], |r| {
                r.get(0)
            })
            .unwrap();
        db.execute(&format!("UPDATE threads SET {field}={value} WHERE id=?1"), [child])
            .unwrap();
        let reply = call(&mut peer, next.clone());
        assert_eq!(reply["code"], "refused", "{field} {reply}");
        db.execute(
            &format!("UPDATE threads SET {field}=?2 WHERE id=?1"),
            rusqlite::params![child, before],
        )
        .unwrap();
    }
    db.execute_batch("CREATE TRIGGER no_assignment BEFORE INSERT ON tasks BEGIN SELECT RAISE(ABORT,'full'); END;")
        .unwrap();
    let failed = call(&mut peer, next.clone());
    assert_eq!(failed["code"], "storage-error", "{failed}");
    db.execute_batch("DROP TRIGGER no_assignment").unwrap();
    assert_eq!(resume(&mut peer, child)["turns"].as_array().unwrap().len(), 1);
    assert_eq!(
        call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        !std::fs::read_to_string(dir.0.join("reviews"))
            .unwrap()
            .contains("Count again")
    );
    let second = call(&mut peer, next);
    assert_eq!(second["child"], child, "{second}");
    assert_eq!(review_ended(&mut watcher, &second)["state"], "done");
    turn_events(&mut watcher, &parent, 3);
    let fresh = call(&mut peer, research(&parent, "fresh"));
    assert_ne!(fresh["child"], child);
    assert_eq!(review_ended(&mut watcher, &fresh)["state"], "done");
    turn_events(&mut watcher, &parent, 4);
    let independent = call(&mut peer, review(&parent, "review", "Check it independently"));
    assert_ne!(independent["child"], child);
    assert_ne!(independent["child"], fresh["child"]);
    assert_eq!(review_ended(&mut watcher, &independent)["state"], "done");
}

#[test]
fn promoting_a_reused_child_requires_its_latest_task_and_updates_every_live_link() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = review_parent(&dir.0);
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &parent);
    let first = call(&mut peer, research(&parent, "one"));
    let child = first["child"].as_str().unwrap();
    let mut original = review_ended(&mut watcher, &first);
    turn_events(&mut watcher, &parent, 2);
    let next = another_assignment(&parent, child, "two", "part 2");
    let second = call(&mut peer, next.clone());
    assert_eq!(second["child"], child);
    crate::common::wait_until("second task starts", || dir.0.join("ready-2").exists());
    let promote = |receipt: &Value| json!({"op":"promote","thread":child,"task":receipt["task"]});
    assert_eq!(call(&mut peer, promote(&first))["code"], "refused");
    assert_eq!(call(&mut peer, promote(&second))["reply"], "ok");
    original["independent"] = json!(true);
    let update = |watcher: &mut UnixStream| {
        read_until(watcher, |e| e["event"] == "task" && e["task"]["independent"] == true)["task"].clone()
    };
    assert_eq!(update(&mut watcher), original);
    assert_eq!(update(&mut watcher)["id"], second["task"]);
    assert_eq!(call(&mut peer, next.clone()), second);
    std::fs::write(dir.0.join("release-2"), "").unwrap();
    let latest = review_ended(&mut watcher, &second);
    assert_eq!(latest["child"]["turn"], 2);
    assert_eq!(latest["state"], "done");
    turn_events(&mut watcher, &parent, 3);
    let third = another_assignment(&parent, child, "three", "Do not send");
    assert_eq!(call(&mut peer, third.clone())["code"], "refused");
    lever.kill_and_wait();
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let source = resume(&mut peer, child)["parent"].clone();
    assert_eq!(source["task"], second["task"]);
    assert_eq!(source["independent"], true);
    assert_eq!(call(&mut peer, next), second);
    assert_eq!(call(&mut peer, third)["code"], "refused");
    let record = resume(&mut peer, &parent);
    assert_eq!(record["turns"][0]["tasks"], json!([original, latest]));
    assert_eq!(record["turns"].as_array().unwrap().len(), 3);
    assert_eq!(resume(&mut peer, child)["turns"].as_array().unwrap().len(), 2);
}

#[test]
fn the_bridge_reads_each_assigned_answer_by_task_and_deletion_clears_every_link() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = review_parent(&dir.0);
    std::fs::write(dir.0.join("finding"), "Original finding").unwrap();
    let first = call(&mut peer, research(&parent, "first"));
    let child = first["child"].as_str().unwrap();
    assert_eq!(review_ended(&mut peer, &first)["state"], "done");
    turn_events(&mut peer, &parent, 2);
    let mut request = bridge_assignment("next", "Find the label");
    request["arguments"]["research"] = json!({"reuse_child":child});
    request["arguments"]["assignments"][0]["done_when"] = json!("Identify the second label");
    let mut invalid = request.clone();
    invalid["arguments"]["research"]["reuse_child"] = Value::Null;
    let mut fresh = request.clone();
    fresh["arguments"]["research"] = json!({});
    std::fs::write(dir.0.join("finding"), "Later finding").unwrap();
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([invalid, request, request, fresh]));
    let results = tool_results(&mut peer, &parent, turn);
    let replies = &results["replies"];
    assert!(replies[0]["error"].is_string(), "{replies}");
    let second = &replies[1];
    assert_eq!(second["child"], child, "{replies}");
    assert_eq!(second, &replies[2]);
    assert!(replies[3]["error"].is_string(), "{replies}");
    turn_events(&mut peer, &parent, turn + 1);
    let read = |task: &Value| json!({"name":"task_result","arguments":{"task":task["task"]}});
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([read(&first), read(second)]));
    let results = tool_results(&mut peer, &parent, turn);
    assert!(results["replies"][0].get("conditions").is_none());
    assert_eq!(
        results["replies"][1]["conditions"],
        json!({"done_when":"Identify the second label"})
    );
    for (index, answer) in ["Original finding", "Later finding"].iter().enumerate() {
        let result = &results["replies"][index];
        assert_eq!(result["answer"], *answer, "{result}");
        assert_eq!(result["child"], json!({"thread":child,"turn":index+1}));
    }
    let mut watcher = handshake(&lever.surface);
    resume(&mut watcher, &parent);
    assert_eq!(
        call(&mut peer, json!({"op":"delete","thread":child}))["reply"],
        "deleted"
    );
    for receipt in [&first, second] {
        let update = review_ended(&mut watcher, receipt);
        assert!(update["child"].is_null(), "{update}");
    }
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([read(second)]));
    let deleted = tool_results(&mut peer, &parent, turn);
    assert!(!deleted.to_string().contains("Identify the second label"));
    let page = call(&mut peer, json!({"op":"tasks","thread":parent}));
    let tasks = page["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(
        tasks
            .iter()
            .all(|task| task["child"].is_null() && task["state"] == "done")
    );
    let retry = call(&mut peer, research(&parent, "first"));
    assert_eq!(retry["task"], first["task"]);
    assert!(retry["child"].is_null());
}

#[test]
fn an_unavailable_session_keeps_the_earlier_result_without_sending_the_next_brief() {
    for marker in ["busy", "different-id", "different-effort", "workspace"] {
        let dir = TempDir::new();
        let (_lever, mut peer, parent) = review_parent(&dir.0);
        let first = call(&mut peer, research(&parent, "first"));
        let child = first["child"].as_str().unwrap();
        let saved = review_ended(&mut peer, &first);
        turn_events(&mut peer, &parent, 2);
        std::fs::write(dir.0.join(marker), "another").unwrap();
        let next = another_assignment(&parent, child, "next", "Withheld brief");
        let receipt = call(&mut peer, next.clone());
        assert_eq!(receipt["child"], child, "{marker} {receipt}");
        let failed = review_ended(&mut peer, &receipt);
        assert_eq!(failed["state"], "failed", "{marker} {failed}");
        assert_eq!(call(&mut peer, next), receipt);
        let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}));
        assert_eq!(tasks["tasks"], json!([failed, saved]));
        let prompts = std::fs::read_to_string(dir.0.join("reviews")).unwrap();
        assert!(!prompts.contains("Withheld brief"), "{marker} {prompts}");
        let sessions = std::fs::read_to_string(dir.0.join("review-sessions")).unwrap();
        assert_eq!(sessions.matches("thread/start").count(), 1, "{marker} {sessions}");
    }
}

#[test]
fn a_v22_child_keeps_its_receipt_and_can_be_reassigned_after_upgrading() {
    let dir = TempDir::new();
    let (mut lever, mut peer, parent) = review_parent(&dir.0);
    let request = research(&parent, "original");
    let first = call(&mut peer, request.clone());
    let child = first["child"].as_str().unwrap();
    let mut original = review_ended(&mut peer, &first);
    if let Some(obj) = original.as_object_mut() {
        obj.remove("at");
        obj.remove("order");
    }
    turn_events(&mut peer, &parent, 2);
    let db = lever.state.join("lever.sqlite");
    lever.kill_and_wait();
    let old = rusqlite::Connection::open(&db).unwrap();
    old.execute_batch(
        "UPDATE threads SET review_tools=(SELECT limited_to FROM tasks WHERE child_thread=threads.id);
         ALTER TABLE promotions DROP COLUMN limited_to;
         DROP INDEX tasks_with_parent_access;
         UPDATE meta SET value='22' WHERE key='schema_version';
         ALTER TABLE threads DROP COLUMN access_session_id;
         ALTER TABLE task_groups DROP COLUMN folder_id;
         UPDATE turns SET origin=NULL WHERE thread_id IN (SELECT child_thread FROM tasks);
         ALTER TABLE tasks RENAME TO saved_assignments;
         CREATE TABLE IF NOT EXISTS tasks (
             id TEXT PRIMARY KEY NOT NULL,
             group_id TEXT NOT NULL REFERENCES task_groups(id) ON DELETE CASCADE,
             position INTEGER NOT NULL CHECK (position BETWEEN 0 AND 2),
             instance TEXT NOT NULL,
             model TEXT NOT NULL,
             effort TEXT,
             cwd TEXT NOT NULL,
             access TEXT NOT NULL,
             state TEXT NOT NULL CHECK (state IN ('starting','working','done','failed','stopped','interrupted','refused')),
             created_at INTEGER NOT NULL,
             ended_at INTEGER,
             error TEXT,
             child_thread TEXT UNIQUE,
             child_turn INTEGER,
             FOREIGN KEY(child_thread, child_turn) REFERENCES turns(thread_id, turn_number) ON DELETE SET NULL,
             UNIQUE(group_id, position),
             CHECK ((child_thread IS NULL) = (child_turn IS NULL)),
             CHECK (state <> 'refused' OR child_thread IS NULL),
             CHECK ((state IN ('starting','working')) = (ended_at IS NULL))
         );
         ALTER TABLE tasks ADD COLUMN purpose TEXT;
         ALTER TABLE tasks ADD COLUMN stop_scope TEXT CHECK(stop_scope IN ('thread','task'));
         INSERT INTO tasks SELECT id,group_id,position,instance,model,effort,cwd,access,state,created_at,ended_at,error,child_thread,child_turn,purpose,stop_scope FROM saved_assignments;
         DROP TABLE saved_assignments;
         CREATE INDEX active_tasks ON tasks(group_id) WHERE ended_at IS NULL;",
    )
    .unwrap();
    drop(old);
    let lever = start(&dir.0);
    let mut peer = handshake(&lever.person);
    assert_eq!(call(&mut peer, request), first);
    assert_eq!(resume(&mut peer, child)["turns"][0]["origin"], "assignment");
    assert_eq!(resume(&mut peer, &parent)["turns"][0]["tasks"], json!([original]));
    call(&mut peer, json!({"op":"instances"}));
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":"/tmp"}));
    let request = another_assignment(&parent, child, "again", "Find more");
    assert_eq!(call(&mut peer, request.clone())["code"], "refused");
    let sent = call(
        &mut peer,
        json!({"op":"send","thread":parent,"text":"Confirm this session"}),
    );
    assert_eq!(sent["turn"], 3, "{sent}");
    assert_eq!(text_of(&turn_events(&mut peer, &parent, 3)), "answered");
    let next = call(&mut peer, request);
    assert_eq!(next["child"], child, "{next}");
    assert_eq!(review_ended(&mut peer, &next)["child"]["turn"], 2);
    turn_events(&mut peer, &parent, 4);
    let read = |task: &Value| json!({"name":"task_result","arguments":{"task":task["task"]}});
    let n = send_calls(&dir.0, &mut peer, &parent, json!([read(&first), read(&next)]));
    let results = tool_results(&mut peer, &parent, n);
    assert!(results["replies"][0]["error"].is_string(), "{results}");
    assert_eq!(results["replies"][1]["id"], next["task"], "{results}");
    let db = rusqlite::Connection::open(db).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

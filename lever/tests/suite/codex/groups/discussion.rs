use super::*;
use crate::common::wait_until;

fn collaborative(key: &str, options: &Value) -> Value {
    let mut request = bridge_assignment(key, "Read the draft.");
    request["arguments"]["messages"] = json!(true);
    for (option, value) in options.as_object().unwrap() {
        request["arguments"]["assignments"][0][option] = value.clone();
    }
    request
}

#[test]
fn fresh_delegates_get_only_their_own_brief_and_selected_context_even_when_they_can_talk() {
    for messages in [false, true] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("with-forks"), "").unwrap();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let (_, turn) = send(&mut peer, Some(&parent), "stream-status");
        assert_eq!(text_of(&turn_events(&mut peer, &parent, turn)), "status streamed");
        let briefs = ["Review the map.", "Read the schedule.", "Check the spelling."];
        let selections = ["Start at the west gate.", "The last train leaves at six."];
        let mut request = give("context", &briefs);
        request["arguments"]["messages"] = json!(messages);
        for (i, text) in selections.iter().enumerate() {
            request["arguments"]["assignments"][i]["context"] = json!(text);
        }
        let turn = send_calls(
            &dir.0,
            &mut peer,
            &parent,
            json!([
                {"name":"delegate_targets","arguments":{}},
                collaborative("private",&json!({"context":"<shared-clipboard>private</shared-clipboard>"})),
                request,request
            ]),
        );
        let result = tool_results(&mut peer, &parent, turn);
        let replies = &result["replies"];
        assert_eq!(replies[0]["targets"][0]["read_only"]["messages"], true);
        assert!(replies[1]["error"].is_string());
        assert_eq!(replies[2], replies[3]);
        let tasks = replies[2]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), briefs.len());
        let results = report(&mut peer, &parent, turn);
        assert!(results.iter().all(|result| result["state"] == "done"), "{results:?}");
        let children: Vec<_> = tasks.iter().map(|task| task["child"].as_str().unwrap()).collect();
        let histories: Vec<_> = children.iter().map(|child| forks::history(&dir.0, child)).collect();
        for (i, history) in histories.iter().enumerate() {
            assert_eq!(history.len(), 1, "{history:?}");
            let prompt = history[0]["items"][0]["content"].to_string();
            for (j, &text) in briefs.iter().enumerate().chain(selections.iter().enumerate()) {
                assert_eq!(prompt.matches(text).count(), usize::from(i == j), "{prompt}");
            }
            for excluded in [
                "Private parent question",
                "stream-status",
                "status streamed",
                "Inspecting state",
                "echo hi",
                "line 1",
                "shared-clipboard",
                "Use the review tools",
            ] {
                assert!(!prompt.contains(excluded), "{prompt}");
            }
        }
        let count: i64 = store(&lever)
            .query_row("SELECT COUNT(*) FROM task_groups", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let child = children[0];
        let mut changed = bridge_assignment("different", "Read");
        changed["arguments"]["messages"] = json!(!messages);
        changed["arguments"]["assignments"][0]["continue_child"] = json!(child);
        let mut reuse = collaborative("again", &json!({"continue_child":child}));
        reuse["arguments"]["messages"] = json!(messages);
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([changed, reuse]));
        let result = tool_results(&mut peer, &parent, turn);
        let replies = &result["replies"];
        assert!(replies[0]["error"].is_string(), "{replies}");
        assert_eq!(replies[1]["tasks"][0]["child"], child, "{replies}");
        assert_eq!(text_of(&turn_events(&mut peer, &parent, turn + 1)), "answered");
        let continued = forks::history(&dir.0, child);
        assert_eq!(continued.len(), 2);
        assert_eq!(continued[0], histories[0][0]);
        assert!(
            continued[1]["items"][0]["content"]
                .to_string()
                .contains("Read the draft.")
        );
        assert_eq!(resume(&mut peer, child)["turns"].as_array().unwrap().len(), 2);
        for (child, history) in children.iter().zip(histories).skip(1) {
            assert_eq!(forks::history(&dir.0, child), history);
        }
    }
}

#[test]
fn independent_delegates_cannot_gain_a_discussion_on_a_follow_up_or_another_parents_authority() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let n = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([give("blind", &["Private review", "Private review"])]),
    );
    let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n + 1)), "answered");
    for task in receipt["tasks"].as_array().unwrap() {
        let child = task["child"].as_str().unwrap();
        assert_eq!(resume(&mut peer, child)["turns"][0]["message"], "Private review");
    }
    let first = &receipt["tasks"][0]["child"];
    let turn = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            collaborative("new",&json!({"continue_child":first})),
            {"name":"task_messages","arguments":{"group":receipt["group"]}},
            {"name":"task_message","arguments":{"group":receipt["group"],"key":"note","to":first,"text":"Compare."}}
        ]),
    );
    let replies = tool_results(&mut peer, &parent, turn);
    assert!(
        replies["replies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["error"].is_string()),
        "{replies}"
    );
    assert_eq!(
        store(&lever)
            .query_row("SELECT COUNT(*) FROM task_discussions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn a_collaborator_waits_for_its_bridge_to_start_and_fails_if_the_bridge_does() {
    for order in ["before", "after", "failed"] {
        let dir = TempDir::new();
        let (lever, mut peer, parent) = delegate_parent(&dir.0);
        let mut watcher = handshake(&lever.person);
        resume(&mut watcher, &parent);
        std::fs::write(dir.0.join("slow-bridge"), order).unwrap();
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([collaborative("slow", &json!({}))]));
        let receipt = tool_results(&mut peer, &parent, turn)["replies"][0]["tasks"][0].clone();
        let child = receipt["child"].as_str().unwrap();
        if order != "before" {
            wait_until("the bridge to be starting", || dir.0.join("bridge-starting").exists());
            std::thread::sleep(std::time::Duration::from_millis(200));
            let record = resume(&mut peer, child);
            assert_eq!(record["turns"][0]["state"], "working", "{order} {record}");
            assert!(!dir.0.join("reviews").exists());
            std::fs::write(dir.0.join("start-bridge"), "").unwrap();
        }
        let task = task_ended(&mut watcher, &receipt);
        if order == "failed" {
            assert_eq!(task["state"], "failed", "{task}");
            assert!(task["error"].as_str().unwrap().contains("Lever’s task tools"), "{task}");
            assert!(!dir.0.join("reviews").exists());
        } else {
            assert_eq!(task["state"], "done", "{order} {task}");
        }
    }
}

#[test]
fn an_unexpected_tool_withholds_the_brief_from_a_collaborator() {
    let dir = TempDir::new();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    std::fs::write(dir.0.join("extra-task-tool"), "").unwrap();
    let mut watcher = handshake(&lever.person);
    resume(&mut watcher, &parent);
    let turn = send_calls(&dir.0, &mut peer, &parent, json!([collaborative("refuse", &json!({}))]));
    let receipt = tool_results(&mut peer, &parent, turn)["replies"][0]["tasks"][0].clone();
    let task = task_ended(&mut watcher, &receipt);
    assert_eq!(task["state"], "failed", "{task}");
    assert!(task["error"].as_str().unwrap().contains("Lever’s task tools"), "{task}");
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn terminal_keeps_the_group_discussion_apart_from_the_persons_decision() {
    for access in [["parent", "parent"], ["parent", "commands"], ["commands", "commands"]] {
        discuss_the_draft(access);
    }
}

fn discuss_the_draft([draft, examples]: [&str; 2]) {
    let dir = TempDir::new();
    let assignment = |brief: &str, purpose: &str, access: &str| json!({"instance":"fixture","model":"fixture","effort":"high","brief":brief,"purpose":purpose,"access":access});
    let request = json!({"key":"draft","purpose":"Review the draft","report":"group","messages":true,"assignments":[
        assignment("Check the draft.", "Draft", draft),
        assignment("Count the examples.", "Examples", examples)
    ]});
    std::fs::write(dir.0.join("discussion"), request.to_string()).unwrap();
    let (lever, mut peer, parent) = delegate_parent(&dir.0);
    let (_, n) = send(&mut peer, Some(&parent), "Discuss the draft");
    assert_eq!(
        text_of(&turn_events(&mut peer, &parent, n)),
        "The collaborators are checking the draft."
    );
    let heard: i64 = store(&lever)
        .query_row("SELECT heard_turn FROM task_groups", [], |row| row.get(0))
        .unwrap();
    assert_eq!(heard as u64, n);
    let mut page = Value::Null;
    crate::common::wait_until("the decision in Draft", || {
        page = call(&mut peer, json!({"op":"tasks","thread":parent}));
        page["tasks"][0]["waiting"] == true
    });
    let child = page["tasks"][0]["child"]["thread"].as_str().unwrap();
    let listed = recovery::terminal(&dir.0, &lever, &["tasks", &parent], "", true);
    for label in ["Waiting for you", "crowbar-agent stop-group"] {
        assert!(listed.contains(label), "{label} missing from {listed}");
    }
    assert!(!listed.contains("Which draft may I quote?"));
    let from_child = recovery::terminal(&dir.0, &lever, &["tasks", child], "", true);
    assert!(
        from_child.contains(&parent) && !from_child.contains("Which section"),
        "{from_child}"
    );
    let deciding = recovery::terminal(&dir.0, &lever, &["--resume", child], "", true);
    for line in [&parent, "Which draft may I quote?", "Published draft", "Neither"] {
        assert!(deciding.contains(line), "{line} missing from {deciding}");
    }
    assert!(!deciding.contains("Which section needs a check?"));
    let waiting = recovery::terminal(&dir.0, &lever, &["--resume", &parent], "", true);
    assert!(waiting.contains("Waiting for you"), "{waiting}");
    assert!(!waiting.contains("Which draft may I quote?"));
    let mut drawer = handshake(&lever.surface);
    let record = resume(&mut drawer, child);
    let request = &record["turns"][0]["requests"][0];
    assert_eq!(
        call(
            &mut drawer,
            json!({"op":"answer","thread":child, "request":request["request"],"answer":"reply","responses":{"draft":"choice-1"}})
        )["reply"],
        "ok"
    );
    assert_eq!(text_of(&turn_events(&mut peer, &parent, n + 1)), "answered");
    let resumed = recovery::terminal(&dir.0, &lever, &["--resume", &parent], "", true);
    for line in [
        "Question for parent · Draft",
        "Parent’s answer to Draft",
        "Direct · Draft to Examples",
        "Group · Examples · Relayed from Draft",
        "Which section needs a check?",
        "Check the recovery section.",
        "How many recovery examples are there?",
        "Both examples are covered.",
    ] {
        for text in [&listed, &waiting, &resumed] {
            assert_eq!(text.matches(line).count(), 1, "{line} in {text}");
        }
    }
}

#[test]
fn resumed_members_and_the_parent_talk_while_the_report_waits_for_a_member_that_cannot_resume() {
    for report in ["each", "group"] {
        let dir = TempDir::new();
        let (mut lever, mut peer, parent) = delegate_parent(&dir.0);
        let hold = dir.0.join("hold-review");
        std::fs::write(&hold, "").unwrap();
        let assignment = |brief: &str, purpose: &str, access: &str| json!({"instance":"fixture","model":"fixture","effort":"high","brief":brief,"purpose":purpose,"access":access});
        let request = json!({"key":"draft","report":report,"messages":true,"assignments":[
            assignment("wait", "Edits", "parent"),
            assignment("Check the draft.", "Draft", "commands"),
            assignment("Count the examples.", "Examples", "commands")
        ]});
        let turn = send_calls(
            &dir.0,
            &mut peer,
            &parent,
            json!([{"name":"delegate","arguments":request}]),
        );
        let receipt = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
        wait_until("every member to work", || {
            dir.0.join("checking-review").exists()
                && std::fs::read_to_string(dir.0.join("briefs")).is_ok_and(|briefs| briefs.contains("wait"))
        });

        let (lever, mut peer) = recovery::restart(&dir.0, &mut lever);
        let held = recovery::tasks(&mut peer, &parent);
        let states = |tasks: &Value| {
            let state = |task: &Value| task["recovery"]["state"].as_str().unwrap().to_owned();
            tasks.as_array().unwrap().iter().map(state).collect::<Vec<_>>()
        };
        assert_eq!(states(&held), ["held", "unsent", "unsent"], "{held}");
        let resume_both = recovery::decision(&parent, &held[1], json!({"kind":"resume-remaining"}));
        assert_eq!(call(&mut peer, resume_both)["reply"], "ok");
        let working = recovery::tasks(&mut peer, &parent);
        assert_eq!(states(&working), ["held", "resumed", "resumed"], "{report} {working}");
        expect_delivery(&store(&lever), "held");
        let listed = recovery::terminal(&dir.0, &lever, &["tasks", &parent], "", true);
        assert_eq!(listed.matches(" · Resumed").count(), 2, "{listed}");
        assert_eq!(listed.matches(" · Report on hold").count(), 1, "{listed}");

        let group = receipt["group"].as_str().unwrap();
        std::fs::write(dir.0.join("discussion-group"), group).unwrap();
        let (_, turn) = send(&mut peer, Some(&parent), "Answer the draft");
        std::fs::remove_file(&hold).unwrap();
        assert_eq!(
            text_of(&turn_events(&mut peer, &parent, turn)),
            "The collaborators are checking the draft.",
            "{report}"
        );
        wait_until("the count of the examples", || {
            recovery::tasks(&mut peer, &parent)[2]["state"] == "done"
        });
        let after = recovery::tasks(&mut peer, &parent);
        assert_eq!(after[2]["recovery"]["state"] == "held", report == "group", "{after}");
        assert_eq!(
            after[0]["discussion"]["messages"].as_array().unwrap().len(),
            4,
            "{after}"
        );
        let stop = json!({"op":"stop-group","thread":parent,"group":group});
        assert_eq!(call(&mut peer, stop)["reply"], "ok");
        let read = json!({"name":"task_messages","arguments":{"group":group}});
        let turn = send_calls(&dir.0, &mut peer, &parent, json!([read]));
        let page = tool_results(&mut peer, &parent, turn)["replies"][0].clone();
        assert_eq!((&page["open"], &page["members"]), (&json!(false), &json!([])), "{page}");
    }
}

#[test]
fn collaboration_keeps_the_required_access_when_starting_and_reusing_a_child() {
    let dir = TempDir::new();
    let (_lever, mut peer, parent) = delegate_parent(&dir.0);
    let with = |key: &str, access: &str, options: Value| {
        let mut request = collaborative(key, &options);
        request["arguments"]["assignments"][0]["access"] = json!(access);
        request
    };
    let turn = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            with("files", "files-only", json!({})),
            with("commands", "commands", json!({}))
        ]),
    );
    let result = tool_results(&mut peer, &parent, turn);
    let replies = &result["replies"];
    assert!(replies[0]["error"].is_string(), "{replies}");
    let child = replies[1]["tasks"][0]["child"].as_str().unwrap();
    assert_eq!(text_of(&turn_events(&mut peer, &parent, turn + 1)), "answered");
    let turn = send_calls(
        &dir.0,
        &mut peer,
        &parent,
        json!([
            with("less", "files-only", json!({"continue_child":child})),
            with("same", "commands", json!({"continue_child":child}))
        ]),
    );
    let result = tool_results(&mut peer, &parent, turn);
    let replies = &result["replies"];
    assert!(replies[0]["error"].is_string(), "{replies}");
    assert_eq!(replies[1]["tasks"][0]["child"], child, "{replies}");
    let tasks = call(&mut peer, json!({"op":"tasks","thread":parent}))["tasks"].clone();
    for task in tasks.as_array().unwrap() {
        assert_eq!(task["access"], "commands", "{tasks}");
        assert!(task["discussion"].is_object(), "{tasks}");
    }
}

use super::*;

const QUESTION: &str = "Which section needs a check?";

#[test]
fn goal_handoff_relay_a_parent_cannot_send_a_later_lookup_to_its_read_only_group() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    plan(
        &dir.0,
        "reviewer",
        json!({"after":"read-now","calls":[read(0),read(1)]}),
    );
    let mut request = messages("review", &["Follow plan reviewer"]);
    request["arguments"]["assignments"][0]["access"] = json!("commands");
    let mut earlier = post("start", ORDINARY);
    let mut quote = post("quote", ENTRY);
    earlier["arguments"]["group"] = json!("receipt");
    quote["arguments"]["group"] = json!("receipt");
    fs::write(
        dir.0.join("tool-calls"),
        json!([
            request, earlier, {"name":"find_notes","arguments":{}}, quote, quote
        ])
        .to_string(),
    )
    .unwrap();
    let turn = project.linked("read", "Use the review tools");
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    let task = &replies[0]["tasks"][0];
    assert!(task["child"].is_string(), "{result}");
    assert_eq!(replies[1]["text"], ORDINARY, "{result}");
    assert_eq!(replies[2]["notes"][0]["text"], ENTRY);
    assert_eq!(replies[3], replies[4], "{result}");
    if replies[3]["error"].is_string() {
        explains_missing_note(&replies[3]["error"]);
    } else {
        assert_eq!(replies[3]["id"], 2, "{result}");
    }
    fs::write(dir.0.join("read-now"), "").unwrap();
    let pages = child_replies(&project, task);
    assert_eq!(pages[0]["messages"][0], replies[1], "{pages}");
    assert_eq!(pages[1]["group"], replies[0]["group"]);
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results[0]["id"], task["task"]);
    atlas.private(&format!("{pages} {results:?}"));
}

fn answer(access: &str, from_note: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let ask = json!({"name":"task_message","arguments":{
        "key":"ask","kind":"question","to":"parent","text":QUESTION
    }});
    let mut wait = read(1);
    wait["arguments"]["wait_ms"] = json!(10000);
    plan(&dir.0, "ask", json!({"after":"ask-now","calls":[ask,wait,read(1)]}));
    let mut request = messages("question", &["Follow plan ask"]);
    request["arguments"]["assignments"][0]["access"] = json!(access);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let task = &receipt["tasks"][0];
    let group = &receipt["group"];
    let child = task["child"].as_str().unwrap_or_else(|| panic!("{receipt}"));
    let mut calls = vec![json!({"name":"task_messages","arguments":{"group":group,"wait_ms":10000}})];
    if from_note {
        calls.push(json!({"name":"find_notes","arguments":{}}));
    }
    let text = if from_note { ENTRY } else { CHECKED };
    calls.push(json!({"name":"task_message","arguments":{
        "group":group,"kind":"answer","key":"answer","to":child,"reply_to":1,"text":text
    }}));
    fs::write(dir.0.join("tool-calls"), json!(calls).to_string()).unwrap();
    let turn = project.linked("answer", "Use the review tools");
    fs::write(dir.0.join("ask-now"), "").unwrap();
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = result["replies"].as_array().unwrap();
    let question = &replies[0]["messages"][0];
    assert_eq!(question["id"], 1, "{result}");
    assert_eq!(question["kind"], "question");
    assert_eq!(question["text"], QUESTION);
    assert_eq!(question["sender"]["thread"], child);
    if from_note {
        assert_eq!(replies[1]["notes"][0]["text"], ENTRY, "{result}");
    }
    let sent = replies.last().unwrap();
    let mut last = turn;
    if sent["error"].is_string() {
        assert!(from_note && access == "commands", "{result}");
        explains_missing_note(&sent["error"]);
        let mut notice = post("continue", ORDINARY);
        notice["arguments"]["group"] = group.clone();
        last = send_calls(&dir.0, &mut project.peer, &project.parent, json!([notice]));
        let result = tool_results(&mut project.peer, &project.parent, last);
        assert_eq!(result["replies"][0]["text"], ORDINARY, "{result}");
    } else {
        assert_eq!(sent["kind"], "answer", "{result}");
        assert_eq!(sent["reply_to"], 1);
        assert_eq!(sent["to"], child);
    }
    let child_pages = child_replies(&project, task);
    assert_eq!(child_pages[0], *question);
    let results = report(&mut project.peer, &project.parent, last);
    assert_eq!(results[0]["id"], task["task"]);
    for page in [&child_pages[1], &child_pages[2]] {
        assert_eq!(page["group"], *group, "{page}");
        let messages = page["messages"].as_array().unwrap();
        assert!(messages.iter().all(|m| m["id"].as_u64().unwrap() > 1));
        if from_note && access == "commands" {
            atlas.private(&page.to_string());
            atlas.private(&results[0].to_string());
        } else {
            assert_eq!(messages.as_slice(), std::slice::from_ref(sent));
            assert_eq!(sent["text"], text);
        }
    }
}

#[test]
fn goal_handoff_relay_a_waiting_read_only_child_does_not_get_a_note_in_the_parents_answer() {
    answer("commands", true);
}

#[test]
fn goal_handoff_relay_a_waiting_read_only_child_gets_the_parents_ordinary_answer() {
    answer("commands", false);
}

#[test]
fn goal_handoff_relay_a_waiting_child_with_access_gets_the_parents_current_note() {
    answer("parent", true);
}

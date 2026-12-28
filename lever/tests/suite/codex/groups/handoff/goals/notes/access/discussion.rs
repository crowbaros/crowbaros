use super::*;

mod replies;

const ORDINARY: &str = "The proof is ready for review.";
const CHECKED: &str = "I checked the paper.";

fn messages(key: &str, briefs: &[&str]) -> Value {
    let mut request = parent_access(key, briefs);
    request["arguments"]["messages"] = json!(true);
    request
}

fn post(key: &str, text: &str) -> Value {
    json!({"name":"task_message","arguments":{"key":key,"to":"group","text":text}})
}

fn read(after: u64) -> Value {
    json!({"name":"task_messages","arguments":{"after":after}})
}

fn writer(dir: &Path) {
    plan(
        dir,
        "writer",
        json!({"calls":[
            post("review", ORDINARY),
            {"name":"find_notes","arguments":{}},
            post("quote", ENTRY)
        ]}),
    );
}

fn child_replies(project: &Project, task: &Value) -> Value {
    let child = task["child"].as_str().unwrap_or_else(|| panic!("{task}"));
    let answer = finished_answer(project, child, 1);
    let result: Value = serde_json::from_str(&answer).unwrap_or_else(|_| panic!("{answer}"));
    result["replies"].clone()
}

fn saved_message(project: &Project, task: &Value, atlas: &Atlas) -> Value {
    let replies = child_replies(project, task);
    assert_eq!(replies[0]["id"], 1, "{replies}");
    assert_eq!(replies[0]["text"], ORDINARY);
    assert_eq!(replies[1]["notes"][0]["text"], ENTRY, "{replies}");
    assert!(!replies[1].to_string().contains(&atlas.note));
    replies[2].clone()
}

fn group_pages(project: &mut Project, dir: &Path, group: &Value) -> Value {
    let pages = [0, 1, 2].map(|after| {
        let mut request = read(after);
        request["arguments"]["group"] = group.clone();
        request
    });
    let turn = send_calls(dir, &mut project.peer, &project.parent, json!(pages));
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    for (after, page) in replies.as_array().unwrap().iter().enumerate() {
        assert_eq!(page["group"], *group, "{result}");
        assert!(
            page["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["id"].as_u64().unwrap() > after as u64),
            "{page}"
        );
    }
    assert_eq!(replies[0]["messages"][0]["text"], ORDINARY, "{result}");
    replies.clone()
}

fn sibling(access: &str, passage: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, passage);
    writer(&dir.0);
    plan(
        &dir.0,
        "reviewer",
        json!({"after":"read-now","calls":[read(0),read(1),read(2)]}),
    );
    let mut request = messages("read", &["Follow plan writer", "Follow plan reviewer"]);
    request["arguments"]["assignments"][1]["access"] = json!(access);
    let (turn, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    let sent = saved_message(&project, &tasks[0], &atlas);
    fs::write(dir.0.join("read-now"), "").unwrap();
    let pages = child_replies(&project, &tasks[1]);
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 2);
    let first = &pages[0]["messages"][0];
    assert_eq!(first["sender"]["thread"], tasks[0]["child"], "{pages}");
    assert_eq!(first["id"], 1);
    assert_eq!(first["text"], ORDINARY);
    for (after, page) in pages.as_array().unwrap().iter().enumerate() {
        assert_eq!(page["group"], receipt["group"], "{page}");
        assert!(
            page["messages"]
                .as_array()
                .unwrap()
                .iter()
                .all(|m| m["id"].as_u64().unwrap() > after as u64)
        );
    }
    if access == "parent" && !passage {
        assert_eq!(sent["id"], 2, "{sent}");
        assert_eq!(pages[0]["messages"][1]["text"], ENTRY, "{pages}");
        assert_eq!(pages[1]["messages"][0], sent);
        assert!(results[1]["answer"].as_str().unwrap().contains(ENTRY), "{results:?}");
    } else {
        if sent["error"].is_string() {
            explains_missing_note(&sent["error"]);
        } else {
            assert_eq!(sent["id"], 2, "{sent}");
        }
        atlas.private(&pages.to_string());
        atlas.private(&results[1].to_string());
    }
    assert_eq!(pages[2]["messages"], json!([]));
}

#[test]
fn goal_handoff_relay_a_read_only_sibling_can_read_only_the_ordinary_group_message() {
    sibling("commands", false);
}

#[test]
fn goal_handoff_relay_a_sibling_cannot_read_a_message_derived_from_an_inaccessible_passage() {
    sibling("parent", true);
}

#[test]
fn goal_handoff_relay_a_sibling_with_access_can_page_through_current_note_messages() {
    sibling("parent", false);
}

fn moved_parent(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    writer(&dir.0);
    let request = messages("saved", &["Follow plan writer", "part 2"]);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let tasks = &receipt["tasks"];
    let sent = saved_message(&project, &tasks[0], &atlas);
    assert_eq!(sent["id"], 2, "{sent}");
    assert_eq!(sent["text"], ENTRY);
    wait_until("the other review to start", || dir.0.join("ready-2").exists());
    atlas.change(&mut project, change);
    let turn = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let received = prompts(&other.0);
    assert!(received[0].contains(tasks[0]["task"].as_str().unwrap()), "{received:?}");
    atlas.private(&received[0]);
    fs::write(dir.0.join("release-2"), "").unwrap();
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 2);
    let pages = group_pages(&mut project, &other.0, &receipt["group"]);
    assert_eq!(pages[0]["open"], false, "{pages}");
    assert_eq!(pages[2]["messages"], json!([]));
    if change == Change::Keep {
        assert_eq!(pages[0]["messages"][1], sent);
        assert_eq!(pages[1]["messages"][0], sent);
    } else {
        atlas.private(&pages.to_string());
        atlas.private(&results[0].to_string());
    }
}

#[test]
fn goal_handoff_relay_the_new_parent_cannot_read_a_forgotten_note_in_a_saved_discussion() {
    moved_parent(Change::Forget);
}

#[test]
fn goal_handoff_relay_the_new_parent_cannot_read_a_message_linked_to_an_archived_passage() {
    moved_parent(Change::Archive);
}

#[test]
fn goal_handoff_relay_the_new_parent_can_read_current_messages_from_a_closed_group() {
    moved_parent(Change::Keep);
}

fn onward(read_quote: bool) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    writer(&dir.0);
    let mut relay = post("reply", if read_quote { ENTRY } else { CHECKED });
    if read_quote {
        relay["arguments"]["reply_to"] = json!(2);
    }
    let after = if read_quote { 1 } else { 2 };
    plan(
        &dir.0,
        "reader",
        json!({"after":"read-now","calls":[read(after),relay]}),
    );
    let request = messages("relay", &["Follow plan writer", "Follow plan reader", "part 3"]);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(3), "{receipt}");
    let sent = saved_message(&project, &tasks[0], &atlas);
    assert_eq!(sent["id"], 2, "{sent}");
    fs::write(dir.0.join("read-now"), "").unwrap();
    let replies = child_replies(&project, &tasks[1]);
    assert_eq!(replies[1]["id"], 3, "{replies}");
    assert_eq!(replies[1]["sender"]["thread"], tasks[1]["child"]);
    if read_quote {
        assert_eq!(replies[0]["messages"][0], sent);
        assert_eq!(replies[1]["origin"], sent["sender"]);
        assert_eq!(replies[1]["text"], ENTRY);
    } else {
        assert_eq!(replies[0]["messages"], json!([]));
        assert_eq!(replies[1]["text"], CHECKED);
    }
    wait_until("another assignment to keep the group open", || {
        dir.0.join("ready-3").exists()
    });
    atlas.change(&mut project, Change::Forget);
    let turn = open(&mut project.peer, &project.parent);
    assert_eq!(
        text_of(&turn_events(&mut project.peer, &project.parent, turn)),
        "answered"
    );
    fs::write(dir.0.join("release-3"), "").unwrap();
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 3, "{results:?}");
    assert_eq!(results[1]["id"], tasks[1]["task"]);
    assert_eq!(results[1]["state"], "done");
    assert_eq!(results[2]["answer"], "Finding 3");
    let received = prompts(&other.0);
    let page = delivery::read_again(&mut project, &other.0, &tasks[1]["task"]);
    let messages = group_pages(&mut project, &other.0, &receipt["group"]);
    if read_quote {
        atlas.private(&format!("{received:?} {results:?} {page} {messages}"));
        for result in [&results[1], &page] {
            assert!(result["answer"].is_null() && result["partial"].is_null(), "{result}");
            explains_missing_note(&result["note"]);
        }
    } else {
        for result in [&results[1], &page] {
            assert!(
                result["answer"].as_str().is_some_and(|text| text.contains(CHECKED)),
                "{result}"
            );
        }
        assert_eq!(messages[2]["messages"][0]["text"], CHECKED, "{messages}");
    }
}

#[test]
fn goal_handoff_relay_reading_a_message_protects_the_readers_report_and_later_relay() {
    onward(true);
}

#[test]
fn goal_handoff_relay_a_message_skipped_by_the_cursor_does_not_hide_independent_work() {
    onward(false);
}

#[test]
fn goal_handoff_relay_a_note_forgotten_between_reading_and_replying_cannot_travel_onward() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    writer(&dir.0);
    let mut wait = read(1);
    wait["arguments"]["wait_ms"] = json!(10000);
    let mut relay = post("relay", ENTRY);
    relay["arguments"]["reply_to"] = json!(2);
    plan(
        &dir.0,
        "relay",
        json!({
            "before_wait":[wait], "after":"reply-now", "calls":[relay]
        }),
    );
    let request = messages("again", &["Follow plan writer", "Follow plan relay"]);
    let (turn, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let tasks = &receipt["tasks"];
    let sent = saved_message(&project, &tasks[0], &atlas);
    assert_eq!(sent["id"], 2, "{sent}");
    let child = tasks[1]["child"].as_str().unwrap();
    let path = dir.0.join(format!("said-{child}"));
    let mut received = Value::Null;
    wait_until("the second child to read the current note", || {
        let Some(result) = fs::read(&path).ok().and_then(|data| serde_json::from_slice(&data).ok()) else {
            return false;
        };
        received = result;
        true
    });
    assert_eq!(received["replies"][0]["messages"][0], sent, "{received}");
    atlas.change(&mut project, Change::Forget);
    fs::write(dir.0.join("reply-now"), "").unwrap();
    let posted = child_replies(&project, &tasks[1]);
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results[1]["id"], tasks[1]["task"]);
    let pages = group_pages(&mut project, &dir.0, &receipt["group"]);
    if posted[0]["error"].is_string() {
        explains_missing_note(&posted[0]["error"]);
    } else {
        assert_eq!(posted[0]["id"], 3, "{posted}");
        assert_eq!(posted[0]["origin"], sent["sender"]);
    }
    atlas.private(&format!("{} {}", results[1], pages[2]));
    assert!(results[1]["answer"].is_null(), "{results:?}");
    explains_missing_note(&results[1]["note"]);
}

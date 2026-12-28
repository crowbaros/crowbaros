use super::*;

fn ordered_review(project: &mut Project, dir: &Path) -> (Value, Value) {
    let mut request = give("atlas", &["Quote the atlas entry", "Compare both reviews"]);
    let choices = &mut request["arguments"]["assignments"];
    choices[0]["access"] = json!("parent");
    choices[1]["access"] = json!("parent");
    choices[1]["after"] = json!([1]);
    fs::write(dir.join("tool-calls"), json!([request]).to_string()).unwrap();
    let source = project.linked("review", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, source);
    let tasks = &receipt["replies"][0]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    let results = report(&mut project.peer, &project.parent, source);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["id"], tasks[0]["task"]);
    assert_eq!(results[0]["state"], "done");
    assert_eq!(results[1]["id"], tasks[1]["task"]);
    assert_eq!(results[1]["state"], "done");
    let guides = fs::read_to_string(dir.join("guides")).unwrap();
    let before: Vec<Value> = serde_json::from_str(guides.lines().last().unwrap()).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0]["task"], tasks[0]["task"]);
    expect_delivery(&store(&project.lever), "delivered");
    (results[0].clone(), before[0].clone())
}

pub(super) fn read_again(project: &mut Project, dir: &Path, task: &Value) -> Value {
    let n = send_calls(
        dir,
        &mut project.peer,
        &project.parent,
        json!([{"name":"task_result","arguments":{"task":task}}]),
    );
    let receipt = tool_results(&mut project.peer, &project.parent, n);
    let result = &receipt["replies"][0];
    assert_eq!(result["id"], *task, "{receipt}");
    result.clone()
}

#[test]
fn goal_handoff_revalidation_six_current_notes_allow_the_report_prerequisite_and_result_page() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    six_notes(&mut project);
    let (result, before) = ordered_review(&mut project, &dir.0);
    let page = read_again(&mut project, &dir.0, &result["id"]);
    assert_eq!([&result["answer"], &before["answer"], &page["answer"]], [ENTRY; 3]);
}

#[test]
fn goal_handoff_revalidation_a_linked_passage_must_be_readable_by_each_recipient_at_each_delivery() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let (result, before) = ordered_review(&mut project, &dir.0);
    assert_eq!(result["answer"], ENTRY);
    atlas.private(&before.to_string());
    explains_missing_note(&before["note"]);
    assert_eq!(read_again(&mut project, &dir.0, &result["id"])["answer"], ENTRY);
    atlas.change(&mut project, Change::Archive);
    let page = read_again(&mut project, &dir.0, &result["id"]);
    atlas.private(&page.to_string());
    explains_missing_note(&page["note"]);
    assert!(page["answer"].is_null() && page["partial"].is_null() && page["next_task_result"].is_null());
}

#[test]
fn goal_handoff_revalidation_a_child_without_note_access_never_receives_a_quoted_brief() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    Atlas::keep(&mut project, false);
    fs::write(
        dir.0.join("tool-calls"),
        json!([{"name":"find_notes","arguments":{}}, give("read-only", &[ENTRY])]).to_string(),
    )
    .unwrap();
    let turn = project.linked("read-only", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, turn);
    assert_eq!(receipt["replies"][0]["notes"][0]["text"], ENTRY);
    let child = receipt["replies"][1]["tasks"][0]["child"].as_str().unwrap();
    wait_until("a decision about sending the read-only assignment", || {
        resume(&mut project.peer, child)["turns"][0]["state"] != "working"
    });
    let record = resume(&mut project.peer, child);
    let failed = &record["turns"][0];
    assert_eq!(failed["state"], "failed", "{record}");
    explains_missing_note(&failed["error"]);
    assert!(!dir.0.join("reviews").exists());
}

#[test]
fn goal_handoff_revalidation_a_child_repeating_its_brief_cannot_relay_a_note_the_parent_forgot() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let mut request = give("brief", &[ENTRY, "Ask about the atlas entry"]);
    for index in [0, 1] {
        request["arguments"]["assignments"][index]["access"] = json!("parent");
    }
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    fs::write(
        dir.0.join("tool-calls"),
        json!([{"name":"find_notes","arguments":{}}, request]).to_string(),
    )
    .unwrap();
    let source = project.linked("brief", "Use the review tools");
    let receipt = tool_results(&mut project.peer, &project.parent, source);
    assert_eq!(receipt["replies"][0]["notes"][0]["text"], ENTRY);
    let tasks = &receipt["replies"][1]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    let child = tasks[0]["child"].as_str().unwrap();
    wait_until("a copied brief and the other child's question", || {
        resume(&mut project.peer, child)["turns"][0]["state"] == "done"
            && project.status()["requests"][0]["thread"] == tasks[1]["child"]
    });
    let history = resume(&mut project.peer, child);
    assert_eq!(history["turns"][0]["answer"], ENTRY);
    assert!(history["turns"][0]["message"].as_str().unwrap().contains(ENTRY));
    let decision = project.status()["requests"][0].clone();
    atlas.change(&mut project, Change::Forget);
    let moved = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, moved);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let answer = call(
        &mut handshake(&project.lever.surface),
        json!({
            "op":"answer","thread":decision["thread"],"request":decision["request"],
            "answer":"reply","responses":{"part":"Recovery"}
        }),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    let results = report(&mut project.peer, &project.parent, moved);
    assert_eq!(results[0]["id"], tasks[0]["task"]);
    let received = prompts(&other.0);
    assert_eq!(received.len(), 2);
    assert!(received[0].contains(tasks[0]["task"].as_str().unwrap()));
    for prompt in &received {
        atlas.private(prompt);
    }
    explains_missing_note(&results[0]["note"]);
}

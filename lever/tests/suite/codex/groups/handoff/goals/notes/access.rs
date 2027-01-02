use super::*;

mod continued;
mod discussion;
mod labels;
mod linked;
mod replay;

fn plan(dir: &Path, name: &str, data: Value) {
    fs::write(dir.join(format!("plan-{name}")), data.to_string()).unwrap();
}

fn finished_answer(project: &Project, child: &str, turn: usize) -> String {
    let mut peer = handshake(&project.lever.person);
    wait_until("the assignment to finish", || {
        let history = resume(&mut peer, child);
        let row = &history["turns"][turn - 1];
        row["state"].is_string() && row["state"] != "working"
    });
    let history = resume(&mut peer, child);
    let row = &history["turns"][turn - 1];
    assert_eq!(row["state"], "done", "{history}");
    row["answer"].as_str().unwrap().to_owned()
}

fn parent_access(key: &str, briefs: &[&str]) -> Value {
    let mut request = give(key, briefs);
    for assignment in request["arguments"]["assignments"].as_array_mut().unwrap() {
        assignment["access"] = json!("parent");
    }
    request
}

enum Route {
    Selected,
    SelectedWithLookup,
    SelectedAfterLookup,
}

fn assign(project: &mut Project, dir: &Path, mut request: Value, route: Route) -> (u64, Value) {
    let find = json!({"name":"find_notes","arguments":{}});
    let turn = match route {
        Route::SelectedAfterLookup => {
            request["arguments"]["goal"] = json!({"goal":project.goal,"expected_revision":1});
            send_calls(dir, &mut project.peer, &project.parent, json!([find, request]))
        }
        Route::Selected | Route::SelectedWithLookup => {
            let calls = if matches!(route, Route::SelectedWithLookup) {
                json!([find, request])
            } else {
                json!([request])
            };
            fs::write(dir.join("tool-calls"), calls.to_string()).unwrap();
            project.linked(request["arguments"]["key"].as_str().unwrap(), "Use the review tools")
        }
    };
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = result["replies"].as_array().unwrap();
    if !matches!(route, Route::Selected) {
        assert_eq!(replies[0]["notes"][0]["text"], ENTRY, "{result}");
    }
    (turn, replies.last().unwrap().clone())
}

fn completed_child(project: &mut Project, dir: &Path, request: Value, route: Route) -> (String, Value) {
    let (turn, receipt) = assign(project, dir, request, route);
    let task = &receipt["tasks"][0];
    let child = task["child"].as_str().unwrap_or_else(|| panic!("{receipt}"));
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["id"], task["task"]);
    assert_eq!(results[0]["state"], "done", "{results:?}");
    (child.into(), results.into_iter().next().unwrap())
}

#[test]
fn goal_handoff_access_selecting_the_goal_after_lookup_cannot_send_a_note_to_a_read_only_child() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    Atlas::keep(&mut project, false);
    let request = give("limited", &[ENTRY]);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::SelectedAfterLookup);
    refused_before_dispatch(&project, &dir.0, &receipt);
}

#[test]
fn goal_handoff_access_a_mixed_group_keeps_the_same_read_only_refusal_on_replay() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    Atlas::keep(&mut project, true);
    let mut request = give("mixed", &[ENTRY, "Check the new index"]);
    request["arguments"]["assignments"][1]["access"] = json!("parent");
    fs::write(
        dir.0.join("tool-calls"),
        json!([
            {"name":"find_notes","arguments":{}}, request, request
        ])
        .to_string(),
    )
    .unwrap();
    let turn = project.linked("mixed", "Use the review tools");
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    assert_eq!(replies[0]["notes"][0]["text"], ENTRY);
    assert_eq!(replies[1], replies[2]);
    let tasks = &replies[1]["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{result}");
    assert!(tasks[0]["child"].is_null());
    explains_missing_note(&tasks[0]["refusal"]);
    assert!(tasks[1]["child"].is_string());
    let results = report(&mut project.peer, &project.parent, turn);
    assert!(
        results
            .iter()
            .any(|r| r["id"] == tasks[1]["task"] && r["answer"] == "answered"),
        "{results:?}"
    );
    assert!(!dir.0.join("reviews").exists());
    expect_delivery(&store(&project.lever), "delivered");
}

#[test]
fn goal_handoff_access_a_later_lookup_leaves_the_saved_receipt_and_queued_brief_alone() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let mut request = give("earlier", &["part 1", "Private review"]);
    request["arguments"]["assignments"][1]["after"] = json!([1]);
    fs::write(
        dir.0.join("tool-calls"),
        json!([request, {"name":"find_notes","arguments":{}}, request, give("later", &[ENTRY])]).to_string(),
    )
    .unwrap();
    let turn = project.linked("ordered", "Use the review tools");
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    let tasks = &replies[0]["tasks"];
    assert!(tasks[0]["child"].is_string(), "{result}");
    assert_eq!(tasks[1]["after"], json!([tasks[0]["task"]]));
    assert!(tasks[1]["child"].is_null());
    assert_eq!(replies[1]["notes"][0]["text"], ENTRY);
    assert_eq!(replies[2], replies[0]);
    explains_missing_note(&replies[3]["error"]);
    atlas.change(&mut project, Change::Forget);
    fs::write(dir.0.join("release-1"), "").unwrap();
    let results = report(&mut project.peer, &project.parent, turn);
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0]["id"], tasks[0]["task"]);
    assert_eq!(results[0]["answer"], "Finding 1");
    assert_eq!(results[1]["id"], tasks[1]["task"]);
    assert_eq!(results[1]["answer"], "Independent answer", "{results:?}");
    atlas.private(&fs::read_to_string(dir.0.join("reviews")).unwrap());
    expect_delivery(&store(&project.lever), "delivered");
}

fn review_with_context(context: &str) -> Value {
    let mut request = give("context", &["Inspect the index"]);
    request["arguments"]["messages"] = json!(true);
    request["arguments"]["assignments"][0]["context"] = json!(context);
    request
}

#[test]
fn goal_handoff_access_selected_context_cannot_pass_a_note_to_a_read_only_child() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let (_, receipt) = assign(
        &mut project,
        &dir.0,
        review_with_context(ENTRY),
        Route::SelectedWithLookup,
    );
    refused_before_dispatch(&project, &dir.0, &receipt);
    atlas.private(&receipt.to_string());
}

#[test]
fn goal_handoff_access_selected_context_on_a_later_turn_leaves_the_note_with_the_parent() {
    for change in [Change::Keep, Change::Forget] {
        let dir = TempDir::new();
        let other = TempDir::new();
        let mut project = Project::new(&dir.0, receiver(&other.0));
        let atlas = Atlas::keep(&mut project, true);
        let turn = project.linked("read", "Quote the atlas entry");
        assert_eq!(text_of(&turn_events(&mut project.peer, &project.parent, turn)), ENTRY);
        atlas.change(&mut project, change);
        let selected = "Check the page numbers.";
        let (child, _) = completed_child(&mut project, &dir.0, review_with_context(selected), Route::Selected);
        let history = resume(&mut project.peer, &child);
        let message = history["turns"][0]["message"].as_str().unwrap();
        let received = fs::read_to_string(dir.0.join("reviews")).unwrap();
        for prompt in [message, &received] {
            assert!(
                prompt.contains("Inspect the index") && prompt.contains(selected),
                "{prompt}"
            );
            for excluded in ["Earlier unrelated message", "answered", "Quote the atlas entry"] {
                assert!(!prompt.contains(excluded), "{prompt}");
            }
            atlas.private(prompt);
        }
        let original = resume(&mut project.peer, &project.parent);
        assert_eq!(original["turns"][turn as usize - 1]["answer"], ENTRY);
    }
}

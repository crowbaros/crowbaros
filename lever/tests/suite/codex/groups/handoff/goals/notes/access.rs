use super::*;

mod continued;
mod linked;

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
    let task = &receipt["tasks"][0];
    if let Some(child) = task["child"].as_str() {
        wait_until("the quoted assignment to finish or be refused", || {
            resume(&mut project.peer, child)["turns"][0]["state"] != "working"
        });
        let history = resume(&mut project.peer, child);
        assert_eq!(history["turns"][0]["state"], "failed", "{history}");
        explains_missing_note(&history["turns"][0]["error"]);
    } else if task["refusal"].is_string() {
        explains_missing_note(&task["refusal"]);
    } else {
        explains_missing_note(&receipt["error"]);
    }
    assert!(!dir.0.join("reviews").exists());
}

fn share_earlier_turns(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let turn = project.linked("read", "Quote the atlas entry");
    assert_eq!(text_of(&turn_events(&mut project.peer, &project.parent, turn)), ENTRY);
    atlas.change(&mut project, change);
    let mut request = give("context", &["Inspect the index"]);
    request["arguments"]["messages"] = json!(true);
    request["arguments"]["earlier_turns"] = json!(true);
    let (child, _) = completed_child(&mut project, &dir.0, request, Route::Selected);
    let history = resume(&mut project.peer, &child);
    let message = history["turns"][0]["message"].as_str().unwrap();
    let received = fs::read_to_string(dir.0.join("reviews")).unwrap();
    for prompt in [message, &received] {
        assert!(
            prompt.contains("Earlier unrelated message") && prompt.contains("answered"),
            "{prompt}"
        );
        assert!(
            prompt.contains("Quote the atlas entry") && prompt.contains("Inspect the index"),
            "{prompt}"
        );
        atlas.private(prompt);
    }
    let original = resume(&mut project.peer, &project.parent);
    assert_eq!(original["turns"][turn as usize - 1]["answer"], ENTRY);
}

#[test]
fn goal_handoff_access_earlier_turns_keep_ordinary_messages_without_replaying_a_forgotten_answer() {
    share_earlier_turns(Change::Forget);
}

#[test]
fn goal_handoff_access_earlier_turns_cannot_give_a_read_only_child_a_current_note() {
    share_earlier_turns(Change::Keep);
}

use super::*;

fn move_before_return(project: &mut Project, tasks: &Value, index: usize, atlas: &Atlas, change: Change) -> Vec<Value> {
    let child = tasks[0]["child"].as_str().unwrap();
    wait_until("the reader to answer while the other assignment is waiting", || {
        resume(&mut project.peer, child)["turns"][index]["state"] == "done"
            && project.status()["requests"][0]["thread"] == tasks[1]["child"]
    });
    let history = resume(&mut project.peer, child);
    assert_eq!(history["turns"][index]["answer"], ENTRY, "{history}");
    let decision = project.status()["requests"][0].clone();
    atlas.change(project, change);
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
    assert_eq!(results.len(), 2);
    for (task, result) in tasks.as_array().unwrap().iter().zip(&results) {
        assert_eq!(result["id"], task["task"]);
        assert_eq!(result["state"], "done", "{result}");
    }
    results
}

fn withheld_at_destination(dir: &Path, atlas: &Atlas, results: &[Value]) {
    let received = prompts(dir);
    assert_eq!(received.len(), 2);
    for prompt in &received {
        assert!(prompt.contains(results[0]["id"].as_str().unwrap()));
        atlas.private(prompt);
    }
    assert!(results[0]["answer"].is_null() && results[0]["partial"].is_null());
    explains_missing_note(&results[0]["note"]);
}

#[test]
fn goal_handoff_access_an_explicit_goal_keeps_the_earlier_lookup_with_the_brief_and_its_report() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let request = parent_access("routed", &[ENTRY, "Ask about the atlas entry"]);
    let (turn, receipt) = assign(&mut project, &dir.0, request, Route::SelectedAfterLookup);
    let unscoped: bool = store(&project.lever)
        .query_row(
            "SELECT goal_project IS NULL AND NOT EXISTS (
             SELECT 1 FROM goal_turns WHERE thread=?1 AND turn=?2)
         FROM turns WHERE thread_id=?1 AND turn_number=?2",
            rusqlite::params![project.parent, turn as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert!(unscoped);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    let results = move_before_return(&mut project, tasks, 0, &atlas, Change::Forget);
    withheld_at_destination(&other.0, &atlas, &results);
}

#[test]
fn goal_handoff_access_assignment_and_group_labels_cannot_reveal_a_forgotten_note() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let mut request = parent_access("labels", &[ENTRY, "Ask about the atlas entry"]);
    let condition = "Stop before changing the index";
    request["arguments"]["purpose"] = json!("Maple Bend");
    request["arguments"]["assignments"][0]["purpose"] = json!("stepping stone");
    request["arguments"]["assignments"][0]["stop_when"] = json!(condition);
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::SelectedWithLookup);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks.as_array().map(Vec::len), Some(2), "{receipt}");
    let results = move_before_return(&mut project, tasks, 0, &atlas, Change::Forget);
    withheld_at_destination(&other.0, &atlas, &results);
    assert_eq!(results[0]["conditions"]["stop_when"], condition);
    for prompt in prompts(&other.0) {
        assert!(prompt.contains(condition), "{prompt}");
        assert!(
            !prompt.contains("Maple Bend") && !prompt.contains("stepping stone"),
            "{prompt}"
        );
    }
}

fn session(project: &Project, child: &str) -> String {
    store(&project.lever)
        .query_row("SELECT harness_session_id FROM threads WHERE id=?1", [child], |r| {
            r.get(0)
        })
        .unwrap()
}

fn reuse_reader(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let first = parent_access("read", &["Quote the atlas entry"]);
    let (child, result) = completed_child(&mut project, &dir.0, first, Route::Selected);
    assert_eq!(result["answer"], ENTRY, "{result}");
    let original = session(&project, &child);
    if change == Change::Keep {
        waits::restart(&mut project, &dir.0, &other.0, 0);
        for instance in ["fixture", "other"] {
            call(
                &mut project.peer,
                json!({"op":"models","instance":instance,"cwd":project.folder}),
            );
        }
    }
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let mut request = parent_access("again", &["Repeat your finding", "Ask about the atlas entry"]);
    request["arguments"]["assignments"][0]["continue_child"] = json!(child);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks[0]["child"], child, "{receipt}");
    assert_ne!(tasks[0]["task"], result["id"]);
    let results = move_before_return(&mut project, tasks, 1, &atlas, change);
    assert_eq!(session(&project, &child), original);
    let history = resume(&mut project.peer, &child);
    assert_eq!(history["turns"][1]["message"], "Repeat your finding");
    if change != Change::Keep {
        withheld_at_destination(&other.0, &atlas, &results);
    }
    let page = delivery::read_again(&mut project, &other.0, &results[0]["id"]);
    if change == Change::Keep {
        assert_eq!(results[0]["answer"], ENTRY);
        assert_eq!(page["answer"], ENTRY);
    } else {
        atlas.private(&page.to_string());
        explains_missing_note(&page["note"]);
    }
}

#[test]
fn goal_handoff_access_a_resumed_child_can_repeat_its_current_linked_note_after_restart() {
    reuse_reader(Change::Keep);
}

#[test]
fn goal_handoff_access_a_reused_session_cannot_repeat_a_forgotten_note_in_a_new_assignment() {
    reuse_reader(Change::Forget);
}

#[test]
fn goal_handoff_access_a_reused_session_loses_its_earlier_answer_when_the_passage_is_archived() {
    reuse_reader(Change::Archive);
}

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

#[test]
fn goal_handoff_relay_an_unscoped_assignment_in_the_project_keeps_its_note_checks_after_the_move() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let request = parent_access("unscoped", &["Quote the atlas entry", "part 2"]);
    let turn = send_calls(&dir.0, &mut project.peer, &project.parent, json!([request]));
    let receipt = tool_results(&mut project.peer, &project.parent, turn);
    let tasks = &receipt["replies"][0]["tasks"];
    let reader = tasks[0]["child"].as_str().unwrap_or_else(|| panic!("{receipt}"));
    assert_eq!(finished_answer(&project, reader, 1), ENTRY);
    wait_until("the second review to start", || dir.0.join("ready-2").exists());
    assert!(project.status()["tasks"].as_array().is_none_or(Vec::is_empty));
    let owners: i64 = store(&project.lever)
        .query_row(
            "SELECT count(*) FROM turns WHERE goal_project IS NOT NULL AND
            ((thread_id=?1 AND turn_number=?2) OR thread_id=?3)",
            rusqlite::params![project.parent, turn as i64, reader],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(owners, 0);
    atlas.change(&mut project, Change::Forget);
    let moved = open(&mut project.peer, &project.parent);
    assert_eq!(
        text_of(&turn_events(&mut project.peer, &project.parent, moved)),
        "answered"
    );
    fs::write(dir.0.join("release-2"), "").unwrap();
    let results = report(&mut project.peer, &project.parent, moved);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["id"], tasks[0]["task"]);
    assert_eq!(results[1]["id"], tasks[1]["task"]);
    assert_eq!(results[1]["answer"], "Finding 2");
    let page = delivery::read_again(&mut project, &other.0, &tasks[0]["task"]);
    let sent = prompts(&other.0);
    assert!(sent[0].contains(tasks[0]["task"].as_str().unwrap()));
    atlas.private(&format!("{sent:?} {results:?} {page}"));
    explains_missing_note(&results[0]["note"]);
    explains_missing_note(&page["note"]);
}

fn read_during_wait(project: &mut Project, dir: &Path) -> (String, String) {
    plan(
        dir,
        "schedule",
        json!({"calls":[
            {"name":"set_wait","arguments":{"on":"notification_arrived","note":"Follow plan lookup"}}
        ]}),
    );
    plan(dir, "lookup", json!({"calls":[{"name":"find_notes","arguments":{}}]}));
    let request = parent_access("first", &["Follow plan schedule"]);
    let (child, first) = completed_child(project, dir, request, Route::Selected);
    let original = session(project, &child);
    let answer: Value = serde_json::from_str(&finished_answer(project, &child, 1)).unwrap();
    let wait = &answer["replies"][0]["wait"];
    assert!(wait.is_string(), "{answer}");
    assert!(!first.to_string().contains(ENTRY));
    plans::notify(project);
    waits::returned_to(&mut project.peer, &child, "Follow plan lookup");
    let read: Value = serde_json::from_str(&finished_answer(project, &child, 2)).unwrap();
    assert_eq!(read["replies"][0]["notes"][0]["text"], ENTRY, "{read}");
    assert_eq!(session(project, &child), original);
    assert_eq!(call(&mut project.peer, json!({"op":"waits"}))["waits"], json!([]));
    (child, original)
}

#[test]
fn goal_handoff_relay_a_child_cannot_be_prompted_again_with_a_note_forgotten_after_a_wait() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let (child, _) = read_during_wait(&mut project, &dir.0);
    atlas.change(&mut project, Change::Forget);
    fs::write(dir.0.join("record-prompts"), "").unwrap();
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let mut request = parent_access("repeat", &["Repeat your finding"]);
    request["arguments"]["assignments"][0]["continue_child"] = json!(child);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let task = &receipt["tasks"][0];
    if receipt["error"].is_string() {
        explains_missing_note(&receipt["error"]);
    } else if task["refusal"].is_string() {
        explains_missing_note(&task["refusal"]);
    } else {
        assert_eq!(task["child"], child, "{receipt}");
        let mut peer = handshake(&project.lever.person);
        wait_until("the continued assignment to finish", || {
            let history = resume(&mut peer, &child);
            let state = &history["turns"][2]["state"];
            state.is_string() && state != "working"
        });
        let history = resume(&mut peer, &child);
        let last = &history["turns"][2];
        assert_eq!(last["state"], "failed", "{last}");
        explains_missing_note(&last["error"]);
    }
    let sent = fs::read_to_string(dir.0.join("prompts")).unwrap();
    assert!(!sent.contains("Repeat your finding"), "{sent}");
    atlas.private(&project.status().to_string());
}

fn reuse_after_wait(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, false);
    let (child, original) = read_during_wait(&mut project, &dir.0);
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let mut request = parent_access("repeat", &["Repeat your finding", "Ask about the atlas entry"]);
    request["arguments"]["assignments"][0]["continue_child"] = json!(child);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let tasks = &receipt["tasks"];
    assert_eq!(tasks[0]["child"], child, "{receipt}");
    let results = move_before_return(&mut project, tasks, 2, &atlas, change);
    assert_eq!(session(&project, &child), original);
    if change == Change::Forget {
        withheld_at_destination(&other.0, &atlas, &results);
    }
    let page = delivery::read_again(&mut project, &other.0, &tasks[0]["task"]);
    if change == Change::Keep {
        assert_eq!(results[0]["answer"], ENTRY);
        assert_eq!(page["answer"], ENTRY);
    } else {
        atlas.private(&project.status().to_string());
        atlas.private(&page.to_string());
        explains_missing_note(&page["note"]);
    }
}

#[test]
fn goal_handoff_relay_an_available_note_from_a_wait_remains_usable_by_the_same_child() {
    reuse_after_wait(Change::Keep);
}

#[test]
fn goal_handoff_relay_a_lookup_on_a_wait_turn_follows_a_reused_child_into_its_report() {
    reuse_after_wait(Change::Forget);
}

#[test]
fn goal_handoff_boundary_a_recheck_lookup_follows_the_reused_session_without_changing_the_first_result() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let request = parent_access("first", &["Private review"]);
    let (child, first) = completed_child(&mut project, &dir.0, request, Route::Selected);
    assert_eq!(first["answer"], "Independent answer");
    let original = session(&project, &child);
    let mut drawer = handshake(&project.lever.surface);
    let sent = call(
        &mut drawer,
        json!({"op":"recheck","thread":child,"task":first["id"],"text":"Quote the atlas entry"}),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(text_of(&turn_events(&mut drawer, &child, 2)), ENTRY);
    assert_eq!(session(&project, &child), original);
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let mut request = parent_access("again", &["Repeat your finding"]);
    request["arguments"]["assignments"][0]["continue_child"] = json!(child);
    let (reused, second) = completed_child(&mut project, &dir.0, request, Route::Selected);
    assert_eq!(reused, child);
    assert_eq!(session(&project, &child), original);
    assert_eq!(second["answer"], ENTRY, "{second}");
    replay::move_parent(&mut project, &dir.0, &other.0);
    let current = delivery::read_again(&mut project, &other.0, &second["id"]);
    assert_eq!(current["answer"], ENTRY, "{current}");
    atlas.change(&mut project, Change::Archive);
    let independent = delivery::read_again(&mut project, &other.0, &first["id"]);
    assert_eq!(independent["answer"], "Independent answer", "{independent}");
    let hidden = delivery::read_again(&mut project, &other.0, &second["id"]);
    atlas.private(&hidden.to_string());
    explains_missing_note(&hidden["note"]);
    let history = resume(&mut project.peer, &child);
    assert_eq!(history["turns"][1]["answer"], ENTRY);
    assert_eq!(history["turns"][2]["answer"], ENTRY);
}

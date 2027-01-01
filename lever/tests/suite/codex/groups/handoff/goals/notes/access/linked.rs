use super::*;

fn child_plan(dir: &Path, calls: Value) {
    fs::write(dir.join("plan-reader"), json!({"calls":calls}).to_string()).unwrap();
}

fn first_answer(project: &Project, child: &str) -> Value {
    let mut peer = handshake(&project.lever.person);
    wait_until("the reader to finish its first turn", || {
        resume(&mut peer, child)["turns"][0]["state"] != "working"
    });
    let record = resume(&mut peer, child);
    let turn = &record["turns"][0];
    assert_eq!(turn["state"], "done", "{record}");
    serde_json::from_str(turn["answer"].as_str().unwrap()).unwrap()
}

fn pending_request(project: &Project, child: &str) -> Value {
    let mut peer = handshake(&project.lever.person);
    wait_until("the child's question", || {
        let record = resume(&mut peer, child);
        let turn = &record["turns"][0];
        turn["requests"][0]["state"] == "waiting" || turn["state"] != "working"
    });
    let record = resume(&mut peer, child);
    let request = &record["turns"][0]["requests"][0];
    assert_eq!(request["state"], "waiting", "{record}");
    request.clone()
}

#[test]
fn goal_handoff_access_a_parent_can_quote_a_current_linked_note_in_a_parent_access_brief() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    fs::write(dir.0.join("finding"), ENTRY).unwrap();
    let request = parent_access("brief", &[ENTRY]);
    let (child, result) = completed_child(&mut project, &dir.0, request, Route::SelectedWithLookup);
    assert_eq!(resume(&mut project.peer, &child)["turns"][0]["message"], ENTRY);
    assert_eq!(result["answer"], ENTRY);
    let evidence = &project.status()["evidence"][0];
    assert_eq!(evidence["thread"], project.parent);
    assert_eq!(evidence["state"], "unchanged");
    assert_eq!(evidence["note"], atlas.note);
    assert_eq!(evidence["note_revision"], 1);
    atlas.change(&mut project, Change::Archive);
    let after = project.status();
    assert_eq!(after["evidence"][0]["state"], "unavailable");
    atlas.private(&after.to_string());
    let hidden = delivery::read_again(&mut project, &dir.0, &result["id"]);
    atlas.private(&hidden.to_string());
    explains_missing_note(&hidden["note"]);
}

fn nested_reader(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let source = atlas.source.as_ref().unwrap();
    child_plan(
        &dir.0,
        json!([
            parent_access("index", &["Which change?"]),
            {"name":"find_notes","arguments":{}},
            {"name":"read_thread","arguments":{"thread_id":source}}
        ]),
    );
    let request = parent_access("nested", &["Follow plan reader"]);
    let (_, receipt) = assign(&mut project, &dir.0, request, Route::Selected);
    let reader = receipt["tasks"][0]["child"].as_str().unwrap();
    let first = first_answer(&project, reader);
    let replies = &first["replies"];
    let child = replies[0]["tasks"][0]["child"]
        .as_str()
        .unwrap_or_else(|| panic!("{first}"));
    let read = &replies[1]["notes"][0];
    assert_eq!(read["text"], ENTRY);
    assert_eq!(read["source"], format!("crowbar-thread://{source}#turn-1"));
    assert!(replies[2]["error"].is_string(), "{first}");
    assert!(!first.to_string().contains("Check the first map"));
    let decision = pending_request(&project, child);
    atlas.change(&mut project, change);
    let answer = call(
        &mut handshake(&project.lever.surface),
        json!({
            "op":"answer","thread":child,"request":decision["request"],
            "answer":"reply","responses":{"part":"Recovery"}
        }),
    );
    assert_eq!(answer["reply"], "ok", "{answer}");
    wait_until("the reader to handle the nested report", || {
        matches!(
            resume(&mut project.peer, reader)["turns"][1]["state"].as_str(),
            Some("done" | "failed")
        )
    });
    let record = resume(&mut project.peer, reader);
    let next = &record["turns"][1];
    assert_eq!(next["origin"], "task-result", "{record}");
    if change == Change::Keep {
        assert_eq!(next["state"], "done", "{next}");
        assert!(next["message"].as_str().unwrap().contains("Checked recovery"));
        assert_eq!(next["answer"], "answered");
    } else {
        assert_eq!(next["state"], "failed", "{next}");
        explains_missing_note(&next["error"]);
        atlas.private(&next.to_string());
    }
}

#[test]
fn goal_handoff_access_a_reader_can_resume_after_nested_work_without_opening_a_linked_passage() {
    nested_reader(Change::Keep);
}

#[test]
fn goal_handoff_access_a_nested_report_cannot_reuse_a_note_after_the_passage_is_archived() {
    nested_reader(Change::Archive);
}

fn child_event_wait(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    child_plan(
        &dir.0,
        json!([
            {"name":"find_notes","arguments":{}},
            {"name":"set_wait","arguments":{"on":"time","in_minutes":60,"note":ENTRY}},
            {"name":"set_wait","arguments":{"on":"notification_arrived","note":ENTRY}}
        ]),
    );
    let request = parent_access("event", &["Follow plan reader"]);
    let (child, _) = completed_child(&mut project, &dir.0, request, Route::Selected);
    let answer = first_answer(&project, &child);
    assert_eq!(answer["replies"][0]["notes"][0]["text"], ENTRY);
    assert!(
        answer["replies"][1]["error"]
            .as_str()
            .is_some_and(|err| err.contains("Delegates cannot schedule")),
        "{answer}"
    );
    let wait = &answer["replies"][2];
    assert!(wait["wait"].is_string(), "{answer}");
    let before = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(before["waits"].as_array().unwrap().len(), 1);
    assert_eq!(before["waits"][0]["thread"], child);
    assert_eq!(before["waits"][0]["wait"], wait["wait"]);
    assert_eq!(before["waits"][0]["note"], ENTRY);
    atlas.change(&mut project, change);
    waits::restart(&mut project, &dir.0, &other.0, 0);
    plans::notify(&project);
    if change == Change::Keep {
        waits::returned_to(&mut project.peer, &child, ENTRY);
        let received = prompts(&dir.0);
        assert_eq!(received.len(), 1);
        assert!(received[0].contains(ENTRY) && !received[0].contains("Check the first map"));
        assert_eq!(call(&mut project.peer, json!({"op":"waits"}))["waits"], json!([]));
        return;
    }
    let after = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(after["waits"][0]["wait"], wait["wait"]);
    assert_eq!(after["waits"][0]["held"], "goal-note", "{after}");
    assert_eq!(after["waits"][0]["turns"], 0);
    atlas.private(&after.to_string());
    assert_eq!(resume(&mut project.peer, &child)["turns"].as_array().unwrap().len(), 1);
}

#[test]
fn goal_handoff_access_a_childs_event_wait_can_return_once_from_a_current_linked_note() {
    child_event_wait(Change::Keep);
}

#[test]
fn goal_handoff_access_a_childs_event_wait_loses_its_linked_plan_on_correction() {
    child_event_wait(Change::Correct);
}

fn suggested_by_child(project: &mut Project, dir: &Path) -> String {
    child_plan(
        dir,
        json!([{"name":"keep_note","arguments":{"kind":"fact","text":ENTRY}}]),
    );
    let request = parent_access("suggest", &["Follow plan reader"]);
    let (turn, receipt) = assign(project, dir, request, Route::Selected);
    let child = receipt["tasks"][0]["child"].as_str().unwrap();
    let suggestion = pending_request(project, child);
    assert_eq!(suggestion["kind"], "keep_note");
    assert_eq!(suggestion["note"]["source"], format!("crowbar-thread://{child}#turn-1"));
    let kept = call(
        &mut handshake(&project.lever.surface),
        json!({
            "op":"answer","thread":child,"request":suggestion["request"],"answer":"once"
        }),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let result = report(&mut project.peer, &project.parent, turn);
    assert_eq!(result[0]["state"], "done");
    child.to_owned()
}

#[test]
fn goal_handoff_access_a_parent_can_plan_from_a_childs_kept_note_without_reading_the_childs_thread() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let child = suggested_by_child(&mut project, &dir.0);
    fs::write(
        dir.0.join("tool-calls"),
        json!([
            {"name":"find_notes","arguments":{}},
            {"name":"read_thread","arguments":{"thread_id":child}},
            {"name":"set_wait","arguments":{"on":"time","in_minutes":60,"note":ENTRY}}
        ])
        .to_string(),
    )
    .unwrap();
    let turn = project.linked("plan", "Use the review tools");
    let answer = tool_results(&mut project.peer, &project.parent, turn);
    let note = &answer["replies"][0]["notes"][0];
    assert_eq!(note["text"], ENTRY, "{answer}");
    assert!(note["source"].is_null() && note["source_unavailable"] == true);
    assert!(answer["replies"][1]["error"].is_string());
    let wait = &answer["replies"][2];
    assert_eq!(wait["note"], ENTRY, "{wait}");
    assert!(wait["wait"].is_string() && wait["next"].is_number());
    waits::restart(&mut project, &dir.0, &other.0, 1);
    waits::after_return(&mut project, ENTRY);
    let received = prompts(&dir.0);
    assert_eq!(received.len(), 1);
    assert!(received[0].contains(ENTRY));
    assert!(!received[0].contains("Follow plan reader"));
    assert_eq!(call(&mut project.peer, json!({"op":"waits"}))["waits"], json!([]));
}

#[test]
fn goal_handoff_boundary_a_kept_child_note_can_reach_the_parent_without_opening_the_assignment() {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let source = suggested_by_child(&mut project, &dir.0);
    let request = parent_access("relay", &["Quote the atlas entry"]);
    let (child, result) = completed_child(&mut project, &dir.0, request, Route::Selected);
    assert_ne!(child, source);
    assert_eq!(finished_answer(&project, &child, 1), ENTRY);
    let page = delivery::read_again(&mut project, &dir.0, &result["id"]);
    for row in [&result, &page] {
        assert_eq!(row["answer"], ENTRY, "{row}");
        assert!(!row.to_string().contains("Follow plan reader"), "{row}");
    }
    let task = result["id"].clone();
    let turn = send_calls(
        &dir.0,
        &mut project.peer,
        &project.parent,
        json!([
            {"name":"find_notes","arguments":{"search":"atlas"}},
            {"name":"read_thread","arguments":{"thread_id":source}},
            {"name":"read_thread","arguments":{"thread_id":child}}
        ]),
    );
    let result = tool_results(&mut project.peer, &project.parent, turn);
    let replies = &result["replies"];
    assert_eq!(replies[0]["notes"][0]["text"], ENTRY, "{result}");
    assert_eq!(replies[0]["notes"][0]["source_unavailable"], true);
    assert!(
        replies[1]["error"].is_string() && replies[2]["error"].is_string(),
        "{result}"
    );
    let kept = call(
        &mut project.peer,
        json!({"op":"project-notes","project":project.project}),
    );
    let atlas = Atlas {
        note: kept["notes"][0]["note"].as_str().unwrap().to_owned(),
        source: Some(source),
    };
    atlas.change(&mut project, Change::Forget);
    let withheld = delivery::read_again(&mut project, &dir.0, &task);
    atlas.private(&withheld.to_string());
    assert!(withheld["answer"].is_null() && withheld["partial"].is_null());
    explains_missing_note(&withheld["note"]);
    assert_eq!(finished_answer(&project, &child, 1), ENTRY);
}

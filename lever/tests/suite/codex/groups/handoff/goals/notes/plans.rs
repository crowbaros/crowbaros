use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum When {
    BeforeMove,
    AfterMove,
    AfterReturn,
}

pub(super) fn notify(project: &Project) {
    let mut surface = handshake(&project.lever.surface);
    let reply = call(&mut surface, json!({"op":"notified","app":"Editor"}));
    assert_eq!(reply["reply"], "ok", "{reply}");
}

fn plans(project: &mut Project) -> (Value, Value) {
    let page = project.page();
    let waits = call(&mut project.peer, json!({"op":"waits"}));
    assert_eq!(waits["reply"], "waits", "{waits}");
    (page["goals"][0]["continuations"][0].clone(), waits["waits"].clone())
}

fn migrated_plan(change: Change, when: When) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, matches!(change, Change::Archive | Change::Delete));
    let source = project.linked("plan", "Wait for the atlas proof");
    let result = tool_results(&mut project.peer, &project.parent, source);
    let wait = result["replies"][0]["wait"].as_str().unwrap();
    assert_eq!(project.status()["evidence"][0]["state"], "unchanged");
    let (initial, listed) = plans(&mut project);
    assert_eq!(initial["wait"], wait);
    assert_eq!(initial["source_turn"], source);
    assert_eq!(initial["plan"], ENTRY);
    assert_eq!(listed[0]["note"], ENTRY);
    if when == When::BeforeMove {
        atlas.change(&mut project, change);
    }
    let turn = open(&mut project.peer, &project.parent);
    let events = turn_events(&mut project.peer, &project.parent, turn);
    assert_eq!(text_of(&events), "answered", "{events:?}");
    let received = prompts(&other.0);
    assert_eq!(received.len(), 1);
    assert!(received[0].contains("Review the index") && received[0].contains("Get approval before printing"));
    atlas.private(&received[0]);
    let moved: (String, String) = store(&project.lever).query_row(
        "SELECT w.instance,d.instance FROM goal_wakes w JOIN goal_recipients d ON d.wait_id=w.wait_id WHERE w.wait_id=?1",
        [wait], |r| Ok((r.get(0)?, r.get(1)?))
    ).unwrap();
    if when == When::BeforeMove {
        assert_eq!(moved, ("fixture".into(), "fixture".into()));
    } else {
        assert_eq!(moved, ("fixture".into(), "other".into()));
    }
    if when == When::AfterMove {
        atlas.change(&mut project, change);
    }
    let (pending, waiting) = plans(&mut project);
    notify(&project);
    wait_until("the moved wait to return or be held for review", || {
        matches!(
            project.page()["goals"][0]["continuations"][0]["state"].as_str(),
            Some("held" | "returned" | "blocked")
        )
    });
    let prompts_after_event = prompts(&other.0);
    let (row, listed) = plans(&mut project);
    assert_eq!(row["wait"], wait);
    assert_eq!(row["source_turn"], source);
    if when == When::AfterReturn {
        assert_eq!(prompts_after_event.len(), 2);
        let prompt = &prompts_after_event[1];
        for text in [
            ENTRY,
            "A wait you set came",
            "Editor",
            project.goal.as_str().unwrap(),
            "Get approval before printing",
        ] {
            assert!(prompt.contains(text), "missing {text} in {prompt}");
        }
        assert_eq!(row["state"], "returned");
        assert_eq!(row["return_turn"], turn + 1);
        assert_eq!(row["plan"], ENTRY);
        assert_eq!(listed, json!([]));
        atlas.change(&mut project, change);
        let (receipt, _) = plans(&mut project);
        assert_eq!(receipt["state"], "returned");
        assert_eq!(receipt["return_turn"], turn + 1);
        assert_eq!(receipt["wait"], wait);
        atlas.private(&receipt.to_string());
    } else {
        for prompt in &prompts_after_event {
            atlas.private(prompt);
        }
        assert_eq!(prompts_after_event.len(), 1);
        assert_eq!(row["state"], "held", "{row}");
        assert!(row["return_turn"].is_null());
        explains_missing_note(&row["reason"]);
        assert_eq!(listed[0]["wait"], wait);
        assert!(listed[0]["held"].is_string());
        for preview in [&pending, &waiting, &row, &listed] {
            atlas.private(&preview.to_string());
        }
    }
    notify(&project);
    let history = resume(&mut project.peer, &project.parent);
    let expected = turn + u64::from(when == When::AfterReturn);
    assert_eq!(history["turns"].as_array().unwrap().len() as u64, expected);
    assert_eq!(prompts(&other.0), prompts_after_event);
}

#[test]
fn goal_handoff_recovery_a_plan_from_a_note_forgotten_before_moving_stays_out_of_the_return_prompt() {
    migrated_plan(Change::Forget, When::BeforeMove);
}

#[test]
fn goal_handoff_recovery_a_note_corrected_after_moving_holds_the_wait_and_hides_the_old_plan() {
    migrated_plan(Change::Correct, When::AfterMove);
}

#[test]
fn goal_handoff_recovery_a_passage_deleted_after_moving_cannot_supply_the_return_prompt() {
    migrated_plan(Change::Delete, When::AfterMove);
}

#[test]
fn goal_handoff_recovery_a_note_forgotten_after_moving_cannot_supply_the_return_prompt() {
    migrated_plan(Change::Forget, When::AfterMove);
}

#[test]
fn goal_handoff_recovery_a_readable_plan_returns_once_and_forgetting_the_note_hides_its_preview() {
    migrated_plan(Change::Forget, When::AfterReturn);
}

fn returned_plan_in_drawer(change: Change) {
    let dir = TempDir::new();
    let other = TempDir::new();
    let mut project = Project::new(&dir.0, receiver(&other.0));
    let atlas = Atlas::keep(&mut project, true);
    let source = project.linked("plan", "Wait for the atlas proof");
    let receipt = tool_results(&mut project.peer, &project.parent, source);
    let wait = &receipt["replies"][0]["wait"];
    assert!(wait.is_string(), "{receipt}");
    notify(&project);
    let returned = turn_events(&mut project.peer, &project.parent, source + 1);
    assert_eq!(text_of(&returned), "answered", "{returned:?}");
    assert_eq!(call(&mut project.peer, json!({"op":"waits"}))["waits"], json!([]));
    let mut drawer = handshake(&project.lever.surface);
    let watching = call(&mut drawer, json!({"op":"projects","watch":true}));
    assert_eq!(watching["reply"], "projects", "{watching}");
    let query = json!({"op":"project-goals","version":1,"project":project.project,"thread":project.parent});
    let before = call(&mut drawer, query.clone());
    let row = &before["goals"][0]["continuations"][0];
    assert_eq!(row["wait"], *wait, "{before}");
    assert_eq!(row["state"], "returned");
    assert_eq!(row["plan"], ENTRY);
    atlas.change(&mut project, change);
    let (events, after) = drawer_events(&mut drawer, &query);
    let row = &after["goals"][0]["continuations"][0];
    assert_eq!(row["wait"], *wait, "{after}");
    assert_eq!(row["state"], "returned");
    assert_eq!(row["return_turn"], source + 1);
    atlas.private(&row.to_string());
    let refreshes = |events: &[Value]| {
        events
            .iter()
            .filter(|event| {
                event["event"] == "goals-changed"
                    && event["project"] == project.project
                    && event["thread"] == project.parent
            })
            .count()
    };
    assert_eq!(refreshes(&events), 1, "{events:?}");
    let removed: bool = store(&project.lever)
        .query_row(
            "SELECT wake_note IS NULL FROM goal_turns WHERE wake_wait=?1",
            [wait.as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert!(removed);
    let added = call(
        &mut project.peer,
        json!({"op":"keep-note","project":project.project,
            "draft":{"kind":"fact","text":"The cover is blue"}}),
    );
    assert_eq!(added["reply"], "note-kept", "{added}");
    let (events, unchanged) = drawer_events(&mut drawer, &query);
    assert_eq!(unchanged["goals"][0]["continuations"][0], *row);
    assert_eq!(refreshes(&events), 0, "{events:?}");
}

#[test]
fn goal_handoff_access_forgetting_a_returned_plan_updates_the_open_goals_drawer() {
    returned_plan_in_drawer(Change::Forget);
}

#[test]
fn goal_handoff_access_correcting_a_returned_plan_updates_the_open_goals_drawer() {
    returned_plan_in_drawer(Change::Correct);
}

#[test]
fn goal_handoff_access_archiving_the_source_of_a_returned_plan_updates_the_open_goals_drawer() {
    returned_plan_in_drawer(Change::Archive);
}

#[test]
fn goal_handoff_access_deleting_the_source_of_a_returned_plan_updates_the_open_goals_drawer() {
    returned_plan_in_drawer(Change::Delete);
}

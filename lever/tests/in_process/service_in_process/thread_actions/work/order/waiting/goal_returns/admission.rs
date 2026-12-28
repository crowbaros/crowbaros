use super::*;

const ENTRY: &str = "Atlas shows a stepping stone at Maple Bend";

fn read_note() -> (Working, String, Value) {
    let (mut work, thread) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let kept = person(
        &mut work.pair,
        &json!({"op":"keep-note","project":project,"draft":{"kind":"fact","text":ENTRY}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let found = work.calls_tool(&thread, "find_notes", json!({"search":"atlas"}));
    assert_eq!(found["ok"], true, "{found}");
    assert!(found["text"].as_str().unwrap().contains(ENTRY), "{found}");
    let forget = json!({"op":"forget-note","project":project,"note":kept["note"]["note"],"expected_revision":1});
    (work, thread, forget)
}

#[test]
fn goal_handoff_admission_a_new_brief_cannot_open_a_group_after_forget() {
    let (mut work, thread, forget) = read_note();
    let threads = work.pair.count("threads");
    let groups = work.pair.count("task_groups");
    let spawned = work.pair.harness.spawns();
    assert_eq!(person(&mut work.pair, &forget)["reply"], "note-forgotten");
    let assignment = with("fake", &json!({"access":"parent","brief":ENTRY}));
    let refused = work.passes_on(&thread, "lost", &assignment);
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .is_some_and(|s| s.contains("note") && !s.contains(ENTRY)),
        "{refused}"
    );
    assert_eq!(work.pair.count("threads"), threads);
    assert_eq!(work.pair.count("task_groups"), groups);
    assert_eq!(work.pair.harness.spawns(), spawned);
}

#[test]
fn goal_handoff_admission_a_lost_brief_cannot_start_a_copy_or_a_child_when_its_prerequisite_finishes() {
    let (mut work, thread, forget) = read_note();
    let first = asks("fake", "parent");
    let later = with(
        "fake",
        &json!({"brief":ENTRY,"access":"parent","after":[1],"workspace":{"type":"copy"}}),
    );
    let group = request("group", &[first, later]);
    let saved = receipt(&work.calls_tool(&thread, "delegate", group.clone()));
    let tasks = &saved["tasks"];
    let first = tasks[0]["child"].as_str().unwrap_or_else(|| panic!("{saved}"));
    assert!(tasks[1]["child"].is_null() && tasks[1]["copy"].is_object(), "{saved}");
    assert_eq!(tasks[1]["after"], json!([tasks[0]["task"]]));
    work.opens(first, 1, MODEL);
    let threads = work.pair.count("threads");
    let spawned = work.pair.harness.spawns();
    assert_eq!(person(&mut work.pair, &forget)["reply"], "note-forgotten");
    work.pair.service.hold_copies_for_test(true);
    work.finishes(first, 1);
    work.rows_until(|w| !w.pair.copies().is_empty() || w.pair.count("tasks WHERE ended_at IS NOT NULL") == 2);
    let copies = work.pair.copies();
    work.pair.service.hold_copies_for_test(false);
    assert!(copies.is_empty(), "{copies:?}");
    assert_eq!(work.pair.count("project_copies"), 0);
    assert_eq!(work.pair.count("threads"), threads);
    assert_eq!(work.pair.harness.spawns(), spawned);
    let rows = person(&mut work.pair, &json!({"op":"tasks","thread":thread}));
    let queued = rows["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == tasks[1]["task"])
        .unwrap();
    assert!(queued["child"].is_null(), "{queued}");
    assert!(queued["error"].as_str().is_some_and(|s| s.contains("note")), "{queued}");
    let mut expected = saved.clone();
    expected["tasks"][1] = json!({"task":tasks[1]["task"],"refusal":queued["error"]});
    let replay = receipt(&work.calls_tool(&thread, "delegate", group));
    assert_eq!(replay, expected);
    assert!(!replay.to_string().contains(ENTRY));
    assert_eq!(work.pair.count("tasks"), 2);
    assert_eq!(work.pair.count("project_copies"), 0);
    assert_eq!(work.pair.count("threads"), threads);
    assert_eq!(work.pair.harness.spawns(), spawned);
}

fn retry(forget: bool) {
    let (mut work, thread, remove) = read_note();
    let pause = Duration::from_secs(600);
    work.pair.service.set_start_again_after(pause);
    let assignment = with("fake", &json!({"access":"parent","brief":ENTRY}));
    let saved = receipt(&work.passes_on(&thread, "first", &assignment));
    let task = &saved["tasks"][0];
    let child = task["child"].as_str().unwrap_or_else(|| panic!("{saved}"));
    let pair = &mut work.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, child);
    pair.harness.mark_exited(child);
    pair.service.on_wake(&mut pair.log);
    let waiting = work.row_of(&thread, child);
    assert_eq!(waiting["retry"]["state"], "waiting", "{waiting}");
    assert_eq!(waiting["retry"]["attempt"], 2);
    let spawned = work.pair.harness.spawns();
    if forget {
        assert_eq!(person(&mut work.pair, &remove)["reply"], "note-forgotten");
    }
    work.pair.service.start_again_after(pause * 4, &mut work.pair.log);
    let attempts = work.text("SELECT starts||'' FROM tasks WHERE child_thread=?1", child);
    if forget {
        assert_eq!(attempts, "1");
        work.rows_until(|w| w.text("SELECT state FROM tasks WHERE child_thread=?1", child) != "working");
        work.pair.service.start_again_after(pause * 8, &mut work.pair.log);
        assert_eq!(
            work.text("SELECT starts||'' FROM tasks WHERE child_thread=?1", child),
            "1"
        );
        assert_eq!(work.pair.harness.spawns(), spawned);
        let failed = work.row_of(&thread, child);
        assert_eq!(failed["state"], "failed", "{failed}");
        assert_eq!(failed["retry"]["state"], "unsent", "{failed}");
        assert_eq!(failed["retry"]["attempt"], 1);
        assert_eq!(work.pair.count("turns WHERE origin='assignment' AND prompted"), 0);
    } else {
        assert_eq!(attempts, "2");
        assert!(work.opens(child, 1, MODEL).contains(ENTRY));
        work.finishes(child, 1);
        assert_eq!(work.pair.harness.spawns(), spawned + 1);
        let finished = work.row_of(&thread, child);
        assert_eq!(finished["state"], "done", "{finished}");
        assert_eq!(finished["retry"]["attempt"], 2);
        assert_eq!(finished["retry"]["state"], "started");
    }
    assert_eq!(work.row_of(&thread, child)["id"], task["task"]);
}

#[test]
fn goal_handoff_admission_a_lost_brief_cannot_consume_a_retry_or_start_another_harness() {
    retry(true);
}

#[test]
fn goal_handoff_admission_a_current_brief_retries_the_original_assignment_once() {
    retry(false);
}

#[test]
fn goal_handoff_delivery_an_empty_answer_does_not_bind_its_lookup_to_a_prerequisite_or_result_page() {
    let (mut work, thread) = start_linked(parent_on(HarnessKind::OpenCode, FULL), "fake");
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let kept = person(
        &mut work.pair,
        &json!({"op":"keep-note","project":project,"draft":{"kind":"fact","text":ENTRY}}),
    );
    assert_eq!(kept["reply"], "note-kept", "{kept}");
    let group = request(
        "group",
        &[
            asks("fake", "parent"),
            with("fake", &json!({"access":"parent","after":[1]})),
        ],
    );
    let saved = receipt(&work.calls_tool(&thread, "delegate", group));
    let tasks = &saved["tasks"];
    let first = tasks[0]["child"].as_str().unwrap_or_else(|| panic!("{saved}"));
    let second = tasks[1]["task"].as_str().unwrap();
    work.opens(first, 1, MODEL);
    let found = work.calls_tool(first, "find_notes", json!({"search":"atlas"}));
    assert_eq!(found["ok"], true, "{found}");
    assert!(found["text"].as_str().unwrap().contains(ENTRY), "{found}");
    assert_eq!(work.pair.count("goal_note_readers"), 1);
    work.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: first.into(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    work.rows_until(|w| w.pair.count("tasks WHERE child_thread IS NOT NULL") == 2);
    let later = work.text("SELECT child_thread FROM tasks WHERE id=?1", second);
    let prompt = work.opens(&later, 1, MODEL);
    assert!(!prompt.contains(ENTRY), "{prompt}");
    assert_eq!(work.pair.count("goal_note_readers"), 1);
    let before = prompt
        .lines()
        .filter_map(|line| serde_json::from_str::<Vec<Value>>(line).ok())
        .flatten()
        .find(|row| row["task"] == tasks[0]["task"])
        .unwrap_or_else(|| panic!("{prompt}"));
    assert_eq!(before["answer"], "", "{before}");
    assert!(before.get("note").is_none(), "{before}");
    let page = work.calls_tool(&thread, "task_result", json!({"task":tasks[0]["task"]}));
    assert_eq!(page["ok"], true, "{page}");
    assert_eq!(work.pair.count("goal_note_readers"), 1);
    let result: Value = serde_json::from_str(page["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["id"], tasks[0]["task"]);
    assert_eq!(result["answer"], "", "{result}");
    assert!(
        result.get("partial").is_none() && result.get("next_task_result").is_none(),
        "{result}"
    );
}

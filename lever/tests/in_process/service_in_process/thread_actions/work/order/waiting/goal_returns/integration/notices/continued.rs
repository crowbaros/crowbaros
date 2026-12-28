use super::*;

fn continue_copy(work: &mut Working, thread: &str, child: &str) -> Value {
    let (copy, folder) = work.copy_of(child);
    let assignment = with("fake", &json!({"continue_child":child}));
    let again = receipt(&work.passes_on(thread, "again", &assignment));
    let task = &again["tasks"][0];
    assert_eq!(task["child"], child, "{again}");
    assert_eq!(task["copy"]["copy_id"], copy, "{again}");
    assert!(task["task"].is_string(), "{again}");
    work.prompt_in(child, 2).unwrap();
    report_text(work, child, 2, Path::new(&folder), "from next task\nsame\nlast\n");
    assert_eq!(
        fs::read(Path::new(&folder).join("text")).unwrap(),
        b"from next task\nsame\nlast\n"
    );
    task["task"].clone()
}

#[test]
fn goal_integration_a_new_task_in_a_verified_copy_is_still_proposed() {
    let (mut work, thread, saved, call) = ready_to_check("grep -qx 'from task' text");
    verify(&mut work.pair, &saved, &call);
    let source = &saved["sources"][0];
    let child = source["thread"].as_str().unwrap();
    let next = continue_copy(&mut work, &thread, child);
    assert_ne!(next, source["task"]);
    let pair = &mut work.pair;
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
    let current = inspect(pair, &saved);
    assert_eq!(current["verified"], true, "{current}");
    assert_eq!(current["receipt"]["sources"][0]["task"], source["task"], "{current}");
    assert_eq!(proposals(pair, &saved, 2), [source["copy"].as_str().unwrap()]);
}

#[test]
fn goal_integration_applying_the_latest_task_does_not_revive_older_proposals() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, _) = work.copy_of(&child);
    let next = continue_copy(&mut work, &thread, &child);
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let pair = &mut work.pair;
    let owner = json!({"goal":goal,"expected_revision":1});
    let apply = selection(pair, &project, &owner, &json!(copy));
    let saved = by_person(pair, &apply);
    assert_eq!(saved["state"], "applied", "{saved}");
    assert_eq!(saved["sources"][0]["task"], next, "{saved}");
    assert_eq!(
        fs::read(pair.project.join("text")).unwrap(),
        b"from next task\nsame\nlast\n"
    );
    assert!(proposals(pair, &saved, 2).is_empty());
    let (other, _) = work.child_of(&thread, "ending", &proposed());
    let (second, folder) = work.copy_of(&other);
    report_text(
        &mut work,
        &other,
        1,
        Path::new(&folder),
        "from next task\nsame\nnew ending\n",
    );
    let pair = &mut work.pair;
    let apply = selection(pair, &project, &owner, &json!(second));
    let latest = by_person(pair, &apply);
    assert_eq!(latest["state"], "applied", "{latest}");
    assert_ne!(saved["point"], latest["point"]);
    assert!(latest.get("other_application_tasks").is_none(), "{latest}");
    let old_point = inspect(pair, &saved);
    assert_eq!(
        old_point["receipt"]["other_application_tasks"],
        json!({(second): latest["sources"][0]["task"]})
    );
    let new_point = inspect(pair, &latest);
    assert_eq!(new_point["receipt"]["other_application_tasks"], json!({(copy):next}));
    assert!(proposals(pair, &latest, 3).is_empty());
}

#[test]
fn goal_integration_a_new_task_in_an_earlier_selection_is_still_proposed() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (first, _) = work.copy_of(&child);
    let (other, _) = work.child_of(&thread, "ending", &proposed());
    let (second, folder) = work.copy_of(&other);
    report_text(&mut work, &other, 1, Path::new(&folder), "start\nsame\nnew ending\n");
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let mut apply = |copy: &str| {
        let request = selection(&mut work.pair, &project, &owner, &json!(copy));
        let saved = by_person(&mut work.pair, &request);
        assert_eq!(saved["state"], "applied", "{saved}");
        saved
    };
    let earlier = apply(&first);
    let latest = apply(&second);
    assert!(proposals(&mut work.pair, &latest, 2).is_empty());
    let next = continue_copy(&mut work, &thread, &child);
    assert_ne!(next, earlier["sources"][0]["task"]);
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"from task\nsame\nnew ending\n"
    );
    assert_eq!(proposals(&mut work.pair, &latest, 3), [first.as_str()]);
    let journal = rusqlite::Connection::open(work.pair._dir.0.join("state/recovery.db")).unwrap();
    assert_eq!(
        journal
            .execute(
                "UPDATE integrations SET receipt=json_remove(receipt,'$.sources[0].task') WHERE point=?1",
                [earlier["point"].as_str().unwrap()],
            )
            .unwrap(),
        1
    );
    drop(journal);
    let legacy = inspect(&mut work.pair, &latest);
    assert_eq!(legacy["receipt"]["other_applications"][&first], "applied", "{legacy}");
    assert!(
        legacy["receipt"]["other_application_tasks"][&first].is_null(),
        "{legacy}"
    );
    assert!(legacy["receipt"]["fully_selected_tasks"][&first].is_null(), "{legacy}");
    assert_eq!(proposals(&mut work.pair, &latest, 3), [first]);
}

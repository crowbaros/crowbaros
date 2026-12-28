use super::*;

enum NextTurn {
    Message,
    WaitFromMessage,
}

fn wait_for_chapter(work: &mut Working, child: &str) {
    let reply = work.calls_tool(
        child,
        "set_wait",
        json!({"on":"file_changed","path":"text","note":"Review the map for the chapter."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
}

fn verified_chapter() -> (Working, String, String, Value) {
    let (mut work, thread, saved, check) = ready_to_check("grep -qx 'from task' text && test ! -e map.ppm");
    verify(&mut work.pair, &saved, &check);
    let child = saved["sources"][0]["thread"].as_str().unwrap().to_owned();
    assert!(proposals(&mut work.pair, &saved, 1).is_empty());
    (work, thread, child, saved)
}

fn wake(work: &mut Working, child: &str, turn: u64, folder: &str) {
    let path = Path::new(folder).join("text");
    fs::write(&path, fs::read(&path).unwrap()).unwrap();
    work.prompt_in(child, turn).unwrap();
}

fn finish_map(work: &mut Working, child: &str, turn: u64, folder: &str, image: bool) {
    assert_eq!(work.text("SELECT cwd FROM threads WHERE id=?1", child), folder);
    if image {
        draw_map(work, child, folder);
    }
    work.finishes(child, turn);
    let later = compared_turn(work, child, turn);
    let expected = if image {
        json!([{"path":"map.ppm","kind":"added","detail":"binary"}])
    } else {
        json!([])
    };
    assert_eq!(later["files"], expected, "{later}");
}

fn message(work: &mut Working, child: &str) {
    let send = json!({"op":"send","thread":child,"text":"Review the map for the chapter."});
    let sent = person(&mut work.pair, &send);
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], 2, "{sent}");
    work.prompt_in(child, 2).unwrap();
}

fn next_turn(work: &mut Working, child: &str, next: NextTurn, image: bool) {
    let (copy, folder) = work.copy_of(child);
    let task = work.task_id(child);
    assert_eq!(work.task_of(child), "done");
    message(work, child);
    let turn = match next {
        NextTurn::Message => 2,
        NextTurn::WaitFromMessage => {
            wait_for_chapter(work, child);
            finish_map(work, child, 2, &folder, false);
            wake(work, child, 3, &folder);
            3
        }
    };
    finish_map(work, child, turn, &folder, image);
    assert_eq!(work.text("SELECT copy_id FROM threads WHERE id=?1", child), copy);
    assert_eq!(work.task_id(child), task);
    assert_eq!(work.task_of(child), "done");
    assert_eq!(
        work.text("SELECT count(*)||'' FROM goal_turns WHERE assignment=?1", &task),
        "1"
    );
    assert_eq!(
        work.text("SELECT count(*)||'' FROM goal_turns WHERE thread=?1 AND turn>1", child),
        "0"
    );
}

fn apply_by_person(work: &mut Working, thread: &str, child: &str, paths: &[&str]) -> Value {
    let (copy, _) = work.copy_of(child);
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", thread);
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let (shown, request) = partial::preview(&mut work.pair, &project, &owner, &copy, paths);
    assert!(shown["digest"].is_string(), "{shown}");
    let saved = by_person(&mut work.pair, &request);
    assert_eq!(saved["state"], "applied", "{saved}");
    assert!(saved["parent"].is_null(), "{saved}");
    assert_eq!(saved["written"], json!(paths), "{saved}");
    assert_eq!(saved["sources"][0]["task"], work.task_id(child), "{saved}");
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"from task\nsame\nlast\n"
    );
    let reviewed = review(&mut work.pair, &saved);
    assert_eq!(reviewed["receipt"]["state"], "applied", "{reviewed}");
    assert!(reviewed["receipt"]["check"].is_null(), "{reviewed}");
    assert_eq!(reviewed["current"], true, "{reviewed}");
    assert_eq!(reviewed["check_current"], false, "{reviewed}");
    assert_eq!(reviewed["verified"], false, "{reviewed}");
    assert!(reviewed["recovery"]["digest"].is_string(), "{reviewed}");
    saved
}

fn after_application(next: NextTurn, image: bool) {
    let (mut work, thread, child, saved) = verified_chapter();
    let (copy, folder) = work.copy_of(&child);
    next_turn(&mut work, &child, next, image);
    let (status, compared) = finished_copy(&mut work, &thread, &child, 1);
    assert_eq!(status.tasks.len(), 1, "{status:?}");
    assert_eq!(status.tasks[0].id, saved["sources"][0]["task"], "{status:?}");
    assert_eq!(
        compared["changes"].as_array().unwrap().len(),
        1 + usize::from(image),
        "{compared}"
    );
    let owner = json!({"goal":saved["goal"]["goal"],"expected_revision":1});
    let selected = if image { "map.ppm" } else { "text" };
    let (preview, _) = partial::preview(&mut work.pair, &saved["project"], &owner, &copy, &[selected]);
    assert_eq!(preview["digest"].is_string(), image, "{preview}");
    assert_eq!(preview["files"][0]["unchanged"], !image, "{preview}");
    if image {
        assert_eq!(fs::read(Path::new(&folder).join("map.ppm")).unwrap(), IMAGE);
    }
    assert!(!work.pair.project.join("map.ppm").exists());
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"from task\nsame\nlast\n"
    );
    let current = inspect(&mut work.pair, &saved);
    assert_eq!(current["verified"], true, "{current}");
    let receipt: IntegrationReceipt = serde_json::from_value(current["receipt"].clone()).unwrap();
    let expected = if image {
        BTreeSet::from([copy.as_str()])
    } else {
        BTreeSet::new()
    };
    assert_eq!(receipt.proposed_copies(&status.tasks), expected, "{status:?} {current}");
}

#[test]
fn goal_integration_later_work_reopens_the_copy_selected_by_an_earlier_point() {
    for edit in [false, true] {
        let (mut work, thread, goal, first) = assigned_copy();
        let (second, _) = work.child_of(&thread, "ending", &proposed());
        let (chapter, _) = work.copy_of(&first);
        let (_, folder) = work.copy_of(&second);
        report_text(&mut work, &second, 1, Path::new(&folder), "start\nsame\nnew ending\n");
        let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
        let owner = json!({"goal":goal,"expected_revision":1});
        let mut apply = |child: &str| {
            let (copy, _) = work.copy_of(child);
            let (shown, request) = partial::preview(&mut work.pair, &project, &owner, &copy, &["text"]);
            assert!(shown["digest"].is_string(), "{shown}");
            let saved = by_person(&mut work.pair, &request);
            assert_eq!(saved["state"], "applied", "{saved}");
            saved
        };
        let earlier = apply(&first);
        let latest = apply(&second);
        assert_ne!(earlier["point"], latest["point"]);
        assert!(proposals(&mut work.pair, &latest, 2).is_empty());
        next_turn(&mut work, &first, NextTurn::Message, edit);
        let expected: Vec<_> = edit.then_some(chapter).into_iter().collect();
        assert_eq!(proposals(&mut work.pair, &latest, 2), expected);
        assert!(!work.pair.project.join("map.ppm").exists());
    }
}

#[test]
fn goal_integration_a_wait_from_a_later_message_can_add_an_image_in_a_verified_copy() {
    after_application(NextTurn::WaitFromMessage, true);
}

#[test]
fn goal_integration_a_wait_with_no_edits_keeps_the_selected_chapter_out_of_proposals() {
    after_application(NextTurn::WaitFromMessage, false);
}

#[test]
fn goal_integration_a_direct_message_that_adds_an_image_in_a_verified_copy_keeps_it_proposed() {
    after_application(NextTurn::Message, true);
}

#[test]
fn goal_integration_a_direct_message_with_no_edits_leaves_the_selected_chapter_out_of_proposals() {
    after_application(NextTurn::Message, false);
}

#[test]
fn goal_integration_a_pending_wait_holds_application_until_the_same_task_finishes_its_new_work() {
    let (mut work, thread, child) = chapter();
    let (copy, folder) = work.copy_of(&child);
    fs::write(Path::new(&folder).join("text"), "from task\nsame\nlast\n").unwrap();
    wait_for_chapter(&mut work, &child);
    work.done(&child, 1);
    let first = compared_turn(&mut work, &child, 1);
    assert_eq!(first["files"][0]["path"], "text", "{first}");
    let task = work.task_id(&child);
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    assert_eq!(work.task_of(&child), "done");
    let held = by_person(
        &mut work.pair,
        &json!({"op":"integrate-copies","project":project,
        "goal":{"goal":goal,"expected_revision":1},"action":{"type":"compare","copies":[copy]}}),
    );
    assert_eq!(held["reply"], "error", "{held}");
    assert!(
        held["message"]
            .as_str()
            .is_some_and(|reason| reason.contains("wait or schedule")),
        "{held}"
    );
    let parent = work.calls_tool(&thread, "integrate_task", json!({"task":task}));
    assert_eq!(parent["ok"], false, "{parent}");
    assert_eq!(work.pair.count("goal_integrations"), 0);
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"start\nsame\nlast\n"
    );
    wake(&mut work, &child, 2, &folder);
    finish_map(&mut work, &child, 2, &folder, true);
    assert_eq!(
        work.text("SELECT count(*)||'' FROM goal_turns WHERE assignment=?1", &task),
        "2"
    );
    let (status, _) = finished_copy(&mut work, &thread, &child, 1);
    assert_eq!(status.tasks[0].changed_files, None, "{status:?}");
    assert_eq!(status.proposed_copies(), BTreeSet::from([copy.as_str()]), "{status:?}");
    let saved = apply_by_person(&mut work, &thread, &child, &["map.ppm", "text"]);
    assert!(proposals(&mut work.pair, &saved, 1).is_empty());
    assert_eq!(fs::read(work.pair.project.join("map.ppm")).unwrap(), IMAGE);
    assert_eq!(saved["selected"].as_array().unwrap().len(), 2, "{saved}");
}

#[test]
fn goal_integration_a_new_assignment_can_wake_and_edit_after_the_earlier_selection_was_verified() {
    let (mut work, thread, child, saved) = verified_chapter();
    let (copy, folder) = work.copy_of(&child);
    let assignment = with("fake", &json!({"continue_child":child,"files":["map.ppm"]}));
    let next = receipt(&work.passes_on(&thread, "later-map", &assignment));
    let task = next["tasks"][0]["task"].as_str().unwrap();
    assert_ne!(saved["sources"][0]["task"], task, "{next}");
    assert_eq!(next["tasks"][0]["copy"]["copy_id"], copy, "{next}");
    work.prompt_in(&child, 2).unwrap();
    wait_for_chapter(&mut work, &child);
    work.done(&child, 2);
    let empty = compared_turn(&mut work, &child, 2);
    assert_eq!(empty["files"], json!([]), "{empty}");
    wake(&mut work, &child, 3, &folder);
    finish_map(&mut work, &child, 3, &folder, true);
    assert_eq!(
        work.text("SELECT count(*)||'' FROM goal_turns WHERE assignment=?1", task),
        "2"
    );
    assert!(!work.pair.project.join("map.ppm").exists());
    assert_eq!(inspect(&mut work.pair, &saved)["verified"], true);
    assert_eq!(proposals(&mut work.pair, &saved, 2), [copy]);
}

#[test]
fn goal_integration_a_direct_message_can_add_work_after_an_assignment_with_no_edits() {
    after_empty_assignment(true);
}

#[test]
fn goal_integration_an_empty_assignment_and_a_direct_answer_without_edits_leave_no_proposal() {
    after_empty_assignment(false);
}

fn after_empty_assignment(image: bool) {
    let (mut work, thread, child) = chapter();
    let (copy, _) = work.copy_of(&child);
    work.done(&child, 1);
    compared_turn(&mut work, &child, 1);
    let (before, _) = finished_copy(&mut work, &thread, &child, 1);
    assert_eq!(before.tasks[0].changed_files, Some(0), "{before:?}");
    assert!(before.proposed_copies().is_empty(), "{before:?}");
    next_turn(&mut work, &child, NextTurn::Message, image);
    let (after, compared) = finished_copy(&mut work, &thread, &child, 1);
    assert!(!work.pair.project.join("map.ppm").exists());
    if image {
        assert_eq!(compared["changes"][0]["path"], "map.ppm", "{compared}");
        assert_eq!(after.proposed_copies(), BTreeSet::from([copy.as_str()]), "{after:?}");
    } else {
        assert_eq!(compared["changes"], json!([]), "{compared}");
        assert!(after.proposed_copies().is_empty(), "{after:?}");
    }
}

#[test]
fn goal_integration_a_direct_message_to_a_helper_can_add_work_after_the_person_applies_the_chapter() {
    for edits in [true, false] {
        helper_leaves_copy(edits, true);
        helper_leaves_copy(edits, false);
    }
}

fn helper_leaves_copy(edits: bool, delete: bool) {
    let (mut work, thread, child) = chapter();
    let (copy, folder) = work.copy_of(&child);
    let helper = review_child(&mut work, &child, true);
    assert_eq!(work.text("SELECT copy_id FROM threads WHERE id=?1", &helper), "");
    work.finishes(&child, 1);
    compared_turn(&mut work, &child, 1);
    fs::write(Path::new(&folder).join("text"), "from task\nsame\nlast\n").unwrap();
    work.finishes(&helper, 1);
    compared_turn(&mut work, &helper, 1);
    work.prompt_in(&child, 2).unwrap();
    work.done(&child, 2);
    compared_turn(&mut work, &child, 2);
    let saved = apply_by_person(&mut work, &thread, &child, &["text"]);
    let (before, _) = finished_copy(&mut work, &thread, &child, 2);
    let first = inspect(&mut work.pair, &saved);
    let receipt: IntegrationReceipt = serde_json::from_value(first["receipt"].clone()).unwrap();
    assert!(receipt.proposed_copies(&before.tasks).is_empty(), "{before:?} {first}");
    message(&mut work, &helper);
    finish_map(&mut work, &helper, 2, &folder, edits);
    let helper_task = work.task_id(&helper);
    assert_eq!(
        work.pair
            .db
            .execute(
                "INSERT INTO goal_turns (id,thread,turn,goal,revision,assignment)
                 SELECT (SELECT coalesce(max(id),0)+1 FROM goal_turns),thread,2,goal,revision,?2
                 FROM goal_turns WHERE thread=?1 AND turn=1",
                [&helper, helper_task.as_str()],
            )
            .unwrap(),
        1
    );
    let check = |work: &mut Working| {
        let (status, compared) = finished_copy(work, &thread, &child, 2);
        assert_eq!(
            compared["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|change| change["path"] == "map.ppm"),
            edits,
            "{compared}"
        );
        assert!(!work.pair.project.join("map.ppm").exists());
        let current = inspect(&mut work.pair, &saved);
        assert_eq!(current["current"], true, "{current}");
        assert_eq!(current["verified"], false, "{current}");
        assert!(current["receipt"]["check"].is_null(), "{current}");
        let receipt: IntegrationReceipt = serde_json::from_value(current["receipt"].clone()).unwrap();
        let expected = if edits {
            BTreeSet::from([copy.as_str()])
        } else {
            BTreeSet::new()
        };
        assert_eq!(receipt.proposed_copies(&status.tasks), expected, "{status:?} {current}");
    };
    check(&mut work);
    if delete {
        let pair = &mut work.pair;
        let deleted = pair.service.handle_request(
            PERSON,
            true,
            false,
            &json!({"op":"delete","thread":helper}),
            &mut pair.log,
        );
        assert!(deleted.reply.is_none(), "{:?}", deleted.reply);
        pair.harness.push_event(HarnessEvent::SessionDeleted {
            thread_id: helper.clone(),
            result: Ok(()),
        });
        pair.service.on_harness_readable(&mut pair.log);
        work.rows_until(|w| w.text("SELECT count(*)||'' FROM threads WHERE id=?1", &helper) == "0");
    } else {
        assert_eq!(
            work.pair
                .db
                .execute(
                    "UPDATE threads SET cwd=?2 WHERE id=?1",
                    [helper.as_str(), work.pair.project.to_str().unwrap()]
                )
                .unwrap(),
            1
        );
    }
    check(&mut work);
    if edits {
        let map = apply_by_person(&mut work, &thread, &child, &["map.ppm"]);
        let (status, _) = finished_copy(&mut work, &thread, &child, 2);
        let applied = inspect(&mut work.pair, &map);
        let receipt: IntegrationReceipt = serde_json::from_value(applied["receipt"].clone()).unwrap();
        assert!(receipt.proposed_copies(&status.tasks).is_empty(), "{applied}");
        assert_eq!(fs::read(work.pair.project.join("map.ppm")).unwrap(), IMAGE);
    }
}

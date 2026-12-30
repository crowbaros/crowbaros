use super::asking::{FULL, assign, receipt, request};
use super::copies::{project, working};
use super::integration::{proposed, report_text};
use super::*;
use std::fs;
use std::path::PathBuf;

fn preview(thread: &str, scope: Value) -> Value {
    json!({"op":"preview-recovery-point","thread":thread,"scope":scope})
}

fn confirm(request: &Value, seen: &Value) -> Value {
    let mut apply = request.clone();
    apply["op"] = json!("restore-recovery-point");
    apply["digest"] = seen["digest"].clone();
    apply
}

fn reported(work: &mut Working, thread: &str, name: &str, text: &str) {
    let file = work.pair.project.join(name);
    fs::write(&file, text).unwrap();
    work.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: thread.into(),
        paths: vec![file],
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
}

#[test]
fn selective_undo_separates_tasks_and_a_person_in_one_file_even_within_one_second() {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let root = work.pair.project.clone();
    let text = root.join("text");
    fs::write(&text, "start\na\nmiddle\nb\nend\n").unwrap();
    let (one, _) = work.child_of(&parent, "first", &assign("fake"));
    let task = work.task_id(&one);
    report_text(&mut work, &one, 1, &root, "first\na\nmiddle\nb\nend\n");
    fs::write(&text, "first\na\nperson\nb\nend\n").unwrap();
    let (two, _) = work.child_of(&parent, "second", &assign("fake"));
    let latest = "first\na\nperson\nb\nsecond\n";
    report_text(&mut work, &two, 1, &root, latest);
    work.pair.db.execute(
        "UPDATE recovery_edits SET first_edited_at=(SELECT compared_at FROM turn_changes c JOIN turns t ON c.turn_id=t.id WHERE t.thread_id=?1)
         WHERE thread_id=?2", [&one, &two],
    ).unwrap();
    let turn = json!({"op":"preview-recovery-point","thread":one,"turn":1});
    let first = person(&mut work.pair, &turn);
    assert_eq!(first["files"][0]["outcome"], "keeps-later-edits", "{first}");
    let request = preview(&parent, json!({"kind":"task","task":task}));
    let seen = person(&mut work.pair, &request);
    assert_eq!(seen["files"], first["files"], "{seen}");
    assert_eq!(seen["files"][0]["threads"], json!([two]));
    assert_ne!(seen["digest"], first["digest"]);
    assert_eq!(fs::read_to_string(&text).unwrap(), latest);
    let mut work = work.restart();
    let done = person(&mut work.pair, &confirm(&request, &seen));
    assert_eq!(done["restored"], json!(["text"]), "{done}");
    assert_eq!(fs::read_to_string(&text).unwrap(), "start\na\nperson\nb\nsecond\n");
    let mut undo = request;
    undo["restore"] = done["restore"].clone();
    let mut work = work.restart();
    let seen = person(&mut work.pair, &undo);
    assert_eq!(seen["files"][0]["outcome"], "restores", "{seen}");
    assert!(seen["restores"].is_null(), "{seen}");
    assert_eq!(
        person(&mut work.pair, &confirm(&undo, &seen))["restored"],
        json!(["text"])
    );
    assert_eq!(fs::read_to_string(text).unwrap(), latest);
}

#[test]
fn selective_undo_previews_a_group_cancels_and_rechecks_all_members_before_writing() {
    let mut work = working(project(FULL));
    let root = work.pair.project.clone();
    fs::write(root.join("map"), "north").unwrap();
    let give = tool(
        &work.pair,
        "main",
        "delegate",
        request("pair", &[assign("fake"), assign("fake")]),
    );
    let group = receipt(&work.pair.response(&give));
    let [one, two] = [0, 1].map(|i| group["tasks"][i]["child"].as_str().unwrap().to_owned());
    let id = work.text("SELECT group_id FROM tasks WHERE child_thread=?1", &one);
    work.opens(&one, 1, MODEL);
    work.opens(&two, 1, MODEL);
    reported(&mut work, &one, "text", "chapter");
    reported(&mut work, &two, "map", "south");
    work.pair.harness.push_event(HarnessEvent::Act {
        thread_id: one.clone(),
        harness_call_id: "send".into(),
        is_new: true,
        kind: Some("other".into()),
        title: Some("Send the proof".into()),
        state: Some("done".into()),
        detail: Some("private details".into()),
    });
    work.done(&one, 1);
    work.done(&two, 1);
    work.rows_until(|work| work.pair.count("turn_changes WHERE compared_at IS NOT NULL") == 2);
    fs::write(root.join("aside"), "mine").unwrap();
    let review = preview(&work.parent, json!({"kind":"group","group":id}));
    let seen = person(&mut work.pair, &review);
    assert_eq!(seen["reply"], "recovery-preview", "{seen}");
    let files = seen["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|f| f["outcome"] == "restores"), "{seen}");
    assert_eq!(seen["other_acts"], 1);
    assert!(seen.to_string().contains("Send the proof"));
    assert!(!seen.to_string().contains("private details"));
    assert_eq!(fs::read(root.join("map")).unwrap(), b"south");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"chapter");
    let task = preview(&work.parent, json!({"kind":"task","task":group["tasks"][0]["task"]}));
    let partial = person(&mut work.pair, &task);
    assert_ne!(partial["digest"], seen["digest"]);
    let wrong = person(&mut work.pair, &confirm(&review, &partial));
    assert_eq!(wrong["stale"], true, "{wrong}");
    fs::write(root.join("map"), "my direction").unwrap();
    let stale = person(&mut work.pair, &confirm(&review, &seen));
    assert_eq!(stale["stale"], true, "{stale}");
    assert_eq!(stale["files"][1]["conflict"], "changed-since", "{stale}");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"chapter");
    let mut forced = confirm(&review, &stale);
    forced["include"] = json!(["map"]);
    assert_eq!(person(&mut work.pair, &forced)["reply"], "error");
    let done = person(&mut work.pair, &confirm(&review, &stale));
    assert_eq!(done["restored"], json!(["text"]), "{done}");
    assert_eq!(fs::read(root.join("text")).unwrap(), b"original");
    assert_eq!(fs::read(root.join("map")).unwrap(), b"my direction");
    assert_eq!(fs::read(root.join("aside")).unwrap(), b"mine");
}

#[test]
fn selective_undo_distinguishes_the_same_path_in_two_copies_or_a_copy_and_the_project() {
    for both_copies in [true, false] {
        let mut work = working(project(FULL));
        let original = work.pair.project.clone();
        let second = if both_copies { proposed() } else { assign("fake") };
        let give = tool(
            &work.pair,
            "main",
            "delegate",
            request("versions", &[proposed(), second]),
        );
        let group = receipt(&work.pair.response(&give));
        let [one, two] = [0, 1].map(|i| group["tasks"][i]["child"].as_str().unwrap().to_owned());
        let id = work.text("SELECT group_id FROM tasks WHERE child_thread=?1", &one);
        work.opens(&one, 1, MODEL);
        work.opens(&two, 1, MODEL);
        let first = PathBuf::from(work.copy_of(&one).1);
        let other = if both_copies {
            PathBuf::from(work.copy_of(&two).1)
        } else {
            original.clone()
        };
        report_text(&mut work, &one, 1, &first, "first");
        report_text(&mut work, &two, 1, &other, "second");
        let scope = json!({"kind":"group","group":id});
        let mut request = preview(&work.parent, scope.clone());
        assert_eq!(person(&mut work.pair, &preview(&one, scope))["reply"], "error");
        let seen = person(&mut work.pair, &request);
        let files = seen["files"].as_array().unwrap_or_else(|| panic!("{seen}"));
        assert_eq!(files.len(), 2, "{seen}");
        assert_ne!(files[0]["path"], files[1]["path"]);
        assert!(files.iter().all(|file| file["outcome"] == "restores"), "{seen}");
        let mut work = work.restart();
        let restored = person(&mut work.pair, &confirm(&request, &seen));
        assert_eq!(restored["restored"].as_array().map(Vec::len), Some(2), "{restored}");
        for folder in [&first, &other, &original] {
            assert_eq!(fs::read(folder.join("text")).unwrap(), b"original");
        }
        request["restore"] = restored["restore"].clone();
        let mut work = work.restart();
        let seen = person(&mut work.pair, &request);
        let returned = person(&mut work.pair, &confirm(&request, &seen));
        assert_eq!(returned["restored"].as_array().map(Vec::len), Some(2), "{returned}");
        assert_eq!(fs::read(first.join("text")).unwrap(), b"first");
        assert_eq!(fs::read(other.join("text")).unwrap(), b"second");
        if both_copies {
            assert_eq!(fs::read(original.join("text")).unwrap(), b"original");
        }
    }
}

#[test]
fn selective_undo_keeps_a_new_assignment_to_the_same_child_separate_from_the_first() {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let root = work.pair.project.clone();
    let text = root.join("text");
    fs::write(&text, "start\ngap\nend\n").unwrap();
    let (child, _) = work.child_of(&parent, "opening", &assign("fake"));
    let first = work.task_id(&child);
    report_text(&mut work, &child, 1, &root, "opening\ngap\nend\n");
    let mut assignment = assign("fake");
    assignment["continue_child"] = json!(child);
    let next = receipt(&work.passes_on(&parent, "closing", &assignment));
    assert_eq!(next["tasks"][0]["child"], child, "{next}");
    let second = &next["tasks"][0]["task"];
    assert_ne!(second, &json!(first));
    work.prompt_in(&child, 2).unwrap();
    report_text(&mut work, &child, 2, &root, "opening\ngap\nclosing\n");
    let mut work = work.restart();
    let request = preview(&parent, json!({"kind":"task","task": first}));
    let seen = person(&mut work.pair, &request);
    assert_eq!(seen["turns"], 1, "{seen}");
    assert_eq!(seen["files"][0]["outcome"], "keeps-later-edits", "{seen}");
    let other = preview(&parent, json!({"kind":"task","task": second}));
    let latest = person(&mut work.pair, &other);
    assert_eq!(latest["turns"], 1, "{latest}");
    assert_eq!(
        person(&mut work.pair, &confirm(&request, &seen))["restored"],
        json!(["text"])
    );
    assert_eq!(fs::read_to_string(&text).unwrap(), "start\ngap\nclosing\n");
    let stale = person(&mut work.pair, &confirm(&other, &latest));
    assert_eq!(stale["stale"], true, "{stale}");
    assert_eq!(stale["files"][0]["outcome"], "keeps-later-edits", "{stale}");
    assert_eq!(
        person(&mut work.pair, &confirm(&other, &stale))["restored"],
        json!(["text"])
    );
    assert_eq!(fs::read_to_string(&text).unwrap(), "start\ngap\nend\n");
}

#[test]
fn selective_undo_ties_tool_effects_to_the_assignment_across_child_continuations() {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let (child, _) = work.child_of(&parent, "chapter", &assign("fake"));
    let task = work.task_id(&child);
    let act = |work: &mut Working, id: &str| {
        work.pair.harness.push_event(HarnessEvent::Act {
            thread_id: child.clone(),
            harness_call_id: id.into(),
            is_new: true,
            kind: Some("other".into()),
            title: Some(id.into()),
            state: Some("done".into()),
            detail: None,
        });
        work.pair.service.on_harness_readable(&mut work.pair.log);
    };
    act(&mut work, "Proof");
    let (helper, _) = work.child_of(&child, "help", &assign("fake"));
    work.finishes(&helper, 1);
    work.finishes(&child, 1);
    assert!(work.prompt_in(&child, 2).is_some());
    act(&mut work, "Send");
    work.done(&child, 2);
    work.rows_until(|work| work.pair.count("turn_changes WHERE compared_at IS NOT NULL") >= 3);
    let request = preview(&parent, json!({"kind":"task","task":task}));
    let seen = person(&mut work.pair, &request);
    assert_eq!(seen["turns"], 2, "{seen}");
    for (i, title) in ["Send", "Proof"].into_iter().enumerate() {
        let effect = &seen["effects"][i];
        assert_eq!(effect["title"], title, "{seen}");
        assert_eq!(effect["task"], task, "{seen}");
        assert_eq!(effect["turn"], 2 - i, "{seen}");
    }
}

#[test]
fn selective_undo_keeps_the_rest_of_a_group_after_a_copy_is_removed() {
    missing_member("removed");
}

#[test]
fn selective_undo_keeps_the_rest_of_a_group_after_a_copy_is_replaced() {
    missing_member("replaced");
}

#[test]
fn selective_undo_keeps_the_rest_of_a_group_after_a_child_is_archived() {
    missing_member("archived");
}

#[test]
fn selective_undo_marks_a_group_incomplete_when_a_child_was_deleted() {
    missing_member("deleted");
}

#[test]
fn selective_undo_marks_a_group_incomplete_when_a_child_left_the_project() {
    missing_member("moved");
}

fn remove_copy(work: &mut Working, task: &Value, unique: bool) {
    let remove = json!({"op":"review-copies","type":"task","task":task});
    let review = asking::by_person(&mut work.pair, &remove);
    let confirm = |work: &mut Working, review: Value| {
        let remove = json!({"op":"remove-copies","confirmation":review["confirmation"]});
        asking::by_person(&mut work.pair, &remove)
    };
    let result = confirm(work, review);
    if unique {
        assert_eq!(result["discard"], true, "{result}");
    }
    let removed = if result["discard"] == true {
        confirm(work, result)
    } else {
        result
    };
    assert_eq!(removed["reply"], "copies-removed", "{removed}");
}

#[test]
fn selective_undo_can_be_taken_back_after_the_first_copy_is_removed() {
    take_back_after_removal(0);
}

#[test]
fn selective_undo_can_be_taken_back_after_the_second_copy_is_removed() {
    take_back_after_removal(1);
}

fn take_back_after_removal(removed: usize) {
    let mut work = working(project(FULL));
    let give = tool(
        &work.pair,
        "main",
        "delegate",
        request("versions", &[proposed(), proposed()]),
    );
    let group = receipt(&work.pair.response(&give));
    let children = [0, 1].map(|i| group["tasks"][i]["child"].as_str().unwrap().to_owned());
    let id = work.text("SELECT group_id FROM tasks WHERE child_thread=?1", &children[0]);
    let edits = ["first", "second"];
    let folders = [0, 1].map(|i| {
        work.opens(&children[i], 1, MODEL);
        PathBuf::from(work.copy_of(&children[i]).1)
    });
    for i in 0..2 {
        report_text(&mut work, &children[i], 1, &folders[i], edits[i]);
    }
    let request = preview(&work.parent, json!({"kind":"group","group":id}));
    let both = person(&mut work.pair, &request);
    let done = person(&mut work.pair, &confirm(&request, &both));
    assert_eq!(done["restored"].as_array().map(Vec::len), Some(2), "{done}");
    let mut take_back = request.clone();
    take_back["restore"] = done["restore"].clone();
    let full = person(&mut work.pair, &take_back);
    assert_eq!(full["files"].as_array().map(Vec::len), Some(2), "{full}");
    remove_copy(&mut work, &group["tasks"][removed]["task"], false);
    assert!(!folders[removed].exists());
    let survivor = 1 - removed;
    let file = folders[survivor].join("text");
    let mut work = work.restart();
    let partial = person(&mut work.pair, &request);
    assert_eq!(partial["incomplete"], true, "{partial}");
    assert_eq!(partial["restores"][0]["id"], done["restore"], "{partial}");
    let seen = person(&mut work.pair, &take_back);
    assert_eq!(seen["reply"], "recovery-preview", "{seen}");
    assert_eq!(seen["incomplete"], true, "{seen}");
    assert_eq!(seen["files"].as_array().map(Vec::len), Some(1), "{seen}");
    assert_eq!(seen["files"][0]["path"], "text", "{seen}");
    assert_eq!(seen["files"][0]["outcome"], "restores", "{seen}");
    let stale = person(&mut work.pair, &confirm(&take_back, &full));
    assert_eq!(stale["stale"], true, "{stale}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "original");
    let returned = person(&mut work.pair, &confirm(&take_back, &seen));
    assert_eq!(returned["restored"], json!(["text"]), "{returned}");
    assert_eq!(fs::read_to_string(file).unwrap(), edits[survivor]);
    assert!(!folders[removed].exists());
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
}

fn missing_member(reason: &str) {
    let mut work = working(project(FULL));
    let give = tool(
        &work.pair,
        "main",
        "delegate",
        request("versions", &[proposed(), proposed()]),
    );
    let group = receipt(&work.pair.response(&give));
    let [one, two] = [0, 1].map(|i| group["tasks"][i]["child"].as_str().unwrap().to_owned());
    let id = work.text("SELECT group_id FROM tasks WHERE child_thread=?1", &one);
    work.opens(&one, 1, MODEL);
    work.opens(&two, 1, MODEL);
    let first = PathBuf::from(work.copy_of(&one).1);
    let second = PathBuf::from(work.copy_of(&two).1);
    report_text(&mut work, &one, 1, &first, "first");
    report_text(&mut work, &two, 1, &second, "second");
    let request = preview(&work.parent, json!({"kind":"group","group":id}));
    let both = person(&mut work.pair, &request);
    assert_eq!(both["turns"], 2, "{both}");
    assert!(both["incomplete"].is_null(), "{both}");
    match reason {
        "removed" => {
            remove_copy(&mut work, &group["tasks"][0]["task"], true);
            assert!(!first.exists());
        }
        "archived" => archive(&mut work, &one, true),
        "replaced" => {
            fs::rename(&first, first.with_extension("saved")).unwrap();
            fs::create_dir(&first).unwrap();
            fs::write(first.join("text"), "first").unwrap();
        }
        "deleted" => {
            work.pair.db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
            assert_eq!(
                work.pair.db.execute("DELETE FROM threads WHERE id=?1", [&one]).unwrap(),
                1
            );
        }
        "moved" => {
            work.pair
                .db
                .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&one])
                .unwrap();
        }
        _ => unreachable!(),
    }
    let partial = person(&mut work.pair, &request);
    assert_eq!(partial["reply"], "recovery-preview", "{reason} {partial}");
    assert_eq!(partial["incomplete"], true, "{reason} {partial}");
    assert_eq!(partial["turns"], 1, "{partial}");
    assert_eq!(partial["files"][0]["outcome"], "restores", "{partial}");
    let stale = person(&mut work.pair, &confirm(&request, &both));
    assert_eq!(stale["stale"], true, "{stale}");
    assert_eq!(fs::read(second.join("text")).unwrap(), b"second");
    let done = person(&mut work.pair, &confirm(&request, &partial));
    assert_eq!(done["restored"], json!(["text"]), "{done}");
    assert_eq!(fs::read(second.join("text")).unwrap(), b"original");
    if first.exists() {
        assert_eq!(fs::read(first.join("text")).unwrap(), b"first");
    }
    let other = json!({"op":"preview-recovery-point","thread":one,"turn":1});
    assert_eq!(person(&mut work.pair, &other)["reply"], "error");
}

use super::asking::{FULL, assign, receipt, request};
use super::copies::{project, working};
use super::integration::report_text;
use super::*;
use std::fs;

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

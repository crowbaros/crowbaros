use super::asking::{FULL, receipt, request};
use super::copies::{copying, project, working};
use super::*;
use std::fs;
use std::path::Path;

fn proposed() -> Value {
    let mut assignment = copying(&json!({}));
    assignment["files"] = json!(["text"]);
    assignment
}

fn report(work: &mut Working, child: &str, path: &Path) {
    let file = path.join("text");
    fs::write(&file, "from task\nsame\nlast\n").unwrap();
    work.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: child.into(),
        paths: vec![file],
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
    work.done(child, 1);
    work.rows_until(|work| {
        work.text(
            "SELECT (c.compared_at IS NOT NULL)||'' FROM turn_changes c
        JOIN turns t ON t.id=c.turn_id WHERE t.thread_id=?1",
            child,
        ) == "1"
    });
}

fn integrate(pair: &mut Pair, args: Value) -> Value {
    let call = tool(pair, "main", "integrate_task", args);
    pair.response(&call)
}

fn success(pair: &mut Pair, args: Value) -> Value {
    let reply = integrate(pair, args);
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

#[test]
fn a_verified_giver_can_preview_and_apply_its_reported_edit_and_cannot_replay_the_preview() {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let original = work.pair.project.join("text");
    fs::write(&original, "start\nsame\nlast\n").unwrap();
    let (child, _) = work.child_of(&parent, "assignment", &proposed());
    let task = work.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let (copy, path) = work.copy_of(&child);
    let path = Path::new(&path);
    assert_eq!(integrate(&mut work.pair, json!({"task":task}))["ok"], false);
    report(&mut work, &child, path);
    fs::write(&original, "start\nsame\nlater\n").unwrap();
    fs::write(path.join("elsewhere"), "private alternative").unwrap();
    let pair = &mut work.pair;
    let shown = success(pair, json!({"task":task}));
    assert_eq!(shown["type"], "compared", "{shown}");
    assert_eq!(shown["changes"].as_array().unwrap().len(), 1);
    assert_eq!(shown["changes"][0]["copy"], copy);
    assert!(!shown.to_string().contains("private alternative"));
    let selected = json!([shown["changes"][0]["id"]]);
    let preview = success(pair, json!({"task":task,"selected":selected}));
    assert!(preview["digest"].is_string(), "{preview}");
    let apply = json!({"task":task,"selected":selected,"preview":preview["digest"]});
    assert_eq!(fs::read(&original).unwrap(), b"start\nsame\nlater\n");
    let saved = success(pair, apply.clone());
    assert_eq!(saved["state"], "applied", "{saved}");
    assert!(saved["check"].is_null());
    assert_eq!(saved["parent"], parent);
    assert_eq!(saved["sources"][0]["thread"], child);
    assert_eq!(saved["sources"][0]["task"], task);
    assert_eq!(fs::read(&original).unwrap(), b"from task\nsame\nlater\n");
    assert!(!pair.project.join("elsewhere").exists());
    assert_eq!(fs::read(path.join("elsewhere")).unwrap(), b"private alternative");
    assert_eq!(integrate(pair, apply)["ok"], false);
}

#[test]
fn competing_versions_wait_for_the_person_even_with_full_access_and_a_reported_edit() {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let give = tool(
        &work.pair,
        "main",
        "delegate",
        request("versions", &[proposed(), proposed()]),
    );
    let group = receipt(&work.pair.response(&give));
    let tasks = group["tasks"].as_array().unwrap();
    let mut copies = Vec::new();
    for task in tasks {
        let child = task["child"].as_str().unwrap();
        work.opens(child, 1, MODEL);
        let (id, path) = work.copy_of(child);
        copies.push(id);
        report(&mut work, child, Path::new(&path));
    }
    let task = &tasks[0]["task"];
    for args in [
        json!({"task":task}),
        json!({"task":task,"approved":true}),
        json!({"task":task,"force":true}),
        json!({"task":task,"copy":copies[0]}),
        json!({"task":task,"preview":"yes"}),
    ] {
        let held = integrate(&mut work.pair, args);
        assert_eq!(held["ok"], false, "{held}");
    }
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &parent);
    let compare = json!({"op":"integrate-copies","project":project,"action":{"type":"compare","copies":copies}});
    let manual = person(&mut work.pair, &compare);
    assert_eq!(manual["type"], "compared", "{manual}");
    assert_eq!(manual["changes"].as_array().unwrap().len(), 2);
    assert!(
        manual["changes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["needs_person"].is_string())
    );
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
}

#[test]
fn unclaimed_edits_or_promotion_never_allow_the_parent_to_take_work() {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let (child, _) = work.child_of(&parent, "assignment", &proposed());
    let task = work.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let (_, folder) = work.copy_of(&child);
    let path = Path::new(&folder).join("text");
    fs::write(&path, "only on disk").unwrap();
    work.done(&child, 1);
    assert_eq!(integrate(&mut work.pair, json!({"task":task}))["ok"], false);
    work.child = child;
    assert_eq!(work.promote()["reply"], "ok");
    assert_eq!(integrate(&mut work.pair, json!({"task":task}))["ok"], false);
    assert_eq!(fs::read(path).unwrap(), b"only on disk");
    assert_eq!(fs::read(work.pair.project.join("text")).unwrap(), b"original");
}

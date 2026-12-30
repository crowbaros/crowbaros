use super::asking::{FULL, by_person, receipt, request};
use super::copies::{copying, project, working};
use super::*;
use std::fs;
use std::path::Path;

pub(super) fn proposed() -> Value {
    let mut assignment = copying(&json!({}));
    assignment["files"] = json!(["text"]);
    assignment
}

pub(super) fn report(work: &mut Working, child: &str, path: &Path) {
    report_text(work, child, 1, path, "from task\nsame\nlast\n");
}

pub(super) fn report_text(work: &mut Working, child: &str, turn: u64, path: &Path, text: &str) {
    let file = path.join("text");
    fs::write(&file, text).unwrap();
    work.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: child.into(),
        paths: vec![file],
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
    work.done(child, turn);
    work.compared(child, turn);
}

impl Working {
    pub(super) fn compared(&mut self, child: &str, turn: u64) {
        let compared = format!(
            "SELECT EXISTS(SELECT 1 FROM turn_changes c JOIN turns t ON t.id=c.turn_id
                WHERE t.thread_id=?1 AND t.turn_number={turn} AND c.compared_at IS NOT NULL)||''"
        );
        self.rows_until(|work| work.text(&compared, child) == "1");
    }

    pub(super) fn all_compared(&mut self) {
        let comparing = "turn_changes c JOIN turns t ON t.id=c.turn_id
            WHERE t.state NOT IN ('working','interrupted') AND c.compared_at IS NULL";
        self.rows_until(|work| work.pair.count(comparing) == 0);
    }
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
    let group = pair
        ._dir
        .0
        .join("simulated-groups/threads")
        .join(&parent)
        .join("project-action");
    fs::create_dir_all(&group).unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    let project = &saved["project"];
    let update = by_person(
        pair,
        &json!({"op":"update-project", "project":project, "scripts":[
            {"id":"check","name":"Check the result","command":"grep -qx 'from task' text && grep -qx later text && test ! -e elsewhere && pwd"},
            {"id":"fail","name":"Second check","command":"exit 7"}
        ]}),
    );
    assert_eq!(update["reply"], "project-updated", "{update}");
    let review = json!({"op":"integrate-copies","project":project,"action":{"type":"review","point":saved["point"]}});
    let before = by_person(pair, &review);
    assert_eq!(before["checks"].as_array().unwrap().len(), 2);
    assert_eq!(before["check_current"], false);
    let check = |id: &str, point: &Value, revision: &Value| json!({"project":project,"script_id":id,"integration":point,"expected_revision":revision});
    let mut run = |args| {
        let call = tool(pair, "main", "run_project_script", args);
        pair.response(&call)
    };
    let point = &saved["point"];
    let revision = &update["revision"];
    assert_eq!(run(check("check", point, &json!("stale")))["ok"], false);
    assert_eq!(run(check("check", &json!("unknown"), revision))["ok"], false);
    assert_eq!(run(check("fail", point, revision))["ok"], false);
    let finished = run(check("check", point, revision));
    assert_eq!(finished["ok"], true, "{finished}");
    let verified = by_person(pair, &review);
    assert_eq!(verified["receipt"]["check"]["status"], "succeeded", "{verified}");
    assert_eq!(verified["receipt"]["earlier_checks"][0]["exit_code"], 7);
    assert_eq!(verified["check_current"], true);
    assert!(!verified.to_string().contains("stdout"));
    fs::write(pair.project.join("dependency"), "new source").unwrap();
    let stale = by_person(pair, &review);
    assert_eq!(stale["current"], true);
    assert_eq!(stale["check_current"], false);
    assert_eq!(stale["receipt"]["state"], "applied");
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

#[test]
fn stop_after_a_check_is_recorded_cannot_reverse_its_delivered_outcome() {
    check_stop(false);
}

#[test]
fn stop_during_a_check_is_delivered_and_recorded_as_stopped() {
    check_stop(true);
}

fn check_stop(early: bool) {
    let mut work = working(project(FULL));
    let parent = work.parent.clone();
    let (child, _) = work.child_of(&parent, "assignment", &proposed());
    let task = work.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let (_, folder) = work.copy_of(&child);
    report(&mut work, &child, Path::new(&folder));
    let pair = &mut work.pair;
    let shown = success(pair, json!({"task":task}));
    let selected = json!([shown["changes"][0]["id"]]);
    let preview = success(pair, json!({"task":task,"selected":selected}));
    let saved = success(
        pair,
        json!({"task":task,"selected":selected,"preview":preview["digest"]}),
    );
    let group = pair
        ._dir
        .0
        .join("simulated-groups/threads")
        .join(&parent)
        .join("project-action");
    fs::create_dir_all(&group).unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(group.join("cgroup.kill"), "").unwrap();
    let project = &saved["project"];
    let update = by_person(
        pair,
        &json!({"op":"update-project", "project":project, "scripts":[
            {"id":"check","name":"Check the result","command":"while test ! -e ../release-check; do sleep 0.01; done; grep -qx 'from task' text"}
        ]}),
    );
    assert_eq!(update["reply"], "project-updated", "{update}");
    let call = tool(
        pair,
        "main",
        "run_project_script",
        json!({
            "project":project,"script_id":"check","integration":saved["point"],"expected_revision":update["revision"]
        }),
    );
    assert!(pair.begin(&call).is_none());
    let deadline = Instant::now() + LIMIT;
    let run = loop {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(!effects.replies.iter().any(|reply| reply.peer_id == TOOL));
        if let Some(event) = effects
            .broadcasts
            .into_iter()
            .find(|event| event.message["event"] == "project-script")
        {
            break event.message["run_id"].clone();
        }
        assert!(Instant::now() < deadline, "missing start");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert!(run.is_string());
    if early {
        let stop = by_person(pair, &json!({"op":"cancel-project-script","run_id":run}));
        assert_eq!(stop["reply"], "ok", "{stop}");
        let finished = project_reply(&mut pair.service, &mut pair.log, TOOL);
        assert_eq!(finished["ok"], false, "{finished}");
        let delivered: Value = serde_json::from_str(finished["text"].as_str().unwrap()).unwrap();
        assert_eq!(delivered["status"], "stopped", "{delivered}");
        let review = by_person(
            pair,
            &json!({
                "op":"integrate-copies","project":project,"action":{"type":"review","point":saved["point"]}
            }),
        );
        assert_eq!(review["receipt"]["check"]["run"], run);
        assert_eq!(review["receipt"]["check"]["status"], delivered["status"]);
        return;
    }
    fs::write(pair.project.join("../release-check"), "").unwrap();
    let db = rusqlite::Connection::open(pair._dir.0.join("state/recovery.db")).unwrap();
    loop {
        let finished: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM integrations WHERE point=?1 AND receipt->>'$.check.run'=?2 AND receipt->>'$.check.status'='succeeded')",
            [saved["point"].as_str().unwrap(), run.as_str().unwrap()], |row| row.get(0)
        ).unwrap();
        if finished {
            break;
        }
        assert!(Instant::now() < deadline, "missing recorded result");
        std::thread::sleep(Duration::from_millis(1));
    }
    let stop = by_person(pair, &json!({"op":"cancel-project-script","run_id":run}));
    let finished = project_reply(&mut pair.service, &mut pair.log, TOOL);
    assert_eq!(finished["ok"], true, "stop {stop}, result {finished}");
    assert_eq!(stop["reply"], "error", "{stop}");
}

#[test]
fn auto_brings_back_only_reported_edits_with_a_recovery_point_and_asks_to_run_a_saved_action() {
    for (kind, mode, target) in [
        (HarnessKind::ClaudeCode, "auto", "antigravity"),
        (HarnessKind::Antigravity, "auto", "claude"),
        (HarnessKind::Codex, "workspace-write+automatic", "claude"),
    ] {
        let mut work = super::asking::parent_on(kind, mode);
        let original = work.pair.project.join("text");
        fs::write(&original, "start\nsame\nlast\n").unwrap();
        let parent = work.parent.clone();
        let mut assignment = super::asking::with(target, &super::copies::own());
        assignment["files"] = json!(["text"]);
        let given = work.give_auto(&parent, "assignment", &[assignment]);
        let child = given["tasks"][0]["child"].as_str().unwrap();
        let task = work.text("SELECT id FROM tasks WHERE child_thread=?1", child);
        let (_, path) = work.copy_of(child);
        report(&mut work, child, Path::new(&path));
        let pair = &mut work.pair;
        if kind == HarnessKind::Codex {
            pair.harness.require_bridge_confirmation();
        }
        let shown = success(pair, json!({"task":task}));
        let selected = json!([shown["changes"][0]["id"]]);
        let preview = success(pair, json!({"task":task,"selected":selected}));
        let apply = json!({"task":task,"selected":selected,"preview":preview["digest"]});
        let saved = success(pair, apply.clone());
        assert_eq!(saved["state"], "applied", "{saved}");
        assert!(saved["point"].is_string(), "{saved}");
        assert_eq!(fs::read(&original).unwrap(), b"from task\nsame\nlast\n");
        assert_eq!(integrate(pair, apply)["ok"], false);
        let project = &saved["project"];
        let update = by_person(
            pair,
            &json!({"op":"update-project","project":project,"scripts":[{"id":"check","name":"Check","command":"true"}]}),
        );
        assert_eq!(update["reply"], "project-updated", "{update}");
        let call = tool(
            pair,
            "main",
            "run_project_script",
            json!({"project":project,"script_id":"check","expected_revision":update["revision"]}),
        );
        let card = pair.request(&call);
        assert!(card["detail"].as_str().unwrap().contains("true"), "{card}");
        assert_eq!(pair.answer(&card, "no")["reply"], "ok");
        assert_eq!(pair.next()["ok"], false);
    }
}

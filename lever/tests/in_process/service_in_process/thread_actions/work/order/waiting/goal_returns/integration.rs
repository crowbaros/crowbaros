mod notices;

use super::super::super::super::integration::{proposed, report, report_text};
use super::*;
use std::fs;
use std::path::Path;

fn assigned_copy() -> (Working, String, String, String) {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    fs::write(work.pair.project.join("text"), "start\nsame\nlast\n").unwrap();
    let (child, _) = work.child_of(&thread, "map", &proposed());
    let (_, folder) = work.copy_of(&child);
    report(&mut work, &child, Path::new(&folder));
    (work, thread, goal, child)
}

#[test]
fn goal_integration_a_continued_copy_keeps_its_owning_goal() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, folder) = work.copy_of(&child);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let assignment = with("fake", &json!({"continue_child":child}));
    let again = receipt(&work.passes_on(&thread, "again", &assignment));
    assert_eq!(again["tasks"][0]["child"], child, "{again}");
    assert_eq!(again["tasks"][0]["copy"]["copy_id"], copy, "{again}");
    work.prompt_in(&child, 2)
        .expect("the same child continues in the same copy");
    work.done(&child, 2);
    let another = person(
        &mut work.pair,
        &json!({"op":"change-goal","version":1,"project":project,
        "thread":thread,"key":format!("{:032x}",2),"change":{"kind":"add","turn":1,"text":"Proof the key"}}),
    );
    assert_eq!(another["reply"], "goal-changed", "{another}");
    let compare = |owner: &Value| {
        json!({"op":"integrate-copies","project":project,
        "goal":{"goal":owner,"expected_revision":1},"action":{"type":"compare","copies":[copy]}})
    };
    let wrong = by_person(&mut work.pair, &compare(&another["goal"]["goal"]));
    assert_eq!(wrong["reply"], "error", "{wrong}");
    assert!(
        wrong["message"].as_str().is_some_and(|reason| reason.contains("goal")),
        "{wrong}"
    );
    let right = by_person(&mut work.pair, &compare(&json!(goal)));
    assert_eq!(right["type"], "compared", "{right}");
    assert_eq!(right["goal"]["goal"], goal, "{right}");
    assert_eq!(right["changes"][0]["copy"], copy, "{right}");
    assert_eq!(
        fs::read(Path::new(&folder).join("text")).unwrap(),
        b"from task\nsame\nlast\n"
    );
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"start\nsame\nlast\n"
    );
}

#[test]
fn goal_integration_a_copy_used_for_two_revisions_requires_the_person_to_choose_the_current_one() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, folder) = work.copy_of(&child);
    let first = work.task_id(&child);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    assert_eq!(work.reads(&thread, &child).0["state"], "done");
    work.finishes(&thread, 2);
    let edit = json!({"op":"change-goal","version":1,"project":project,"thread":thread,
        "key":format!("{:032x}",2),"change":{"kind":"edit","goal":goal,
            "expected_revision":1,"text":"Review the revised chapter"}});
    let revised = person(&mut work.pair, &edit);
    assert_eq!(revised["goal"]["revision"], 2, "{revised}");
    let current = json!({"goal":goal,"expected_revision":2});
    let send = json!({"op":"send","thread":thread,"conversation":project,"draft_key":"revised-chapter",
        "expected_mode":FULL,"workspace":{"type":"root","folder":work.pair.project},
        "goal":current,"text":"Check the chapter again."});
    let sent = by_person(&mut work.pair, &send);
    let turn = sent["turn"].as_u64().unwrap_or_else(|| panic!("{sent}"));
    work.prompt_in(&thread, turn).unwrap();
    let assignment = with("fake", &json!({"continue_child":child,"files":["text"]}));
    let again = receipt(&work.passes_on(&thread, "revised-chapter", &assignment));
    let second = again["tasks"][0]["task"].as_str().unwrap_or_else(|| panic!("{again}"));
    assert_eq!(again["tasks"][0]["copy"]["copy_id"], copy, "{again}");
    assert_ne!(second, first, "{again}");
    work.prompt_in(&child, 2).unwrap();
    report_text(
        &mut work,
        &child,
        2,
        Path::new(&folder),
        "second revision\nsame\nlast\n",
    );
    let revisions = work
        .pair
        .db
        .prepare(
            "SELECT w.revision FROM tasks t JOIN goal_group_origins w ON w.group_id=t.group_id
         WHERE t.child_thread=?1 AND w.goal=?2 ORDER BY t.child_turn",
        )
        .unwrap()
        .query_map([&child, &goal], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(revisions, [1, 2]);

    let mut request = json!({"op":"integrate-copies","project":project,"action":{"type":"compare","copies":[copy]}});
    let implicit = by_person(&mut work.pair, &request);
    assert_eq!(implicit["reply"], "error", "{implicit}");
    assert!(
        implicit["message"]
            .as_str()
            .is_some_and(|text| text.contains("goal revision")),
        "{implicit}"
    );
    request["goal"] = json!({"goal":goal,"expected_revision":1});
    let stale = by_person(&mut work.pair, &request);
    assert_eq!(stale["reply"], "error", "{stale}");
    request["goal"] = current;
    let compared = by_person(&mut work.pair, &request);
    assert_eq!(compared["type"], "compared", "{compared}");
    assert_eq!(compared["goal"]["goal"], goal, "{compared}");
    assert_eq!(compared["goal"]["revision"], 2, "{compared}");
    assert_eq!(compared["sources"][0]["task"], second, "{compared}");
    assert!(compared["changes"][0]["needs_person"].is_string(), "{compared}");
    let selected = json!([compared["changes"][0]["id"]]);
    request["action"] = json!({"type":"preview","copies":[copy],"selected":selected});
    let preview = by_person(&mut work.pair, &request);
    assert!(preview["digest"].is_string(), "{preview}");
    for task in [first.as_str(), second] {
        for arguments in [
            json!({"task":task}),
            json!({"task":task,"selected":selected,"preview":preview["digest"]}),
        ] {
            let held = work.calls_tool(&thread, "integrate_task", arguments);
            assert_eq!(held["ok"], false, "{held}");
        }
    }
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"start\nsame\nlast\n"
    );
    request["action"] = json!({"type":"apply","copies":[copy],"selected":selected,"preview":preview["digest"]});
    let applied = by_person(&mut work.pair, &request);
    assert_eq!(applied["state"], "applied", "{applied}");
    assert_eq!(applied["goal"]["revision"], 2, "{applied}");
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"second revision\nsame\nlast\n"
    );
}

fn ready_to_check(command: &str) -> (Working, String, Value, Value) {
    ready_with_scripts(json!([{"id":"proof","name":"Proof","command":command}]))
}

fn prepare_script_group(pair: &mut Pair, thread: &str) {
    let group = pair
        .service
        .place_thread_for_test(thread)
        .unwrap()
        .join("project-action");
    fs::create_dir_all(&group).unwrap();
    for (name, value) in [
        ("cgroup.procs", ""),
        ("cgroup.events", "populated 0\n"),
        ("cgroup.kill", ""),
    ] {
        fs::write(group.join(name), value).unwrap();
    }
}

fn ready_with_scripts(scripts: Value) -> (Working, String, Value, Value) {
    ready_with_file(assigned_copy(), "text", scripts)
}

fn ready_with_file(
    (mut work, thread, goal, child): (Working, String, String, String),
    path: &str,
    scripts: Value,
) -> (Working, String, Value, Value) {
    let task = work.task_id(&child);
    let session = work.turn_to(&thread);
    let pair = &mut work.pair;
    let mut integrate = |args| {
        let call = tool(pair, &session, "integrate_task", args);
        let answer = pair.response(&call);
        assert_eq!(answer["ok"], true, "{answer}");
        serde_json::from_str::<Value>(answer["text"].as_str().unwrap()).unwrap()
    };
    let changes = integrate(json!({"task":task}));
    let edit = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|change| change["path"] == path)
        .unwrap_or_else(|| panic!("{changes}"));
    let selected = json!([edit["id"]]);
    let preview = integrate(json!({"task":task,"selected":selected}));
    let saved = integrate(json!({"task":task,"selected":selected,"preview":preview["digest"]}));
    assert_eq!(saved["state"], "applied", "{saved}");
    assert_eq!(saved["parent"], thread, "{saved}");
    assert_eq!(saved["sources"][0]["task"], task, "{saved}");
    assert_eq!(saved["written"], json!([path]), "{saved}");
    assert_eq!(saved["goal"]["goal"], goal, "{saved}");
    let project = &saved["project"];
    prepare_script_group(pair, &thread);
    let update = by_person(
        pair,
        &json!({"op":"update-project","project":project,"scripts":scripts}),
    );
    assert_eq!(update["reply"], "project-updated", "{update}");
    let call = tool(
        pair,
        &session,
        "run_project_script",
        json!({"project":project,
        "script_id":"proof","integration":saved["point"],"expected_revision":update["revision"]}),
    );
    (work, thread, saved, call)
}

fn start_check(pair: &mut Pair, call: &Value) -> Value {
    assert_eq!(pair.begin(call), None);
    let deadline = Instant::now() + LIMIT;
    loop {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(
            !effects.replies.iter().any(|reply| reply.peer_id == TOOL),
            "The check ended before it could be stopped"
        );
        if let Some(event) = effects
            .broadcasts
            .iter()
            .find(|event| event.message["event"] == "project-script")
        {
            let run = event.message["run_id"].clone();
            assert!(run.is_string());
            assert!(effects.broadcasts.iter().any(|notice| notice.thread_id == "@projects"
                && notice.message["event"] == "goals-changed"
                && notice.message["check_run"] == run));
            return run;
        }
        assert!(Instant::now() < deadline, "No project check started");
        std::thread::yield_now();
    }
}

fn activity_for_check(pair: &mut Pair, query: Value) -> Value {
    by_person(pair, &json!({"op":"inspect-activity","request":1,"query":query}))["report"].clone()
}

#[test]
fn machine_activity_tracks_copy_changes_during_folder_checks_and_before_the_write() {
    let (mut work, thread, goal, child) = assigned_copy();
    let (copy, _) = work.copy_of(&child);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let pair = &mut work.pair;
    let mut request = json!({"op":"integrate-copies","project":project,
        "goal":{"goal":goal,"expected_revision":1},"action":{"type":"compare","copies":[copy]}});
    let changes = by_person(pair, &request);
    assert_eq!(changes["type"], "compared", "{changes}");
    let selected = json!([changes["changes"][0]["id"]]);
    request["action"] = json!({"type":"preview","copies":[copy],"selected":selected});
    let preview = by_person(pair, &request);
    assert!(preview["digest"].is_string(), "{preview}");
    request["action"] = json!({"type":"apply","copies":[copy],"selected":selected,"preview":preview["digest"]});
    let query = json!({"action":"preview","thread":thread});
    let confirm = |report: &Value| json!({"action":"stop","thread":thread,"preview":report["preview"]});
    let before = activity_for_check(pair, query.clone());
    let peer = 82;
    let accepted = pair.service.handle_request(peer, true, false, &request, &mut pair.log);
    assert!(accepted.reply.is_none(), "{:?}", accepted.reply);
    let pending = activity_for_check(pair, query.clone());
    let stale = activity_for_check(pair, confirm(&before));
    assert_eq!(stale["view"], "unavailable", "{stale} {pending}");
    let action = &pending["targets"][0]["actions"][0];
    assert_eq!(action["name"], "Apply changes");
    assert_eq!(action["pending"], true);
    let deadline = Instant::now() + LIMIT;
    let running = loop {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(!effects.replies.iter().any(|reply| reply.peer_id == peer));
        let now = activity_for_check(pair, query.clone());
        if now["preview"] != pending["preview"] {
            break now;
        }
        assert!(Instant::now() < deadline, "{now}");
        std::thread::yield_now();
    };
    assert_eq!(
        running["targets"][0]["actions"],
        json!([{"name":"Apply changes","run":action["run"]}])
    );
    assert_eq!(activity_for_check(pair, confirm(&pending))["view"], "unavailable");
    let stopped = activity_for_check(pair, confirm(&running));
    assert_eq!(stopped["view"], "stopped", "{stopped}");
    let refused = project_reply(&mut pair.service, &mut pair.log, peer);
    assert_eq!(refused["reply"], "error", "{refused}");
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"start\nsame\nlast\n");
}

#[test]
fn machine_activity_includes_a_standalone_check_when_stopping_its_goal_thread() {
    stop_goal_check(false);
}

#[test]
fn machine_activity_can_cancel_a_reviewed_goal_check_before_it_starts() {
    stop_goal_check(true);
}

fn stop_goal_check(before_start: bool) {
    let (mut work, thread, saved, call) = ready_to_check("sleep 3");
    let pair = &mut work.pair;
    let query = json!({"action":"preview","thread":thread});
    let before = activity_for_check(pair, query.clone());
    assert_eq!(before["view"], "preview", "{before}");
    let request = json!({"op":"integrate-copies","project":saved["project"],
        "goal":{"goal":saved["goal"]["goal"],"expected_revision":1},
        "action":{"type":"check","point":saved["point"],"script":"proof","revision":call["arguments"]["expected_revision"]}});
    let peer = 82;
    let started = pair.service.handle_request(peer, true, false, &request, &mut pair.log);
    assert!(started.reply.is_none(), "{:?}", started.reply);
    let confirm = |report: &Value| json!({"action":"stop","thread":thread,"preview":report["preview"]});
    let pending = activity_for_check(pair, query.clone());
    let stale = activity_for_check(pair, confirm(&before));
    assert_eq!(stale["view"], "unavailable", "{stale} {pending}");
    let action = &pending["targets"][0]["actions"][0];
    assert_eq!(action["name"], "Proof");
    assert_eq!(action["pending"], true);
    assert!(action["run"].is_string());
    assert_eq!(activity_for_check(pair, query.clone()), pending);
    if before_start {
        assert_eq!(activity_for_check(pair, confirm(&pending))["view"], "stopped");
        let reply = project_reply(&mut pair.service, &mut pair.log, peer);
        assert_eq!(reply["reply"], "error", "{reply}");
        assert!(
            reply["message"].as_str().unwrap().contains("before it began"),
            "{reply}"
        );
        return;
    }
    let deadline = Instant::now() + LIMIT;
    let run = loop {
        let effects = pair.service.on_wake(&mut pair.log);
        if let Some(reply) = effects.replies.iter().find(|reply| reply.peer_id == peer) {
            panic!("Check ended before starting: {}", reply.message);
        }
        if let Some(event) = effects
            .broadcasts
            .iter()
            .find(|event| event.message["event"] == "project-script")
        {
            assert!(event.message["thread_id"].is_null());
            assert_eq!(event.message["status"], "starting");
            break event.message["run_id"].clone();
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    let after = activity_for_check(pair, query);
    let stale = activity_for_check(pair, confirm(&pending));
    assert_eq!(stale["view"], "unavailable", "{stale} {after}");
    assert_eq!(after["targets"][0]["actions"], json!([{"run":run,"name":"Proof"}]));
    let stopped = activity_for_check(pair, confirm(&after));
    assert_eq!(stopped["view"], "stopped", "{stopped}");
    project_reply(&mut pair.service, &mut pair.log, peer);
}

#[test]
fn goal_integration_stop_reaches_the_active_project_check_and_preserves_the_applied_point() {
    let (mut work, thread, saved, call) = ready_to_check("sleep 3 && grep -qx 'from task' text");
    let pair = &mut work.pair;
    let run = start_check(pair, &call);
    let preview = activity_for_check(pair, json!({"action":"preview","thread":thread}));
    assert_eq!(preview["targets"][0]["actions"], json!([{"run":run,"name":"Proof"}]));
    let project = &saved["project"];
    let goal = &saved["goal"]["goal"];
    let stop = by_person(
        pair,
        &json!({"op":"change-goal","version":1,"thread":thread,"project":project,
        "key":format!("{:032x}",2),"change":{"kind":"stop","goal":goal,"expected_revision":1}}),
    );
    assert_eq!(stop["goal"]["state"], "stopped", "{stop}");
    let done = project_reply(&mut pair.service, &mut pair.log, TOOL);
    assert_eq!(done["ok"], false, "{done}");
    let review = by_person(
        pair,
        &json!({"op":"integrate-copies","project":project,
        "action":{"type":"review","point":saved["point"]}}),
    );
    assert_eq!(review["receipt"]["check"]["run"], run, "{review}");
    assert_eq!(review["receipt"]["check"]["status"], "stopped", "{review}");
    assert_eq!(review["receipt"]["goal"]["state"], "stopped", "{review}");
    assert_eq!(review["verified"], false, "{review}");
    assert_eq!(review["checks"], json!([]), "{review}");
    assert!(review["recovery"]["digest"].is_string(), "{review}");
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
}

#[test]
fn goal_integration_an_independent_follow_up_cannot_hide_the_goal_that_produced_the_copy() {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let original = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    let another = person(
        &mut work.pair,
        &json!({"op":"change-goal","version":1,"project":project,
        "thread":thread,"key":format!("{:032x}",2),"change":{"kind":"add","turn":1,"text":"Proof the key"}}),
    );
    assert_eq!(another["reply"], "goal-changed", "{another}");
    fs::write(work.pair.project.join("text"), "start\nsame\nlast\n").unwrap();
    let (middle, _) = work.child_of(&thread, "editor", &assign("fake"));
    let (child, _) = work.child_of(&middle, "chapter", &proposed());
    let (copy, folder) = work.copy_of(&child);
    report(&mut work, &child, Path::new(&folder));
    assert_eq!(work.reads(&middle, &child).0["state"], "done");
    work.done(&middle, 1);
    let task = work.task_id(&middle);
    let stopped = person(
        &mut work.pair,
        &json!({"op":"change-goal","version":1,"project":project,
        "thread":thread,"key":format!("{:032x}",3),"change":{"kind":"stop","goal":original,"expected_revision":1}}),
    );
    assert_eq!(stopped["goal"]["state"], "stopped", "{stopped}");
    let independent = person(&mut work.pair, &json!({"op":"promote","thread":middle,"task":task}));
    assert_eq!(independent["reply"], "ok", "{independent}");
    let continued = person(
        &mut work.pair,
        &json!({"op":"send","thread":middle,"text":"Check spelling"}),
    );
    assert_eq!(continued["turn"], 2, "{continued}");
    work.prompt_in(&middle, 2).unwrap();
    let again = receipt(&work.passes_on(&middle, "spelling", &with("fake", &json!({"continue_child":child}))));
    assert_eq!(again["tasks"][0]["copy"]["copy_id"], copy, "{again}");
    work.prompt_in(&child, 2).unwrap();
    work.done(&child, 2);
    let origins = work
        .pair
        .db
        .prepare(
            "SELECT w.goal FROM tasks t
            LEFT JOIN goal_group_origins w ON w.group_id=t.group_id
            WHERE t.child_thread=?1 ORDER BY t.child_turn",
        )
        .unwrap()
        .query_map([&child], |row| row.get::<_, Option<String>>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(origins, [Some(original), None]);
    let compare = |owner: &Value| {
        json!({"op":"integrate-copies","project":project,
        "goal":{"goal":owner,"expected_revision":1},"action":{"type":"compare","copies":[copy]}})
    };
    let wrong = by_person(&mut work.pair, &compare(&another["goal"]["goal"]));
    assert_eq!(
        wrong["reply"], "error",
        "The earlier assignment still owns this proposal: {wrong}"
    );
    assert!(
        wrong["message"].as_str().is_some_and(|reason| reason.contains("goal")),
        "{wrong}"
    );
    assert_eq!(
        fs::read(Path::new(&folder).join("text")).unwrap(),
        b"from task\nsame\nlast\n"
    );
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"start\nsame\nlast\n"
    );
}

mod assignments;
mod comparison;
mod continued;
mod partial;
mod settlement;

use super::*;
use crowbar_lever::service::Broadcast;
use crowbar_protocol::lever::{GoalStatus, IntegrationReceipt};

const IMAGE: &[u8] = b"P6\n1 1\n255\n\0\0\xff";

fn draw_map(work: &mut Working, child: &str, folder: &str) {
    let path = Path::new(folder).join("map.ppm");
    fs::write(&path, IMAGE).unwrap();
    work.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: child.into(),
        paths: vec![path],
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
}

fn inspect(pair: &mut Pair, saved: &Value) -> Value {
    let read = json!({"op":"integrate-copies","project":saved["project"],
        "action":{"type":"inspect","point":saved["point"]}});
    let result = by_person(pair, &read);
    assert_eq!(result["type"], "inspection", "{result}");
    assert_eq!(result["receipt"]["point"], saved["point"], "{result}");
    result
}

fn review(pair: &mut Pair, saved: &Value) -> Value {
    let result = person(
        pair,
        &json!({"op":"integrate-copies","project":saved["project"],
        "action":{"type":"review","point":saved["point"]}}),
    );
    assert_eq!(result["type"], "review", "{result}");
    assert_eq!(result["receipt"]["point"], saved["point"], "{result}");
    result
}

fn compared_turn(work: &mut Working, child: &str, turn: u64) -> Value {
    let compared = format!(
        "SELECT EXISTS(SELECT 1 FROM turn_changes c JOIN turns t ON t.id=c.turn_id
         WHERE t.thread_id=?1 AND t.turn_number={turn} AND c.compared_at IS NOT NULL AND NOT c.incomplete)||''"
    );
    work.rows_until(|work| work.text(&compared, child) == "1");
    by_person(&mut work.pair, &json!({"op":"read-changes","thread":child,"turn":turn}))
}

#[test]
fn goal_integration_a_disconnected_check_reports_its_recorded_ending_to_watchers_only() {
    let (mut work, thread, saved, call) = ready_to_check("sleep 3 && grep -qx 'from task' text");
    let pair = &mut work.pair;
    let run = start_check(pair, &call);
    pair.service.on_peer_gone(TOOL);
    let deadline = Instant::now() + LIMIT;
    let notices = loop {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != TOOL));
        if effects.broadcasts.iter().any(|event| {
            event.message["event"] == "project-script"
                && event.message["run_id"] == run
                && event.message["status"] == "stopped"
        }) {
            break effects.broadcasts;
        }
        assert!(Instant::now() < deadline, "The disconnected check never stopped");
        std::thread::yield_now();
    };
    let result = inspect(pair, &saved);
    assert_eq!(result["verified"], false, "{result}");
    assert_eq!(result["receipt"]["check"]["run"], run, "{result}");
    assert_eq!(result["receipt"]["check"]["status"], "stopped", "{result}");
    assert!(notices.iter().any(|event| event.thread_id == "@projects"
        && event.message["event"] == "files-edited"
        && event.message["run_id"] == run));
    assert!(
        notices.iter().any(|event| event.thread_id == "@projects"
            && event.message["event"] == "goals-changed"
            && event.message["thread"] == thread
            && event.message["project"] == saved["project"]
            && event.message["check_run"] == run),
        "Watchers saw the check start but never heard that its stopped result was saved"
    );
}

fn selection(pair: &mut Pair, project: &Value, goal: &Value, copy: &Value) -> Value {
    let request = |action| json!({"op":"integrate-copies","project":project,"goal":goal,"action":action});
    let view = by_person(pair, &request(json!({"type":"compare","copies":[copy]})));
    assert_eq!(view["type"], "compared", "{view}");
    assert_eq!(view["changes"].as_array().unwrap().len(), 1, "{view}");
    let selected = json!([view["changes"][0]["id"]]);
    let preview = by_person(
        pair,
        &request(json!({"type":"preview","copies":[copy],"selected":selected})),
    );
    assert!(preview["digest"].is_string(), "{preview}");
    request(json!({"type":"apply","copies":[copy],"selected":selected,"preview":preview["digest"]}))
}

fn write_and_watch(pair: &mut Pair, request: &Value) -> (Value, Vec<Broadcast>) {
    let pending = pair.service.handle_request(PERSON, true, false, request, &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    project_result(&mut pair.service, &mut pair.log, PERSON)
}

fn verify(pair: &mut Pair, saved: &Value, call: &Value) {
    let checked = pair.response(call);
    assert_eq!(checked["ok"], true, "{checked}");
    let result = inspect(pair, saved);
    assert_eq!(result["verified"], true, "{result}");
    assert_eq!(result["receipt"]["destination"]["path"], json!(pair.project));
}

fn edit_checked_dependency(exit: i32, status: &str) {
    let (mut work, thread, saved, call) = ready_with_scripts(json!([
        {"id":"proof","name":"Proof","command":"grep -qx 'from task' text && grep -qx original dependency"},
        {"id":"edit","name":"Edit","command":format!("printf changed > dependency; exit {exit}")}
    ]));
    let pair = &mut work.pair;
    let project = &saved["project"];
    let launched = by_person(
        pair,
        &json!({"op":"launch-thread","project":project,"instance":"fake","model":MODEL,"mode":"ask-first"}),
    );
    assert_eq!(launched["reply"], "thread-launched", "{launched}");
    let editor = launched["thread_id"].as_str().unwrap();
    assert_ne!(editor, thread);
    prepare_script_group(pair, editor);
    let dependency = pair.project.join("dependency");
    fs::write(&dependency, "original\n").unwrap();
    verify(pair, &saved, &call);
    let review = json!({"op":"integrate-copies","project":project,
        "action":{"type":"review","point":saved["point"]}});
    let drawer = 41;
    let opening = pair
        .service
        .handle_request(drawer, false, false, &review, &mut pair.log);
    assert!(opening.reply.is_none(), "{:?}", opening.reply);
    let visible = project_reply(&mut pair.service, &mut pair.log, drawer);
    assert_eq!(visible["verified"], true, "{visible}");
    let request = json!({"op":"run-project-script","project":project,"script_id":"edit",
        "thread_id":editor,"expected_revision":call["arguments"]["expected_revision"]});
    let (run, notices) = write_and_watch(pair, &request);
    assert_eq!(run["status"], status, "{run}");
    assert_eq!(run["exit_code"], exit, "{run}");
    assert_eq!(run["cwd"], json!(pair.project), "{run}");
    assert_eq!(fs::read(dependency).unwrap(), b"changed");
    assert!(notices.iter().any(|event| event.thread_id == "@projects"
        && event.message["event"] == "project-script"
        && event.message["run_id"] == run["run_id"]
        && event.message["status"] == status));
    let after = inspect(pair, &saved);
    assert_eq!(after["receipt"]["check"], visible["receipt"]["check"], "{after}");
    assert_eq!(after["current"], true, "{after}");
    assert_eq!(after["check_current"], false, "{after}");
    assert_eq!(after["verified"], false, "{after}");
    assert!(
        notices.iter().any(|event| event.thread_id == "@projects"
            && (event.message["event"] == "files-edited"
                || event.message["event"] == "goals-changed"
                    && event.message["project"] == *project
                    && event.message["thread"] == thread
                    && event.message["check_run"] != visible["receipt"]["check"]["run"])),
        "A saved command changed the checked dependency without invalidating the drawer’s pass: {:?}",
        notices.iter().map(|event| &event.message).collect::<Vec<_>>()
    );
}

#[test]
fn goal_integration_an_ordinary_saved_command_invalidates_a_visible_pass_after_editing_a_dependency() {
    edit_checked_dependency(0, "succeeded");
}

#[test]
fn goal_integration_a_failed_saved_command_invalidates_a_visible_pass_after_editing_a_dependency() {
    edit_checked_dependency(7, "failed");
}

#[test]
fn goal_integration_a_check_that_edits_files_notifies_watchers_outside_its_conversation() {
    let (mut work, thread, saved, call) = ready_to_check("printf changed > dependency");
    let pair = &mut work.pair;
    fs::write(pair.project.join("dependency"), "original").unwrap();
    assert!(pair.begin(&call).is_none());
    let (answer, notices) = project_result(&mut pair.service, &mut pair.log, TOOL);
    assert_eq!(answer["ok"], false, "{answer}");
    assert_eq!(fs::read(pair.project.join("dependency")).unwrap(), b"changed");
    let current = inspect(pair, &saved);
    let check = &current["receipt"]["check"];
    assert_eq!(check["changed"], true, "{current}");
    assert_eq!(current["verified"], false, "{current}");
    assert!(notices.iter().any(|event| event.thread_id == "@projects"
        && event.message["event"] == "goals-changed"
        && event.message["thread"] == thread
        && event.message["check_run"] == check["run"]));
    assert!(notices.iter().any(|event| event.thread_id == "@projects"
        && event.message["event"] == "files-edited"
        && event.message["run_id"] == check["run"]));
}

enum Owner {
    Unscoped,
    SameConversation,
    SharedFolder,
}

fn another_write(owner: Owner, recovering: bool) {
    let (mut work, thread, saved, call) = ready_to_check("grep -qx 'from task' text");
    let edition = TempDir::new();
    let (project, conversation) = if matches!(owner, Owner::SharedFolder) {
        let opened = by_person(&mut work.pair, &json!({"op":"open-project","path":edition.0}));
        let project = &opened["project"];
        assert!(project.is_string() && *project != saved["project"], "{opened}");
        let folder = work.pair.project.clone();
        let shared = by_person(
            &mut work.pair,
            &json!({"op":"add-project-folder","project":project,"path":folder}),
        );
        assert_eq!(shared["project"], *project, "{shared}");
        let sent = by_person(
            &mut work.pair,
            &json!({"op":"send","project":project,"conversation":project,
            "draft_key":"edition","text":"Check the index","cwd":edition.0,"mode":FULL,"instance":"fake"}),
        );
        assert_eq!(sent["reply"], "sent", "{sent}");
        let other = sent["thread"].as_str().unwrap().to_owned();
        assert_ne!(other, thread);
        work.opens(&other, 1, MODEL);
        work.finishes(&other, 1);
        (project.clone(), other)
    } else {
        (saved["project"].clone(), thread.clone())
    };
    let pair = &mut work.pair;
    let goal = if matches!(owner, Owner::Unscoped) {
        Value::Null
    } else {
        let added = by_person(
            pair,
            &json!({"op":"change-goal","version":1,"project":project,
            "thread":conversation,"key":format!("{:032x}",2),
            "change":{"kind":"add","turn":1,"text":"Apply the index"}}),
        );
        assert_eq!(added["reply"], "goal-changed", "{added}");
        assert_ne!(added["goal"]["goal"], saved["goal"]["goal"]);
        json!({"goal":added["goal"]["goal"],"expected_revision":1})
    };
    let make = json!({"op":"create-project-copy","project":project,"key":"index","folder":pair.project});
    let made = by_person(pair, &make);
    assert_eq!(made["reply"], "project-copy", "{made}");
    let copy = &made["copy"];
    let folder = Path::new(copy["working"]["path"].as_str().unwrap());
    fs::write(folder.join("index"), "A new entry\n").unwrap();
    let apply = selection(pair, &project, &goal, &copy["id"]);
    let index = pair.project.join("index");
    let notices = if recovering {
        let applied = by_person(pair, &apply);
        assert_eq!(applied["state"], "applied", "{applied}");
        assert_eq!(fs::read(&index).unwrap(), b"A new entry\n");
        verify(pair, &saved, &call);
        let review = by_person(
            pair,
            &json!({"op":"integrate-copies","project":project,
            "action":{"type":"review","point":applied["point"]}}),
        );
        let recover = json!({"op":"integrate-copies","project":project,"action":{"type":"recover",
            "point":applied["point"],"preview":review["recovery"]["digest"]}});
        let (restored, events) = write_and_watch(pair, &recover);
        assert_eq!(restored["state"], "recovered", "{restored}");
        assert!(!index.exists());
        events
    } else {
        verify(pair, &saved, &call);
        assert!(!index.exists());
        let (applied, events) = write_and_watch(pair, &apply);
        assert_eq!(applied["state"], "applied", "{applied}");
        assert_eq!(applied["goal"]["goal"], goal["goal"], "{applied}");
        assert_eq!(fs::read(&index).unwrap(), b"A new entry\n");
        events
    };
    let later = inspect(pair, &saved);
    assert_eq!(later["current"], true, "{later}");
    assert_eq!(later["check_current"], false, "{later}");
    assert_eq!(later["verified"], false, "{later}");
    assert_eq!(fs::read(folder.join("index")).unwrap(), b"A new entry\n");
    assert!(
        notices.iter().any(|event| event.thread_id == "@projects"
            && (event.message["event"] == "files-edited"
                || event.message["event"] == "goals-changed"
                    && event.message["project"] == saved["project"]
                    && event.message["thread"] == thread
                    && event.message["check_run"].is_null())),
        "The project changed without invalidating the visible pass: {:?}",
        notices.iter().map(|event| &event.message).collect::<Vec<_>>()
    );
}

#[test]
fn goal_integration_an_unscoped_application_invalidates_a_visible_pass() {
    another_write(Owner::Unscoped, false);
}

#[test]
fn goal_integration_an_unscoped_recovery_invalidates_a_visible_pass() {
    another_write(Owner::Unscoped, true);
}

#[test]
fn goal_integration_another_goal_in_the_conversation_invalidates_a_visible_pass() {
    another_write(Owner::SameConversation, false);
}

#[test]
fn goal_integration_another_goals_write_to_a_shared_folder_invalidates_a_visible_pass() {
    another_write(Owner::SharedFolder, false);
}

fn add_index_in_another_turn(work: &mut Working) -> PathBuf {
    let other = work.pair.target.clone();
    let index = work.pair.project.join("index");
    fs::write(&index, "An entry in the index\n").unwrap();
    work.pair.harness.push_event(HarnessEvent::FilesEdited {
        thread_id: other.clone(),
        paths: vec![index.clone()],
    });
    work.pair.service.on_harness_readable(&mut work.pair.log);
    work.finishes(&other, 1);
    work.rows_until(|work| {
        work.text(
            "SELECT EXISTS(SELECT 1 FROM turn_changes c JOIN turns t ON t.id=c.turn_id
                WHERE t.thread_id=?1 AND c.compared_at IS NOT NULL)||''",
            &other,
        ) == "1"
    });
    index
}

#[test]
fn goal_integration_restoring_a_turn_invalidates_another_turns_visible_pass() {
    let (mut work, thread, saved, call) = ready_to_check("grep -qx 'from task' text");
    let index = add_index_in_another_turn(&mut work);
    let other = work.pair.target.clone();
    let pair = &mut work.pair;
    verify(pair, &saved, &call);
    let preview = by_person(pair, &json!({"op":"preview-recovery-point","thread":other,"turn":1}));
    assert!(preview["digest"].is_string(), "{preview}");
    let restore = json!({"op":"restore-recovery-point","thread":other,"turn":1,"digest":preview["digest"]});
    let (restored, notices) = write_and_watch(pair, &restore);
    assert_eq!(restored["restored"], json!(["index"]), "{restored}");
    assert!(!index.exists());
    let later = inspect(pair, &saved);
    assert_eq!(later["current"], true, "{later}");
    assert_eq!(later["verified"], false, "{later}");
    assert!(
        notices.iter().any(|event| event.thread_id == "@projects"
            && (event.message["event"] == "files-edited"
                || event.message["event"] == "goals-changed" && event.message["thread"] == thread)),
        "The restored files left a pass visible for a different turn"
    );
}

fn proposals(pair: &mut Pair, saved: &Value, tasks: usize) -> Vec<String> {
    let link = &saved["goal"];
    let page = by_person(
        pair,
        &json!({"op":"project-goals","version":1,
        "project":saved["project"],"thread":link["thread"]}),
    );
    let status = &page["status"][link["goal"].as_str().unwrap()];
    assert_eq!(status["integration"]["point"], saved["point"], "{page}");
    let status: GoalStatus = serde_json::from_value(status.clone()).unwrap();
    assert_eq!(status.tasks.len(), tasks, "{status:?}");
    assert!(status.tasks.iter().all(|task| task.copy.is_some()), "{status:?}");
    let result = inspect(pair, saved);
    let receipt: IntegrationReceipt = serde_json::from_value(result["receipt"].clone()).unwrap();
    receipt
        .proposed_copies(&status.tasks)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

#[test]
fn goal_integration_revisiting_a_second_selection_keeps_the_first_applied_copy_out_of_proposals() {
    let (mut work, thread, goal, first) = assigned_copy();
    let (second, _) = work.child_of(&thread, "ending", &proposed());
    let (a, _) = work.copy_of(&first);
    let (b, folder) = work.copy_of(&second);
    report_text(&mut work, &second, 1, Path::new(&folder), "start\nsame\nnew ending\n");
    let project = json!(work.text("SELECT project_id FROM threads WHERE id=?1", &thread));
    let owner = json!({"goal":goal,"expected_revision":1});
    let pair = &mut work.pair;
    let apply = selection(pair, &project, &owner, &json!(a));
    let first = by_person(pair, &apply);
    assert_eq!(first["state"], "applied", "{first}");
    assert_eq!(proposals(pair, &first, 2), std::slice::from_ref(&b));
    let apply = selection(pair, &project, &owner, &json!(b));
    let second = by_person(pair, &apply);
    assert_eq!(second["state"], "applied", "{second}");
    assert_ne!(first["point"], second["point"]);
    assert_eq!(
        fs::read(pair.project.join("text")).unwrap(),
        b"from task\nsame\nnew ending\n"
    );
    assert_eq!(inspect(pair, &first)["receipt"]["state"], "applied");
    assert_eq!(
        inspect(pair, &second)["receipt"]["other_applications"],
        json!({(a.clone()):"applied"})
    );
    assert!(second.get("other_applications").is_none());
    let combined = proposals(pair, &second, 2);
    let review = by_person(
        pair,
        &json!({"op":"integrate-copies","project":project,
        "action":{"type":"review","point":second["point"]}}),
    );
    let back = by_person(
        pair,
        &json!({"op":"integrate-copies","project":project,
        "action":{"type":"recover","point":second["point"],"preview":review["recovery"]["digest"]}}),
    );
    assert_eq!(back["state"], "recovered", "{back}");
    assert_eq!(fs::read(pair.project.join("text")).unwrap(), b"from task\nsame\nlast\n");
    assert_eq!(
        fs::read(Path::new(&folder).join("text")).unwrap(),
        b"start\nsame\nnew ending\n"
    );
    let after_recovery = proposals(pair, &back, 2);
    assert!(inspect(pair, &first)["receipt"].get("other_applications").is_none());
    assert_eq!(
        (combined, after_recovery),
        (vec![], vec![b]),
        "The first copy {a} remains applied"
    );
}

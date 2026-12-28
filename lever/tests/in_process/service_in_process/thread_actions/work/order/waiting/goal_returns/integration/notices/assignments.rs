mod later;

use super::*;
use crowbar_protocol::lever::TaskState;
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;

fn chapter() -> (Working, String, String) {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let original = work.pair.project.join("text");
    fs::write(&original, "start\nsame\nlast\n").unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o600)).unwrap();
    let (child, _) = work.child_of(&thread, "chapter", &proposed());
    (work, thread, child)
}

fn finished_copy(work: &mut Working, thread: &str, child: &str, turn: u64) -> (GoalStatus, Value) {
    let (copy, _) = work.copy_of(child);
    let project = work.text("SELECT project_id FROM threads WHERE id=?1", thread);
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", thread);
    let page = by_person(
        &mut work.pair,
        &json!({"op":"project-goals","version":1,"project":project,"thread":thread}),
    );
    let status: GoalStatus = serde_json::from_value(page["status"][&goal].clone()).unwrap();
    let task = status
        .tasks
        .iter()
        .find(|task| {
            task.child
                .as_ref()
                .is_some_and(|at| at.thread == child && at.turn == turn)
        })
        .unwrap_or_else(|| panic!("{status:?}"));
    assert_eq!(task.state, TaskState::Done);
    assert_eq!(task.copy.as_deref(), Some(copy.as_str()));
    let compared = by_person(
        &mut work.pair,
        &json!({"op":"integrate-copies","project":project,"goal":{"goal":goal,"expected_revision":1},
            "action":{"type":"compare","copies":[copy]}}),
    );
    assert_eq!(compared["type"], "compared", "{compared}");
    assert_eq!(compared["incomplete"], false, "{compared}");
    (status, compared)
}

#[test]
fn goal_integration_a_finished_assignment_with_no_edits_has_no_proposal() {
    let (mut work, thread, child) = chapter();
    work.done(&child, 1);
    let observed = compared_turn(&mut work, &child, 1);
    assert_eq!(observed["files"], json!([]), "{observed}");
    let (status, compared) = finished_copy(&mut work, &thread, &child, 1);
    assert_eq!(compared["changes"], json!([]), "{compared}");
    assert_eq!(status.tasks[0].changed_files, Some(0), "{status:?}");
    assert!(status.proposed_copies().is_empty(), "{status:?}");
}

#[test]
fn goal_integration_a_removed_copy_is_not_proposed() {
    let (mut work, thread, child) = chapter();
    let (copy, folder) = work.copy_of(&child);
    fs::set_permissions(Path::new(&folder).join("text"), fs::Permissions::from_mode(0o700)).unwrap();
    work.done(&child, 1);
    compared_turn(&mut work, &child, 1);
    let (status, compared) = finished_copy(&mut work, &thread, &child, 1);
    assert_eq!(compared["changes"].as_array().unwrap().len(), 1, "{compared}");
    assert_eq!(status.proposed_copies(), BTreeSet::from([copy.as_str()]), "{status:?}");

    work.pair
        .db
        .execute(
            "UPDATE project_copies SET setup=json_quote('removed') WHERE id=?1",
            [&copy],
        )
        .unwrap();

    let project = work.text("SELECT project_id FROM threads WHERE id=?1", &thread);
    let goal = work.text("SELECT goal FROM goal_turns WHERE thread=?1 AND turn=2", &thread);
    let pair = &mut work.pair;
    let page = by_person(
        pair,
        &json!({"op":"project-goals","version":1,"project":project,"thread":thread}),
    );
    let status: GoalStatus = serde_json::from_value(page["status"][&goal].clone()).unwrap();
    assert!(status.proposed_copies().is_empty(), "{status:?}");
}

#[test]
fn goal_integration_compare_keeps_edits_to_tracked_ignored_files() {
    let (mut work, thread) = linked(&MemoryKeyring::unlocked());
    let root = work.pair.project.clone();
    let repository = git2::Repository::init(&root).unwrap();
    repository.set_head("refs/heads/main").unwrap();
    fs::write(root.join(".gitignore"), "private/\n").unwrap();
    fs::create_dir_all(root.join("private")).unwrap();
    fs::write(root.join("private/tracked"), "before\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(".gitignore")).unwrap();
    index.add_path(Path::new("private/tracked")).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let author = git2::Signature::now("Test", "test@example.org").unwrap();
    repository
        .commit(Some("HEAD"), &author, &author, "first", &tree, &[])
        .unwrap();

    let (child, _) = work.child_of(&thread, "chapter", &proposed());
    let (copy, folder) = work.copy_of(&child);
    fs::write(Path::new(&folder).join("private/tracked"), "after\n").unwrap();
    work.done(&child, 1);
    compared_turn(&mut work, &child, 1);
    let (_, compared) = finished_copy(&mut work, &thread, &child, 1);
    assert!(
        compared["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["path"] == "private/tracked"),
        "{copy}: {compared}"
    );
}

#[test]
fn goal_integration_changing_only_execute_permission_in_a_copy_keeps_it_proposed() {
    let (mut work, thread, child) = chapter();
    let (copy, folder) = work.copy_of(&child);
    let path = Path::new(&folder).join("text");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    work.done(&child, 1);
    compared_turn(&mut work, &child, 1);
    assert_eq!(
        fs::read(&path).unwrap(),
        fs::read(work.pair.project.join("text")).unwrap()
    );
    let (status, compared) = finished_copy(&mut work, &thread, &child, 1);
    let edit = &compared["changes"][0];
    assert_eq!(edit["path"], "text", "{compared}");
    assert!(edit["blocked"].as_str().unwrap().contains("permissions"), "{compared}");
    assert_eq!(status.proposed_copies(), BTreeSet::from([copy.as_str()]), "{status:?}");
}

#[test]
fn goal_integration_a_later_turn_of_the_same_assignment_can_edit_after_an_empty_comparison() {
    let (mut work, thread, child) = chapter();
    let (copy, folder) = work.copy_of(&child);
    let reply = work.calls_tool(
        &child,
        "set_wait",
        json!({"on":"file_changed","path":"text","note":"Revise the new ending."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
    work.finishes(&child, 1);
    let first = compared_turn(&mut work, &child, 1);
    assert_eq!(first["files"], json!([]), "{first}");
    let path = Path::new(&folder).join("text");
    fs::write(&path, "start\nsame\ndraft\n").unwrap();
    work.prompt_in(&child, 2).unwrap();
    fs::write(&path, "start\nsame\nrevised ending\n").unwrap();
    work.finishes(&child, 2);
    let later = compared_turn(&mut work, &child, 2);
    assert_eq!(later["files"][0]["path"], "text", "{later}");
    assert_eq!(
        work.text(
            "SELECT count(*)||'' FROM goal_turns WHERE assignment=?1",
            &work.task_id(&child)
        ),
        "2"
    );
    let (status, compared) = finished_copy(&mut work, &thread, &child, 1);
    assert_eq!(compared["changes"][0]["path"], "text", "{compared}");
    assert_eq!(status.proposed_copies(), BTreeSet::from([copy.as_str()]), "{status:?}");
}

fn empty_return(work: &mut Working, child: &str, turn: u64, helper_edits: bool) {
    let (_, folder) = work.copy_of(child);
    let edit = || fs::write(Path::new(&folder).join("text"), "from task\nsame\nnew ending\n").unwrap();
    if !helper_edits {
        edit();
    }
    let helper = review_child(work, child, true);
    assert_eq!(work.text("SELECT cwd FROM threads WHERE id=?1", &helper), folder);
    assert_eq!(work.text("SELECT copy_id FROM threads WHERE id=?1", &helper), "");
    work.finishes(child, turn);
    assert_eq!(work.task_of(child), "working");
    let first = compared_turn(work, child, turn);
    if helper_edits {
        assert_eq!(first["files"], json!([]), "{first}");
        edit();
    } else {
        assert_eq!(first["files"][0]["path"], "text", "{first}");
    }
    work.finishes(&helper, 1);
    let shared = compared_turn(work, &helper, 1);
    if helper_edits {
        assert_eq!(shared["files"][0]["path"], "text", "{shared}");
    } else {
        assert_eq!(shared["files"], json!([]), "{shared}");
    }
    let report = work.prompt_in(child, turn + 1).unwrap();
    assert!(report.contains(&work.task_id(&helper)), "{report}");
    work.done(child, turn + 1);
    let last = compared_turn(work, child, turn + 1);
    assert_eq!(last["files"], json!([]), "{last}");
}

fn pending_chapter(helper_edits: bool) {
    let (mut work, thread, child) = chapter();
    let (copy, _) = work.copy_of(&child);
    empty_return(&mut work, &child, 1, helper_edits);
    let (status, compared) = finished_copy(&mut work, &thread, &child, 2);
    assert_eq!(compared["changes"][0]["path"], "text", "{compared}");
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"start\nsame\nlast\n"
    );
    assert_eq!(status.proposed_copies(), BTreeSet::from([copy.as_str()]), "{status:?}");
}

#[test]
fn goal_integration_an_edit_before_an_empty_helper_report_stays_proposed() {
    pending_chapter(false);
}

#[test]
fn goal_integration_an_edit_by_the_helper_alone_stays_proposed_in_the_shared_copy() {
    pending_chapter(true);
}

#[test]
fn goal_integration_an_empty_return_cannot_hide_new_work_in_a_verified_copy() {
    let (mut work, thread, saved, check) = ready_to_check("grep -qx 'from task' text");
    verify(&mut work.pair, &saved, &check);
    let source = &saved["sources"][0];
    let copy = source["copy"].as_str().unwrap();
    let child = source["thread"].as_str().unwrap();
    let assignment = with("fake", &json!({"continue_child":child,"files":["text"]}));
    let again = receipt(&work.passes_on(&thread, "ending", &assignment));
    assert_ne!(again["tasks"][0]["task"], source["task"], "{again}");
    assert_eq!(again["tasks"][0]["copy"]["copy_id"], copy, "{again}");
    work.prompt_in(child, 2).unwrap();
    empty_return(&mut work, child, 2, false);
    let (status, compared) = finished_copy(&mut work, &thread, child, 3);
    let original = status.tasks.iter().find(|task| source["task"] == task.id).unwrap();
    assert_eq!(original.changed_files, Some(1), "{status:?}");
    assert!(
        compared["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edit| edit["path"] == "text" && edit["line"] == 3),
        "{compared}"
    );
    assert_eq!(
        fs::read(work.pair.project.join("text")).unwrap(),
        b"from task\nsame\nlast\n"
    );
    let current = inspect(&mut work.pair, &saved);
    assert_eq!(current["verified"], true, "{current}");
    let receipt: IntegrationReceipt = serde_json::from_value(current["receipt"].clone()).unwrap();
    assert_eq!(
        receipt.proposed_copies(&status.tasks),
        BTreeSet::from([copy]),
        "{status:?}"
    );
}

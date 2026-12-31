use super::super::super::copies::{copying, repository, thread_in};
use super::*;

fn writer() -> Working {
    let working = parent_on(HarnessKind::OpenCode, FULL);
    std::fs::write(working.pair.project.join("text"), "Original.").unwrap();
    repository(&working.pair.project);
    working
}

fn copy() -> Value {
    copying(&json!({}))
}

pub(super) fn running_copy() -> (Plan, String) {
    let mut plan = Plan::on(writer(), "group", &[copy()]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    assert_eq!(plan.working.pair.copies().len(), 1);
    (plan, child)
}

fn waiting_copy() -> Plan {
    let mut working = writer();
    settings(&mut working, json!({"per_project":1}));
    let mut plan = Plan::on(working, "group", &[assign("fake"), copy()]);
    plan.open(0);
    plan.waits(1);
    assert_eq!(plan.row(1)["project_limit"], 1);
    assert_eq!(plan.row(1)["copy"], json!({}));
    plan
}

#[test]
fn a_project_copy_already_admitted_survives_removal_but_new_ones_do_not() {
    let mut plan = waiting_copy();
    let original = plan
        .working
        .text("SELECT project_id FROM threads WHERE id=?1", &plan.working.parent);
    recovery::remove(&mut plan.working);
    let pair = &mut plan.working.pair;
    let new = json!({"op":"delegate","thread":pair.target,"turn":1,"key":"new","assignments":[copy()]});
    let refused = by_person(pair, &new);
    assert_eq!(refused["code"], "refused", "{refused}");
    assert_eq!(pair.count("tasks"), 2);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the admitted copy is checked", |plan| {
        plan.child(1).is_some() || plan.row(1).get("ended").is_some()
    });
    let child = plan.child(1).unwrap_or_else(|| panic!("{}", plan.row(1)));
    plan.open(1);
    let (id, folder) = plan.working.copy_of(&child);
    assert_eq!(
        plan.working.text("SELECT project_id FROM threads WHERE id=?1", &child),
        original
    );
    assert_eq!(
        plan.working.text("SELECT project FROM project_copies WHERE id=?1", &id),
        original
    );
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(folder).join("text")).unwrap(),
        "Original."
    );
    assert_eq!(plan.working.pair.copies().len(), 1);
}

#[test]
fn a_restored_folder_allows_its_admitted_copy_before_the_next_scan() {
    let mut plan = waiting_copy();
    recovery::mark_missing(&plan.working);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.open(1);
    let (_, path) = plan.working.copy_of(&plan.child(1).unwrap());
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(path).join("text")).unwrap(),
        "Original."
    );
}

#[test]
fn a_managed_copy_can_only_finish_work_already_admitted_when_its_project_is_removed() {
    let mut working = writer();
    settings(&mut working, json!({"per_project":1}));
    let top = working.parent.clone();
    let (child, _) = working.child_of(&top, "first", &copy());
    let (_, path) = working.copy_of(&child);
    std::fs::write(PathBuf::from(path).join("text"), "Edited.").unwrap();
    let waiting = receipt(&working.passes_on(&child, "approved", &copy()));
    let task = waiting["tasks"][0]["task"].as_str().unwrap();
    assert_eq!(waiting["tasks"][0]["project_limit"], 1);
    recovery::remove(&mut working);
    let new = working.passes_on(&child, "new", &copy());
    assert_eq!(new["ok"], false, "{new}");
    assert_eq!(working.pair.count("tasks"), 2);
    assert_eq!(working.pair.copies().len(), 1);
    working.finishes(&child, 1);
    working.rows_until(|working| !child_of(working, task).is_empty());
    let nested = child_of(&working, task);
    working.opens(&nested, 1, MODEL);
    let (_, path) = working.copy_of(&nested);
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(path).join("text")).unwrap(),
        "Edited."
    );
}

fn queued_copy_from_a_subfolder(restart: bool) {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":1}));
    let part = working.pair.project.join("part");
    let nested = thread_in(&mut working.pair, &part, FULL);
    std::fs::write(working.pair.project.join("text"), "Book").unwrap();
    std::fs::write(part.join("notes.txt"), "Leave out").unwrap();
    std::fs::write(part.join("keep.txt"), "Keep").unwrap();
    let top = working.parent.clone();
    let member = give_to(&mut working, &top, "first");
    let first = member["child"].as_str().unwrap();
    working.opens(first, 1, MODEL);
    let assignment = copying(&json!({"exclude":["part/notes.txt"]}));
    let ask = json!({"op":"delegate","thread":nested,"turn":1,"key":"copy","assignments":[assignment]});
    let given = by_person(&mut working.pair, &ask);
    assert_eq!(given["reply"], "delegated", "{given}");
    assert_eq!(given["tasks"][0]["project_limit"], 1);
    let task = given["tasks"][0]["task"].as_str().unwrap();
    let project = working.text("SELECT project_id FROM threads WHERE id=?1", &nested);
    let add = json!({"op":"add-project-folder","project":project,"path":part});
    let added = by_person(&mut working.pair, &add);
    assert_eq!(added["reply"], "project-saved", "{added}");
    if restart {
        working = working.restart_with_every_harness(HarnessKind::OpenCode);
    } else {
        working.finishes(first, 1);
    }
    working.rows_until(|working| {
        !child_of(working, task).is_empty() || !working.text("SELECT error FROM tasks WHERE id=?1", task).is_empty()
    });
    let child = child_of(&working, task);
    assert!(
        !child.is_empty(),
        "{}",
        working.text("SELECT error FROM tasks WHERE id=?1", task)
    );
    let (_, folder) = working.copy_of(&child);
    let folder = PathBuf::from(folder);
    assert!(
        !folder.join("notes.txt").exists(),
        "the copy exposed an excluded file at its root"
    );
    assert!(!folder.join("part/notes.txt").exists());
    assert_eq!(std::fs::read_to_string(folder.join("text")).unwrap(), "Book");
    assert_eq!(std::fs::read_to_string(folder.join("part/keep.txt")).unwrap(), "Keep");
    working.opens(&child, 1, MODEL);
    assert_eq!(working.pair.copies().len(), 1);
}

#[test]
fn a_queued_copy_keeps_exclusions_relative_to_its_approved_folder_when_a_subfolder_is_added() {
    queued_copy_from_a_subfolder(false);
}

#[test]
fn a_restart_keeps_the_approved_copy_folder_and_exclusions_when_a_subfolder_is_added() {
    queued_copy_from_a_subfolder(true);
}

#[test]
fn a_named_copy_that_loses_its_place_during_preparation_queues_once_and_releases_its_branch() {
    let mut working = writer();
    settings(&mut working, json!({"per_project":1}));
    let group = request("group", &[copying(&json!({"branch":"draft"}))]);
    let pair = &mut working.pair;
    pair.service.hold_copies_for_test(true);
    pair.begins(group.clone());
    assert!(
        pair.until("the named copy begins", |pair| !pair.copies().is_empty())
            .is_empty()
    );
    let other = working.pair.target.clone();
    let member = give_to(&mut working, &other, "first");
    let first = member["child"].as_str().unwrap();
    let pair = &mut working.pair;
    pair.service.hold_copies_for_test(false);
    let waiting = receipt(&pair.next());
    let task = waiting["tasks"][0]["task"].as_str().unwrap();
    assert_eq!(waiting["tasks"][0]["project_limit"], 1);
    assert_eq!(waiting["tasks"][0]["copy"], json!({}));
    assert!(waiting["tasks"][0].get("child").is_none());
    pair.nothing_left();
    let again = tool(pair, "main", "delegate", group);
    assert_eq!(receipt(&pair.response(&again)), waiting);
    working.opens(first, 1, MODEL);
    std::fs::write(working.pair.project.join("text"), "Ready.").unwrap();
    working.finishes(first, 1);
    working.rows_until(|working| !child_of(working, task).is_empty());
    let child = child_of(&working, task);
    working.opens(&child, 1, MODEL);
    let (id, path) = working.copy_of(&child);
    let repo = git2::Repository::open(&path).unwrap();
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "draft");
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(path).join("text")).unwrap(),
        "Ready."
    );
    let same = receipt(&working.pair.response(&again));
    assert_eq!(same["tasks"][0]["task"], task);
    assert_eq!(same["tasks"][0]["copy"]["copy_id"], id);
    let top = working.parent.clone();
    let conflict = working.passes_on(&top, "different", &copying(&json!({"branch":"draft"})));
    refused(
        &conflict,
        "A copy could not be made. Another copy already uses this branch.",
    );
    assert_eq!(working.pair.count("tasks"), 2);
    assert_eq!(working.pair.copies().len(), 1);
}

#[test]
fn a_late_place_checks_the_extra_reader_under_the_same_copy_request() {
    let mut working = writer();
    settings(&mut working, json!({"per_project":3}));
    let other = working.pair.target.clone();
    let earlier = give_to(&mut working, &other, "first");
    let child = earlier["child"].as_str().unwrap();
    working.opens(child, 1, MODEL);
    let members = [asks("codex", "commands"), copy(), asks("claude", "files-only")];
    let group = request("group", &members);
    let pair = &mut working.pair;
    pair.service.hold_copies_for_test(true);
    pair.begins(group.clone());
    let told = pair.until("the writer starts making its copy", |pair| !pair.copies().is_empty());
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(pair.count("tasks"), 1);
    working.finishes(child, 1);
    working.rows_until(|working| working.task_of(child) == "done");
    let pair = &mut working.pair;
    pair.service.hold_copies_for_test(false);
    let given = receipt(&pair.next());
    let tasks = given["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 3, "{given}");
    assert!(tasks.iter().all(|task| task["child"].is_string()), "{given}");
    assert_eq!(tasks[0]["access"], "commands");
    assert!(tasks[1]["copy"]["copy_id"].is_string());
    assert_eq!(tasks[2]["access"], "files-only");
    let call = tool(pair, "main", "delegate", group);
    assert_eq!(receipt(&pair.response(&call)), given);
    assert_eq!(pair.count("tasks"), 4);
    assert_eq!(pair.copies().len(), 1);
}

#[test]
fn an_immediate_copy_precedes_admission_and_a_queued_copy_follows_it() {
    let mut working = writer();
    settings(&mut working, json!({"per_project":1}));
    let pair = &mut working.pair;
    pair.service.hold_copies_for_test(true);
    pair.begins(request("group", &[copy(), copy()]));
    assert!(
        pair.until("one copy starts", |pair| !pair.copies().is_empty())
            .is_empty()
    );
    assert_eq!(pair.count("tasks"), 0);
    pair.service.hold_copies_for_test(false);
    let given = receipt(&pair.next());
    assert_eq!(pair.count("tasks"), 2);
    assert_eq!(pair.copies().len(), 1);
    assert!(given["tasks"][0]["copy"]["copy_id"].is_string(), "{given}");
    assert_eq!(given["tasks"][1]["copy"], json!({}));
    assert_eq!(given["tasks"][1]["project_limit"], 1);
    let first = given["tasks"][0]["child"].as_str().unwrap();
    let later = given["tasks"][1]["task"].as_str().unwrap();
    working.opens(first, 1, MODEL);
    working.finishes(first, 1);
    working.rows_until(|working| !child_of(working, later).is_empty());
    assert_eq!(working.pair.copies().len(), 2);
    assert_eq!(working.pair.count("tasks"), 2);
}

#[test]
fn a_queued_copy_reports_preparation_and_can_still_be_withdrawn() {
    let mut plan = waiting_copy();
    plan.working.pair.service.hold_copies_for_test(true);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the queued copy starts", |plan| !plan.working.pair.copies().is_empty());
    plan.wake();
    let making = plan.row(1);
    let same = plan.give(&request("group", &[assign("fake"), copy()]));
    let stop = json!({"op":"withdraw-task","thread":plan.working.parent,"task":plan.ids[1]});
    let pair = &mut plan.working.pair;
    let stopped = by_person(pair, &stop);
    pair.service.hold_copies_for_test(false);
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    pair.nothing_left();
    assert_eq!(making["id"], plan.ids[1]);
    assert_eq!(making["project_limit"], 1);
    assert_eq!(making["copy"]["preparing"], true, "{making}");
    assert!(
        plan.told
            .iter()
            .any(|task| task["id"] == plan.ids[1] && task["copy"]["preparing"] == true)
    );
    assert_eq!(same["tasks"][1]["task"], plan.ids[1]);
    assert_eq!(same["tasks"][1]["copy"]["preparing"], true);
    let ended = plan.row(1);
    assert_eq!(ended["state"], "stopped");
    assert!(ended["copy"].get("preparing").is_none());
    assert!(plan.child(1).is_none());
}

#[test]
fn preparation_stays_visible_through_the_last_folder_check() {
    let mut plan = waiting_copy();
    plan.working.pair.service.hold_copies_for_test(true);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the queued copy starts", |plan| !plan.working.pair.copies().is_empty());
    plan.wake();
    assert_eq!(plan.row(1)["copy"]["preparing"], true);
    plan.told.clear();
    plan.working.pair.service.hold_copies_for_test(false);
    plan.started(1);
    for row in plan
        .told
        .iter()
        .filter(|row| row["id"] == plan.ids[1] && row["project_limit"] == 1)
    {
        assert_eq!(row["copy"]["preparing"], true, "{row}");
    }
    plan.open(1);
    let copy = plan.row(1)["copy"].clone();
    assert!(copy["copy_id"].is_string(), "{copy}");
    assert!(copy.get("preparing").is_none());
}

fn named_copy() -> Value {
    copying(&json!({"branch":"draft"}))
}

fn starts_with_fresh_files(mut plan: Plan, index: usize) {
    plan.open(index);
    let child = plan.child(index).unwrap();
    let (_, path) = plan.working.copy_of(&child);
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(&path).join("text")).unwrap(),
        "After the wait."
    );
    let repo = git2::Repository::open(&path).unwrap();
    assert_eq!(repo.head().unwrap().shorthand().unwrap(), "draft");
    plan.rest();
    assert_eq!(plan.working.pair.copies().len(), 1);
    assert_eq!(plan.working.pair.count("project_copies"), 1);
    let calls = plan.working.pair.harness.calls();
    let sent = calls
        .iter()
        .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child));
    assert_eq!(sent.count(), 1);
}

fn lose_place_during_preparation(reopen_before_release: bool) {
    let mut working = writer();
    settings(&mut working, json!({"per_project":2}));
    let mut plan = Plan::on(working, "group", &[assign("fake"), assign("fake"), named_copy()]);
    plan.open(0);
    plan.open(1);
    plan.working.pair.service.hold_copies_for_test(true);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the worker has read the files", |plan| {
        plan.working
            .pair
            .copies()
            .iter()
            .any(|name| name.starts_with(".preparing-"))
    });
    assert_eq!(plan.row(2)["copy"]["preparing"], true);
    settings(&mut plan.working, json!({"per_project":1}));
    plan.until("the task waits for a project place again", |plan| {
        let row = plan.row(2);
        row["project_limit"] == 1 && row["copy"] == json!({})
    });
    assert!(plan.child(2).is_none());
    if !reopen_before_release {
        plan.working.pair.service.hold_copies_for_test(false);
        plan.working.pair.nothing_left();
    }
    std::fs::write(plan.working.pair.project.join("text"), "After the wait.").unwrap();
    plan.ends(1, "Done.", TurnOutcome::Done);
    plan.working.pair.service.hold_copies_for_test(false);
    starts_with_fresh_files(plan, 2);
}

#[test]
fn a_queued_copy_shows_the_project_wait_again_if_it_loses_its_place() {
    lose_place_during_preparation(false);
}

#[test]
fn a_place_reopened_before_the_old_worker_can_save_gets_a_fresh_copy() {
    lose_place_during_preparation(true);
}

fn lose_place_after_publication(checking: bool) {
    let mut working = writer();
    settings(&mut working, json!({"per_project":1}));
    let mut plan = Plan::on(working, "group", &[assign("fake")]);
    plan.open(0);
    let other = plan.working.pair.target.clone();
    let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &other);
    let earlier = give_to(&mut plan.working, &other, "earlier");
    let later = plan.give(&json!({"key":"later","assignments":[named_copy()]}));
    plan.ids.push(later["tasks"][0]["task"].as_str().unwrap().to_owned());
    plan.working.pair.harness.set_session_mode("chapter", "plan");
    plan.working.pair.service.hold_copies_for_test(true);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the later task starts its copy", |plan| {
        !plan.working.pair.copies().is_empty()
    });
    plan.rest();
    let old = plan.copy_is_published();
    crate::service_in_process::copies::wait_for_copy_step(&plan.working.pair.service);
    if checking {
        plan.wake();
    }
    assert_eq!(std::fs::read_to_string(old.join("text")).unwrap(), "Original.");
    assert_eq!(plan.row(1)["copy"]["preparing"], true);
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode("chapter", &mode);
    pair.service.on_harness_readable(&mut pair.log);
    pair.service.advance_waiting_tasks_after(Duration::ZERO, &mut pair.log);
    assert_eq!(plan.row(1)["copy"], json!({}));
    assert!(plan.child(1).is_none());
    std::fs::write(plan.working.pair.project.join("text"), "After the wait.").unwrap();
    let stop = json!({"op":"withdraw-task","thread":other,"task":earlier["task"]});
    let pair = &mut plan.working.pair;
    assert_eq!(by_person(pair, &stop)["reply"], "ok");
    pair.service.advance_waiting_tasks_after(Duration::ZERO, &mut pair.log);
    starts_with_fresh_files(plan, 1);
}

#[test]
fn a_published_copy_that_loses_its_place_before_the_worker_answers_releases_its_branch() {
    lose_place_after_publication(false);
}

#[test]
fn a_copy_that_loses_its_place_during_the_last_check_cannot_start_when_the_place_reopens() {
    lose_place_after_publication(true);
}

#[test]
fn a_copy_between_attempts_reports_preparation_and_leaves_room_for_other_work() {
    let mut plan = waiting_copy();
    let hour = Duration::from_secs(3600);
    plan.working.pair.service.set_start_again_after(hour);
    plan.working.pair.service.hold_copies_for_test(true);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the copy starts", |plan| !plan.working.pair.copies().is_empty());
    plan.working.pair.service.end_copies_as_changing_for_test();
    plan.working.pair.nothing_left();
    plan.waits(1);
    let row = plan.row(1);
    let again = plan.give(&request("group", &[assign("fake"), copy()]));
    let other = plan.working.pair.target.clone();
    let free = capacity(&mut plan.working, &other);
    assert_eq!(row["project_limit"], 1);
    assert_eq!(again["tasks"][1]["task"], plan.ids[1]);
    assert_eq!(again["tasks"][1]["copy"], row["copy"]);
    assert_eq!(row["copy"]["preparing"], true, "{row} {free}");
    assert_eq!(free["project"], json!({"limit":1,"active":0,"queued":0}));
    let give =
        json!({"op":"delegate","thread":other,"turn":1,"key":"next","messages":true,"assignments":[assign("fake")]});
    let given = by_person(&mut plan.working.pair, &give);
    let child = given["tasks"][0]["child"].as_str().unwrap_or_else(|| panic!("{given}"));
    plan.working.opens(child, 1, MODEL);
    plan.waits(1);
    assert_eq!(plan.row(1)["copy"], json!({}));
    let next = give_to(&mut plan.working, &other, "last");
    let task = next["task"].as_str().unwrap();
    plan.working.finishes(child, 1);
    plan.until("the next task takes the place", |plan| {
        !child_of(&plan.working, task).is_empty()
    });
    let last = child_of(&plan.working, task);
    plan.working.opens(&last, 1, MODEL);
    plan.working.finishes(&last, 1);
    plan.waits(1);
    assert_eq!(plan.row(1)["copy"]["preparing"], true);
    assert!(plan.working.pair.copies().is_empty());
    let pair = &mut plan.working.pair;
    pair.service.hold_copies_for_test(false);
    pair.service.advance_waiting_tasks_after(hour, &mut pair.log);
    let checking = plan.row(1);
    let retry = plan.give(&request("group", &[assign("fake"), copy()]));
    assert_eq!(checking["copy"]["preparing"], true, "{checking} {retry}");
    assert_eq!(retry["tasks"][1]["copy"], checking["copy"]);
    assert_eq!(retry["tasks"][1]["task"], plan.ids[1]);
    plan.open(1);
    assert_eq!(plan.working.pair.copies().len(), 1);
}

fn retry_while_another_copy_is_in_progress(checking: bool) {
    let mut working = writer();
    settings(&mut working, json!({"per_project":1}));
    let committed = copying(&json!({"branch":"draft","start":{"revision":"HEAD"}}));
    let members = [assign("fake"), copy(), committed];
    let mut plan = Plan::on(working, "group", &members);
    let book = goals::Conversation::open(&mut plan);
    let hour = Duration::from_secs(3600);
    plan.working.pair.service.set_start_again_after(hour);
    plan.working.pair.service.hold_copies_for_test(true);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    let prepared = |plan: &Plan| {
        let mut copies = plan.working.pair.copies().into_iter();
        let name = copies.next()?;
        copies.next().is_none().then_some(())?;
        name.strip_prefix(".preparing-").map(str::to_owned)
    };
    plan.until("the older copy is ready to save", |plan| prepared(plan).is_some());
    let old = prepared(&plan).unwrap();
    assert_eq!(plan.row(1)["copy"]["preparing"], true);
    plan.working.pair.service.end_copies_as_changing_for_test();
    plan.until("the younger copy takes the place", |plan| {
        prepared(plan).is_some_and(|id| id != old)
    });
    let kept = prepared(&plan).unwrap();
    if checking {
        plan.copy_is_published();
        crate::service_in_process::copies::wait_for_copy_step(&plan.working.pair.service);
        plan.wake();
    }
    assert_eq!(plan.row(2)["copy"]["preparing"], true);
    plan.told.clear();
    let pair = &mut plan.working.pair;
    pair.service.advance_waiting_tasks_after(hour, &mut pair.log);
    pair.service.advance_waiting_tasks_after(Duration::ZERO, &mut pair.log);
    let older = plan.row(1);
    let younger = plan.row(2);
    assert_eq!(younger["copy"]["preparing"], true, "{older} {younger}");
    assert_eq!(older["copy"], json!({}));
    let page = book.status(&mut plan);
    let queue = &page["capacity"]["tasks"];
    assert_eq!(queue[0]["task"], plan.ids[1], "{page}");
    assert_eq!(queue[1]["task"], plan.ids[2]);
    assert_eq!(queue[1]["position"], 1, "{queue}");
    assert_eq!(queue[0]["position"], 2, "{queue}");
    assert!(
        queue[0]["waiting_for"]
            .as_str()
            .unwrap()
            .contains("place in this project")
    );
    plan.wake();
    assert!(
        plan.told.iter().any(|task| task["id"] == plan.ids[1]),
        "{:?}",
        plan.told
    );
    plan.working.pair.service.hold_copies_for_test(false);
    plan.open(2);
    let again = plan.give(&request("group", &members));
    assert_eq!(again["tasks"][2]["copy"]["copy_id"], kept);
    assert_eq!(again["tasks"][1]["task"], plan.ids[1]);
    assert!(plan.child(1).is_none());
    let other = plan.working.pair.target.clone();
    let last = give_to(&mut plan.working, &other, "last");
    let last = last["task"].as_str().unwrap();
    plan.ends(2, "Done.", TurnOutcome::Done);
    plan.open(1);
    assert!(child_of(&plan.working, last).is_empty());
    plan.ends(1, "Done.", TurnOutcome::Done);
    plan.until("the next task starts", |plan| !child_of(&plan.working, last).is_empty());
    assert_eq!(plan.working.pair.count("project_copies"), 2);
    let calls = plan.working.pair.harness.calls();
    for child in [plan.child(1).unwrap(), plan.child(2).unwrap()] {
        let sent = calls
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child));
        assert_eq!(sent.count(), 1);
    }
}

#[test]
fn an_older_copy_retry_leaves_a_younger_worker_its_place() {
    retry_while_another_copy_is_in_progress(false);
}

#[test]
fn an_older_copy_retry_leaves_a_younger_copy_its_place_through_the_last_check() {
    retry_while_another_copy_is_in_progress(true);
}

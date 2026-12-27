use super::super::super::copies::{copying, repository};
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

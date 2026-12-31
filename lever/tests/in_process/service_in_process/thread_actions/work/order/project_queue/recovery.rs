use super::*;

const FREE: &str = "opencode/sample-free";

pub(super) fn remove(working: &mut Working) {
    let id = working.text("SELECT project_id FROM threads WHERE id=?1", &working.parent);
    let removed = by_person(&mut working.pair, &json!({"op":"remove-project","project":id}));
    assert_eq!(removed["reply"], "ok", "{removed}");
}

fn overlap(working: &mut Working) -> Value {
    let folder = working.pair._dir.0.clone();
    let reply = by_person(&mut working.pair, &json!({"op":"open-project","path":folder}));
    assert_eq!(reply["reply"], "project-saved", "{reply}");
    working.rows_until(|working| {
        !working
            .text(
                "SELECT CASE WHEN project_state='matched' THEN project_choices END FROM threads WHERE id=?1",
                &working.parent,
            )
            .is_empty()
    });
    reply["project"].clone()
}

fn choose(working: &mut Working, project: &Value) {
    let request = json!({"op":"choose-project","thread":working.parent,"project":project});
    let saved = by_person(&mut working.pair, &request);
    assert_eq!(saved["reply"], "project-saved", "{saved}");
}

fn interrupted() -> (Working, String) {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":1}));
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("opencode", "files-only"));
    working.breaks_off(&reader, 1);
    (working, reader)
}

#[test]
fn a_held_assignment_leaves_room_for_the_reader_that_must_resume_before_it_can_start() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":1}));
    let top = working.parent.clone();
    let (reader, _) = working.child_of(&top, "read", &asks("opencode", "files-only"));
    let given = receipt(&working.passes_on(&reader, "nested", &assign("opencode")));
    let next = given["tasks"][0]["task"].as_str().unwrap();
    assert_eq!(given["tasks"][0]["project_limit"], 1);
    working.breaks_off(&reader, 1);
    working.rows_until(|_| true);
    let rows = by_person(&mut working.pair, &json!({"op":"tasks","thread":reader}));
    assert_eq!(rows["tasks"][0]["needs"], "decision", "{rows}");
    working.sends_again(&top, &reader);
    working.opens(&reader, 2, FREE);
    assert!(child_of(&working, next).is_empty());
    working.finishes(&reader, 2);
    working.rows_until(|working| !child_of(working, next).is_empty());
    let child = child_of(&working, next);
    working.opens(&child, 1, FREE);
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 1);
    assert_eq!(working.pair.count("tasks"), 2);
}

#[test]
fn an_interrupted_assignment_cannot_borrow_a_different_projects_place() {
    let (mut working, reader) = interrupted();
    let top = working.parent.clone();
    let other = working.pair.target.clone();
    let member = give_to(&mut working, &other, "fills-original");
    assert!(member["child"].is_string());
    let outer = overlap(&mut working);
    choose(&mut working, &outer);
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 0);
    let row = working.row_of(&top, &reader);
    let again = json!({"op":"recover-tasks","thread":top,"group":row["group"],
        "revision":row["recovery"]["revision"],"action":{"kind":"send-again","task":row["id"]}});
    let denied = by_person(&mut working.pair, &again);
    assert_eq!(denied["code"], "refused", "{denied}");
    assert!(
        denied["message"].as_str().unwrap().contains("project changed"),
        "{denied}"
    );
    assert_eq!(working.task_of(&reader), "interrupted");
    assert_eq!(
        working.text("SELECT count(*)||'' FROM turns WHERE thread_id=?1", &reader),
        "1"
    );
    assert_eq!(working.brings_up(&top, &reader)["reply"], "ok");
}

#[test]
fn a_project_change_while_the_resumed_session_opens_stops_the_prompt() {
    let (mut working, reader) = interrupted();
    let top = working.parent.clone();
    working.sends_again(&top, &reader);
    let outer = overlap(&mut working);
    choose(&mut working, &outer);
    let mode = working.text("SELECT mode FROM threads WHERE id=?1", &reader);
    open_on(&mut working, &reader, &reader, &mode, FREE);
    assert!(working.prompt_in(&reader, 2).is_none());
    let sent = working.pair.harness.calls();
    assert!(
        !sent.iter().any(|call| {
            matches!(call, RecordedCall::SendPrompt { thread_id, turn: 2, .. } if thread_id == &reader)
        })
    );
}

#[test]
fn a_person_can_choose_no_project_in_an_overlapping_folder_and_still_delegate() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let top = working.parent.clone();
    overlap(&mut working);
    let ask = json!({"op":"delegate","thread":top,"turn":1,"key":"alone","assignments":[assign("fake")]});
    let ambiguous = by_person(&mut working.pair, &ask);
    assert_eq!(ambiguous["code"], "refused", "{ambiguous}");
    choose(&mut working, &Value::Null);
    let rule = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":working.pair.project,"allowed":["fake"]}]});
    assert_eq!(by_person(&mut working.pair, &rule)["reply"], "ok");
    let blocked = json!({"op":"delegate","thread":top,"turn":1,"key":"blocked","assignments":[assign("codex")]});
    let reply = by_person(&mut working.pair, &blocked);
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(working.pair.count("tasks"), 0);
    assert!(capacity(&mut working, &top).get("project").is_none());
    let task = give_to(&mut working, &top, "alone");
    working.opens(task["child"].as_str().unwrap(), 1, MODEL);
    assert_eq!(working.pair.count("tasks"), 1);
}

#[test]
fn removing_a_project_keeps_its_queue_and_its_limit_for_existing_parents() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    plan.waits(1);
    remove(&mut plan.working);
    let other = plan.working.pair.target.clone();
    let member = give_to(&mut plan.working, &other, "next");
    let last = member["task"].as_str().unwrap();
    assert_eq!(member["project_limit"], 1, "{member}");
    assert_eq!(
        capacity(&mut plan.working, &other)["project"],
        json!({"limit":1,"active":1,"queued":2})
    );
    plan.ends(0, "First.", TurnOutcome::Done);
    plan.open(1);
    assert!(child_of(&plan.working, last).is_empty());
    plan.ends(1, "Second.", TurnOutcome::Done);
    plan.until("the other parent's child starts", |plan| {
        !child_of(&plan.working, last).is_empty()
    });
    let child = child_of(&plan.working, last);
    plan.working.opens(&child, 1, MODEL);
    assert_eq!(plan.working.pair.count("tasks"), 3);
}

#[test]
fn a_new_thread_in_a_removed_folder_can_delegate_without_joining_that_project() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    remove(&mut working);
    let pair = &mut working.pair;
    let send = json!({"op":"send","text":"Read the cover.","cwd":pair.project,"mode":FULL,"instance":"fake"});
    let sent = by_person(pair, &send);
    let parent = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}"));
    drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, parent, "cover", FULL);
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, parent, 1);
    assert!(
        working
            .text("SELECT project_id FROM threads WHERE id=?1", parent)
            .is_empty()
    );
    let task = give_to(&mut working, parent, "cover");
    working.opens(task["child"].as_str().unwrap(), 1, MODEL);
    assert!(capacity(&mut working, parent).get("project").is_none());
}

#[test]
fn removing_a_project_keeps_the_interrupted_readers_recovery_available() {
    let (mut working, reader) = interrupted();
    let top = working.parent.clone();
    remove(&mut working);
    working.sends_again(&top, &reader);
    working.opens(&reader, 2, FREE);
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 1);
}

#[test]
fn the_person_can_return_saved_results_without_a_project_place_or_a_choice() {
    for removed in [false, true] {
        let (mut working, reader) = interrupted();
        let top = working.parent.clone();
        let other = working.pair.target.clone();
        let member = give_to(&mut working, &other, "full");
        assert!(member["child"].is_string(), "{member}");
        if removed {
            remove(&mut working);
        } else {
            overlap(&mut working);
        }
        let returned = working.brings_up(&top, &reader);
        assert_eq!(returned["reply"], "ok", "{returned}");
        assert_eq!(
            working.text("SELECT count(*)||'' FROM turns WHERE thread_id=?1", &reader),
            "1"
        );
    }
}

fn changed_before_prompt(assignment: Value) {
    let model = assignment["model"].as_str().unwrap().to_owned();
    let mut plan = limited(&[assign("fake"), assignment]);
    assert_eq!(plan.row(1)["project_limit"], 1);
    plan.finish(0, "Ready.");
    let child = plan.started(1);
    let outer = overlap(&mut plan.working);
    choose(&mut plan.working, &outer);
    let mode = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
    open_on(&mut plan.working, &child, &child, &mode, &model);
    assert!(plan.working.prompt_in(&child, 1).is_none());
    assert_eq!(plan.working.turn_state(&child, 1), "failed");
    assert!(
        !plan
            .working
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| { matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child) })
    );
}

#[test]
fn a_queued_reader_checks_the_original_project_before_its_first_prompt() {
    changed_before_prompt(asks("opencode", "files-only"));
}

#[test]
fn a_queued_writer_checks_the_original_project_before_its_first_prompt() {
    changed_before_prompt(assign("fake"));
}

#[test]
fn an_automatic_retry_checks_the_original_project_before_its_first_prompt() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.finish(0, "Ready.");
    let child = plan.started(1);
    let mut working = plan.working;
    working.child.clone_from(&child);
    let pause = Duration::from_secs(600);
    let pair = &mut working.pair;
    pair.service.set_start_again_after(pause);
    offer_high(pair, "child");
    drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, &child, "child", FULL);
    let mut working = super::super::super::starts::fail_folder_check(working, 1);
    let outer = overlap(&mut working);
    choose(&mut working, &outer);
    working.pair.service.start_again_after(pause * 4, &mut working.pair.log);
    assert!(working.open(1, FULL).is_none());
    assert_eq!(working.turn_state(&child, 1), "failed");
    assert!(
        !working
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| { matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child) })
    );
}

pub(super) fn mark_missing(working: &Working) {
    working
        .pair
        .db
        .execute_batch(
            "UPDATE projects SET visibility='missing';
         UPDATE project_folders SET missing=1;",
        )
        .unwrap();
}

#[test]
fn a_restored_folder_keeps_its_project_queue_before_the_next_scan() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    plan.waits(1);
    mark_missing(&plan.working);
    plan.ends(0, "Ready.", TurnOutcome::Done);
    plan.until("the next task is checked", |plan| {
        plan.child(1).is_some() || plan.row(1).get("ended").is_some()
    });
    assert!(plan.child(1).is_some(), "{}", plan.row(1));
    plan.open(1);
    let other = plan.working.pair.target.clone();
    assert_eq!(
        capacity(&mut plan.working, &other)["project"],
        json!({"limit":1,"active":1,"queued":0})
    );
    assert_eq!(give_to(&mut plan.working, &other, "next")["project_limit"], 1);
}

#[test]
fn a_restored_folder_allows_recovery_before_the_next_scan() {
    let (mut working, reader) = interrupted();
    let top = working.parent.clone();
    mark_missing(&working);
    working.sends_again(&top, &reader);
    working.opens(&reader, 2, FREE);
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 1);
}

#[test]
fn machine_activity_keeps_an_overdue_assignment_on_hold_until_the_person_sends_it_again() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":1}));
    let parent = working.parent.clone();
    let due = "2001-06-01T18:00:00Z";
    let mut assignment = asks("opencode", "files-only");
    assignment["deadline"] = json!(due);
    let (reader, prompt) = working.child_of(&parent, "read", &assignment);
    assert!(prompt.contains(due) && prompt.contains("overdue"), "{prompt}");
    working.breaks_off(&reader, 1);
    working.rows_until(|_| true);
    let row = working.row_of(&parent, &reader);
    assert_eq!(row["state"], "interrupted", "{row}");
    assert_eq!(row["recovery"]["state"], "uncertain", "{row}");
    assert_eq!(row["prompt_may_have_been_sent"], true, "{row}");
    assert_eq!(row["child"]["turn"], 1, "{row}");
    assert_eq!(
        working.text("SELECT count(*)||'' FROM turns WHERE thread_id=?1", &reader),
        "1"
    );
    working.sends_again(&parent, &reader);
    let prompt = working.opens(&reader, 2, FREE);
    assert!(prompt.contains(due) && prompt.contains("overdue"), "{prompt}");
    assert!(prompt.contains("leaves work running"), "{prompt}");
    assert_eq!(working.pair.count("tasks"), 1);
    assert_eq!(
        working.text("SELECT count(*)||'' FROM turns WHERE thread_id=?1", &reader),
        "2"
    );
}

#[test]
fn machine_activity_keeps_a_queued_deadline_on_restart_without_shortening_an_earlier_turn() {
    let mut queued = assign("fake");
    let due = "2001-06-01T18:00:00Z";
    queued["deadline"] = json!(due);
    let mut plan = limited(&[assign("fake"), queued]);
    assert!(plan.open(0).contains("No deadline"));
    plan.waits(1);
    let query = json!({"op":"inspect-activity","request":88,"query":{"action":"read"}});
    let report = by_person(&mut plan.working.pair, &query);
    let parent = report["report"]["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["thread"] == plan.working.parent)
        .unwrap();
    let waiting = &parent["waiting_deadlines"][0];
    assert_eq!(waiting["task"], plan.ids[1], "{parent}");
    assert_eq!(waiting["due_utc"], due);
    assert!(waiting["seconds_until_due"].as_i64().unwrap() < 0);
    assert!(waiting.get("elapsed_seconds").is_none());
    assert!(parent["timing"].get("deadline").is_none());
    let mut plan = waiting::again(plan);
    let child = plan.started(1);
    let prompt = plan.open(1);
    assert!(prompt.contains(due) && prompt.contains("overdue"), "{prompt}");
    plan.rest();
    assert_eq!(plan.working.pair.count("tasks"), 2);
    assert_eq!(
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child))
            .count(),
        1
    );
}

#[test]
fn project_budgets_cover_a_read_only_reviewer_from_its_first_prompt() {
    use std::fs;
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let parent = working.parent.clone();
    let project = working.text("SELECT project_id FROM threads WHERE id=?1", &parent);
    settings(
        &mut working,
        json!({"resources":{"cpu_percent":{"projects":{(project.clone()):{"maximum":25}}},"memory_mib":{"default":{"maximum":512}}}}),
    );
    let root = working.pair._dir.0.join("groups");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("cgroup.procs"), "").unwrap();
    working
        .pair
        .service
        .set_cgroup_root_for_test(root.clone(), &mut working.pair.log);
    let group = root.join("threads/.projects").join(&project);
    fs::create_dir_all(&group).unwrap();
    fs::write(group.join("cpu.max"), "max 100000").unwrap();
    fs::write(group.join("memory.max"), "max").unwrap();
    fs::write(group.join("cgroup.procs"), "").unwrap();
    fs::write(group.join("cgroup.events"), "populated 0").unwrap();
    let assigned = by_person(
        &mut working.pair,
        &json!({"op":"delegate","thread":parent,"turn":1,"key":"read","assignments":[asks("opencode","files-only")]}),
    );
    let reader = assigned["tasks"][0]["child"]
        .as_str()
        .unwrap_or_else(|| panic!("{assigned}"));
    let prompt = working.opens(reader, 1, FREE);
    let options = working.pair.harness.launch_options();
    let (_, launch) = options
        .iter()
        .find(|(_, launch)| launch.thread_id.as_deref() == Some(reader))
        .unwrap();
    assert_eq!(launch.cgroup_dir, Some(group.join(reader)), "{prompt}");
    assert!(group.join(reader).is_dir(), "{prompt}");
    assert!(!root.join("threads").join(reader).exists());
    assert_eq!(fs::read_to_string(group.join("cpu.max")).unwrap(), "25000 100000\n");
    assert_eq!(fs::read_to_string(group.join("memory.max")).unwrap(), "536870912\n");
    assert!(
        prompt.contains("CPU 25% (applied") && prompt.contains("512 MiB (applied"),
        "{prompt}"
    );
}

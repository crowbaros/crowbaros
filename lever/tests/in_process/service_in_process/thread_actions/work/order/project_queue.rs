use super::*;

mod assignments;
mod copies;
mod goals;
mod recovery;

#[test]
fn alternatives_leave_every_brief_unsent_until_the_project_has_room_for_the_whole_group() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let parent = working.parent.clone();
    let other = working.pair.target.clone();
    std::fs::write(working.pair.project.join("text"), "first").unwrap();
    let args = super::super::versions::alternatives("endings");
    let call = tool(&working.pair, "main", "delegate", args);
    assert!(capacity(&mut working, &parent)["project"]["limit"].as_u64().unwrap() >= 3);
    settings(&mut working, json!({"per_project":2}));
    working.pair.service.hold_copies_for_test(true);
    let reply = working.pair.begin(&call).expect("refused before ordering any copies");
    refused(&reply, "2 of 2 places free");
    assert_eq!(working.pair.count("tasks"), 0);
    assert_eq!(working.pair.count("project_copies"), 0);
    settings(&mut working, json!({"per_project":3}));
    let member = give_to(&mut working, &other, "index");
    let child = member["child"].as_str().unwrap();
    working.opens(child, 1, MODEL);
    let busy = working.pair.begin(&call).expect("the other parent holds a place");
    refused(&busy, "2 of 3 places free");
    assert_eq!(working.pair.count("tasks"), 1);
    assert_eq!(working.pair.count("project_copies"), 0);
    assert!(working.pair.copies().is_empty());
    assert_eq!(
        capacity(&mut working, &parent)["project"],
        json!({"limit":3,"active":1,"queued":0})
    );
    working.done(child, 1);
    std::fs::write(working.pair.project.join("text"), "current").unwrap();
    working.pair.service.hold_copies_for_test(false);
    let given = receipt(&working.pair.response(&call));
    let tasks = given["tasks"].as_array().unwrap();
    assert_eq!((tasks.len(), working.pair.copies().len()), (3, 3));
    for task in tasks {
        let path = PathBuf::from(task["copy"]["copy_path"].as_str().unwrap());
        assert_eq!(std::fs::read(path.join("text")).unwrap(), b"current");
        assert_eq!(
            task["copy"]["alternative"]["basis"],
            tasks[0]["copy"]["alternative"]["basis"]
        );
        assert!(task.get("project_limit").is_none());
        working.opens(task["child"].as_str().unwrap(), 1, MODEL);
    }
    assert_eq!(
        capacity(&mut working, &parent)["project"],
        json!({"limit":3,"active":3,"queued":0})
    );
    assert_eq!(receipt(&working.pair.response(&call))["group"], given["group"]);
    assert_eq!(working.pair.count("tasks"), 4);
}

#[test]
fn a_refused_comparison_neither_joins_nor_displaces_the_ordinary_queue() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.waits(1);
    let mut args = super::super::versions::alternatives("new");
    args["op"] = json!("delegate");
    args["thread"] = json!(plan.working.pair.target);
    args["turn"] = json!(1);
    let refused = by_person(&mut plan.working.pair, &args);
    assert_eq!(refused["code"], "refused", "{refused}");
    assert!(refused["message"].as_str().unwrap().contains("start together"));
    assert_eq!(plan.working.pair.count("tasks"), 2);
    assert!(plan.working.pair.copies().is_empty());
    plan.waits(1);
    assert_eq!(plan.row(1)["project_limit"], 1);
    plan.finish(0, "The first is ready.");
    plan.open(1);
    assert_eq!(plan.row(1)["id"], plan.ids[1]);
    assert_eq!(plan.row(1)["state"], "working");
    assert_eq!(plan.working.pair.count("tasks"), 2);
}

fn settings(working: &mut Working, delegation: Value) {
    let pair = &mut working.pair;
    let snapshot = by_person(pair, &json!({"op":"instances"}));
    let expected = snapshot["delegation"].as_object().cloned().unwrap_or_default();
    let set = json!({"op":"set-delegation","expected":expected,"delegation":delegation});
    let reply = by_person(pair, &set);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

fn limited(assignments: &[Value]) -> Plan {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    let id = working.text("SELECT project_id FROM threads WHERE id=?1", &working.parent);
    settings(&mut working, json!({"per_project":3,"project_limits":{(id):1}}));
    Plan::on(working, "group", assignments)
}

fn capacity(working: &mut Working, parent: &str) -> Value {
    let query = json!({"op":"delegate-targets","thread":parent});
    let reply = by_person(&mut working.pair, &query);
    assert_eq!(reply["reply"], "delegate-targets", "{reply}");
    reply["capacity"].clone()
}

fn give_to(working: &mut Working, parent: &str, key: &str) -> Value {
    let give = json!({"op":"delegate","thread":parent,"turn":1,"key":key,"assignments":[assign("fake")]});
    let receipt = by_person(&mut working.pair, &give);
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt["tasks"][0].clone()
}

fn child_of(working: &Working, task: &str) -> String {
    working.text("SELECT child_thread FROM tasks WHERE id=?1", task)
}

#[test]
fn a_stopped_project_wait_never_hides_the_last_idle_reviewer() {
    let mut review = assign("fake");
    review["role"] = json!("reviewer");
    let mut plan = limited(std::slice::from_ref(&review));
    plan.finish(0, "All citations checked.");
    let child = plan.child(0).unwrap();
    let query = json!({"op":"delegate-targets","thread":plan.working.parent});
    let check = |plan: &mut Plan| {
        let listed = by_person(&mut plan.working.pair, &query);
        assert_eq!(listed["saved"]["members"][0]["child"], child);
    };
    check(&mut plan);
    let other = plan.working.pair.target.clone();
    give_to(&mut plan.working, &other, "busy");
    let queued = plan.give(&json!({"key":"another","assignments":[review]}));
    let task = &queued["tasks"][0];
    assert_eq!(task["project_limit"], 1, "{queued}");
    assert!(task["child"].is_null());
    check(&mut plan);
    assert_eq!(plan.call("cancel_task", json!({"task":task["task"]}))["ok"], true);
    let result = plan.call("task_result", json!({"task":task["task"]}));
    let result: Value = serde_json::from_str(result["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["state"], "stopped");
    check(&mut plan);
}

#[test]
fn the_next_parent_in_the_project_starts_once_even_when_both_retry_their_keys() {
    let mut plan = limited(&[assign("fake")]);
    let second = plan.working.pair.target.clone();
    let first = plan.working.parent.clone();
    let waiting = give_to(&mut plan.working, &second, "next");
    assert_eq!(waiting["project_limit"], 1, "{waiting}");
    assert_eq!(waiting["after"], json!([]));
    assert_eq!(give_to(&mut plan.working, &second, "next"), waiting);
    let next = waiting["task"].as_str().unwrap();
    let last = give_to(&mut plan.working, &first, "last");
    let last_id = last["task"].as_str().unwrap();
    let mut changed = assign("fake");
    changed["brief"] = json!("Different work");
    let duplicate = json!({"op":"delegate","thread":second,"turn":1,"key":"next","assignments":[changed]});
    assert_eq!(by_person(&mut plan.working.pair, &duplicate)["code"], "invalid-request");
    let free = capacity(&mut plan.working, &second);
    assert_eq!(
        (free["active"].as_u64(), free["available"].as_u64()),
        (Some(1), Some(2))
    );
    assert_eq!(free["project"], json!({"limit":1,"active":1,"queued":2}));
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("tasks"), 3);
    plan.finish(0, "The index is ready.");
    plan.until("the next parent starts", |plan| {
        !child_of(&plan.working, next).is_empty()
    });
    let child = child_of(&plan.working, next);
    assert!(child_of(&plan.working, last_id).is_empty());
    assert_eq!(give_to(&mut plan.working, &second, "next")["child"], child);
    plan.working.opens(&child, 1, MODEL);
    plan.working.finishes(&child, 1);
    plan.until("the first parent gets another place", |plan| {
        !child_of(&plan.working, last_id).is_empty()
    });
    let final_child = child_of(&plan.working, last_id);
    assert_eq!(give_to(&mut plan.working, &first, "last")["child"], final_child);
    plan.working.opens(&final_child, 1, MODEL);
    plan.rest();
    let calls = plan.working.pair.harness.calls();
    for id in [&child, &final_child] {
        let sent = calls
            .iter()
            .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == id));
        assert_eq!(sent.count(), 1, "{id}");
    }
    assert_eq!(plan.working.pair.count("tasks"), 3);
}

#[test]
fn a_waiting_task_keeps_its_parent_place_and_only_its_owner_can_withdraw_it_before_launch() {
    let assignments = three([&[], &[], &[]]);
    let mut plan = limited(&assignments);
    let original = plan.give(&request("group", &assignments));
    let id = plan.ids[1].clone();
    assert_eq!(original["tasks"][1]["task"], id);
    assert_eq!(original["tasks"][1]["project_limit"], 1);
    let fourth = plan.call("delegate", json!({"key":"extra","assignments":[assign("fake")]}));
    refused(&fourth, "This parent has 0 of 3 places free.");
    let read = plan.call("task_result", json!({"task":id}));
    let read: Value = serde_json::from_str(read["text"].as_str().unwrap()).unwrap();
    assert_eq!(read["project_limit"], 1, "{read}");
    let other = json!({"op":"withdraw-task","thread":plan.working.pair.target,"task":id});
    assert_eq!(by_person(&mut plan.working.pair, &other)["code"], "refused");
    let parent = plan.working.parent.clone();
    let pair = &mut plan.working.pair;
    for frame in [
        json!({"op":"withdraw-task","thread":parent}),
        json!({"op":"withdraw-task","thread":parent,"task":id,"turn":1}),
        json!({"op":"stop","thread":parent,"task":id}),
        json!({"op":"stop-all","task":id}),
    ] {
        assert_eq!(by_person(pair, &frame)["reply"], "error", "{frame}");
    }
    let stop = json!({"op":"withdraw-task","thread":parent,"task":id});
    let from_thread = pair
        .service
        .handle_thread_request(PERSON, true, &parent, &stop, &mut pair.log);
    assert_eq!(from_thread.reply.unwrap()["code"], "refused");
    let unknown = pair
        .service
        .handle_request_from(PERSON, true, false, None, &stop, &mut pair.log);
    assert_eq!(unknown.reply.unwrap()["code"], "refused");
    assert_eq!(plan.row(1)["state"], "starting");
    plan.open(0);
    plan.working.pair.harness.set_session_mode("main", "ask-first");
    plan.ends(0, "Checked.", TurnOutcome::Done);
    plan.waits(1);
    waiting::until_checked(&mut plan);
    let mut withdraw = stop;
    assert_eq!(by_person(&mut plan.working.pair, &withdraw)["reply"], "ok");
    assert_eq!(by_person(&mut plan.working.pair, &withdraw)["reply"], "ok");
    let prompt = plan.open(2);
    assert!(prompt.contains("Write the summary now."), "{prompt}");
    assert_eq!(plan.row(1)["state"], "stopped");
    assert!(plan.child(1).is_none());
    withdraw["task"] = json!(plan.ids[2]);
    assert_eq!(by_person(&mut plan.working.pair, &withdraw)["code"], "refused");
    plan.ends(2, "Written.", TurnOutcome::Done);
    let replay = plan.give(&request("group", &assignments));
    assert_eq!(replay["tasks"][1]["task"], id);
    assert_eq!(
        replay["tasks"][1]["refusal"],
        "This task was stopped before it started."
    );
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 2);
}

#[test]
fn a_changed_project_rule_ends_the_ineligible_start_and_the_next_task_runs() {
    let mut plan = limited(&[assign("fake"), asks("codex", "parent"), assign("fake")]);
    plan.open(0);
    plan.waits(1);
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["fake"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    let row = waiting::ends_from(&mut plan, 1, "failed");
    assert!(
        row["error"].as_str().unwrap().contains("does not allow delegation"),
        "{row}"
    );
    assert_eq!(row["project_limit"], 1);
    assert_eq!(plan.row(0)["state"], "working");
    let restore = json!({"op":"set-project-delegation","expected":rules["projects"],"projects":[]});
    assert_eq!(by_person(&mut plan.working.pair, &restore)["reply"], "ok");
    plan.ends(0, "Checked.", TurnOutcome::Done);
    plan.finish(2, "Next.");
    assert!(plan.child(1).is_none());
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 2);
}

#[test]
fn access_is_checked_again_and_a_larger_limit_does_not_restore_it() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    parent_reports(&mut plan.working, HarnessKind::OpenCode, "ask-first");
    settings(&mut plan.working, json!({"per_project":2}));
    let row = waiting::ends_from(&mut plan, 1, "failed");
    assert!(row["error"].as_str().unwrap().contains("access changed"), "{row}");
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 1);
}

#[test]
fn a_restart_preserves_admitted_work_and_the_parent_can_cancel_before_a_place_opens() {
    let mut plan = limited(&three([&[], &[], &[]]));
    let second = plan.ids[1].clone();
    assert_eq!(plan.call("cancel_task", json!({"task":second}))["ok"], true);
    plan.waits(2);
    let mut plan = waiting::again(plan);
    assert_eq!(plan.row(1)["state"], "stopped");
    let child = plan.started(2);
    plan.open(2);
    plan.rest();
    assert_eq!(plan.row(2)["id"], plan.ids[2]);
    assert!(plan.row(2).get("project_limit").is_none());
    assert!(plan.child(1).is_none());
    assert_eq!(plan.working.pair.count("tasks"), 3);
    let calls = plan.working.pair.harness.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|c| matches!(c, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child))
            .count(),
        1
    );
}

#[test]
fn a_group_stop_withdraws_all_its_project_waits() {
    let mut plan = limited(&three([&[], &[], &[]]));
    plan.open(0);
    let group = plan.row(1)["group"].clone();
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":group});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    for index in [1, 2] {
        let stopped = waiting::ends_from(&mut plan, index, "stopped");
        assert_eq!(stopped["project_limit"], 1);
    }
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 1);
}

#[test]
fn a_full_project_leaves_another_projects_places_free_and_a_new_limit_releases_the_queue() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    plan.waits(1);
    let pair = &mut plan.working.pair;
    let art = pair._dir.0.join("Art");
    let opened = by_person(pair, &json!({"op":"open-project","path":art,"create":true}));
    assert_eq!(opened["reply"], "project-saved", "{opened}");
    let book = std::mem::replace(&mut pair.project, art);
    pair.harness.take_calls();
    offer_model(pair, "fake", MODEL);
    let send = json!({"op":"send","text":"Check the cover.","cwd":pair.project,"mode":FULL,"instance":"fake"});
    let sent = by_person(pair, &send);
    let parent = sent["thread"].as_str().unwrap_or_else(|| panic!("{sent}"));
    drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, parent, "cover", FULL);
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, parent, 1);
    pair.project = book;
    plan.until("the other folder has a project", |plan| {
        !plan
            .working
            .text(
                "SELECT CASE WHEN project_state='matched' THEN project_id END FROM threads WHERE id=?1",
                parent,
            )
            .is_empty()
    });
    assert_eq!(
        capacity(&mut plan.working, parent)["project"],
        json!({"limit":3,"active":0,"queued":0})
    );
    let member = give_to(&mut plan.working, parent, "cover");
    let child = member["child"].as_str().unwrap_or_else(|| panic!("{member}"));
    plan.working.opens(child, 1, MODEL);
    assert!(plan.child(1).is_none());
    settings(&mut plan.working, json!({"per_project":2}));
    plan.open(1);
    assert_eq!(plan.working.pair.count("tasks WHERE state='working'"), 3);
    let first = plan.working.parent.clone();
    assert_eq!(
        capacity(&mut plan.working, &first)["project"],
        json!({"limit":2,"active":2,"queued":0})
    );
    assert_eq!(
        capacity(&mut plan.working, parent)["project"],
        json!({"limit":2,"active":1,"queued":0})
    );
}

#[test]
fn a_delegate_waiting_only_for_its_own_tasks_releases_the_one_project_place() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":1}));
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let given = receipt(&working.passes_on(&middle, "nested", &assign("fake")));
    let task = given["tasks"][0]["task"].as_str().unwrap();
    assert_eq!(given["tasks"][0]["project_limit"], 1);
    assert!(child_of(&working, task).is_empty());
    assert_eq!(
        capacity(&mut working, &top)["project"],
        json!({"limit":1,"active":1,"queued":1})
    );
    working.finishes(&middle, 1);
    working.rows_until(|working| !child_of(working, task).is_empty());
    let bottom = child_of(&working, task);
    working.opens(&bottom, 1, MODEL);
    assert_eq!(
        capacity(&mut working, &top)["project"],
        json!({"limit":1,"active":1,"queued":0})
    );
    working.finishes(&bottom, 1);
    let report = working.prompt_in(&middle, 2).unwrap();
    assert!(report.contains(&format!("Answer 1 of {bottom}.")), "{report}");
    working.finishes(&middle, 2);
    working.rows_until(|working| working.text("SELECT state FROM tasks WHERE child_thread=?1", &middle) == "done");
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 0);
}

#[test]
fn an_older_order_still_waits_for_a_place_when_its_prerequisite_succeeds() {
    let mut plan = Plan::new(FULL, "group", &three([&[], &[], &[1]]));
    let group = plan.row(2)["group"].as_str().unwrap().to_owned();
    plan.working
        .pair
        .db
        .execute("DELETE FROM meta WHERE key='task_project:'||?1", [&group])
        .unwrap();
    settings(&mut plan.working, json!({"per_project":1}));
    plan.finish(0, "Nine calls.");
    plan.until("the project has no place", |plan| {
        plan.row(2).get("project_limit").is_some()
    });
    plan.waits(2);
    assert_eq!(plan.row(2)["project_limit"], 1);
    plan.finish(1, "Checked.");
    let brief = plan.open(2);
    assert!(brief.contains("Nine calls."), "{brief}");
    assert!(plan.row(2).get("project_limit").is_none());
}

#[test]
fn after_a_restart_unrelated_parents_still_share_the_original_project_queue() {
    let mut plan = limited(&[assign("fake")]);
    let second = plan.working.pair.target.clone();
    let first = plan.working.parent.clone();
    let earlier = give_to(&mut plan.working, &second, "next");
    let later = give_to(&mut plan.working, &first, "last");
    let earlier_id = earlier["task"].as_str().unwrap();
    let later_id = later["task"].as_str().unwrap();
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        let mut service = serve_fleet(HarnessKind::OpenCode, store, harness, fulcrum, dir, log);
        let set = json!({"op":"set-delegation","expected":{},"delegation":{"per_project":1}});
        let saved = service.handle_request(PERSON, true, false, &set, log).reply.unwrap();
        assert_eq!(saved["reply"], "ok", "{saved}");
        service
    });
    plan.until("the first eligible parent starts", |plan| {
        !child_of(&plan.working, earlier_id).is_empty()
    });
    let child = child_of(&plan.working, earlier_id);
    plan.working.opens(&child, 1, MODEL);
    assert_eq!(give_to(&mut plan.working, &first, "last"), later);
    assert!(child_of(&plan.working, later_id).is_empty());
    plan.working.finishes(&child, 1);
    plan.until("the next waiting parent starts", |plan| {
        !child_of(&plan.working, later_id).is_empty()
    });
    let final_child = child_of(&plan.working, later_id);
    assert_eq!(give_to(&mut plan.working, &first, "last")["child"], final_child);
    assert_eq!(plan.working.pair.count("tasks"), 3);
}

#[test]
fn a_delegate_needs_a_place_again_when_answering_its_parent() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":2}));
    let top = working.parent.clone();
    let (middle, _) = working.child_of(&top, "middle", &assign("fake"));
    let (bottom, _) = working.child_of(&middle, "nested", &assign("fake"));
    working.finishes(&middle, 1);
    let other = working.pair.target.clone();
    let work = give_to(&mut working, &other, "another");
    let task = work["task"].as_str().unwrap();
    working.rows_until(|working| !child_of(working, task).is_empty());
    let child = child_of(&working, task);
    working.opens(&child, 1, MODEL);
    settings(&mut working, json!({"per_project":1}));
    let mut rows = working.finishes(&bottom, 1);
    rows.extend(working.rows_until(|working| working.task_of(&bottom) == "done"));
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 1);
    let held = working.row_of(&top, &middle);
    assert_eq!(held["delegates"]["project_limit"], 1, "{held}");
    assert!(
        rows.iter()
            .any(|row| row["id"] == held["id"] && row["delegates"]["project_limit"] == 1),
        "{rows:?}"
    );
    assert_eq!(
        working.text("SELECT count(*)||'' FROM turns WHERE thread_id=?1", &middle),
        "1"
    );
    working.finishes(&child, 1);
    let answer = working.prompt_in(&middle, 2).unwrap();
    assert!(
        working.row_of(&top, &middle)["delegates"]
            .get("project_limit")
            .is_none()
    );
    assert!(answer.contains(&format!("Answer 1 of {bottom}.")), "{answer}");
    assert_eq!(capacity(&mut working, &top)["project"]["active"], 1);
    working.finishes(&middle, 2);
}

#[test]
fn a_project_wait_makes_its_approved_copy_only_when_the_place_opens() {
    use super::super::copies::{own, repository};
    let mut working = parent_on(HarnessKind::OpenCode, "ask-first");
    let source = working.pair.project.join("text");
    std::fs::write(&source, "original").unwrap();
    repository(&working.pair.project);
    settings(&mut working, json!({"per_project":1}));
    let work = [assign("fake"), with("fake", &own())];
    let mut plan = Plan::on(working, "group", &work);
    let [card] = plan.shown.as_slice() else {
        panic!("expected one approval for the whole group")
    };
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("Tasks without a project place will wait."), "{detail}");
    assert!(
        detail.contains("Lever makes a waiting task’s copy when it starts."),
        "{detail}"
    );
    plan.open(0);
    plan.waits(1);
    assert_eq!(plan.row(1)["project_limit"], 1);
    assert_eq!(plan.row(1)["copy"], json!({}));
    assert!(plan.working.pair.copies().is_empty());
    std::fs::write(&source, "ready to check").unwrap();
    plan.ends(0, "Written.", TurnOutcome::Done);
    plan.open(1);
    let child = plan.child(1).unwrap();
    let (id, folder) = plan.working.copy_of(&child);
    assert_eq!(
        std::fs::read_to_string(PathBuf::from(folder).join("text")).unwrap(),
        "ready to check"
    );
    assert_eq!(plan.give(&request("group", &work))["tasks"][1]["copy"]["copy_id"], id);
    assert_eq!(plan.working.pair.copies().len(), 1);
    assert_eq!(plan.working.pair.count("tasks"), 2);
    assert_eq!(plan.shown.len(), 1);
}

#[test]
fn an_unresolved_project_cannot_turn_a_full_queue_into_unlimited_starts() {
    let mut plan = limited(&[assign("fake")]);
    let pair = &mut plan.working.pair;
    let first = pair.target.clone();
    pair.db
        .execute(
            "UPDATE threads SET project_id=NULL,project_choices=NULL,project_state='matched' WHERE id=?1",
            [&first],
        )
        .unwrap();
    let targets = by_person(pair, &json!({"op":"delegate-targets","thread":first}));
    assert_eq!(targets["code"], "refused", "{targets}");
    let give = json!({"op":"delegate","thread":first,"turn":1,"key":"check","assignments":[assign("fake")]});
    let denied = by_person(pair, &give);
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(pair.count("tasks"), 1);
    pair.db
        .execute(
            "UPDATE threads SET project_id=(SELECT id FROM projects) WHERE id=?1",
            [&first],
        )
        .unwrap();
    let admitted = give_to(&mut plan.working, &first, "check");
    assert_eq!(admitted["project_limit"], 1);
    assert_eq!(plan.working.pair.count("tasks"), 2);
}

#[test]
fn lowering_the_limit_changes_the_waiting_reason_and_leaves_running_tasks_alone() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":2}));
    let steps = three([&[], &[], &[]]);
    let mut plan = Plan::on(working, "group", &steps);
    plan.open(0);
    plan.open(1);
    assert_eq!(plan.row(2)["project_limit"], 2);
    settings(&mut plan.working, json!({"per_project":1}));
    plan.until("the new limit is shown", |plan| plan.row(2)["project_limit"] == 1);
    let receipt = plan.give(&request("group", &steps));
    assert_eq!(receipt["tasks"][2]["project_limit"], 1);
    assert_eq!(receipt["tasks"][2]["task"], plan.ids[2]);
    assert_eq!(plan.working.pair.count("tasks WHERE state='working'"), 2);
    plan.ends(0, "Checked.", TurnOutcome::Done);
    plan.waits(2);
    plan.ends(1, "Also checked.", TurnOutcome::Done);
    plan.open(2);
    assert_eq!(plan.working.pair.count("tasks"), 3);
}

#[test]
fn a_group_that_exchanges_messages_needs_places_for_every_member_before_admission() {
    let mut plan = limited(&[assign("fake")]);
    let second = plan.working.pair.target.clone();
    let give = json!({"op":"delegate","thread":second,"turn":1,"key":"together","messages":true,
        "assignments":[assign("fake"),assign("fake")]});
    settings(&mut plan.working, json!({"per_project":2}));
    let denied = by_person(&mut plan.working.pair, &give);
    assert_eq!(denied["code"], "refused", "{denied}");
    assert_eq!(plan.working.pair.count("tasks"), 1);
    assert_eq!(plan.working.pair.count("task_discussions"), 0);
    settings(&mut plan.working, json!({"per_project":3}));
    let given = by_person(&mut plan.working.pair, &give);
    let tasks = given["tasks"].as_array().unwrap_or_else(|| panic!("{given}"));
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|task| task["child"].is_string()));
    assert_eq!(plan.working.pair.count("task_discussions"), 1);
    assert_eq!(plan.working.pair.count("tasks"), 3);
}

use super::*;

mod activity;
mod continuations;

fn stop_group(plan: &mut Plan) -> Value {
    let group = plan.row(0)["group"].clone();
    let frame = json!({"op":"stop-group","thread":plan.working.parent,"group":group});
    by_person(&mut plan.working.pair, &frame)
}

fn stop_group_ok(plan: &mut Plan) {
    let reply = stop_group(plan);
    assert_eq!(reply["reply"], "ok", "{reply}");
}

fn finish_before_wake(plan: &mut Plan, child: &str, turn: u64) {
    let pair = &mut plan.working.pair;
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, child, turn);
    assert_eq!(plan.working.turn_state(child, turn), "done");
}

fn hold_stop(plan: &mut Plan) {
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER hold_stop BEFORE UPDATE OF delivery ON task_groups
         WHEN NEW.delivery='suppressed' BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
}

fn save_stop(plan: &mut Plan) {
    plan.working.pair.db.execute_batch("DROP TRIGGER hold_stop").unwrap();
    plan.until("the Stop is saved", |p| {
        p.working.pair.count("task_groups WHERE delivery='suppressed'") == 1
    });
}

fn set_reminder(plan: &mut Plan, child: &str) {
    plan.working.wait_for_notification(child, "Check the chapter.", false);
}

fn set_personal_reminder(plan: &mut Plan, child: &str) {
    let reply = plan.working.calls_tool(
        child,
        "set_wait",
        json!({"on":"time","in_minutes":60,"note":"Check the chapter."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
}

fn queue(plan: &mut Plan, child: &str, message: &str) {
    plan.working.pair.harness.set_decline_steer(true);
    let follow = json!({"op":"send","thread":child,"text":message});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["reply"], "queued", "{sent}");
}

fn continue_in_new_group(plan: &mut Plan, child: &str, remove_project: bool) -> String {
    let parent = plan.working.parent.clone();
    let pair = &mut plan.working.pair;
    if remove_project {
        pair.db
            .execute_batch(
                "UPDATE threads SET project_id=NULL,project_choices=NULL,project_state='matched';
                 DELETE FROM project_folders; DELETE FROM projects;",
            )
            .unwrap();
    }
    pair.harness.take_calls();
    refresh(pair, "fake");
    answer_models(pair, MODEL);
    let next = with("fake", &json!({"continue_child":child}));
    let accepted = receipt(&plan.working.passes_on(&parent, "again", &next));
    assert_eq!(accepted["tasks"][0]["child"], child);
    accepted["tasks"][0]["task"].as_str().unwrap().into()
}

fn permission(child: &str, handle: u64) -> HarnessEvent {
    HarnessEvent::PermissionRequested {
        thread_id: child.into(),
        harness_subagent_id: None,
        subagent_title: None,
        handle,
        harness_call_id: format!("check-{handle}"),
        kind: Some("command".into()),
        title: "Check the index".into(),
        detail: None,
        path: None,
        answers: vec![("once".into(), "Allow once".into())],
        questions: Vec::new(),
    }
}

fn ask(plan: &mut Plan, index: usize) -> Value {
    let child = plan.child(index).unwrap();
    plan.working
        .pair
        .harness
        .push_event(permission(&child, 77 + index as u64));
    plan.until("a request waits", |plan| plan.row(index)["waiting"] == true);
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    json!({"op":"answer","thread":child,"request":request,"answer":"once"})
}

fn approvals(plan: &Plan) -> usize {
    plan.working
        .pair
        .harness
        .calls()
        .iter()
        .filter(|call| matches!(call, RecordedCall::AnswerPermission {answer:Some(answer),..} if answer=="once"))
        .count()
}

fn approve_once(plan: &mut Plan, answer: &Value) {
    assert_eq!(approvals(plan), 0);
    assert_eq!(person(&mut plan.working.pair, answer)["reply"], "ok");
    assert_eq!(person(&mut plan.working.pair, answer)["code"], "no-request");
    assert_eq!(approvals(plan), 1);
}

#[test]
fn a_group_stop_retries_the_save_once_without_cancelling_other_work() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":1}));
    working.pair.harness.set_decline_steer(true);
    let mut plan = Plan::on(working, "each", &three([&[], &[], &[]]));
    plan.finish(0, "An answer to keep.");
    plan.open(1);
    plan.waits(2);
    let running = plan.child(1).unwrap();
    let parent = plan.working.parent.clone();
    let other = plan.working.pair.target.clone();
    let sibling = give_to(&mut plan.working, &parent, "more");
    let id = sibling["task"].as_str().unwrap();
    assert!(child_of(&plan.working, id).is_empty());
    assert_eq!(plan.row(0)["return_pending"], true);
    assert_eq!(plan.row(2)["project_limit"], 1);
    plan.working.pair.harness.take_calls();
    hold_stop(&mut plan);
    assert_eq!(stop_group(&mut plan)["code"], "storage-error");
    assert!(plan.working.told_to_stop(SESSIONS[1]));
    save_stop(&mut plan);
    plan.rest();
    let calls = plan.working.pair.harness.calls();
    let cancelled: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            RecordedCall::CancelSession { session_id } => Some(session_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(cancelled, [SESSIONS[1]]);
    plan.working.stops(&running, 1);
    plan.until("the sibling gets the available place", |p| {
        !child_of(&p.working, id).is_empty()
    });
    let next = child_of(&plan.working, id);
    plan.working.opens(&next, 1, MODEL);
    assert_eq!(plan.row(0)["state"], "done");
    assert_ne!(plan.row(0)["return_pending"], true);
    for index in [1, 2] {
        assert_eq!(plan.row(index)["state"], "stopped");
    }
    assert_eq!(plan.child(2), None);
    assert_eq!(plan.working.turn_state(&other, 1), "working");
    plan.working.finishes(&other, 1);
    plan.working.follows_up(&other, 2);
    plan.working.follows_up(&running, 2);
    assert_eq!(plan.working.turn_state(&next, 1), "working");
    assert_eq!(plan.parent_turns(), "1");
}

#[test]
fn a_request_stays_with_its_child_while_a_free_place_goes_to_the_next_start() {
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    settings(&mut working, json!({"per_project":2}));
    let mut plan = Plan::on(working, "group", &three([&[], &[], &[]]));
    plan.open(0);
    plan.open(1);
    let answer = ask(&mut plan, 1);
    plan.waits(2);
    plan.ends(0, "Checked the API.", TurnOutcome::Done);
    plan.open(2);
    assert_eq!(plan.row(1)["waiting"], true);
    assert_eq!(approvals(&plan), 0);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    plan.ends(1, "Tests ready.", TurnOutcome::Done);
    plan.ends(2, "All ready.", TurnOutcome::Done);
    plan.end_parent(1);
    let (_, report) = plan.report(2);
    assert_eq!(report.len(), 3);
    plan.rest();
    assert_eq!(plan.parent_turns(), "2");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn a_late_answer_cannot_release_a_stopped_group_or_repeat_its_work_after_restart() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let answer = ask(&mut plan, 0);
    stop_group_ok(&mut plan);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "error");
    assert_eq!(approvals(&plan), 0);
    let mut plan = waiting::again(plan);
    plan.rest();
    for index in 0..2 {
        let row = plan.row(index);
        assert_eq!(row["group_stopped"], true, "{row}");
        assert_eq!(row["state"], "stopped", "{row}");
    }
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "error");
    assert_eq!(approvals(&plan), 0);
    assert_eq!(plan.child(1), None);
    assert_eq!(plan.parent_turns(), "1");
}

#[test]
fn restarting_with_a_pending_request_never_grants_permission_or_repeats_the_prompt() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let answer = ask(&mut plan, 0);
    plan.waits(1);
    assert_eq!(approvals(&plan), 0);
    let mut plan = waiting::again(plan);
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "error");
    plan.open(1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert_eq!(plan.parent_turns(), "1");
    assert_eq!(approvals(&plan), 0);
    assert!(
        !plan
            .working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| { matches!(c, RecordedCall::SendPrompt {thread_id,..} if thread_id==&child) })
    );
}

#[test]
fn only_the_person_in_the_owning_parent_controls_a_group() {
    let mut plan = limited(&[assign("fake")]);
    let group = plan.row(0)["group"].clone();
    let parent = plan.working.parent.clone();
    let other = json!({"op":"stop-group","thread":plan.working.pair.target,"group":group});
    assert_eq!(by_person(&mut plan.working.pair, &other)["code"], "refused");
    let frame = json!({"op":"stop-group","thread":parent,"group":group});
    let pair = &mut plan.working.pair;
    let from_thread = pair
        .service
        .handle_thread_request(PERSON, true, &parent, &frame, &mut pair.log);
    assert_eq!(from_thread.reply.unwrap()["code"], "refused");
    stop_group_ok(&mut plan);
}

#[test]
fn a_finished_answer_reaches_the_idle_parent_once() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    plan.end_parent(1);
    plan.ends(0, "A saved answer.", TurnOutcome::Done);
    assert_eq!(plan.row(0)["state"], "done");
    let (text, report) = plan.report(2);
    assert_eq!(report.len(), 1);
    assert!(text.contains("A saved answer."), "{text}");
    plan.end_parent(2);
    plan.rest();
    assert_eq!(plan.parent_turns(), "2");
}

fn nested_after_crash() -> (Plan, String, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    plan.working.breaks_off(&middle, 1);
    let follow = json!({"op":"send","thread":middle,"text":"Check the next chapter."});
    assert_eq!(person(&mut plan.working.pair, &follow)["reply"], "sent");
    plan.working.opens(&middle, 2, MODEL);
    (plan, middle, child)
}

fn nested_group() -> (Plan, String, String) {
    nested_group_on(HarnessKind::OpenCode)
}

fn nested_group_on(kind: HarnessKind) -> (Plan, String, String) {
    let mut plan = Plan::on(parent_on(kind, FULL), "group", &[assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    (plan, middle, child)
}

#[test]
fn group_stop_spares_delegates_of_a_promoted_child() {
    let (mut plan, middle, child) = nested_group();
    assert_eq!(plan.working.promote()["reply"], "ok");
    stop_group_ok(&mut plan);
    assert_eq!(plan.working.turn_state(&child, 1), "working");
    plan.working.finishes(&child, 1);
    assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
}

#[test]
fn an_assignment_checks_policy_before_its_first_prompt() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["codex"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    open_on(&mut plan.working, &child, "first", FULL, MODEL);
    plan.until("the revoked start fails", |p| p.row(0)["state"] == "failed");
    let row = plan.row(0);
    assert_eq!(
        row["error"], "Delegation is disabled for this task. Check the project and instance in Lever Settings.",
        "{row}"
    );
    assert!(
        !plan
            .working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c,RecordedCall::SendPrompt{thread_id,..} if thread_id==&child))
    );
}

#[test]
fn a_notice_reaches_a_live_parent_once() {
    let mut plan = Plan::new(FULL, "each", &[assign("fake")]);
    plan.open(0);
    plan.ends(0, "A saved answer.", TurnOutcome::Done);
    let notices = |plan: &Plan| {
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::Steer{thread_id,..} if thread_id==&plan.working.parent))
            .count()
    };
    let notice = plan.takes_notice();
    assert!(notice.contains("\"outcome\":\"finished\""), "{notice}");
    plan.rest();
    assert_eq!(notices(&plan), 1);
}

#[test]
fn a_finished_turn_still_shows_the_work_below_it() {
    use crowbar_protocol::lever::TaskSummary;

    let (mut plan, middle, child) = nested_group();
    plan.working.finishes(&middle, 1);
    assert_eq!(plan.working.turn_state(&child, 1), "working");
    let row: TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    assert_eq!(row.delegates_status().as_deref(), Some("Waiting for 1 delegate"));
    assert!(row.can_stop_group());
}

fn direct_turn_between_reports() -> (Plan, String, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    assert_eq!(plan.row(0)["state"], "working");
    assert_eq!(plan.row(0)["child"]["turn"], 1);
    (plan, middle, child)
}

fn carry_report(plan: &mut Plan, middle: &str, child: &str) {
    plan.working.finishes(middle, 2);
    plan.working.finishes(child, 1);
    assert!(plan.working.prompt_in(middle, 3).is_some());
    assert_eq!(plan.row(0)["child"]["turn"], 3);
}

fn interrupt_report(plan: &mut Plan, middle: &str) {
    plan.working.pair.harness.mark_exited(middle);
    plan.until("the nested report was interrupted", |p| {
        p.row(0)["state"] == "interrupted"
    });
}

fn failed_group_queue_drop(plan: &mut Plan, child: &str, expected: &[&str]) {
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    failed_queue_drop(plan, child, expected, &stop, &[]);
}

fn refuse_queue_drop(plan: &mut Plan) {
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_drop BEFORE UPDATE OF state ON queued WHEN NEW.state='dropped'
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
}

fn failed_queue_drop(plan: &mut Plan, child: &str, expected: &[&str], stop: &Value, repeated: &[&Value]) {
    let group = match stop["group"].as_str() {
        Some(group) => group.to_owned(),
        None => {
            let parent = stop["thread"].as_str().unwrap();
            plan.working.row_of(parent, child)["group"].as_str().unwrap().to_owned()
        }
    };
    let group_stop = stop["op"] == "stop-group";
    refuse_queue_drop(plan);
    let pair = &mut plan.working.pair;
    let failed = pair.service.handle_request(PERSON, true, false, stop, &mut pair.log);
    assert_eq!(failed.reply.unwrap()["code"], "storage-error");
    let dropped = |event: &crowbar_lever::service::Broadcast| {
        event.thread_id == child && event.message["event"] == "queued" && event.message["state"] == "dropped"
    };
    assert!(!failed.broadcasts.iter().any(dropped));
    assert_eq!(pair.count("queued WHERE state='queued'"), expected.len() as i64);
    let send = json!({"op":"send","thread":child,"text":"A new question."});
    assert_eq!(by_person(pair, &send)["code"], "storage-error");
    for &request in repeated {
        let reply = by_person(pair, request);
        assert_eq!(reply["code"], "storage-error", "{request} {reply}");
        assert_eq!(pair.count("queued WHERE state='queued'"), expected.len() as i64);
    }
    pair.db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
    let path = pair._dir.0.join("restart.sqlite");
    pair.db.execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();
    let check = |db: &rusqlite::Connection| {
        let stopped = db
            .query_row(
                "SELECT stopped=?2 AND delivery='suppressed' FROM task_groups WHERE id=?1",
                rusqlite::params![group, group_stop],
                |row| row.get::<_, bool>(0),
            )
            .unwrap();
        assert!(stopped);
        let states = db
            .prepare("SELECT state FROM queued WHERE thread_id=?1 ORDER BY seq")
            .unwrap()
            .query_map([child], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(states, expected);
    };
    let restarted = Store::open(&path, unix_now()).unwrap();
    check(&rusqlite::Connection::open(&path).unwrap());
    restarted.close().unwrap();
    let wake = pair.service.on_wake(&mut pair.log);
    assert_eq!(
        wake.broadcasts.iter().filter(|event| dropped(event)).count(),
        expected.iter().filter(|state| **state == "dropped").count()
    );
    check(&pair.db);
    assert!(!pair.service.on_wake(&mut pair.log).broadcasts.iter().any(dropped));
}

fn refuse_message_until_inputs_release(plan: &mut Plan, child: &str, key: &str) {
    let pair = &mut plan.working.pair;
    let follow = json!({"op":"send","thread":child,"text":"Check the next chapter."});
    for failure in ["ABORT,'full'", "IGNORE"] {
        pair.db
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_release BEFORE DELETE ON meta WHEN OLD.key GLOB '{key}:*'
                 BEGIN SELECT RAISE({failure}); END;"
            ))
            .unwrap();
        let failed = person(pair, &follow);
        assert_eq!(failed["code"], "storage-error", "{failed}");
        assert_eq!(pair.count("turns WHERE turn_number=2"), 0);
        assert_eq!(pair.count("queued WHERE from_person"), 0);
        assert_eq!(pair.count(&format!("meta WHERE key GLOB '{key}:*'")), 1);
        pair.db.execute_batch("DROP TRIGGER refuse_release").unwrap();
    }
}

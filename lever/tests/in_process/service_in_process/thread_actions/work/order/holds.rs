use super::*;

fn told_last(plan: &mut Plan) -> Value {
    let id = plan.ids[1].clone();
    let told = plan.told.drain(..).rfind(|task| task["id"] == id);
    told.unwrap_or_default()
}

fn writes(plan: &mut Plan) {
    let sent = json!({"op":"send","thread":plan.working.parent,"text":"Go on."});
    let pair = &mut plan.working.pair;
    pair.service.handle_request(PERSON, false, false, &sent, &mut pair.log);
    plan.rest();
}

#[test]
fn a_ready_task_asks_the_person_to_write_until_they_have_done_it() {
    let steps = [step("claude", "Check the API", &[]), step("codex", "Write it", &[1])];
    let mut plan = Plan::on(parent_on(HarnessKind::Codex, WORKSPACE), "each", &steps);
    plan.open(0);
    plan.end_parent(1);
    let parent = plan.working.parent.clone();
    assert_eq!(plan.working.choose_mode(&parent, WORKSPACE)["reply"], "mode-set");
    plan.rest();
    assert!(plan.row(1).get("needs").is_none());
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.until("the task asks for a message", |plan| {
        plan.told.iter().any(|task| task["needs"] == "message")
    });
    plan.waits(1);
    assert_eq!(plan.row(1)["needs"], "message");
    assert_eq!(told_last(&mut plan)["needs"], "message");
    plan.rest();
    assert_eq!(told_last(&mut plan), Value::Null);

    writes(&mut plan);
    plan.until("the task asks no more", |plan| {
        plan.told.iter().any(|task| task.get("needs").is_none())
    });
    let told = told_last(&mut plan);
    assert!(told["state"] == "starting" && told.get("needs").is_none(), "{told}");
    parent_reports(&mut plan.working, HarnessKind::Codex, WORKSPACE);
    assert!(plan.working.prompt_in(&parent, 2).is_some());
    plan.started(1);
    assert!(plan.row(1).get("needs").is_none());
}

#[test]
fn work_that_a_stop_missed_before_lever_ended_waits_for_the_persons_message() {
    let mut plan = Plan::new(
        FULL,
        "each",
        &[step("opencode", "Check the API", &[]), step("claude", "Write it", &[1])],
    );
    plan.open(0);
    plan.end_parent(1);
    plan.working.pair.harness.set_session_mode("main", "ask-first");
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    let full = "CREATE TRIGGER full BEFORE UPDATE OF delivery ON task_groups
         WHEN NEW.delivery='suppressed' BEGIN SELECT RAISE(ABORT,'full'); END";
    plan.working.pair.db.execute_batch(full).unwrap();
    let stop = json!({"op":"stop","thread":plan.working.parent});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
    let parent = plan.working.parent.clone();
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        serve_fleet(HarnessKind::OpenCode, store, harness, fulcrum, dir, log)
    });
    plan.working.pair.db.execute_batch("DROP TRIGGER full").unwrap();
    plan.waits(1);
    assert_eq!(plan.row(1)["needs"], "message");
    writes(&mut plan);
    open_on(&mut plan.working, &parent, "main", FULL, MODEL);
    plan.started(1);
    assert!(plan.row(1).get("needs").is_none());
}

#[test]
fn a_stop_of_a_turn_between_does_not_hold_the_work_of_an_earlier_one() {
    let mut plan = Plan::new(
        FULL,
        "each",
        &[step("opencode", "Check the API", &[]), step("claude", "Write it", &[1])],
    );
    plan.open(0);
    plan.end_parent(1);
    let parent = plan.working.parent.clone();
    for turn in [2, 3] {
        let sent = json!({"op":"send","thread":parent,"text":"Meanwhile, list the chapters."});
        assert_eq!(person(&mut plan.working.pair, &sent)["reply"], "sent");
        assert!(plan.working.prompt_in(&parent, turn).is_some());
        plan.end_parent(turn);
    }
    let stop = json!({"op":"stop","thread":parent,"turn":2});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.ends(0, "Twelve calls.", TurnOutcome::Done);
    plan.started(1);
}

#[test]
fn work_without_an_order_that_ends_after_a_hold_still_wakes_its_parent() {
    let reader = with("codex", &json!({"access":"commands"}));
    let steps = [
        reader,
        step("claude", "Check the tests", &[]),
        step("claude", "Check the guide", &[]),
    ];
    let mut plan = Plan::new(FULL, "each", &steps);
    for index in 0..3 {
        plan.open(index);
    }
    plan.end_parent(1);
    let reader = plan.child(0).unwrap();
    plan.working.pair.harness.mark_exited(&reader);
    plan.until("the reader is interrupted", |plan| {
        plan.row(0)["state"] == "interrupted"
    });
    plan.working.pair.harness.set_session_mode("main", "ask-first");
    plan.ends(1, "Nine tests pass.", TurnOutcome::Done);
    plan.rest();
    assert_eq!(plan.parent_turns(), "1");
    assert_eq!(plan.row(1)["recovery"]["state"], "held");
    assert_eq!(plan.row(2)["recovery"]["state"], "returning");
    plan.working.pair.harness.set_session_mode("main", FULL);
    plan.ends(2, "The guide is right.", TurnOutcome::Done);
    let (text, evidence) = plan.report(2);
    let reported: Vec<_> = evidence.iter().map(|task| task["id"].as_str().unwrap()).collect();
    assert_eq!(reported, plan.ids[1..], "{text}");
}

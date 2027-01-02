use super::*;

mod harness;
mod stop;

fn desktop_reply_after_delivery() -> (Plan, String) {
    let (mut plan, child, answer) = outstanding_desktop_ask(false);
    plan.end_parent(1);
    plan.ends(1, "Ready.", TurnOutcome::Done);
    plan.report(2);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
    answer.send(Answer::No).unwrap();
    assert!(plan.working.prompt_in(&child, 2).is_some());
    (plan, child)
}

#[test]
fn rejects_stop_after_the_parent_has_taken_the_report() {
    let (mut plan, child) = desktop_reply_after_delivery();
    queue(&mut plan, &child, "Check the next chapter.");
    plan.working.pair.harness.take_calls();
    let result = stop_group(&mut plan);
    assert_eq!(result["code"], "refused", "{result}");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert!(!plan.working.told_to_stop(&child));
    plan.working.finishes(&child, 2);
    assert!(plan.working.prompt_in(&child, 3).is_some());
}

#[test]
fn recovers_a_personal_desktop_reply_when_the_nested_report_is_cancelled() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    answer.send(Answer::No).unwrap();
    plan.until("the person's answer waits for the group", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
    });
    let nested = plan.working.row_of(&middle, &child);
    let stop = json!({"op":"stop-group","thread":middle,"group":nested["group"]});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.working.stops(&child, 1);
    finish_before_wake(&mut plan, &middle, 2);
    assert_eq!(plan.row(0)["child"]["turn"], 1);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    let mut plan = continuations::without_harness(plan);
    plan.rest();
    assert!(plan.row(0).get("ended").is_some(), "{}", plan.row(0));
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    restart_personal_queue(plan, &middle, 3);
}

#[test]
fn recovers_a_personal_desktop_reply_between_reports_at_restart() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    answer.send(Answer::No).unwrap();
    plan.until("the person's answer waits behind the report", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
    });
    finish_before_wake(&mut plan, &middle, 3);
    let mut plan = continuations::without_harness(plan);
    plan.until("the report ends without a harness", |p| p.row(0)["state"] == "done");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    restart_personal_queue(plan, &middle, 4);
}

fn restart_personal_queue(plan: Plan, thread: &str, turn: u64) -> String {
    let mut plan = waiting::again(plan);
    let stored = plan
        .working
        .text("SELECT text FROM queued WHERE thread_id=?1 AND state='queued'", thread);
    wake_reply_queue(&mut plan, thread);
    open_on(&mut plan.working, thread, thread, FULL, MODEL);
    let prompt = plan.working.prompt_in(thread, turn).unwrap();
    assert!(prompt.contains(&stored));
    assert_eq!(plan.working.pair.count(&format!("turns WHERE turn_number={turn}")), 1);
    assert_eq!(
        plan.working.pair.count(&format!(
            "task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number={turn}"
        )),
        0
    );
    assert_eq!(
        plan.working
            .pair
            .count("queued WHERE state='queued' AND text='Check the references.'"),
        1
    );
    prompt
}

fn permission_after_reply() -> (Plan, Value) {
    let (mut plan, child) = sending_desktop_reply();
    plan.working.pair.harness.push_event(permission(&child, 77));
    plan.until("the reply needs permission", |p| {
        p.working.pair.count("requests WHERE state='waiting'") == 1
    });
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    plan.working.finishes(&child, 2);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 1);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    (plan, answer)
}

#[test]
fn stop_withdraws_permission_after_the_desktop_reply_ends() {
    let (mut plan, answer) = permission_after_reply();
    stop_group_ok(&mut plan);
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    assert_eq!(approvals(&plan), 0);
}

#[test]
fn agent_cancellation_withdraws_permission_on_a_finished_reply() {
    let (mut plan, answer) = permission_after_reply();
    let parent = plan.working.parent.clone();
    let child = plan.child(0).unwrap();
    plan.working.cancels_the("group", &parent, &child);
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    assert_eq!(approvals(&plan), 0);
}

#[test]
fn keeps_a_later_personal_permission_available_beside_a_background_command() {
    let (mut plan, child) = personal_turn_beside_command();
    plan.working.pair.harness.push_event(permission(&child, 78));
    plan.until("the person's turn needs permission", |p| {
        p.working.pair.count("requests WHERE state='waiting' AND turn_number=3") == 1
    });
    let request = plan.working.text(
        "SELECT id FROM requests WHERE thread_id=?1 AND state='waiting' AND turn_number=3",
        &child,
    );
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    let reply = person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(approvals(&plan), 1);
    stop_group_ok(&mut plan);
    assert_eq!(plan.working.pair.harness.take_stopped_commands(), ["check"]);
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
}

#[test]
fn stops_a_background_command_without_stopping_a_later_personal_turn() {
    for by_person in [true, false] {
        let (mut plan, child) = personal_turn_beside_command();
        queue(&mut plan, &child, "Check the next chapter.");
        plan.working.pair.harness.take_calls();
        if by_person {
            stop_group_ok(&mut plan);
        } else {
            let parent = plan.working.parent.clone();
            plan.working.cancels_the("group", &parent, &child);
        }
        assert_eq!(plan.working.pair.harness.take_stopped_commands(), ["check"]);
        assert!(!plan.working.told_to_stop(&child));
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        plan.working.finishes(&child, 3);
        assert_eq!(plan.working.turn_state(&child, 3), "done");
        assert!(plan.working.prompt_in(&child, 4).is_some());
    }
}

#[test]
fn cancelling_one_task_withdraws_its_desktop_question_after_the_prompt() {
    let (mut plan, middle, child) = nested_group();
    let answer = park_desktop_ask(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    assert_eq!(plan.row(0)["state"], "working");
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, &middle);
    assert!(plan.working.told_to_stop(&child));
    plan.working.stops(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn stopping_a_later_assignment_preserves_an_earlier_desktop_question() {
    stop_later_assignment(false);
}

#[test]
fn stopping_a_later_assignment_preserves_an_earlier_queued_answer() {
    stop_later_assignment(true);
}

fn stop_later_assignment(answered: bool) {
    for interrupted in [true, false] {
        let (mut plan, child, answer) = desktop_answer_in_later_group(false);
        if answered {
            answer.send(Answer::No).unwrap();
            plan.until("the earlier answer waits for the later assignment", |p| {
                p.working.pair.count("queued WHERE state='queued'") == 1
            });
        }
        if interrupted {
            plan.working.pair.harness.mark_exited(&child);
            plan.until("the later assignment was interrupted", |p| {
                p.row(0)["state"] == "interrupted"
            });
        }
        stop_group_ok(&mut plan);
        let pair = &plan.working.pair;
        assert_eq!(pair.count("root_asks"), i64::from(!answered));
        assert_eq!(pair.count("queued WHERE state='dropped'"), 0);
        if !answered {
            answer.send(Answer::No).unwrap();
            plan.until("the earlier desktop answer reaches Lever", |p| {
                p.working.pair.count("root_asks") == 0
            });
        }
        assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 0);
        if answered {
            let plan = waiting::again(plan);
            assert_eq!(
                plan.working.pair.count("queued WHERE state='queued' AND return_from=1"),
                1
            );
        }
    }
}

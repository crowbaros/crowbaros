use super::*;

mod harness;
mod stop;

fn desktop_reply_after_delivery() -> (Plan, String) {
    let (mut plan, child, answer) = desktop_before_pause(false);
    change(&mut plan, "resume-group");
    plan.end_parent(1);
    plan.ends(1, "Ready.", TurnOutcome::Done);
    plan.report(2);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
    answer.send(Answer::No).unwrap();
    assert!(plan.working.prompt_in(&child, 2).is_some());
    (plan, child)
}

#[test]
fn group_pause_rejects_stop_after_the_parent_has_taken_the_report() {
    let (mut plan, child) = desktop_reply_after_delivery();
    queue(&mut plan, &child, "Check the next chapter.");
    plan.working.pair.harness.take_calls();
    let result = control(&mut plan, "stop-group");
    assert_eq!(result["code"], "refused", "{result}");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert!(!plan.working.told_to_stop(&child));
    plan.working.finishes(&child, 2);
    assert!(plan.working.prompt_in(&child, 3).is_some());
}

#[test]
fn group_pause_recovers_a_personal_desktop_reply_when_the_nested_report_is_cancelled() {
    for answered_first in [false, true] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        let answer = park_desktop_ask(&mut plan, &middle);
        if !answered_first {
            change(&mut plan, "pause-group");
        }
        answer.send(Answer::No).unwrap();
        plan.until("the person's answer waits for the group", |p| {
            p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
        });
        if answered_first {
            change(&mut plan, "pause-group");
        }
        plan.working.finishes(&middle, 2);
        let nested = plan.working.row_of(&middle, &child);
        let stop = json!({"op":"stop-group","thread":middle,"group":nested["group"]});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        plan.working.stops(&child, 1);
        plan.rest();
        assert_eq!(plan.row(0)["child"]["turn"], 1);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        let mut plan = continuations::without_harness(plan);
        change(&mut plan, "resume-group");
        plan.rest();
        assert!(plan.row(0).get("ended").is_some(), "{}", plan.row(0));
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        let mut plan = waiting::again(plan);
        open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
        assert!(plan.working.prompt_in(&middle, 3).is_some());
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    }
}

#[test]
fn group_pause_recovers_a_personal_desktop_reply_between_reports_at_restart() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    change(&mut plan, "pause-group");
    answer.send(Answer::No).unwrap();
    plan.until("the person's answer waits behind the report", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
    });
    plan.working.finishes(&middle, 3);
    let mut plan = continuations::without_harness(plan);
    change(&mut plan, "resume-group");
    plan.until("the report ends without a harness", |p| p.row(0)["state"] == "done");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    let mut plan = waiting::again(plan);
    open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
    assert!(plan.working.prompt_in(&middle, 4).is_some());
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=4"), 1);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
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
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 2);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 1);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    (plan, answer)
}

#[test]
fn group_pause_keeps_permission_on_a_finished_desktop_reply_until_resume() {
    let (mut plan, answer) = permission_after_reply();
    continuations::verify_project(&mut plan, &answer);
}

#[test]
fn group_pause_stop_withdraws_permission_after_the_desktop_reply_ends() {
    let (mut plan, answer) = permission_after_reply();
    change(&mut plan, "stop-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    assert_eq!(approvals(&plan), 0);
}

#[test]
fn group_pause_agent_cancellation_withdraws_permission_on_a_finished_reply() {
    let (mut plan, answer) = permission_after_reply();
    change(&mut plan, "resume-group");
    let parent = plan.working.parent.clone();
    let child = plan.child(0).unwrap();
    plan.working.cancels_the("group", &parent, &child);
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    assert_eq!(approvals(&plan), 0);
}

#[test]
fn group_pause_keeps_a_later_personal_permission_available_beside_a_background_command() {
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
    change(&mut plan, "pause-group");
    let reply = person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(approvals(&plan), 1);
    assert_eq!(plan.row(0)["pause"]["state"], "finishing");
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.harness.take_stopped_commands(), ["check"]);
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
}

#[test]
fn group_pause_stops_a_background_command_without_stopping_a_later_personal_turn() {
    for by_person in [true, false] {
        let (mut plan, child) = personal_turn_beside_command();
        queue(&mut plan, &child, "Check the next chapter.");
        plan.working.pair.harness.take_calls();
        if by_person {
            change(&mut plan, "stop-group");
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
fn group_pause_announces_the_end_of_an_earlier_assignments_desktop_operation() {
    let (mut plan, child, answer) = desktop_before_pause(false);
    change(&mut plan, "resume-group");
    continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    change(&mut plan, "pause-group");
    plan.told.clear();
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    plan.rest();
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "finishing")
    );
    plan.told.clear();
    finish.send(unavailable()).unwrap();
    plan.until("the desktop replies", |p| p.working.pair.count("queued") > 0);
    plan.rest();
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "paused")
    );
    assert_eq!(plan.working.turn_state(&child, 2), "working");
}

#[test]
fn group_pause_reports_a_running_desktop_reply_and_its_operation() {
    let (mut plan, child) = sending_desktop_reply();
    change(&mut plan, "pause-group");
    let task = |p: &mut Plan| serde_json::from_value::<crowbar_protocol::lever::TaskSummary>(p.row(0)).unwrap();
    assert_eq!(
        task(&mut plan).pause_status(),
        Some("Interrupted · This turn can’t pause")
    );
    plan.told.clear();
    plan.working.pair.harness.push_event(moved_command(&child, "working"));
    plan.rest();
    assert_eq!(
        task(&mut plan).pause_status(),
        Some("Interrupted · Finishing an operation")
    );
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "finishing")
    );
    plan.told.clear();
    plan.working.pair.harness.push_event(moved_command(&child, "done"));
    plan.told.extend(plan.working.finishes(&child, 2));
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "done");
    assert_eq!(task(&mut plan).pause_status(), None);
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "paused")
    );
}

#[test]
fn group_pause_cancelling_one_resumed_task_withdraws_its_desktop_question() {
    let (mut plan, child, answer) = parked_desktop_ask();
    plan.working.finishes(&child, 1);
    change(&mut plan, "resume-group");
    assert_eq!(plan.row(0)["state"], "working");
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, &child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_stopping_a_later_assignment_preserves_an_earlier_desktop_question() {
    stop_later_assignment(false);
}

#[test]
fn group_pause_stopping_a_later_assignment_preserves_an_earlier_queued_answer() {
    stop_later_assignment(true);
}

#[test]
fn group_pause_stopping_an_unpaused_assignment_preserves_a_resumed_desktop_question() {
    let (mut plan, child, answer) = desktop_before_pause(false);
    change(&mut plan, "resume-group");
    plan.ids[0] = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    answer.send(Answer::No).unwrap();
    plan.until("the earlier question is answered", |p| {
        p.working.pair.count("root_asks") == 0
    });
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 0);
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
        change(&mut plan, "stop-group");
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

#[test]
fn group_pause_announces_the_end_of_a_finished_replys_command() {
    operation_after_reply(false, false);
}

#[test]
fn group_pause_announces_the_end_of_a_finished_replys_helper() {
    operation_after_reply(true, false);
}

#[test]
fn group_pause_announces_the_earlier_replys_command_ending_beside_a_personal_turn() {
    operation_after_reply(false, true);
}

fn operation_after_reply(helper: bool, personal: bool) {
    let (mut plan, child) = sending_desktop_reply();
    let [subagent, command] = work_beside_a_turn(&child);
    plan.working
        .pair
        .harness
        .push_events(if helper { subagent } else { command });
    plan.working.finishes(&child, 2);
    if personal {
        plan.working.follows_up(&child, 3);
    }
    change(&mut plan, "pause-group");
    let row = plan.row(0);
    assert_eq!(
        row["pause"]["state"],
        if helper { "unsupported" } else { "finishing" },
        "{row}"
    );
    plan.rest();
    plan.told.clear();
    plan.working.pair.harness.push_event(if helper {
        task_helper(&child, "done")
    } else {
        moved_command(&child, "done")
    });
    plan.rest();
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "paused"),
        "{:?}",
        plan.told
    );
    if personal {
        assert_eq!(plan.working.turn_state(&child, 3), "working");
    }
}

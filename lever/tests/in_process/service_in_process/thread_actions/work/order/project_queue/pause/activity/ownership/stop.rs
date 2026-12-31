use super::*;

mod continued;
mod enclosing;

#[test]
fn group_pause_cancelling_one_assignment_withdraws_a_nested_replys_permission() {
    let (mut plan, middle, child) = nested_group();
    let desktop = park_desktop_ask(&mut plan, &child);
    plan.working.finishes(&child, 1);
    assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
    change(&mut plan, "pause-group");
    desktop.send(Answer::No).unwrap();
    plan.until("the nested answer waits", |p| {
        p.working.pair.count("queued WHERE state='queued'") == 1
    });
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 2).is_some());
    plan.working.pair.harness.push_event(permission(&child, 79));
    plan.until("the nested reply asks permission", |p| {
        p.working.pair.count("requests WHERE state='waiting' AND turn_number=2") == 1
    });
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    plan.working.finishes(&child, 2);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 1);
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, &middle);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    let outcome = person(&mut plan.working.pair, &answer);
    assert_eq!(outcome["code"], "no-request", "{outcome}");
    assert_eq!(approvals(&plan), 0);
}

#[test]
fn group_pause_recovers_a_personal_reply_beside_a_finished_assignments_command() {
    for answered_first in [false, true] {
        let (mut plan, child) = personal_turn_beside_command();
        let desktop = park_desktop_ask(&mut plan, &child);
        if !answered_first {
            change(&mut plan, "pause-group");
        }
        desktop.send(Answer::No).unwrap();
        plan.until("the person's answer waits beside the command", |p| {
            p.working.pair.count("queued WHERE state='queued' AND return_from=3") == 1
        });
        if answered_first {
            change(&mut plan, "pause-group");
        }
        recover_personal_message(plan, child);
    }
}

#[test]
fn group_pause_refuses_a_new_message_while_a_finished_assignments_command_runs() {
    let (mut plan, child) = personal_turn_beside_command();
    change(&mut plan, "pause-group");
    let follow = json!({"op":"send","thread":child,"text":"Check the next chapter."});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["code"], "refused", "{sent}");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
}

#[test]
fn group_pause_recovers_a_personal_message_queued_before_pause() {
    let (mut plan, child) = personal_turn_beside_command();
    queue(&mut plan, &child, "Check the next chapter.");
    change(&mut plan, "pause-group");
    assert!(recover_personal_message(plan, child).contains("Check the next chapter."));
}

fn paused_during_steer() -> (Plan, String, u64) {
    let (mut plan, child) = personal_turn_beside_command();
    let follow = json!({"op":"send","thread":child,"text":"Check the next chapter."});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["reply"], "queued", "{sent}");
    let calls = plan.working.pair.harness.calls();
    let steer = calls
        .iter()
        .find_map(|call| match call {
            RecordedCall::Steer { thread_id, steer, .. } if thread_id == &child => Some(*steer),
            _ => None,
        })
        .unwrap();
    change(&mut plan, "pause-group");
    (plan, child, steer)
}

#[test]
fn group_pause_recovers_a_personal_message_the_harness_declined_during_pause() {
    let (mut plan, child, steer) = paused_during_steer();
    plan.working.pair.harness.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("Too late.".into()),
    });
    plan.until("the declined message waits in the queue", |p| {
        p.working
            .pair
            .count("queued WHERE state='queued' AND return_from IS NULL")
            == 1
    });
    assert!(recover_personal_message(plan, child).contains("Check the next chapter."));
}

#[test]
fn group_pause_never_replays_a_personal_message_the_harness_might_have_taken() {
    let (plan, _, _) = paused_during_steer();
    let mut plan = waiting::again(plan);
    change(&mut plan, "resume-group");
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='uncertain'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=4"), 0);
}

fn recover_personal_message(mut plan: Plan, child: String) -> String {
    plan.working.finishes(&child, 3);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
    let mut plan = waiting::again(plan);
    change(&mut plan, "resume-group");
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    let prompt = plan.working.prompt_in(&child, 4).unwrap();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=4"), 1);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'paused_reply:*'"), 0);
    prompt
}

#[test]
fn group_pause_stopping_the_parent_turn_preserves_a_later_personal_turn() {
    let (mut plan, child) = personal_turn_beside_command();
    queue(&mut plan, &child, "Check the next chapter.");
    plan.working.pair.harness.take_calls();
    let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert_eq!(plan.working.pair.harness.take_stopped_commands(), ["check"]);
    assert!(!plan.working.told_to_stop(&child));
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
    assert!(plan.working.prompt_in(&child, 4).is_some());
}

#[test]
fn group_pause_stop_reaches_delegates_of_a_finished_desktop_reply() {
    let (mut plan, child) = sending_desktop_reply();
    let (nested, _) = plan.working.child_of(&child, "index", &assign("fake"));
    plan.working
        .pair
        .harness
        .push_events([moved_command(&child, "working"), moved_command(&child, "background")]);
    plan.working.finishes(&child, 2);
    plan.working.pair.harness.take_calls();
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.harness.take_stopped_commands(), ["check"]);
    assert!(plan.working.told_to_stop(&nested));
    plan.working.stops(&nested, 1);
    plan.rest();
    assert_eq!(
        plan.working
            .text("SELECT delivery FROM task_groups WHERE parent_thread=?1", &child),
        "suppressed"
    );
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
}

#[test]
fn group_pause_retry_drops_the_queue_of_a_reply_that_ended_during_stop() {
    let (mut plan, child) = sending_desktop_reply();
    queue(&mut plan, &child, "Check the next chapter.");
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER hold_stop BEFORE UPDATE OF delivery ON task_groups
         WHEN NEW.delivery='suppressed' BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    assert_eq!(control(&mut plan, "stop-group")["code"], "storage-error");
    plan.working.stops(&child, 2);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.pair.db.execute_batch("DROP TRIGGER hold_stop").unwrap();
    plan.until("the group Stop is saved", |p| {
        p.working.pair.count("task_groups WHERE stopped") == 1
    });
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 1);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
}

#[test]
fn group_pause_reaches_delegates_given_by_a_bound_reply_even_after_that_reply_finishes() {
    let (mut plan, child) = sending_desktop_reply();
    let (nested, _) = plan.working.child_of(&child, "index", &assign("fake"));
    plan.working.finishes(&child, 2);
    change(&mut plan, "pause-group");
    let row = plan.working.row_of(&child, &nested);
    assert_eq!(row["pause"]["inherited"], true, "{row}");
    plan.working.finishes(&nested, 1);
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 3).is_some());
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
}

#[test]
fn group_pause_parent_stop_reaches_the_replys_delegate_and_preserves_a_personal_turn() {
    let (mut plan, child) = sending_desktop_reply();
    let (nested, _) = plan.working.child_of(&child, "index", &assign("fake"));
    plan.working.finishes(&child, 2);
    plan.working.follows_up(&child, 3);
    queue(&mut plan, &child, "Check the next chapter.");
    plan.working.pair.harness.take_calls();
    let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert!(plan.working.told_to_stop(&nested));
    assert!(!plan.working.told_to_stop(&child));
    assert_eq!(
        plan.working
            .text("SELECT delivery FROM task_groups WHERE parent_thread=?1", &child),
        "suppressed"
    );
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.stops(&nested, 1);
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
    let prompt = plan.working.prompt_in(&child, 4).unwrap();
    assert!(prompt.contains("Check the next chapter."));
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=4"), 1);
}

#[test]
fn group_pause_rechecks_the_replys_assignment_before_its_delegate_reports() {
    let (mut plan, child) = sending_desktop_reply();
    let (nested, _) = plan.working.child_of(&child, "index", &assign("fake"));
    plan.working.finishes(&child, 2);
    change(&mut plan, "pause-group");
    continuations::clear_project(&plan);
    plan.working.finishes(&nested, 1);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 3).is_none());
    assert_eq!(plan.working.turn_state(&child, 3), "failed");
}

#[test]
fn group_pause_keeps_the_replys_report_attached_for_a_second_pause() {
    let (mut plan, child) = sending_desktop_reply();
    let (nested, _) = plan.working.child_of(&child, "index", &assign("fake"));
    plan.working.finishes(&child, 2);
    plan.working.finishes(&nested, 1);
    assert!(plan.working.prompt_in(&child, 3).is_some());
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
    plan.working.pair.harness.take_calls();
    change(&mut plan, "stop-group");
    assert!(plan.working.told_to_stop(&child));
    plan.working.stops(&child, 3);
}

#[test]
fn group_pause_cancelling_an_open_assignment_reaches_its_bound_desktop_reply() {
    cancel_open_reply("task");
}

#[test]
fn group_pause_cancelling_an_open_group_reaches_its_bound_desktop_reply() {
    cancel_open_reply("group");
}

pub(super) fn open_reply() -> (Plan, String, String) {
    let (mut plan, middle, nested) = nested_group();
    let answer = park_desktop_ask(&mut plan, &middle);
    change(&mut plan, "pause-group");
    plan.working.finishes(&middle, 1);
    answer.send(Answer::No).unwrap();
    plan.until("the reply waits for Resume", |p| {
        p.working.pair.count("queued WHERE state='queued'") == 1
    });
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(plan.row(0)["state"], "working");
    (plan, middle, nested)
}

fn cancel_open_reply(scope: &str) {
    let (mut plan, middle, nested) = open_reply();
    plan.working.pair.harness.take_calls();
    let parent = plan.working.parent.clone();
    plan.working.cancels_the(scope, &parent, &middle);
    assert!(plan.working.told_to_stop(&nested));
    assert!(plan.working.told_to_stop(&middle));
    plan.working.stops(&middle, 2);
    plan.working.stops(&nested, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
}

#[test]
fn ownership_a_desktop_question_or_reply_preserves_group_stop_when_queue_cleanup_fails() {
    for answered in [false, true] {
        let (mut plan, child, answer) = open_desktop_question();
        queue(&mut plan, &child, "Please continue.");
        if answered {
            answer.send(Answer::No).unwrap();
            plan.until("the desktop reply waits behind the message", |p| {
                p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
            });
        }
        let expected: &[&str] = if answered {
            &["dropped", "dropped"]
        } else {
            &["dropped"]
        };
        failed_group_queue_drop(&mut plan, &child, expected);
        assert_eq!(plan.working.pair.count("root_asks"), 0);
    }
}

#[test]
fn ownership_an_earlier_assignments_reply_survives_when_queue_cleanup_fails() {
    let (mut plan, child, answer) = outstanding_desktop_ask(false);
    plan.ids[0] = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    answer.send(Answer::No).unwrap();
    plan.until("the earlier reply waits for the later assignment", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
    queue(&mut plan, &child, "Please continue.");
    failed_group_queue_drop(&mut plan, &child, &["queued", "dropped"]);
}

#[test]
fn ownership_a_person_releasing_a_queued_answer_does_not_restart_the_stopped_assignment() {
    for (scope, changed) in [("task", false), ("group", false), ("task", true), ("group", true)] {
        let (mut plan, child, answer) = open_desktop_question();
        answer.send(Answer::No).unwrap();
        plan.until("the desktop reply waits for the assignment", |p| {
            p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
        });
        let parent = plan.working.parent.clone();
        plan.working.cancels_the(scope, &parent, &child);
        plan.working.stops(&child, 1);
        plan.rest();
        let reply = plan
            .working
            .text("SELECT text FROM queued WHERE thread_id=?1 AND state='queued'", &child);
        if changed {
            continuations::clear_project(&plan);
        } else if scope == "task" {
            refuse_message_until_inputs_release(&mut plan, &child, "queued_assignment");
        }
        wake_reply_queue(&mut plan, &child);
        assert!(plan.working.prompt_in(&child, 2).unwrap().contains(&reply));
        if !changed {
            let given = plan.working.passes_on(&child, "more", &assign("fake"));
            assert_eq!(given["ok"], true, "{given}");
        }
        assert_eq!(
            plan.working
                .pair
                .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=2"),
            0
        );
    }
}

#[test]
fn ownership_parent_turn_stop_reports_failed_cleanup_of_a_finished_childs_answer() {
    let (mut plan, child, answer) = desktop_before_pause(false);
    plan.working.follows_up(&child, 2);
    answer.send(Answer::No).unwrap();
    plan.until("the desktop reply waits behind a personal turn", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
    change(&mut plan, "resume-group");
    let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    queue(&mut plan, &child, "Please continue.");
    failed_queue_drop(&mut plan, &child, &["dropped", "queued"], &stop, &[&stop]);
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert_eq!(plan.working.turn_state(&child, 2), "working");
}

#[test]
fn ownership_group_stop_drops_an_answer_before_its_cancelled_assignment_settles() {
    let (mut plan, child, answer) = open_desktop_question();
    answer.send(Answer::No).unwrap();
    plan.until("the desktop reply waits behind its assignment", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, &child);
    queue(&mut plan, &child, "One more question.");
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 2);
    let plan = waiting::again(plan);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
}

fn answer_behind_personal_turn() -> (Plan, String) {
    let (mut plan, child, answer) = outstanding_desktop_ask(false);
    plan.working.follows_up(&child, 2);
    answer.send(Answer::No).unwrap();
    plan.until("the desktop reply waits behind the personal turn", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
    (plan, child)
}

#[test]
fn ownership_a_personal_turn_keeps_the_answer_of_a_finished_assignment_when_the_agent_cancels() {
    let (mut plan, child) = answer_behind_personal_turn();
    let parent = plan.working.parent.clone();
    plan.working.cancels_the("group", &parent, &child);
    plan.working.finishes(&child, 2);
    assert!(plan.working.prompt_in(&child, 3).is_some());
    let given = plan.working.passes_on(&child, "more", &assign("fake"));
    assert_eq!(given["ok"], true, "{given}");
}

#[test]
fn ownership_parent_stop_reports_a_pending_group_stop_on_a_finished_childs_answer() {
    let (mut plan, child) = answer_behind_personal_turn();
    let group = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let turn = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    let whole = json!({"op":"stop","thread":plan.working.parent});
    failed_queue_drop(&mut plan, &child, &["dropped"], &group, &[&turn, &whole]);
    assert_eq!(by_person(&mut plan.working.pair, &turn)["reply"], "ok");
}

fn nested_answer(continuation: bool) -> (Plan, String, String, Value) {
    let (mut plan, middle, child) = nested_group();
    let answer = park_desktop_ask(&mut plan, &child);
    if continuation {
        let (sibling, _) = plan.working.child_of(&middle, "notes", &assign("fake"));
        plan.working.finishes(&middle, 1);
        plan.working.finishes(&sibling, 1);
        assert!(plan.working.prompt_in(&middle, 2).is_some());
    }
    let group = plan.working.row_of(&middle, &child)["group"].clone();
    plan.working.finishes(&child, 1);
    plan.working.follows_up(&child, 2);
    answer.send(Answer::No).unwrap();
    plan.until("the nested answer waits behind the personal turn", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
    let stop = json!({"op":"stop-group","thread":middle,"group":group});
    (plan, middle, child, stop)
}

#[test]
fn ownership_nested_stop_is_pending_on_the_turn_continuing_the_assignment() {
    let (mut plan, middle, child, stop) = nested_answer(true);
    let turn = json!({"op":"stop","thread":middle,"turn":2});
    failed_queue_drop(&mut plan, &child, &["dropped"], &stop, &[&turn]);
}

#[test]
fn ownership_nested_stop_is_pending_on_the_outer_group_after_restart() {
    let (plan, _, child, stop) = nested_answer(false);
    let mut plan = waiting::again(plan);
    assert_eq!(plan.row(0)["state"], "interrupted");
    let outer = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    failed_queue_drop(&mut plan, &child, &["dropped"], &stop, &[&outer]);
}

#[test]
fn ownership_nested_stop_is_pending_on_the_outer_turn_after_restart() {
    let (plan, _, child, stop) = nested_answer(false);
    let mut plan = waiting::again(plan);
    let turn = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    failed_queue_drop(&mut plan, &child, &["dropped"], &stop, &[&turn]);
}

#[test]
fn ownership_nested_stop_on_a_turn_keeps_the_outer_turn_pending() {
    let (plan, middle, child, _) = nested_answer(false);
    let mut plan = waiting::again(plan);
    let stop = json!({"op":"stop","thread":middle,"turn":1});
    let turn = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    failed_queue_drop(&mut plan, &child, &["dropped"], &stop, &[&turn]);
}

#[test]
fn ownership_nested_stop_remains_pending_when_the_middle_assignment_finishes() {
    let (mut plan, middle, child, stop) = nested_answer(false);
    let outer = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let turn = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    refuse_queue_drop(&mut plan);
    assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
    plan.working.finishes(&middle, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    for request in [&outer, &turn] {
        let reply = by_person(&mut plan.working.pair, request);
        assert_eq!(reply["code"], "storage-error", "{request} {reply}");
    }
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.pair.db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 1);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert_eq!(by_person(&mut plan.working.pair, &turn)["reply"], "ok");
}

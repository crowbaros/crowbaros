use super::*;

mod overlap;

fn harness_report(plan: &mut Plan, child: &str, turn: u64) {
    finish_command(plan, child, turn);
    start_report(plan, child, turn);
    assert_eq!(plan.working.turn_state(child, turn + 1), "working");
}

fn finish_command(plan: &mut Plan, child: &str, turn: u64) {
    plan.working.pair.harness.report_own_turns();
    let [_, command] = work_beside_a_turn(child);
    plan.working.pair.harness.push_events(command);
    plan.working.finishes(child, turn);
    plan.working.pair.harness.push_event(moved_command(child, "done"));
    plan.rest();
}

fn start_report(plan: &mut Plan, child: &str, turn: u64) {
    plan.working.pair.harness.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: child.into(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn,
            reference: format!("report-{turn}"),
        },
    });
    plan.rest();
}

fn after_assigned_command() -> (Plan, String) {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    finish_command(&mut plan, &child, 1);
    assert_eq!(plan.row(0)["state"], "done");
    (plan, child)
}

#[test]
fn group_stop_withdraws_a_report_request_even_when_the_original_command_has_ended() {
    let (mut plan, child) = after_assigned_command();
    start_report(&mut plan, &child, 1);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    plan.working.pair.harness.push_event(permission(&child, 78));
    plan.rest();
    assert_eq!(approvals(&plan), 0);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 1);
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    stop_group_ok(&mut plan);
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    assert_eq!(approvals(&plan), 0);
    assert!(plan.working.told_to_stop(&child));
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
}

#[test]
fn cancels_a_delayed_report_after_the_original_command_and_stop() {
    let (mut plan, child) = after_assigned_command();
    stop_group_ok(&mut plan);
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 1);
    assert!(plan.working.told_to_stop(&child));
}

#[test]
fn keeps_the_original_command_when_a_nested_result_advances_the_assignment() {
    let (mut plan, middle, child) = nested_group();
    finish_command(&mut plan, &middle, 1);
    plan.working.finishes(&child, 1);
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(plan.row(0)["child"]["turn"], 2);
    plan.working.finishes(&middle, 2);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    start_report(&mut plan, &middle, 1);
    assert_eq!(plan.working.turn_state(&middle, 3), "working");
    stop_group_ok(&mut plan);
    assert!(plan.working.told_to_stop(&middle));
}

#[test]
fn group_stop_withdraws_a_harness_reports_permission_after_the_reply_finishes() {
    let (mut plan, child) = sending_desktop_reply();
    harness_report(&mut plan, &child, 2);
    plan.working.pair.harness.push_event(permission(&child, 78));
    plan.rest();
    assert_eq!(approvals(&plan), 0);
    assert_eq!(
        plan.working
            .pair
            .count("requests WHERE state='waiting' AND turn_number=3"),
        1
    );
    stop_group_ok(&mut plan);
    assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
}

#[test]
fn stop_reaches_a_finished_replys_harness_report() {
    stop_report(true, false);
}

#[test]
fn parent_stop_reaches_a_finished_replys_harness_report() {
    stop_report(false, false);
}

#[test]
fn stop_catches_a_harness_report_delayed_until_after_stop() {
    stop_report(true, true);
}

#[test]
fn parent_stop_catches_a_harness_report_delayed_until_after_stop() {
    stop_report(false, true);
}

fn stop_report(group: bool, late: bool) {
    let (mut plan, child) = sending_desktop_reply();
    finish_command(&mut plan, &child, 2);
    if !late {
        start_report(&mut plan, &child, 2);
        assert_eq!(plan.working.turn_state(&child, 3), "working");
    }
    plan.working.pair.harness.take_calls();
    if group {
        stop_group_ok(&mut plan);
    } else {
        let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    }
    if late {
        plan.working.pair.harness.take_calls();
        start_report(&mut plan, &child, 2);
        plan.working.pair.harness.cover_requests_in(FULL);
        plan.working.pair.harness.push_event(permission(&child, 79));
        plan.rest();
        assert_eq!(approvals(&plan), 0);
        assert_eq!(plan.working.pair.count("requests WHERE state='waiting'"), 0);
    }
    assert!(plan.working.told_to_stop(&child));
    plan.working.stops(&child, 3);
}

#[test]
fn task_cancellation_reaches_a_finished_replys_harness_report() {
    let (mut plan, middle, nested) = stop::open_reply();
    harness_report(&mut plan, &middle, 2);
    let parent = plan.working.parent.clone();
    plan.working.pair.harness.take_calls();
    plan.working.cancels(&parent, &middle);
    assert!(plan.working.told_to_stop(&nested));
    assert!(plan.working.told_to_stop(&middle));
    plan.working.stops(&middle, 3);
}

#[test]
fn leaves_a_personal_harness_report_alone() {
    let (mut plan, child) = sending_desktop_reply();
    plan.working.finishes(&child, 2);
    plan.working.follows_up(&child, 3);
    harness_report(&mut plan, &child, 3);
    plan.working.pair.harness.take_calls();
    stop_group_ok(&mut plan);
    assert!(!plan.working.told_to_stop(&child));
    plan.working.finishes(&child, 4);
    assert_eq!(plan.working.turn_state(&child, 4), "done");
}

#[test]
fn stop_on_a_later_parent_turn_leaves_the_earlier_harness_report_alone() {
    later_parent_stop(false);
}

#[test]
fn pending_stop_on_a_later_parent_turn_leaves_the_earlier_report_alone() {
    later_parent_stop(true);
}

fn later_parent_stop(pending: bool) {
    let (mut plan, child) = sending_desktop_reply();
    finish_command(&mut plan, &child, 2);
    let parent = plan.working.parent.clone();
    plan.end_parent(1);
    plan.working.follows_up(&parent, 2);
    let stop = json!({"op":"stop","thread":parent,"turn":2});
    if pending {
        hold_stop(&mut plan);
        assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
    } else {
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    }
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 2);
    assert!(!plan.working.told_to_stop(&child));
    plan.working.finishes(&child, 3);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
    if pending {
        save_stop(&mut plan);
    }
}

#[test]
fn stop_catches_a_harness_report_while_the_stop_is_being_saved() {
    delayed_stop(true);
}

#[test]
fn parent_stop_catches_a_harness_report_while_the_stop_is_being_saved() {
    delayed_stop(false);
}

#[test]
fn a_pending_cancellation_reaches_a_nested_harness_report() {
    for scope in ["task", "group"] {
        let (mut plan, middle, child) = nested_group();
        finish_command(&mut plan, &child, 1);
        assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
        hold_stop(&mut plan);
        let parent = plan.working.parent.clone();
        let id = plan.row(0)[if scope == "group" { "group" } else { "id" }].clone();
        let result = plan.working.calls_tool(&parent, "cancel_task", json!({scope:id}));
        assert_eq!(result["ok"], false, "{result}");
        plan.working.pair.harness.take_calls();
        start_report(&mut plan, &child, 1);
        assert!(plan.working.told_to_stop(&child), "{scope}");
        plan.working.stops(&child, 2);
        plan.working.pair.db.execute_batch("DROP TRIGGER hold_stop").unwrap();
        plan.until("the nested return is suppressed", |p| {
            p.working
                .text("SELECT delivery FROM task_groups WHERE parent_thread=?1", &middle)
                == "suppressed"
        });
    }
}

fn delayed_stop(group: bool) {
    let (mut plan, child) = sending_desktop_reply();
    finish_command(&mut plan, &child, 2);
    hold_stop(&mut plan);
    let response = if group {
        stop_group(&mut plan)
    } else {
        let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
        by_person(&mut plan.working.pair, &stop)
    };
    assert_eq!(response["code"], "storage-error", "{response}");
    plan.working.pair.harness.take_calls();
    start_report(&mut plan, &child, 2);
    assert!(plan.working.told_to_stop(&child));
    plan.working.stops(&child, 3);
    save_stop(&mut plan);
    if group {
        assert_eq!(plan.working.pair.count("task_groups WHERE stopped"), 1);
    }
}

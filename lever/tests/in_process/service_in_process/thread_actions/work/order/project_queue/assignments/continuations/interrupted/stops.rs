use super::*;

#[test]
fn stopping_the_parent_turn_stops_an_interrupted_childs_reminder() {
    stop_parent_turn(false, true);
}

#[test]
fn stopping_the_parent_turn_drops_a_queued_reply() {
    stop_parent_turn(false, false);
}

#[test]
fn stopping_the_parent_later_keeps_an_interrupted_childs_reminder() {
    stop_parent_turn(true, true);
}

#[test]
fn stopping_the_parent_later_keeps_an_earlier_queued_message() {
    stop_parent_turn(true, false);
}

fn stop_parent_turn(later: bool, interrupted: bool) {
    let (mut plan, child) = if interrupted {
        interrupted_with_reminder()
    } else {
        let mut plan = limited(&[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        queue_desktop_reply(&mut plan, &child);
        (plan, child)
    };
    let parent = plan.working.parent.clone();
    let turn = if later {
        plan.end_parent(1);
        plan.working.follows_up(&parent, 2);
        2
    } else {
        1
    };
    let stop = json!({"op":"stop","thread":parent,"turn":turn});
    let stopped = by_person(&mut plan.working.pair, &stop);
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    plan.rest();
    let pair = &plan.working.pair;
    assert_eq!(
        pair.count("turns WHERE turn_number=2 AND thread_id IN (SELECT child_thread FROM tasks)"),
        0
    );
    assert_eq!(pair.count("task_groups WHERE delivery='suppressed'"), 1);
    if !later {
        if interrupted {
            assert_eq!(pair.count("waits WHERE held='stop'"), 1);
        } else {
            assert_eq!(pair.count("queued WHERE state='dropped'"), 1);
        }
        return;
    }
    if interrupted {
        plan = waiting::again(plan);
        plan.working.notify_wait(&child);
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
    } else {
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        plan.working.finishes(&child, 1);
    }
    assert!(plan.working.prompt_in(&child, 2).is_some());
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='suppressed'"), 1);
}

fn interrupted_with_reminder() -> (Plan, String) {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    set_reminder(&mut plan, &child);
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the assigned turn was interrupted", |p| {
        p.row(0)["state"] == "interrupted"
    });
    (plan, child)
}

#[test]
fn a_delayed_stop_reaches_an_interrupted_reminder() {
    let (mut plan, _) = interrupted_with_reminder();
    let parent = plan.working.parent.clone();
    plan.end_parent(1);
    plan.working.follows_up(&parent, 2);
    let stop = json!({"op":"stop","thread":parent,"turn":1});
    let stopped = by_person(&mut plan.working.pair, &stop);
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
    assert_eq!(plan.working.turn_state(&parent, 2), "working");
}

#[test]
fn cancelling_one_assignment_announces_its_nested_reminder_immediately() {
    let (mut plan, middle, child) = nested_group();
    set_reminder(&mut plan, &child);
    plan.working.finishes(&child, 1);
    assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
    plan.working.follows_up(&child, 2);
    reminder_due(&mut plan, &child);
    let parent = plan.working.parent.clone();
    let session = plan.working.turn_to(&parent);
    let pair = &mut plan.working.pair;
    let cancel = tool(pair, &session, "cancel_task", json!({"task":plan.ids[0]}));
    let cancelled = pair
        .service
        .handle_request_from(TOOL, false, true, Some(pair.peer), &cancel, &mut pair.log);
    let reply = cancelled.reply.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(pair.count("waits WHERE held='stop'"), 1);
    assert_eq!(
        cancelled
            .broadcasts
            .iter()
            .filter(|event| event.message["event"] == "wait" && event.message["wait"]["held"] == "stop")
            .count(),
        1
    );
    let stop = json!({"op":"stop","thread":middle,"turn":1});
    let later = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
    assert!(later.broadcasts.iter().all(|event| event.message["event"] != "wait"));
}

#[test]
fn a_later_stop_leaves_an_earlier_request_open() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let answer = ask(&mut plan, 0);
    let parent = plan.working.parent.clone();
    plan.end_parent(1);
    plan.working.follows_up(&parent, 2);
    let stop = json!({"op":"stop","thread":parent,"turn":2});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.working.stops(&parent, 2);
    approve_once(&mut plan, &answer);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='suppressed'"), 1);
}

#[test]
fn stop_still_reaches_a_group_with_a_suppressed_report() {
    for whole in [true, false] {
        let (mut plan, _) = interrupted_with_reminder();
        let parent = plan.working.parent.clone();
        plan.end_parent(1);
        plan.working.follows_up(&parent, 2);
        let stop = json!({"op":"stop","thread":parent,"turn":2});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        let mut plan = waiting::again(plan);
        if whole {
            let stop = json!({"op":"stop","thread":parent});
            assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        } else {
            stop_group_ok(&mut plan);
        }
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
    }
}

fn stop_second_turn(plan: &mut Plan, thread: &str) {
    let stop = json!({"op":"stop","thread":thread,"turn":2});
    let stopped = by_person(&mut plan.working.pair, &stop);
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    plan.working.stops(thread, 2);
}

#[test]
fn delivers_a_nested_message_when_a_later_turn_stops() {
    nested_later_stop(false, false);
}

#[test]
fn delivers_a_nested_message_after_a_later_turn_was_stopped() {
    nested_later_stop(true, false);
}

#[test]
fn delivers_a_nested_reminder_when_a_later_turn_stops() {
    nested_later_stop(false, true);
}

#[test]
fn delivers_a_nested_reminder_after_a_later_turn_was_stopped() {
    nested_later_stop(true, true);
}

#[test]
fn stops_a_nested_reminder_under_an_already_suppressed_report() {
    stop_nested_reminder(false, true);
}

#[test]
fn stops_a_future_nested_reminder_under_an_already_suppressed_report() {
    stop_nested_reminder(false, false);
}

#[test]
fn parent_stop_reaches_a_nested_reminder_under_an_already_suppressed_report() {
    stop_nested_reminder(true, true);
}

fn stop_nested_reminder(parent: bool, due: bool) {
    let (mut plan, middle, child) = nested_after_crash();
    set_reminder(&mut plan, &child);
    stop_second_turn(&mut plan, &middle);
    plan.working.finishes(&child, 1);
    plan.rest();
    if due {
        reminder_due(&mut plan, &child);
    }
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
    if parent {
        let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    } else {
        stop_group_ok(&mut plan);
    }
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
}

#[test]
fn promotion_releases_work_below_a_suppressed_report() {
    let (mut plan, middle, child) = nested_after_crash();
    stop_second_turn(&mut plan, &middle);
    let promoted = plan.working.promote();
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    stop_group_ok(&mut plan);
    assert_eq!(plan.working.turn_state(&child, 1), "working");
}

fn nested_later_stop(before: bool, reminder: bool) {
    let (mut plan, middle, child) = nested_after_crash();
    if reminder {
        set_reminder(&mut plan, &child);
    } else {
        queue(&mut plan, &child, "Check the next chapter.");
    }
    if before {
        stop_second_turn(&mut plan, &middle);
    }
    if reminder {
        reminder_due(&mut plan, &child);
    }
    plan.working.finishes(&child, 1);
    if !before {
        stop_second_turn(&mut plan, &middle);
    }
    plan.rest();
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='suppressed'"), 1);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    assert_eq!(follow_up_prompts(&plan, &child), 1);
}

#[test]
fn a_later_stop_withdraws_waiters_and_leaves_active_work_alone() {
    for dependency in [false, true] {
        let mut plan = if dependency {
            Plan::new(
                FULL,
                "group",
                &[step("fake", "Index", &[]), step("fake", "Summary", &[1])],
            )
        } else {
            limited(&[assign("fake"), assign("fake")])
        };
        plan.open(0);
        plan.waits(1);
        suppress_report(&mut plan);
        assert_eq!(plan.row(0)["state"], "working");
        assert_eq!(plan.row(1)["state"], "stopped");
        assert_eq!(plan.child(1), None);
        plan.ends(0, "Ready.", TurnOutcome::Done);
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.row(1)["state"], "stopped");
        assert_eq!(plan.child(1), None);
        assert_eq!(plan.parent_turns(), "2");
    }
}

#[test]
fn a_later_stop_keeps_a_due_reminder_behind_a_busy_child() {
    for remove in [false, true] {
        let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
        let parent = plan.working.parent.clone();
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        plan.open(1);
        set_reminder(&mut plan, &child);
        plan.working.finishes(&child, 1);
        assert_eq!(plan.row(0)["state"], "done");
        plan.working.follows_up(&child, 2);
        reminder_due(&mut plan, &child);
        plan.end_parent(1);
        plan.working.follows_up(&parent, 2);
        stop_second_turn(&mut plan, &parent);
        assert_eq!(plan.working.pair.count("task_groups WHERE delivery='suppressed'"), 1);
        assert_eq!(
            plan.working
                .pair
                .count("waits WHERE held IS NULL AND pending IS NOT NULL"),
            1
        );
        if remove {
            clear_project(&plan);
        }
        plan.working.finishes(&child, 2);
        assert_eq!(plan.working.prompt_in(&child, 3).is_some(), !remove);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
        assert_eq!(plan.row(1)["state"], "working");
    }
}

#[test]
fn a_parent_stop_persists_when_the_child_finishes_stopping() {
    for whole in [false, true] {
        let mut plan = limited(&[assign("fake")]);
        plan.open(0);
        let child = plan.child(0).unwrap();
        let parent = plan.working.parent.clone();
        let mut stop = json!({"op":"stop","thread":parent});
        if !whole {
            stop["turn"] = json!(1);
        }
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        plan.working.stops(&parent, 1);
        let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
        assert!(row.active_and_attached());
        plan.working.stops(&child, 1);
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "stopped");
    }
}

fn suppressed_reports_with_a_working_sibling(reminder: bool) -> (Plan, String) {
    let (mut plan, middle, child) = nested_after_crash();
    if reminder {
        set_reminder(&mut plan, &child);
    }
    stop_second_turn(&mut plan, &middle);
    if reminder {
        plan.working.finishes(&child, 1);
    }
    plan.end_parent(1);
    let parent = plan.working.parent.clone();
    plan.working.follows_up(&parent, 2);
    stop_second_turn(&mut plan, &parent);
    assert_eq!(
        plan.working
            .pair
            .count("task_groups WHERE delivery='suppressed' AND report_only_stop AND NOT stopped"),
        2
    );
    (plan, child)
}

fn suppressed_reports(reminder: bool) -> (Plan, String) {
    let (mut plan, child) = suppressed_reports_with_a_working_sibling(reminder);
    plan.ends(1, "Ready.", TurnOutcome::Done);
    plan.rest();
    (plan, child)
}

fn outer_task(plan: &mut Plan) -> crowbar_protocol::lever::TaskSummary {
    serde_json::from_value(plan.row(0)).unwrap()
}

#[test]
fn ownership_group_stop_clears_from_every_row_when_the_last_attached_turn_finishes() {
    for nested_last in [false, true] {
        let (mut plan, child) = suppressed_reports_with_a_working_sibling(false);
        let sibling = plan.child(1).unwrap();
        let [first, last] = if nested_last {
            [sibling, child]
        } else {
            [child, sibling]
        };
        plan.working.finishes(&first, 1);
        plan.rest();
        let before = outer_task(&mut plan);
        assert!(before.can_stop_group());
        plan.told.clear();
        plan.told.extend(plan.working.finishes(&last, 1));
        plan.rest();
        let after = outer_task(&mut plan);
        assert!(!after.can_stop_group());
        assert!(after.supersedes(&before));
        assert_group_stop_cleared(&mut plan);
    }
}

#[test]
fn ownership_group_stop_reaches_a_nested_reminder_after_both_reports_were_suppressed() {
    let (mut plan, _) = suppressed_reports(true);
    assert_eq!(plan.working.pair.count("tasks WHERE ended_at IS NULL"), 0);
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
    assert!(outer_task(&mut plan).can_stop_group());
    stop_group_ok(&mut plan);
    assert!(!outer_task(&mut plan).can_stop_group());
    let plan = waiting::again(plan);
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
}

#[test]
fn ownership_group_stop_reaches_a_nested_turn_after_both_reports_were_suppressed() {
    for reminder in [false, true] {
        let (mut plan, child) = suppressed_reports(reminder);
        let turn = if reminder {
            plan.working.notify_wait(&child);
            assert!(plan.working.prompt_in(&child, 2).is_some());
            2
        } else {
            1
        };
        assert_eq!(plan.working.pair.count("waits"), 0);
        plan.working.pair.harness.take_calls();
        assert!(outer_task(&mut plan).can_stop_group());
        stop_group_ok(&mut plan);
        assert!(!outer_task(&mut plan).can_stop_group());
        assert!(plan.working.told_to_stop(&child));
        plan.working.stops(&child, turn);
        plan.rest();
        assert_eq!(plan.working.turn_state(&child, turn), "stopped");
    }
}

pub(super) fn request_and_collect_rows(plan: &mut Plan, request: &Value) {
    let pair = &mut plan.working.pair;
    let result = pair.service.handle_request(PERSON, true, false, request, &mut pair.log);
    let reply = result.reply.unwrap();
    assert_eq!(reply["reply"], "ok", "{request} {reply}");
    plan.told.extend(branches::task_rows(result.broadcasts));
}

pub(super) fn assert_group_stop_cleared(plan: &mut Plan) {
    for index in 0..plan.ids.len() {
        let row = plan.row(index);
        let saved: crowbar_protocol::lever::TaskSummary = serde_json::from_value(row.clone()).unwrap();
        assert!(!saved.can_stop_group());
        assert_eq!(plan.told.iter().rfind(|t| t["id"] == row["id"]), Some(&row));
    }
}

fn reassign_middle(plan: &mut Plan, middle: &str) -> String {
    let parent = plan.working.parent.clone();
    plan.working.follows_up(&parent, 3);
    plan.working.follows_up(middle, 3);
    plan.working.finishes(middle, 3);
    plan.rest();
    let task = continue_in_new_group(plan, middle, false);
    assert!(plan.working.prompt_in(middle, 4).is_some());
    plan.rest();
    task
}

fn finish_outer_group(plan: &mut Plan) {
    suppress_report(plan);
    plan.ends(1, "Ready.", TurnOutcome::Done);
    plan.rest();
}

#[test]
fn ownership_group_stop_clears_when_a_reassigned_parents_working_child_is_promoted_or_stopped() {
    enum Change {
        Promote,
        StopSuppressed,
        StopReporting,
    }
    use Change::*;

    for change in [Promote, StopSuppressed, StopReporting] {
        let (mut plan, child) = if matches!(change, StopReporting) {
            let (mut plan, middle, child) = nested_after_crash();
            plan.working.finishes(&middle, 2);
            plan.rest();
            finish_outer_group(&mut plan);
            (plan, child)
        } else {
            suppressed_reports(false)
        };
        let middle = plan.child(0).unwrap();
        reassign_middle(&mut plan, &middle);
        let assignment = plan.working.row_of(&middle, &child);
        assert_eq!(
            assignment["group_work_pending"] == true,
            !matches!(change, StopReporting)
        );
        assert_eq!(assignment["state"], "working");
        assert!(outer_task(&mut plan).can_stop_group());
        plan.told.clear();
        let request = match change {
            Promote => json!({"op":"promote","thread":child,"task":assignment["id"]}),
            StopSuppressed | StopReporting => json!({"op":"stop-group","thread":middle,"group":assignment["group"]}),
        };
        request_and_collect_rows(&mut plan, &request);
        plan.rest();
        assert_eq!(plan.working.turn_state(&child, 1), "working");
        assert_group_stop_cleared(&mut plan);
    }
}

fn nested_child_beside_sibling() -> (Plan, String, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    (plan, middle, child)
}

fn cancel_middle(plan: &mut Plan, middle: &str) {
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, middle);
    middle.clone_into(&mut plan.working.child);
    plan.working.stops(middle, 1);
}

#[test]
fn ownership_group_stop_clears_when_the_person_stops_an_already_cancelled_nested_group() {
    let (mut plan, middle, child) = nested_child_beside_sibling();
    cancel_middle(&mut plan, &middle);
    plan.rest();
    finish_outer_group(&mut plan);
    let assignment = plan.working.row_of(&middle, &child);
    assert_ne!(assignment["group_work_pending"], true);
    assert_eq!(assignment["state"], "working");
    assert!(outer_task(&mut plan).can_stop_group());
    plan.told.clear();
    let request = json!({"op":"stop-group","thread":middle,"group":assignment["group"]});
    request_and_collect_rows(&mut plan, &request);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 1), "working");
    assert_group_stop_cleared(&mut plan);
}

#[test]
fn ownership_group_stop_clears_when_a_cancelled_assignment_loses_its_nested_reminder() {
    for finished in [true, false] {
        let (mut plan, middle, child) = nested_child_beside_sibling();
        set_reminder(&mut plan, &child);
        if finished {
            plan.working.finishes(&child, 1);
        }
        cancel_middle(&mut plan, &middle);
        if !finished {
            plan.working.stops(&child, 1);
        }
        plan.rest();
        finish_outer_group(&mut plan);
        assert!(outer_task(&mut plan).can_stop_group());
        assert_eq!(
            plan.working
                .pair
                .count("task_groups WHERE delivery='suppressed' AND NOT report_only_stop AND NOT stopped"),
            1
        );
        plan.told.clear();
        assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
        let id = plan.working.text("SELECT id FROM waits WHERE thread_id=?1", &child);
        request_and_collect_rows(&mut plan, &json!({"op":"end-wait","wait":id}));
        plan.rest();
        assert_group_stop_cleared(&mut plan);
    }
}

#[test]
fn ownership_group_stop_tracks_the_last_turn_command_or_helper_under_a_stopping_assignment() {
    enum LastWork {
        Turn,
        Command,
        Helper,
    }
    use LastWork::*;

    for work in [Turn, Command, Helper] {
        let (mut plan, middle, child) = nested_child_beside_sibling();
        set_reminder(&mut plan, &child);
        plan.working.finishes(&child, 1);
        plan.rest();
        plan.working.notify_wait(&child);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        if !matches!(work, Turn) {
            let [subagent, command] = work_beside_a_turn(&child);
            plan.working
                .pair
                .harness
                .push_events(if matches!(work, Helper) { subagent } else { command });
            plan.working.finishes(&child, 2);
            plan.rest();
        }
        request_and_collect_rows(&mut plan, &json!({"op":"stop","thread":middle,"turn":1}));
        plan.working.stops(&middle, 1);
        plan.rest();
        finish_outer_group(&mut plan);
        assert_eq!(
            plan.working
                .pair
                .count("task_groups WHERE delivery='suppressed' AND NOT report_only_stop AND NOT stopped"),
            1
        );
        assert_eq!(plan.working.pair.count("tasks WHERE ended_at IS NULL"), 0);
        assert!(outer_task(&mut plan).can_stop_group());
        plan.told.clear();
        plan.working.pair.harness.push_event(match work {
            Helper => task_helper(&child, "done"),
            Command => moved_command(&child, "done"),
            Turn => HarnessEvent::PromptFinished {
                thread_id: child,
                turn: 2,
                outcome: TurnOutcome::Stopped,
            },
        });
        plan.rest();
        assert_group_stop_cleared(&mut plan);
    }
}

#[test]
fn ownership_group_stop_tracks_the_last_nested_reminder_until_it_leaves_the_branch() {
    enum Change {
        EndWait,
        FinishTurn,
        PromoteChild,
        PromoteParent,
    }
    use Change::*;

    enum Setup {
        Original,
        Restarted,
        Reassigned,
    }
    use Setup::*;

    for setup in [Original, Restarted, Reassigned] {
        for change in [EndWait, FinishTurn, PromoteChild, PromoteParent] {
            let (mut plan, child) = suppressed_reports(true);
            let middle = plan.child(0).unwrap();
            let mut middle_task = plan.ids[0].clone();
            match setup {
                Original => {}
                Restarted => {
                    plan = waiting::again(plan);
                    plan.rest();
                }
                Reassigned => {
                    middle_task = reassign_middle(&mut plan, &middle);
                }
            }
            let assignment = plan.working.row_of(&middle, &child);
            assert!(outer_task(&mut plan).can_stop_group());
            assert_eq!(assignment["group_work_pending"], true);
            plan.told.clear();
            let request = match change {
                EndWait => {
                    let id = plan.working.text("SELECT id FROM waits WHERE thread_id=?1", &child);
                    Some(json!({"op":"end-wait","wait":id}))
                }
                PromoteChild => Some(json!({"op":"promote","thread":child,"task":assignment["id"]})),
                PromoteParent => Some(json!({"op":"promote","thread":middle,"task":middle_task})),
                FinishTurn => None,
            };
            if let Some(request) = request {
                request_and_collect_rows(&mut plan, &request);
            } else {
                plan.working.notify_wait(&child);
                if matches!(setup, Restarted) {
                    open_on(&mut plan.working, &child, &child, FULL, MODEL);
                }
                assert!(plan.working.prompt_in(&child, 2).is_some());
                assert!(outer_task(&mut plan).can_stop_group());
                plan.told.extend(plan.working.finishes(&child, 2));
            }
            plan.rest();
            assert_group_stop_cleared(&mut plan);
            let row = plan.working.row_of(&middle, &child);
            if matches!(change, PromoteParent) {
                assert_eq!(row["group_work_pending"], true);
            } else {
                assert_ne!(row["group_work_pending"], true);
                assert_eq!(plan.told.iter().rfind(|t| t["id"] == row["id"]), Some(&row));
            }
        }
    }
}

fn suppress_report(plan: &mut Plan) {
    plan.end_parent(1);
    let parent = plan.working.parent.clone();
    plan.working.follows_up(&parent, 2);
    stop_second_turn(plan, &parent);
    plan.rest();
    assert_eq!(plan.working.pair.count("task_groups WHERE report_only_stop"), 1);
}

fn end_operation_after_suppressing_report(helper: bool) {
    let (mut plan, child) = activity::sending_desktop_reply();
    let [subagent, command] = work_beside_a_turn(&child);
    plan.working
        .pair
        .harness
        .push_events(if helper { subagent } else { command });
    plan.working.finishes(&child, 2);
    let sibling = plan.child(1).unwrap();
    if plan.working.prompt_in(&sibling, 1).is_none() {
        plan.open(1);
    }
    plan.working.finishes(&sibling, 1);
    suppress_report(&mut plan);
    assert!(outer_task(&mut plan).can_stop_group());
    plan.told.clear();
    plan.working.pair.harness.push_event(if helper {
        task_helper(&child, "done")
    } else {
        moved_command(&child, "done")
    });
    plan.rest();
    assert_group_stop_cleared(&mut plan);
}

#[test]
fn ownership_group_stop_clears_when_the_desktop_replys_command_ends() {
    end_operation_after_suppressing_report(false);
}

#[test]
fn ownership_group_stop_clears_when_the_desktop_replys_helper_ends() {
    end_operation_after_suppressing_report(true);
}

#[test]
fn ownership_group_stop_clears_when_the_reminder_owner_is_deleted() {
    let (mut plan, child) = reminder_with_sibling();
    plan.working.finishes(&child, 1);
    finish_outer_group(&mut plan);
    assert!(outer_task(&mut plan).can_stop_group());
    plan.told.clear();
    let request = json!({"op":"delete","thread":child});
    let pair = &mut plan.working.pair;
    let result = pair
        .service
        .handle_request(PERSON, true, false, &request, &mut pair.log);
    assert!(result.reply.is_none(), "{:?}", result.reply);
    plan.told.extend(branches::task_rows(result.broadcasts));
    plan.working.pair.harness.push_event(HarnessEvent::SessionDeleted {
        thread_id: child.clone(),
        result: Ok(()),
    });
    plan.until("the child is deleted", |p| {
        p.working.text("SELECT count(*)||'' FROM threads WHERE id=?1", &child) == "0"
    });
    plan.rest();
    assert_group_stop_cleared(&mut plan);
}

#[test]
fn ownership_group_stop_clears_when_the_last_queued_message_is_taken_back_or_dropped() {
    for drop_queue in [false, true] {
        let mut plan = limited(&[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        queue_desktop_reply(&mut plan, &child);
        suppress_report(&mut plan);
        finish_before_wake(&mut plan, &child, 1);
        let mut plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 1);
        assert!(outer_task(&mut plan).can_stop_group());
        plan.told.clear();
        let request = if drop_queue {
            json!({"op":"stop","thread":child})
        } else {
            let id = plan
                .working
                .text("SELECT id FROM queued WHERE thread_id=?1 AND state='queued'", &child);
            json!({"op":"unqueue","thread":child,"queued":id})
        };
        request_and_collect_rows(&mut plan, &request);
        plan.rest();
        assert_eq!(
            plan.working.pair.count("queued WHERE state='dropped'"),
            i64::from(drop_queue)
        );
        assert_group_stop_cleared(&mut plan);
    }
}

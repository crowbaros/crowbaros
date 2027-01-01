use super::*;

mod steers;

#[test]
fn group_pause_stops_a_reminder_set_during_a_resumed_desktop_reply_across_restart() {
    let (mut plan, child) = activity::sending_desktop_reply();
    set_reminder(&mut plan, &child);
    change(&mut plan, "stop-group");
    let mut plan = waiting::again(plan);
    assert_eq!(
        plan.working.pair.count("waits WHERE held='stop' AND pending IS NULL"),
        1
    );
    plan.working
        .pair
        .db
        .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&child])
        .unwrap();
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
}

#[test]
fn group_pause_holds_a_reminder_set_during_a_resumed_desktop_reply() {
    for revoke in [false, true] {
        let (mut plan, child) = activity::sending_desktop_reply();
        set_reminder(&mut plan, &child);
        plan.working.finishes(&child, 2);
        change(&mut plan, "pause-group");
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&child])
            .unwrap();
        still_waiting(&mut plan);
        if revoke {
            clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        assert_eq!(plan.working.prompt_in(&child, 3).is_some(), !revoke);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
    }
}

#[test]
fn group_pause_stopping_a_later_assignment_preserves_an_earlier_reminder() {
    for (pause, interrupted) in [(false, false), (true, true), (true, false)] {
        let (mut plan, child) = reminder_with_sibling();
        plan.working.finishes(&child, 1);
        plan.rest();
        plan.ids[0] = continue_in_new_group(&mut plan, &child, false);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        set_reminder(&mut plan, &child);
        if pause {
            change(&mut plan, "pause-group");
        }
        if interrupted {
            plan.working.pair.harness.mark_exited(&child);
            plan.until("the later assignment was interrupted", |p| {
                p.row(0)["state"] == "interrupted"
            });
        }
        change(&mut plan, "stop-group");
        let check = |p: &Plan| {
            assert_eq!(
                p.working
                    .pair
                    .count("waits WHERE held IS NULL AND seq=(SELECT min(seq) FROM waits)"),
                1
            );
            assert_eq!(
                p.working
                    .pair
                    .count("waits WHERE held='stop' AND seq=(SELECT max(seq) FROM waits)"),
                1
            );
        };
        check(&plan);
        let plan = waiting::again(plan);
        check(&plan);
    }
}

fn finished_with_reminder() -> (Plan, String) {
    let (mut plan, child) = reminder_with_sibling();
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    (plan, child)
}

#[test]
fn group_pause_keeps_a_reminder_that_falls_due_after_a_normal_finish() {
    for revoke in [false, true] {
        let (mut plan, child) = finished_with_reminder();
        reminder_due(&mut plan, &child);
        plan.rest();
        let pair = &plan.working.pair;
        assert_eq!(pair.count("turns WHERE turn_number=2"), 0);
        assert_eq!(pair.count("waits WHERE pending IS NOT NULL"), 1);
        assert_ne!(pair.service.poll_timeout_ms(), 0);
        if revoke {
            clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
    }
}

#[test]
fn group_pause_stops_an_earlier_assignments_reminder_after_restart() {
    for due in [true, false] {
        let (plan, child) = finished_with_reminder();
        let mut plan = waiting::again(plan);
        if due {
            reminder_due(&mut plan, &child);
        }
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        stop_and_check_reminder(&mut plan, &child);
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(
            plan.working.pair.count("waits WHERE held='stop' AND pending IS NULL"),
            1
        );
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    }
}

fn stop_and_check_reminder(plan: &mut Plan, child: &str) {
    let watch = json!({"op":"waits","thread":child,"watch":true});
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let pair = &mut plan.working.pair;
    let snapshot = pair.service.handle_request(PERSON, true, false, &watch, &mut pair.log);
    let subscription = snapshot.subscribe.unwrap();
    let before = snapshot.reply.unwrap();
    assert!(before["waits"][0]["held"].is_null());
    let outcome = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
    assert_eq!(outcome.reply.unwrap()["reply"], "ok");
    let waits: Vec<_> = outcome
        .broadcasts
        .iter()
        .filter(|event| event.thread_id == subscription)
        .map(|event| &event.message)
        .collect();
    assert_eq!(waits.len(), 1, "{waits:?}");
    assert_eq!(waits[0]["event"], "wait");
    assert_eq!(waits[0]["state"], "held");
    assert_eq!(waits[0]["wait"]["held"], "stop");
    assert_eq!(waits[0]["wait"]["wait"], before["waits"][0]["wait"]);
    assert_ne!(waits[0]["wait"]["came"], true);
    assert_eq!(waits[0]["wait"], by_person(pair, &watch)["waits"][0]);
    let repeated = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
    assert_eq!(repeated.reply.unwrap()["reply"], "ok");
    assert!(repeated.broadcasts.iter().all(|event| event.message["event"] != "wait"));
}

#[test]
fn group_pause_announces_a_stopped_reminder_only_after_the_stop_is_saved() {
    let (mut plan, child) = finished_with_reminder();
    reminder_due(&mut plan, &child);
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let pair = &mut plan.working.pair;
    pair.db
        .execute_batch(
            "CREATE TRIGGER skip_hold BEFORE UPDATE OF held ON waits
             WHEN NEW.held='stop' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let failed = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
    assert_eq!(failed.reply.unwrap()["code"], "storage-error");
    assert!(failed.broadcasts.iter().all(|event| event.message["event"] != "wait"));
    assert_eq!(pair.count("waits WHERE held IS NULL AND pending IS NOT NULL"), 1);
    pair.db.execute_batch("DROP TRIGGER skip_hold").unwrap();
    let saved = pair.service.on_wake(&mut pair.log);
    assert_eq!(
        saved
            .broadcasts
            .iter()
            .filter(|event| event.message["event"] == "wait" && event.message["wait"]["held"] == "stop")
            .count(),
        1
    );
    assert_eq!(pair.count("waits WHERE held='stop' AND pending IS NULL"), 1);
    assert_eq!(pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_stops_only_the_completed_assignments_own_reminder() {
    let (mut plan, child) = finished_with_reminder();
    plan.working.follows_up(&child, 2);
    set_reminder(&mut plan, &child);
    assert_eq!(plan.working.pair.count("waits"), 2);
    stop_and_check_reminder(&mut plan, &child);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE held='stop' AND seq=(SELECT min(seq) FROM waits)"),
        1
    );
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
}

#[test]
fn group_pause_rechecks_a_completed_assignments_reminder_that_was_already_due() {
    for revoke in [true, false] {
        let (mut plan, child) = reminder_with_sibling();
        plan.working.finishes(&child, 1);
        assert_eq!(plan.row(0)["state"], "done");
        plan.working.follows_up(&child, 2);
        reminder_due(&mut plan, &child);
        change(&mut plan, "pause-group");
        plan.working.finishes(&child, 2);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
        if revoke {
            clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        assert_eq!(plan.working.prompt_in(&child, 3).is_some(), !revoke);
    }
}

#[test]
fn group_pause_stops_a_nested_reminder_before_it_falls_due() {
    let (mut plan, middle, child) = nested_group();
    set_reminder(&mut plan, &child);
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(plan.working.row_of(&middle, &child)["state"], "done");
    stop_and_check_reminder(&mut plan, &child);
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_rechecks_the_original_reminder_due_before_the_next_interruption() {
    reminder_across_assignments(true, OriginalGroup::ResumeLast);
}

#[test]
fn group_pause_rechecks_the_original_reminder_due_after_the_next_interruption() {
    reminder_across_assignments(false, OriginalGroup::ResumeLast);
}

#[test]
fn group_pause_rechecks_the_original_reminder_when_only_the_new_group_paused() {
    for before in [false, true] {
        reminder_across_assignments(before, OriginalGroup::NeverPaused);
    }
}

#[test]
fn group_pause_rechecks_the_original_reminder_when_its_group_resumes_first_after_restart() {
    reminder_across_assignments(false, OriginalGroup::ResumeFirstAfterRestart);
}

enum OriginalGroup {
    NeverPaused,
    ResumeLast,
    ResumeFirstAfterRestart,
}

fn still_waiting(plan: &mut Plan) {
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
    assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 1);
}

fn reminder_across_assignments(before: bool, original: OriginalGroup) {
    for remove in [true, false] {
        let (mut plan, child) = reminder_with_sibling();
        let parent = plan.working.parent.clone();
        plan.working.finishes(&child, 1);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        let task = continue_in_new_group(&mut plan, &child, remove);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        plan.ids.push(task);
        let later = plan.row(2)["group"].clone();
        let pause = json!({"op":"pause-group","thread":parent,"group":later});
        assert_eq!(by_person(&mut plan.working.pair, &pause)["reply"], "ok");
        if before {
            reminder_due(&mut plan, &child);
        }
        plan.working.pair.harness.mark_exited(&child);
        plan.until("the later assignment was interrupted", |p| {
            p.row(2)["state"] == "interrupted"
        });
        if !before {
            reminder_due(&mut plan, &child);
        }
        if !matches!(original, OriginalGroup::NeverPaused) {
            change(&mut plan, "pause-group");
        }
        if matches!(original, OriginalGroup::ResumeFirstAfterRestart) {
            plan = waiting::again(plan);
            change(&mut plan, "resume-group");
            still_waiting(&mut plan);
        }
        let owner = reminder_owner(&plan, &child);
        let resume = json!({"op":"resume-group","thread":parent,"group":later});
        assert_eq!(by_person(&mut plan.working.pair, &resume)["reply"], "ok");
        if matches!(original, OriginalGroup::ResumeLast) {
            still_waiting(&mut plan);
            change(&mut plan, "resume-group");
        }
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        assert_eq!(plan.working.prompt_in(&child, 3).is_some(), !remove);
        assert_eq!(
            plan.working.turn_state(&child, 3),
            if remove { "failed" } else { "working" }
        );
        assert_eq!(owner, plan.ids[0]);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
    }
}

#[test]
fn group_pause_leaves_the_persons_reminder_between_reports_alone() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    set_reminder(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    plan.working.finishes(&middle, 3);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    change(&mut plan, "pause-group");
    clear_project(&plan);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    plan.working
        .pair
        .db
        .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&middle])
        .unwrap();
    assert!(plan.working.prompt_in(&middle, 4).is_some());
    assert_eq!(plan.row(1)["pause"]["state"], "unsupported");
}

#[test]
fn group_pause_stop_keeps_a_persons_due_reminder_between_reports() {
    for paused in [false, true] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        set_reminder(&mut plan, &middle);
        carry_report(&mut plan, &middle, &child);
        if paused {
            change(&mut plan, "pause-group");
        }
        reminder_due(&mut plan, &middle);
        change(&mut plan, "stop-group");
        let plan = waiting::again(plan);
        assert_eq!(
            plan.working
                .pair
                .count("waits WHERE held IS NULL AND pending IS NOT NULL"),
            1
        );
    }
}

#[test]
fn group_pause_leaves_the_persons_due_reminder_between_reports_alone() {
    for before in [true, false] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        set_reminder(&mut plan, &middle);
        carry_report(&mut plan, &middle, &child);
        change(&mut plan, "pause-group");
        if before {
            reminder_due(&mut plan, &middle);
        }
        interrupt_report(&mut plan, &middle);
        if !before {
            reminder_due(&mut plan, &middle);
        }
        resume_personal_turn(&mut plan, &middle, false);
    }
}

#[test]
fn ownership_a_resumed_reminder_and_its_own_next_reminder_stop_with_the_group() {
    let (plan, child) = paused_reminder();
    let mut plan = resume_saved_input(plan, &child, "waits WHERE pending IS NOT NULL", false);
    set_reminder(&mut plan, &child);
    change(&mut plan, "stop-group");
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert_eq!(
        plan.working.pair.count("waits WHERE held='stop' AND pending IS NULL"),
        1
    );
    assert_eq!(plan.working.pair.count("turns WHERE turn_number>=3"), 0);
}

#[test]
fn group_pause_rechecks_the_original_assignment_when_a_reminder_falls_due_after_resume() {
    for revoke in [true, false] {
        let (mut plan, child) = finished_with_reminder();
        change(&mut plan, "resume-group");
        if revoke {
            clear_project(&plan);
        }
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&child])
            .unwrap();
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
    }
}

#[test]
fn group_pause_stops_a_resumed_reminder_before_it_is_due() {
    let (mut plan, child) = finished_with_reminder();
    change(&mut plan, "resume-group");
    stop_and_check_reminder(&mut plan, &child);
}

#[test]
fn ownership_stop_reaches_a_finished_assignments_reminder_after_its_report_is_suppressed() {
    let (mut plan, child) = reminder_with_sibling();
    plan.working.finishes(&child, 1);
    plan.end_parent(1);
    let parent = plan.working.parent.clone();
    plan.working.follows_up(&parent, 2);
    let stop = json!({"op":"stop","thread":parent,"turn":2});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.working.stops(&parent, 2);
    plan.ends(1, "Ready.", TurnOutcome::Done);
    assert_eq!(
        plan.working
            .pair
            .count("task_groups WHERE delivery='suppressed' AND report_only_stop AND NOT stopped"),
        1
    );
    assert_eq!(plan.working.pair.count("tasks WHERE ended_at IS NULL"), 0);
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
    change(&mut plan, "stop-group");
    let plan = waiting::again(plan);
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
}

#[test]
fn ownership_agent_cancellation_holds_only_the_selected_assignments_due_reminder() {
    for due in [false, true] {
        let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
        let child = plan.child(0).unwrap();
        let sibling = plan.child(1).unwrap();
        for thread in [&child, &sibling] {
            plan.working.opens(thread, 1, MODEL);
            set_reminder(&mut plan, thread);
        }
        if due {
            reminder_due(&mut plan, &child);
        }
        let parent = plan.working.parent.clone();
        plan.working.cancels(&parent, &child);
        plan.working.stops(&child, 1);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "stopped");
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(
            plan.working.pair.count("waits WHERE held='stop' AND pending IS NULL"),
            i64::from(due)
        );
        assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 2 - i64::from(due));
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    }
}

#[test]
fn ownership_a_person_releasing_a_reminder_does_not_restart_the_stopped_assignment() {
    for scope in ["person", "task", "group"] {
        for changed in [false, true] {
            let (mut plan, child) = reminder_with_sibling();
            let sibling = plan.child(1).unwrap();
            if scope == "person" {
                change(&mut plan, "stop-group");
            } else {
                let parent = plan.working.parent.clone();
                plan.working.cancels_the(scope, &parent, &child);
            }
            plan.working.stops(&child, 1);
            if scope != "task" {
                plan.working.stops(&sibling, 1);
            }
            plan.rest();
            assert_eq!(
                plan.working.pair.count("waits WHERE held='stop'"),
                i64::from(scope == "person")
            );
            if scope == "task" && !changed {
                refuse_message_until_inputs_release(&mut plan, &child, "wait_source");
            }
            plan.working.follows_up(&child, 2);
            plan.working.finishes(&child, 2);
            assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
            if changed {
                clear_project(&plan);
            }
            plan.working
                .pair
                .db
                .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&child])
                .unwrap();
            assert!(plan.working.prompt_in(&child, 3).is_some());
            assert_eq!(
                plan.working
                    .pair
                    .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=3"),
                0
            );
            if !changed {
                let given = plan.working.passes_on(&child, "more", &assign("fake"));
                assert_eq!(given["ok"], true, "{given}");
            }
        }
    }
}

#[test]
fn ownership_a_future_reminder_preserves_group_stop_when_queue_cleanup_fails() {
    let (mut plan, child) = reminder_with_sibling();
    queue(&mut plan, &child, "Please continue.");
    failed_group_queue_drop(&mut plan, &child, &["dropped"]);
    assert_eq!(
        plan.working.pair.count("waits WHERE held='stop' AND pending IS NULL"),
        1
    );
}

#[test]
fn ownership_a_personal_turn_surviving_cancellation_releases_the_assignments_reminder() {
    for cancel_first in [true, false] {
        let (mut plan, middle, child) = nested_group();
        set_reminder(&mut plan, &middle);
        plan.working.finishes(&middle, 1);
        let parent = plan.working.parent.clone();
        if cancel_first {
            plan.working.cancels(&parent, &middle);
        }
        plan.working.follows_up(&middle, 2);
        if !cancel_first {
            plan.working.cancels(&parent, &middle);
        }
        plan.working.stops(&child, 1);
        plan.working.finishes(&middle, 2);
        plan.rest();
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&middle])
            .unwrap();
        assert!(plan.working.prompt_in(&middle, 3).is_some());
        assert_eq!(
            plan.working
                .pair
                .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=3"),
            0
        );
        let given = plan.working.passes_on(&middle, "more", &assign("fake"));
        assert_eq!(given["ok"], true, "{given}");
    }
}

#[test]
fn ownership_a_personal_steer_in_a_finished_report_releases_the_cancelled_reminder() {
    let (mut plan, middle, child) = nested_group();
    set_reminder(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    plan.working.finishes(&child, 1);
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    accept_personal_steer(&mut plan, &middle);
    plan.working.finishes(&middle, 2);
    plan.rest();
    let parent = plan.working.parent.clone();
    plan.working.cancels_the("group", &parent, &middle);
    check_released_reminder(plan, &middle, 3);
}

#[test]
fn ownership_a_personal_steer_on_the_assignment_turn_releases_the_cancelled_reminder() {
    let (mut plan, child) = reminder_with_sibling();
    accept_personal_steer(&mut plan, &child);
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    let parent = plan.working.parent.clone();
    plan.working.cancels_the("group", &parent, &child);
    let sibling = plan.child(1).unwrap();
    plan.working.stops(&sibling, 1);
    check_released_reminder(plan, &child, 2);
}

#[test]
fn ownership_a_personal_steer_before_a_nested_report_releases_the_cancelled_reminder() {
    let (mut plan, middle, child) = nested_group();
    set_reminder(&mut plan, &middle);
    accept_personal_steer(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    plan.working.finishes(&child, 1);
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    plan.working.finishes(&middle, 2);
    plan.rest();
    assert_eq!(plan.row(0)["child"]["turn"], 2);
    let parent = plan.working.parent.clone();
    plan.working.cancels_the("group", &parent, &middle);
    check_released_reminder(plan, &middle, 3);
}

#[test]
fn ownership_a_personal_steer_on_a_stopped_assignment_cannot_release_the_reminder() {
    let (mut plan, child) = reminder_with_sibling();
    accept_personal_steer(&mut plan, &child);
    let parent = plan.working.parent.clone();
    plan.working.cancels_the("group", &parent, &child);
    let sibling = plan.child(1).unwrap();
    plan.working.stops(&child, 1);
    plan.working.stops(&sibling, 1);
    plan.rest();
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 1), "stopped");
    check_original_reminder(&plan, &child);
}

fn check_original_reminder(plan: &Plan, child: &str) {
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
    assert_eq!(
        plan.working.text(
            "SELECT m.value FROM waits w JOIN meta m ON m.key='wait_source:'||w.id WHERE w.thread_id=?1 AND w.reminder_task=m.value",
            child
        ),
        plan.ids[0]
    );
}

fn cancelled_during_steer() -> (Plan, String, u64) {
    let (mut plan, child) = reminder_with_sibling();
    let parent = plan.working.parent.clone();
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    let group = plan.row(0)["group"].clone();
    let later = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    let cancelled = plan.working.calls_tool(&parent, "cancel_task", json!({"group":group}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    let sibling = plan.child(1).unwrap();
    plan.working.stops(&sibling, 1);
    let steer = send_personal_steer(&mut plan, &child);
    let cancelled = plan.working.calls_tool(&parent, "cancel_task", json!({"task":later}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert_eq!(
        plan.working
            .pair
            .count("turns t JOIN meta m ON m.key='stopping_turn:'||t.id WHERE t.turn_number=2"),
        1
    );
    check_original_reminder(&plan, &child);
    (plan, child, steer)
}

#[test]
fn ownership_a_late_steer_on_a_stopping_turn_cannot_release_an_earlier_reminder() {
    for ended in [true, false] {
        let (mut plan, child, steer) = cancelled_during_steer();
        if ended {
            plan.working.stops(&child, 2);
        }
        acknowledge_steer(&mut plan, steer);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
        check_original_reminder(&plan, &child);
        if !ended {
            plan.working.stops(&child, 2);
        }
        plan.rest();
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.working.turn_state(&child, 2), "stopped");
        check_original_reminder(&plan, &child);
    }
}

#[test]
fn ownership_a_declined_steer_after_agent_cancellation_still_queues_the_message() {
    let (mut plan, child, steer) = cancelled_during_steer();
    plan.working.pair.harness.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("Too late.".into()),
    });
    plan.until("the message waits behind the cancelled turn", |p| {
        p.working.pair.count("queued WHERE state='queued'") == 1
    });
    assert_eq!(
        plan.working
            .text("SELECT text FROM queued WHERE thread_id=?1 AND state='queued'", &child),
        "Check the next chapter."
    );
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
}

fn send_personal_steer(plan: &mut Plan, thread: &str) -> u64 {
    let follow = json!({"op":"send","thread":thread,"text":"Check the next chapter."});
    let sent = person(&mut plan.working.pair, &follow);
    assert_eq!(sent["reply"], "queued", "{sent}");
    let calls = plan.working.pair.harness.calls();
    calls
        .iter()
        .find_map(|call| match call {
            RecordedCall::Steer { thread_id, steer, .. } if thread_id == thread => Some(*steer),
            _ => None,
        })
        .unwrap()
}

fn accept_personal_steer(plan: &mut Plan, thread: &str) {
    let steer = send_personal_steer(plan, thread);
    acknowledge_steer(plan, steer);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 1);
}

fn acknowledge_steer(plan: &mut Plan, steer: u64) {
    plan.working
        .pair
        .harness
        .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    plan.until("the harness accepts the message", |p| {
        p.working.pair.count("steers") == 1
    });
}

fn check_released_reminder(mut plan: Plan, thread: &str, turn: u64) -> Plan {
    plan.rest();
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE held IS NULL AND reminder_task IS NULL"),
        1
    );
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    let mut plan = waiting::again(waiting::again(plan));
    plan.rest();
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    plan.working
        .pair
        .db
        .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [thread])
        .unwrap();
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, thread);
    open_on(&mut plan.working, thread, thread, FULL, MODEL);
    assert!(plan.working.prompt_in(thread, turn).is_some());
    assert_eq!(
        plan.working.pair.count(&format!(
            "task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number={turn}"
        )),
        0
    );
    plan
}

#[test]
fn ownership_a_personal_turn_before_a_nested_report_releases_the_cancelled_reminder() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    set_reminder(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    carry_report(&mut plan, &middle, &child);
    plan.working.finishes(&middle, 3);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(plan.working.turn_state(&middle, 2), "done");
    let parent = plan.working.parent.clone();
    plan.working.cancels_the("group", &parent, &middle);
    let sibling = plan.child(1).unwrap();
    plan.working.stops(&sibling, 1);
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    plan.working
        .pair
        .db
        .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&middle])
        .unwrap();
    assert!(plan.working.prompt_in(&middle, 4).is_some());
    assert_eq!(
        plan.working
            .pair
            .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=4"),
        0
    );
    let given = plan.working.passes_on(&middle, "more", &assign("fake"));
    assert_eq!(given["ok"], true, "{given}");
}

#[test]
fn ownership_a_personal_turn_lost_before_cancellation_releases_the_reminder() {
    for state in ["interrupted", "failed"] {
        let (mut plan, middle, child) = nested_group();
        set_reminder(&mut plan, &middle);
        plan.working.finishes(&middle, 1);
        plan.working.follows_up(&middle, 2);
        if state == "interrupted" {
            plan.working.pair.harness.mark_exited(&middle);
        } else {
            plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: middle.clone(),
                turn: 2,
                outcome: TurnOutcome::Failed("Offline".into()),
            });
        }
        plan.until("the personal turn ends", |p| p.working.turn_state(&middle, 2) == state);
        let parent = plan.working.parent.clone();
        plan.working.cancels(&parent, &middle);
        plan.working.stops(&child, 1);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "stopped");
        assert_eq!(plan.working.turn_state(&middle, 2), state);
        assert_eq!(
            plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"),
            0,
            "{state}"
        );
    }
}

#[test]
fn ownership_a_personal_turn_still_stopping_at_restart_cannot_release_the_reminder() {
    let (mut plan, middle, _) = nested_group();
    set_reminder(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, &middle);
    let stop = json!({"op":"stop","thread":middle,"turn":2});
    assert_eq!(person(&mut plan.working.pair, &stop)["reply"], "ok");
    assert_eq!(
        plan.working
            .pair
            .count("turns t JOIN meta m ON m.key='stopping_turn:'||t.id WHERE t.turn_number=2"),
        1
    );
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.turn_state(&middle, 2), "stopped");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
}

fn wake_after_report(plan: &Plan, thread: &str) {
    assert_eq!(
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [thread])
            .unwrap(),
        1
    );
}

fn delegate_after_report() -> (Plan, String, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let parent = plan.working.parent.clone();
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    set_reminder(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    plan.working.finishes(&parent, 1);
    assert!(plan.working.prompt_in(&parent, 2).is_some());
    plan.working.finishes(&parent, 2);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 1);
    wake_after_report(&plan, &middle);
    assert!(plan.working.prompt_in(&middle, 2).is_some());
    assert_eq!(plan.working.pair.count("task_input_turns"), 1);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("opencode"));
    assert_eq!(control(&mut plan, "stop-group")["code"], "refused");
    assert!(!plan.working.told_to_stop(&child));
    (plan, middle, child)
}

fn refuse_middle(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["opencode"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
}

#[test]
fn ownership_a_reminder_that_delegates_after_its_report_passes_on_its_assignment() {
    for (revoke, promote) in [(true, false), (false, false), (true, true)] {
        let (mut plan, middle, child) = delegate_after_report();
        set_reminder(&mut plan, &child);
        plan.working.finishes(&child, 1);
        if promote {
            let command = json!({"op":"promote","thread":middle,"task":plan.ids[0]});
            let reply = by_person(&mut plan.working.pair, &command);
            assert_eq!(reply["reply"], "ok", "{reply}");
        }
        if revoke {
            refuse_middle(&mut plan);
        }
        wake_after_report(&plan, &child);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke || promote);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke || promote));
        assert_eq!(
            plan.working
                .text("SELECT within_task FROM task_groups WHERE parent_thread=?1", &middle),
            plan.ids[0]
        );
        assert_eq!(plan.row(0)["state"], "done");
    }
}

#[test]
fn ownership_a_reminder_that_delegates_after_its_report_checks_access_on_return() {
    for revoke in [true, false] {
        let (mut plan, middle, child) = delegate_after_report();
        plan.working.finishes(&middle, 2);
        if revoke {
            refuse_middle(&mut plan);
        }
        plan.working.finishes(&child, 1);
        assert_eq!(plan.working.prompt_in(&middle, 3).is_some(), !revoke);
        assert_eq!(plan.working.text(
            "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=3", &middle
        ), plan.ids[0]);
        assert_eq!(plan.row(0)["state"], "done");
        assert_eq!(plan.working.pair.count("task_groups WHERE delivery='delivered'"), 2);
    }
}

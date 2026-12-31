use super::*;

#[test]
fn ownership_a_late_steer_releases_the_reminder_if_the_turn_finishes_or_fails() {
    for (outcome, state) in [
        (TurnOutcome::Done, "done"),
        (TurnOutcome::Failed("Offline".into()), "failed"),
    ] {
        let (mut plan, child, steer) = cancelled_during_steer();
        acknowledge_steer(&mut plan, steer);
        check_original_reminder(&plan, &child);
        plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 2,
            outcome,
        });
        plan.until("the cancelled turn ends", |p| p.working.turn_state(&child, 2) == state);
        let mut plan = check_released_reminder(plan, &child, 3);
        let given = plan.working.passes_on(&child, "more", &assign("fake"));
        assert_eq!(given["ok"], true, "{given}");
    }
}

#[test]
fn ownership_a_steer_on_the_cancelled_assignment_counts_in_either_order_if_it_finishes() {
    for accepted_first in [true, false] {
        let (mut plan, child) = reminder_with_sibling();
        let steer = send_personal_steer(&mut plan, &child);
        let parent = plan.working.parent.clone();
        if accepted_first {
            acknowledge_steer(&mut plan, steer);
        }
        plan.working.cancels_the("group", &parent, &child);
        if !accepted_first {
            acknowledge_steer(&mut plan, steer);
        }
        let sibling = plan.child(1).unwrap();
        plan.working.stops(&sibling, 1);
        check_original_reminder(&plan, &child);
        plan.working.finishes(&child, 1);
        check_released_reminder(plan, &child, 2);
    }
}

#[test]
fn ownership_a_late_steer_cannot_release_the_reminder_when_a_pending_stop_is_recovered() {
    let (mut plan, child, steer) = cancelled_during_steer();
    acknowledge_steer(&mut plan, steer);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
    check_original_reminder(&plan, &child);
}

#[test]
fn ownership_a_late_steer_releases_inputs_only_when_the_turn_ending_is_saved() {
    for accepted_first in [true, false] {
        let (mut plan, child, steer) = cancelled_during_steer();
        if accepted_first {
            acknowledge_steer(&mut plan, steer);
        }
        let blocked = if accepted_first {
            "BEFORE DELETE ON meta WHEN OLD.key GLOB 'wait_source:*'"
        } else {
            "BEFORE UPDATE OF state ON turns WHEN NEW.turn_number=2 AND NEW.state='done'"
        };
        plan.working
            .pair
            .db
            .execute_batch(&format!(
                "CREATE TRIGGER hold_write {blocked} BEGIN SELECT RAISE(ABORT,'full'); END;"
            ))
            .unwrap();
        plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 2,
            outcome: TurnOutcome::Done,
        });
        plan.rest();
        if !accepted_first {
            acknowledge_steer(&mut plan, steer);
        }
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
        check_original_reminder(&plan, &child);
        plan.working.pair.db.execute_batch("DROP TRIGGER hold_write").unwrap();
        plan.until("the turn ending is saved", |p| {
            p.working.turn_state(&child, 2) == "done"
        });
        check_released_reminder(plan, &child, 3);
    }
}

fn cancelled_with_held_reminder() -> (Plan, String) {
    let (mut plan, child) = reminder_with_sibling();
    let parent = plan.working.parent.clone();
    plan.working.finishes(&child, 1);
    plan.rest();
    change(&mut plan, "stop-group");
    let later = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    let steer = send_personal_steer(&mut plan, &child);
    let cancelled = plan.working.calls_tool(&parent, "cancel_task", json!({"task":later}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    acknowledge_steer(&mut plan, steer);
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    (plan, child)
}

#[test]
fn ownership_a_late_steer_lifts_an_earlier_hold_only_if_the_message_survives() {
    for stopped in [true, false] {
        let (mut plan, child) = cancelled_with_held_reminder();
        if stopped {
            plan.working.stops(&child, 2);
            let mut plan = waiting::again(plan);
            plan.rest();
            assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
        } else {
            plan.working.finishes(&child, 2);
            check_released_reminder(plan, &child, 3);
        }
    }
}

#[test]
fn ownership_a_late_steer_retries_a_failed_reminder_release_after_restart() {
    let (mut plan, child) = cancelled_with_held_reminder();
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_lift BEFORE UPDATE OF held ON waits WHEN OLD.held='stop' AND NEW.held IS NULL
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    let plan = waiting::again(plan);
    plan.working.pair.db.execute_batch("DROP TRIGGER refuse_lift").unwrap();
    check_released_reminder(plan, &child, 3);
}

#[test]
fn ownership_a_later_personal_stop_supersedes_a_steer_waiting_for_the_turn_to_end() {
    let (mut plan, child) = cancelled_with_held_reminder();
    let stop = json!({"op":"stop","thread":child,"turn":2});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.working.finishes(&child, 2);
    assert_eq!(plan.working.turn_state(&child, 2), "done");
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
}

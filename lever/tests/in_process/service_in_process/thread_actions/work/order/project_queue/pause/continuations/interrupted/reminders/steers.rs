use super::*;

mod stop;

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
    for (accepted_first, blocked) in [
        (
            true,
            "BEFORE DELETE ON meta WHEN OLD.key GLOB 'wait_source:*' BEGIN SELECT RAISE(ABORT,'full'); END;",
        ),
        (
            true,
            "BEFORE UPDATE OF reminder_task ON waits WHEN NEW.reminder_task IS NULL BEGIN SELECT RAISE(IGNORE); END;",
        ),
        (
            false,
            "BEFORE UPDATE OF state ON turns WHEN NEW.turn_number=2 AND NEW.state='done' BEGIN SELECT RAISE(ABORT,'full'); END;",
        ),
    ] {
        let (mut plan, child, steer) = cancelled_during_steer();
        if accepted_first {
            acknowledge_steer(&mut plan, steer);
        }
        plan.working
            .pair
            .db
            .execute_batch(&format!("CREATE TRIGGER hold_write {blocked}"))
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
    let delay = plan.working.pair.service.poll_timeout_ms();
    assert!((1..=250).contains(&delay), "Retry in {delay} ms");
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

#[test]
fn ownership_a_later_group_stop_holds_the_reminder_whether_the_steer_is_immediate_or_deferred() {
    for (early, already_held) in [(true, false), (false, false), (false, true)] {
        let (mut plan, child) = reminder_with_sibling();
        let parent = plan.working.parent.clone();
        plan.working.finishes(&child, 1);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        let later = continue_in_new_group(&mut plan, &child, false);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        let steer = send_personal_steer(&mut plan, &child);
        if early {
            acknowledge_steer(&mut plan, steer);
        }
        let cancelled = plan.working.calls_tool(&parent, "cancel_task", json!({"task":later}));
        assert_eq!(cancelled["ok"], true, "{cancelled}");
        if already_held {
            assert_eq!(
                plan.working
                    .pair
                    .db
                    .execute(
                        "UPDATE waits SET held='stop',held_at=unixepoch() WHERE thread_id=?1",
                        [&child]
                    )
                    .unwrap(),
                1
            );
        }
        if !early {
            acknowledge_steer(&mut plan, steer);
        }
        if already_held {
            check_stopped_reminder(&plan, &child);
        } else {
            check_original_reminder(&plan, &child);
        }
        change(&mut plan, "stop-group");
        check_stopped_reminder(&plan, &child);
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        let sibling = plan.child(1).unwrap();
        plan.working.stops(&sibling, 1);
        plan.working.finishes(&child, 2);
        plan.rest();
        assert_eq!(plan.working.turn_state(&child, 2), "done");
        check_stopped_reminder(&plan, &child);
        let mut plan = waiting::again(plan);
        plan.rest();
        check_stopped_reminder(&plan, &child);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 1);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_*'"), 0);
        let follow = json!({"op":"send","thread":child,"text":"And chapter two?"});
        let sent = person(&mut plan.working.pair, &follow);
        assert_eq!(sent["reply"], "sent", "{sent}");
        assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
    }
}

fn check_stopped_reminder(plan: &Plan, child: &str) {
    assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
    assert_eq!(
        plan.working.text(
            "SELECT m.value FROM waits w JOIN meta m ON m.key='wait_source:'||w.id WHERE w.thread_id=?1 AND held='stop'",
            child
        ),
        plan.ids[0]
    );
}

#[test]
fn ownership_a_retried_steer_releases_only_the_earlier_hold_on_the_same_child() {
    let (mut plan, child) = reminder_with_sibling();
    let parent = plan.working.parent.clone();
    plan.working.finishes(&child, 1);
    plan.rest();
    let later = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    set_reminder(&mut plan, &child);
    let steer = send_personal_steer(&mut plan, &child);
    let cancelled = plan.working.calls_tool(&parent, "cancel_task", json!({"task":later}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert_eq!(
        plan.working
            .pair
            .db
            .execute(
                "UPDATE waits SET held='moved',held_at=unixepoch() WHERE id IN
            (SELECT w.id FROM waits w JOIN meta m ON m.key='wait_source:'||w.id WHERE m.value=?1)",
                [&later],
            )
            .unwrap(),
        1
    );
    acknowledge_steer(&mut plan, steer);
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_lift BEFORE UPDATE OF held ON waits WHEN OLD.held='moved' AND NEW.held IS NULL
         BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "done");
    assert_eq!(plan.working.pair.count("waits WHERE held='moved'"), 1);
    change(&mut plan, "stop-group");
    check_stopped_reminder(&plan, &child);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 2);
    let mut plan = waiting::again(plan);
    plan.working.pair.db.execute_batch("DROP TRIGGER refuse_lift").unwrap();
    plan.rest();
    check_stopped_reminder(&plan, &child);
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_*'"), 0);
}

#[test]
fn ownership_stopping_the_steered_group_keeps_a_previous_groups_hold() {
    let (mut plan, child) = cancelled_with_held_reminder();
    let group = plan.working.text(
        "SELECT group_id FROM tasks WHERE child_thread=?1 AND child_turn=2",
        &child,
    );
    let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":group});
    let reply = by_person(&mut plan.working.pair, &stop);
    assert_eq!(reply["reply"], "ok", "{reply}");
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "done");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
    check_no_reminder_turn(plan, &child, 3);
}

fn check_no_reminder_turn(mut plan: Plan, child: &str, turn: u64) {
    check_stopped_reminder(&plan, child);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_*'"), 0);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
    assert_eq!(
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [child])
            .unwrap(),
        1
    );
    plan.rest();
    let mut plan = waiting::again(plan);
    plan.rest();
    check_stopped_reminder(&plan, child);
    assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 0);
    assert_eq!(
        plan.working.text(
            "SELECT CAST(MAX(turn_number) AS TEXT) FROM turns WHERE thread_id=?1",
            child
        ),
        (turn - 1).to_string()
    );
}

fn cancel_steered_assignment(plan: &mut Plan, child: &str, early: bool) {
    let parent = plan.working.parent.clone();
    let steer = send_personal_steer(plan, child);
    if early {
        acknowledge_steer(plan, steer);
    }
    plan.working.cancels(&parent, child);
    if !early {
        acknowledge_steer(plan, steer);
    }
    assert_eq!(
        plan.working.pair.count("meta WHERE key GLOB 'deferred_steer:*'"),
        i64::from(!early)
    );
}

#[test]
fn ownership_a_person_stopping_the_steered_group_keeps_its_reminder_stopped() {
    for (early, outcome, state) in [
        (true, TurnOutcome::Done, "done"),
        (false, TurnOutcome::Done, "done"),
        (false, TurnOutcome::Failed("Offline".into()), "failed"),
    ] {
        let (mut plan, child) = reminder_with_sibling();
        cancel_steered_assignment(&mut plan, &child, early);
        change(&mut plan, "stop-group");
        check_stopped_reminder(&plan, &child);
        let sibling = plan.child(1).unwrap();
        plan.working.stops(&sibling, 1);
        plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 1,
            outcome,
        });
        plan.until("the steered turn ends", |p| p.working.turn_state(&child, 1) == state);
        plan.rest();
        assert_eq!(
            plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"),
            i64::from(early)
        );
        check_no_reminder_turn(plan, &child, 2);
    }
}

#[test]
fn ownership_an_agents_later_cancellation_holds_due_reminders_after_a_steer() {
    for (early, repeating) in [(true, false), (false, false), (false, true)] {
        let (mut plan, child) = if repeating {
            let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
            let child = plan.child(0).unwrap();
            plan.working.opens(&child, 1, MODEL);
            plan.open(1);
            let reply = plan.working.calls_tool(
                &child,
                "set_wait",
                json!({"on":"time","in_minutes":60,"every_minutes":30,"note":"Check the chapter."}),
            );
            assert_eq!(reply["ok"], true, "{reply}");
            (plan, child)
        } else {
            reminder_with_sibling()
        };
        cancel_steered_assignment(&mut plan, &child, early);
        reminder_due(&mut plan, &child);
        let parent = plan.working.parent.clone();
        plan.working.cancels_the("group", &parent, &child);
        check_stopped_reminder(&plan, &child);
        let sibling = plan.child(1).unwrap();
        plan.working.stops(&sibling, 1);
        plan.working.finishes(&child, 1);
        plan.rest();
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 1);
        check_no_reminder_turn(plan, &child, 2);
    }
}

#[test]
fn ownership_a_deferred_steer_retries_superseding_a_scheduled_retry() {
    for failure in ["IGNORE", "ABORT,'full'"] {
        let (mut plan, child, steer) = cancelled_during_steer();
        plan.working
            .pair
            .db
            .execute(
                "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at,retry_after_stop)
                 VALUES ('retry-wait',?1,'time','{\"kind\":\"time\",\"at\":9999999999}','Retry',0,9999999999,11,0)",
                [&child],
            )
            .unwrap();
        acknowledge_steer(&mut plan, steer);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_wait:*'"), 1);
        plan.working
            .pair
            .db
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_retry_end BEFORE DELETE ON waits WHEN OLD.id='retry-wait'
                 BEGIN SELECT RAISE({failure}); END;"
            ))
            .unwrap();
        plan.working.finishes(&child, 2);
        plan.rest();
        assert_eq!(plan.working.pair.count("waits WHERE id='retry-wait'"), 1);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_steer:*'"), 1);
        plan.working
            .pair
            .db
            .execute_batch("DROP TRIGGER refuse_retry_end")
            .unwrap();
        plan.rest();
        assert_eq!(plan.working.pair.count("waits WHERE id='retry-wait'"), 0);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_*'"), 0);
    }
}

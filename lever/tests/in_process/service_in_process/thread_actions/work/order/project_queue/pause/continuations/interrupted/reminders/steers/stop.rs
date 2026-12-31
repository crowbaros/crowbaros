use super::*;

fn steered_after_reassignment(suppressed: bool) -> (Plan, String) {
    let (mut plan, child) = reminder_with_sibling();
    let parent = plan.working.parent.clone();
    plan.working.finishes(&child, 1);
    plan.rest();
    if suppressed {
        plan.end_parent(1);
        plan.working.follows_up(&parent, 2);
        let stop = json!({"op":"stop","thread":parent,"turn":2});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        plan.working.stops(&parent, 2);
        plan.ends(1, "Ready.", TurnOutcome::Done);
        assert_eq!(plan.working.pair.count("tasks WHERE ended_at IS NULL"), 0);
        plan.working.follows_up(&parent, 3);
    }
    let later = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    let steer = send_personal_steer(&mut plan, &child);
    let cancelled = plan.working.calls_tool(&parent, "cancel_task", json!({"task":later}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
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
    acknowledge_steer(&mut plan, steer);
    check_stopped_reminder(&plan, &child);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_wait:*'"), 1);
    (plan, child)
}

#[test]
fn ownership_a_suppressed_group_can_stop_its_only_deferred_reminder() {
    let (mut plan, child) = steered_after_reassignment(true);
    assert_eq!(
        plan.working
            .pair
            .count("task_groups WHERE delivery='suppressed' AND report_only_stop AND NOT stopped"),
        1
    );
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_wait:*'"), 0);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_steer:*'"), 1);
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 1);
    check_no_reminder_turn(waiting::again(plan), &child, 3);
}

fn ignore_revocation(plan: &Plan, marker: &str) {
    plan.working
        .pair
        .db
        .execute_batch(&format!(
            "CREATE TRIGGER skip_revoke BEFORE DELETE ON meta WHEN OLD.key GLOB '{marker}:*'
         BEGIN SELECT RAISE(IGNORE); END;"
        ))
        .unwrap();
}

#[test]
fn ownership_a_group_stop_is_unsaved_while_a_selected_deferred_marker_remains() {
    for (current, marker) in [
        (false, "deferred_wait"),
        (true, "deferred_steer"),
        (true, "deferred_wait"),
    ] {
        let (mut plan, child) = if current {
            cancelled_with_held_reminder()
        } else {
            steered_after_reassignment(false)
        };
        let turn = if current { 2 } else { 1 };
        let group = plan.working.text(
            &format!("SELECT group_id FROM tasks WHERE child_thread=?1 AND child_turn={turn}"),
            &child,
        );
        let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":group});
        ignore_revocation(&plan, marker);
        let failed = by_person(&mut plan.working.pair, &stop);
        assert_eq!(failed["code"], "storage-error", "{marker} {failed}");
        assert_eq!(
            plan.working
                .text("SELECT CAST(stopped AS TEXT) FROM task_groups WHERE id=?1", &group),
            "0"
        );
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_wait:*'"), 1);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_steer:*'"), 1);
        check_stopped_reminder(&plan, &child);
        if current && marker == "deferred_wait" {
            plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: child.clone(),
                turn: 2,
                outcome: TurnOutcome::Done,
            });
            plan.rest();
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
            assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
            plan.working.pair.db.execute_batch("DROP TRIGGER skip_revoke").unwrap();
            plan.until("the turn settles after the Stop is saved", |p| {
                p.working.turn_state(&child, 2) == "done"
            });
        } else {
            plan.working.pair.db.execute_batch("DROP TRIGGER skip_revoke").unwrap();
            if !current {
                let sibling = plan.child(1).unwrap();
                plan.working.stops(&sibling, 1);
            }
            plan.working.finishes(&child, 2);
        }
        plan.rest();
        assert_eq!(
            plan.working
                .text("SELECT CAST(stopped AS TEXT) FROM task_groups WHERE id=?1", &group),
            "1"
        );
        assert_eq!(
            plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"),
            i64::from(!current)
        );
        check_no_reminder_turn(plan, &child, 3);
    }
}

#[test]
fn ownership_a_thread_stop_is_unsaved_while_the_deferred_steer_remains() {
    let (mut plan, child) = cancelled_with_held_reminder();
    ignore_revocation(&plan, "deferred_steer");
    let stop = json!({"op":"stop","thread":child,"turn":2});
    let reply = by_person(&mut plan.working.pair, &stop);
    assert_eq!(reply["code"], "storage-error", "{reply}");
    plan.working.pair.db.execute_batch("DROP TRIGGER skip_revoke").unwrap();
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 0);
    check_no_reminder_turn(plan, &child, 3);
}

fn fail_while_saving_stop(plan: &mut Plan, stop: &Value) {
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER refuse_stop BEFORE UPDATE OF delivery ON task_groups
             BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let failed = by_person(&mut plan.working.pair, stop);
    assert_eq!(failed["code"], "storage-error", "{failed}");
}

#[test]
fn ownership_an_unsaved_stop_keeps_a_finished_assignments_reminder_held() {
    for parent in [true, false] {
        let (mut plan, child) = steered_after_reassignment(false);
        let stop = if parent {
            json!({"op":"stop","thread":plan.working.parent,"turn":1})
        } else {
            json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]})
        };
        fail_while_saving_stop(&mut plan, &stop);
        plan.working.finishes(&child, 2);
        plan.rest();
        check_stopped_reminder(&plan, &child);
        plan.working.pair.db.execute_batch("DROP TRIGGER refuse_stop").unwrap();
        plan.rest();
        check_no_reminder_turn(plan, &child, 3);
    }
}

#[test]
fn ownership_an_unsaved_stop_leaves_another_groups_reminder_free_to_resume() {
    let (mut plan, child) = steered_after_reassignment(false);
    let parent = plan.working.parent.clone();
    let other = receipt(&plan.working.passes_on(&parent, "other", &assign("fake")));
    assert_ne!(other["group"], plan.row(0)["group"]);
    let stop = json!({"op":"stop-group","thread":parent,"group":other["group"]});
    fail_while_saving_stop(&mut plan, &stop);
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_*'"), 0);
    plan.working.pair.db.execute_batch("DROP TRIGGER refuse_stop").unwrap();
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
}

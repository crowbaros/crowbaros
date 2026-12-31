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
    if suppressed {
        let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
        assert!(!row.can_stop_group());
        plan.told.clear();
    }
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
    let before: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    assert!(before.can_stop_group());
    plan.rest();
    for index in 0..2 {
        let row = plan.row(index);
        assert_eq!(plan.told.iter().rfind(|t| t["id"] == row["id"]), Some(&row));
    }
    change(&mut plan, "stop-group");
    let after: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    assert!(!after.can_stop_group());
    assert!(after.supersedes(&before));
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_wait:*'"), 0);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_steer:*'"), 1);
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'personal_steer:*'"), 1);
    check_no_reminder_turn(waiting::again(plan), &child, 3);
}

#[test]
fn ownership_group_stop_clears_when_stopping_the_newer_turn_revokes_an_earlier_reminder() {
    enum Stop {
        TurnEnds,
        Child,
        NewGroup,
    }
    use Stop::*;

    for stop in [TurnEnds, Child, NewGroup] {
        let (mut plan, child) = steered_after_reassignment(true);
        plan.rest();
        assert_eq!(plan.row(0)["group_work_pending"], true);
        plan.told.clear();
        match stop {
            TurnEnds => {}
            Child => stops::request_and_collect_rows(&mut plan, &json!({"op":"stop","thread":child,"turn":2})),
            NewGroup => {
                let group = plan.working.text(
                    "SELECT group_id FROM tasks WHERE child_thread=?1 AND child_turn=2",
                    &child,
                );
                let request = json!({"op":"stop-group","thread":plan.working.parent,"group":group});
                stops::request_and_collect_rows(&mut plan, &request);
            }
        }
        plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 2,
            outcome: TurnOutcome::Stopped,
        });
        plan.rest();
        assert_eq!(plan.working.turn_state(&child, 2), "stopped");
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_wait:*'"), 0);
        stops::assert_group_stop_cleared(&mut plan);
    }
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

fn steered_after_nested_cancellation(queued_reply: bool) -> (Plan, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let parent = plan.working.parent.clone();
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.open(1);
    let given = plan.working.calls_tool(
        &middle,
        "delegate",
        json!({"key":"inner","assignments":[assign("fake"),assign("fake")]}),
    );
    let given = receipt(&given);
    let child = given["tasks"][0]["child"].as_str().unwrap().to_owned();
    let other = given["tasks"][1]["child"].as_str().unwrap().to_owned();
    plan.working.opens(&child, 1, MODEL);
    plan.working.opens(&other, 1, MODEL);
    if !queued_reply {
        set_reminder(&mut plan, &child);
    }
    plan.working.finishes(&child, 1);
    plan.rest();
    plan.working.cancels(&parent, &middle);
    plan.working.stops(&other, 1);
    plan.working.finishes(&middle, 1);
    plan.rest();
    plan.working.follows_up(&middle, 2);
    let next = with("fake", &json!({"continue_child":child}));
    let accepted = receipt(&plan.working.passes_on(&middle, "again", &next));
    let later = &accepted["tasks"][0]["task"];
    assert!(plan.working.prompt_in(&child, 2).is_some());
    let steer = send_personal_steer(&mut plan, &child);
    let cancelled = plan.working.calls_tool(&middle, "cancel_task", json!({"task":later}));
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    acknowledge_steer(&mut plan, steer);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'deferred_steer:*'"), 1);
    if queued_reply {
        let db = &plan.working.pair.db;
        db.execute(
            "INSERT INTO queued(id,thread_id,turn_number,text,return_from,state,created_at)
             VALUES ('reply',?1,2,'The person declined.',1,'queued',unixepoch())",
            [&child],
        )
        .unwrap();
        db.execute(
            "INSERT INTO meta(key,value) VALUES ('queued_assignment:reply',?1)",
            [given["tasks"][0]["task"].as_str().unwrap()],
        )
        .unwrap();
    } else {
        assert_eq!(plan.working.pair.count("waits WHERE held IS NULL"), 1);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
    }
    (plan, child)
}

#[test]
fn ownership_an_outer_stop_keeps_a_nested_reminder_with_its_cancelled_assignment() {
    stop_after_nested_cancellation(false);
}

#[test]
fn ownership_an_outer_stop_drops_a_nested_reply_after_its_assignment_ends() {
    stop_after_nested_cancellation(true);
}

fn stop_after_nested_cancellation(queued_reply: bool) {
    for (parent, fail) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut plan, child) = steered_after_nested_cancellation(queued_reply);
        let stop = if parent {
            json!({"op":"stop","thread":plan.working.parent,"turn":1})
        } else {
            json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]})
        };
        if fail {
            fail_while_saving_stop(&mut plan, &stop);
        } else {
            assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        }
        plan.working.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 2,
            outcome: TurnOutcome::Done,
        });
        plan.rest();
        if fail {
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            plan.working.pair.db.execute_batch("DROP TRIGGER refuse_stop").unwrap();
            plan.rest();
        }
        assert_eq!(plan.working.turn_state(&child, 2), "done");
        if queued_reply {
            assert_eq!(
                plan.working.pair.count("queued WHERE id='reply' AND state='dropped'"),
                1
            );
            assert_eq!(plan.working.pair.count("meta WHERE key='queued_assignment:reply'"), 0);
        } else {
            assert_eq!(
                plan.working
                    .pair
                    .db
                    .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&child])
                    .unwrap(),
                1
            );
        }
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
        if !queued_reply {
            assert_eq!(
                plan.working.pair.count("waits WHERE held='stop' AND pending IS NULL"),
                1
            );
            assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 1);
        }
    }
}

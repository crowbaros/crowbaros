use super::*;

#[test]
fn ownership_nested_stop_from_a_group_stays_pending_across_a_delivered_report() {
    stop_across_report(true);
}

#[test]
fn ownership_nested_stop_from_a_turn_stays_pending_across_a_delivered_report() {
    stop_across_report(false);
}

fn stop_across_report(group: bool) {
    let (mut plan, parent, middle) = nested_group();
    let (child, _) = plan.working.child_of(&middle, "review", &assign("fake"));
    let answer = park_desktop_ask(&mut plan, &child);
    let outer = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
    let inner = if group {
        json!({"op":"stop-group","thread":middle,"group":plan.working.row_of(&middle, &child)["group"]})
    } else {
        json!({"op":"stop","thread":middle,"turn":1})
    };
    plan.working.finishes(&parent, 1);
    plan.working.finishes(&child, 1);
    plan.working.follows_up(&child, 2);
    answer.send(Answer::No).unwrap();
    plan.until("the answer waits behind the personal turn", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
    refuse_queue_drop(&mut plan);
    let reply = by_person(&mut plan.working.pair, &inner);
    assert_eq!(reply["code"], "storage-error", "{inner} {reply}");
    if group {
        plan.working.finishes(&middle, 1);
    } else {
        plan.working.stops(&middle, 1);
    }
    assert!(plan.working.prompt_in(&parent, 2).is_some());
    plan.working.finishes(&parent, 2);
    plan.rest();
    assert_eq!(
        plan.working
            .text("SELECT delivery FROM task_groups WHERE parent_thread=?1", &parent),
        "delivered"
    );
    assert_eq!(plan.working.pair.count("tasks WHERE ended_at IS NOT NULL"), 3);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'stopping_queued:*'"), 1);
    let reply = by_person(&mut plan.working.pair, &outer);
    assert_eq!(reply["code"], "storage-error", "{outer} {reply}");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.pair.db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 1);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert_eq!(by_person(&mut plan.working.pair, &outer)["reply"], "ok");
}

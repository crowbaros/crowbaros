use super::*;

#[test]
fn ownership_nested_stop_covers_a_settled_continuation() {
    let (mut plan, middle, child, stop) = nested_answer(true);
    let turn = json!({"op":"stop","thread":middle,"turn":2});
    refuse_queue_drop(&mut plan);
    assert_eq!(by_person(&mut plan.working.pair, &stop)["code"], "storage-error");
    plan.working.finishes(&middle, 2);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    let reply = by_person(&mut plan.working.pair, &turn);
    assert_eq!(reply["code"], "storage-error", "{reply}");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.follows_up(&middle, 3);
    let personal = json!({"op":"stop","thread":middle,"turn":3});
    assert_eq!(by_person(&mut plan.working.pair, &personal)["reply"], "ok");
    plan.working.stops(&middle, 3);
    assert_eq!(by_person(&mut plan.working.pair, &turn)["code"], "storage-error");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    plan.working.pair.db.execute_batch("DROP TRIGGER refuse_drop").unwrap();
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 1);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert_eq!(by_person(&mut plan.working.pair, &turn)["reply"], "ok");
}

#[test]
fn ownership_nested_stop_covers_an_interrupted_continuation() {
    let (plan, middle, child, stop) = nested_answer(true);
    let mut plan = waiting::again(plan);
    assert_eq!(plan.row(0)["state"], "interrupted");
    let turn = json!({"op":"stop","thread":middle,"turn":2});
    failed_queue_drop(&mut plan, &child, &["dropped"], &stop, &[&turn]);
}

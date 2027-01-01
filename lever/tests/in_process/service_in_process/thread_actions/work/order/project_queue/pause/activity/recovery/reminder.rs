use super::*;

fn crash(mut plan: Plan) -> Plan {
    let pair = &mut plan.working.pair;
    let store = Store::open(std::path::Path::new(pair.db.path().unwrap()), unix_now()).unwrap();
    pair.harness = FakeHarnessHandle::new(full_capabilities());
    pair.service = serve_fleet(
        HarnessKind::OpenCode,
        store,
        &pair.harness,
        pair.fulcrum.sock.clone(),
        &pair._dir.0,
        &mut pair.log,
    );
    plan
}

#[test]
fn restart_during_the_folder_check_rechecks_the_same_turn() {
    let (mut plan, _, child) = nested_group();
    let _held = hold_nested_reminder(&mut plan, &child);
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    let mut plan = crash(plan);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    assert!(plan.working.prompt_in(&child, 2).unwrap().contains("Check the chapter."));
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 1);
}

#[test]
fn restart_after_a_failed_receipt_shows_uncertainty_without_replaying() {
    let (mut plan, _, child) = nested_group();
    let release = hold_nested_reminder(&mut plan, &child);
    let pair = &mut plan.working.pair;
    pair.db.execute_batch(
        "CREATE TRIGGER fail_receipt BEFORE UPDATE OF prompted ON turns
         WHEN NEW.origin='wait' AND NEW.prompted BEGIN SELECT RAISE(ABORT,'receipt'); END;",
    ).unwrap();
    release(&mut pair.service);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 1);
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait' AND prompted"), 0);
    let mut plan = crash(plan);
    plan.rest();
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    let reason = plan.working.text("SELECT coalesce(error,'') FROM turns WHERE thread_id=?1 AND turn_number=2", &child);
    assert!(reason.contains("couldn’t confirm"), "{reason}");
}

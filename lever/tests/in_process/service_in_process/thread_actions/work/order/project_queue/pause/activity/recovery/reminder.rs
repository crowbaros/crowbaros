use super::*;

const NOTE: &str = "Check the chapter.";
const UNCERTAIN: &str = "Lever couldn’t confirm whether this reminder was sent. It won’t be sent again automatically.";

fn crash(plan: Plan) -> Plan {
    reopen(plan, HarnessKind::OpenCode, |_| {})
}

fn reopen(plan: Plan, kind: HarnessKind, before_restore: impl FnOnce(&rusqlite::Connection)) -> Plan {
    restart(plan, kind, |_| {}, before_restore)
}

fn restart(
    mut plan: Plan,
    kind: HarnessKind,
    before_open: impl FnOnce(&rusqlite::Connection),
    before_restore: impl FnOnce(&rusqlite::Connection),
) -> Plan {
    let mut pair = plan.working.pair;
    drop(pair.service);
    before_open(&pair.db);
    let store = Store::open(std::path::Path::new(pair.db.path().unwrap()), unix_now()).unwrap();
    before_restore(&pair.db);
    pair.harness = FakeHarnessHandle::new(full_capabilities());
    pair.service = serve_fleet(
        kind,
        store,
        &pair.harness,
        pair.fulcrum.sock.clone(),
        &pair._dir.0,
        &mut pair.log,
    );
    plan.working.pair = pair;
    plan
}

fn recipients(plan: &Plan) -> Vec<(String, u64)> {
    plan.working
        .pair
        .harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt {
                thread_id, turn, text, ..
            } if text.contains(NOTE) => Some((thread_id, turn)),
            _ => None,
        })
        .collect()
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Delivery {
    Unsent,
    Uncertain,
    Recorded,
}
use Delivery::{Recorded, Uncertain, Unsent};

fn evidence(plan: &Plan, child: &str, delivery: Delivery) {
    let pair = &plan.working.pair;
    assert_eq!(pair.count("waits"), 0);
    assert_eq!(pair.count("turns WHERE origin='wait'"), 1);
    let saved = pair
        .db
        .query_row(
            "SELECT a.attempted,t.prompted FROM turns t JOIN reminder_attempts a ON a.turn=t.id
             WHERE t.thread_id=?1 AND t.turn_number=2 AND a.assigned=1 AND t.origin='wait'
               AND (EXISTS (SELECT 1 FROM task_input_turns i WHERE i.turn=t.id AND i.task=a.task)
                 OR EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.thread_id
                            AND p.task_id=a.task AND p.child_turn=a.assigned))
               AND t.message LIKE '%' || a.wait_id || '%'",
            [child],
            |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
        )
        .unwrap();
    assert_eq!(saved, (delivery != Unsent, delivery == Recorded));
}

fn survives(mut plan: Plan, child: &str, state: &str, delivery: Delivery) {
    for _ in 0..2 {
        plan = crash(plan);
        plan.wake();
        assert!(recipients(&plan).is_empty());
        evidence(&plan, child, delivery);
        assert_eq!(plan.working.turn_state(child, 2), state);
        let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
        let turn = &history["turns"][1];
        assert_eq!(turn["state"], state, "{history}");
        assert_eq!(
            turn["notes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|note| note["text"] == UNCERTAIN)
                .count(),
            usize::from(delivery == Uncertain)
        );
    }
}

fn sent(plan: &mut Plan, child: &str) {
    assert!(plan.working.prompt_in(child, 2).unwrap().contains(NOTE));
    assert_eq!(recipients(plan), [(child.to_owned(), 2)]);
    evidence(plan, child, Recorded);
}

fn drive(plan: &mut Plan, what: &str, mut done: impl FnMut(&mut Plan) -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !done(plan) {
        assert!(Instant::now() < deadline, "{what}: {}", plan.states());
        plan.wake();
        std::thread::yield_now();
    }
}

fn hold(plan: &mut Plan, child: &str) -> impl FnMut(&mut Plan) + use<> {
    let mut response = None;
    drive(plan, "the reminder reaches the prompt folder check", |plan| {
        response = plan.working.pair.service.hold_reminder_check_for_test(child);
        response.is_some()
    });
    let mut response = response.unwrap();
    move |plan| {
        let pair = &mut plan.working.pair;
        response(&mut pair.service, &mut pair.log);
    }
}

fn due(plan: &mut Plan, child: &str) {
    set_reminder(plan, child);
    plan.working.finishes(child, 1);
    let pair = &mut plan.working.pair;
    let at: i64 = pair
        .db
        .query_row("SELECT next_at FROM waits WHERE thread_id=?1", [child], |row| {
            row.get(0)
        })
        .unwrap();
    pair.service.check_wait_clock_for_test(at - 1, &mut pair.log);
    assert_eq!(pair.count("waits WHERE pending IS NOT NULL"), 0);
    pair.service.check_wait_clock_for_test(at, &mut pair.log);
    assert_eq!(pair.count("waits WHERE pending IS NOT NULL"), 1);
}

fn checking() -> (Plan, String, impl FnMut(&mut Plan)) {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let check = hold(&mut plan, &child);
    (plan, child, check)
}

#[test]
fn advancing_the_parent_rechecks_the_same_assignment_and_sends_once() {
    for personal in [false, true] {
        let (mut plan, middle, child) = nested_group();
        due(&mut plan, &child);
        let mut first = hold(&mut plan, &child);
        plan.working.finishes(&middle, 1);
        assert!(plan.working.prompt_in(&middle, 2).unwrap().contains("Answer 1"));
        assert_eq!(plan.row(0)["child"]["turn"], 2);
        if personal {
            plan.working.finishes(&middle, 2);
            plan.working.follows_up(&middle, 3);
        }
        first(&mut plan);
        let mut next = hold(&mut plan, &child);
        first(&mut plan);
        assert!(recipients(&plan).is_empty());
        evidence(&plan, &child, Unsent);
        next(&mut plan);
        next(&mut plan);
        sent(&mut plan, &child);
        survives(plan, &child, "interrupted", Recorded);
    }
}

fn deferred_reminder(check: impl FnOnce(&mut Pair)) {
    let (mut plan, middle, child) = nested_group();
    due(&mut plan, &child);
    let mut first = hold(&mut plan, &child);
    plan.working.finishes(&middle, 1);
    assert!(plan.working.prompt_in(&middle, 2).unwrap().contains("Answer 1"));
    first(&mut plan);
    evidence(&plan, &child, Unsent);
    assert_eq!(plan.working.turn_state(&child, 2), "working");

    check(&mut plan.working.pair);
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    assert!(recipients(&plan).is_empty());
    evidence(&plan, &child, Unsent);
    assert_eq!(
        plan.working.turn_state(&child, 2),
        "working",
        "{}",
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child)
    );

    plan.working.pair.service.expire_reminder_retry_for_test(&child);
    let mut retry = hold(&mut plan, &child);
    first(&mut plan);
    assert!(recipients(&plan).is_empty());
    retry(&mut plan);
    retry(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn an_unreadable_folder_reservation_defers_the_same_reminder_for_a_fresh_check() {
    deferred_reminder(|pair| {
        pair.db
            .execute_batch("ALTER TABLE launch_requests RENAME COLUMN preparing_copy TO unavailable")
            .unwrap();
        pair.service.start_prompt_checks_for_test(&mut pair.log);
        pair.db
            .execute_batch("ALTER TABLE launch_requests RENAME COLUMN unavailable TO preparing_copy")
            .unwrap();
    });
}

#[test]
fn a_claimed_reminder_waits_for_a_free_folder_worker_and_sends_once() {
    deferred_reminder(|pair| {
        let set = json!({"op":"set-project-delegation","expected":[],
            "projects":[{"folder":pair.project,"allowed":[]}]});
        for peer in 10..18 {
            let check = pair.service.handle_request(peer, true, false, &set, &mut pair.log);
            assert!(check.reply.is_none(), "{:?}", check.reply);
            pair.service.on_peer_gone(peer);
        }
        pair.service.start_prompt_checks_for_test(&mut pair.log);
        pair.service.expire_project_checks_for_test();
    });
}

#[test]
fn a_check_from_before_pause_cannot_release_a_new_check_on_the_same_turn() {
    let (mut plan, child, mut old) = checking();
    change(&mut plan, "pause-group");
    old(&mut plan);
    assert!(recipients(&plan).is_empty());
    change(&mut plan, "resume-group");
    let mut new = hold(&mut plan, &child);
    old(&mut plan);
    assert!(recipients(&plan).is_empty());
    new(&mut plan);
    sent(&mut plan, &child);
}

fn promote_reminder(plan: &mut Plan, child: &str) {
    let task = plan.working.task_id(child);
    let reply = by_person(
        &mut plan.working.pair,
        &json!({"op":"promote","thread":child,"task":task}),
    );
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(recipients(plan).is_empty());
}

const MOVED_MODEL: &str = "opencode/sample-free";

fn select_harness(plan: &mut Plan, child: &str, instance: &str, model: &str) {
    let request = json!({"op":"set-model","thread":child,"instance":instance,"model":model});
    let reply = by_person(&mut plan.working.pair, &request);
    assert_eq!(reply["reply"], "model-set", "{reply}");
}

fn check_moved_reminder(mut plan: Plan, child: &str, turn: u64) {
    drive(&mut plan, "admission finishes on the selected harness", |p| {
        p.working.pair.count("turns WHERE origin='wait'") == 1
            || p.working.pair.count("waits WHERE held IS NOT NULL") != 0
    });
    assert_eq!(plan.working.pair.count("waits"), 0);
    assert!(recipients(&plan).is_empty());
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait' AND prompted"), 0);
    open_on(&mut plan.working, child, "moved", FULL, MOVED_MODEL);
    assert!(plan.working.prompt_in(child, turn).unwrap().contains(NOTE));
    assert_eq!(recipients(&plan), [(child.to_owned(), turn)]);
    if turn == 3 {
        assert_eq!(plan.working.pair.count("reminder_attempts WHERE attempted"), 1);
    }
    assert_eq!(
        plan.working
            .text("SELECT session_instance FROM threads WHERE id=?1", child),
        "opencode"
    );
    for _ in 0..2 {
        plan = crash(plan);
        plan.wake();
        assert_eq!(plan.working.pair.count("turns WHERE origin='wait' AND prompted"), 1);
        assert!(recipients(&plan).is_empty());
    }
}

fn switched_reminder(commit: bool) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    set_reminder(&mut plan, &child);
    plan.working.finishes(&child, 1);
    promote_reminder(&mut plan, &child);
    select_harness(&mut plan, &child, "opencode", MOVED_MODEL);
    if commit {
        let message = json!({"op":"send","thread":child,"text":"Carry on here.","mode":FULL});
        let reply = by_person(&mut plan.working.pair, &message);
        assert_eq!(reply["reply"], "sent", "{reply}");
        open_on(&mut plan.working, &child, "moved", FULL, MOVED_MODEL);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        plan.working.finishes(&child, 2);
    }
    make_due(&plan, &child);
    check_moved_reminder(crash(plan), &child, if commit { 3 } else { 2 });
}

#[test]
fn an_independent_reminder_survives_a_pending_harness_move() {
    switched_reminder(false);
}

#[test]
fn a_teammate_can_read_its_task_result_after_the_reminder_handoff() {
    let (mut plan, middle, child) = nested_group();
    set_reminder(&mut plan, &middle);
    plan.working.finishes(&child, 1);
    let (original, _) = plan.working.reads(&middle, &child);
    assert_eq!(original["state"], "done");
    plan.working.finishes(&middle, 1);
    promote_reminder(&mut plan, &middle);
    select_harness(&mut plan, &middle, "opencode", MOVED_MODEL);
    make_due(&plan, &middle);
    let mut plan = crash(plan);
    drive(&mut plan, "the reminder starts the handoff", |p| {
        p.working.pair.count("turns WHERE origin='wait'") == 1
    });
    open_on(&mut plan.working, &middle, "moved", FULL, MOVED_MODEL);
    assert!(plan.working.prompt_in(&middle, 2).unwrap().contains(NOTE));
    assert_eq!(recipients(&plan), [(middle.clone(), 2)]);
    let task = plan.working.task_id(&child);
    plan.working.turn_to(&middle);
    let pair = &mut plan.working.pair;
    let call = tool(pair, "moved", "task_result", json!({"task":task}));
    let pending = "SELECT needs_handoff FROM threads WHERE id=?1";
    assert!(pair.db.query_row(pending, [&middle], |r| r.get::<_, bool>(0)).unwrap());
    let before = result(&pair.response(&call));
    assert_eq!(before["state"], "done");
    pair.selected(HarnessEvent::TextChunk {
        thread_id: middle.clone(),
        text: "Checking.".into(),
    });
    assert!(!pair.db.query_row(pending, [&middle], |r| r.get::<_, bool>(0)).unwrap());
    assert_eq!(result(&pair.response(&call)), before);
}

#[test]
fn an_independent_reminder_survives_a_completed_harness_move() {
    switched_reminder(true);
}

#[test]
fn an_independent_reminder_survives_a_harness_move_during_admission() {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    promote_reminder(&mut plan, &child);
    let first = hold_admission(&mut plan, &child);
    select_harness(&mut plan, &child, "opencode", MOVED_MODEL);
    first(&mut plan.working.pair.service);
    plan.wake();
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
    check_moved_reminder(plan, &child, 2);
}

#[test]
fn making_the_recipient_independent_requires_a_fresh_check_on_the_same_turn() {
    for changed_mode in [false, true] {
        let (mut plan, child, mut old) = checking();
        promote_reminder(&mut plan, &child);
        old(&mut plan);
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        let mut fresh = hold(&mut plan, &child);
        old(&mut plan);
        assert!(recipients(&plan).is_empty());
        if changed_mode {
            let pair = &mut plan.working.pair;
            pair.harness.set_session_mode(&child, "ask-first");
            pair.service.on_harness_readable(&mut pair.log);
        }
        fresh(&mut plan);
        fresh(&mut plan);
        if changed_mode {
            assert!(recipients(&plan).is_empty());
            survives(plan, &child, "failed", Unsent);
        } else {
            sent(&mut plan, &child);
            survives(plan, &child, "interrupted", Recorded);
        }
    }
}

fn codex_reminder() -> (Plan, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("codex")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, "gpt");
    due(&mut plan, &child);
    (plan, child)
}

fn before_withdrawal(independent: bool, opening: bool, parked: bool) -> (Plan, String, impl FnMut(&mut Plan)) {
    let (mut plan, child) = codex_reminder();
    let mut check = hold(&mut plan, &child);
    if independent {
        promote_reminder(&mut plan, &child);
        check(&mut plan);
        check = hold(&mut plan, &child);
    }
    let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
    if opening {
        plan = crash(plan);
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        pair.harness.push_event(HarnessEvent::Initialized);
        pair.service.on_harness_readable_for(&key, &mut pair.log);
    }
    if parked {
        begin_scheduled_turn(&mut plan, &child);
    }
    let configured = plan.working.text("SELECT mode FROM threads WHERE id=?1", &child);
    assert_eq!(configured, "unrestricted");
    let pair = &mut plan.working.pair;
    pair.harness.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: child.clone(),
        session_id: (!opening).then(|| child.clone()),
        mode: crowbar_protocol::lever::CHOOSE_ACCESS.into(),
        configured,
    });
    (plan, child, check)
}

fn needs_fresh_choice(mut plan: Plan, child: &str, independent: bool) {
    for restart in 0..=2 {
        if restart > 0 {
            plan = crash(plan);
            plan.wake();
        }
        let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
        assert_eq!(history["mode"], "choose-access", "{independent}");
        assert!(recipients(&plan).is_empty());
        evidence(&plan, child, Unsent);
        let message = json!({"op":"send","thread":child,"text":"Carry on."});
        let reply = person(&mut plan.working.pair, &message);
        let expected = if independent { "invalid-mode" } else { "refused" };
        assert_eq!(reply["code"], expected, "{independent} {restart} {reply}");
    }
}

#[test]
fn withdrawing_access_blocks_the_reminder_and_requires_a_new_choice() {
    for independent in [false, true] {
        for opening in [false, true] {
            let (mut plan, child, mut check) = before_withdrawal(independent, opening, false);
            let pair = &mut plan.working.pair;
            let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
            if opening {
                pair.harness.push_event(HarnessEvent::SessionFailed {
                    thread_id: child.clone(),
                    turn: 2,
                    failure: "Codex could not confirm access.".into(),
                    no_models: false,
                });
            }
            pair.service.on_harness_readable_for(&key, &mut pair.log);
            if !opening {
                check(&mut plan);
                check(&mut plan);
            }
            let pair = &mut plan.working.pair;
            pair.harness.push_event(HarnessEvent::Exited);
            pair.service.on_harness_readable_for(&key, &mut pair.log);
            needs_fresh_choice(plan, &child, independent);
        }
    }
}

#[test]
fn a_failed_withdrawal_blocks_a_follow_up_until_the_journal_saves_it() {
    for (independent, opening, parked) in [(false, true, false), (true, false, false), (true, false, true)] {
        let (mut plan, child, mut check) = before_withdrawal(independent, opening, parked);
        fail_write(&plan, "UPDATE OF mode ON threads WHEN NEW.mode='choose-access'");
        let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
        let pair = &mut plan.working.pair;
        if opening {
            pair.harness.push_event(HarnessEvent::SessionFailed {
                thread_id: child.clone(),
                turn: 2,
                failure: "Codex could not confirm access.".into(),
                no_models: false,
            });
        }
        pair.harness.push_event(HarnessEvent::Exited);
        pair.service.on_harness_readable_for(&key, &mut pair.log);
        if !opening {
            check(&mut plan);
            check(&mut plan);
        }
        let message = json!({"op":"send","thread":child,"text":"Carry on."});
        let reply = person(&mut plan.working.pair, &message);
        assert_eq!(reply["code"], "storage-error", "{reply}");
        let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
        assert_eq!(history["mode"], "choose-access");
        assert!(recipients(&plan).is_empty());
        evidence(&plan, &child, Unsent);
        restore_writes(&plan);
        plan.wake();
        assert_eq!(
            plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
            "choose-access"
        );
        needs_fresh_choice(plan, &child, independent);
    }
}

#[test]
fn restart_keeps_a_withdrawal_before_the_session_failure_even_if_a_mode_write_was_skipped() {
    for (independent, opening, parked, table) in [
        (true, false, false, "threads"),
        (true, true, false, "threads"),
        (false, true, false, "turns"),
        (true, false, true, "turns"),
    ] {
        let (mut plan, child, _) = before_withdrawal(independent, opening, parked);
        skip_write(
            &plan,
            &format!("UPDATE OF mode ON {table} WHEN NEW.mode='choose-access'"),
        );
        let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
        let pair = &mut plan.working.pair;
        pair.service.on_harness_readable_for(&key, &mut pair.log);
        assert!(recipients(&plan).is_empty());
        restore_writes(&plan);
        plan = crash(plan);
        plan.wake();
        if plan.working.turn_state(&child, 2) == "working" {
            open_on(&mut plan.working, &child, &child, "unrestricted", "gpt");
            drive(&mut plan, "the original reminder ends", |p| {
                !recipients(p).is_empty() || p.working.turn_state(&child, 2) != "working"
            });
        }
        assert!(recipients(&plan).is_empty());
        assert_eq!(
            plan.working
                .text("SELECT mode FROM turns WHERE thread_id=?1 AND turn_number=2", &child),
            "choose-access"
        );
        needs_fresh_choice(plan, &child, independent);
    }
}

#[test]
fn a_withdrawn_turn_cannot_restart_on_the_threads_old_confirmation() {
    let (plan, child, _) = before_withdrawal(true, false, false);
    let mut plan = restart(
        plan,
        HarnessKind::OpenCode,
        |db| {
            assert_eq!(
                db.execute("UPDATE turns SET mode='choose-access' WHERE origin='wait'", [])
                    .unwrap(),
                1
            );
        },
        |_| {},
    );
    plan.wake();
    assert_ne!(plan.working.turn_state(&child, 2), "working");
    needs_fresh_choice(plan, &child, true);
}

#[test]
fn a_skipped_withdrawal_marker_still_requires_a_new_choice() {
    let (mut plan, child, _) = before_withdrawal(true, false, false);
    skip_write(
        &plan,
        "UPDATE OF withdrawal_turn ON reminder_attempts WHEN NEW.withdrawal_turn IS NOT NULL",
    );
    let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
    let pair = &mut plan.working.pair;
    pair.harness.push_event(HarnessEvent::Exited);
    pair.service.on_harness_readable_for(&key, &mut pair.log);
    assert_eq!(
        plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
        "choose-access"
    );
    restore_writes(&plan);
    needs_fresh_choice(plan, &child, true);
}

#[test]
fn a_pending_withdrawal_must_clear_before_a_fresh_choice_can_take_effect() {
    let (mut plan, child, _) = before_withdrawal(true, false, false);
    skip_write(
        &plan,
        "UPDATE OF withdrawal_turn ON reminder_attempts WHEN OLD.withdrawal_turn IS NOT NULL",
    );
    let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
    let pair = &mut plan.working.pair;
    pair.harness.push_event(HarnessEvent::Exited);
    pair.service.on_harness_readable_for(&key, &mut pair.log);
    let pending = "reminder_attempts WHERE withdrawal_turn IS NOT NULL";
    assert_eq!(plan.working.pair.count(pending), 1);
    let mut plan = retry_skipped_recovery(plan, HarnessKind::OpenCode);
    assert_eq!(plan.working.pair.count(pending), 0);
    let message = json!({"op":"send","thread":child,"text":"Carry on.","mode":"read-only"});
    let reply = person(&mut plan.working.pair, &message);
    assert_eq!(reply["reply"], "sent", "{reply}");
    assert!(recipients(&plan).is_empty());
    let plan = crash(plan);
    assert_eq!(
        plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
        "read-only"
    );
    evidence(&plan, &child, Unsent);
}

#[test]
fn switching_harnesses_cannot_restore_a_withdrawn_access_choice() {
    let (mut plan, child) = answered_reminder(true, "read-only");
    fail_write(
        &plan,
        "UPDATE OF mode ON threads WHEN NEW.mode='choose-access'
         AND OLD.harness_instance='codex' AND NEW.harness_instance='codex'",
    );
    let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, &child);
    pair.harness.push_event(HarnessEvent::Initialized);
    pair.service.on_harness_readable_for(&key, &mut pair.log);
    pair.harness.push_event(HarnessEvent::AccessChanged {
        source: None,
        thread_id: child.clone(),
        session_id: None,
        mode: crowbar_protocol::lever::CHOOSE_ACCESS.into(),
        configured: "read-only".into(),
    });
    pair.harness.push_event(HarnessEvent::SessionFailed {
        thread_id: child.clone(),
        turn: 2,
        failure: "Codex could not confirm access.".into(),
        no_models: false,
    });
    pair.harness.push_event(HarnessEvent::Exited);
    pair.service.on_harness_readable_for(&key, &mut pair.log);
    plan.wake();
    assert_eq!(plan.working.turn_state(&child, 2), "interrupted");
    let switch = json!({"op":"set-model","thread":child,"instance":"opencode","model":MOVED_MODEL});
    let reply = by_person(&mut plan.working.pair, &switch);
    assert_eq!(reply["code"], "storage-error", "{reply}");
    restore_writes(&plan);
    select_harness(&mut plan, &child, "opencode", MOVED_MODEL);
    select_harness(&mut plan, &child, "codex", "gpt");
    needs_fresh_choice(plan, &child, true);
}

#[test]
fn a_mode_change_waits_for_the_withdrawal_and_survives_the_next_restart() {
    for independent in [false, true] {
        for restart in [false, true] {
            for clearing in [false, true] {
                let (mut plan, child, _) = before_withdrawal(independent, false, false);
                if clearing {
                    skip_write(
                        &plan,
                        "UPDATE OF withdrawal_turn ON reminder_attempts WHEN NEW.withdrawal_turn IS NULL",
                    );
                } else {
                    fail_write(&plan, "UPDATE OF mode ON threads WHEN NEW.mode='choose-access'");
                }
                let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
                let pair = &mut plan.working.pair;
                pair.harness.push_event(HarnessEvent::Exited);
                pair.service.on_harness_readable_for(&key, &mut pair.log);
                plan.wake();
                let pending = "reminder_attempts WHERE withdrawal_turn IS NOT NULL";
                assert_eq!(plan.working.pair.count(pending), 1);
                let reply = plan.working.choose_mode(&child, "read-only");
                assert_eq!(reply["code"], "storage-error", "{reply}");
                let mode = "SELECT mode FROM threads WHERE id=?1";
                assert_ne!(plan.working.text(mode, &child), "read-only");
                restore_writes(&plan);
                if restart {
                    plan = crash(plan);
                }
                plan.wake();
                assert_eq!(plan.working.pair.count(pending), 0);
                assert_eq!(plan.working.text(mode, &child), "choose-access");
                let reply = plan.working.choose_mode(&child, "read-only");
                assert_eq!(reply["reply"], "mode-set", "{reply}");
                for _ in 0..2 {
                    plan = crash(plan);
                    plan.wake();
                    assert_eq!(plan.working.text(mode, &child), "read-only");
                    assert!(recipients(&plan).is_empty());
                    evidence(&plan, &child, Unsent);
                }
            }
        }
    }
}

#[test]
fn a_late_access_report_cannot_widen_the_promoted_reminder() {
    let (mut plan, child) = codex_reminder();
    let mut old = hold(&mut plan, &child);
    let mode = "SELECT mode FROM threads WHERE id=?1";
    let before = plan.working.text(mode, &child);
    plan.working.pair.harness.set_planning(&plan.working.parent, true);
    promote_reminder(&mut plan, &child);
    let limited = plan.working.text(mode, &child);
    assert_ne!(before, limited);
    let pair = &mut plan.working.pair;
    pair.selected(HarnessEvent::AccessChanged {
        source: None,
        thread_id: child.clone(),
        session_id: Some(child.clone()),
        mode: before.clone(),
        configured: before,
    });
    assert_eq!(plan.working.text(mode, &child), limited);
    let requested = plan.working.pair.harness.requested_access().unwrap();
    assert!(requested.ends_with(&limited), "{requested}");
    old(&mut plan);
    assert!(recipients(&plan).is_empty());
    drive(&mut plan, "the child requests its own access", |p| {
        p.working.pair.harness.calls().iter().any(|call| {
            matches!(
                call,
                RecordedCall::SetSessionMode { thread_id, mode, turn: Some(2), .. }
                    if thread_id == &child && mode == &limited
            )
        })
    });
    plan.working.pair.selected(HarnessEvent::ModeSet {
        thread_id: child.clone(),
        turn: Some(2),
    });
    let mut fresh = hold(&mut plan, &child);
    fresh(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn the_independent_recipient_needs_the_original_promotion_and_its_folder() {
    for unavailable in [
        None,
        Some(("promotions", "folder_id")),
        Some(("ignored_sessions", "reason")),
    ] {
        let (mut plan, child, _held) = checking();
        promote_reminder(&mut plan, &child);
        let mut fresh = hold(&mut plan, &child);
        let db = &plan.working.pair.db;
        if let Some((table, column)) = unavailable {
            db.execute_batch(&format!("ALTER TABLE {table} RENAME COLUMN {column} TO unavailable"))
                .unwrap();
        } else {
            assert_eq!(
                db.execute(
                    "UPDATE promotions SET task_id='another' WHERE child_thread=?1",
                    [&child]
                )
                .unwrap(),
                1
            );
        }
        fresh(&mut plan);
        fresh(&mut plan);
        assert!(recipients(&plan).is_empty());
        evidence(&plan, &child, Unsent);
        if let Some((table, column)) = unavailable {
            let pair = &mut plan.working.pair;
            pair.db
                .execute_batch(&format!("ALTER TABLE {table} RENAME COLUMN unavailable TO {column}"))
                .unwrap();
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            plan.working.pair.service.expire_reminder_retry_for_test(&child);
            let mut retry = hold(&mut plan, &child);
            retry(&mut plan);
            sent(&mut plan, &child);
        } else {
            survives(plan, &child, "failed", Unsent);
        }
    }
}

#[test]
fn the_independent_recipient_keeps_the_unsent_claim_on_either_side_of_restart() {
    for promote_first in [true, false] {
        let (mut plan, child, _held) = checking();
        if promote_first {
            promote_reminder(&mut plan, &child);
        }
        plan = crash(plan);
        if !promote_first {
            promote_reminder(&mut plan, &child);
        }
        plan.wake();
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        evidence(&plan, &child, Unsent);
        assert!(recipients(&plan).is_empty());
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        sent(&mut plan, &child);
        survives(plan, &child, "interrupted", Recorded);
    }
}

#[test]
fn a_replacement_or_revocation_refuses_the_original_turn() {
    for change in ["revoke", "revoke-at-restart", "rebind", "replace"] {
        let mut plan = Plan::new(FULL, "group", &[assign("opencode")]);
        let middle = plan.child(0).unwrap();
        plan.working.opens(&middle, 1, MODEL);
        let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
        due(&mut plan, &child);
        let mut finish = hold(&mut plan, &child);
        let original = plan.working.task_id(&child);
        let replacement = match change {
            "rebind" => {
                let pair = &plan.working.pair;
                assert_eq!(
                    pair.db
                        .execute(
                            "UPDATE tasks SET child_thread=?1 WHERE id=?2",
                            [&pair.target, &original]
                        )
                        .unwrap(),
                    1
                );
                None
            }
            "replace" => {
                let (other, _) = plan.working.child_of(&middle, "replacement", &assign("fake"));
                assert_eq!(
                    plan.working
                        .pair
                        .db
                        .execute("UPDATE tasks SET replaced_turn=1 WHERE id=?1", [&original])
                        .unwrap(),
                    1
                );
                Some(plan.working.task_id(&other))
            }
            _ => {
                if change == "revoke-at-restart" {
                    plan = crash(plan);
                }
                revoke_middle(&mut plan);
                None
            }
        };
        if change == "revoke-at-restart" {
            open_on(&mut plan.working, &child, &child, FULL, MODEL);
        } else {
            finish(&mut plan);
            finish(&mut plan);
        }
        assert!(plan.working.prompt_in(&child, 2).is_none(), "{change}");
        assert!(recipients(&plan).is_empty());
        let reason = plan
            .working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child);
        assert_eq!(
            reason, "The assignment or its access changed. Nothing was sent.",
            "{change}"
        );
        if let Some(replacement) = replacement {
            assert_eq!(
                plan.working.text(
                    "SELECT state FROM tasks WHERE id=?1 AND starts=1 AND replaced_turn IS NULL
                       AND NOT EXISTS (SELECT 1 FROM meta WHERE key='task_retry:'||?1)",
                    &replacement
                ),
                "working"
            );
        }
        survives(plan, &child, "failed", Unsent);
    }
}

#[test]
fn only_stop_for_the_current_run_blocks_the_reminder() {
    for turn in [1, 2] {
        let (mut plan, child, mut finish) = checking();
        let reply = by_person(&mut plan.working.pair, &json!({"op":"stop","thread":child,"turn":turn}));
        assert_eq!(reply["reply"], "ok", "{reply}");
        finish(&mut plan);
        finish(&mut plan);
        if turn == 1 {
            sent(&mut plan, &child);
        } else {
            assert!(recipients(&plan).is_empty());
            assert_eq!(plan.working.turn_state(&child, 2), "stopped");
            survives(plan, &child, "stopped", Unsent);
        }
    }
}

#[test]
fn restart_during_the_folder_check_rechecks_the_same_turn() {
    for graceful in [false, true] {
        let (mut plan, child, _held) = checking();
        assert!(recipients(&plan).is_empty());
        for _ in 0..2 {
            plan = if graceful { waiting::again(plan) } else { crash(plan) };
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            assert!(recipients(&plan).is_empty());
            evidence(&plan, &child, Unsent);
        }
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        sent(&mut plan, &child);
    }
}

#[test]
fn restart_after_intent_before_the_call_is_uncertain() {
    let (mut plan, child, mut check) = checking();
    plan.working.pair.service.interrupt_reminder_after_intent_for_test();
    check(&mut plan);
    evidence(&plan, &child, Uncertain);
    assert!(recipients(&plan).is_empty());
    survives(plan, &child, "interrupted", Uncertain);
}

fn fail_write(plan: &Plan, operation: &str) {
    plan.working
        .pair
        .db
        .execute_batch(&format!(
            "CREATE TRIGGER fail_reminder BEFORE {operation}
             BEGIN SELECT RAISE(ABORT,'reminder write fault'); END;"
        ))
        .unwrap();
}

fn restore_writes(plan: &Plan) {
    plan.working
        .pair
        .db
        .execute_batch("DROP TRIGGER fail_reminder")
        .unwrap();
}

fn hold_admission(plan: &mut Plan, child: &str) -> impl FnOnce(&mut Service) + use<> {
    let mut admission = None;
    drive(plan, "the pending wait reaches its admission check", |p| {
        admission = p.working.pair.service.hold_reminder_admission_for_test(child);
        admission.is_some()
    });
    admission.unwrap()
}

fn admission_across_pause(replaced: bool) {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let folder = plan.working.pair.project.clone();
    let original = folder.with_extension("original");
    if replaced {
        std::fs::rename(&folder, &original).unwrap();
        std::fs::create_dir(&folder).unwrap();
    }
    let old = hold_admission(&mut plan, &child);
    change(&mut plan, "pause-group");
    if replaced {
        std::fs::remove_dir(&folder).unwrap();
        std::fs::rename(&original, &folder).unwrap();
    }
    change(&mut plan, "resume-group");
    old(&mut plan.working.pair.service);
    plan.wake();
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0, "early claim");
    let held = plan.working.text("SELECT held FROM waits WHERE thread_id=?1", &child);
    assert!(held.is_empty(), "early hold: {held}");
    let fresh = hold_admission(&mut plan, &child);
    assert!(recipients(&plan).is_empty());
    fresh(&mut plan.working.pair.service);
    sent(&mut plan, &child);
}

#[test]
fn admission_before_pause_cannot_claim_a_reminder_after_resume() {
    admission_across_pause(false);
}

#[test]
fn admission_before_pause_cannot_hold_a_reminder_after_the_folder_is_restored() {
    admission_across_pause(true);
}

#[test]
fn an_admission_timeout_keeps_the_wait_pending_for_a_fresh_check() {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let old = hold_admission(&mut plan, &child);
    plan.working.pair.service.expire_project_checks_for_test();
    plan.wake();
    old(&mut plan.working.pair.service);
    plan.wake();
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE pending IS NOT NULL AND held IS NULL"),
        1
    );
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
    assert!(recipients(&plan).is_empty());
    plan = crash(plan);
    drive(&mut plan, "the pending wait starts a turn", |p| {
        p.working.pair.count("turns WHERE origin='wait'") == 1
    });
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    sent(&mut plan, &child);
}

#[test]
fn a_pending_group_stop_keeps_a_finished_members_reminder_unclaimed() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.open(1);
    due(&mut plan, &child);
    let admission = hold_admission(&mut plan, &child);
    assert_eq!(plan.row(0)["state"], "done");
    let pending = "SELECT id FROM waits WHERE thread_id=?1 AND pending IS NOT NULL AND held IS NULL";
    let wait = plan.working.text(pending, &child);

    fail_write(&plan, "UPDATE OF held ON waits WHEN NEW.held='stop'");
    let reply = control(&mut plan, "stop-group");
    assert_eq!(reply["code"], "storage-error", "{reply}");
    assert!(
        std::fs::read_to_string(plan.working.pair._dir.0.join("lever.log"))
            .unwrap()
            .contains("reminder write fault")
    );
    admission(&mut plan.working.pair.service);
    plan.wake();
    let unclaimed = |plan: &Plan, query: &str| {
        assert!(recipients(plan).is_empty());
        assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
        assert_eq!(plan.working.text(query, &child), wait);
    };
    unclaimed(&plan, pending);

    restore_writes(&plan);
    drive(&mut plan, "the group Stop commits", |p| {
        p.working.pair.count("task_groups WHERE stopped") == 1
    });
    let held = "SELECT id FROM waits WHERE thread_id=?1 AND pending IS NULL AND held='stop'";
    unclaimed(&plan, held);
    for _ in 0..2 {
        plan = crash(plan);
        plan.wake();
        unclaimed(&plan, held);
    }
}

#[test]
fn a_failed_claim_leaves_the_same_occurrence_pending() {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let admission = hold_admission(&mut plan, &child);
    let pending = "SELECT id FROM waits WHERE thread_id=?1 AND pending IS NOT NULL";
    let wait = plan.working.text(pending, &child);
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
    fail_write(&plan, "INSERT ON reminder_attempts");
    admission(&mut plan.working.pair.service);
    let log = plan.working.pair._dir.0.join("lever.log");
    drive(&mut plan, "the claim write fails", |_| {
        std::fs::read_to_string(&log).unwrap().contains("reminder write fault")
    });
    assert_eq!(plan.working.text(pending, &child), wait);
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
    assert!(recipients(&plan).is_empty());
    restore_writes(&plan);
    plan = crash(plan);
    drive(&mut plan, "the pending wait starts a turn", |p| {
        p.working.pair.count("turns WHERE origin='wait'") == 1
    });
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    sent(&mut plan, &child);
}

fn skip_write(plan: &Plan, operation: &str) {
    plan.working
        .pair
        .db
        .execute_batch(&format!(
            "CREATE TRIGGER fail_reminder BEFORE {operation} BEGIN SELECT RAISE(IGNORE); END;"
        ))
        .unwrap();
}

#[test]
fn a_skipped_intent_requires_a_fresh_check_for_the_same_turn() {
    let (mut plan, child, mut old) = checking();
    skip_write(&plan, "UPDATE OF attempted ON reminder_attempts WHEN NEW.attempted");
    old(&mut plan);
    evidence(&plan, &child, Unsent);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert!(recipients(&plan).is_empty());
    restore_writes(&plan);
    plan.working.pair.service.expire_reminder_retry_for_test(&child);
    let mut fresh = hold(&mut plan, &child);
    old(&mut plan);
    assert!(recipients(&plan).is_empty());
    fresh(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn a_skipped_refusal_keeps_the_occurrence_pending_until_the_hold_is_saved() {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let release = hold_admission(&mut plan, &child);
    let pair = &mut plan.working.pair;
    assert_eq!(
        pair.db
            .execute("DELETE FROM meta WHERE key GLOB 'wait_source:*'", [])
            .unwrap(),
        1
    );
    skip_write(&plan, "UPDATE OF held ON waits WHEN NEW.held='assignment-changed'");
    release(&mut plan.working.pair.service);
    plan.wake();
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE held IS NULL AND pending IS NOT NULL"),
        1
    );
    assert_ne!(plan.working.pair.service.poll_timeout_ms(), 0);
    restore_writes(&plan);
    plan.working.pair.service.retry_wait_for_test(&child);
    plan.wake();
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE held='assignment-changed' AND pending IS NULL"),
        1
    );
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
    assert!(recipients(&plan).is_empty());
}

fn pending_harness_move() -> (Plan, String) {
    let work =
        crate::service_in_process::thread_actions::work::asking::parent_in_folder(HarnessKind::OpenCode, FULL, false);
    let mut plan = Plan::on(work, "group", &[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    set_reminder(&mut plan, &child);
    plan.working.finishes(&child, 1);
    promote_reminder(&mut plan, &child);
    select_harness(&mut plan, &child, "opencode", MOVED_MODEL);
    (plan, child)
}

fn replace_promotion_folder(plan: &Plan) {
    let folder = plan.working.pair.project.clone();
    std::fs::rename(&folder, folder.with_extension("original")).unwrap();
    std::fs::create_dir(&folder).unwrap();
}

fn moved_without_original_folder(replace: bool) {
    let (mut plan, child) = pending_harness_move();
    if replace {
        replace_promotion_folder(&plan);
    } else {
        assert_eq!(
            plan.working
                .pair
                .db
                .execute(
                    "UPDATE promotions SET folder_id='different' WHERE child_thread=?1",
                    [&child]
                )
                .unwrap(),
            1
        );
    }
    make_due(&plan, &child);
    plan = crash(crash(plan));
    drive(&mut plan, "admission checks the promoted folder", |p| {
        p.working.pair.count("turns WHERE origin='wait'") != 0
            || p.working.pair.count("waits WHERE held IS NOT NULL") != 0
    });
    if plan.working.pair.count("turns WHERE origin='wait'") != 0 {
        open_on(&mut plan.working, &child, "moved", FULL, MOVED_MODEL);
        plan.working.prompt_in(&child, 2);
    }
    assert!(recipients(&plan).is_empty());
    assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
    assert_eq!(plan.working.pair.count("waits WHERE held='moved'"), 1);
}

fn changed_before_handoff(replace: bool) {
    let (plan, child) = pending_harness_move();
    make_due(&plan, &child);
    let mut plan = crash(plan);
    let release = hold_admission(&mut plan, &child);
    if replace {
        replace_promotion_folder(&plan);
    }
    release(&mut plan.working.pair.service);
    drive(&mut plan, "the pending move claims its turn", |p| {
        p.working.pair.count("turns WHERE origin='wait'") == 1
    });
    if !replace {
        assert_eq!(
            plan.working
                .pair
                .db
                .execute(
                    "UPDATE promotions SET task_id='another' WHERE child_thread=?1",
                    [&child]
                )
                .unwrap(),
            1
        );
    }
    open_on(&mut plan.working, &child, "moved", FULL, MOVED_MODEL);
    assert!(plan.working.prompt_in(&child, 2).is_none());
    assert!(recipients(&plan).is_empty());
    assert_eq!(plan.working.turn_state(&child, 2), "failed");
    for _ in 0..2 {
        plan = crash(plan);
        plan.wake();
        assert!(recipients(&plan).is_empty());
        assert_eq!(plan.working.turn_state(&child, 2), "failed");
        assert_eq!(plan.working.pair.count("turns WHERE origin='wait' AND prompted"), 0);
    }
}

#[test]
fn a_pending_harness_move_rechecks_the_folder_after_a_delayed_admission() {
    changed_before_handoff(true);
}

#[test]
fn a_pending_harness_move_keeps_the_original_task_until_dispatch() {
    changed_before_handoff(false);
}

#[test]
fn a_pending_harness_move_cannot_send_to_a_replacement_folder() {
    moved_without_original_folder(true);
}

#[test]
fn a_pending_harness_move_requires_the_saved_promotion_folder() {
    moved_without_original_folder(false);
}

#[test]
fn a_failed_intent_defers_the_call_until_a_fresh_check() {
    let (mut plan, child, mut check) = checking();
    fail_write(&plan, "UPDATE OF attempted ON reminder_attempts WHEN NEW.attempted");
    plan.working.pair.selected(HarnessEvent::ContextUsage {
        session_id: child.clone(),
        usage: Some(crowbar_lever::harness::ContextUsage {
            used: 800,
            window: 1000,
            compact_at: Some(1000),
        }),
    });
    assert!(plan.working.pair.service.context_usage_fresh_for_test(&child));
    let baseline = plan.working.pair.service.wait_baseline_before_event_for_test(&child);
    check(&mut plan);
    assert!(plan.working.pair.service.context_usage_fresh_for_test(&child));
    assert_eq!(
        plan.working.pair.service.wait_baseline_before_event_for_test(&child),
        baseline
    );
    assert!(
        std::fs::read_to_string(plan.working.pair._dir.0.join("lever.log"))
            .unwrap()
            .contains("reminder write fault")
    );
    evidence(&plan, &child, Unsent);
    assert!(recipients(&plan).is_empty());
    restore_writes(&plan);
    plan.working.pair.service.expire_reminder_retry_for_test(&child);
    let mut retry = hold(&mut plan, &child);
    check(&mut plan);
    assert!(recipients(&plan).is_empty());
    retry(&mut plan);
    sent(&mut plan, &child);
    assert!(!plan.working.pair.service.context_usage_fresh_for_test(&child));
    assert_ne!(
        plan.working.pair.service.wait_baseline_before_event_for_test(&child),
        baseline
    );
}

#[test]
fn restart_after_a_failed_receipt_shows_uncertainty_without_replaying() {
    for (stop, retry) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut plan, child, mut check) = checking();
        fail_write(
            &plan,
            "UPDATE OF prompted ON turns WHEN NEW.origin='wait' AND NEW.prompted",
        );
        check(&mut plan);
        check(&mut plan);
        assert_eq!(recipients(&plan), [(child.clone(), 2)]);
        evidence(&plan, &child, Uncertain);
        if stop {
            let stop = json!({"op":"stop","thread":child,"turn":2});
            assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
            plan.working.stops(&child, 2);
        }
        restore_writes(&plan);
        if retry {
            drive(&mut plan, "the receipt alone is saved", |p| {
                p.working.pair.count("turns WHERE origin='wait' AND prompted") == 1
            });
            assert_eq!(recipients(&plan), [(child.clone(), 2)]);
            evidence(&plan, &child, Recorded);
        }
        let state = if stop { "stopped" } else { "interrupted" };
        survives(plan, &child, state, if retry { Recorded } else { Uncertain });
    }
}

#[test]
fn a_failed_terminal_write_requires_a_durable_stop_before_acknowledgement() {
    for saved in [false, true] {
        let (mut plan, child, mut finish) = checking();
        fail_write(
            &plan,
            "UPDATE OF state ON turns WHEN NEW.origin='wait' AND NEW.state='stopped'",
        );
        if !saved {
            plan.working
                .pair
                .db
                .execute_batch(
                    "CREATE TRIGGER block_stop BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
                     BEGIN SELECT RAISE(ABORT,'stop write fault'); END;",
                )
                .unwrap();
        }
        let reply = by_person(&mut plan.working.pair, &json!({"op":"stop","thread":child,"turn":2}));
        if saved {
            assert_eq!(reply["reply"], "ok", "{reply}");
        } else {
            assert_eq!(reply["code"], "storage-error", "{reply}");
        }
        assert_eq!(
            plan.working.pair.count("meta WHERE key GLOB 'stopping_turn:*'"),
            i64::from(saved)
        );
        finish(&mut plan);
        assert!(recipients(&plan).is_empty());
        restore_writes(&plan);
        if !saved {
            plan.working.pair.db.execute_batch("DROP TRIGGER block_stop").unwrap();
            drive(&mut plan, "the pending Stop commits", |p| {
                p.working.turn_state(&child, 2) == "stopped"
            });
            assert!(recipients(&plan).is_empty());
        }
        survives(plan, &child, "stopped", Unsent);
    }
}

#[test]
fn missing_evidence_and_timeout_leave_distinct_reasons() {
    for timeout in [false, true] {
        let (mut plan, child, mut finish) = checking();
        let pair = &mut plan.working.pair;
        let reason = if timeout {
            pair.service.expire_project_checks_for_test();
            "in time"
        } else {
            let folder = pair._dir.0.join("other");
            std::fs::create_dir(&folder).unwrap();
            let rules = json!({"op":"set-project-delegation","expected":[],
                "projects":[{"folder":folder,"allowed":["fake"]}]});
            assert_eq!(by_person(pair, &rules)["reply"], "ok");
            std::fs::rename(&folder, pair._dir.0.join("away")).unwrap();
            finish(&mut plan);
            "couldn’t verify"
        };
        assert!(plan.working.prompt_in(&child, 2).is_none());
        finish(&mut plan);
        let error = plan
            .working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child);
        assert!(error.contains(reason), "{error}");
        assert!(recipients(&plan).is_empty());
        survives(plan, &child, "failed", Unsent);
    }
}

fn begin_scheduled_turn(plan: &mut Plan, child: &str) {
    let pair = &mut plan.working.pair;
    pair.harness.report_own_turns();
    pair.harness.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: child.to_owned(),
        message: String::new(),
        source: crowbar_lever::harness::OwnTurnSource::Scheduled,
    });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(plan.working.turn_state(child, 3), "working");
}

#[test]
fn a_harness_turn_during_a_reminder_check_requires_a_fresh_reply() {
    let (mut plan, child, mut first) = checking();
    begin_scheduled_turn(&mut plan, &child);
    first(&mut plan);
    assert!(recipients(&plan).is_empty());
    let pair = &mut plan.working.pair;
    pair.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: child.clone(),
        outcome: TurnOutcome::Done,
    });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(plan.working.turn_state(&child, 3), "done");
    let mut fresh = hold(&mut plan, &child);
    first(&mut plan);
    assert!(recipients(&plan).is_empty());
    fresh(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn losing_the_original_assignment_during_admission_holds_the_occurrence() {
    for change in ["missing", "missing-key", "rebound", "replaced"] {
        let (mut plan, _, child) = nested_group();
        due(&mut plan, &child);
        let release = hold_admission(&mut plan, &child);
        let original = plan.working.task_id(&child);
        let pair = &mut plan.working.pair;
        let changed = match change {
            "missing-key" => pair.db.execute(
                "UPDATE meta SET key='unrelated' WHERE key GLOB 'wait_source:*' AND value=?1",
                [&original],
            ),
            "missing" => pair.db.execute(
                "UPDATE meta SET value='gone' WHERE key GLOB 'wait_source:*' AND value=?1",
                [&original],
            ),
            "rebound" => pair.db.execute(
                "UPDATE tasks SET child_thread=?1 WHERE id=?2",
                [&pair.target, &original],
            ),
            _ => pair
                .db
                .execute("UPDATE tasks SET replaced_turn=1 WHERE id=?1", [&original]),
        };
        assert_eq!(changed.unwrap(), 1);
        release(&mut pair.service);
        for restart in 0..=2 {
            if restart > 0 {
                plan = crash(plan);
            }
            plan.wake();
            let waits = by_person(&mut plan.working.pair, &json!({"op":"waits","thread":child}));
            assert_eq!(waits["waits"][0]["held"], "assignment-changed", "{change}: {waits}");
            assert_eq!(plan.working.pair.count("waits WHERE pending IS NULL"), 1);
            assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
            assert!(recipients(&plan).is_empty());
        }
    }
}

fn lost_assignment_after_restart(failed_hold: bool) {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let release = hold_admission(&mut plan, &child);
    let pair = &mut plan.working.pair;
    assert_eq!(
        pair.db
            .execute("DELETE FROM meta WHERE key GLOB 'wait_source:*'", [])
            .unwrap(),
        1
    );
    if failed_hold {
        fail_write(&plan, "UPDATE OF held ON waits WHEN NEW.held='assignment-changed'");
        release(&mut plan.working.pair.service);
        let log = plan.working.pair._dir.0.join("lever.log");
        drive(&mut plan, "the refusal write fails", |_| {
            std::fs::read_to_string(&log).unwrap().contains("reminder write fault")
        });
        restore_writes(&plan);
    }
    assert_eq!(
        plan.working
            .pair
            .count("waits WHERE held IS NULL AND pending IS NOT NULL"),
        1
    );
    assert!(recipients(&plan).is_empty());
    for _ in 0..2 {
        plan = crash(plan);
        drive(&mut plan, "the original occurrence is held", |p| {
            p.working.pair.count("waits WHERE held IS NULL") == 0
        });
        assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
        assert!(recipients(&plan).is_empty());
        let waits = by_person(&mut plan.working.pair, &json!({"op":"waits","thread":child}));
        assert_eq!(waits["waits"][0]["held"], "assignment-changed", "{waits}");
    }
}

#[test]
fn a_missing_assignment_cannot_become_a_personal_wait_after_restart_during_admission() {
    lost_assignment_after_restart(false);
}

#[test]
fn a_missing_assignment_cannot_become_a_personal_wait_after_a_failed_hold_write() {
    lost_assignment_after_restart(true);
}

#[test]
fn replacing_an_ancestor_withdraws_authority_for_the_held_reminder() {
    for retry in [false, true] {
        let (mut plan, middle, child) = nested_group();
        due(&mut plan, &child);
        let mut reply = hold(&mut plan, &child);
        let task = plan.working.task_id(&middle);
        let db = &plan.working.pair.db;
        let changed = if retry {
            db.execute(
                "INSERT INTO meta(key,value) VALUES('task_retry:'||?1,'replacement')",
                [&task],
            )
        } else {
            db.execute("UPDATE tasks SET replaced_turn=1 WHERE id=?1", [&task])
        };
        assert_eq!(changed.unwrap(), 1);
        reply(&mut plan);
        reply(&mut plan);
        assert!(recipients(&plan).is_empty(), "retry={retry}");
        assert_eq!(plan.working.turn_state(&child, 2), "failed");
        survives(plan, &child, "failed", Unsent);
    }
}

#[test]
fn an_unconfirmed_session_preserves_the_reason_for_refusal() {
    let (mut plan, child, mut reply) = checking();
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&child, "ask-first");
    pair.service.on_harness_readable(&mut pair.log);
    reply(&mut plan);
    assert!(recipients(&plan).is_empty());
    evidence(&plan, &child, Unsent);
    assert_eq!(
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child),
        "The harness did not confirm the access and Model this work was given. Nothing was sent."
    );
}

#[test]
fn a_failed_note_check_before_intent_retries_only_after_fresh_checks() {
    let (mut plan, child, mut reply) = checking();
    let db = &plan.working.pair.db;
    let restore: String = db
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE name='goal_note_readers'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute_batch("DROP VIEW goal_note_readers").unwrap();
    reply(&mut plan);
    plan.working.pair.db.execute_batch(&restore).unwrap();
    assert!(recipients(&plan).is_empty());
    evidence(&plan, &child, Unsent);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    plan.working.pair.service.expire_reminder_retry_for_test(&child);
    let mut fresh = hold(&mut plan, &child);
    reply(&mut plan);
    assert!(recipients(&plan).is_empty());
    fresh(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn a_restored_reminder_explains_why_it_waits_for_the_harness() {
    let (mut plan, child, _held) = checking();
    let enabled = |plan: &mut Plan, enabled: bool| {
        let request = json!({"op":"update-instance","instance":{
            "id":"fake","name":"Fake","kind":"opencode","program":"fake-harness","enabled":enabled
        }});
        let reply = by_person(&mut plan.working.pair, &request);
        assert_ne!(reply["reply"], "error", "{reply}");
    };
    for _ in 0..2 {
        plan = crash(plan);
        enabled(&mut plan, false);
        plan.wake();
        assert!(recipients(&plan).is_empty());
        evidence(&plan, &child, Unsent);
        let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
        let notes = history["turns"][1]["notes"].as_array().unwrap();
        assert_eq!(
            notes
                .iter()
                .filter(|note| note["text"].as_str().is_some_and(|text| text.contains("switched off")))
                .count(),
            1,
            "{history}"
        );
    }
    enabled(&mut plan, true);
    plan = crash(plan);
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    sent(&mut plan, &child);
}

#[test]
fn a_pending_parent_cancellation_before_a_fresh_reminder_check() {
    let (mut plan, middle, child) = nested_group();
    let parent = plan.working.parent.clone();
    let group = plan.row(0)["group"].clone();
    due(&mut plan, &child);
    let mut first = hold(&mut plan, &child);
    plan.working.finishes(&middle, 1);
    assert!(plan.working.prompt_in(&middle, 2).unwrap().contains("Answer 1"));
    first(&mut plan);

    fail_write(&plan, "UPDATE OF stopped ON task_groups WHEN NEW.stopped");
    let reply = plan.working.calls_tool(&parent, "cancel_task", json!({"group":group}));
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    let pair = &mut plan.working.pair;
    assert_eq!(pair.count("task_groups WHERE stopped"), 0);
    pair.service.start_prompt_checks_for_test(&mut pair.log);
    assert!(recipients(&plan).is_empty());
    evidence(&plan, &child, Unsent);
    let pending = plan.working.turn_state(&child, 2);

    restore_writes(&plan);
    drive(&mut plan, "the group Stop commits and the reminder ends", |p| {
        p.working.pair.count("task_groups WHERE stopped") == 1 && p.working.turn_state(&child, 2) != "working"
    });
    assert!(recipients(&plan).is_empty());
    let saved = plan.working.turn_state(&child, 2);
    survives(plan, &child, &saved, Unsent);
    assert_eq!((pending.as_str(), saved.as_str()), ("working", "stopped"));
}

#[test]
fn a_reminder_retry_due_at_poll_time_wakes_only_an_unpaused_assignment() {
    let (mut plan, child, mut check) = checking();
    fail_write(&plan, "UPDATE OF attempted ON reminder_attempts WHEN NEW.attempted");
    check(&mut plan);
    restore_writes(&plan);
    change(&mut plan, "pause-group");
    plan.working.pair.service.expire_reminder_retry_for_test(&child);
    assert_eq!(plan.working.pair.service.next_authorized_prompt_for_test(), None);
    change(&mut plan, "resume-group");
    assert_eq!(
        plan.working.pair.service.next_authorized_prompt_for_test(),
        Some(Duration::ZERO)
    );
    let mut fresh = hold(&mut plan, &child);
    assert!(recipients(&plan).is_empty());
    fresh(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn a_session_read_failure_during_restart_rechecks_the_same_unsent_turn() {
    let (plan, child, _check) = checking();
    let mut plan = crash(plan);
    plan.wake();
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, &child);
    pair.db
        .execute_batch("ALTER TABLE ignored_sessions RENAME COLUMN reason TO unavailable")
        .unwrap();
    pair.harness.buffer_events(&child, [HarnessEvent::Initialized]);
    pair.service.on_harness_readable(&mut pair.log);
    pair.db
        .execute_batch("ALTER TABLE ignored_sessions RENAME COLUMN unavailable TO reason")
        .unwrap();
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert!(recipients(&plan).is_empty());
    evidence(&plan, &child, Unsent);
    let pair = &mut plan.working.pair;
    pair.service.start_again_after(Duration::from_secs(3), &mut pair.log);
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    sent(&mut plan, &child);
}

#[test]
fn the_former_task_folder_cannot_confirm_a_different_promotion_folder() {
    for restart in [false, true] {
        let (mut plan, child, _held) = checking();
        promote_reminder(&mut plan, &child);
        assert_eq!(
            plan.working
                .pair
                .db
                .execute(
                    "UPDATE promotions SET folder_id='different' WHERE child_thread=?1",
                    [&child]
                )
                .unwrap(),
            1
        );
        if restart {
            plan = crash(plan);
            open_on(&mut plan.working, &child, &child, FULL, MODEL);
        }
        let mut fresh = hold(&mut plan, &child);
        fresh(&mut plan);
        assert!(recipients(&plan).is_empty());
        assert_eq!(plan.working.turn_state(&child, 2), "failed");
        survives(plan, &child, "failed", Unsent);
    }
}

#[test]
fn a_transient_session_read_requires_a_new_folder_check_before_sending() {
    let (mut plan, child, mut first) = checking();
    plan.working
        .pair
        .db
        .execute_batch("ALTER TABLE ignored_sessions RENAME COLUMN reason TO unavailable")
        .unwrap();
    first(&mut plan);
    plan.working
        .pair
        .db
        .execute_batch("ALTER TABLE ignored_sessions RENAME COLUMN unavailable TO reason")
        .unwrap();
    assert!(recipients(&plan).is_empty());
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    evidence(&plan, &child, Unsent);
    plan.working.pair.service.expire_reminder_retry_for_test(&child);
    let mut fresh = hold(&mut plan, &child);
    first(&mut plan);
    assert!(recipients(&plan).is_empty());
    fresh(&mut plan);
    sent(&mut plan, &child);
}

#[test]
fn an_attached_recipient_needs_the_same_saved_and_live_session() {
    let (mut plan, child, mut check) = checking();
    let db = &plan.working.pair.db;
    assert_eq!(
        db.execute("UPDATE threads SET harness_session_id='another' WHERE id=?1", [&child])
            .unwrap(),
        1
    );
    check(&mut plan);
    assert!(recipients(&plan).is_empty());
    assert_eq!(plan.working.turn_state(&child, 2), "failed");
    survives(plan, &child, "failed", Unsent);
}

#[test]
fn making_a_teammate_independent_during_admission_keeps_the_claim_across_restarts() {
    for restart in [false, true] {
        let (mut plan, _, child) = nested_group();
        due(&mut plan, &child);
        let first = hold_admission(&mut plan, &child);
        promote_reminder(&mut plan, &child);
        if restart {
            plan = crash(plan);
        } else {
            first(&mut plan.working.pair.service);
            plan.wake();
        }
        assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
        let fresh = hold_admission(&mut plan, &child);
        fresh(&mut plan.working.pair.service);
        drive(&mut plan, "the independent reminder is claimed", |p| {
            p.working.pair.count("turns WHERE origin='wait'") == 1
        });
        assert!(recipients(&plan).is_empty());
        evidence(&plan, &child, Unsent);
        assert_eq!(
            plan.working
                .pair
                .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.origin='wait'"),
            0
        );
        if restart {
            plan = crash(plan);
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            open_on(&mut plan.working, &child, &child, FULL, MODEL);
        }
        sent(&mut plan, &child);
        survives(plan, &child, "interrupted", Recorded);
    }
}

#[test]
fn a_persons_message_cannot_reactivate_a_refused_reminder() {
    let (mut plan, _, child) = nested_group();
    due(&mut plan, &child);
    let release = hold_admission(&mut plan, &child);
    let pair = &mut plan.working.pair;
    let due: i64 = pair
        .db
        .query_row("SELECT next_at FROM waits WHERE thread_id=?1", [&child], |r| r.get(0))
        .unwrap();
    assert_eq!(
        pair.db
            .execute("DELETE FROM meta WHERE key GLOB 'wait_source:*'", [])
            .unwrap(),
        1
    );
    release(&mut pair.service);
    plan.wake();
    assert_eq!(plan.working.pair.count("waits WHERE held='assignment-changed'"), 1);
    plan.working.follows_up(&child, 2);
    plan.working.finishes(&child, 2);
    for restart in 0..=2 {
        if restart > 0 {
            plan = crash(plan);
        }
        let pair = &mut plan.working.pair;
        pair.service.check_wait_clock_for_test(due, &mut pair.log);
        plan.wake();
        assert_eq!(
            plan.working
                .pair
                .count("waits WHERE held='assignment-changed' AND pending IS NULL"),
            1
        );
        assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
        assert!(recipients(&plan).is_empty());
    }
}

fn hold_prompt_access(plan: &mut Plan, child: &str) {
    plan.working.pair.harness.hold_next_prompt_check();
    due(plan, child);
    drive(plan, "the harness checks prompt access", |p| {
        p.working
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::PromptCheck { turn: 2 }))
    });
}

#[test]
fn an_independent_reminder_needs_confirmation_of_its_narrower_access() {
    for confirmed in [true, false] {
        let mut plan = Plan::new(FULL, "group", &[assign("codex")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, "gpt");
        hold_prompt_access(&mut plan, &child);
        let mode = "SELECT mode FROM threads WHERE id=?1";
        let before = plan.working.text(mode, &child);
        plan.working.pair.harness.set_planning(&plan.working.parent, true);
        promote_reminder(&mut plan, &child);
        let limited = plan.working.text(mode, &child);
        assert_ne!(before, limited);
        let pair = &mut plan.working.pair;
        let requested = pair.harness.requested_access().unwrap();
        assert!(requested.ends_with(&limited), "{requested}");
        let reported = if confirmed { limited.clone() } else { before.clone() };
        pair.harness.set_session_mode(&child, &reported);
        pair.harness.buffer_events(
            &child,
            [
                HarnessEvent::AccessChanged {
                    source: None,
                    thread_id: child.clone(),
                    session_id: Some(child.clone()),
                    mode: reported,
                    configured: before,
                },
                HarnessEvent::PromptAccessReady {
                    thread_id: child.clone(),
                    session_id: child.clone(),
                    turn: 2,
                },
            ],
        );
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(plan.working.text(mode, &child), limited);
        let mut fresh = hold(&mut plan, &child);
        assert!(recipients(&plan).is_empty());
        evidence(&plan, &child, Unsent);
        fresh(&mut plan);
        if confirmed {
            sent(&mut plan, &child);
        } else {
            assert!(recipients(&plan).is_empty());
            survives(plan, &child, "failed", Unsent);
        }
    }
}

fn schedule_job(plan: &mut Plan, child: &str) {
    let pair = &mut plan.working.pair;
    pair.harness.set_pending_schedule(Some(child.to_owned()));
    pair.harness.buffer_events(
        child,
        [HarnessEvent::TextChunk {
            thread_id: child.to_owned(),
            text: String::new(),
        }],
    );
    pair.service.on_harness_readable(&mut pair.log);
}

fn scheduled_claim(independent: bool, before_claim: bool) -> (Plan, String) {
    let (mut plan, _, child) = nested_group();
    if before_claim {
        plan.working.pair.harness.set_pending_schedule(Some(child.clone()));
    }
    due(&mut plan, &child);
    let _held = hold(&mut plan, &child);
    if !before_claim {
        schedule_job(&mut plan, &child);
    }
    assert_eq!(plan.working.pair.count("ignored_sessions WHERE reason='scheduled'"), 1);
    if independent {
        promote_reminder(&mut plan, &child);
    }
    evidence(&plan, &child, Unsent);
    (plan, child)
}

fn retire_claimed_session(independent: bool, before_claim: bool) {
    let (mut plan, child) = scheduled_claim(independent, before_claim);
    plan = crash(plan);
    plan.wake();
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert!(recipients(&plan).is_empty());
    evidence(&plan, &child, Unsent);
    open_on(&mut plan.working, &child, "fresh", FULL, MODEL);
    let _fresh = hold(&mut plan, &child);
    assert!(recipients(&plan).is_empty());
    plan = crash(plan);
    plan.wake();
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    evidence(&plan, &child, Unsent);
    open_on(&mut plan.working, &child, "fresh", FULL, MODEL);
    let mut reply = hold(&mut plan, &child);
    reply(&mut plan);
    reply(&mut plan);
    sent(&mut plan, &child);
    let prompt = plan.working.prompt_in(&child, 2).unwrap();
    assert!(prompt.contains("<thread-history"), "{prompt}");
    assert_eq!(
        plan.working
            .text("SELECT harness_session_id FROM threads WHERE id=?1", &child),
        "fresh"
    );
    survives(plan, &child, "interrupted", Recorded);
}

#[test]
fn a_claimed_reminder_outlives_a_session_with_a_job_before_claim() {
    retire_claimed_session(false, true);
}

#[test]
fn a_claimed_reminder_outlives_a_session_with_a_job_after_claim() {
    retire_claimed_session(false, false);
}

#[test]
fn an_independent_claim_outlives_a_session_with_a_job() {
    retire_claimed_session(true, false);
}

#[test]
fn an_unreadable_history_cannot_lose_the_retired_session_claim() {
    let (plan, child) = scheduled_claim(false, false);
    let mut plan = reopen(plan, HarnessKind::OpenCode, |db| {
        db.execute_batch("ALTER TABLE notes RENAME COLUMN plain_text TO unavailable")
            .unwrap();
    });
    plan.wake();
    assert!(recipients(&plan).is_empty());
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    evidence(&plan, &child, Unsent);
    plan.working
        .pair
        .db
        .execute_batch("ALTER TABLE notes RENAME COLUMN unavailable TO plain_text")
        .unwrap();
    plan = crash(plan);
    plan.wake();
    open_on(&mut plan.working, &child, "fresh", FULL, MODEL);
    sent(&mut plan, &child);
}

#[test]
fn a_changed_handoff_cannot_release_the_retired_session_claim() {
    for change in ["handoff_kind='project'", "needs_handoff=0, handoff_kind=NULL"] {
        let (plan, child) = scheduled_claim(false, false);
        let mut plan = crash(plan);
        plan.wake();
        open_on(&mut plan.working, &child, "fresh", FULL, MODEL);
        let mut check = hold(&mut plan, &child);
        assert_eq!(
            plan.working
                .pair
                .db
                .execute(&format!("UPDATE threads SET {change} WHERE id=?1"), [&child])
                .unwrap(),
            1
        );
        check(&mut plan);
        check(&mut plan);
        assert!(recipients(&plan).is_empty(), "{change}");
        survives(plan, &child, "failed", Unsent);
    }
}

fn skipped_retirement(operation: &str) {
    let (plan, child) = scheduled_claim(true, false);
    let pair = &plan.working.pair;
    let session = "SELECT harness_session_id FROM threads WHERE id=?1";
    let original = plan.working.text(session, &child);
    skip_write(&plan, operation);
    let path = std::path::Path::new(pair.db.path().unwrap());
    assert!(Store::open(path, unix_now()).is_err(), "{operation}");
    assert_eq!(plan.working.text(session, &child), original);
    assert_eq!(pair.count("reminder_attempts WHERE retired_instance IS NOT NULL"), 0);
    assert_eq!(
        plan.working
            .text("SELECT cast(needs_handoff AS TEXT) FROM threads WHERE id=?1", &child),
        "0"
    );
    evidence(&plan, &child, Unsent);
    assert!(recipients(&plan).is_empty());
    restore_writes(&plan);
    let mut plan = crash(plan);
    plan.wake();
    open_on(&mut plan.working, &child, "fresh", FULL, MODEL);
    sent(&mut plan, &child);
    assert!(plan.working.prompt_in(&child, 2).unwrap().contains("<thread-history"));
    survives(plan, &child, "interrupted", Recorded);
}

#[test]
fn a_skipped_handoff_cannot_retire_the_session_of_an_unsent_reminder() {
    skipped_retirement("UPDATE OF needs_handoff ON threads WHEN NEW.needs_handoff");
}

#[test]
fn a_skipped_session_reset_cannot_retire_the_session_of_an_unsent_reminder() {
    skipped_retirement("UPDATE OF harness_session_id ON threads WHEN NEW.harness_session_id IS NULL");
}

fn reminder_waiting_for_mode() -> (Plan, String) {
    let mut plan = Plan::on(parent_on(HarnessKind::ClaudeCode, FULL), "group", &[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    set_reminder(&mut plan, &child);
    plan.working.finishes(&child, 1);
    plan.working
        .pair
        .db
        .execute("UPDATE threads SET mode='auto' WHERE id=?1", [&child])
        .unwrap();
    make_due(&plan, &child);
    let mut plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
    drive(&mut plan, "the reminder claims its turn", |p| {
        p.working.pair.count("turns WHERE origin='wait' AND state='working'") == 1
    });
    open_on(&mut plan.working, &child, &child, "auto", MODEL);
    (plan, child)
}

fn refuse_auto(plan: &mut Plan, child: &str) {
    plan.working.pair.selected(HarnessEvent::ModeSetFailed {
        thread_id: child.to_owned(),
        turn: Some(2),
        message: "Auto is unavailable.".into(),
    });
}

fn waiting_choice(independent: bool) -> (Plan, String, String) {
    let (mut plan, child) = reminder_waiting_for_mode();
    refuse_auto(&mut plan, &child);
    let request = plan.working.text(
        "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
        &child,
    );
    if independent {
        promote_reminder(&mut plan, &child);
    }
    (plan, child, request)
}

fn retired_choice(independent: bool) -> (Plan, String, String) {
    let (mut plan, child, request) = waiting_choice(independent);
    schedule_job(&mut plan, &child);
    assert_eq!(plan.working.pair.count("ignored_sessions WHERE reason='scheduled'"), 1);
    (plan, child, request)
}

fn without_history(plan: Plan, kind: HarnessKind, child: &str) -> Plan {
    let plan = reopen(plan, kind, |db| {
        assert_eq!(
            db.execute(
                "UPDATE turns SET message=CAST(message AS BLOB) WHERE thread_id=?1 AND turn_number=1",
                [child],
            )
            .unwrap(),
            1
        );
    });
    evidence(&plan, child, Unsent);
    assert!(recipients(&plan).is_empty());
    plan
}

fn history_returns(plan: &mut Plan, child: &str) {
    let pair = &mut plan.working.pair;
    pair.db
        .execute(
            "UPDATE turns SET message=CAST(message AS TEXT) WHERE thread_id=?1 AND turn_number=1",
            [child],
        )
        .unwrap();
    pair.service.start_again_after(Duration::from_secs(3), &mut pair.log);
}

#[test]
fn a_retired_session_needs_its_history_when_the_person_chooses_access() {
    let (plan, child, request) = retired_choice(false);
    let mut plan = without_history(plan, HarnessKind::ClaudeCode, &child);
    history_returns(&mut plan, &child);
    let pair = &mut plan.working.pair;
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
    let chosen = person(pair, &answer);
    assert_eq!(chosen["reply"], "ok", "{chosen}");
    open_on(&mut plan.working, &child, "fresh", "ask-first", MODEL);
    sent(&mut plan, &child);
    assert!(plan.working.prompt_in(&child, 2).unwrap().contains("<thread-history"));
    survives(plan, &child, "interrupted", Recorded);
}

#[test]
fn stop_while_history_is_unreadable_ends_the_independent_claim_before_retry() {
    let (plan, child) = scheduled_claim(true, false);
    let mut plan = without_history(plan, HarnessKind::OpenCode, &child);
    let stop = person(&mut plan.working.pair, &json!({"op":"stop","thread":child}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    history_returns(&mut plan, &child);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert!(recipients(&plan).is_empty());
    survives(plan, &child, "stopped", Unsent);
}

#[test]
fn stop_while_history_is_unreadable_withdraws_the_original_access_choice() {
    for independent in [true, false] {
        let (plan, child, request) = retired_choice(independent);
        let mut plan = without_history(plan, HarnessKind::ClaudeCode, &child);
        let stop = person(&mut plan.working.pair, &json!({"op":"stop","thread":child,"turn":2}));
        assert_eq!(stop["reply"], "ok", "{stop}");
        history_returns(&mut plan, &child);
        let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
        let reply = person(&mut plan.working.pair, &answer);
        assert_ne!(reply["reply"], "ok", "{reply}");
        assert_eq!(
            plan.working.text("SELECT state FROM requests WHERE id=?1", &request),
            "withdrawn"
        );
        assert_eq!(plan.working.turn_state(&child, 2), "stopped");
        assert!(recipients(&plan).is_empty());
        survives(plan, &child, "stopped", Unsent);
    }
}

#[test]
fn stop_for_an_older_turn_keeps_the_independent_reminder_waiting_for_history() {
    let (plan, child, request) = retired_choice(true);
    let mut plan = without_history(plan, HarnessKind::ClaudeCode, &child);
    let stop = person(&mut plan.working.pair, &json!({"op":"stop","thread":child,"turn":1}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
    assert_ne!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    history_returns(&mut plan, &child);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    open_on(&mut plan.working, &child, "fresh", "ask-first", MODEL);
    sent(&mut plan, &child);
    assert!(plan.working.prompt_in(&child, 2).unwrap().contains("<thread-history"));
    survives(plan, &child, "interrupted", Recorded);
}

#[test]
fn stop_while_history_is_unreadable_retries_a_failed_write_without_sending() {
    for fault in ["ABORT,'stop write fault'", "IGNORE"] {
        let (plan, child) = scheduled_claim(true, false);
        let mut plan = without_history(plan, HarnessKind::OpenCode, &child);
        fail_write(
            &plan,
            "UPDATE OF state ON turns WHEN NEW.origin='wait' AND NEW.state='stopped'",
        );
        plan.working
            .pair
            .db
            .execute_batch(&format!(
                "CREATE TRIGGER block_stop BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
             BEGIN SELECT RAISE({fault}); END;"
            ))
            .unwrap();
        let stop = person(&mut plan.working.pair, &json!({"op":"stop","thread":child,"turn":2}));
        assert_eq!(stop["code"], "storage-error", "{stop}");
        history_returns(&mut plan, &child);
        assert!(recipients(&plan).is_empty());
        restore_writes(&plan);
        plan.working.pair.db.execute_batch("DROP TRIGGER block_stop").unwrap();
        drive(&mut plan, "the Stop commits before the reminder can restart", |p| {
            p.working.turn_state(&child, 2) == "stopped"
        });
        assert!(recipients(&plan).is_empty());
        survives(plan, &child, "stopped", Unsent);
    }
}

#[test]
fn stop_can_find_an_unsent_claim_before_the_thread_record_recovers() {
    let (plan, child) = scheduled_claim(true, false);
    let mut plan = reopen(plan, HarnessKind::OpenCode, |db| {
        db.execute(
            "UPDATE threads SET harness_name=CAST(harness_name AS BLOB) WHERE id=?1",
            [&child],
        )
        .unwrap();
    });
    let stop = person(&mut plan.working.pair, &json!({"op":"stop","thread":child}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    plan.working
        .pair
        .db
        .execute(
            "UPDATE threads SET harness_name=CAST(harness_name AS TEXT) WHERE id=?1",
            [&child],
        )
        .unwrap();
    let pair = &mut plan.working.pair;
    pair.service.start_again_after(Duration::from_secs(3), &mut pair.log);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert!(recipients(&plan).is_empty());
    survives(plan, &child, "stopped", Unsent);
}

#[test]
fn stop_all_includes_a_reminder_waiting_for_its_history() {
    let (plan, child) = scheduled_claim(true, false);
    let mut plan = without_history(plan, HarnessKind::OpenCode, &child);
    let reply = person(&mut plan.working.pair, &json!({"op":"stop-all"}));
    assert!(reply["stopped"].as_array().unwrap().contains(&json!(child)), "{reply}");
    history_returns(&mut plan, &child);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert!(recipients(&plan).is_empty());
    survives(plan, &child, "stopped", Unsent);
}

fn skipped_stop() -> (Plan, String) {
    let (plan, child) = scheduled_claim(true, false);
    let mut plan = without_history(plan, HarnessKind::OpenCode, &child);
    skip_write(
        &plan,
        "UPDATE OF state ON turns WHEN NEW.origin='wait' AND NEW.state='stopped'",
    );
    let reply = person(&mut plan.working.pair, &json!({"op":"stop","thread":child}));
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'stopping_turn:*'"), 1);
    (plan, child)
}

#[test]
fn a_skipped_stop_cannot_release_an_unsent_reminder_after_restart() {
    let (mut plan, child) = skipped_stop();
    restore_writes(&plan);
    history_returns(&mut plan, &child);
    survives(plan, &child, "stopped", Unsent);
}

fn retry_skipped_recovery(plan: Plan, kind: HarnessKind) -> Plan {
    assert!(recipients(&plan).is_empty());
    let mut plan = restart(
        plan,
        kind,
        |db| {
            let path = std::path::Path::new(db.path().unwrap());
            let saved = || {
                db.query_row(
                    "SELECT state, (SELECT count(*) FROM notes WHERE id='note-reminder-'||t.id),
                            EXISTS (SELECT 1 FROM meta WHERE key='stopping_turn:'||t.id)
                     FROM turns t WHERE origin='wait'",
                    [],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, bool>(2)?)),
                )
                .unwrap()
            };
            let original = saved();
            let error = Store::open(path, unix_now())
                .err()
                .expect("incomplete recovery cannot open the store");
            assert!(error.contains("reminder"), "{error}");
            assert_eq!(saved(), original);
            db.execute_batch("DROP TRIGGER fail_reminder").unwrap();
        },
        |_| {},
    );
    plan.wake();
    assert!(recipients(&plan).is_empty());
    plan
}

#[test]
fn recovery_retries_a_skipped_stop_before_showing_the_turn() {
    let (mut plan, child) = skipped_stop();
    history_returns(&mut plan, &child);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'stopping_turn:*'"), 1);
    let plan = retry_skipped_recovery(plan, HarnessKind::OpenCode);
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'stopping_turn:*'"), 0);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    survives(plan, &child, "stopped", Unsent);
}

#[test]
fn recovery_retries_a_skipped_uncertain_ending_or_note_before_showing_the_turn() {
    for operation in [
        "INSERT ON notes WHEN NEW.id GLOB 'note-reminder-*'",
        "UPDATE OF state ON turns WHEN NEW.origin='wait' AND NEW.state='interrupted'",
    ] {
        let (mut plan, child, mut check) = checking();
        plan.working.pair.service.interrupt_reminder_after_intent_for_test();
        check(&mut plan);
        evidence(&plan, &child, Uncertain);
        skip_write(&plan, operation);
        let mut plan = retry_skipped_recovery(plan, HarnessKind::OpenCode);
        let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
        let turn = &history["turns"][1];
        assert_eq!(turn["state"], "interrupted");
        assert_eq!(turn["notes"][0]["text"], UNCERTAIN);
        survives(plan, &child, "interrupted", Uncertain);
    }
}

#[test]
fn recovery_retries_a_skipped_withdrawal_before_showing_the_choice() {
    let (plan, child, request) = retired_choice(true);
    let mut plan = without_history(plan, HarnessKind::ClaudeCode, &child);
    skip_write(
        &plan,
        "UPDATE OF state ON requests WHEN NEW.kind='choose-access' AND NEW.state='withdrawn'",
    );
    let stop = person(&mut plan.working.pair, &json!({"op":"stop","thread":child,"turn":2}));
    assert_eq!(stop["reply"], "ok", "{stop}");
    history_returns(&mut plan, &child);
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    let mut plan = retry_skipped_recovery(plan, HarnessKind::ClaudeCode);
    let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
    assert_eq!(history["turns"][1]["requests"][0]["state"], "withdrawn");
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "no-request");
    assert!(recipients(&plan).is_empty());
    survives(plan, &child, "stopped", Unsent);
}

fn block_reminder_stop(plan: &Plan) {
    fail_write(
        plan,
        "UPDATE OF state ON turns WHEN NEW.origin='wait' AND NEW.state='stopped'",
    );
    plan.working
        .pair
        .db
        .execute_batch(
            "CREATE TRIGGER block_stop BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
         BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
}

fn unsaved_choice_stop(independent: bool, recovering: bool, all: bool, restart: bool) {
    let (plan, child, request) = retired_choice(independent);
    let mut plan = if recovering {
        without_history(plan, HarnessKind::ClaudeCode, &child)
    } else {
        reopen(plan, HarnessKind::ClaudeCode, |_| {})
    };
    block_reminder_stop(&plan);
    let stop = if all {
        json!({"op":"stop-all"})
    } else {
        json!({"op":"stop","thread":child,"turn":2})
    };
    let response = person(&mut plan.working.pair, &stop);
    assert_eq!(response["code"], "storage-error", "{response}");
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
    assert_ne!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    plan.wake();
    assert!(recipients(&plan).is_empty());
    let query = "SELECT state FROM requests WHERE id=?1";
    assert_eq!(
        plan.working.text(query, &request),
        "waiting",
        "{independent} {recovering} {all}"
    );
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'held_access:*'"), 1);
    restore_writes(&plan);
    plan.working.pair.db.execute_batch("DROP TRIGGER block_stop").unwrap();
    if recovering {
        plan.working
            .pair
            .db
            .execute(
                "UPDATE turns SET message=CAST(message AS TEXT) WHERE thread_id=?1 AND turn_number=1",
                [&child],
            )
            .unwrap();
    }
    if restart {
        for _ in 0..2 {
            plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
            plan.wake();
            assert!(recipients(&plan).is_empty());
            assert!(plan.working.pair.harness.calls().is_empty());
            assert_eq!(plan.working.text(query, &request), "waiting");
            evidence(&plan, &child, Unsent);
        }
        if independent && !all {
            assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
            open_on(&mut plan.working, &child, "fresh", "ask-first", MODEL);
            sent(&mut plan, &child);
            return;
        }
        assert_eq!(
            person(&mut plan.working.pair, &json!({"op":"stop","thread":child}))["reply"],
            "ok"
        );
    }
    drive(&mut plan, "Stop and the withdrawal are saved", |p| {
        p.working.turn_state(&child, 2) == "stopped" && p.working.text(query, &request) == "withdrawn"
    });
    assert!(recipients(&plan).is_empty());
    survives(plan, &child, "stopped", Unsent);
}

#[test]
fn an_unsaved_stop_keeps_the_reminders_access_choice_across_restart() {
    for independent in [true, false] {
        for recovering in [true, false] {
            unsaved_choice_stop(independent, recovering, false, true);
        }
    }
}

#[test]
fn an_unsaved_stop_all_keeps_the_reminders_access_choice_across_restart() {
    for independent in [true, false] {
        for recovering in [true, false] {
            unsaved_choice_stop(independent, recovering, true, true);
        }
    }
}

#[test]
fn an_unsaved_stop_withdraws_the_reminders_access_choice_only_after_retry() {
    for recovering in [false, true] {
        unsaved_choice_stop(true, recovering, false, false);
    }
}

#[test]
fn a_skipped_access_choice_write_cannot_release_the_reminder() {
    for operation in [
        "INSERT ON requests WHEN NEW.kind='choose-access'",
        "INSERT ON meta WHEN NEW.key GLOB 'held_access:*'",
    ] {
        let (mut plan, child) = reminder_waiting_for_mode();
        skip_write(&plan, operation);
        refuse_auto(&mut plan, &child);
        restore_writes(&plan);
        assert!(recipients(&plan).is_empty());
        assert_eq!(plan.working.turn_state(&child, 2), "failed", "{operation}");
        assert_eq!(plan.working.pair.count("requests WHERE kind='choose-access'"), 0);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'held_access:*'"), 0);
        survives(plan, &child, "failed", Unsent);
    }
}

#[test]
fn a_skipped_access_change_keeps_the_original_choice_for_restart() {
    let (plan, child, request) = retired_choice(true);
    let mut plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
    skip_write(&plan, "UPDATE OF mode ON threads WHEN NEW.mode='ask-first'");
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
    let reply = person(&mut plan.working.pair, &answer);
    assert_eq!(reply["code"], "storage-error", "{reply}");
    restore_writes(&plan);
    let mut plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
    plan.wake();
    assert!(plan.working.pair.harness.calls().is_empty());
    assert_eq!(
        plan.working.text("SELECT state FROM requests WHERE id=?1", &request),
        "waiting"
    );
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    open_on(&mut plan.working, &child, "fresh", "ask-first", MODEL);
    sent(&mut plan, &child);
}

#[test]
fn a_skipped_wait_or_assignment_link_cannot_acknowledge_a_reminder() {
    for operation in [
        "INSERT ON waits WHEN NEW.reminder_task IS NOT NULL",
        "INSERT ON meta WHEN NEW.key GLOB 'wait_source:*'",
    ] {
        let (mut plan, _, child) = nested_group();
        skip_write(&plan, operation);
        let reply = plan
            .working
            .calls_tool(&child, "set_wait", json!({"on":"time","in_minutes":60,"note":NOTE}));
        assert_eq!(reply["ok"], false, "{operation}: {reply}");
        restore_writes(&plan);
        plan.working.finishes(&child, 1);
        for _ in 0..2 {
            plan = crash(plan);
            let pair = &mut plan.working.pair;
            pair.service.check_wait_clock_for_test(unix_now() + 3700, &mut pair.log);
            plan.wake();
            assert_eq!(plan.working.pair.count("waits"), 0);
            assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'wait_source:*'"), 0);
            assert_eq!(plan.working.pair.count("turns WHERE origin='wait'"), 0);
            assert!(recipients(&plan).is_empty());
        }
    }
}

fn waiting_codex_reminder(independent: bool) -> (Plan, String, String) {
    let mut working = parent_on(HarnessKind::ClaudeCode, "auto");
    let giver = working.parent.clone();
    let given = working.give_auto(&giver, "chosen", &[assign("codex")]);
    let task = &given["tasks"][0];
    let child = task["child"].as_str().unwrap().to_owned();
    let mut plan = Plan {
        working,
        ids: vec![task["task"].as_str().unwrap().to_owned()],
        shown: vec![],
        notes: vec![],
        told: vec![],
        heard: None,
    };
    assert!(plan.working.prompt_in(&child, 1).is_some());
    hold_prompt_access(&mut plan, &child);
    let mut catalog = one_model_catalog("gpt");
    catalog.modes = vec!["read-only".into()];
    plan.working.pair.selected(HarnessEvent::AutoUnavailableBeforePrompt {
        thread_id: child.clone(),
        turn: 2,
        catalog,
    });
    let request = plan.working.text(
        "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
        &child,
    );
    if independent {
        promote_reminder(&mut plan, &child);
    }
    (plan, child, request)
}

#[test]
fn a_waiting_access_answer_cannot_overtake_a_pending_withdrawal() {
    for (independent, choice) in [
        (true, "read-only"),
        (true, "remember-read-only"),
        (false, "remember-read-only"),
    ] {
        let (mut plan, child, request) = waiting_codex_reminder(independent);
        begin_scheduled_turn(&mut plan, &child);
        fail_write(&plan, "UPDATE OF mode ON threads WHEN NEW.mode='choose-access'");
        let pair = &mut plan.working.pair;
        pair.harness.push_event(HarnessEvent::AccessChanged {
            source: None,
            thread_id: child.clone(),
            session_id: Some(child.clone()),
            mode: crowbar_protocol::lever::CHOOSE_ACCESS.into(),
            configured: "unrestricted".into(),
        });
        let key = crowbar_lever::service::HarnessKey::Thread(child.clone());
        pair.service.on_harness_readable_for(&key, &mut pair.log);
        let answer = json!({"op":"answer","thread":child,"request":request,"answer":choice});
        let reply = person(&mut plan.working.pair, &answer);
        if !independent {
            assert_eq!(reply["code"], "no-request", "{reply}");
            assert_eq!(
                plan.working.text("SELECT state FROM requests WHERE id=?1", &request),
                "withdrawn"
            );
            restore_writes(&plan);
            survives(plan, &child, "stopped", Unsent);
            continue;
        }
        assert_eq!(reply["code"], "storage-error", "{reply}");
        assert_eq!(
            plan.working.text("SELECT state FROM requests WHERE id=?1", &request),
            "waiting"
        );
        restore_writes(&plan);
        plan.wake();
        assert_eq!(
            plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
            "choose-access"
        );
        let reply = person(&mut plan.working.pair, &answer);
        assert_eq!(reply["reply"], "ok", "{reply}");
        for _ in 0..2 {
            plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
            plan.wake();
            assert_eq!(
                plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
                "read-only"
            );
            assert_eq!(
                plan.working.text("SELECT answer FROM requests WHERE id=?1", &request),
                choice
            );
            assert!(recipients(&plan).is_empty());
            evidence(&plan, &child, Unsent);
        }
        confirm_read_only(&mut plan, &child);
        sent(&mut plan, &child);
    }
}

fn answered_reminder(independent: bool, choice: &str) -> (Plan, String) {
    let (plan, child, request) = waiting_codex_reminder(independent);
    let mut plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":choice});
    let reply = person(&mut plan.working.pair, &answer);
    assert_eq!(reply["reply"], "ok", "{reply}");
    evidence(&plan, &child, Unsent);
    assert_eq!(
        plan.working
            .text("SELECT answer FROM requests WHERE id=?1 AND state='answered'", &request),
        choice
    );
    (plan, child)
}

fn confirm_read_only(plan: &mut Plan, child: &str) {
    open_on(&mut plan.working, child, child, "read-only", "gpt");
    plan.working.pair.selected(HarnessEvent::AccessChanged {
        source: None,
        thread_id: child.into(),
        session_id: Some(child.into()),
        mode: "read-only".into(),
        configured: "read-only".into(),
    });
    assert_eq!(
        plan.working
            .text("SELECT access_config FROM threads WHERE id=?1", child),
        "read-only"
    );
}

#[test]
fn an_answered_reminder_rechecks_access_on_both_sides_of_confirmation() {
    for independent in [false, true] {
        for confirmed in [false, true] {
            let choice = if independent { "remember-read-only" } else { "read-only" };
            let (mut plan, child) = answered_reminder(independent, choice);
            if confirmed {
                plan.working.pair.harness.hold_next_prompt_check();
                confirm_read_only(&mut plan, &child);
            }
            for _ in 0..2 {
                plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
                plan.wake();
                assert_eq!(plan.working.turn_state(&child, 2), "working");
                evidence(&plan, &child, Unsent);
                assert!(recipients(&plan).is_empty());
            }
            confirm_read_only(&mut plan, &child);
            if !confirmed {
                assert_eq!(
                    plan.working.pair.harness.requested_access().as_deref(),
                    Some("choose:read-only")
                );
            }
            sent(&mut plan, &child);
        }
    }
}

#[test]
fn a_named_mode_alone_cannot_resume_an_unconfirmed_reminder() {
    for change in [
        "DELETE FROM requests WHERE kind='choose-access'",
        "UPDATE requests SET answer='unrestricted' WHERE kind='choose-access'",
        "UPDATE requests SET turn_number=1 WHERE kind='choose-access'",
        "INSERT INTO requests(id,thread_id,turn_number,kind,title,answers,state,seq)
         SELECT 'newer',thread_id,turn_number,kind,title,answers,'withdrawn',seq+1
         FROM requests WHERE kind='choose-access'",
        "UPDATE turns SET mode='unrestricted' WHERE origin='wait'",
        "UPDATE threads SET access_config='read-only',access_session_id='old' WHERE mode_named AND mode='read-only'",
    ] {
        let (plan, child) = answered_reminder(false, "read-only");
        let mut plan = reopen(plan, HarnessKind::ClaudeCode, |db| {
            assert_eq!(db.execute(change, []).unwrap(), 1, "{change}");
        });
        plan.wake();
        assert!(plan.working.pair.harness.calls().is_empty(), "{change}");
        assert_eq!(plan.working.turn_state(&child, 2), "failed", "{change}");
        evidence(&plan, &child, Unsent);
    }
}

#[test]
fn a_late_confirmation_cannot_override_the_reminders_access_choice() {
    for (reported, stale) in [("workspace-write+automatic", false), ("read-only", true)] {
        let (mut plan, child) = answered_reminder(false, "read-only");
        plan.working.pair.harness.hold_next_prompt_check();
        open_on(&mut plan.working, &child, &child, "read-only", "gpt");
        let pair = &mut plan.working.pair;
        let session = if stale { "old" } else { &child };
        pair.harness.set_session_mode(&child, reported);
        pair.harness.buffer_events(
            &child,
            [
                HarnessEvent::AccessChanged {
                    source: None,
                    thread_id: child.clone(),
                    session_id: Some(session.to_owned()),
                    mode: reported.into(),
                    configured: reported.into(),
                },
                HarnessEvent::PromptAccessReady {
                    thread_id: child.clone(),
                    session_id: child.clone(),
                    turn: 2,
                },
            ],
        );
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(
            plan.working.text("SELECT mode FROM threads WHERE id=?1", &child),
            "read-only"
        );
        let mut check = hold(&mut plan, &child);
        check(&mut plan);
        assert!(recipients(&plan).is_empty(), "{reported}");
        survives(plan, &child, "failed", Unsent);
    }
}

#[test]
fn stop_withdraws_the_reminders_access_choice_behind_a_harness_turn() {
    for independent in [false, true] {
        for scope in ["turn", "thread", "all"] {
            let (mut plan, child, request) = waiting_choice(independent);
            begin_scheduled_turn(&mut plan, &child);
            let earlier = json!({"op":"stop","thread":child,"turn":1});
            assert_eq!(person(&mut plan.working.pair, &earlier)["reply"], "ok");
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            assert_eq!(plan.working.turn_state(&child, 3), "working");
            assert_eq!(
                plan.working.text("SELECT state FROM requests WHERE id=?1", &request),
                "waiting"
            );
            let stop = match scope {
                "turn" => json!({"op":"stop","thread":child,"turn":2}),
                "thread" => json!({"op":"stop","thread":child}),
                _ => json!({"op":"stop-all"}),
            };
            let reply = person(&mut plan.working.pair, &stop);
            assert_eq!(reply["reply"], "ok", "{reply}");
            assert_eq!(plan.working.turn_state(&child, 2), "stopped");
            assert_eq!(
                plan.working.text("SELECT state FROM requests WHERE id=?1", &request),
                "withdrawn",
                "{scope}"
            );
            assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'held_access:*'"), 0);
            let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
            assert_eq!(history["turns"][1]["requests"][0]["state"], "withdrawn");
            if scope == "turn" {
                assert_eq!(plan.working.turn_state(&child, 3), "working");
            }
            assert!(recipients(&plan).is_empty());
            survives(plan, &child, "stopped", Unsent);
        }
    }
}

#[test]
fn a_failed_stop_behind_a_harness_turn_preserves_the_choice_until_saved() {
    for restart in [true, false] {
        let (mut plan, child, request) = waiting_choice(true);
        begin_scheduled_turn(&mut plan, &child);
        block_reminder_stop(&plan);
        let stop = json!({"op":"stop","thread":child,"turn":2});
        let reply = person(&mut plan.working.pair, &stop);
        assert_eq!(reply["code"], "storage-error", "{reply}");
        plan.wake();
        let query = "SELECT state FROM requests WHERE id=?1";
        let history = by_person(&mut plan.working.pair, &json!({"op":"resume","thread":child}));
        assert_eq!(history["turns"][1]["requests"][0]["state"], "withdrawn");
        assert_eq!(plan.working.text(query, &request), "waiting");
        assert!(recipients(&plan).is_empty());
        restore_writes(&plan);
        plan.working.pair.db.execute_batch("DROP TRIGGER block_stop").unwrap();
        if restart {
            for _ in 0..2 {
                plan = reopen(plan, HarnessKind::ClaudeCode, |_| {});
                plan.wake();
                assert_eq!(plan.working.text(query, &request), "waiting");
                assert!(recipients(&plan).is_empty());
            }
            assert_eq!(person(&mut plan.working.pair, &stop)["reply"], "ok");
        }
        drive(&mut plan, "Stop is saved", |p| {
            p.working.turn_state(&child, 2) == "stopped"
        });
        plan.wake();
        assert_eq!(plan.working.text(query, &request), "withdrawn");
        assert!(recipients(&plan).is_empty());
        survives(plan, &child, "stopped", Unsent);
    }
}

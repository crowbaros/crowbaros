use super::*;

mod reminders;
mod stops;

#[derive(Clone, Copy)]
enum Interruption {
    LiveHelper,
    RestartHelper,
    RestartCard,
}

#[test]
fn an_assignments_queued_reply_survives_a_helper_crash() {
    queued_at_interruption(Interruption::LiveHelper);
}

#[test]
fn an_assignments_queued_reply_survives_a_helper_lost_at_restart() {
    queued_at_interruption(Interruption::RestartHelper);
}

#[test]
fn an_assignments_queued_reply_survives_a_card_lost_at_restart() {
    queued_at_interruption(Interruption::RestartCard);
}

fn queue_desktop_reply(plan: &mut Plan, child: &str) {
    let answer = activity::park_desktop_ask(plan, child);
    answer.send(crate::common::fake_root_helper::Answer::No).unwrap();
    plan.until("the desktop answer waits for its assignment to finish", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
    });
}

fn queued_at_interruption(interruption: Interruption) {
    for op in ["resume", "revoke", "stop"] {
        let mut plan = limited(&[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        match interruption {
            Interruption::RestartCard => {
                private_input::deferred_input(&mut plan, &child);
            }
            _ => {
                plan.working.pair.harness.push_event(task_helper(&child, "working"));
                plan.rest();
            }
        }
        queue_desktop_reply(&mut plan, &child);
        finish_before_wake(&mut plan, &child, 1);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        match interruption {
            Interruption::LiveHelper => {
                plan.working.pair.harness.mark_exited(&child);
                plan.until("the helper was interrupted", |p| p.row(0)["state"] == "interrupted");
            }
            _ => plan = waiting::again(plan),
        }
        if op == "stop" {
            stop_group_ok(&mut plan);
            plan.rest();
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
            continue;
        }
        if op == "revoke" {
            clear_project(&plan);
        }
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        assert_eq!(
            plan.working.prompt_in(&child, 2).is_some(),
            op == "resume",
            "{op}: {}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child)
        );
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(op == "resume"));
        if op == "resume" {
            plan.working.finishes(&child, 2);
        }
        plan.rest();
        if !matches!(interruption, Interruption::RestartCard) {
            assert_eq!(plan.row(0)["state"], "interrupted");
        }
    }
}

#[test]
fn a_message_parked_after_a_crash_releases_the_project_place() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    queue(&mut plan, &child, "Check chapter two.");
    queue(&mut plan, &child, "Check chapter three.");
    plan.working.finishes(&child, 1);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the second turn was interrupted", |p| {
        p.working.turn_state(&child, 2) == "interrupted"
    });
    assert_parked_message_releases_place(plan);
}

#[test]
fn a_replaced_folder_releases_the_project_place() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    queue(&mut plan, &child, "Check chapter two.");
    let path = plan.working.pair.project.clone();
    let original = path.with_extension("original");
    std::fs::rename(&path, &original).unwrap();
    std::fs::create_dir(&path).unwrap();
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(follow_up_prompts(&plan, &child), 0);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.row(0)["state"], "done");
}

fn assert_parked_message_releases_place(mut plan: Plan) {
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.row(0)["state"], "done");
    plan.open(1);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
}

fn reminder_during_turn() -> (Plan, String) {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    due_reminder(plan, child)
}

fn reminder_due(plan: &mut Plan, child: &str) {
    plan.working.notify_wait(child);
    plan.until("the notification arrives", |p| {
        p.working.pair.count("waits WHERE pending IS NOT NULL") == 1
    });
}

fn personal_reminder_due(plan: &mut Plan, child: &str) {
    assert_eq!(
        plan.working
            .pair
            .db
            .execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [child])
            .unwrap(),
        1
    );
    plan.until("the reminder falls due", |p| {
        p.working.pair.count("waits WHERE pending IS NOT NULL") == 1
    });
}

fn due_reminder(mut plan: Plan, child: String) -> (Plan, String) {
    set_reminder(&mut plan, &child);
    reminder_due(&mut plan, &child);
    (plan, child)
}

#[test]
fn the_assigned_copy_rechecks_a_queued_desktop_reply() {
    copy_input(false);
}

#[test]
fn the_assigned_copy_rechecks_a_due_reminder() {
    copy_input(true);
}

fn copy_input(reminder: bool) {
    for revoke in [false, true] {
        let (mut plan, child) = copies::running_copy();
        if reminder {
            (plan, _) = due_reminder(plan, child.clone());
        } else {
            queue_desktop_reply(&mut plan, &child);
        }
        if revoke {
            clear_project(&plan);
        }
        plan.working.finishes(&child, 1);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
    }
}

#[test]
fn a_parent_can_give_an_interrupted_child_a_new_assignment() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let parent = plan.working.parent.clone();
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.working.pair.harness.mark_exited(&child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    let next = with("fake", &json!({"continue_child":child}));
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 1);
    let accepted = receipt(&plan.working.passes_on(&parent, "after", &next));
    assert_eq!(accepted["tasks"][0]["child"], child);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
}

#[test]
fn a_reminder_due_after_an_interruption_checks_its_assignment() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    set_reminder(&mut plan, &child);
    plan.working.pair.harness.mark_exited(&child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    let mut plan = waiting::again(plan);
    reminder_due(&mut plan, &child);
    send_interrupted_reminder(plan, &child, "revoke");
}

#[test]
fn a_due_reminder_checks_its_assignment_after_a_crash() {
    interrupted_reminder(false);
}

#[test]
fn a_due_reminder_checks_its_assignment_after_a_restart() {
    interrupted_reminder(true);
}

fn interrupted_reminder(restart: bool) {
    for outcome in ["resume", "revoke", "stop"] {
        let (mut plan, child) = reminder_during_turn();
        if restart {
            plan = waiting::again(plan);
        } else {
            plan.working.pair.harness.mark_exited(&child);
        }
        send_interrupted_reminder(plan, &child, outcome);
    }
}

fn send_interrupted_reminder(mut plan: Plan, child: &str, outcome: &str) {
    plan.until("the original turn was interrupted", |p| {
        p.row(0)["state"] == "interrupted"
    });
    if outcome == "stop" {
        stop_group_ok(&mut plan);
        plan.rest();
        assert_eq!(plan.working.pair.count("waits WHERE held='stop'"), 1);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    } else {
        if outcome == "revoke" {
            clear_project(&plan);
        }
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, child);
        open_on(&mut plan.working, child, child, FULL, MODEL);
        assert_eq!(
            plan.working.prompt_in(child, 2).is_some(),
            outcome == "resume",
            "{outcome}: {}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", child)
        );
        plan.rest();
        assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 0);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
        assert_eq!(follow_up_prompts(&plan, child), usize::from(outcome == "resume"));
    }
    assert_eq!(plan.row(0)["state"], "interrupted");
}

fn pending_reminder() -> (Plan, String) {
    let (mut plan, child) = reminder_during_turn();
    finish_before_wake(&mut plan, &child, 1);
    assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 1);
    (plan, child)
}

#[test]
fn a_parked_reminder_keeps_its_assignment_through_a_restarted_access_choice() {
    let restart = |plan: Plan| {
        plan.restart(|store, harness, fulcrum, dir, log| {
            serve_fleet(HarnessKind::ClaudeCode, store, harness, fulcrum, dir, log)
        })
    };
    for revoke in [true, false] {
        let mut plan = Plan::on(parent_on(HarnessKind::ClaudeCode, FULL), "group", &[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        let (mut plan, child) = due_reminder(plan, child);
        finish_before_wake(&mut plan, &child, 1);
        let mut plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        plan.working
            .pair
            .db
            .execute("UPDATE threads SET mode='auto' WHERE id=?1", [&child])
            .unwrap();
        let mut plan = restart(plan);
        plan.until("the reminder claims its turn", |p| {
            p.working.pair.count("turns WHERE turn_number=2 AND state='working'") == 1
        });
        open_on(&mut plan.working, &child, &child, "auto", MODEL);
        plan.working.pair.selected(HarnessEvent::ModeSetFailed {
            thread_id: child.clone(),
            turn: Some(2),
            message: "Auto is unavailable.".into(),
        });
        let request = plan.working.text(
            "SELECT id FROM requests WHERE thread_id=?1 AND kind='choose-access' AND state='waiting'",
            &child,
        );
        assert!(!request.is_empty());
        let mut plan = restart(plan);
        if revoke {
            clear_project(&plan);
        }
        let answer = json!({"op":"answer","thread":child,"request":request,"answer":"ask-first"});
        let chosen = person(&mut plan.working.pair, &answer);
        assert_eq!(chosen["reply"], "ok", "{chosen}");
        open_on(&mut plan.working, &child, &child, "ask-first", MODEL);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
    }
}

fn empty_catalog(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    pair.harness.take_calls();
    refresh(pair, "fake");
    let probe =
        match pair.wait_for(|call| matches!(call, RecordedCall::Spawn { .. } | RecordedCall::ProbeModels { .. })) {
            RecordedCall::Spawn { .. } => {
                pair.selected(HarnessEvent::Initialized);
                pair.wait_for(|call| matches!(call, RecordedCall::ProbeModels { .. }))
            }
            other => other,
        };
    let RecordedCall::ProbeModels { cwd } = probe else {
        unreachable!()
    };
    let mut catalog = one_model_catalog(MODEL);
    catalog.models.clear();
    catalog.default_model = None;
    catalog.efforts.clear();
    pair.selected(HarnessEvent::ModelsProbed {
        cwd,
        result: Ok(catalog),
    });
}

fn reminder_with_sibling() -> (Plan, String) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.open(1);
    set_reminder(&mut plan, &child);
    (plan, child)
}

const PENDING_ASSIGNED_WAITS: &str = "waits w JOIN meta m ON m.key='wait_source:'||w.id WHERE w.pending IS NOT NULL";

fn reminder_owner(plan: &Plan, child: &str) -> String {
    plan.working.text(
        "SELECT m.value FROM waits w JOIN meta m ON m.key='wait_source:'||w.id WHERE w.thread_id=?1 AND w.pending IS NOT NULL",
        child,
    )
}

#[test]
fn a_parked_reminder_keeps_its_project_during_reassignment() {
    for remove in [true, false] {
        let (mut plan, child) = reminder_with_sibling();
        reminder_due(&mut plan, &child);
        empty_catalog(&mut plan);
        plan.working.finishes(&child, 1);
        plan.until("the task ends with its reminder parked", |p| {
            p.row(0)["state"] == "done"
        });
        assert_eq!(reminder_owner(&plan, &child), plan.ids[0]);
        continue_in_new_group(&mut plan, &child, remove);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        assert_eq!(reminder_owner(&plan, &child), plan.ids[0]);
        plan.working.finishes(&child, 2);
        assert_eq!(plan.working.prompt_in(&child, 3).is_some(), !remove);
        assert_eq!(
            plan.working.turn_state(&child, 3),
            if remove { "failed" } else { "working" }
        );
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 0);
    }
}

#[test]
fn a_reminder_releases_its_place_when_the_harness_offers_no_models() {
    for revoke in [false, true] {
        let mut plan = limited(&[assign("fake"), asks("codex", "parent")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        let (mut plan, child) = due_reminder(plan, child);
        empty_catalog(&mut plan);
        plan.working.finishes(&child, 1);
        plan.rest();
        assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 1);
        assert_eq!(plan.row(0)["state"], "done");
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 1);
        plan.open(1);
        assert_eq!(follow_up_prompts(&plan, &child), 0);
        if revoke {
            clear_project(&plan);
        }
        let pair = &mut plan.working.pair;
        pair.harness.take_calls();
        refresh(pair, "fake");
        answer_models(pair, MODEL);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 0);
    }
}

#[test]
fn a_reminder_schedules_an_ending_after_it_finds_a_different_folder() {
    let (mut plan, _) = pending_reminder();
    let path = plan.working.pair.project.clone();
    std::fs::rename(&path, path.with_extension("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    plan.until("the reminder is held", |p| {
        p.working.pair.count("waits WHERE held='moved'") == 1
    });
    let pair = &mut plan.working.pair;
    if pair.count("tasks WHERE ended_at IS NULL") != 0 {
        assert_eq!(pair.service.poll_timeout_ms(), 0);
        pair.service.on_wake(&mut pair.log);
    }
    assert_eq!(plan.row(0)["state"], "done");
}

#[test]
fn a_due_reminder_releases_its_place_if_the_folder_was_replaced() {
    moved_reminder(false);
}

#[test]
fn a_changed_folder_holds_a_parked_reminder_when_the_harness_returns() {
    moved_reminder(true);
}

fn moved_reminder(offline: bool) {
    let (mut plan, child) = pending_reminder();
    if offline {
        plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 1);
    }
    let path = plan.working.pair.project.clone();
    std::fs::rename(&path, path.with_extension("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    if offline {
        plan = waiting::again(plan);
    }
    plan.rest();
    assert_eq!(follow_up_prompts(&plan, &child), 0);
    assert_eq!(plan.row(0)["state"], "done");
    assert_eq!(
        plan.working.pair.count("waits WHERE held='moved' AND pending IS NULL"),
        1
    );
    assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 0);
}

#[test]
fn a_parked_reminder_checks_its_assignment_when_the_harness_returns() {
    parked_follow_up(pending_reminder, "waits WHERE pending IS NOT NULL");
}

#[test]
fn a_parked_message_checks_its_assignment_when_the_harness_returns() {
    parked_follow_up(
        || {
            let mut plan = limited(&[assign("fake")]);
            let child = plan.child(0).unwrap();
            plan.working.opens(&child, 1, MODEL);
            queue_desktop_reply(&mut plan, &child);
            finish_before_wake(&mut plan, &child, 1);
            (plan, child)
        },
        "queued WHERE state='queued'",
    );
}

fn parked_follow_up(start: fn() -> (Plan, String), pending: &str) {
    for revoke in [false, true] {
        let (plan, child) = start();
        let mut plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        assert_eq!(plan.working.pair.count(pending), 1);
        if revoke {
            clear_project(&plan);
        }
        let mut plan = waiting::again(plan);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
        assert_eq!(plan.working.pair.count(pending), 0);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 0);
        assert_eq!(plan.row(0)["state"], "done");
    }
}

#[test]
fn a_message_that_lost_its_caller_at_restart_releases_its_place() {
    let (mut plan, child) = queued_message(false);
    finish_before_wake(&mut plan, &child, 1);
    assert_eq!(
        plan.working
            .pair
            .db
            .execute("UPDATE queued SET requires_caller=1 WHERE state='queued'", [])
            .unwrap(),
        1
    );
    let plan = waiting::again(plan);
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 1);
    assert_eq!(
        plan.working
            .pair
            .count("tasks WHERE state='done' AND ended_at IS NOT NULL"),
        1
    );
}

#[test]
fn a_sibling_is_scheduled_as_soon_as_the_due_reminder_is_delayed() {
    let mut plan = limited(&[assign("fake"), asks("codex", "parent")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    let (mut plan, child) = due_reminder(plan, child);
    empty_catalog(&mut plan);
    finish_before_wake(&mut plan, &child, 1);
    check_scheduled(&mut plan);
    assert!(
        plan.child(1).is_some() || plan.working.pair.service.poll_timeout_ms() == 0,
        "timeout {}",
        plan.working.pair.service.poll_timeout_ms()
    );
    plan.open(1);
}

#[test]
fn a_report_is_scheduled_as_soon_as_a_reminder_is_held() {
    let (mut plan, child) = reminder_during_turn();
    plan.end_parent(1);
    finish_before_wake(&mut plan, &child, 1);
    let path = plan.working.pair.project.clone();
    std::fs::rename(&path, path.with_extension("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    check_scheduled(&mut plan);
    let pair = &plan.working.pair;
    assert!(
        pair.count("task_groups WHERE delivery='ready'") == 0 || pair.service.poll_timeout_ms() == 0,
        "timeout {}",
        pair.service.poll_timeout_ms()
    );
    plan.until("the report is claimed", |p| {
        p.working.pair.count("task_groups WHERE delivery='ready'") == 0
    });
}

fn check_scheduled(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    let deadline = Instant::now() + LIMIT;
    while pair.count("tasks WHERE state='done'") == 0 || pair.service.next_project_check_for_test().is_some() {
        assert!(Instant::now() < deadline);
        pair.service.on_wake(&mut pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn restart_reminder(mut plan: Plan, child: &str, revoke: bool) -> Plan {
    for _ in 0..2 {
        plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 1);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    }
    if revoke {
        clear_project(&plan);
    }
    let mut plan = waiting::again(plan);
    open_on(&mut plan.working, child, child, FULL, MODEL);
    assert_eq!(plan.working.prompt_in(child, 2).is_some(), !revoke);
    plan.rest();
    assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 0);
    assert_eq!(follow_up_prompts(&plan, child), usize::from(!revoke));
    plan
}

#[test]
fn ownership_a_saved_reminder_goes_only_to_its_authorized_assignment_once() {
    for revoke in [false, true] {
        let (plan, child) = pending_reminder();
        let mut plan = restart_reminder(plan, &child, revoke);
        assert_eq!(plan.working.text(
            "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number=2",
            &child,
        ), plan.ids[0]);
        for _ in 0..2 {
            plan = waiting::again(plan);
            plan.rest();
            assert_eq!(plan.working.pair.count("waits WHERE pending IS NOT NULL"), 0);
            assert_eq!(plan.working.pair.count("turns WHERE turn_number>=2"), 1);
            assert_eq!(follow_up_prompts(&plan, &child), 0);
            assert_eq!(
                plan.working.turn_state(&child, 2),
                if revoke { "failed" } else { "interrupted" }
            );
        }
    }
}

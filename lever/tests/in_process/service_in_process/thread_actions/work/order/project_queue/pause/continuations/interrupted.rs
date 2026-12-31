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
fn group_pause_holds_a_message_after_a_native_helper_crashes() {
    queued_at_interruption(Interruption::LiveHelper);
}

#[test]
fn group_pause_holds_a_message_when_a_native_helper_is_lost_at_restart() {
    queued_at_interruption(Interruption::RestartHelper);
}

#[test]
fn group_pause_holds_a_message_when_a_deferred_card_is_lost_at_restart() {
    queued_at_interruption(Interruption::RestartCard);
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
        queue(&mut plan, &child, "Check the next chapter.");
        change(&mut plan, "pause-group");
        plan.working.finishes(&child, 1);
        plan.rest();
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        match interruption {
            Interruption::LiveHelper => plan.working.pair.harness.mark_exited(&child),
            _ => plan = waiting::again(plan),
        }
        plan.rest();
        assert_eq!(
            plan.working.pair.count("turns WHERE turn_number=2"),
            0,
            "{}",
            plan.row(0)
        );
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        if op == "stop" {
            change(&mut plan, "stop-group");
            plan.rest();
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
            continue;
        }
        if op == "revoke" {
            clear_project(&plan);
        }
        change(&mut plan, "resume-group");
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
fn group_pause_releases_the_project_place_if_a_later_message_is_parked_after_a_crash() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    queue(&mut plan, &child, "Check chapter two.");
    queue(&mut plan, &child, "Check chapter three.");
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 1);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 2).is_some());
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the second turn was interrupted", |p| {
        p.working.turn_state(&child, 2) == "interrupted"
    });
    assert_parked_message_releases_place(plan);
}

#[test]
fn group_pause_releases_the_project_place_if_the_folder_was_replaced() {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    queue(&mut plan, &child, "Check chapter two.");
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 1);
    let path = plan.working.pair.project.clone();
    let original = path.with_extension("original");
    std::fs::rename(&path, &original).unwrap();
    std::fs::create_dir(&path).unwrap();
    change(&mut plan, "resume-group");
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

fn set_reminder(plan: &mut Plan, child: &str) {
    let reply = plan.working.calls_tool(
        child,
        "set_wait",
        json!({"on":"time","in_minutes":60,"note":"Check the chapter."}),
    );
    assert_eq!(reply["ok"], true, "{reply}");
}

fn reminder_due(plan: &mut Plan, child: &str) {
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
    change(&mut plan, "pause-group");
    reminder_due(&mut plan, &child);
    (plan, child)
}

#[test]
fn group_pause_resumes_a_queued_message_in_the_assigned_copy() {
    copy_input(false);
}

#[test]
fn group_pause_resumes_a_due_reminder_in_the_assigned_copy() {
    copy_input(true);
}

fn copy_input(reminder: bool) {
    for revoke in [false, true] {
        let (mut plan, child) = copies::running_copy();
        if reminder {
            (plan, _) = due_reminder(plan, child.clone());
        } else {
            queue(&mut plan, &child, "Check this copy.");
            change(&mut plan, "pause-group");
        }
        plan.working.finishes(&child, 1);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        if revoke {
            clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
    }
}

#[test]
fn group_pause_keeps_an_interrupted_child_out_of_a_second_assignment() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let parent = plan.working.parent.clone();
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    change(&mut plan, "pause-group");
    plan.working.pair.harness.mark_exited(&child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    let next = with("fake", &json!({"continue_child":child}));
    let response = plan.working.passes_on(&parent, "sibling", &next);
    refused(&response, "This child is busy.");
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(plan.working.pair.count("tasks WHERE child_thread IS NOT NULL"), 1);
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    change(&mut plan, "resume-group");
    let accepted = receipt(&plan.working.passes_on(&parent, "after", &next));
    assert_eq!(accepted["tasks"][0]["child"], child);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
}

#[test]
fn group_pause_keeps_a_reminder_that_falls_due_after_the_interruption() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    set_reminder(&mut plan, &child);
    change(&mut plan, "pause-group");
    plan.working.pair.harness.mark_exited(&child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    let mut plan = waiting::again(plan);
    reminder_due(&mut plan, &child);
    interrupted_with_pending_input(plan, &child, "revoke", "waits WHERE pending IS NOT NULL");
}

#[test]
fn group_pause_holds_a_due_reminder_when_the_assigned_turn_crashes() {
    interrupted_reminder(false);
}

#[test]
fn group_pause_holds_a_due_reminder_when_the_assigned_turn_is_lost_at_restart() {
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
        interrupted_with_pending_input(plan, &child, outcome, "waits WHERE pending IS NOT NULL");
    }
}

fn paused_reminder() -> (Plan, String) {
    let (mut plan, child) = reminder_during_turn();
    plan.working.finishes(&child, 1);
    assert_eq!(plan.row(0)["state"], "working");
    (plan, child)
}

#[test]
fn group_pause_keeps_a_parked_reminders_assignment_through_a_restarted_access_choice() {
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
        plan.working.finishes(&child, 1);
        let mut plan = without_harness(plan);
        plan.rest();
        change(&mut plan, "resume-group");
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
fn group_pause_preserves_a_parked_reminders_project_during_reassignment() {
    for remove in [true, false] {
        let (mut plan, child) = reminder_with_sibling();
        change(&mut plan, "pause-group");
        reminder_due(&mut plan, &child);
        plan.working.finishes(&child, 1);
        assert_eq!(plan.row(0)["state"], "working");
        empty_catalog(&mut plan);
        change(&mut plan, "resume-group");
        plan.until("the task ends with its reminder parked", |p| {
            p.row(0)["state"] == "done"
        });
        assert_eq!(reminder_owner(&plan, &child), plan.ids[0]);
        change(&mut plan, "pause-group");
        continue_in_new_group(&mut plan, &child, remove);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        change(&mut plan, "resume-group");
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
fn group_pause_releases_a_reminders_place_when_the_harness_offers_no_models() {
    for revoke in [false, true] {
        let mut plan = limited(&[assign("fake"), asks("codex", "parent")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        let (mut plan, child) = due_reminder(plan, child);
        plan.working.finishes(&child, 1);
        empty_catalog(&mut plan);
        change(&mut plan, "resume-group");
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
fn group_pause_schedules_an_ending_when_a_resume_drain_finds_no_harness() {
    let (plan, _) = paused_queue(false);
    let mut plan = without_harness(plan);
    plan.rest();
    change(&mut plan, "resume-group");
    let pair = &mut plan.working.pair;
    pair.service.on_wake(&mut pair.log);
    if pair.count("tasks WHERE ended_at IS NULL") != 0 {
        assert_eq!(pair.service.poll_timeout_ms(), 0);
        pair.service.on_wake(&mut pair.log);
    }
    assert_eq!(plan.row(0)["state"], "done");
}

#[test]
fn group_pause_schedules_an_ending_after_a_reminder_finds_a_different_folder() {
    let (mut plan, _) = paused_reminder();
    plan.rest();
    let path = plan.working.pair.project.clone();
    std::fs::rename(&path, path.with_extension("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    change(&mut plan, "resume-group");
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
fn group_pause_releases_the_project_place_if_a_due_reminders_folder_was_replaced() {
    moved_reminder(false);
}

#[test]
fn group_pause_holds_a_parked_reminder_if_the_folder_changed_before_the_harness_returned() {
    moved_reminder(true);
}

fn moved_reminder(offline: bool) {
    let (mut plan, child) = paused_reminder();
    if offline {
        plan = without_harness(plan);
        plan.rest();
        change(&mut plan, "resume-group");
        plan.rest();
        assert_eq!(plan.row(0)["state"], "done");
        assert_eq!(plan.working.pair.count(PENDING_ASSIGNED_WAITS), 1);
    }
    let path = plan.working.pair.project.clone();
    std::fs::rename(&path, path.with_extension("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    if offline {
        plan = waiting::again(plan);
    } else {
        change(&mut plan, "resume-group");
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
fn group_pause_rechecks_a_reminder_parked_until_the_harness_returns() {
    parked_follow_up(paused_reminder, "waits WHERE pending IS NOT NULL");
}

#[test]
fn group_pause_rechecks_a_parked_message_when_the_harness_returns() {
    parked_follow_up(|| paused_queue(false), "queued WHERE state='queued'");
}

fn parked_follow_up(start: fn() -> (Plan, String), pending: &str) {
    for revoke in [false, true] {
        let (plan, child) = start();
        let mut plan = without_harness(plan);
        plan.rest();
        assert_eq!(plan.row(0)["state"], "working");
        change(&mut plan, "resume-group");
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
fn group_pause_does_not_keep_a_place_for_a_message_that_lost_its_caller_at_restart() {
    let (plan, _) = paused_queue(false);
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
fn group_pause_schedules_a_sibling_as_soon_as_the_due_reminder_is_delayed() {
    let mut plan = limited(&[assign("fake"), asks("codex", "parent")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    let (mut plan, child) = due_reminder(plan, child);
    plan.working.finishes(&child, 1);
    empty_catalog(&mut plan);
    change(&mut plan, "resume-group");
    check_scheduled(&mut plan);
    assert!(
        plan.child(1).is_some() || plan.working.pair.service.poll_timeout_ms() == 0,
        "timeout {}",
        plan.working.pair.service.poll_timeout_ms()
    );
    plan.open(1);
}

#[test]
fn group_pause_schedules_the_report_as_soon_as_a_reminder_is_held() {
    let (mut plan, _) = paused_reminder();
    plan.end_parent(1);
    let path = plan.working.pair.project.clone();
    std::fs::rename(&path, path.with_extension("original")).unwrap();
    std::fs::create_dir(&path).unwrap();
    change(&mut plan, "resume-group");
    check_scheduled(&mut plan);
    let pair = &plan.working.pair;
    assert!(
        pair.count("task_groups WHERE delivery='ready'") == 0 || pair.service.poll_timeout_ms() == 0,
        "timeout {}",
        pair.service.poll_timeout_ms()
    );
}

fn check_scheduled(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    let deadline = Instant::now() + LIMIT;
    while pair.count("tasks WHERE state='done'") == 0 {
        assert!(Instant::now() < deadline);
        pair.service.on_wake(&mut pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn ownership_a_saved_reminder_goes_only_to_its_authorized_assignment_once() {
    for revoke in [false, true] {
        let (plan, child) = paused_reminder();
        saved_input_after_restart(plan, &child, "waits WHERE pending IS NOT NULL", revoke);
    }
}

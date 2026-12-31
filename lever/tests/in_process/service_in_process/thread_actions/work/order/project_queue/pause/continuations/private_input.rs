use super::*;

#[test]
fn group_pause_preserves_a_deferred_input_when_the_assigned_prompt_ends() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    resume_deferred_input(plan, child, 1);
}

#[test]
fn group_pause_preserves_a_deferred_input_after_the_idle_harness_closes() {
    let (mut plan, child, _) = nested_group();
    plan.working.finishes(&child, 1);
    plan.working.follows_up(&child, 2);
    resume_deferred_input(plan, child, 2);
}

#[test]
fn group_pause_tells_the_parent_when_private_input_no_longer_holds_the_turn() {
    let mut plan = limited(&[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    input_card(&mut plan, &child);
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    plan.told.clear();
    detach_input(&mut plan);
    assert!(
        plan.told.iter().any(|task| task["id"] == plan.ids[0]
            && task["waiting"] == true
            && task["pause"]["state"] == "unsupported"),
        "{:?}",
        plan.told
    );
    plan.working.finishes(&child, 1);
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
}

fn input_card(plan: &mut Plan, child: &str) -> Value {
    plan.working
        .rows_from(child, "request_secret", json!({"label":"Example","reason":"Sign in"}))
        .0
}

fn submit_input(pair: &mut Pair, child: &str, card: &Value) -> TempDir {
    use std::os::unix::fs::PermissionsExt;

    let runtime = TempDir::mounted();
    std::fs::set_permissions(&runtime.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    pair.service.set_secret_runtime_dir_for_test(runtime.0.clone());
    let answer = json!({"op":"answer-secret","thread":child,"request":card["request"],"values":{"secret":"fixture"}});
    let submitted = by_person(pair, &answer);
    assert_eq!(submitted["reply"], "ok", "{submitted}");
    runtime
}

pub(super) fn deferred_input(plan: &mut Plan, child: &str) -> Value {
    let card = input_card(plan, child);
    detach_input(plan);
    card
}

fn detach_input(plan: &mut Plan) {
    let pair = &mut plan.working.pair;
    pair.service.age_confirmations_for_test(Duration::from_secs(201));
    let delayed = pair.service.on_wake(&mut pair.log);
    assert!(
        delayed
            .replies
            .iter()
            .any(|r| r.peer_id == TOOL && r.message["ok"] == true)
    );
    pair.service.on_peer_gone(TOOL);
    plan.told.extend(branches::task_rows(delayed.broadcasts));
}

#[test]
fn group_pause_keeps_an_interrupted_assignment_recoverable_with_a_deferred_input() {
    crash_with_input(true);
}

#[test]
fn a_deferred_input_does_not_delay_reporting_a_crashed_assignment() {
    crash_with_input(false);
}

fn crash_with_input(paused: bool) {
    let mut plan = limited(&[assign("fake"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    let card = deferred_input(&mut plan, &child);
    if paused {
        change(&mut plan, "pause-group");
    }
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the assigned turn was interrupted", |p| {
        p.working.turn_state(&child, 1) == "interrupted"
    });
    plan.rest();
    let late = json!({"op":"answer-secret","thread":child,"request":card["request"],"values":null});
    assert_eq!(by_person(&mut plan.working.pair, &late)["code"], "no-request");
    if paused {
        assert!(plan.child(1).is_none());
        change(&mut plan, "resume-group");
    }
    let row = plan.row(0);
    assert_eq!(row["state"], "interrupted", "{row}");
    assert!(row["recovery"].is_object(), "{row}");
    plan.open(1);
    assert_eq!(plan.row(0)["state"], "interrupted");
}

fn resume_deferred_input(mut plan: Plan, child: String, turn: u64) {
    let card = deferred_input(&mut plan, &child);
    if turn == 1 {
        change(&mut plan, "pause-group");
        let active = plan.row(0);
        assert_eq!(active["waiting"], true, "{active}");
        assert_eq!(active["pause"]["state"], "unsupported", "{active}");
    }
    plan.working.finishes(&child, turn);
    if turn == 2 {
        change(&mut plan, "pause-group");
    }
    let row = plan.row(0);
    assert_eq!(row["pause"]["state"], "waiting", "{row}");
    plan.rest();
    let pair = &mut plan.working.pair;
    pair.service
        .advance_quiet_for_test(&child, Duration::from_secs(600))
        .unwrap();
    pair.service.on_wake(&mut pair.log);
    assert!(pair.service.advance_quiet_for_test(&child, Duration::ZERO).is_none());
    let answer = json!({"op":"answer-secret","thread":child,"request":card["request"],"values":null});
    assert_eq!(by_person(pair, &answer)["code"], "refused");
    let project = clear_project(&plan);
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    assert_eq!(by_person(&mut plan.working.pair, &answer)["code"], "refused");
    restore_project(&plan, &project);
    change(&mut plan, "resume-group");
    plan.rest();
    assert_eq!(plan.row(0)["state"], "working");
    assert_eq!(by_person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(by_person(&mut plan.working.pair, &answer)["code"], "no-request");
    if turn == 1 {
        plan.until("the original answer is complete", |p| p.row(0)["state"] == "done");
    }
}

#[test]
fn group_pause_can_resume_private_input_without_a_registered_project() {
    private_follow_up(PrivateDelivery::OutsideProjects);
}

#[test]
fn group_pause_can_resume_private_input_in_the_same_project() {
    private_follow_up(PrivateDelivery::SameProject);
}

#[test]
fn group_pause_cannot_deliver_private_input_after_the_parent_leaves_the_project() {
    private_follow_up(PrivateDelivery::RevokedBeforePrompt);
}

#[test]
fn group_pause_rechecks_a_submitted_input_that_waited_for_a_turn() {
    private_follow_up(PrivateDelivery::RevokedBeforeTurn);
}

#[test]
fn group_pause_can_resume_private_input_after_an_unrelated_project_is_removed() {
    private_follow_up(PrivateDelivery::UnrelatedProjectRemoved);
}

#[test]
fn group_pause_promoting_a_private_input_turn_discards_its_old_folder_check() {
    private_follow_up(PrivateDelivery::PromotedDuringCheck);
}

enum PrivateDelivery {
    OutsideProjects,
    UnrelatedProjectRemoved,
    PromotedDuringCheck,
    SameProject,
    RevokedBeforeTurn,
    RevokedBeforePrompt,
}

fn private_follow_up(delivery: PrivateDelivery) {
    let revoke = matches!(
        delivery,
        PrivateDelivery::RevokedBeforeTurn | PrivateDelivery::RevokedBeforePrompt
    );
    let claimed = !matches!(delivery, PrivateDelivery::RevokedBeforeTurn);
    let mut working = parent_on(HarnessKind::OpenCode, FULL);
    if matches!(
        delivery,
        PrivateDelivery::OutsideProjects | PrivateDelivery::UnrelatedProjectRemoved
    ) {
        working
            .pair
            .db
            .execute_batch(
                "UPDATE threads SET project_id=NULL,project_choices=NULL,project_state='matched';
                 DELETE FROM project_folders; DELETE FROM projects;",
            )
            .unwrap();
        if matches!(delivery, PrivateDelivery::UnrelatedProjectRemoved) {
            let art = working.pair._dir.0.join("Art");
            let opened = by_person(
                &mut working.pair,
                &json!({"op":"open-project","path":art,"create":true}),
            );
            assert_eq!(opened["reply"], "project-saved", "{opened}");
        } else {
            offer_model(&mut working.pair, "fake", MODEL);
        }
    }
    let mut plan = Plan::on(working, "group", &[assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    plan.working.child_of(&middle, "index", &assign("fake"));
    let card = deferred_input(&mut plan, &middle);
    plan.working.finishes(&middle, 1);
    let pair = &mut plan.working.pair;
    pair.service
        .advance_quiet_for_test(&middle, Duration::from_secs(600))
        .unwrap();
    pair.service.on_wake(&mut pair.log);
    assert!(pair.service.advance_quiet_for_test(&middle, Duration::ZERO).is_none());
    let _runtime = submit_input(pair, &middle, &card);
    let starts = |plan: &mut Plan| {
        plan.until("the private input starts a turn", |p| {
            let answer = p.working.text(
                "SELECT answer FROM requests WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
                &middle,
            );
            assert_eq!(answer, "submitted");
            p.working
                .pair
                .count("turns WHERE turn_number=2 AND origin='private-input' AND state='working'")
                == 1
        });
    };
    if claimed {
        starts(&mut plan);
    }
    change(&mut plan, "pause-group");
    if revoke {
        clear_project(&plan);
    }
    if matches!(delivery, PrivateDelivery::UnrelatedProjectRemoved) {
        plan.working
            .pair
            .db
            .execute_batch("DELETE FROM project_folders; DELETE FROM projects;")
            .unwrap();
    }
    if claimed {
        open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
    }
    plan.rest();
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    change(&mut plan, "resume-group");
    if matches!(delivery, PrivateDelivery::PromotedDuringCheck) {
        promote_during_folder_check(&mut plan);
    }
    if !claimed {
        starts(&mut plan);
        open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
    }
    let sent = plan.working.prompt_in(&middle, 2).is_some();
    assert_eq!(
        sent,
        !revoke,
        "{}",
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &middle)
    );
    assert_eq!(follow_up_prompts(&plan, &middle), usize::from(!revoke));
}

#[test]
fn group_pause_preserves_a_deferred_card_alongside_a_later_access_choice() {
    let (mut plan, middle, _) = nested_group_on(HarnessKind::ClaudeCode);
    plan.working.finishes(&middle, 1);
    let follow = json!({"op":"send","thread":middle,"text":"Chapter two","mode":"auto"});
    assert_eq!(person(&mut plan.working.pair, &follow)["turn"], 2);
    plan.working.prompt_in(&middle, 2).unwrap();
    let card = deferred_input(&mut plan, &middle);
    plan.working.finishes(&middle, 2);
    plan.working.pair.harness.set_session_mode(&middle, FULL);
    let send = json!({"op":"send","thread":middle,"text":"Another check","mode":"auto"});
    let sent = person(&mut plan.working.pair, &send);
    assert_eq!(sent["turn"], 3, "{sent}");
    plan.until("the follow-up waits for Auto", |p| {
        p.working
            .pair
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SetSessionMode { thread_id, turn: Some(3), .. } if thread_id == &middle))
    });
    let pair = &mut plan.working.pair;
    pair.harness.set_session_mode(&middle, FULL);
    pair.harness.push_event(HarnessEvent::ModeSetFailed {
        thread_id: middle.clone(),
        turn: Some(3),
        message: "Auto is unavailable.".into(),
    });
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(pair.count("requests WHERE state='waiting'"), 2);
    change(&mut plan, "pause-group");
    change(&mut plan, "resume-group");
    let cancel = json!({"op":"answer-secret","thread":middle,"request":card["request"],"values":null});
    assert_eq!(by_person(&mut plan.working.pair, &cancel)["reply"], "ok");
}

#[test]
fn group_pause_keeps_an_earlier_private_card_when_the_next_turn_crashes() {
    earlier_card_survives_crash(true);
}

#[test]
fn group_pause_can_resume_an_earlier_private_card_after_a_later_crash() {
    earlier_card_survives_crash(false);
}

fn earlier_card_survives_crash(pause_first: bool) {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    let card = deferred_input(&mut plan, &middle);
    plan.working.finishes(&middle, 2);
    plan.working.follows_up(&middle, 3);
    if pause_first {
        change(&mut plan, "pause-group");
    }
    plan.working.pair.harness.mark_exited(&middle);
    plan.until("the later follow-up was interrupted", |p| {
        p.working.turn_state(&middle, 3) == "interrupted"
    });
    if !pause_first {
        change(&mut plan, "pause-group");
    }
    plan.rest();
    assert_eq!(
        plan.working
            .pair
            .count("requests WHERE state='waiting' AND turn_number=2"),
        1
    );
    let answer = json!({"op":"answer-secret","thread":middle,"request":card["request"],"values":null});
    assert_eq!(by_person(&mut plan.working.pair, &answer)["code"], "refused");
    let project = clear_project(&plan);
    assert_eq!(control(&mut plan, "resume-group")["code"], "refused");
    restore_project(&plan, &project);
    change(&mut plan, "resume-group");
    assert_eq!(by_person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(by_person(&mut plan.working.pair, &answer)["code"], "no-request");
    plan.rest();
    assert_eq!(plan.working.turn_state(&middle, 3), "interrupted");
    assert_eq!(
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| {
                matches!(call, RecordedCall::SendPrompt { thread_id, turn: 3, .. } if thread_id == &middle)
            })
            .count(),
        1
    );
}

#[test]
fn group_pause_delivers_a_submitted_input_once_after_a_running_turn() {
    pending_steer(false, false);
}

#[test]
fn group_pause_cannot_steer_a_submitted_input_into_a_revoked_project() {
    pending_steer(true, false);
}

#[test]
fn group_pause_keeps_a_submitted_input_attached_when_its_prompt_ends() {
    pending_steer(false, true);
}

#[test]
fn group_pause_cannot_drop_a_submitted_inputs_project_check_when_its_prompt_ends() {
    pending_steer(true, true);
}

fn pending_steer(revoke: bool, finish_paused: bool) {
    let mut plan = limited(&[assign("fake")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    let card = deferred_input(&mut plan, &middle);
    let _runtime = submit_input(&mut plan.working.pair, &middle, &card);
    let steers = |plan: &Plan| {
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::Steer { thread_id, .. } if thread_id == &middle))
            .count()
    };
    change(&mut plan, "pause-group");
    if revoke {
        clear_project(&plan);
    }
    if finish_paused {
        plan.working.finishes(&middle, 1);
    }
    plan.rest();
    assert_eq!(steers(&plan), 0);
    assert_eq!(follow_up_prompts(&plan, &middle), 0);
    assert_eq!(plan.row(0)["state"], "working");
    change(&mut plan, "resume-group");
    plan.rest();
    assert_eq!(steers(&plan), 0);
    if !finish_paused {
        plan.working.finishes(&middle, 1);
    }
    assert_eq!(plan.working.prompt_in(&middle, 2).is_some(), !revoke);
    assert_eq!(follow_up_prompts(&plan, &middle), usize::from(!revoke));
    assert_eq!(steers(&plan), 0);
}

#[test]
fn group_pause_finishes_when_restart_withdraws_the_only_private_input() {
    for (state, result) in [("submitted", "restarted"), ("delivering", "uncertain")] {
        let mut plan = limited(&[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        let card = deferred_input(&mut plan, &child);
        change(&mut plan, "pause-group");
        plan.working.finishes(&child, 1);
        let pair = plan.working.pair;
        let request = card["request"].as_str().unwrap();
        drop(pair.service);
        assert_eq!(
            pair.db
                .execute(
                    "UPDATE requests SET state='answered',answer=?1 WHERE id=?2",
                    [state, request]
                )
                .unwrap(),
            1
        );
        let store = Store::open(std::path::Path::new(pair.db.path().unwrap()), unix_now()).unwrap();
        let outcome: String = pair
            .db
            .query_row("SELECT answer FROM requests WHERE id=?1", [request], |row| row.get(0))
            .unwrap();
        assert_eq!(outcome, result);
        let closed: bool = pair.db.query_row("SELECT t.ended_at IS NOT NULL AND t.state='done' AND t.ended_at=c.ended_at
                FROM tasks t JOIN turns c ON t.child_thread=c.thread_id AND t.child_turn=c.turn_number WHERE t.child_thread=?1", [&child], |row| row.get(0)).unwrap();
        assert!(closed);
        store.close().unwrap();
    }
}

#[test]
fn group_pause_rechecks_a_submitted_input_when_the_assigned_turn_was_interrupted() {
    for revoke in [true, false] {
        let mut plan = limited(&[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        let card = deferred_input(&mut plan, &child);
        let _runtime = submit_input(&mut plan.working.pair, &child, &card);
        change(&mut plan, "pause-group");
        plan.working.pair.harness.mark_exited(&child);
        plan.until("the assigned turn was interrupted", |p| {
            p.row(0)["state"] == "interrupted"
        });
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        if revoke {
            clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        assert_eq!(
            plan.working.prompt_in(&child, 2).is_some(),
            !revoke,
            "{}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=2", &child)
        );
        plan.rest();
        assert_eq!(follow_up_prompts(&plan, &child), usize::from(!revoke));
        assert_eq!(plan.row(0)["state"], "interrupted");
    }
}

#[test]
fn group_pause_leaves_the_persons_private_input_between_reports_alone() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let card = deferred_input(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    let _runtime = submit_input(&mut plan.working.pair, &middle, &card);
    change(&mut plan, "pause-group");
    interrupt_report(&mut plan, &middle);
    resume_personal_turn(&mut plan, &middle, false);
}

#[test]
fn group_pause_steers_submitted_private_input_to_the_later_personal_turn() {
    let (mut plan, child) = activity::personal_turn_beside_command();
    let card = deferred_input(&mut plan, &child);
    change(&mut plan, "pause-group");
    let _runtime = submit_input(&mut plan.working.pair, &child, &card);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 3), "working");
    assert_eq!(
        plan.working
            .pair
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, RecordedCall::Steer { thread_id, .. } if thread_id == &child))
            .count(),
        1
    );
    assert_eq!(plan.row(0)["pause"]["state"], "finishing");
}

fn submitted_after_reply(interrupted: bool) -> (Plan, String, TempDir) {
    let (mut plan, child) = if interrupted {
        activity::sending_desktop_reply()
    } else {
        let (mut plan, child) = activity::resuming_desktop_answer(false);
        assert!(plan.working.prompt_in(&child, 2).is_some());
        (plan, child)
    };
    let card = deferred_input(&mut plan, &child);
    let runtime = submit_input(&mut plan.working.pair, &child, &card);
    change(&mut plan, "pause-group");
    plan.working.finishes(&child, 2);
    plan.rest();
    assert_eq!(
        plan.working
            .pair
            .count("requests WHERE turn_number=2 AND answer='submitted'"),
        1
    );
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
    (plan, child, runtime)
}

#[test]
fn group_pause_stopping_a_finished_reply_retires_its_submitted_input() {
    stop_submitted_input(true, false);
}

#[test]
fn group_pause_stopping_a_completed_assignment_retires_its_submitted_input() {
    stop_submitted_input(false, false);
}

#[test]
fn group_pause_stopping_the_parent_turn_retires_a_finished_replys_submitted_input() {
    stop_submitted_input(false, true);
}

fn stop_submitted_input(interrupted: bool, parent: bool) {
    let (mut plan, _, _runtime) = submitted_after_reply(interrupted);
    if parent {
        let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    } else {
        change(&mut plan, "stop-group");
    }
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
    assert_eq!(
        plan.working
            .pair
            .count("requests WHERE turn_number=2 AND answer='stopped'"),
        1
    );
}

#[test]
fn group_pause_rechecks_a_completed_assignments_submitted_follow_up() {
    let (mut plan, child, _runtime) = submitted_after_reply(false);
    clear_project(&plan);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 3).is_none());
    assert_eq!(plan.working.turn_state(&child, 3), "failed");
}

#[test]
fn group_pause_reaches_a_completed_assignments_private_follow_up() {
    let (mut plan, child, _runtime) = submitted_after_reply(false);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 3).is_some());
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
    plan.working.pair.harness.take_calls();
    change(&mut plan, "stop-group");
    assert!(plan.working.told_to_stop(&child));
    plan.working.stops(&child, 3);
}

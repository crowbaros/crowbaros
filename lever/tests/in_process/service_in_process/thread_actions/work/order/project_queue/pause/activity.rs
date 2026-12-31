use super::*;
use crate::common::fake_root_helper::{Answer, FakeRootHelper};

mod ownership;
mod recovery;

fn unavailable() -> Answer {
    Answer::Fail {
        message: "Unavailable.".into(),
        nothing_applied: false,
    }
}

#[test]
fn group_pause_keeps_a_running_operation_visible_beside_a_waiting_request() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "working"));
    pair.service.on_harness_readable(&mut pair.log);
    let answer = ask(&mut plan, 0);
    change(&mut plan, "pause-group");
    let active = plan.row(0);
    assert_eq!(active["waiting"], true, "{active}");
    assert_eq!(active["pause"]["state"], "finishing", "{active}");
    let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(active).unwrap();
    assert_eq!(
        row.pause_status(),
        Some("Finishing an operation · Resume the group to answer")
    );
    assert_eq!(person(&mut plan.working.pair, &answer)["code"], "refused");
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "done"));
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(plan.row(0)["pause"]["state"], "waiting");
    change(&mut plan, "resume-group");
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn group_pause_shows_a_command_that_continues_after_the_prompt_ends() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness
        .push_events([moved_command(&child, "working"), moved_command(&child, "background")]);
    pair.service.on_harness_readable(&mut pair.log);
    plan.working.finishes(&child, 1);
    change(&mut plan, "pause-group");
    let row = plan.row(0);
    assert_eq!(row["state"], "working", "{row}");
    assert_eq!(row["pause"]["state"], "finishing", "{row}");
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "done"));
    pair.service.on_harness_readable(&mut pair.log);
    plan.until("the task finishes but its result still waits", |p| {
        p.row(0)["state"] == "done"
    });
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
}

#[test]
fn group_pause_cannot_treat_an_interrupted_operation_as_still_running_after_restart() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "working"));
    pair.service.on_harness_readable(&mut pair.log);
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "finishing");
    let mut plan = waiting::again(plan);
    let row = plan.row(0);
    assert_eq!(row["state"], "interrupted", "{row}");
    assert_eq!(row["pause"]["state"], "paused", "{row}");
    change(&mut plan, "resume-group");
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert!(
        !plan
            .working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn group_pause_shows_a_helpers_operation_when_it_starts_and_ends() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    plan.working.pair.harness.push_event(task_helper(&child, "working"));
    plan.rest();
    change(&mut plan, "pause-group");
    for (state, pause) in [("working", "finishing"), ("done", "unsupported")] {
        plan.told.clear();
        plan.working.pair.harness.push_event(HarnessEvent::SubagentAct {
            thread_id: child.clone(),
            harness_subagent_id: "helper".into(),
            subagent_title: None,
            harness_call_id: "index".into(),
            kind: Some("read".into()),
            title: Some("Read the index".into()),
            state: Some(state.into()),
            detail: None,
        });
        plan.rest();
        let row = plan.row(0);
        assert_eq!(row["pause"]["state"], pause, "{row}");
        assert!(
            plan.told
                .iter()
                .any(|t| t["id"] == row["id"] && t["pause"]["state"] == pause)
        );
    }
}

#[test]
fn group_pause_ignores_an_interrupted_follow_ups_operation_after_restart() {
    ended_operation(true);
}

#[test]
fn group_pause_ignores_a_finished_follow_ups_operation() {
    ended_operation(false);
}

fn ended_operation(restart: bool) {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    plan.working.pair.harness.push_event(moved_command(&middle, "working"));
    plan.rest();
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "finishing");
    if restart {
        plan = waiting::again(plan);
        assert_eq!(plan.working.turn_state(&middle, 2), "interrupted");
    } else {
        plan.working.finishes(&middle, 2);
    }
    let row = plan.row(0);
    assert_eq!(row["state"], "working", "{row}");
    assert_eq!(row["pause"]["state"], "paused", "{row}");
}

#[test]
fn group_pause_updates_the_parent_when_a_helper_begins_and_ends_after_a_turn() {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    for (state, pause) in [("working", "unsupported"), ("done", "paused")] {
        plan.told.clear();
        plan.working.pair.harness.push_event(task_helper(&middle, state));
        plan.rest();
        let row = plan.row(0);
        assert_eq!(row["pause"]["state"], pause, "{row}");
        assert!(
            plan.told
                .iter()
                .any(|t| t["id"] == row["id"] && t["pause"]["state"] == pause),
            "{pause} {:?}",
            plan.told
        );
    }
}

#[test]
fn group_pause_updates_the_parent_when_an_earlier_helper_finishes() {
    let (mut plan, middle, _) = nested_group();
    plan.working.pair.harness.push_event(task_helper(&middle, "working"));
    plan.working.finishes(&middle, 1);
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "unsupported");
    plan.told.clear();
    plan.working.pair.harness.push_event(task_helper(&middle, "done"));
    plan.rest();
    let row = plan.row(0);
    assert_eq!(row["pause"]["state"], "paused", "{row}");
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == row["id"] && t["pause"]["state"] == "paused"),
        "{:?}",
        plan.told
    );
}

fn parked_desktop_ask() -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let answer = park_desktop_ask(&mut plan, &child);
    change(&mut plan, "pause-group");
    (plan, child, answer)
}

fn park_desktop_ask(plan: &mut Plan, child: &str) -> std::sync::mpsc::Sender<Answer> {
    let pair = &mut plan.working.pair;
    let (answer, hold) = std::sync::mpsc::channel();
    let mut replies = Some(hold);
    let root = FakeRootHelper::spawn(&pair._dir.0.join("approval.sock"), move |_| {
        Answer::Hold(replies.take().unwrap())
    });
    pair.service.set_root_helper_socket(root.path.clone());
    let (auth, session) = mcp_credentials(&pair.harness, child);
    let call = json!({"op":"mcp-call","tool":"run_as_root","auth":auth,"session":session,
        "arguments":{"argv":["example"]}});
    let outcome = pair.service.handle_request(81, false, true, &call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    root.wait_for_requests(1);
    pair.service.expire_root_asks_in_turn_for_test();
    pair.service.on_wake(&mut pair.log);
    answer
}

#[test]
fn group_pause_shows_a_finishing_desktop_operation_after_the_assignment_is_interrupted() {
    let (mut plan, child, answer) = parked_desktop_ask();
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the harness exits", |p| p.row(0)["state"] == "interrupted");
    let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    plan.told.clear();
    finish.send(unavailable()).unwrap();
    assert_eq!(row.pause_status(), Some("Interrupted · Finishing an operation"));
    assert_eq!(
        crowbar_protocol::lever::TaskSummary::group_status(&[row]),
        Some("New starts paused")
    );
    plan.until("the outcome reaches Lever", |p| p.working.pair.count("queued") == 1);
    plan.rest();
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    assert!(
        plan.told
            .iter()
            .any(|task| task["id"] == plan.ids[0] && task["pause"]["state"] == "paused")
    );
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_keeps_a_desktop_question_across_a_finished_report() {
    desktop_at_report(false, false);
}

#[test]
fn group_pause_keeps_a_desktop_question_across_an_interrupted_report() {
    desktop_at_report(true, false);
}

#[test]
fn group_pause_keeps_a_desktop_question_across_a_report_lost_at_restart() {
    desktop_at_report(true, true);
}

fn desktop_at_report(interrupted: bool, restart: bool) {
    for outcome in ["revoke", "resume", "stop"] {
        let (mut plan, middle, child) = nested_group();
        let answer = park_desktop_ask(&mut plan, &middle);
        plan.working.finishes(&middle, 1);
        plan.working.finishes(&child, 1);
        assert!(plan.working.prompt_in(&middle, 2).is_some());
        assert_eq!(plan.row(0)["child"]["turn"], 2);
        change(&mut plan, "pause-group");
        if restart {
            plan = waiting::again(plan);
        } else if interrupted {
            plan.working.pair.harness.mark_exited(&middle);
        } else {
            plan.working.finishes(&middle, 2);
        }
        plan.rest();
        if outcome == "stop" {
            change(&mut plan, "stop-group");
            let _ = answer.send(Answer::No);
            plan.rest();
            assert_eq!(plan.working.pair.count("root_asks"), 0);
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
            continue;
        }
        let _helper = if restart {
            let pair = &mut plan.working.pair;
            let root = FakeRootHelper::spawn(&pair._dir.0.join("other.sock"), |_| Answer::No);
            pair.service.set_root_helper_socket(root.path.clone());
            Some(root)
        } else {
            answer.send(Answer::No).unwrap();
            None
        };
        plan.until("the desktop replies", |p| p.working.pair.count("root_asks") == 0);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        if outcome == "revoke" {
            continuations::clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        if interrupted {
            let pair = &mut plan.working.pair;
            drive_harness_start(&mut pair.service, &mut pair.log, &middle);
            open_on(&mut plan.working, &middle, &middle, FULL, MODEL);
        }
        assert_eq!(
            plan.working.prompt_in(&middle, 3).is_some(),
            outcome == "resume",
            "{}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &middle)
        );
    }
}

#[test]
fn group_pause_checks_a_new_desktop_answer_against_its_own_assignment() {
    reassigned_question(true);
}

#[test]
fn group_pause_checks_a_new_desktop_answer_without_a_second_pause() {
    reassigned_question(false);
}

fn reassigned_question(pause_again: bool) {
    for remove in [true, false] {
        let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        change(&mut plan, "pause-group");
        plan.working.pair.harness.mark_exited(&child);
        plan.until("the assignment was interrupted", |p| p.row(0)["state"] == "interrupted");
        change(&mut plan, "resume-group");
        plan.ids[0] = continue_in_new_group(&mut plan, &child, remove);
        plan.working.opens(&child, 2, MODEL);
        let answer = park_desktop_ask(&mut plan, &child);
        if pause_again {
            change(&mut plan, "pause-group");
        }
        plan.working.finishes(&child, 2);
        answer.send(Answer::No).unwrap();
        plan.until("the answer reaches Lever", |p| p.working.pair.count("root_asks") == 0);
        plan.rest();
        if pause_again {
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
            change(&mut plan, "resume-group");
        }
        assert!(
            plan.working.prompt_in(&child, 3).is_some(),
            "{}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &child)
        );
    }
}

#[test]
fn group_pause_leaves_an_existing_desktop_question_at_the_desktop() {
    let (mut plan, _, answer) = parked_desktop_ask();
    let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    answer.send(Answer::No).unwrap();
    assert_eq!(
        row.pause_status(),
        Some("This turn can’t pause · Answer on the desktop")
    );
}

#[test]
fn group_pause_stop_withdraws_a_parked_desktop_question_after_the_prompt_ends() {
    let (mut plan, child, answer) = parked_desktop_ask();
    plan.working.finishes(&child, 1);
    plan.rest();
    change(&mut plan, "stop-group");
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_holds_a_late_desktop_answer_after_the_prompt_ends() {
    paused_desktop_answer(false, false);
}

#[test]
fn group_pause_rechecks_the_project_before_delivering_a_desktop_answer() {
    paused_desktop_answer(false, true);
}

#[test]
fn group_pause_holds_a_late_desktop_outcome_after_the_prompt_ends() {
    paused_desktop_answer(true, false);
}

fn paused_desktop_answer(running: bool, revoke: bool) {
    let (mut plan, child, answer) = parked_desktop_ask();
    let answer = if running {
        let (finish, active) = std::sync::mpsc::channel();
        answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
        plan.until("the simulated operation starts", |p| {
            p.working.pair.count("root_asks") == 0
        });
        finish
    } else {
        answer
    };
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(
        plan.row(0)["pause"]["state"],
        if running { "finishing" } else { "desktop" }
    );
    answer.send(if running { unavailable() } else { Answer::No }).unwrap();
    plan.until("the answer reaches Lever", |p| p.working.pair.count("queued") > 0);
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    if revoke {
        continuations::clear_project(&plan);
    }
    change(&mut plan, "resume-group");
    assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
    assert_eq!(
        plan.working.turn_state(&child, 2),
        if revoke { "failed" } else { "working" }
    );
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
}

#[test]
fn group_pause_stop_after_an_interruption_withdraws_the_desktop_question() {
    let (mut plan, child, answer) = parked_desktop_ask();
    plan.working.pair.harness.mark_exited(&child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    change(&mut plan, "stop-group");
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(plan.row(0)["state"], "interrupted");
}

#[test]
fn group_pause_holds_a_desktop_answer_when_the_assigned_turn_crashes() {
    interrupted_desktop(false);
}

#[test]
fn group_pause_holds_a_desktop_answer_when_the_assigned_turn_is_lost_at_restart() {
    interrupted_desktop(true);
}

fn interrupted_desktop(restart: bool) {
    for outcome in ["resume", "revoke", "stop"] {
        let (mut plan, child, answer) = parked_desktop_ask();
        if restart {
            plan = waiting::again(plan);
            let pair = &mut plan.working.pair;
            let root = FakeRootHelper::spawn(&pair._dir.0.join("other.sock"), |_| Answer::No);
            pair.service.set_root_helper_socket(root.path.clone());
            plan.until("the desktop returns its answer", |p| {
                p.working.pair.count("root_asks") == 0
            });
        } else {
            plan.working.pair.harness.mark_exited(&child);
            plan.rest();
            answer.send(Answer::No).unwrap();
            plan.until("the desktop returns its answer", |p| {
                p.working.pair.count("root_asks") == 0
            });
        }
        interrupted_with_pending_input(plan, &child, outcome, "queued WHERE state='queued'");
    }
}

#[test]
fn recovery_checks_a_delegates_access_before_submitting_a_parked_desktop_question() {
    for missing_harness in [false, true] {
        let (plan, child, _answer) = desktop_before_pause(false);
        let mut plan = if missing_harness {
            continuations::without_harness(plan)
        } else {
            continuations::clear_project(&plan);
            waiting::again(plan)
        };
        let socket = plan.working.pair._dir.0.join("other.sock");
        let helper = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        helper.set_nonblocking(true).unwrap();
        plan.working.pair.service.set_root_helper_socket(socket.clone());
        plan.wake();
        assert_eq!(helper.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(plan.working.pair.count("root_asks"), 0);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
        let mut plan = waiting::again(plan);
        plan.working.pair.service.set_root_helper_socket(socket);
        plan.rest();
        assert_eq!(helper.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    }
}

#[test]
fn recovery_rechecks_a_parked_question_when_its_assignment_can_be_read_again() {
    for (table, after_check) in [
        ("task_input_turns", false),
        ("thread_sides", false),
        ("project_folders", true),
        ("shared_copy_folders", true),
    ] {
        for revoke in [false, true] {
            let (plan, _, _answer) = desktop_before_pause(false);
            let mut plan = waiting::again(plan);
            let pair = &mut plan.working.pair;
            let socket = pair._dir.0.join("check.sock");
            let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            pair.service.set_root_helper_socket(socket);
            let release = after_check.then(|| pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap());
            pair.db
                .execute_batch(&format!("ALTER TABLE {table} RENAME TO unavailable"))
                .unwrap();
            if let Some(release) = release {
                release(&mut pair.service);
                plan.rest();
            } else {
                plan.wake();
            }
            assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
            assert_eq!(plan.working.pair.count("root_asks"), 1);
            plan.working
                .pair
                .db
                .execute_batch(&format!("ALTER TABLE unavailable RENAME TO {table}"))
                .unwrap();
            if revoke {
                continuations::clear_project(&plan);
            }
            let pair = &mut plan.working.pair;
            let helper = FakeRootHelper::spawn(&pair._dir.0.join("ready.sock"), |_| Answer::No);
            pair.service.set_root_helper_socket(helper.path.clone());
            retry_desktop_question(&mut plan, &helper, revoke);
        }
    }
}

#[test]
fn recovery_keeps_a_desktop_question_until_the_parent_harness_settings_can_be_read() {
    let (plan, _, _answer) = desktop_before_pause(false);
    let file = plan.working.pair._dir.0.join("lever.json");
    std::fs::write(&file, "{").unwrap();
    let mut plan = plan.restart(|store, harness, fulcrum, dir, log| {
        let settings = crowbar_lever::settings::SettingsManager::from_file(file.clone());
        let keyring = crowbar_lever::keyring::MemoryKeyring::unlocked();
        let mut service = waiting::serve_two(store, harness, fulcrum, dir, settings, &keyring);
        catalog::settle_instances(&mut service, log);
        service
    });
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    plan.wake();
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    assert!(helper.requests().is_empty());
    let settings = json!({"instances":[{"id":"fake","name":"Fake","kind":"opencode","program":"fake-harness"}]});
    std::fs::write(&file, settings.to_string()).unwrap();
    let pair = &mut plan.working.pair;
    pair.service.on_settings_changed(&mut pair.log);
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    retry_desktop_question(&mut plan, &helper, false);
}

#[test]
fn recovery_keeps_a_desktop_question_while_the_parent_can_cancel_a_move() {
    let (plan, _, _answer) = desktop_before_pause(false);
    let mut plan = waiting::again(plan);
    let parent = plan.working.parent.clone();
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    let release = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    let stage = json!({"op":"set-model","thread":parent,"instance":"opencode","model":"opencode/sample-free"});
    assert_eq!(by_person(pair, &stage)["reply"], "model-set");
    release(&mut pair.service);
    crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    pair.service.on_wake(&mut pair.log);
    assert_eq!(pair.count("root_asks"), 1);
    assert!(helper.requests().is_empty());
    let cancel = json!({"op":"set-model","thread":parent,"instance":"fake","model":MODEL});
    let reply = by_person(pair, &cancel);
    assert_eq!(reply["reply"], "model-set", "{reply}");
    retry_desktop_question(&mut plan, &helper, false);
}

#[test]
fn recovery_keeps_a_desktop_question_while_its_parent_starts_a_turn() {
    parent_during_desktop_check(false);
}

#[test]
fn recovery_keeps_a_desktop_question_when_a_later_parent_stop_cannot_be_saved() {
    parent_during_desktop_check(true);
}

fn parent_during_desktop_check(stopping: bool) {
    let (plan, _, _answer) = desktop_before_pause(false);
    let mut plan = waiting::again(plan);
    let parent = plan.working.parent.clone();
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("ready.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    let release = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    let sent = json!({"op":"send","thread":parent,"text":"How is it going?"});
    assert_eq!(person(pair, &sent)["reply"], "sent");
    plan.until("the parent starts its next turn", |p| {
        p.working.pair.count("turns WHERE state='working'") > 0
    });
    if stopping {
        open_on(&mut plan.working, &parent, "main", FULL, MODEL);
        assert!(plan.working.prompt_in(&parent, 2).is_some());
        let pair = &mut plan.working.pair;
        pair.db
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
              BEGIN SELECT RAISE(ABORT,'full'); END",
            )
            .unwrap();
        let stop = json!({"op":"stop","thread":parent,"turn":2});
        let reply = by_person(pair, &stop);
        assert_eq!(reply["code"], "storage-error", "{reply}");
    }
    release(&mut plan.working.pair.service);
    plan.rest();
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    assert!(helper.requests().is_empty());
    if stopping {
        plan.working.pair.db.execute_batch("DROP TRIGGER full").unwrap();
        plan.working.stops(&parent, 2);
    } else {
        open_on(&mut plan.working, &parent, "main", FULL, MODEL);
    }
    retry_desktop_question(&mut plan, &helper, false);
}

#[test]
fn recovery_keeps_a_desktop_question_while_a_rule_folder_is_unavailable() {
    let (plan, _, _answer) = desktop_before_pause(false);
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    let other = pair._dir.0.join("other");
    let away = pair._dir.0.join("away");
    std::fs::create_dir(&other).unwrap();
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":other,"allowed":["codex"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("ready.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    std::fs::rename(&other, &away).unwrap();
    pair.service.retry_parked_questions_for_test();
    plan.rest();
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    assert!(helper.requests().is_empty());
    std::fs::rename(&away, &other).unwrap();
    retry_desktop_question(&mut plan, &helper, false);
}

fn retry_desktop_question(plan: &mut Plan, helper: &FakeRootHelper, revoke: bool) {
    plan.working.pair.service.retry_parked_questions_for_test();
    plan.until("the question is settled", |p| p.working.pair.count("root_asks") == 0);
    plan.working.pair.service.retry_parked_questions_for_test();
    plan.rest();
    assert_eq!(helper.requests().len(), usize::from(!revoke));
    assert_eq!(
        plan.working.pair.count("queued WHERE state='queued'"),
        i64::from(!revoke)
    );
}

#[test]
fn recovery_withdraws_a_desktop_question_after_an_interrupted_copy_update() {
    use super::super::super::super::copies::{copying, repository};
    for nested in [false, true] {
        let working = parent_on(HarnessKind::OpenCode, FULL);
        std::fs::write(working.pair.project.join("text"), "Original.").unwrap();
        repository(&working.pair.project);
        let task = if nested { assign("fake") } else { copying(&json!({})) };
        let mut plan = Plan::on(working, "group", &[task]);
        let first = plan.started(0);
        let child = if nested {
            plan.working.opens(&first, 1, MODEL);
            plan.working.child_of(&first, "index", &copying(&json!({}))).0
        } else {
            plan.open(0);
            first
        };
        let (_, path) = plan.working.copy_of(&child);
        let _answer = park_desktop_ask(&mut plan, &child);
        change(&mut plan, "pause-group");
        let mut plan = waiting::again(plan);
        std::fs::create_dir(PathBuf::from(path).join(".git/lever-update")).unwrap();
        let pair = &mut plan.working.pair;
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        retry_desktop_question(&mut plan, &helper, true);
    }
}

fn nested_desktop_question(delivered: bool) -> (Plan, String, String, std::sync::mpsc::Sender<Answer>) {
    let mut plan = Plan::new(FULL, "group", &[assign("opencode")]);
    let middle = plan.child(0).unwrap();
    plan.working.opens(&middle, 1, MODEL);
    let (child, _) = plan.working.child_of(&middle, "index", &assign("fake"));
    let answer = park_desktop_ask(&mut plan, &child);
    if delivered {
        plan.working.finishes(&child, 1);
        plan.working.finishes(&middle, 1);
        plan.until("the inner report reaches the middle assignment", |p| {
            p.working.pair.count("task_groups WHERE delivery='delivered'") == 1
        });
        assert!(plan.working.prompt_in(&middle, 2).is_some());
    }
    (plan, middle, child, answer)
}

#[test]
fn recovery_keeps_the_childs_desktop_question_when_the_turn_reading_its_report_stops() {
    for restart in [false, true] {
        let (mut plan, middle, child, answer) = nested_desktop_question(true);
        let stop = json!({"op":"stop","thread":middle,"turn":2});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        plan.working.stops(&middle, 2);
        plan.rest();
        assert_eq!(plan.working.pair.count("root_asks"), 1);
        if restart {
            plan = waiting::again(plan);
            let pair = &mut plan.working.pair;
            let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
            pair.service.set_root_helper_socket(helper.path.clone());
            pair.service.retry_parked_questions_for_test();
            plan.until("the desktop answers the child", |p| {
                p.working.pair.count("root_asks") == 0
            });
            assert_eq!(helper.requests().len(), 1);
            let pair = &mut plan.working.pair;
            drive_harness_start(&mut pair.service, &mut pair.log, &child);
        } else {
            answer.send(Answer::No).unwrap();
            assert!(plan.working.prompt_in(&child, 2).is_some());
        }
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        assert_eq!(plan.working.pair.count("root_asks"), 0);
    }
}

fn manually_read_question() -> (Plan, String, String, std::sync::mpsc::Sender<Answer>) {
    let (mut plan, middle, child, answer) = nested_desktop_question(false);
    plan.working.finishes(&child, 1);
    plan.working.reads(&middle, &child);
    assert_eq!(plan.working.pair.count("task_groups WHERE delivery='manual'"), 1);
    (plan, middle, child, answer)
}

#[test]
fn recovery_keeps_a_childs_desktop_question_after_its_parent_reads_the_result_and_stops() {
    for cancel in [false, true] {
        let (mut plan, middle, child, _answer) = manually_read_question();
        if cancel {
            let parent = plan.working.parent.clone();
            plan.working.cancels(&parent, &middle);
        } else {
            let stop = json!({"op":"stop","thread":middle,"turn":1});
            assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        }
        plan.working.stops(&middle, 1);
        plan.rest();
        assert_eq!(plan.working.pair.count("root_asks"), 1);
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        pair.service.retry_parked_questions_for_test();
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        assert_eq!(helper.requests().len(), 1, "cancel={cancel}");
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        assert_eq!(plan.working.pair.count("root_asks"), 0);
    }
}

#[test]
fn recovery_keeps_a_question_while_a_stop_of_the_turn_that_read_the_result_is_pending() {
    let (plan, middle, child, _answer) = manually_read_question();
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    let release = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    pair.db
        .execute_batch(
            "CREATE TRIGGER full BEFORE UPDATE OF stop_scope ON tasks BEGIN SELECT RAISE(ABORT,'full'); END;",
        )
        .unwrap();
    let stop = json!({"op":"stop","thread":middle,"turn":1});
    let reply = by_person(pair, &stop);
    assert_eq!(reply["code"], "storage-error", "{reply}");
    release(&mut pair.service);
    plan.rest();
    assert!(helper.requests().is_empty());
    let pair = &mut plan.working.pair;
    assert_eq!(pair.count("root_asks"), 1);
    pair.db.execute_batch("DROP TRIGGER full").unwrap();
    pair.service.retry_parked_questions_for_test();
    drive_harness_start(&mut pair.service, &mut pair.log, &child);
    assert_eq!(helper.requests().len(), 1);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
}

#[test]
fn recovery_retries_withdrawal_of_the_childs_question_after_a_whole_thread_stop() {
    for failure in ["ABORT,'full'", "IGNORE"] {
        let (mut plan, middle, _, _answer) = nested_desktop_question(true);
        plan.working
            .pair
            .db
            .execute_batch(&format!(
                "CREATE TRIGGER hold_withdrawal BEFORE DELETE ON root_asks BEGIN SELECT RAISE({failure}); END;"
            ))
            .unwrap();
        let stop = json!({"op":"stop","thread":middle});
        let reply = by_person(&mut plan.working.pair, &stop);
        assert_eq!(reply["code"], "storage-error", "{reply}");
        plan.working.stops(&middle, 2);
        plan.rest();
        assert_eq!(plan.working.pair.count("tasks WHERE stop_scope='thread'"), 1);
        assert_eq!(
            plan.working
                .pair
                .count("task_groups WHERE stopped OR delivery='suppressed'"),
            0
        );
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        pair.service.retry_parked_questions_for_test();
        plan.rest();
        assert!(helper.requests().is_empty());
        assert_eq!(plan.working.pair.count("root_asks"), 1);
        plan.working
            .pair
            .db
            .execute_batch("DROP TRIGGER hold_withdrawal")
            .unwrap();
        retry_desktop_question(&mut plan, &helper, true);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'ended_desktop_ask:*'"), 0);
    }
}

#[test]
fn recovery_withdraws_the_childs_desktop_question_when_the_group_reading_its_report_stops() {
    for blocked in [false, true] {
        let (mut plan, _, _, _answer) = nested_desktop_question(true);
        if blocked {
            plan.working
                .pair
                .db
                .execute_batch(
                    "CREATE TRIGGER hold_withdrawal BEFORE DELETE ON root_asks BEGIN SELECT RAISE(ABORT,'full'); END;",
                )
                .unwrap();
        }
        let reply = control(&mut plan, "stop-group");
        assert_eq!(plan.working.pair.count("task_groups WHERE stopped"), 1, "{reply}");
        assert_eq!(plan.working.pair.count("root_asks"), i64::from(blocked));
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        if blocked {
            pair.db.execute_batch("DROP TRIGGER hold_withdrawal").unwrap();
            assert_eq!(pair.count("root_asks"), 1);
        }
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        retry_desktop_question(&mut plan, &helper, true);
    }
}

#[test]
fn recovery_withdraws_the_childs_desktop_question_when_an_unread_report_is_suppressed() {
    for cancel in [false, true] {
        let (mut plan, middle, child, _answer) = nested_desktop_question(false);
        plan.working.finishes(&child, 1);
        assert_eq!(plan.working.pair.count("task_groups WHERE delivery='ready'"), 1);
        if cancel {
            let parent = plan.working.parent.clone();
            plan.working.cancels(&parent, &middle);
        } else {
            let stop = json!({"op":"stop","thread":middle,"turn":1});
            assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        }
        plan.working.stops(&middle, 1);
        plan.rest();
        assert_eq!(plan.working.pair.count("task_groups WHERE delivery='suppressed'"), 1);
        assert_eq!(plan.working.pair.count("root_asks"), 0, "cancel={cancel}");
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        retry_desktop_question(&mut plan, &helper, true);
    }
}

#[test]
fn recovery_checks_the_project_rule_for_the_middle_assignment() {
    for (delivered, revoke) in [(false, false), (false, true), (true, true), (true, false)] {
        let (mut plan, _, child, _answer) = nested_desktop_question(delivered);
        change(&mut plan, "pause-group");
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let allowed = if revoke { vec!["fake"] } else { vec!["fake", "opencode"] };
        let rules = json!({"op":"set-project-delegation","expected":[],
            "projects":[{"folder":pair.project,"allowed":allowed}]});
        assert_eq!(by_person(pair, &rules)["reply"], "ok");
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("ready.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        if delivered && !revoke {
            pair.service.retry_parked_questions_for_test();
            drive_harness_start(&mut pair.service, &mut pair.log, &child);
            assert_eq!(plan.working.turn_state(&child, 2), "working");
            assert_eq!(helper.requests().len(), 1);
            assert_eq!(plan.working.pair.count("root_asks"), 0);
        } else {
            retry_desktop_question(&mut plan, &helper, revoke);
        }
    }
}

#[test]
fn recovery_rechecks_the_first_assignments_rule_after_checking_the_second() {
    let (mut plan, middle, child, _answer) = nested_desktop_question(false);
    change(&mut plan, "pause-group");
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    let before_settings = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    let rule = pair._dir.0.join("rule");
    std::fs::create_dir(&rule).unwrap();
    let allowed = if middle < child { "fake" } else { "opencode" };
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":rule,"allowed":[allowed]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    before_settings(&mut pair.service);
    crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    pair.service.on_wake(&mut pair.log);
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    pair.service.retry_parked_questions_for_test();
    let first = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    first(&mut pair.service);
    crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    pair.service.on_wake(&mut pair.log);
    let second = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    std::fs::remove_dir(&rule).unwrap();
    std::os::unix::fs::symlink(&pair.project, &rule).unwrap();
    second(&mut pair.service);
    retry_desktop_question(&mut plan, &helper, true);
}

#[test]
fn recovery_rechecks_access_after_checking_the_assignment_folders_together() {
    let (mut plan, _, child) = nested_group();
    let _answer = park_desktop_ask(&mut plan, &child);
    change(&mut plan, "pause-group");
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    for _ in 0..2 {
        let check = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
        check(&mut pair.service);
        crate::service_in_process::copies::wait_for_copy_step(&pair.service);
        pair.service.on_wake(&mut pair.log);
    }
    let together = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["codex"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    together(&mut pair.service);
    crate::service_in_process::copies::wait_for_copy_step(&pair.service);
    pair.service.on_wake(&mut pair.log);
    retry_desktop_question(&mut plan, &helper, true);
}

#[test]
fn recovery_withdraws_the_question_of_a_disabled_child_harness() {
    let mut plan = Plan::new(FULL, "group", &[assign("opencode"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.open(0);
    plan.open(1);
    let _answer = park_desktop_ask(&mut plan, &child);
    plan.working.finishes(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "done");
    change(&mut plan, "pause-group");
    let mut plan = waiting::again(plan);
    change_instance(&mut plan, "opencode", |instance| instance["enabled"] = json!(false));
    let pair = &mut plan.working.pair;
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("check.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    pair.service.retry_parked_questions_for_test();
    plan.until("question settled", |p| p.working.pair.count("root_asks") == 0);
    assert_eq!(helper.requests().len(), 0, "helper after disabling the child's harness");
}

#[test]
fn recovery_checks_the_current_project_rules_before_retrying_a_desktop_question() {
    let (plan, _, _answer) = desktop_before_pause(false);
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    pair.service.set_root_helper_socket(pair._dir.0.join("absent.sock"));
    plan.wake();
    let pair = &mut plan.working.pair;
    assert_eq!(pair.count("root_asks"), 1);
    let rules = json!({"op":"set-project-delegation","expected":[],
        "projects":[{"folder":pair.project,"allowed":["codex"]}]});
    assert_eq!(by_person(pair, &rules)["reply"], "ok");
    let helper = FakeRootHelper::spawn(&pair._dir.0.join("back.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(helper.path.clone());
    pair.service.retry_parked_questions_for_test();
    plan.until("the revoked question is withdrawn", |p| {
        p.working.pair.count("root_asks") == 0
    });
    assert!(helper.requests().is_empty());
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
}

#[test]
fn recovery_rechecks_a_desktop_question_after_its_folder_check() {
    for stop in [false, true] {
        let (plan, _, _answer) = desktop_before_pause(false);
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("ready.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        let release = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
        assert_eq!(pair.count("root_asks"), 1);
        if stop {
            change(&mut plan, "stop-group");
        } else {
            continuations::clear_project(&plan);
        }
        release(&mut plan.working.pair.service);
        plan.until("the question is gone", |p| p.working.pair.count("root_asks") == 0);
        plan.rest();
        assert!(helper.requests().is_empty());
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    }
}

#[test]
fn group_pause_keeps_a_desktop_question_after_restart() {
    let (mut plan, child, _answer) = parked_desktop_ask();
    plan.working.finishes(&child, 1);
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    let root = FakeRootHelper::spawn(&pair._dir.0.join("other.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(root.path.clone());
    plan.until("the desktop answers after restart", |p| {
        p.working.pair.count("queued") == 1
    });
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    change(&mut plan, "stop-group");
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_does_not_claim_a_later_persons_desktop_answer() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    change(&mut plan, "pause-group");
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the assignment was interrupted", |p| p.row(0)["state"] == "interrupted");
    change(&mut plan, "resume-group");
    continuations::clear_project(&plan);
    let follow = json!({"op":"send","thread":child,"text":"Check the chapter."});
    assert_eq!(person(&mut plan.working.pair, &follow)["reply"], "sent");
    plan.working.opens(&child, 2, MODEL);
    let answer = park_desktop_ask(&mut plan, &child);
    plan.working.finishes(&child, 2);
    answer.send(Answer::No).unwrap();
    plan.until("the desktop replies", |p| p.working.pair.count("root_asks") == 0);
    assert!(
        plan.working.prompt_in(&child, 3).is_some(),
        "{}",
        plan.working
            .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &child)
    );
}

fn desktop_before_pause(interrupted: bool) -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let (mut plan, child, answer) = outstanding_desktop_ask(interrupted);
    change(&mut plan, "pause-group");
    (plan, child, answer)
}

fn outstanding_desktop_ask(interrupted: bool) -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let (mut plan, child, answer) = open_desktop_question();
    if interrupted {
        plan.working.breaks_off(&child, 1);
    } else {
        plan.working.finishes(&child, 1);
    }
    plan.rest();
    assert_eq!(plan.row(0)["state"], if interrupted { "interrupted" } else { "done" });
    (plan, child, answer)
}

#[test]
fn group_pause_a_later_stop_preserves_a_resumed_desktop_question_and_operation() {
    for running in [false, true] {
        let (mut plan, child, answer) = desktop_before_pause(false);
        let (finish, active) = std::sync::mpsc::channel();
        if running {
            answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
            plan.until("the simulated operation starts", |p| {
                p.working.pair.count("root_asks") == 0
            });
        }
        change(&mut plan, "resume-group");
        let parent = plan.working.parent.clone();
        plan.end_parent(1);
        plan.working.follows_up(&parent, 2);
        let stop = json!({"op":"stop","thread":parent,"turn":2});
        assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
        plan.working.stops(&parent, 2);
        assert_eq!(
            plan.working
                .pair
                .count("task_groups WHERE delivery='suppressed' AND report_only_stop"),
            1
        );
        assert_eq!(plan.working.pair.count("tasks WHERE stop_scope IS NOT NULL"), 0);
        assert_eq!(plan.row(1)["state"], "working");
        if running {
            finish.send(unavailable()).unwrap();
        } else {
            assert_eq!(plan.working.pair.count("root_asks"), 1);
            answer.send(Answer::No).unwrap();
        }
        plan.until("the desktop reply reaches the earlier child", |p| {
            p.working.prompt_in(&child, 2).is_some()
        });
        plan.rest();
        assert_eq!(continuations::follow_up_prompts(&plan, &child), 1);
    }
}

#[test]
fn group_pause_only_a_persons_group_stop_drops_a_resumed_reply_behind_a_later_turn() {
    for by_person in [false, true] {
        let (mut plan, child, answer) = desktop_before_pause(false);
        plan.working.follows_up(&child, 2);
        answer.send(Answer::No).unwrap();
        plan.until("the desktop reply waits behind the person's turn", |p| {
            p.working.pair.count("queued WHERE state='queued'") == 1
        });
        change(&mut plan, "resume-group");
        if !by_person {
            let parent = plan.working.parent.clone();
            plan.working.cancels_the("group", &parent, &child);
        }
        change(&mut plan, "stop-group");
        assert_eq!(plan.working.turn_state(&child, 2), "working");
        assert_eq!(
            plan.working.pair.count("queued WHERE state='dropped'"),
            i64::from(by_person)
        );
        plan.working.finishes(&child, 2);
        plan.rest();
        if by_person {
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
        } else {
            assert!(plan.working.prompt_in(&child, 3).is_some());
        }
    }
}

#[test]
fn group_pause_owns_a_desktop_answer_from_an_already_finished_task() {
    answer_before_pause(false, false);
}

#[test]
fn group_pause_owns_a_desktop_answer_from_an_already_interrupted_task() {
    answer_before_pause(true, false);
}

#[test]
fn group_pause_owns_a_desktop_operation_from_an_already_finished_task() {
    answer_before_pause(false, true);
}

fn answer_before_pause(interrupted: bool, operation: bool) {
    for revoke in [false, true] {
        let (mut plan, child, answer) = desktop_before_pause(interrupted);
        if operation {
            let (finish, active) = std::sync::mpsc::channel();
            answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
            plan.until("the simulated operation starts", |p| {
                p.working.pair.count("root_asks") == 0
            });
            finish.send(unavailable()).unwrap();
        } else {
            answer.send(Answer::No).unwrap();
        }
        plan.until("the desktop replies", |p| p.working.pair.count("queued") > 0);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        assert_ne!(plan.working.pair.service.poll_timeout_ms(), 0);
        if revoke {
            continuations::clear_project(&plan);
        }
        change(&mut plan, "resume-group");
        if interrupted {
            let pair = &mut plan.working.pair;
            drive_harness_start(&mut pair.service, &mut pair.log, &child);
            open_on(&mut plan.working, &child, &child, FULL, MODEL);
        }
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
    }
}

#[test]
fn group_pause_stop_withdraws_a_desktop_question_from_an_already_finished_task() {
    for answered in [false, true] {
        let (mut plan, child, answer) = desktop_before_pause(false);
        if answered {
            answer.send(Answer::No).unwrap();
            plan.until("the desktop replies", |p| p.working.pair.count("queued") > 0);
        }
        let stop = json!({"op":"stop-group","thread":plan.working.parent,"group":plan.row(0)["group"]});
        let pair = &mut plan.working.pair;
        let outcome = pair.service.handle_request(PERSON, true, false, &stop, &mut pair.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        assert_eq!(
            outcome
                .broadcasts
                .iter()
                .filter(|event| event.thread_id == child
                    && event.message["event"] == "queued"
                    && event.message["state"] == "dropped")
                .count(),
            usize::from(answered)
        );
        if !answered {
            let _ = answer.send(Answer::No);
        }
        plan.rest();
        assert_eq!(plan.working.pair.count("root_asks"), 0);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    }
}

#[test]
fn group_pause_reports_desktop_activity_after_a_normal_finish() {
    let (mut plan, _, answer) = desktop_before_pause(false);
    let question: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    let running: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    finish.send(unavailable()).unwrap();
    assert_eq!(running.pause_status(), Some("Done · Finishing an operation"));
    assert_eq!(question.pause_status(), Some("Done · Answer on the desktop"));
    plan.until("the desktop replies", |p| p.working.pair.count("queued") > 0);
    plan.rest();
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "finishing")
    );
    assert!(
        plan.told
            .iter()
            .any(|t| t["id"] == plan.ids[0] && t["pause"]["state"] == "paused")
    );
}

#[test]
fn group_pause_withdraws_a_running_desktop_result_after_a_normal_finish() {
    let (mut plan, _, answer) = desktop_before_pause(false);
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    change(&mut plan, "stop-group");
    let _ = finish.send(unavailable());
    plan.rest();
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_keeps_a_finished_tasks_desktop_question_at_restart() {
    let (plan, _, _answer) = desktop_before_pause(false);
    let mut plan = waiting::again(plan);
    let pair = &mut plan.working.pair;
    let root = FakeRootHelper::spawn(&pair._dir.0.join("other.sock"), |_| Answer::No);
    pair.service.set_root_helper_socket(root.path.clone());
    plan.until("the desktop replies", |p| p.working.pair.count("queued") > 0);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.count("queued WHERE state='dropped'"), 1);
}

#[test]
fn group_pause_leaves_a_later_persons_desktop_question_alone_on_stop() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.open(1);
    plan.working.finishes(&child, 1);
    plan.rest();
    plan.working.follows_up(&child, 2);
    let answer = park_desktop_ask(&mut plan, &child);
    plan.working.finishes(&child, 2);
    change(&mut plan, "pause-group");
    assert_eq!(plan.row(0)["pause"]["state"], "paused");
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    answer.send(Answer::No).unwrap();
    plan.until("the desktop answers the later turn", |p| {
        p.working.pair.count("root_asks") == 0
    });
    assert!(plan.working.prompt_in(&child, 3).is_some());
}

pub(super) fn sending_desktop_reply() -> (Plan, String) {
    let (mut plan, child) = preparing_desktop_answer();
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    (plan, child)
}

pub(super) fn personal_turn_beside_command() -> (Plan, String) {
    let (mut plan, child) = sending_desktop_reply();
    plan.working
        .pair
        .harness
        .push_events([moved_command(&child, "working"), moved_command(&child, "background")]);
    plan.working.finishes(&child, 2);
    plan.working.follows_up(&child, 3);
    (plan, child)
}

pub(super) fn resuming_desktop_answer(interrupted: bool) -> (Plan, String) {
    let (mut plan, child, answer) = desktop_before_pause(interrupted);
    answer.send(Answer::No).unwrap();
    plan.until("the desktop replies", |p| p.working.pair.count("queued") > 0);
    change(&mut plan, "resume-group");
    (plan, child)
}

fn preparing_desktop_answer() -> (Plan, String) {
    let (mut plan, child) = resuming_desktop_answer(true);
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, &child);
    assert_eq!(plan.working.turn_state(&child, 2), "working");
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    (plan, child)
}

#[test]
fn group_pause_holds_an_unsent_desktop_reply_on_a_second_pause() {
    let (mut plan, child) = preparing_desktop_answer();
    change(&mut plan, "pause-group");
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    plan.rest();
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    assert_ne!(plan.working.pair.service.poll_timeout_ms(), 0);
    change(&mut plan, "resume-group");
    assert!(plan.working.prompt_in(&child, 2).is_some());
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 1);
}

#[test]
fn group_pause_stops_an_unsent_desktop_reply_after_resume() {
    for pause_again in [false, true] {
        let (mut plan, child) = preparing_desktop_answer();
        if pause_again {
            change(&mut plan, "pause-group");
        }
        change(&mut plan, "stop-group");
        plan.rest();
        assert_eq!(plan.working.turn_state(&child, 2), "stopped");
        assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
    }
}

#[test]
fn group_pause_stopping_the_parent_turn_reaches_a_resumed_desktop_reply() {
    let (mut plan, child) = preparing_desktop_answer();
    let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
}

#[test]
fn group_pause_rechecks_the_request_on_a_desktop_reply() {
    let (mut plan, child) = preparing_desktop_answer();
    change(&mut plan, "pause-group");
    change(&mut plan, "resume-group");
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    plan.working.pair.harness.push_event(permission(&child, 77));
    plan.until("a question waits on the desktop reply", |p| {
        p.working.pair.count("requests WHERE state='waiting'") == 1
    });
    let request = plan
        .working
        .text("SELECT id FROM requests WHERE thread_id=?1 AND state='waiting'", &child);
    let answer = json!({"op":"answer","thread":child,"request":request,"answer":"once"});
    continuations::verify_project(&mut plan, &answer);
}

fn question_across_pauses() -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let (mut plan, child, answer) = open_desktop_question();
    change(&mut plan, "pause-group");
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the assignment was interrupted", |p| p.row(0)["state"] == "interrupted");
    change(&mut plan, "resume-group");
    change(&mut plan, "pause-group");
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    (plan, child, answer)
}

#[test]
fn group_pause_twice_keeps_an_interrupted_assignments_desktop_answer() {
    for outcome in ["resume", "revoke", "stop"] {
        let (mut plan, child, answer) = question_across_pauses();
        answer.send(Answer::No).unwrap();
        plan.until("the desktop replies", |p| p.working.pair.count("root_asks") == 0);
        interrupted_with_pending_input(plan, &child, outcome, "queued WHERE state='queued'");
    }
}

#[test]
fn group_pause_twice_withdraws_an_interrupted_assignments_desktop_question_on_stop() {
    let (mut plan, _, answer) = question_across_pauses();
    change(&mut plan, "stop-group");
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    let mut plan = waiting::again(plan);
    plan.rest();
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn group_pause_rechecks_an_earlier_desktop_answer_when_only_the_new_group_paused() {
    earlier_desktop_answer(false);
}

#[test]
fn group_pause_rechecks_an_earlier_desktop_answer_queued_before_the_new_task_ends() {
    earlier_desktop_answer(true);
}

#[test]
fn group_pause_recovers_an_earlier_answer_parked_by_a_later_group_at_restart() {
    for remove in [false, true] {
        let (mut plan, child, answer) = desktop_answer_in_later_group(remove);
        answer.send(Answer::No).unwrap();
        plan.until("the earlier desktop answer waits behind the later task", |p| {
            p.working.pair.count("queued WHERE state='queued'") == 1
        });
        plan.working.finishes(&child, 2);
        let mut plan = continuations::without_harness(plan);
        change(&mut plan, "resume-group");
        plan.until("the later task releases its project place", |p| {
            p.row(0)["state"] == "done"
        });
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
        let mut plan = waiting::again(plan);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        assert_eq!(plan.working.prompt_in(&child, 3).is_some(), !remove);
        assert_eq!(
            plan.working.turn_state(&child, 3),
            if remove { "failed" } else { "working" }
        );
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
    }
}

fn desktop_answer_in_later_group(remove: bool) -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let (mut plan, child, answer) = outstanding_desktop_ask(false);
    plan.ids[0] = continue_in_new_group(&mut plan, &child, remove);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    change(&mut plan, "pause-group");
    (plan, child, answer)
}

fn earlier_desktop_answer(before_interruption: bool) {
    for remove in [true, false] {
        let (mut plan, child, answer) = desktop_answer_in_later_group(remove);
        let interrupt = |plan: &mut Plan| {
            plan.working.pair.harness.mark_exited(&child);
            plan.until("the later assignment was interrupted", |p| {
                p.row(0)["state"] == "interrupted"
            });
        };
        if !before_interruption {
            interrupt(&mut plan);
        }
        answer.send(Answer::No).unwrap();
        plan.until("the earlier desktop question was answered", |p| {
            p.working.pair.count("queued WHERE state='queued'") == 1
        });
        let reply = plan
            .working
            .text("SELECT text FROM queued WHERE thread_id=?1 AND state='queued'", &child);
        assert!(!reply.is_empty());
        if before_interruption {
            interrupt(&mut plan);
        }
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
        change(&mut plan, "resume-group");
        if before_interruption {
            plan.rest();
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
            wake_reply_queue(&mut plan, &child);
        }
        let pair = &mut plan.working.pair;
        drive_harness_start(&mut pair.service, &mut pair.log, &child);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        let prompt = plan.working.prompt_in(&child, 3);
        assert_eq!(
            prompt.is_some(),
            !remove,
            "{}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &child)
        );
        if let Some(prompt) = prompt {
            assert!(prompt.contains(&reply));
        }
        assert_eq!(
            plan.working.turn_state(&child, 3),
            if remove { "failed" } else { "working" }
        );
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
    }
}

pub(super) fn wake_reply_queue(plan: &mut Plan, child: &str) {
    let follow = json!({"op":"send","thread":child,"text":"Check the next chapter."});
    let pair = &mut plan.working.pair;
    let outcome = pair
        .service
        .handle_request(PERSON, false, false, &follow, &mut pair.log);
    if let Some(reply) = outcome.reply {
        assert_eq!(reply["reply"], "queued");
    }
    plan.until("the person's message follows the desktop answer", |p| {
        p.working.pair.count("queued WHERE from_person") == 1
    });
}

#[test]
fn group_pause_leaves_the_persons_desktop_question_between_reports_alone() {
    desktop_answer_between_reports(false);
}

#[test]
fn group_pause_leaves_the_persons_queued_desktop_reply_between_reports_alone() {
    desktop_answer_between_reports(true);
}

fn desktop_answer_between_reports(before: bool) {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    change(&mut plan, "pause-group");
    let row: crowbar_protocol::lever::TaskSummary = serde_json::from_value(plan.row(0)).unwrap();
    if !before {
        interrupt_report(&mut plan, &middle);
    }
    answer.send(Answer::No).unwrap();
    plan.until("the desktop answers the person's question", |p| {
        p.working.pair.count("queued WHERE state='queued'") == 1
    });
    if before {
        interrupt_report(&mut plan, &middle);
    }
    assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
    resume_personal_turn(&mut plan, &middle, before);
    assert_eq!(row.pause_status(), Some("This turn can’t pause"));
}

#[test]
fn ownership_a_saved_desktop_answer_goes_only_to_its_authorized_assignment_once() {
    for revoke in [false, true] {
        let (mut plan, child, answer) = parked_desktop_ask();
        plan.working.finishes(&child, 1);
        answer.send(Answer::No).unwrap();
        plan.until("the answer is queued", |p| {
            p.working.pair.count("queued WHERE state='queued'") == 1
        });
        saved_input_after_restart(plan, &child, "queued WHERE state='queued'", revoke);
    }
}

#[test]
fn ownership_without_pause_checks_the_assignment_after_the_desktop_question_outlives_the_turn() {
    for revoke in [true, false] {
        let (mut plan, child, answer) = outstanding_desktop_ask(false);
        if revoke {
            continuations::clear_project(&plan);
        }
        answer.send(Answer::No).unwrap();
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        plan.rest();
        assert_eq!(continuations::follow_up_prompts(&plan, &child), usize::from(!revoke));
    }
}

#[test]
fn ownership_without_pause_keeps_the_earlier_answer_when_a_later_group_stops() {
    let (mut plan, child, answer) = outstanding_desktop_ask(false);
    plan.ids[0] = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    answer.send(Answer::No).unwrap();
    plan.until("the earlier reply waits for the later assignment", |p| {
        p.working.pair.count("queued WHERE state='queued'") == 1
    });
    change(&mut plan, "stop-group");
    assert_eq!(
        plan.working.pair.count("queued WHERE state='queued' AND return_from=1"),
        1
    );
}

#[test]
fn ownership_group_stop_keeps_a_personal_desktop_reply_between_reports() {
    for paused in [false, true] {
        let (mut plan, middle, child) = direct_turn_between_reports();
        let answer = park_desktop_ask(&mut plan, &middle);
        carry_report(&mut plan, &middle, &child);
        if paused {
            change(&mut plan, "pause-group");
        }
        answer.send(Answer::No).unwrap();
        let pending = "queued WHERE state='queued' AND return_from=2";
        plan.until("the person's answer waits behind the report", |p| {
            p.working.pair.count(pending) == 1
        });
        change(&mut plan, "stop-group");
        assert_eq!(plan.working.pair.count(pending), 1);
        let plan = waiting::again(plan);
        assert_eq!(plan.working.pair.count(pending), 1);
    }
}

fn open_desktop_question() -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.open(1);
    let answer = park_desktop_ask(&mut plan, &child);
    (plan, child, answer)
}

#[test]
fn ownership_cancelling_one_assignment_withdraws_its_question_without_a_pause() {
    let (mut plan, child, answer) = open_desktop_question();
    let parent = plan.working.parent.clone();
    plan.working.cancels(&parent, &child);
    plan.working.stops(&child, 1);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "stopped");
    assert_eq!(plan.row(1)["state"], "working");
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn ownership_without_pause_recovers_a_saved_desktop_answer_once() {
    for (personal, revoke) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut plan, child, answer) = open_desktop_question();
        if personal {
            queue(&mut plan, &child, "Please continue.");
        }
        answer.send(Answer::No).unwrap();
        plan.until("the answer waits for the assignment to finish", |p| {
            p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
        });
        let pair = &mut plan.working.pair;
        pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: child.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(plan.working.turn_state(&child, 1), "done");
        let waiting = 1 + i64::from(personal);
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), waiting);
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
        if revoke {
            continuations::clear_project(&plan);
        }
        let mut plan = waiting::again(plan);
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 1);
        open_on(&mut plan.working, &child, &child, FULL, MODEL);
        if personal {
            assert!(plan.working.prompt_in(&child, 2).unwrap().contains("Please continue."));
            assert_eq!(
                plan.working
                    .pair
                    .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=2"),
                0
            );
            plan.working.finishes(&child, 2);
        }
        let turn = if personal { 3 } else { 2 };
        assert_eq!(plan.working.prompt_in(&child, turn).is_some(), !revoke);
        assert_eq!(
            plan.working.turn_state(&child, turn),
            if revoke { "failed" } else { "working" }
        );
        assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
        let mut plan = waiting::again(plan);
        plan.rest();
        assert_eq!(plan.working.pair.count("turns WHERE turn_number>=2"), waiting);
        let calls = plan.working.pair.harness.calls();
        assert!(
            !calls
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == &child))
        );
    }
}

#[test]
fn ownership_group_stop_keeps_a_personal_desktop_operation_between_reports() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    change(&mut plan, "stop-group");
    finish.send(unavailable()).unwrap();
    plan.until("the person's outcome waits behind the report", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
    });
}

#[test]
fn ownership_a_past_pause_does_not_change_stop_for_an_assignment_without_other_inputs() {
    for paused in [false, true] {
        let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
        plan.open(0);
        if paused {
            change(&mut plan, "pause-group");
            change(&mut plan, "resume-group");
        }
        change(&mut plan, "stop-group");
        assert_eq!(
            plan.working
                .pair
                .count("threads WHERE waits_stopped AND id IN (SELECT child_thread FROM tasks)"),
            1
        );
    }
}

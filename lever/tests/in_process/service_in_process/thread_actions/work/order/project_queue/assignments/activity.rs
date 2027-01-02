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
fn a_request_still_waits_for_approval_after_an_operation_finishes() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "working"));
    pair.service.on_harness_readable(&mut pair.log);
    let answer = ask(&mut plan, 0);
    let active = plan.row(0);
    assert_eq!(active["waiting"], true, "{active}");
    assert_eq!(approvals(&plan), 0);
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "done"));
    pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(plan.row(0)["waiting"], true);
    assert_eq!(person(&mut plan.working.pair, &answer)["reply"], "ok");
    assert_eq!(approvals(&plan), 1);
}

#[test]
fn a_background_command_keeps_the_assignment_open_after_the_prompt_ends() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness
        .push_events([moved_command(&child, "working"), moved_command(&child, "background")]);
    pair.service.on_harness_readable(&mut pair.log);
    plan.working.finishes(&child, 1);
    let row = plan.row(0);
    assert_eq!(row["state"], "working", "{row}");
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "done"));
    pair.service.on_harness_readable(&mut pair.log);
    plan.until("the task finishes but its result still waits", |p| {
        p.row(0)["state"] == "done"
    });
}

#[test]
fn cannot_treat_an_interrupted_operation_as_still_running_after_restart() {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let pair = &mut plan.working.pair;
    pair.harness.push_event(moved_command(&child, "working"));
    pair.service.on_harness_readable(&mut pair.log);
    let mut plan = waiting::again(plan);
    let row = plan.row(0);
    assert_eq!(row["state"], "interrupted", "{row}");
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
fn ignores_an_interrupted_follow_ups_operation_after_restart() {
    ended_operation(true);
}

#[test]
fn ignores_a_finished_follow_ups_operation() {
    ended_operation(false);
}

fn ended_operation(restart: bool) {
    let (mut plan, middle, _) = nested_group();
    plan.working.finishes(&middle, 1);
    plan.working.follows_up(&middle, 2);
    plan.working.pair.harness.push_event(moved_command(&middle, "working"));
    plan.rest();
    if restart {
        plan = waiting::again(plan);
        assert_eq!(plan.working.turn_state(&middle, 2), "interrupted");
    } else {
        plan.working.finishes(&middle, 2);
    }
    let row = plan.row(0);
    assert_eq!(row["state"], "working", "{row}");
}

fn reopen_for_answer(plan: &mut Plan, child: &str) {
    let pair = &mut plan.working.pair;
    drive_harness_start(&mut pair.service, &mut pair.log, child);
    open_on(&mut plan.working, child, child, FULL, MODEL);
}

fn parked_desktop_ask() -> (Plan, String, std::sync::mpsc::Sender<Answer>) {
    let mut plan = limited(&[assign("fake")]);
    plan.open(0);
    let child = plan.child(0).unwrap();
    let answer = park_desktop_ask(&mut plan, &child);
    (plan, child, answer)
}

pub(super) fn park_desktop_ask(plan: &mut Plan, child: &str) -> std::sync::mpsc::Sender<Answer> {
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
fn a_desktop_operation_reports_once_after_the_assignment_is_interrupted() {
    let (mut plan, child, answer) = parked_desktop_ask();
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the harness exits", |p| p.row(0)["state"] == "interrupted");
    finish.send(unavailable()).unwrap();
    open_on(&mut plan.working, &child, &child, FULL, MODEL);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    plan.rest();
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 1);
    assert_eq!(plan.row(0)["state"], "interrupted");
}

#[test]
fn keeps_a_desktop_question_across_a_finished_report() {
    desktop_at_report(false, false);
}

#[test]
fn keeps_a_desktop_question_across_an_interrupted_report() {
    desktop_at_report(true, false);
}

#[test]
fn keeps_a_desktop_question_across_a_report_lost_at_restart() {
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
        if restart {
            plan = waiting::again(plan);
        } else if interrupted {
            plan.working.pair.harness.mark_exited(&middle);
        } else {
            plan.working.finishes(&middle, 2);
        }
        plan.rest();
        if outcome == "stop" {
            stop_group_ok(&mut plan);
            let _ = answer.send(Answer::No);
            plan.rest();
            assert_eq!(plan.working.pair.count("root_asks"), 0);
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
            continue;
        }
        let (respond, helper) = if restart {
            let pair = &mut plan.working.pair;
            let (respond, held) = std::sync::mpsc::channel();
            let mut held = Some(held);
            let root = FakeRootHelper::spawn(&pair._dir.0.join("other.sock"), move |_| {
                Answer::Hold(held.take().unwrap())
            });
            pair.service.set_root_helper_socket(root.path.clone());
            pair.service.retry_parked_questions_for_test();
            plan.until("the question reaches the desktop again", |_| {
                !root.requests().is_empty()
            });
            (respond, Some(root))
        } else {
            (answer, None)
        };
        if outcome == "revoke" {
            continuations::clear_project(&plan);
        }
        respond.send(Answer::No).unwrap();
        plan.until("the desktop replies", |p| p.working.pair.count("root_asks") == 0);
        if let Some(helper) = helper {
            assert_eq!(helper.requests().len(), 1);
        }
        if interrupted {
            reopen_for_answer(&mut plan, &middle);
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
fn checks_a_new_desktop_answer_against_its_own_assignment() {
    for remove in [true, false] {
        let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
        let child = plan.child(0).unwrap();
        plan.working.opens(&child, 1, MODEL);
        plan.working.pair.harness.mark_exited(&child);
        plan.until("the assignment was interrupted", |p| p.row(0)["state"] == "interrupted");
        plan.ids[0] = continue_in_new_group(&mut plan, &child, remove);
        plan.working.opens(&child, 2, MODEL);
        let answer = park_desktop_ask(&mut plan, &child);
        plan.working.finishes(&child, 2);
        answer.send(Answer::No).unwrap();
        plan.until("the answer reaches Lever", |p| p.working.pair.count("root_asks") == 0);
        plan.rest();
        assert!(
            plan.working.prompt_in(&child, 3).is_some(),
            "{}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &child)
        );
    }
}

#[test]
fn stop_withdraws_a_parked_desktop_question_after_the_prompt_ends() {
    let (mut plan, child, answer) = parked_desktop_ask();
    plan.working.finishes(&child, 1);
    plan.rest();
    stop_group_ok(&mut plan);
    let _ = answer.send(Answer::No);
    plan.rest();
    assert_eq!(plan.row(0)["group_stopped"], true);
    assert_eq!(plan.working.pair.count("root_asks"), 0);
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn stop_after_an_interruption_withdraws_the_desktop_question() {
    let (mut plan, child, answer) = parked_desktop_ask();
    plan.working.pair.harness.mark_exited(&child);
    plan.rest();
    assert_eq!(plan.row(0)["state"], "interrupted");
    assert_eq!(plan.working.pair.count("root_asks"), 1);
    stop_group_ok(&mut plan);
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
fn recovery_checks_a_delegates_access_before_submitting_a_parked_desktop_question() {
    for missing_harness in [false, true] {
        let (plan, child, _answer) = outstanding_desktop_ask(false);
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
            let (plan, _, _answer) = outstanding_desktop_ask(false);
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
    let (plan, _, _answer) = outstanding_desktop_ask(false);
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
    let settings = json!({
        "version":crowbar_lever::settings::SETTINGS_VERSION,
        "instances":[{"id":"fake","name":"Fake","kind":"opencode","program":"fake-harness"}]
    });
    std::fs::write(&file, settings.to_string()).unwrap();
    let pair = &mut plan.working.pair;
    pair.service.on_settings_changed(&mut pair.log);
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    retry_desktop_question(&mut plan, &helper, false);
}

#[test]
fn recovery_keeps_a_desktop_question_while_the_parent_can_cancel_a_move() {
    let (plan, _, _answer) = outstanding_desktop_ask(false);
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
    let (plan, _, _answer) = outstanding_desktop_ask(false);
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
    let (plan, _, _answer) = outstanding_desktop_ask(false);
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
    assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 0);
    assert_eq!(
        plan.working.pair.count(
            "task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=2 AND t.origin IS NOT 'task-result'"
        ),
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
        let reply = stop_group(&mut plan);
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
        let (plan, _, child, _answer) = nested_desktop_question(delivered);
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
    let (plan, middle, child, _answer) = nested_desktop_question(false);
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
    let (plan, _, _answer) = outstanding_desktop_ask(false);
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
        let (plan, _, _answer) = outstanding_desktop_ask(false);
        let mut plan = waiting::again(plan);
        let pair = &mut plan.working.pair;
        let helper = FakeRootHelper::spawn(&pair._dir.0.join("ready.sock"), |_| Answer::No);
        pair.service.set_root_helper_socket(helper.path.clone());
        let release = pair.service.hold_desktop_check_for_test(&mut pair.log).unwrap();
        assert_eq!(pair.count("root_asks"), 1);
        if stop {
            stop_group_ok(&mut plan);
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
fn does_not_claim_a_later_persons_desktop_answer() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.working.pair.harness.mark_exited(&child);
    plan.until("the assignment was interrupted", |p| p.row(0)["state"] == "interrupted");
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
fn a_later_stop_preserves_an_earlier_desktop_question_and_operation() {
    for running in [false, true] {
        let (mut plan, child, answer) = outstanding_desktop_ask(false);
        let (finish, active) = std::sync::mpsc::channel();
        if running {
            answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
            plan.until("the simulated operation starts", |p| {
                p.working.pair.count("root_asks") == 0
            });
        }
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
        assert!(plan.working.prompt_in(&child, 2).is_some());
        plan.rest();
        assert_eq!(continuations::follow_up_prompts(&plan, &child), 1);
    }
}

#[test]
fn only_a_persons_group_stop_drops_an_earlier_reply_behind_a_later_turn() {
    for by_person in [false, true] {
        let (mut plan, child, answer) = outstanding_desktop_ask(false);
        plan.working.follows_up(&child, 2);
        answer.send(Answer::No).unwrap();
        plan.until("the desktop reply waits behind the person's turn", |p| {
            p.working.pair.count("queued WHERE state='queued'") == 1
        });
        if !by_person {
            let parent = plan.working.parent.clone();
            plan.working.cancels_the("group", &parent, &child);
        }
        stop_group_ok(&mut plan);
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
fn owns_a_desktop_answer_from_an_already_finished_task() {
    check_desktop_reply(false, false);
}

#[test]
fn owns_a_desktop_answer_from_an_already_interrupted_task() {
    check_desktop_reply(true, false);
}

#[test]
fn owns_a_desktop_operation_from_an_already_finished_task() {
    check_desktop_reply(false, true);
}

fn check_desktop_reply(interrupted: bool, operation: bool) {
    for revoke in [false, true] {
        let (mut plan, child, answer) = outstanding_desktop_ask(interrupted);
        let response = if operation {
            let (finish, active) = std::sync::mpsc::channel();
            answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
            plan.until("the simulated operation starts", |p| {
                p.working.pair.count("root_asks") == 0
            });
            finish
        } else {
            answer
        };
        if revoke {
            continuations::clear_project(&plan);
        }
        response
            .send(if operation { unavailable() } else { Answer::No })
            .unwrap();
        if interrupted {
            reopen_for_answer(&mut plan, &child);
        }
        assert_eq!(plan.working.prompt_in(&child, 2).is_some(), !revoke);
        plan.rest();
        assert_eq!(continuations::follow_up_prompts(&plan, &child), usize::from(!revoke));
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 1);
        assert_eq!(
            plan.working.turn_state(&child, 2),
            if revoke { "failed" } else { "working" }
        );
    }
}

#[test]
fn stop_withdraws_a_desktop_question_from_an_already_finished_task() {
    for answered in [false, true] {
        let (mut plan, child, answer) = outstanding_desktop_ask(false);
        if answered {
            plan.working.follows_up(&child, 2);
            answer.send(Answer::No).unwrap();
            plan.until("the answer waits behind a personal turn", |p| {
                p.working.pair.count("queued WHERE state='queued'") == 1
            });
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
        assert_eq!(
            plan.working.pair.count("turns WHERE turn_number=2"),
            i64::from(answered)
        );
        if answered {
            assert_eq!(plan.working.turn_state(&child, 2), "working");
        }
    }
}

#[test]
fn withdraws_a_running_desktop_result_after_a_normal_finish() {
    let (mut plan, _, answer) = outstanding_desktop_ask(false);
    let (finish, active) = std::sync::mpsc::channel();
    answer.send(Answer::Begin(Box::new(Answer::Hold(active)))).unwrap();
    plan.until("the simulated operation starts", |p| {
        p.working.pair.count("root_asks") == 0
    });
    stop_group_ok(&mut plan);
    let _ = finish.send(unavailable());
    plan.rest();
    assert_eq!(plan.working.pair.count("queued"), 0);
    assert_eq!(plan.working.pair.count("turns WHERE turn_number=2"), 0);
}

#[test]
fn leaves_a_later_persons_desktop_question_alone_on_stop() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake"), assign("fake")]);
    let child = plan.child(0).unwrap();
    plan.working.opens(&child, 1, MODEL);
    plan.open(1);
    plan.working.finishes(&child, 1);
    plan.rest();
    plan.working.follows_up(&child, 2);
    let answer = park_desktop_ask(&mut plan, &child);
    plan.working.finishes(&child, 2);
    stop_group_ok(&mut plan);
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
    let (mut plan, child, answer) = outstanding_desktop_ask(interrupted);
    answer.send(Answer::No).unwrap();
    plan.until("the desktop replies", |p| p.working.pair.count("root_asks") == 0);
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
fn stops_an_unsent_desktop_reply_before_the_prompt() {
    let (mut plan, child) = preparing_desktop_answer();
    stop_group_ok(&mut plan);
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
}

#[test]
fn stopping_the_parent_turn_reaches_an_unsent_desktop_reply() {
    let (mut plan, child) = preparing_desktop_answer();
    let stop = json!({"op":"stop","thread":plan.working.parent,"turn":1});
    assert_eq!(by_person(&mut plan.working.pair, &stop)["reply"], "ok");
    plan.rest();
    assert_eq!(plan.working.turn_state(&child, 2), "stopped");
    assert_eq!(continuations::follow_up_prompts(&plan, &child), 0);
}

#[test]
fn a_request_on_a_desktop_reply_can_only_be_approved_once() {
    let (mut plan, child) = preparing_desktop_answer();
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
    approve_once(&mut plan, &answer);
}

#[test]
fn rechecks_an_earlier_desktop_answer_after_the_new_task_is_interrupted() {
    earlier_desktop_answer(false);
}

#[test]
fn rechecks_an_earlier_desktop_answer_queued_before_the_new_task_ends() {
    earlier_desktop_answer(true);
}

#[test]
fn recovers_an_earlier_answer_parked_by_a_later_group_at_restart() {
    for remove in [false, true] {
        let (mut plan, child, answer) = desktop_answer_in_later_group(remove);
        answer.send(Answer::No).unwrap();
        plan.until("the earlier desktop answer waits behind the later task", |p| {
            p.working.pair.count("queued WHERE state='queued'") == 1
        });
        finish_before_wake(&mut plan, &child, 2);
        let mut plan = continuations::without_harness(plan);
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
    (plan, child, answer)
}

fn input_assignment(plan: &Plan, child: &str, turn: u64) -> String {
    let owner = format!(
        "SELECT d.task FROM task_input_turns d JOIN turns t ON t.id=d.turn WHERE t.thread_id=?1 AND t.turn_number={turn}"
    );
    plan.working.text(&owner, child)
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
        if before_interruption {
            plan.until("the earlier desktop answer waits behind the new assignment", |p| {
                p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
            });
            interrupt(&mut plan);
            plan.rest();
            assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 0);
            assert_eq!(plan.working.pair.count("queued WHERE state='queued'"), 1);
            wake_reply_queue(&mut plan, &child);
        }
        reopen_for_answer(&mut plan, &child);
        let prompt = plan.working.prompt_in(&child, 3);
        assert_eq!(
            prompt.is_some(),
            !remove,
            "{}",
            plan.working
                .text("SELECT error FROM turns WHERE thread_id=?1 AND turn_number=3", &child)
        );
        if let Some(prompt) = prompt {
            assert!(prompt.contains("[CrowbarOS] The act as root"));
        }
        assert_eq!(input_assignment(&plan, &child, 3), input_assignment(&plan, &child, 1));
        assert_eq!(
            plan.working.turn_state(&child, 3),
            if remove { "failed" } else { "working" }
        );
        assert_eq!(plan.working.pair.count("turns WHERE turn_number=3"), 1);
    }
}

pub(super) fn wake_reply_queue(plan: &mut Plan, child: &str) {
    let follow = json!({"op":"send","thread":child,"text":"Check the references."});
    let pair = &mut plan.working.pair;
    let outcome = pair
        .service
        .handle_request(PERSON, false, false, &follow, &mut pair.log);
    if let Some(reply) = outcome.reply {
        assert_eq!(reply["reply"], "queued");
    }
    plan.until("the person's message follows the desktop answer", |p| {
        p.working
            .pair
            .count("queued WHERE from_person AND text='Check the references.'")
            == 1
    });
}

#[test]
fn leaves_the_persons_desktop_question_between_reports_alone() {
    desktop_answer_between_reports(false);
}

#[test]
fn leaves_the_persons_queued_desktop_reply_between_reports_alone() {
    desktop_answer_between_reports(true);
}

fn desktop_answer_between_reports(before: bool) {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    if !before {
        interrupt_report(&mut plan, &middle);
    }
    continuations::clear_project(&plan);
    answer.send(Answer::No).unwrap();
    if before {
        plan.until("the person's answer waits behind the report", |p| {
            p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
        });
        assert_eq!(plan.working.pair.count("meta WHERE key GLOB 'queued_assignment:*'"), 0);
        interrupt_report(&mut plan, &middle);
        wake_reply_queue(&mut plan, &middle);
    }
    reopen_for_answer(&mut plan, &middle);
    assert!(plan.working.prompt_in(&middle, 4).is_some());
    assert_eq!(
        plan.working
            .pair
            .count("task_input_turns i JOIN turns t ON t.id=i.turn WHERE t.turn_number=4"),
        0
    );
}

#[test]
fn ownership_keeps_the_earlier_answer_when_a_later_group_stops() {
    let (mut plan, child, answer) = outstanding_desktop_ask(false);
    plan.ids[0] = continue_in_new_group(&mut plan, &child, false);
    assert!(plan.working.prompt_in(&child, 2).is_some());
    answer.send(Answer::No).unwrap();
    plan.until("the earlier reply waits for the later assignment", |p| {
        p.working.pair.count("queued WHERE state='queued'") == 1
    });
    stop_group_ok(&mut plan);
    assert_eq!(
        plan.working.pair.count("queued WHERE state='queued' AND return_from=1"),
        1
    );
}

#[test]
fn ownership_group_stop_keeps_a_personal_desktop_reply_between_reports() {
    let (mut plan, middle, child) = direct_turn_between_reports();
    let answer = park_desktop_ask(&mut plan, &middle);
    carry_report(&mut plan, &middle, &child);
    answer.send(Answer::No).unwrap();
    let pending = "queued WHERE state='queued' AND return_from=2";
    plan.until("the person's answer waits behind the report", |p| {
        p.working.pair.count(pending) == 1
    });
    stop_group_ok(&mut plan);
    assert_eq!(plan.working.pair.count(pending), 1);
    let plan = waiting::again(plan);
    assert_eq!(plan.working.pair.count(pending), 1);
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
fn ownership_cancelling_one_assignment_withdraws_its_question() {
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
fn ownership_recovers_a_saved_desktop_answer_once() {
    for (personal, revoke) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut plan, child, answer) = open_desktop_question();
        if personal {
            queue(&mut plan, &child, "Please continue.");
        }
        answer.send(Answer::No).unwrap();
        plan.until("the answer waits for the assignment to finish", |p| {
            p.working.pair.count("queued WHERE state='queued' AND return_from=1") == 1
        });
        finish_before_wake(&mut plan, &child, 1);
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
        assert_eq!(input_assignment(&plan, &child, turn), plan.ids[0]);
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
    stop_group_ok(&mut plan);
    finish.send(unavailable()).unwrap();
    plan.until("the person's outcome waits behind the report", |p| {
        p.working.pair.count("queued WHERE state='queued' AND return_from=2") == 1
    });
}

#[test]
fn group_stop_ends_waits_for_an_assignment_without_other_inputs() {
    let mut plan = Plan::new(FULL, "group", &[assign("fake")]);
    plan.open(0);
    stop_group_ok(&mut plan);
    assert_eq!(
        plan.working
            .pair
            .count("threads WHERE waits_stopped AND id IN (SELECT child_thread FROM tasks)"),
        1
    );
}

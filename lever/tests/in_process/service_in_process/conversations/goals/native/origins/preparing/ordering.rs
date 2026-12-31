use super::*;
use crowbar_lever::harness::Failure;
use crowbar_protocol::lever::{FailureCause, GoalScope};

fn continued(goal: Option<usize>, stopped: bool) -> (Book, String, [Value; 2]) {
    let (mut book, thread, goals) = overlap(Start::Report(2), false, goal);
    if stopped {
        stop(&mut book, &thread, &goals[0]);
    }
    finish(&mut book, &thread, if stopped { "stopped" } else { "done" });
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    book.harness.take_calls();
    (book, thread, goals)
}

#[test]
fn goal_ordering_idle_resume_names_the_continuation_only_when_it_is_out_of_order() {
    let (mut book, thread, _) = overlap(Start::Report(2), false, Some(1));
    let resume = json!({"op":"resume","thread":thread});
    assert!(book.call(resume.clone()).get("current_turn").is_none());
    book.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: thread.clone(),
        outcome: TurnOutcome::Failed(Failure::new("The report failed.", None)),
    });
    book.svc.on_harness_readable(&mut book.log);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let running = book.call(resume.clone());
    assert_eq!(running["current_turn"], 3, "{running}");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    for peer in [TERMINAL, DRAWER] {
        let history = book.call_as(peer, &resume);
        assert_eq!(history["current_turn"], 3, "{history}");
        assert_eq!(history["turns"][2]["state"], "done");
        assert_eq!(history["turns"][3]["state"], "failed");
        assert_eq!(history["working"], false);
    }
    begin(&mut book, &thread, Start::Report(2));
    finish(&mut book, &thread, "done");
    assert!(book.call(resume).get("current_turn").is_none());
}

#[test]
fn goal_ordering_both_clients_see_every_turn_a_single_goal_will_stop() {
    let (mut book, thread, [first, _]) = overlap(Start::Report(2), false, Some(0));
    for peer in [TERMINAL, DRAWER] {
        let page = book.call_as(peer, &book.goals(&thread));
        let scope = &page["goals"][0]["scope"];
        assert_eq!(scope["turn"], 4, "{page}");
        assert_eq!(scope["waiting_turn"], 3, "{page}");
        assert_eq!(scope["queued"], 0);
        let scope: GoalScope = serde_json::from_value(scope.clone()).unwrap();
        assert_eq!(scope.describe(), "Turn 4 · Turn 3 waiting");
        assert!(page["goals"][1].get("scope").is_none());
    }
    stop(&mut book, &thread, &first);
    finish(&mut book, &thread, "stopped");
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["state"], "stopped", "{history}");
    book.assert_no_work();
}

#[test]
fn goal_ordering_list_keeps_the_continuing_prompt_working_until_its_own_stop() {
    for goal in [None, Some(1)] {
        let (mut book, thread, _) = continued(goal, true);
        let row = &book.rows()[0];
        assert_eq!(row["turns"], 4);
        assert_eq!(row["working"], true, "{row}");
        assert_eq!(row["state"], "working");
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        book.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 3,
            outcome: TurnOutcome::Stopped,
        });
        let effects = book.svc.on_harness_readable(&mut book.log);
        assert!(
            effects
                .broadcasts
                .iter()
                .any(|b| b.message["event"] == "stopped" && b.message["turn"] == 3)
        );
        let row = &book.rows()[0];
        assert_eq!(row["state"], "stopped", "{row}");
        assert_eq!(row["working"], false);
    }
}

#[test]
fn goal_ordering_resume_and_live_steps_follow_the_prompt_after_the_report_ends() {
    for goal in [Some(1), None] {
        let (mut book, thread, _) = continued(goal, false);
        book.harness.push_events([
            HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: "Compare.".into(),
            },
            command(&thread, "working"),
            command(&thread, "done"),
        ]);
        let effects = book.svc.on_harness_readable(&mut book.log);
        let acts: Vec<_> = effects
            .broadcasts
            .iter()
            .filter(|b| b.message["event"] == "act")
            .collect();
        assert!(!acts.is_empty());
        assert!(acts.iter().all(|b| b.message["turn"] == 3));
        let history = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(history["working"], true, "{history}");
        assert_eq!(history["turns"][2]["acts"][0]["title"], "Check the index");
        assert_eq!(history["turns"][2]["answer"], "Compare.");
        assert_eq!(history["turns"][3]["answer"], "Report.");
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        let after = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(after["working"], false, "{after}");
        assert_eq!(after["turns"][2]["answer"], "Compare.\n\nok-3");
    }
}

#[test]
fn goal_ordering_last_reply_and_state_follow_completion_without_changing_turn_numbers() {
    let (mut book, thread, _) = continued(Some(1), false);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let row = &book.rows()[0];
    assert_eq!(row["turns"], 4);
    assert_eq!(row["last_reply"], 3, "{row}");
    begin(&mut book, &thread, Start::Report(2));
    book.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Later.".into(),
    });
    finish(&mut book, &thread, "done");
    let row = &book.rows()[0];
    assert_eq!(row["turns"], 5);
    assert_eq!(row["last_reply"], 5, "{row}");
}

fn queued(book: &mut Book, thread: &str, goal: &Value) -> Value {
    let next = book.goal_work(thread, goal, "ending", "Check the ending");
    let reply = book.call_as(TERMINAL, &next);
    assert_eq!(reply["reply"], "queued", "{reply}");
    next
}

fn failed(book: &mut Book, thread: &str, cause: FailureCause) -> Value {
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.into(),
        turn: 3,
        outcome: TurnOutcome::Failed(Failure::new("Try again later.", Some(cause))),
    });
    book.svc
        .on_harness_readable(&mut book.log)
        .broadcasts
        .into_iter()
        .find(|b| b.message["event"] == "failed" && b.message["turn"] == 3)
        .unwrap()
        .message
}

fn retry(thread: &str, repeat: bool) -> Value {
    json!({"op":"send","thread":thread,"text":"","retry":{"turn":3,"repeat":repeat}})
}

#[test]
fn goal_ordering_a_limit_on_the_continuing_prompt_offers_retry_on_that_turn_only() {
    let (mut book, thread, [_, second]) = continued(Some(1), false);
    queued(&mut book, &thread, &second);
    let ended = failed(&mut book, &thread, FailureCause::UsageLimit);
    assert!(ended["retry"].is_object(), "{ended}");
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["retry"], ended["retry"], "{history}");
    assert!(history["turns"][3].get("retry").is_none());
    assert_eq!(book.rows()[0]["state"], "failed");
    assert_eq!(book.call(retry(&thread, true))["turn"], 5);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][1]["scope"]["turn"], 5, "{page}");
    assert_eq!(page["goals"][1]["scope"]["queued"], 1);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 6);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][4]["message"], "Compare endings");
    assert_eq!(history["turns"][5]["message"], "Check the ending");
    assert!(history["turns"][2].get("retry").is_none());
    assert_eq!(book.call(retry(&thread, true))["code"], "refused");
}

#[test]
fn goal_ordering_a_failed_prompt_holds_the_queue_until_its_own_goal_is_stopped() {
    let (mut book, thread, [first, second]) = continued(Some(0), false);
    let next = queued(&mut book, &thread, &second);
    failed(&mut book, &thread, FailureCause::Unreachable);
    book.svc.on_wake(&mut book.log);
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][1]["scope"]["queued"], 1, "{page}");
    book.assert_no_work();
    stop(&mut book, &thread, &first);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
    assert_eq!(book.call_as(TERMINAL, &next)["reply"], "draft-resolved");
}

#[test]
fn goal_ordering_harness_exit_during_a_reports_stop_keeps_follow_ups_behind_the_interruption() {
    let (mut book, thread, [first, second]) = overlap(Start::Report(2), false, Some(1));
    queued(&mut book, &thread, &second);
    stop(&mut book, &thread, &first);
    book.harness.push_event(HarnessEvent::Exited);
    book.svc.on_harness_readable(&mut book.log);
    book.svc.on_wake(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][3]["state"], "stopped", "{history}");
    assert_eq!(history["turns"][2]["state"], "interrupted", "{history}");
    assert_eq!(history["turns"].as_array().unwrap().len(), 4, "{history}");
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][1]["scope"]["queued"], 1, "{page}");
    book.assert_no_work();
}

#[test]
fn goal_shutdown_harness_exit_during_a_prompt_stop_keeps_the_reports_follow_up_queued() {
    prompt_stopped_under_report(true);
}

#[test]
fn a_turn_stop_at_restart_keeps_the_interrupted_reports_follow_up_queued() {
    prompt_stopped_under_report(false);
}

fn prompt_stopped_under_report(exit: bool) {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, second] = book.two_goals(&thread);
    let start = book.goal_work(&thread, &first, "working", "Check references");
    assert_eq!(book.call_as(TERMINAL, &start)["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    compare(&mut book, &thread, &second);
    begin(&mut book, &thread, Start::Report(2));
    queued(&mut book, &thread, &first);
    stop(&mut book, &thread, &second);
    if exit {
        book.harness.push_event(HarnessEvent::Exited);
        book.svc.on_harness_readable(&mut book.log);
    } else {
        drop(book.svc);
        let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
        book.svc = svc;
        book.harness = harness;
        book.log = log;
    }
    book.svc.on_wake(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][3]["state"], "interrupted", "{history}");
    assert_eq!(history["turns"][2]["state"], "stopped", "{history}");
    assert_eq!(history["turns"].as_array().unwrap().len(), 4, "{history}");
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][0]["scope"]["queued"], 1, "{page}");
    book.assert_no_work();
    assert_eq!(book.rows()[0]["state"], "interrupted");
    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    book.svc.on_wake(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"].as_array().unwrap().len(), 4, "{history}");
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][0]["scope"]["queued"], 1, "{page}");
    book.assert_no_work();
}

#[test]
fn goal_ordering_restart_keeps_the_interrupted_prompt_ahead_of_its_queue() {
    for stopped in [true, false] {
        let (mut book, thread, [_, second]) = continued(Some(1), stopped);
        queued(&mut book, &thread, &second);
        drop(book.svc);
        let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
        book.svc = svc;
        book.harness = harness;
        book.log = log;
        book.svc.on_wake(&mut book.log);
        let history = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(history["turns"][2]["state"], "interrupted", "{history}");
        assert!(history["turns"][2]["retry"]["ask"].is_string(), "{history}");
        assert_eq!(history["turns"].as_array().unwrap().len(), 4);
        assert_eq!(book.rows()[0]["state"], "interrupted");
        let page = book.call(book.goals(&thread));
        assert_eq!(page["goals"][1]["scope"]["queued"], 1, "{page}");
        book.assert_no_work();
        assert_eq!(book.call(retry(&thread, false))["code"], "may-repeat");
        assert_eq!(book.call(retry(&thread, true))["turn"], 5);
        drive_init_and_session(
            &mut book.svc,
            &book.harness,
            &mut book.log,
            &thread,
            "book",
            "ask-first",
        );
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 6);
        let after = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(after["turns"][4]["message"], "Compare endings");
        assert_eq!(after["turns"][5]["message"], "Check the ending");
    }
}

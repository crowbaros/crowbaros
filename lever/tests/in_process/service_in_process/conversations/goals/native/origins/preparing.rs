mod ordering;

use super::*;

fn preparing(source: Start, mode: bool) -> (Book, String, [Value; 2]) {
    overlap(source, mode, Some(1))
}

fn overlap(source: Start, mode: bool, goal: Option<usize>) -> (Book, String, [Value; 2]) {
    let mut book = Book::open();
    let thread = book.idle();
    let goals = book.two_goals(&thread);
    let first = book.goal_work(&thread, &goals[0], "index", "Check references");
    assert_eq!(book.call_as(TERMINAL, &first)["turn"], 2);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    if mode {
        book.harness.set_session_mode("book", "plan");
    }
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    book.harness.take_calls();
    if !mode {
        book.svc.hold_comparisons_for_test(true);
    }
    let other = match goal {
        Some(index) => book.goal_work(&thread, &goals[index], "other", "Compare endings"),
        None => json!({"op":"send","thread":thread,"text":"Compare endings"}),
    };
    let sent = book.call_as(TERMINAL, &other);
    assert_eq!(sent["turn"], 3, "{sent}");
    book.assert_no_work();
    if mode {
        let calls = book.harness.calls();
        assert!(
            calls.iter().any(|call| matches!(
                call, RecordedCall::SetSessionMode {turn: Some(3), mode, ..} if mode == "ask-first"
            )),
            "{calls:?}"
        );
    }
    let owner = matches!(source, Start::Report(2)).then_some(&goals[0]);
    begin(&mut book, &thread, source);
    book.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Report.".into(),
    });
    book.svc.on_harness_readable(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"].as_array().unwrap().len(), 4, "{history}");
    assert_eq!(history["turns"][2]["answer"], "", "{history}");
    assert_eq!(history["turns"][3]["answer"], "Report.", "{history}");
    origin(&book, &thread, 4, owner);
    if mode {
        book.harness.set_session_mode("book", "ask-first");
        book.harness.push_event(HarnessEvent::ModeSet {
            thread_id: thread.clone(),
            turn: Some(3),
        });
        book.svc.on_harness_readable(&mut book.log);
    } else {
        book.svc.hold_comparisons_for_test(false);
    }
    book.svc.on_wake(&mut book.log);
    book.assert_no_work();
    (book, thread, goals)
}

fn sent_once(book: &mut Book, thread: &str) {
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 3);
    let page = book.call(book.goals(thread));
    assert_eq!(page["goals"][1]["scope"]["turn"], 3, "{page}");
    let prompts: Vec<_> = book
        .harness
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { turn, text, .. } => Some((turn, text)),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, [(3, "Compare endings".to_owned())]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, thread, 3);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["answer"], "ok-3", "{history}");
    assert_eq!(history["turns"][3]["answer"], "Report.", "{history}");
    assert_eq!(history["turns"].as_array().unwrap().len(), 4);
    book.assert_no_work();
}

#[test]
fn goal_preparing_stopping_a_report_releases_a_different_goals_prompt() {
    let (mut book, thread, [first, _]) = preparing(Start::Report(2), false);
    stop(&mut book, &thread, &first);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    finish(&mut book, &thread, "stopped");
    sent_once(&mut book, &thread);
}

#[test]
fn goal_preparing_stopping_the_waiting_prompt_spares_a_report_or_scheduled_run() {
    for source in [Start::Report(2), Start::Schedule] {
        let (mut book, thread, [_, second]) = preparing(source, false);
        stop(&mut book, &thread, &second);
        assert!(task_cancellations(&book.harness).is_empty());
        finish(&mut book, &thread, "done");
        book.svc.on_wake(&mut book.log);
        let history = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(history["turns"][2]["state"], "stopped", "{history}");
        book.assert_no_work();
    }
}

#[test]
fn goal_preparing_the_mode_reply_does_not_send_the_prompt_into_a_report() {
    let (mut book, thread, _) = preparing(Start::Report(2), true);
    finish(&mut book, &thread, "done");
    sent_once(&mut book, &thread);
}

#[test]
fn goal_preparing_a_thread_stop_still_stops_the_report_and_prompt_together() {
    let (mut book, thread, _) = preparing(Start::Report(2), false);
    assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    finish(&mut book, &thread, "stopped");
    book.svc.on_wake(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["state"], "stopped", "{history}");
    book.assert_no_work();
}

#[test]
fn goal_delayed_report_keeps_its_own_answer_and_spares_the_prompt_in_flight() {
    let (mut book, thread, [first, second]) = working();
    compare(&mut book, &thread, &second);
    begin(&mut book, &thread, Start::Report(2));
    book.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Report.".into(),
    });
    book.svc.on_harness_readable(&mut book.log);
    origin(&book, &thread, 4, Some(&first));
    stop(&mut book, &thread, &first);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    finish(&mut book, &thread, "stopped");
    book.assert_no_work();
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["answer"], "ok-3", "{history}");
    assert_eq!(history["turns"][3]["answer"], "Report.", "{history}");
    assert_eq!(history["turns"].as_array().unwrap().len(), 4);
    book.assert_no_work();
}

#[test]
fn goal_overlap_a_follow_up_waits_for_both_the_report_and_the_preparing_prompt() {
    for start in [Start::Report(2), Start::Schedule] {
        let job = matches!(start, Start::Schedule);
        let (mut book, thread, [first, second]) = preparing(start, false);
        let next = book.goal_work(&thread, &second, "ending", "Check the ending");
        let reply = book.call_as(TERMINAL, &next);
        assert_eq!(reply["reply"], "queued", "{reply}");
        stop(&mut book, &thread, &first);
        finish(&mut book, &thread, if job { "done" } else { "stopped" });
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        let page = book.call(book.goals(&thread));
        assert_eq!(page["goals"][1]["scope"]["turn"], 3, "{page}");
        assert_eq!(page["goals"][1]["scope"]["queued"], 1, "{page}");
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
        finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 5);
        let history = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(history["turns"][2]["answer"], "ok-3", "{history}");
        assert_eq!(history["turns"][3]["answer"], "Report.", "{history}");
        assert_eq!(history["turns"][4]["message"], "Check the ending", "{history}");
        assert_eq!(history["turns"][4]["answer"], "ok-5", "{history}");
        assert_eq!(book.call_as(TERMINAL, &next)["reply"], "draft-resolved");
    }
}

#[test]
fn a_repeated_stop_reaches_the_waiting_prompt_report_and_whole_session_once_each() {
    let (mut book, thread, [first, second]) = working();
    compare(&mut book, &thread, &second);
    begin(&mut book, &thread, Start::Report(2));
    let prompt = json!({"op":"stop","thread":thread,"turn":3});
    assert_eq!(book.call(prompt.clone())["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), Some(3))]);
    assert_eq!(book.call(prompt.clone())["reply"], "ok");
    assert!(task_cancellations(&book.harness).is_empty());
    stop(&mut book, &thread, &first);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), None)]);
    let whole = json!({"op":"stop","thread":thread});
    assert_eq!(book.call(whole.clone())["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    assert!(book.harness.take_cancelled_prompts().is_empty());
    assert_eq!(book.call(whole)["reply"], "ok");
    assert_eq!(book.call(prompt)["reply"], "ok");
    assert!(task_cancellations(&book.harness).is_empty());
}

fn prompt_and_report_endings(thread: &str, report_first: bool) -> [HarnessEvent; 2] {
    let prompt = HarnessEvent::PromptFinished {
        thread_id: thread.into(),
        turn: 3,
        outcome: TurnOutcome::Stopped,
    };
    let report = HarnessEvent::OwnTurnFinished {
        thread_id: thread.into(),
        outcome: TurnOutcome::Done,
    };
    if report_first {
        [report, prompt]
    } else {
        [prompt, report]
    }
}

#[test]
fn goal_overlap_a_thread_stop_includes_the_prompt_on_the_wire_and_the_report() {
    for (prompt_first, helper) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut book, thread, [_, second]) = working();
        if helper {
            book.harness.push_event(task_helper(&thread, "working"));
        }
        compare(&mut book, &thread, &second);
        begin(&mut book, &thread, Start::Report(2));
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        let expected: &[&str] = if helper { &["helper", "book"] } else { &["book"] };
        assert_eq!(task_cancellations(&book.harness), expected);
        book.harness
            .push_events(prompt_and_report_endings(&thread, !prompt_first));
        book.svc.on_harness_readable(&mut book.log);
        let history = book.call(json!({"op":"resume","thread":thread}));
        for turn in &history["turns"].as_array().unwrap()[2..] {
            assert_eq!(turn["state"], "stopped", "{history}");
        }
        if helper {
            assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
            assert_eq!(parent_cancellations(&book), 0, "prompt_first = {prompt_first}");
            book.harness.push_event(task_helper(&thread, "done"));
            book.svc.on_harness_readable(&mut book.log);
        }
        book.assert_no_work();
    }
}

#[test]
fn message_behind_a_report_is_held_when_auto_is_refused() {
    for (start, report_first) in [
        (Start::Report(1), true),
        (Start::Report(1), false),
        (Start::Report(2), true),
        (Start::Report(2), false),
        (Start::Schedule, true),
        (Start::Schedule, false),
        (Start::Callback, true),
        (Start::Callback, false),
    ] {
        let scoped = matches!(start, Start::Report(2));
        let turn = if scoped { 3 } else { 2 };
        let held = if scoped { 2 } else { 1 };
        let mut book = Book::open();
        let thread = book.idle();
        if scoped {
            let goals = book.two_goals(&thread);
            let first = book.goal_work(&thread, &goals[0], "index", "Check references");
            assert_eq!(book.call_as(TERMINAL, &first)["turn"], 2);
            wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
            book.harness.set_session_mode("book", "ask-first");
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
            book.harness.take_calls();
        }
        let sent = book.call_as(
            TERMINAL,
            &json!({"op":"send","thread":thread,"text":"Compare endings","mode":"auto"}),
        );
        assert_eq!(sent["turn"], turn, "{sent}");
        assert!(
            book.harness
                .calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SetSessionMode {turn: Some(requested), mode, ..} if *requested == turn && mode == "auto"))
        );
        let refuse = |book: &mut Book| {
            book.harness.push_event(HarnessEvent::ModeSetFailed {
                thread_id: thread.clone(),
                turn: Some(turn),
                message: "Auto disabled by settings".into(),
            });
            book.svc.on_harness_readable(&mut book.log);
        };
        if !report_first {
            refuse(&mut book);
        }
        begin(&mut book, &thread, start);
        if report_first {
            refuse(&mut book);
        }
        book.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Report.".into(),
        });
        book.svc.on_harness_readable(&mut book.log);
        let record = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(record["turns"][held]["answer"], "", "{record}");
        assert_eq!(record["turns"][held + 1]["answer"], "Report.", "{record}");
        assert_eq!(record["turns"][held]["state"], "working", "{}", record["turns"][held]);
        assert!(
            record["turns"]
                .as_array()
                .unwrap()
                .iter()
                .any(|turn| turn["requests"].as_array().is_some_and(|requests| requests
                    .iter()
                    .any(|r| r["kind"] == "choose-access" && r["state"] == "waiting"))),
            "{record}"
        );
        book.harness.push_event(HarnessEvent::Exited);
        book.svc.on_harness_readable(&mut book.log);
        let record = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(record["turns"][held]["state"], "working", "{record}");
        assert_eq!(record["turns"][held]["requests"][0]["state"], "waiting", "{record}");
        assert_eq!(record["turns"][held + 1]["state"], "interrupted", "{record}");
    }
}

#[test]
fn a_report_during_a_second_auto_check_stays_off_the_unsent_message() {
    for separate_batches in [false, true] {
        let mut book = Book::open();
        let thread = book.idle();
        book.svc.hold_comparisons_for_test(separate_batches);
        let sent = book.call_as(
            TERMINAL,
            &json!({"op":"send","thread":thread,"text":"Compare endings","mode":"auto"}),
        );
        assert_eq!(sent["turn"], 2, "{sent}");
        book.harness.push_event(HarnessEvent::ModeSet {
            thread_id: thread.clone(),
            turn: Some(2),
        });
        if separate_batches {
            book.svc.on_harness_readable(&mut book.log);
        }
        book.harness.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.clone(),
            catalog: None,
            current_model: None,
            current_mode: Some("ask-first".into()),
            effort_changed: false,
        });
        book.svc.on_harness_readable(&mut book.log);
        let checks = |book: &Book| {
            book.harness
                .calls()
                .iter()
                .filter(|call| {
                    matches!(call,
                        RecordedCall::SetSessionMode { turn: Some(2), mode, .. }
                            if mode == "auto"
                    )
                })
                .count()
        };
        assert_eq!(checks(&book), if separate_batches { 1 } else { 2 });
        begin(&mut book, &thread, Start::Report(1));
        book.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Report.".into(),
        });
        book.svc.on_harness_readable(&mut book.log);
        if separate_batches {
            book.svc.hold_comparisons_for_test(false);
            finish(&mut book, &thread, "done");
            book.svc.on_wake(&mut book.log);
            assert_eq!(checks(&book), 2);
        }
        book.harness.push_event(HarnessEvent::ModeSetFailed {
            thread_id: thread.clone(),
            turn: Some(2),
            message: "Auto disabled by settings".into(),
        });
        book.svc.on_harness_readable(&mut book.log);
        let record = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(record["turns"][1]["answer"], "", "{record}");
        assert_eq!(record["turns"][1]["requests"][0]["kind"], "choose-access", "{record}");
        assert_eq!(record["turns"][1]["requests"][0]["state"], "waiting", "{record}");
        assert_eq!(record["turns"][2]["answer"], "Report.", "{record}");
        book.assert_no_work();
    }
}

#[test]
fn a_running_prompt_that_moves_into_auto_keeps_its_whole_answer() {
    let mut book = Book::open();
    let mut message = book.first(1, "Check the index");
    message["mode"] = json!("plan");
    let sent = book.call(message);
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(&mut book.svc, &book.harness, &mut book.log, thread, "book", "plan");
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 1);
    book.harness.report_own_turns();
    book.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: thread.into(),
            text: "Index ".into(),
        },
        HarnessEvent::CatalogUpdated {
            thread_id: thread.into(),
            catalog: None,
            current_model: None,
            current_mode: Some("auto".into()),
            effort_changed: false,
        },
        HarnessEvent::TextChunk {
            thread_id: thread.into(),
            text: "checked.".into(),
        },
        HarnessEvent::PromptFinished {
            thread_id: thread.into(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ]);
    book.svc.on_harness_readable(&mut book.log);
    let record = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(record["mode"], "auto", "{record}");
    assert_eq!(record["turns"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][0]["answer"], "Index checked.", "{record}");
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    assert_eq!(record["working"], false, "{record}");
}

#[test]
fn a_report_from_a_later_scheduled_turn_keeps_its_reference_before_and_after_a_choice() {
    for (answered, preparing) in [(false, false), (true, true), (true, false)] {
        let mut book = Book::open();
        let thread = book.idle();
        let mut catalog = one_model_catalog("example");
        catalog.modes = vec!["ask-first".into(), "auto".into()];
        book.harness.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.clone(),
            catalog: Some(catalog),
            current_model: Some("example".into()),
            current_mode: Some("ask-first".into()),
            effort_changed: false,
        });
        book.svc.on_harness_readable(&mut book.log);
        let sent = book.call_as(
            TERMINAL,
            &json!({"op":"send","thread":thread,"text":"Compare endings","mode":"auto"}),
        );
        assert_eq!(sent["turn"], 2, "{sent}");
        book.harness.push_event(HarnessEvent::ModeSetFailed {
            thread_id: thread.clone(),
            turn: Some(2),
            message: "Auto disabled by settings".into(),
        });
        let held = book.svc.on_harness_readable(&mut book.log);
        let card = held
            .broadcasts
            .iter()
            .find(|event| event.message["kind"] == "choose-access")
            .unwrap();
        begin(&mut book, &thread, Start::Schedule);
        finish(&mut book, &thread, "done");
        if answered {
            book.svc.hold_comparisons_for_test(preparing);
            let reply = book.call_as(
                TERMINAL,
                &json!({"op":"answer","thread":thread,"request":card.message["request"],"answer":"ask-first"}),
            );
            assert_eq!(reply["reply"], "ok", "{reply}");
            if preparing {
                book.assert_no_work();
            } else {
                wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
            }
        }
        begin(&mut book, &thread, Start::Report(3));
        book.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Report from the schedule.".into(),
        });
        book.svc.on_harness_readable(&mut book.log);
        let reference: String = book
            .db
            .query_row(
                "SELECT continuation_ref FROM turns WHERE thread_id=?1 AND turn_number=4",
                [&thread],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(reference, "report-3");
        finish(&mut book, &thread, "done");
        let record = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(record["turns"][1]["answer"], "", "{record}");
        assert_eq!(record["turns"][3]["answer"], "Report from the schedule.", "{record}");
        if preparing {
            begin(&mut book, &thread, Start::Schedule);
            finish(&mut book, &thread, "done");
            origin(&book, &thread, 5, None);
            book.assert_no_work();
            book.svc.hold_comparisons_for_test(false);
            wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
        }
        if answered {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
            let record = book.call(json!({"op":"resume","thread":thread}));
            assert_eq!(record["turns"][1]["answer"], "ok-2", "{record}");
            assert_eq!(record["working"], false, "{record}");
        } else {
            assert_eq!(record["turns"][1]["requests"][0]["state"], "waiting", "{record}");
            book.assert_no_work();
        }
    }
}

#[test]
fn a_turn_stop_before_restart_matches_the_prompt_under_a_report() {
    for whole_thread in [true, false] {
        let (mut book, thread, [_, second]) = working();
        compare(&mut book, &thread, &second);
        begin(&mut book, &thread, Start::Report(2));
        let request = if whole_thread {
            json!({"op":"stop","thread":thread})
        } else {
            json!({"op":"stop","thread":thread,"turn":3})
        };
        assert_eq!(book.call(request)["reply"], "ok");
        drop(book.svc);
        let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
        book.svc = svc;
        book.harness = harness;
        book.log = log;
        let history = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(history["turns"][2]["state"], "stopped", "{history}");
        assert_eq!(
            history["turns"][3]["state"],
            if whole_thread { "stopped" } else { "interrupted" },
            "{history}"
        );
        assert_eq!(history["turns"].as_array().unwrap().len(), 4);
        book.assert_no_work();
    }
}

fn waiting_with_another_goal_queued() -> (Book, String, Value) {
    let (mut book, thread, [first, second]) = working();
    compare(&mut book, &thread, &second);
    begin(&mut book, &thread, Start::Report(2));
    let queued = book.goal_work(&thread, &first, "ending", "Check the ending");
    let reply = book.call_as(TERMINAL, &queued);
    assert_eq!(reply["reply"], "queued", "{reply}");
    (book, thread, second)
}

#[test]
fn a_goal_stop_does_not_narrow_the_first_thread_stop_after_a_report() {
    let (mut book, thread, second) = waiting_with_another_goal_queued();
    stop(&mut book, &thread, &second);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), Some(3))]);
    finish(&mut book, &thread, "done");
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][0]["scope"]["queued"], 1, "{page}");
    let request = json!({"op":"stop","thread":thread,"turn":3});
    assert_eq!(book.call(request.clone())["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    assert!(book.harness.take_cancelled_prompts().is_empty());
    assert_eq!(book.call(request)["reply"], "ok");
    assert!(task_cancellations(&book.harness).is_empty());
    let page = book.call(book.goals(&thread));
    assert!(page["goals"][0]["scope"].is_null(), "{page}");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    book.svc.on_wake(&mut book.log);
    book.assert_no_work();
}

fn assert_saved_prompt_stop(book: &Book, thread: &str) {
    let mut query = book
        .db
        .prepare("SELECT t.turn_number FROM turns t JOIN meta m ON m.key='stopping_turn:'||t.id WHERE t.thread_id=?1")
        .unwrap();
    let saved = query
        .query_map([thread], |row| row.get::<_, i64>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(saved, [3]);
}

fn request_stop(book: &mut Book, request: &Value, fail: bool) {
    if fail {
        book.db
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
                 BEGIN SELECT RAISE(ABORT,'full'); END",
            )
            .unwrap();
    }
    let first = book.call(request.clone());
    if fail {
        assert_eq!(first["code"], "storage-error", "{first}");
        book.db.execute_batch("DROP TRIGGER full").unwrap();
    } else {
        assert_eq!(first["reply"], "ok", "{first}");
    }
}

#[test]
fn a_prompt_stop_retry_after_the_report_ends_does_not_cancel_the_parent_twice() {
    for (fail, goal_first) in [(true, false), (false, false), (false, true)] {
        let (mut book, thread, second) = waiting_with_another_goal_queued();
        if goal_first {
            stop(&mut book, &thread, &second);
        }
        let prompt = json!({"op":"stop","thread":thread,"turn":3});
        request_stop(&mut book, &prompt, fail);
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), Some(3))]);
        finish(&mut book, &thread, "done");
        assert!(task_cancellations(&book.harness).is_empty());
        let retry = book.call(prompt);
        assert_eq!(retry["reply"], "ok", "{retry}");
        assert!(task_cancellations(&book.harness).is_empty(), "failed write = {fail}");
        let page = book.call(book.goals(&thread));
        assert_eq!(page["goals"][0]["scope"]["queued"], 1, "{page}");
        assert_saved_prompt_stop(&book, &thread);
        let whole = json!({"op":"stop","thread":thread});
        assert_eq!(book.call(whole)["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        assert!(book.harness.take_cancelled_prompts().is_empty());
    }
}

#[test]
fn a_new_stop_reaches_the_idle_parent_after_a_stopped_run_spared_an_older_helper() {
    for (report, whole) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut book, thread, [_, second]) = working();
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        if report {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
            begin(&mut book, &thread, Start::Report(3));
            stop(&mut book, &thread, &second);
            assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), None)]);
            finish(&mut book, &thread, "stopped");
        } else {
            assert_eq!(book.call(json!({"op":"stop","thread":thread,"turn":3}))["reply"], "ok");
            book.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: thread.clone(),
                turn: 3,
                outcome: TurnOutcome::Stopped,
            });
            book.svc.on_harness_readable(&mut book.log);
        }
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        let mut request = json!({"op":"stop","thread":thread});
        if !whole {
            request["turn"] = json!(2);
        }
        assert_eq!(book.call(request.clone())["reply"], "ok");
        assert_eq!(
            task_cancellations(&book.harness),
            ["helper", "book"],
            "report {report}, whole {whole}"
        );
        assert_eq!(book.harness.take_cancelled_prompts().len(), usize::from(!whole));
        assert_eq!(book.call(request)["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 0);
    }
}

#[test]
fn a_prompt_stop_retry_after_both_turns_end_keeps_the_other_goal_queued() {
    for (report_first, exit_after) in [
        (true, None),
        (false, None),
        (true, Some(2)),
        (false, Some(2)),
        (true, Some(1)),
    ] {
        let (mut book, thread, _) = waiting_with_another_goal_queued();
        let request = json!({"op":"stop","thread":thread,"turn":3});
        assert_eq!(book.call(request.clone())["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        let endings = prompt_and_report_endings(&thread, report_first);
        book.harness
            .push_events(endings.into_iter().take(exit_after.unwrap_or(2)));
        book.svc.on_harness_readable(&mut book.log);
        if exit_after.is_some() {
            book.harness.push_event(HarnessEvent::Exited);
            book.svc.on_harness_readable(&mut book.log);
        }
        let page = book.call(book.goals(&thread));
        assert_eq!(page["goals"][0]["scope"]["queued"], 1, "{page}");
        assert_eq!(book.call(request)["reply"], "ok");
        assert!(task_cancellations(&book.harness).is_empty());
        let page = book.call(book.goals(&thread));
        assert_eq!(page["goals"][0]["scope"]["queued"], 1, "{page}");
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        let page = book.call(book.goals(&thread));
        assert!(page["goals"][0]["scope"].is_null(), "{page}");
    }
}

#[test]
fn a_report_after_a_numbered_stop_preserves_the_prompts_session_cancellation() {
    for (whole, fail) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut book, thread, [_, second]) = working();
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        let request = json!({"op":"stop","thread":thread,"turn":3});
        request_stop(&mut book, &request, fail);
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        begin(&mut book, &thread, Start::Report(2));
        finish(&mut book, &thread, "done");
        assert!(task_cancellations(&book.harness).is_empty());
        let retry = if whole {
            json!({"op":"stop","thread":thread})
        } else {
            request
        };
        assert_eq!(book.call(retry)["reply"], "ok");
        let expected: &[&str] = if whole { &["helper"] } else { &[] };
        assert_eq!(task_cancellations(&book.harness), expected);
    }
}

fn start_later_helper(book: &mut Book, thread: &str, turn: Option<u64>) {
    book.harness.push_event(HarnessEvent::SubagentUpdated {
        thread_id: thread.into(),
        harness_subagent_id: "later".into(),
        title: Some("Later".into()),
        state: Some("working".into()),
        error: None,
        launch: Some(crowbar_lever::harness::SubagentLaunch {
            turn,
            ..Default::default()
        }),
    });
    book.svc.on_harness_readable(&mut book.log);
}

#[test]
fn a_report_stop_retry_does_not_interrupt_the_idle_parent_after_both_runs_end() {
    for (report_first, older_done) in [(true, true), (false, true), (true, false), (false, false)] {
        let (mut book, thread, [_, second]) = working();
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        begin(&mut book, &thread, Start::Report(2));
        start_later_helper(&mut book, &thread, Some(4));
        let request = json!({"op":"stop","thread":thread,"turn":4});
        assert_eq!(book.call(request.clone())["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["later", "book"]);
        assert!(book.harness.take_cancelled_prompts().is_empty());
        book.harness
            .push_events(prompt_and_report_endings(&thread, report_first));
        if older_done {
            book.harness.push_event(task_helper(&thread, "done"));
        }
        book.svc.on_harness_readable(&mut book.log);
        let history = book.call(json!({"op":"resume","thread":thread}));
        for turn in [2, 3] {
            assert_eq!(history["turns"][turn]["state"], "stopped", "{history}");
        }
        assert!(task_cancellations(&book.harness).is_empty());
        assert_eq!(book.call(request)["reply"], "ok");
        let calls = task_cancellations(&book.harness);
        assert!(
            calls.iter().all(|id| id == "later"),
            "report first {report_first}, older done {older_done}: {calls:?}"
        );
        assert!(book.harness.take_cancelled_prompts().is_empty());
    }
}

#[test]
fn a_report_stop_retry_saves_the_restored_prompts_stop_before_replying() {
    let (mut book, thread, [_, second]) = working();
    compare(&mut book, &thread, &second);
    begin(&mut book, &thread, Start::Report(2));
    let stop = json!({"op":"stop","thread":thread,"turn":4});
    request_stop(&mut book, &stop, true);
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    finish(&mut book, &thread, "stopped");
    request_stop(&mut book, &stop, true);
    assert!(task_cancellations(&book.harness).is_empty());
    let reply = book.call(stop);
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(task_cancellations(&book.harness).is_empty());
    assert_saved_prompt_stop(&book, &thread);
}

#[test]
fn an_older_helpers_report_does_not_repeat_the_parent_interrupt_on_retry() {
    for (report, fail) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut book, thread, [_, second]) = working();
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        if report {
            begin(&mut book, &thread, Start::Report(2));
        }
        start_later_helper(&mut book, &thread, report.then_some(4));
        let request = json!({"op":"stop","thread":thread,"turn":if report { 4 } else { 3 }});
        request_stop(&mut book, &request, fail);
        assert_eq!(task_cancellations(&book.harness), ["later", "book"]);
        if report {
            finish(&mut book, &thread, "stopped");
        }
        book.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 3,
            outcome: TurnOutcome::Stopped,
        });
        book.harness.push_event(task_helper(&thread, "done"));
        book.svc.on_harness_readable(&mut book.log);
        begin(&mut book, &thread, Start::Report(2));
        finish(&mut book, &thread, "done");
        assert!(task_cancellations(&book.harness).is_empty());
        assert_eq!(book.call(request)["reply"], "ok");
        let calls = task_cancellations(&book.harness);
        assert!(
            calls.iter().all(|id| id == "later"),
            "report {report}, write failure {fail}: {calls:?}"
        );
        assert!(book.harness.take_cancelled_prompts().is_empty());
    }
}

#[test]
fn a_hold_during_a_report_preserves_the_restored_prompts_session_stop() {
    for hold_first in [false, true] {
        let (mut book, thread, [first, second]) = working();
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        assert_eq!(book.call(json!({"op":"stop","thread":thread,"turn":3}))["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        begin(&mut book, &thread, Start::Report(2));
        stop(&mut book, &thread, &first);
        assert_eq!(parent_cancellations(&book), 1);
        assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), None)]);
        if !hold_first {
            finish(&mut book, &thread, "stopped");
        }
        assert_eq!(book.call(json!({"op":"stop","thread":thread,"turn":2}))["reply"], "ok");
        if hold_first {
            finish(&mut book, &thread, "stopped");
        }
        assert_eq!(parent_cancellations(&book), 0);
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 0, "hold first {hold_first}");
    }
}

#[test]
fn a_waiting_prompts_helper_cannot_repeat_the_parent_interrupt_on_retry() {
    for (report_first, fail) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut book, thread, [_, second]) = working();
        compare(&mut book, &thread, &second);
        start_later_helper(&mut book, &thread, None);
        begin(&mut book, &thread, Start::Report(2));
        let prompt = json!({"op":"stop","thread":thread,"turn":3});
        request_stop(&mut book, &prompt, fail);
        assert_eq!(task_cancellations(&book.harness), ["later", "book"]);
        assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), Some(3))]);
        book.harness
            .push_events(prompt_and_report_endings(&thread, report_first));
        book.svc.on_harness_readable(&mut book.log);
        assert!(task_cancellations(&book.harness).is_empty());
        assert_eq!(book.call(prompt)["reply"], "ok");
        let calls = task_cancellations(&book.harness);
        let targets = book.harness.take_cancelled_prompts();
        assert!(
            !calls.iter().any(|id| id == "book") && targets.is_empty(),
            "report first {report_first}, failed write {fail}: {calls:?} {targets:?}"
        );
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 1);
        assert!(book.harness.take_cancelled_prompts().is_empty());
    }
}

#[test]
fn an_idle_parent_stop_retry_spares_a_later_turn_and_the_idle_session_after_it() {
    let (mut book, thread, [_, second]) = working_in(Book::open());
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let request = json!({"op":"stop","thread":thread,"turn":2});
    assert_eq!(book.call(request.clone())["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["helper", "book"]);
    assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), None)]);
    retry_after_personal_message(&mut book, &thread, request);
}

fn retry_after_personal_message(book: &mut Book, thread: &str, request: Value) {
    let spawns = book.harness.spawns();
    book.svc.on_wake(&mut book.log);
    assert!(!book.harness.calls().contains(&RecordedCall::KilledTree));
    let sent = book.call(json!({"op":"send","thread":thread,"text":"Again"}));
    assert_eq!(sent["turn"], 4, "{sent}");
    assert_eq!(book.harness.spawns(), spawns);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, thread, 4);
    let calls = book.harness.take_calls();
    assert!(
        calls
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 4, .. }))
    );
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
    assert_eq!(book.call(request.clone())["reply"], "ok");
    assert_eq!(parent_cancellations(book), 0);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, thread, 4);
    assert_eq!(book.call(request)["reply"], "ok");
    assert_eq!(parent_cancellations(book), 0);
    assert!(book.harness.take_cancelled_prompts().is_empty());
}

#[test]
fn a_numbered_stop_covered_by_an_earlier_stop_spares_the_idle_parent_after_a_message() {
    enum Finish {
        Before,
        Between,
        After,
    }

    for (finish, latest) in [
        (Finish::Before, false),
        (Finish::Before, true),
        (Finish::Between, false),
        (Finish::After, false),
        (Finish::After, true),
    ] {
        let (mut book, thread, [_, second]) = working_in(Book::open());
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        if latest {
            start_later_helper(&mut book, &thread, None);
        }
        if matches!(finish, Finish::Before) {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        let mut wider = json!({"op":"stop","thread":thread});
        if latest {
            wider["turn"] = json!(3);
        }
        assert_eq!(book.call(wider)["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 1);
        if matches!(finish, Finish::Between) {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        let numbered = json!({"op":"stop","thread":thread,"turn":2});
        assert_eq!(book.call(numbered.clone())["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 0);
        if matches!(finish, Finish::After) {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        retry_after_personal_message(&mut book, &thread, numbered);
        let whole = json!({"op":"stop","thread":thread});
        assert_eq!(book.call(whole.clone())["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 1);
        assert_eq!(book.call(whole)["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 0);
    }
}

#[test]
fn a_numbered_stop_beside_an_unrelated_prompt_can_reach_the_parent_once_idle() {
    let (mut book, thread, [_, second]) = working_in(Book::open());
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    let numbered = json!({"op":"stop","thread":thread,"turn":2});
    assert_eq!(book.call(numbered.clone())["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["helper"]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    assert_eq!(book.call(numbered.clone())["reply"], "ok");
    assert_eq!(parent_cancellations(&book), 1);
    assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), None)]);
    assert_eq!(book.call(numbered)["reply"], "ok");
    assert_eq!(parent_cancellations(&book), 0);
}

#[test]
fn a_session_stop_after_a_numbered_stop_covers_the_earlier_turn_on_retry() {
    enum Parent {
        Working,
        WriteFailed,
        Stopping,
        Idle,
        Latest,
        LatestWithHelper,
    }

    for parent in [
        Parent::Working,
        Parent::WriteFailed,
        Parent::Stopping,
        Parent::Idle,
        Parent::Latest,
        Parent::LatestWithHelper,
    ] {
        let (mut book, thread, [_, second]) = working_in(Book::open());
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        if matches!(parent, Parent::LatestWithHelper) {
            start_later_helper(&mut book, &thread, None);
        }
        let numbered = json!({"op":"stop","thread":thread,"turn":2});
        assert_eq!(book.call(numbered.clone())["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["helper"]);
        if matches!(parent, Parent::Idle) {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        if matches!(parent, Parent::Stopping) {
            assert_eq!(book.call(json!({"op":"stop","thread":thread,"turn":3}))["reply"], "ok");
            assert_eq!(task_cancellations(&book.harness), ["book"]);
        }
        let whole = json!({"op":"stop","thread":thread});
        let request = if matches!(parent, Parent::Latest | Parent::LatestWithHelper) {
            json!({"op":"stop","thread":thread,"turn":3})
        } else {
            whole.clone()
        };
        request_stop(&mut book, &request, matches!(parent, Parent::WriteFailed));
        assert_eq!(
            parent_cancellations(&book),
            usize::from(!matches!(parent, Parent::Stopping))
        );
        assert!(book.harness.take_cancelled_prompts().is_empty());
        if !matches!(parent, Parent::Idle) {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        retry_after_personal_message(&mut book, &thread, numbered);
        assert_eq!(book.call(whole.clone())["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 1);
        assert_eq!(book.call(whole)["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 0);
    }
}

#[test]
fn a_numbered_stop_during_a_report_keeps_the_waiting_prompts_session_interrupt() {
    for report_first in [false, true] {
        for (session, fail) in [(true, false), (true, true), (false, false)] {
            let (mut book, thread, [_, second]) = working_in(Book::open());
            book.harness.push_event(task_helper(&thread, "working"));
            compare(&mut book, &thread, &second);
            if session {
                request_stop(&mut book, &json!({"op":"stop","thread":thread,"turn":3}), fail);
                assert!(book.harness.take_cancelled_prompts().is_empty());
            } else {
                stop(&mut book, &thread, &second);
                assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), Some(3))]);
            }
            assert_eq!(task_cancellations(&book.harness), ["book"]);
            begin(&mut book, &thread, Start::Report(2));
            let earlier = json!({"op":"stop","thread":thread,"turn":2});
            assert_eq!(book.call(earlier.clone())["reply"], "ok");
            assert_eq!(task_cancellations(&book.harness), ["helper"]);
            for event in prompt_and_report_endings(&thread, report_first) {
                book.harness.push_event(event);
                book.svc.on_harness_readable(&mut book.log);
            }
            let history = book.call(json!({"op":"resume","thread":thread}));
            assert_eq!(history["turns"][2]["state"], "stopped");
            assert_eq!(history["turns"][3]["state"], "done");
            assert_eq!(book.call(earlier.clone())["reply"], "ok");
            assert_eq!(parent_cancellations(&book), usize::from(!session));
            assert_eq!(book.harness.take_cancelled_prompts().len(), usize::from(!session));
            assert_eq!(book.call(earlier)["reply"], "ok");
            assert_eq!(parent_cancellations(&book), 0);
        }
    }
}

#[test]
fn a_numbered_stop_shares_the_parent_interrupt_when_a_goal_stops_its_report() {
    for report in [false, true] {
        let (mut book, thread, [_, second]) = working_in(Book::open());
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        if report {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
            begin(&mut book, &thread, Start::Report(3));
        }
        let earlier = json!({"op":"stop","thread":thread,"turn":2});
        assert_eq!(book.call(earlier.clone())["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["helper"]);
        stop(&mut book, &thread, &second);
        assert_eq!(parent_cancellations(&book), 1);
        assert_eq!(
            book.harness.take_cancelled_prompts(),
            [("book".into(), (!report).then_some(3))]
        );
        if report {
            finish(&mut book, &thread, "stopped");
        } else {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        assert_eq!(book.call(earlier.clone())["reply"], "ok");
        assert_eq!(parent_cancellations(&book), usize::from(!report));
        assert_eq!(book.call(earlier)["reply"], "ok");
        assert_eq!(parent_cancellations(&book), 0);
    }
}

use super::*;

fn restart(mut book: Book) -> Book {
    drop(book.svc);
    let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
    book.svc = svc;
    book.harness = harness;
    book.log = log;
    book
}

fn pending(book: &Book, thread: &str) -> bool {
    book.db
        .query_row("SELECT needs_handoff FROM threads WHERE id=?1", [thread], |row| {
            row.get(0)
        })
        .unwrap()
}

fn missed_account(stop: bool) {
    let mut book = Book::open();
    let thread = book.idle();
    let [first, second] = book.two_goals(&thread);
    let mut book = restart(book);
    let sent = book.call(json!({"op":"send","thread":thread,"text":"First attempt"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    drive_harness_start(&mut book.svc, &mut book.log, &thread);
    book.harness.set_session_mode("fresh", "plan");
    book.harness.push_event(HarnessEvent::Initialized);
    book.svc.on_harness_readable(&mut book.log);
    book.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "fresh".into(),
        afresh: true,
        catalog: None,
        current_model: None,
    });
    book.svc.on_harness_readable(&mut book.log);
    assert!(
        book.harness
            .calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::SetSessionMode{turn:Some(2),mode,..} if mode=="ask-first"))
    );
    if stop {
        let stopped = book.call(json!({"op":"stop","thread":thread,"turn":2}));
        assert_eq!(stopped["reply"], "ok", "{stopped}");
    } else {
        book.harness.push_event(HarnessEvent::ModeSetFailed {
            thread_id: thread.clone(),
            turn: Some(2),
            message: "Mode unavailable".into(),
        });
        book.svc.on_harness_readable(&mut book.log);
    }
    let record = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(
        record["turns"][1]["state"],
        if stop { "stopped" } else { "failed" },
        "{record}"
    );
    assert!(
        !book
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
    );
    assert!(pending(&book, &thread));
    let mut book = restart(book);
    assert!(pending(&book, &thread));
    let next = book.call(json!({"op":"send","thread":thread,"text":"Continue with the proof","mode":"ask-first"}));
    assert_eq!(next["turn"], 3, "{next}");
    drive_init_and_session(
        &mut book.svc,
        &book.harness,
        &mut book.log,
        &thread,
        "fresh",
        "ask-first",
    );
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let prompts = book
        .harness
        .take_calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt {
                turn, context, text, ..
            } => Some((turn, context, text)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(prompts.len(), 1);
    let (turn, context, text) = &prompts[0];
    assert_eq!(*turn, 3);
    assert_eq!(text, "Continue with the proof");
    let context = context.as_ref().unwrap();
    for goal in [first, second] {
        assert!(context.contains(goal["goal"].as_str().unwrap()));
    }
    assert!(!context.contains("First attempt") && !context.contains("<thread-history>"));
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    assert!(!pending(&book, &thread));
}

#[test]
fn goal_handoff_stopping_a_fresh_session_before_delivery_preserves_the_account_across_restart() {
    missed_account(true);
}

#[test]
fn goal_handoff_a_failed_mode_check_in_a_fresh_session_keeps_the_account_until_delivery() {
    missed_account(false);
}

#[test]
fn goal_conversation_holds_the_message_when_auto_is_refused() {
    let mut book = Book::open();
    let thread = book.idle();
    book.two_goals(&thread);
    let mut book = restart(book);
    let sent = book.call(json!({"op":"send","thread":thread,"text":"First attempt","mode":"auto"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    drive_harness_start(&mut book.svc, &mut book.log, &thread);
    book.harness.set_session_mode("fresh", "plan");
    book.harness.push_event(HarnessEvent::Initialized);
    book.svc.on_harness_readable(&mut book.log);
    book.harness.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "fresh".into(),
        afresh: true,
        catalog: None,
        current_model: None,
    });
    book.svc.on_harness_readable(&mut book.log);
    assert!(
        book.harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SetSessionMode{turn:Some(2),mode,..} if mode=="auto"))
    );
    book.harness.push_event(HarnessEvent::ModeSetFailed {
        thread_id: thread.clone(),
        turn: Some(2),
        message: "Auto disabled by settings".into(),
    });
    book.svc.on_harness_readable(&mut book.log);
    let record = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"][1]["state"], "working", "{}", record["turns"][1]);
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
}

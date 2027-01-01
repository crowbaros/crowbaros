use super::*;
use crowbar_lever::harness::Failure;
use crowbar_protocol::lever::FailureCause;

fn failed_with_queue(cause: FailureCause) -> (Book, String, Value, Value) {
    let (mut book, thread, [first, second]) = working();
    let next = book.goal_work(&thread, &second, "other", "Compare endings");
    let queued = book.call_as(TERMINAL, &next);
    assert_eq!(queued["reply"], "queued", "{queued}");
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed(Failure::new("Try again later.", Some(cause))),
    });
    let ended = book.svc.on_harness_readable(&mut book.log);
    assert!(ended.broadcasts.iter().any(|event| {
        event.message["event"] == "failed" && event.message["turn"] == 2 && event.message["retry"].is_object()
    }));
    book.svc.on_wake(&mut book.log);
    book.assert_no_work();
    assert_eq!(latest_author(&book.db, &thread), (2, true));
    (book, thread, first, next)
}

fn release_queue(restart: bool) {
    let cause = if restart {
        FailureCause::Unreachable
    } else {
        FailureCause::UsageLimit
    };
    let (mut book, thread, first, next) = failed_with_queue(cause);
    stop(&mut book, &thread, &first);
    if restart {
        drop(book.svc);
        assert_eq!(latest_author(&book.db, &thread), (2, true));
        let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
        book.svc = svc;
        book.harness = harness;
        book.log = log;
        drive_init_and_session(
            &mut book.svc,
            &book.harness,
            &mut book.log,
            &thread,
            "book",
            "ask-first",
        );
    }
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][1]["scope"]["turn"], 3, "{page}");
    assert!(page["goals"][0].get("scope").is_none());
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    assert_eq!(book.call_as(TERMINAL, &next)["reply"], "draft-resolved");
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][1]["state"], "failed", "{history}");
    assert_eq!(history["turns"][2]["message"], "Compare endings");
    assert_eq!(latest_author(&book.db, &thread), (3, true));
}

#[test]
fn goal_continuation_a_goal_stop_releases_the_other_goal_after_a_usage_limit() {
    release_queue(false);
}

#[test]
fn goal_continuation_a_restart_releases_the_other_goal_after_an_unreachable_failure() {
    release_queue(true);
}

#[test]
fn goal_continuation_a_thread_stop_still_drops_the_queue_after_a_failure() {
    let (mut book, thread, first, _) = failed_with_queue(FailureCause::Unreachable);
    assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
    stop(&mut book, &thread, &first);
    book.svc.on_wake(&mut book.log);
    book.assert_no_work();
    assert_eq!(latest_author(&book.db, &thread), (2, true));
    let state: String = book
        .db
        .query_row("SELECT state FROM queued WHERE thread_id=?1", [&thread], |r| r.get(0))
        .unwrap();
    assert_eq!(state, "dropped");
}

#[test]
fn goal_continuation_a_scoped_helper_stop_does_not_interrupt_an_idle_main_session() {
    let (mut book, thread, [first, second]) = working();
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    stop(&mut book, &thread, &first);
    assert_eq!(task_cancellations(&book.harness), ["helper"]);
    book.harness.push_event(task_helper(&thread, "done"));
    book.svc.on_harness_readable(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(history["turns"][2]["state"], "done");
}

#[test]
fn a_wider_stop_reaches_an_idle_session_once_after_a_turn_stop_held_its_replies() {
    let (mut book, thread, [_, second]) = working();
    book.harness.push_event(task_helper(&thread, "working"));
    compare(&mut book, &thread, &second);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let scoped = json!({"op":"stop","thread":thread,"turn":2});
    assert_eq!(book.call(scoped.clone())["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["helper", "book"]);
    assert_eq!(book.harness.take_cancelled_prompts(), [("book".into(), None)]);
    assert_eq!(book.call(scoped)["reply"], "ok");
    assert!(book.harness.take_cancelled_prompts().is_empty());
    assert_eq!(parent_cancellations(&book), 0);
    let whole = json!({"op":"stop","thread":thread});
    assert_eq!(book.call(whole.clone())["reply"], "ok");
    assert_eq!(parent_cancellations(&book), 1);
    assert!(book.harness.take_cancelled_prompts().is_empty());
    assert_eq!(book.call(whole)["reply"], "ok");
    assert_eq!(parent_cancellations(&book), 0);
}

#[test]
fn a_numbered_stop_can_be_retried_on_either_side_of_the_parent_ending() {
    for active in [true, false] {
        let (mut book, thread, [_, second]) = working();
        book.harness.push_event(task_helper(&thread, "working"));
        compare(&mut book, &thread, &second);
        book.harness.push_event(HarnessEvent::SubagentUpdated {
            thread_id: thread.clone(),
            harness_subagent_id: "later".into(),
            title: Some("Later".into()),
            state: Some("working".into()),
            error: None,
            launch: Some(Default::default()),
        });
        book.svc.on_harness_readable(&mut book.log);
        if !active {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        let latest = json!({"op":"stop","thread":thread,"turn":3});
        assert_eq!(book.call(latest.clone())["reply"], "ok");
        assert_eq!(task_cancellations(&book.harness), ["later", "book"]);
        assert!(book.harness.take_cancelled_prompts().is_empty());
        if active {
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
        }
        assert_eq!(book.call(latest)["reply"], "ok");
        assert!(task_cancellations(&book.harness).iter().all(|sid| sid == "later"));
        assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        let sessions = task_cancellations(&book.harness);
        assert!(sessions.iter().any(|sid| sid == "helper"));
        assert_eq!(
            sessions.iter().filter(|sid| *sid == "book").count(),
            usize::from(active)
        );
    }
}

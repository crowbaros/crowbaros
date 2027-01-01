mod preparing;

use super::*;
use crowbar_lever::harness::OwnTurnSource;

enum Start {
    Schedule,
    Report(u64),
    Callback,
}

fn job(book: &Book, thread: &str) {
    let wait = json!({"wait":"w-scheduled","thread":thread,"on":"session","what":"Claude Code job"});
    book.harness
        .set_session_wait(Some(serde_json::from_value(wait).unwrap()));
}

fn begin(book: &mut Book, thread: &str, start: Start) {
    let heading = "Claude Code started a scheduled turn";
    let (message, source) = match start {
        Start::Schedule => {
            book.harness.set_session_wait(None);
            (heading, OwnTurnSource::Scheduled)
        }
        Start::Callback => (heading, OwnTurnSource::Callback),
        Start::Report(turn) => (
            "",
            OwnTurnSource::Report {
                turn,
                reference: format!("report-{turn}"),
            },
        ),
    };
    book.harness.report_own_turns();
    book.harness.push_event(HarnessEvent::OwnTurnBegan {
        thread_id: thread.into(),
        message: message.into(),
        source,
    });
    book.svc.on_harness_readable(&mut book.log);
}

fn origin(book: &Book, thread: &str, turn: i64, goal: Option<&Value>) {
    let (owner, revision): (Option<String>, Option<i64>) = book
        .db
        .query_row(
            "SELECT g.goal,g.revision FROM turns t LEFT JOIN goal_turns g
           ON g.thread=t.thread_id AND g.turn=t.turn_number
         WHERE t.thread_id=?1 AND t.turn_number=?2 AND t.origin='harness'",
            (thread, turn),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(owner.as_deref(), goal.map(|goal| goal["goal"].as_str().unwrap()));
    assert_eq!(revision, goal.map(|goal| goal["revision"].as_i64().unwrap()));
}

fn finish(book: &mut Book, thread: &str, state: &str) {
    book.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: thread.into(),
        outcome: TurnOutcome::Done,
    });
    book.svc.on_harness_readable(&mut book.log);
    let history = book.call(json!({"op":"resume","thread":thread}));
    let last = history["turns"].as_array().unwrap().last().unwrap();
    assert_eq!(last["origin"], "harness", "{history}");
    assert_eq!(last["state"], state, "{history}");
}

fn refused(book: &mut Book, thread: &str) {
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    book.harness.push_event(command_request(thread, 92));
    let effects = book.svc.on_harness_readable(&mut book.log);
    assert!(!asks_the_person(&effects));
    assert_eq!(permission_answers(&book.harness), [(92, None)]);
    finish(book, thread, "stopped");
}

#[test]
fn goal_harness_origin_a_session_job_runs_after_the_preceding_goal_stops() {
    let (mut book, thread, [first, _]) = working();
    job(&book, &thread);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    stop(&mut book, &thread, &first);
    assert!(task_cancellations(&book.harness).is_empty());
    begin(&mut book, &thread, Start::Schedule);
    assert!(task_cancellations(&book.harness).is_empty());
    origin(&book, &thread, 3, None);
    finish(&mut book, &thread, "done");
}

#[test]
fn goal_harness_origin_a_report_belongs_to_its_source_when_another_goal_was_last() {
    let (mut book, thread, [first, second]) = working();
    compare(&mut book, &thread, &second);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    begin(&mut book, &thread, Start::Report(2));
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][0]["scope"]["turn"], 4, "{status}");
    assert!(status["goals"][1].get("scope").is_none());
    origin(&book, &thread, 4, Some(&first));
    let reference: String = book
        .db
        .query_row(
            "SELECT continuation_ref FROM turns WHERE thread_id=?1 AND turn_number=4",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reference, "report-2");
    assert!(task_cancellations(&book.harness).is_empty());
    stop(&mut book, &thread, &first);
    refused(&mut book, &thread);
}

#[test]
fn goal_harness_origin_a_late_report_for_a_stopped_revision_stays_stopped_after_resume() {
    let (mut book, thread, [first, second]) = working();
    compare(&mut book, &thread, &second);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let sibling = book.call(book.goals(&thread))["goals"][1].clone();
    assert_eq!(sibling["goal"], second["goal"]);
    assert_eq!(sibling["routes"][0]["destination"], json!({"thread":thread,"turn":3}));
    assert_eq!(sibling["routes"][0]["sent"], true);
    stop(&mut book, &thread, &first);
    let resume = book.change(
        &thread,
        4,
        json!({"kind":"resume","goal":first["goal"],"expected_revision":2}),
    );
    assert_eq!(book.call(resume)["goal"]["state"], "open");
    assert!(task_cancellations(&book.harness).is_empty());
    begin(&mut book, &thread, Start::Report(2));
    refused(&mut book, &thread);
    origin(&book, &thread, 4, Some(&first));
    let status = book.call(book.goals(&thread));
    assert_eq!(status["goals"][0]["revision"], 3);
    assert_eq!(status["goals"][1], sibling);
}

#[test]
fn goal_harness_origin_a_callback_with_the_schedule_heading_still_obeys_goal_stop() {
    let (mut book, thread, [first, _]) = working();
    job(&book, &thread);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    stop(&mut book, &thread, &first);
    begin(&mut book, &thread, Start::Callback);
    refused(&mut book, &thread);
    origin(&book, &thread, 3, Some(&first));
}

#[test]
fn goal_harness_origin_a_whole_thread_stop_still_catches_a_scheduled_turn() {
    let (mut book, thread, _) = working();
    assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(task_cancellations(&book.harness), ["book"]);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    for retry in [false, true] {
        begin(&mut book, &thread, Start::Schedule);
        if retry {
            assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
        }
        refused(&mut book, &thread);
    }
}

#[test]
fn a_turn_stop_already_in_force_survives_restart_before_the_late_turn_confirms() {
    for whole_thread in [false, true] {
        let (mut book, thread, [first, _]) = working();
        if whole_thread {
            assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
            assert_eq!(task_cancellations(&book.harness), ["book"]);
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
            begin(&mut book, &thread, Start::Schedule);
        } else {
            job(&book, &thread);
            finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
            stop(&mut book, &thread, &first);
            begin(&mut book, &thread, Start::Report(2));
        }
        assert_eq!(task_cancellations(&book.harness), ["book"]);
        drop(book.svc);
        let (svc, harness, log, _) = build_service(&book.state, full_capabilities(), None);
        book.svc = svc;
        book.harness = harness;
        book.log = log;
        let history = book.call(json!({"op":"resume","thread":thread}));
        assert_eq!(history["turns"][1]["state"], "done");
        assert_eq!(history["turns"][2]["state"], "stopped", "whole thread: {whole_thread}");
        book.assert_no_work();
    }
}

fn separate_turns(start: Start, for_goal: bool) {
    let (mut book, thread, [first, second]) = working();
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    let origin_goal = matches!(start, Start::Report(2)).then_some(&first);
    begin(&mut book, &thread, start);
    origin(&book, &thread, 3, origin_goal);
    let next = if for_goal {
        book.goal_work(&thread, &second, "other", "Compare endings")
    } else {
        json!({"op":"send","thread":thread,"text":"Compare endings"})
    };
    let reply = book.call_as(TERMINAL, &next);
    assert_eq!(reply["reply"], "queued", "{reply}");
    let record = book.call(json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"].as_array().unwrap().len(), 3);
    assert_eq!(record["turns"][2]["state"], "working");
    book.assert_no_work();
    book.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: thread.clone(),
        outcome: TurnOutcome::Done,
    });
    book.svc.on_harness_readable(&mut book.log);
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 4);
    let page = book.call(book.goals(&thread));
    assert!(page["goals"][0].get("scope").is_none(), "{page}");
    assert_eq!(page["goals"][1]["scope"]["turn"].as_u64(), for_goal.then_some(4));
    let calls = book.harness.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, RecordedCall::CancelSession { .. }))
    );
    let prompts: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { turn, text, .. } => Some((*turn, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, [(4, "Compare endings")]);
}

#[test]
fn goal_review_one_goal_cannot_take_over_another_goals_live_report() {
    separate_turns(Start::Report(2), true);
}

#[test]
fn goal_review_an_ordinary_prompt_cannot_take_over_a_goals_live_report() {
    separate_turns(Start::Report(2), false);
}

#[test]
fn goal_review_a_goal_cannot_take_over_an_unscoped_report() {
    separate_turns(Start::Report(1), true);
}

#[test]
fn goal_review_a_goal_cannot_take_over_a_scheduled_run() {
    separate_turns(Start::Schedule, true);
}

#[test]
fn goal_review_a_goal_page_distinguishes_session_jobs_from_stoppable_work() {
    let (mut book, thread, [first, _]) = working();
    job(&book, &thread);
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 2);
    for peer in [DRAWER, TERMINAL] {
        let page = book.call_as(peer, &book.goals(&thread));
        assert_eq!(page["session_jobs"], true, "{page}");
        assert!(page["goals"][0].get("scope").is_none(), "{page}");
    }
    stop(&mut book, &thread, &first);
    let page = book.call(book.goals(&thread));
    assert_eq!(page["session_jobs"], true, "{page}");
    assert_eq!(book.call(json!({"op":"stop","thread":thread}))["reply"], "ok");
    let page = book.call(book.goals(&thread));
    assert_ne!(page["session_jobs"], true, "{page}");
}

#[test]
fn goal_review_restart_drains_another_goals_queue_after_the_stopped_ending_commits() {
    let (mut book, thread, [first, second]) = working();
    let next = book.goal_work(&thread, &second, "pending", "Compare endings");
    let queued = book.call_as(TERMINAL, &next);
    assert_eq!(queued["reply"], "queued", "{queued}");
    stop(&mut book, &thread, &first);
    book.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    book.svc.on_harness_readable(&mut book.log);
    drop(book.svc);
    let saved: (String, String) = book.db.query_row(
        "SELECT t.state,q.state FROM turns t JOIN queued q ON q.thread_id=t.thread_id AND q.turn_number=t.turn_number
         WHERE q.id=?1", [queued["queued"].as_str().unwrap()], |row| Ok((row.get(0)?,row.get(1)?))
    ).unwrap();
    assert_eq!(saved, ("stopped".into(), "queued".into()));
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
    wait_for_project_prompt(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    let page = book.call(book.goals(&thread));
    assert_eq!(page["goals"][1]["scope"]["turn"], 3, "{page}");
    finish_turn(&mut book.svc, &book.harness, &mut book.log, &thread, 3);
    assert_eq!(book.call_as(TERMINAL, &next)["reply"], "draft-resolved");
    assert_eq!(latest_author(&book.db, &thread), (3, true));
}

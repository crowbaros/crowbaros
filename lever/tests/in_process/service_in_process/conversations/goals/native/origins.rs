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
    assert_eq!(status["goals"][1], second);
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
    begin(&mut book, &thread, Start::Schedule);
    refused(&mut book, &thread);
}

use super::*;

#[derive(Clone, Copy, Debug)]
enum Owner {
    Open,
    Unreadable,
    Goal,
    Assignment,
}

fn check_callback(owner: Owner, failure: HeldReportFailure) {
    let dir = TempDir::new();
    let (mut svc, harness, mut log, db, thread) = assigned_turn(&dir);
    harness.report_own_turns();
    harness.push_event(reader(&thread, "fresh", "working"));
    svc.on_harness_readable(&mut log);
    fail_turn_end(&db, failure);
    finish_turn(&mut svc, &harness, &mut log, &thread, 1);
    match owner {
        Owner::Goal => record_stopped_goal(&db, &thread),
        Owner::Assignment => db
            .execute_batch("UPDATE tasks SET stop_scope='task' WHERE id='check'")
            .unwrap(),
        Owner::Open => {}
        Owner::Unreadable => db.execute_batch("ALTER TABLE tasks RENAME TO offline_tasks").unwrap(),
    }
    fail_report_start(&db, failure);
    harness.take_cancelled_prompts();
    harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Callback.".into(),
    });
    svc.on_harness_readable(&mut log);
    restore_held_report_db(&db, failure);
    if matches!(owner, Owner::Unreadable) {
        db.execute_batch("ALTER TABLE offline_tasks RENAME TO tasks").unwrap();
    }
    let cancelled = harness.take_cancelled_prompts();
    if matches!(owner, Owner::Goal | Owner::Assignment) {
        assert_eq!(cancelled, [("s-review".into(), None)], "{owner:?}");
        let record = svc
            .handle_request(PERSON, true, false, &json!({"op":"resume","thread":thread}), &mut log)
            .reply
            .unwrap();
        assert_eq!(record["turns"][0]["answer"], "ok-1", "{record}");
    } else {
        assert!(cancelled.is_empty(), "{owner:?} {cancelled:?}");
    }
}

#[test]
fn stopped_goals_and_assignments_stop_their_callbacks_despite_recording_failures() {
    for owner in [Owner::Goal, Owner::Assignment] {
        for failure in [
            HeldReportFailure::End,
            HeldReportFailure::Read,
            HeldReportFailure::Insert,
        ] {
            check_callback(owner, failure);
        }
    }
}

#[test]
fn recording_failures_leave_ordinary_callbacks_alone_even_when_the_owner_cannot_be_read() {
    for owner in [Owner::Open, Owner::Unreadable] {
        for failure in [HeldReportFailure::End, HeldReportFailure::Read] {
            check_callback(owner, failure);
        }
    }
}

#[test]
fn a_recovered_helper_can_confirm_its_end_while_its_record_is_unwritable() {
    for end in [None, Some("stopped"), Some("done")] {
        let mut rig = independent_message_with_helper_from(held_after_stop_with_own_turns(Duration::ZERO, false));
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        let thread = rig.thread.clone();
        rig.harness.take_calls();
        rig.harness.push_event(reader(&thread, "report-helper", "working"));
        rig.heard();
        assert_eq!(task_cancellations(&rig.harness), ["report-helper"]);
        restore_held_report_db(&db, HeldReportFailure::Insert);
        db.execute_batch(
            "CREATE TRIGGER deny_helper BEFORE INSERT ON subagents BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "More.".into(),
        });
        rig.heard();
        assert_eq!(rig.record()["turns"][2]["answer"], "More.");
        if let Some(state) = end {
            rig.harness.push_event(reader(&thread, "report-helper", state));
            rig.heard();
        }
        rig.harness.push_event(HarnessEvent::OwnTurnFinished {
            thread_id: thread.clone(),
            outcome: TurnOutcome::Stopped,
        });
        rig.heard();
        db.execute_batch("DROP TRIGGER deny_helper").unwrap();
        rig.harness.push_event(reader(&thread, "fresh", "done"));
        rig.heard();
        assert_eq!(rig.works(), end.is_none());
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], end.is_some());
        if end.is_some() {
            send_independent_message(&mut rig);
            rig.harness.register_subagent("nested", Some("report-helper"));
            rig.harness.push_event(reader(&thread, "nested", "working"));
            rig.heard();
            assert_eq!(task_cancellations(&rig.harness), ["nested"]);
            assert_eq!(rig.record()["turns"][3]["subagents"], json!([]));
            rig.harness.push_event(reader(&thread, "report-helper", "working"));
            rig.heard();
            assert!(task_cancellations(&rig.harness).is_empty());
            assert_eq!(rig.record()["turns"][3]["subagents"][0]["state"], "working");
        }
    }
}

use super::*;

#[test]
fn a_quiet_report_releases_the_session_while_independent_work_continues() {
    for command in [true, false] {
        for failure in [HeldReportFailure::None, HeldReportFailure::Insert] {
            let mut rig = held_after_stop(Duration::ZERO, false);
            send_independent_message(&mut rig);
            if command {
                rig.act("working");
                rig.act("background");
            } else {
                rig.harness.push_event(reader(&rig.thread, "fresh", "working"));
                rig.heard();
            }
            let db = begin_held_report(&mut rig, failure);
            restore_held_report_db(&db, failure);
            assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
            rig.svc.on_wake(&mut rig.log);
            let thread = rig.thread.clone();
            let sent = rig.ask(&json!({"op":"send","thread":thread,"text":"Next message."}));
            assert_eq!(sent["reply"], "sent", "command={command} {sent}");
            let next = if matches!(failure, HeldReportFailure::None) {
                4
            } else {
                3
            };
            wait_for_project_prompt(&mut rig.svc, &rig.harness, &mut rig.log, &thread, next);
            finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, next);
            if command {
                rig.act("done");
            } else {
                rig.harness.push_event(reader(&thread, "fresh", "done"));
                rig.heard();
            }
            rig.svc.on_wake(&mut rig.log);
            assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
            assert!(rig.harness.take_stopped_commands().is_empty());
            assert!(rig.harness.take_cancelled_prompts().is_empty());
            let record = rig.record();
            assert_eq!(
                record["turns"].as_array().unwrap().last().unwrap()["answer"],
                format!("ok-{next}"),
                "{record}"
            );
        }
    }
}

fn more_output(rig: &mut Rig) {
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "Still reporting.".into(),
    });
    rig.heard();
    assert!(rig.harness.take_cancelled_prompts().is_empty());
}

#[test]
fn an_open_report_command_prevents_a_second_cancellation() {
    for failure in [HeldReportFailure::None, HeldReportFailure::Insert] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let command = HarnessEvent::Act {
            thread_id: rig.thread.clone(),
            harness_call_id: "check".into(),
            is_new: true,
            kind: Some("command".into()),
            title: Some("cargo test".into()),
            state: Some("working".into()),
            detail: None,
        };
        let db = begin_report(&mut rig, failure, command);
        restore_held_report_db(&db, failure);
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        rig.svc.on_wake(&mut rig.log);
        more_output(&mut rig);
        assert_eq!(rig.record()["turns"][2]["answer"], "Still reporting.");
    }
}

#[test]
fn a_stopped_goals_report_keeps_its_source_while_its_helper_runs() {
    let mut rig = held_after_stop(Duration::ZERO, false);
    follow_up_after_stopping_goal(&mut rig);
    let thread = rig.thread.clone();
    rig.harness.push_event(reader(&thread, "fresh", "working"));
    rig.heard();
    let report = delayed_report(&rig);
    let db = begin_report(&mut rig, HeldReportFailure::Insert, report);
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
    rig.harness.take_calls();
    rig.harness.push_event(reader(&thread, "report-helper", "working"));
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["report-helper"]);
    rig.svc.on_wake(&mut rig.log);
    restore_held_report_db(&db, HeldReportFailure::Insert);
    more_output(&mut rig);
    rig.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: thread,
        outcome: TurnOutcome::Done,
    });
    rig.heard();
    let record = rig.record();
    assert_eq!(record["turns"][2]["state"], "stopped", "{record}");
    assert_eq!(record["turns"][1]["subagents"][0]["state"], "working", "{record}");
}

#[test]
fn a_pending_launch_keeps_the_first_report_cancellation() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
    rig.harness.push_event(sent_call(&rig.thread, 1));
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    restore_held_report_db(&db, HeldReportFailure::Insert);
    more_output(&mut rig);
}

#[test]
fn a_matched_report_helper_keeps_its_owner_after_the_call_finishes() {
    matched_report_helper(true);
}

#[test]
fn a_late_helper_of_the_same_report_keeps_the_session() {
    use crowbar_lever::harness::{LaunchEvent, SubagentLaunch};
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let thread = rig.thread.clone();
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    let launch = |event| HarnessEvent::Launch {
        thread_id: thread.clone(),
        event,
    };
    rig.harness.push_events([
        sent_call(&thread, 1),
        launch(LaunchEvent::Started { run: 2, calls: vec![1] }),
        launch(LaunchEvent::Finished {
            call: 1,
            unresolved: Vec::new(),
        }),
    ]);
    rig.heard();
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.svc.on_wake(&mut rig.log);
    rig.harness.take_calls();
    rig.harness.push_event(HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: "later".into(),
        title: Some("later".into()),
        state: Some("working".into()),
        error: None,
        launch: Some(SubagentLaunch {
            run: Some(2),
            ..Default::default()
        }),
    });
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["later"]);
    let sent = rig.ask(&json!({"op":"send","thread":thread,"text":"Next message."}));
    assert_eq!(sent["code"], "working", "{sent}");
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
    more_output(&mut rig);
    assert_eq!(rig.record()["turns"][2]["subagents"][0]["title"], "later");
}

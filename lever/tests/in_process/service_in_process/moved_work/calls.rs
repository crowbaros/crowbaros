use super::*;

fn helper_command(rig: &mut Rig, helper: &str, state: &str) {
    rig.harness.push_event(HarnessEvent::SubagentAct {
        thread_id: rig.thread.clone(),
        harness_subagent_id: helper.into(),
        subagent_title: None,
        harness_call_id: "check".into(),
        kind: Some("command".into()),
        title: Some("check".into()),
        state: Some(state.into()),
        detail: None,
    });
    rig.heard();
}

#[test]
fn an_unrecorded_report_spares_a_helpers_use_of_the_same_call() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    rig.act("working");
    helper_command(&mut rig, "fresh", "working");
    helper_command(&mut rig, "fresh", "background");
    restore_held_report_db(&db, HeldReportFailure::Insert);
    assert!(rig.harness.take_stopped_commands().is_empty());
    assert_eq!(
        rig.record()["turns"][1]["subagents"][0]["acts"][0]["state"],
        "background"
    );
}

#[test]
fn a_report_helpers_call_does_not_own_the_independent_turns_command() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    rig.act("working");
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    helper_command(&mut rig, "report-helper", "working");
    rig.act("background");
    restore_held_report_db(&db, HeldReportFailure::Insert);
    assert!(rig.harness.take_stopped_commands().is_empty());
    assert_eq!(rig.record()["turns"][1]["acts"][0]["state"], "background");
}

#[test]
fn a_later_helper_can_reuse_an_ended_reports_call() {
    for (session, moved) in [("another", false), ("report-helper", false), ("report-helper", true)] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        helper_command(&mut rig, "report-helper", "working");
        if moved {
            helper_command(&mut rig, "report-helper", "background");
            assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
        }
        restore_held_report_db(&db, HeldReportFailure::Insert);
        rig.harness.push_events([
            reader(&rig.thread, "report-helper", "cancelled"),
            HarnessEvent::OwnTurnFinished {
                thread_id: rig.thread.clone(),
                outcome: TurnOutcome::Stopped,
            },
        ]);
        rig.heard();
        send_independent_message(&mut rig);
        rig.harness
            .push_event(reader_with_turn(&rig.thread, session, "working", Some(3)));
        rig.heard();
        helper_command(&mut rig, session, "working");
        helper_command(&mut rig, session, "background");
        assert!(rig.harness.take_stopped_commands().is_empty());
        assert_eq!(
            rig.record()["turns"][2]["subagents"][0]["acts"][0]["state"],
            "background"
        );
    }
}

#[test]
fn a_report_does_not_claim_an_earlier_command_during_a_failed_read() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    rig.act("working");
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
    rig.act("background");
    rig.harness.push_event(reader(&rig.thread, "fresh", "done"));
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    assert!(rig.harness.take_stopped_commands().is_empty());
    db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    assert!(rig.harness.take_stopped_commands().is_empty());
    assert_eq!(rig.record()["turns"][1]["acts"][0]["state"], "background");
}

#[test]
fn a_report_does_not_claim_an_earlier_helper_during_a_failed_read() {
    for unreadable in [false, true] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        rig.harness.push_events([
            reader(&rig.thread, "earlier", "working"),
            reader(&rig.thread, "earlier", "done"),
        ]);
        rig.heard();
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        assert_eq!(task_cancellations(&rig.harness), ["s-1"]);
        if unreadable {
            db.execute_batch("ALTER TABLE subagents RENAME TO offline_subagents")
                .unwrap();
        }
        rig.harness.push_event(reader(&rig.thread, "earlier", "working"));
        rig.heard();
        if unreadable {
            db.execute_batch("ALTER TABLE offline_subagents RENAME TO subagents")
                .unwrap();
        }
        restore_held_report_db(&db, HeldReportFailure::Insert);
        assert!(task_cancellations(&rig.harness).is_empty(), "{unreadable}");
    }
}

#[test]
fn a_reports_command_can_move_to_the_background_after_its_turn_ends() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    rig.act("working");
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: rig.thread.clone(),
        outcome: TurnOutcome::Stopped,
    });
    rig.heard();
    rig.act("background");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    assert_eq!(rig.record()["turns"][1]["acts"], json!([]));
}

#[test]
fn a_report_cannot_stop_a_call_already_running_for_an_independent_helper() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    helper_command(&mut rig, "fresh", "working");
    helper_command(&mut rig, "fresh", "background");
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    rig.act("working");
    rig.act("background");
    restore_held_report_db(&db, HeldReportFailure::Insert);
    assert!(rig.harness.take_stopped_commands().is_empty());
    assert_eq!(
        rig.record()["turns"][1]["subagents"][0]["acts"][0]["state"],
        "background"
    );
    helper_command(&mut rig, "fresh", "done");
    rig.act("background");
    rig.act("background");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
}

#[test]
fn a_finished_report_helper_can_resume_without_a_known_launch_after_the_person_writes() {
    for (failure, launch) in [
        (HeldReportFailure::None, Some(Default::default())),
        (HeldReportFailure::Insert, Some(Default::default())),
        (HeldReportFailure::Insert, None),
    ] {
        let mut rig = independent_message_with_helper_from(held_after_stop_with_own_turns(Duration::ZERO, false));
        let thread = rig.thread.clone();
        let db = begin_held_report(&mut rig, failure);
        rig.harness.take_calls();
        rig.harness.push_event(reader(&thread, "report-helper", "working"));
        rig.heard();
        assert_eq!(task_cancellations(&rig.harness), ["report-helper"]);
        rig.harness.push_event(reader(&thread, "report-helper", "cancelled"));
        rig.heard();
        restore_held_report_db(&db, failure);
        rig.harness.push_event(HarnessEvent::OwnTurnFinished {
            thread_id: thread.clone(),
            outcome: TurnOutcome::Stopped,
        });
        rig.heard();
        assert_eq!(
            rig.ask(&json!({"op":"send", "thread":thread, "text":"Continue."}))["reply"],
            "sent"
        );
        rig.harness.take_calls();
        rig.harness.push_events([
            reader(&thread, "fresh", "done"),
            HarnessEvent::SubagentUpdated {
                thread_id: thread.clone(),
                harness_subagent_id: "report-helper".into(),
                title: Some("Reader".into()),
                state: Some("working".into()),
                error: None,
                launch,
            },
        ]);
        rig.heard();
        helper_command(&mut rig, "report-helper", "working");
        helper_command(&mut rig, "report-helper", "background");
        let turn = rig.record()["turns"].as_array().unwrap().len() as u64;
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, turn);
        rig.svc.on_wake(&mut rig.log);
        assert!(task_cancellations(&rig.harness).is_empty());
        assert!(rig.harness.take_stopped_commands().is_empty());
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
        let record = rig.record();
        let latest = record["turns"].as_array().unwrap().last().unwrap();
        assert_eq!(latest["subagents"][0]["acts"][0]["state"], "background", "{record}");
    }
}

#[test]
fn stop_finds_a_background_command_after_one_failed_read() {
    let mut rig = Rig::new(DEFAULT_STOP_TIMEOUT);
    let thread = rig.thread.clone();
    rig.act("working");
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
    rig.act("background");
    db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
    assert_eq!(rig.ask(&json!({"op":"watch"}))["working"], json!([thread]));
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
}

#[test]
fn a_cancelled_report_helper_releases_only_its_foreground_commands() {
    for background in [false, true] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        let thread = rig.thread.clone();
        helper_command(&mut rig, "report-helper", "working");
        if background {
            helper_command(&mut rig, "report-helper", "background");
        }
        rig.harness.push_event(reader(&thread, "report-helper", "cancelled"));
        rig.heard();
        restore_held_report_db(&db, HeldReportFailure::Insert);
        rig.svc.on_wake(&mut rig.log);
        let next = rig.ask(&json!({"op":"send","thread":thread,"text":"Next message."}));
        assert_eq!(next["reply"] == "sent", !background, "{next}");
    }
}

#[test]
fn restarting_a_helper_keeps_the_previous_runs_background_command_with_its_report() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let thread = rig.thread.clone();
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    helper_command(&mut rig, "report-helper", "working");
    helper_command(&mut rig, "report-helper", "background");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.harness.push_events([
        reader(&thread, "report-helper", "cancelled"),
        HarnessEvent::OwnTurnFinished {
            thread_id: thread.clone(),
            outcome: TurnOutcome::Stopped,
        },
    ]);
    rig.heard();
    send_independent_message(&mut rig);
    rig.harness
        .push_event(reader_with_turn(&thread, "report-helper", "working", Some(3)));
    rig.heard();
    helper_command(&mut rig, "report-helper", "background");
    assert_eq!(rig.record()["turns"][2]["subagents"][0]["acts"], json!([]));
    assert!(rig.harness.take_stopped_commands().is_empty());
    rig.harness.push_events([
        reader(&thread, "report-helper", "done"),
        reader(&thread, "fresh", "done"),
    ]);
    rig.heard();
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 3);
    assert!(rig.works());
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
}

#[test]
fn a_background_process_report_survives_a_failed_owner_read() {
    use crowbar_lever::channel::PeerProcess;
    use std::time::Instant;

    for recovery in ["stop", "wake", "repeat"] {
        let mut rig = Rig::new(DEFAULT_STOP_TIMEOUT);
        let thread = rig.thread.clone();
        rig.harness.set_process(
            &thread,
            PeerProcess {
                pid: u32::MAX,
                start_time: None,
            },
        );
        rig.act("working");
        let db = rusqlite::Connection::open(&rig.db).unwrap();
        db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
        rig.act("background");
        rig.harness.push_event(HarnessEvent::CommandProcess {
            thread_id: thread.clone(),
            harness_subagent_id: None,
            harness_call_id: "check".into(),
            pid: u32::MAX - 1,
        });
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
        if recovery == "repeat" {
            rig.act("background");
        }
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
        assert!(rig.works());
        if recovery == "stop" {
            assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
            assert!(rig.harness.take_stopped_commands().is_empty());
        }
        let deadline = Instant::now() + LIMIT;
        while rig.works() {
            rig.svc.on_wake(&mut rig.log);
            assert!(Instant::now() < deadline, "{recovery}");
            std::thread::sleep(Duration::from_millis(1));
        }
        let expected = if recovery == "stop" { "stopped" } else { "failed" };
        assert_eq!(rig.record()["turns"][0]["acts"][0]["state"], expected, "{recovery}");
    }
}

#[test]
fn a_recovered_report_watches_its_own_and_its_helpers_background_processes() {
    use crowbar_lever::channel::PeerProcess;
    use std::time::Instant;

    for helper in [None, Some("report-helper")] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let thread = rig.thread.clone();
        rig.harness.set_process(
            &thread,
            PeerProcess {
                pid: u32::MAX,
                start_time: None,
            },
        );
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        if let Some(session) = helper {
            helper_command(&mut rig, session, "working");
            helper_command(&mut rig, session, "background");
        } else {
            rig.act("working");
            rig.act("background");
        }
        rig.harness.push_event(HarnessEvent::CommandProcess {
            thread_id: thread.clone(),
            harness_subagent_id: helper.map(str::to_owned),
            harness_call_id: "check".into(),
            pid: u32::MAX - 1,
        });
        rig.heard();
        if helper.is_some() {
            rig.act("working");
            rig.act("done");
        }
        restore_held_report_db(&db, HeldReportFailure::Insert);
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "Recovered.".into(),
        });
        rig.heard();
        assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
        let deadline = Instant::now() + LIMIT;
        loop {
            rig.svc.on_wake(&mut rig.log);
            let record = rig.record();
            let report = &record["turns"][2];
            let owner = if helper.is_some() {
                &report["subagents"][0]
            } else {
                report
            };
            let act = &owner["acts"][0];
            if act["state"] != "background" || act["detail"].is_string() {
                assert_eq!(act["state"], "failed", "{record}");
                assert_eq!(record["turns"][1]["subagents"][0]["state"], "working");
                break;
            }
            assert!(Instant::now() < deadline, "{record}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn a_helpers_process_report_cannot_take_over_a_parent_command_with_the_same_call() {
    use crowbar_lever::channel::PeerProcess;

    let mut rig = Rig::new(DEFAULT_STOP_TIMEOUT);
    let thread = rig.thread.clone();
    rig.harness.set_process(
        &thread,
        PeerProcess {
            pid: u32::MAX,
            start_time: None,
        },
    );
    rig.act("working");
    rig.act("background");
    helper_command(&mut rig, "reader", "working");
    helper_command(&mut rig, "reader", "background");
    rig.harness.push_event(HarnessEvent::CommandProcess {
        thread_id: thread.clone(),
        harness_subagent_id: Some("reader".into()),
        harness_call_id: "check".into(),
        pid: u32::MAX - 1,
    });
    rig.heard();
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
}

fn stop_during_a_failed_command_read(older: bool) -> Rig {
    let mut rig = Rig::new(Duration::ZERO);
    rig.harness.report_own_turns();
    let thread = rig.thread.clone();
    rig.act("working");
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
    if older {
        assert_eq!(
            rig.ask(&json!({"op":"send","thread":thread,"text":"Next."}))["reply"],
            "sent"
        );
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 2);
    }
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
    rig.act("background");
    assert_eq!(rig.ask(&json!({"op":"watch"}))["working"], json!([thread]));
    let stopped = rig.ask(&json!({"op":"stop","thread":thread}));
    assert_eq!(stopped["code"], "storage-error", "{stopped}");
    db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
    rig
}

#[test]
fn a_thread_stop_during_a_failed_command_read_ends_an_overdue_command_from_any_turn() {
    for older in [false, true] {
        let mut rig = stop_during_a_failed_command_read(older);
        rig.svc.on_wake(&mut rig.log);
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.harness.take_stopped_commands(), ["check"], "{older}");
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false, "{older}");
        assert_eq!(rig.record()["turns"][0]["acts"][0]["state"], "stopped");
        assert!(!rig.works());
    }
}

fn stopped_with_an_earlier_command(timeout: Duration) -> Rig {
    let mut rig = Rig::new(timeout);
    let thread = rig.thread.clone();
    rig.act("working");
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
    assert_eq!(
        rig.ask(&json!({"op":"send","thread":thread,"text":"Next."}))["reply"],
        "sent"
    );
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    rig.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Stopped,
    });
    rig.heard();
    rig
}

#[test]
fn a_message_from_another_thread_keeps_the_stop_on_an_earlier_command() {
    for message in [false, true] {
        let mut rig = stopped_with_an_earlier_command(DEFAULT_STOP_TIMEOUT);
        if message {
            send_independent_message(&mut rig);
        }
        rig.act("background");
        assert_eq!(rig.harness.take_stopped_commands(), ["check"], "{message}");
    }
}

#[test]
fn a_thread_stop_survives_a_new_message_while_an_older_command_waits_for_recovery() {
    let mut rig = stopped_with_an_earlier_command(Duration::ZERO);
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
    rig.act("background");
    db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
    let sent = rig.ask(&json!({"op":"send","thread":rig.thread,"text":"Again."}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
}

#[test]
fn a_thread_stop_during_a_failed_command_read_still_stops_a_later_callback() {
    let mut rig = stop_during_a_failed_command_read(false);
    rig.harness.take_calls();
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "Late callback.".into(),
    });
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["s-1"]);
}

#[test]
fn a_thread_stop_covers_a_later_unreadable_command_from_an_earlier_turn() {
    let mut rig = Rig::new(Duration::ZERO);
    let thread = rig.thread.clone();
    rig.act("working");
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
    assert_eq!(
        rig.ask(&json!({"op":"send","thread":thread,"text":"Next."}))["reply"],
        "sent"
    );
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
    rig.act("background");
    db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    assert_eq!(rig.record()["turns"][0]["acts"][0]["state"], "stopped");
    assert!(!rig.works());
}

#[test]
fn a_scoped_stop_spares_another_turns_command_across_a_failed_read() {
    for late in [false, true] {
        let mut rig = Rig::new(Duration::ZERO);
        let thread = rig.thread.clone();
        rig.harness.push_event(reader(&thread, "reader", "working"));
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
        assert_eq!(
            rig.ask(&json!({"op":"send","thread":thread,"text":"Next."}))["reply"],
            "sent"
        );
        rig.act("working");
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 2);
        if late {
            assert_eq!(
                rig.ask(&json!({"op":"send","thread":thread,"text":"One more."}))["reply"],
                "sent"
            );
            finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 3);
        }
        let db = rusqlite::Connection::open(&rig.db).unwrap();
        db.execute_batch("ALTER TABLE acts RENAME TO offline_acts").unwrap();
        if !late {
            rig.act("background");
        }
        rig.harness.take_calls();
        let stopped = rig.ask(&json!({"op":"stop","thread":thread,"turn":1}));
        assert_eq!(stopped["code"], "storage-error", "{stopped}");
        let cancelled = task_cancellations(&rig.harness);
        assert!(cancelled.contains(&"reader".to_owned()), "{cancelled:?}");
        if late {
            rig.act("background");
        } else {
            assert_eq!(cancelled, ["reader"]);
        }
        db.execute_batch("ALTER TABLE offline_acts RENAME TO acts").unwrap();
        rig.svc.on_wake(&mut rig.log);
        assert!(rig.harness.take_stopped_commands().is_empty(), "{late}");
        assert_eq!(rig.record()["turns"][1]["acts"][0]["state"], "background");
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    }
}

mod quiet;
mod recovery;
mod storage;

use super::*;
use crowbar_lever::harness::ContextUsage;
use serde_json::Value;

mod calls;

const PERSON: u64 = 1;

struct Rig {
    svc: Service,
    harness: FakeHarnessHandle,
    log: Log,
    db: PathBuf,
    thread: String,
    dir: TempDir,
}

fn service(
    dir: &TempDir,
    harness: &FakeHarnessHandle,
    config: HarnessConfig,
    idle_timeout: Duration,
    stop_timeout: Duration,
) -> Service {
    Service::new(
        Store::open(&dir.0.join("lever.db"), unix_now()).unwrap(),
        Some(config),
        Box::new(harness.factory()),
        None,
        None,
        dir.0.join("tool.sock"),
        idle_timeout,
        stop_timeout,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    )
}

impl Rig {
    fn new(stop_timeout: Duration) -> Self {
        let mut rig = Self::open(HarnessKind::Acp, DEFAULT_IDLE_TIMEOUT, stop_timeout);
        rig.send();
        rig.start();
        rig
    }

    fn open(kind: HarnessKind, idle_timeout: Duration, stop_timeout: Duration) -> Self {
        let dir = TempDir::new();
        let db = dir.0.join("lever.db");
        let harness = FakeHarnessHandle::new(full_capabilities());
        let log = Log::open(dir.0.join("lever.log")).unwrap();
        let config = HarnessConfig { kind, ..fake_config() };
        Self {
            svc: service(&dir, &harness, config, idle_timeout, stop_timeout),
            harness,
            log,
            db,
            thread: String::new(),
            dir,
        }
    }

    fn send(&mut self) {
        let sent = self.ask(&json!({"op":"send","text":"run the tests","mode":"ask-first"}));
        sent["thread"].as_str().unwrap().clone_into(&mut self.thread);
    }

    fn start(&mut self) {
        drive_init_and_session(
            &mut self.svc,
            &self.harness,
            &mut self.log,
            &self.thread,
            "s-1",
            "ask-first",
        );
    }

    fn ask(&mut self, request: &Value) -> Value {
        self.svc
            .handle_request(PERSON, true, false, request, &mut self.log)
            .reply
            .unwrap()
    }

    fn act(&mut self, state: &str) -> Vec<Value> {
        self.harness.push_event(HarnessEvent::Act {
            thread_id: self.thread.clone(),
            harness_call_id: "check".into(),
            is_new: state == "working",
            kind: Some("command".into()),
            title: Some("cargo test".into()),
            state: Some(state.into()),
            detail: None,
        });
        self.heard()
    }

    fn heard(&mut self) -> Vec<Value> {
        let effects = self.svc.on_harness_readable(&mut self.log);
        effects.broadcasts.into_iter().map(|b| b.message).collect()
    }

    fn moved_after_its_turn(stop_timeout: Duration) -> Self {
        let mut rig = Self::new(stop_timeout);
        rig.act("working");
        rig.act("background");
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &rig.thread, 1);
        rig
    }

    fn record(&mut self) -> Value {
        let thread = self.thread.clone();
        self.ask(&json!({"op":"resume","thread":thread}))
    }

    fn works(&mut self) -> bool {
        let list = self.ask(&json!({"op":"list"}));
        let row = &list["threads"][0];
        assert_eq!(row["state"] == "working", row["working"] == true, "{row}");
        let record = self.record();
        assert_eq!(record["working"], row["working"], "{record}");
        let active = self.ask(&json!({"op":"watch"}));
        assert_eq!(active["working"] == json!([self.thread]), row["working"] == true);
        row["working"] == true
    }
}

#[test]
fn a_moved_command_keeps_its_thread_working_until_it_ends() {
    let mut rig = Rig::moved_after_its_turn(DEFAULT_STOP_TIMEOUT);
    assert!(rig.works());
    let record = rig.record();
    assert_eq!(record["turns"][0]["state"], "done", "{record}");
    assert_eq!(record["turns"][0]["acts"][0]["state"], "background", "{record}");
    let told = rig.act("done");
    assert!(
        told.iter()
            .any(|message| message["event"] == "activity" && message["working"] == json!([])),
        "{told:?}"
    );
    assert!(!rig.works());
}

#[test]
fn stop_and_stop_all_end_a_moved_command_once_its_turn_has_ended() {
    for all in [false, true] {
        let mut rig = Rig::moved_after_its_turn(DEFAULT_STOP_TIMEOUT);
        assert!(rig.harness.take_stopped_commands().is_empty());
        let thread = rig.thread.clone();
        let stopped = if all {
            rig.ask(&json!({"op":"stop-all"}))
        } else {
            rig.ask(&json!({"op":"stop","thread":thread}))
        };
        if all {
            assert_eq!(stopped["stopped"], json!([thread]), "{stopped}");
        } else {
            assert_eq!(stopped["reply"], "ok", "{stopped}");
        }
        assert_eq!(rig.harness.take_stopped_commands(), ["check"], "all: {all}");
        assert!(rig.works(), "it works until the harness says that it ended");
        rig.act("failed");
        assert!(!rig.works());
        let _ = if all {
            rig.ask(&json!({"op":"stop-all"}))
        } else {
            rig.ask(&json!({"op":"stop","thread":thread}))
        };
        assert!(
            rig.harness.take_stopped_commands().is_empty(),
            "nothing is left to stop"
        );
    }
}

#[test]
fn a_harness_that_ends_or_will_not_stop_a_moved_command_leaves_nothing_running() {
    for asked in [false, true] {
        let mut rig = Rig::moved_after_its_turn(Duration::ZERO);
        let thread = rig.thread.clone();
        if asked {
            rig.ask(&json!({"op":"stop","thread":thread}));
            rig.svc.on_wake(&mut rig.log);
        } else {
            rig.harness.push_event(HarnessEvent::Exited);
            rig.heard();
        }
        assert!(!rig.works());
        let act = &rig.record()["turns"][0]["acts"][0];
        let (state, why) = if asked {
            ("stopped", "Stopped.")
        } else {
            ("failed", "The harness ended before the command did.")
        };
        assert_eq!((&act["state"], &act["detail"]), (&json!(state), &json!(why)));
    }
}

#[test]
fn a_command_that_moves_after_a_stop_was_stopped() {
    let mut rig = Rig::new(DEFAULT_STOP_TIMEOUT);
    let thread = rig.thread.clone();
    rig.act("working");
    rig.ask(&json!({"op":"stop","thread":thread}));
    rig.act("background");
    rig.harness.push_events([
        HarnessEvent::PromptFinished {
            thread_id: thread,
            turn: 1,
            outcome: TurnOutcome::Stopped,
        },
        HarnessEvent::Exited,
    ]);
    rig.heard();
    assert_eq!(rig.record()["turns"][0]["acts"][0]["detail"], "Stopped.");
}

#[test]
fn a_stop_of_one_turn_leaves_a_command_of_another_running() {
    let mut rig = Rig::new(DEFAULT_STOP_TIMEOUT);
    let thread = rig.thread.clone();
    rig.harness.push_event(HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: "helper".into(),
        title: Some("Helper".into()),
        state: Some("working".into()),
        error: None,
        launch: None,
    });
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
    rig.ask(&json!({"op":"send","thread":thread,"text":"go on"}));
    rig.act("working");
    rig.act("background");
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 2);
    rig.harness.take_calls();

    rig.ask(&json!({"op":"stop","thread":thread,"turn":1}));
    let stopped = rig.harness.take_calls();
    let ended = |session: &str| {
        let session_id = session.to_owned();
        stopped.contains(&RecordedCall::CancelSession { session_id })
    };
    assert!(ended("helper") && !ended("s-1"), "{stopped:?}");
    assert!(rig.harness.take_stopped_commands().is_empty());
    assert_eq!(rig.record()["turns"][1]["acts"][0]["state"], "background");

    rig.ask(&json!({"op":"stop","thread":thread}));
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
}

fn reader(thread: &str, session: &str, state: &str) -> HarnessEvent {
    HarnessEvent::SubagentUpdated {
        thread_id: thread.into(),
        harness_subagent_id: session.into(),
        title: Some("Reader".into()),
        state: Some(state.into()),
        error: None,
        launch: None,
    }
}

fn held_after_stop_in(mut rig: Rig, timeout: Duration, background: bool) -> Rig {
    let thread = rig.thread.clone();
    rig.harness.push_event(reader(&thread, "reader", "working"));
    rig.heard();
    if background {
        rig.act("working");
        rig.act("background");
    }
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    rig.harness.push_events([
        reader(&thread, "reader", "cancelled"),
        HarnessEvent::PromptFinished {
            thread_id: thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Stopped,
        },
    ]);
    rig.heard();
    assert_eq!(rig.record()["turns"][0]["state"], "stopped");
    rig.harness.take_calls();
    std::thread::sleep(timeout);
    rig
}

fn held_after_stop(timeout: Duration, background: bool) -> Rig {
    held_after_stop_in(Rig::new(timeout), timeout, background)
}

fn held_after_stop_with_own_turns(timeout: Duration, background: bool) -> Rig {
    let mut rig = Rig::open(HarnessKind::Acp, DEFAULT_IDLE_TIMEOUT, timeout);
    rig.harness.report_own_turns();
    rig.send();
    rig.start();
    held_after_stop_in(rig, timeout, background)
}

#[test]
fn output_under_a_held_stop_cannot_buy_a_background_command_more_time() {
    let mut rig = held_after_stop(Duration::from_millis(150), true);
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "Report.".into(),
    });
    rig.heard();
    let record = rig.record();
    assert_eq!(record["turns"][1]["state"], "working", "{record}");
    rig.svc.on_wake(&mut rig.log);
    assert!(!rig.works());
}

fn send_independent_message(rig: &mut Rig) {
    let thread = rig.thread.clone();
    let send = json!({"op":"send","thread":thread,"text":"From a thread."});
    let sent = rig
        .svc
        .handle_thread_request(2, true, &thread, &send, &mut rig.log)
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    rig.harness.take_calls();
}

fn independent_message_with_helper_from(mut rig: Rig) -> Rig {
    send_independent_message(&mut rig);
    rig.harness.push_event(reader(&rig.thread, "fresh", "working"));
    rig.heard();
    rig
}

fn independent_message_with_helper(timeout: Duration) -> Rig {
    independent_message_with_helper_from(held_after_stop(timeout, false))
}

#[test]
fn a_new_message_from_another_thread_gets_time_to_stop_after_a_held_stop_expires() {
    let mut rig = independent_message_with_helper(Duration::from_secs(1));
    let thread = rig.thread.clone();
    rig.act("working");
    rig.act("background");
    rig.svc.on_wake(&mut rig.log);
    assert!(task_cancellations(&rig.harness).is_empty());
    assert!(rig.harness.take_stopped_commands().is_empty());
    assert_eq!(rig.record()["turns"][1]["state"], "working");
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(task_cancellations(&rig.harness), ["fresh", "s-1"]);
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    assert_eq!(rig.record()["turns"][1]["state"], "working");
}

#[test]
fn a_held_report_spares_an_independent_messages_helper_until_it_finishes() {
    for (chunks, reports_own_turns) in [
        (&["The ", "report."][..], false),
        (&["Report."][..], false),
        (&["Report."][..], true),
    ] {
        let quiet = chunks.len() == 1 && !reports_own_turns;
        let base = if reports_own_turns {
            held_after_stop_with_own_turns(Duration::ZERO, false)
        } else {
            held_after_stop(Duration::ZERO, false)
        };
        let mut rig = independent_message_with_helper_from(base);
        let thread = rig.thread.clone();
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 2);
        assert_eq!(rig.record()["turns"][1]["state"], "done");
        assert!(task_cancellations(&rig.harness).is_empty());
        for &text in chunks {
            rig.harness.push_event(HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: text.into(),
            });
            rig.heard();
        }
        rig.svc.on_wake(&mut rig.log);
        let record = rig.record();
        assert_eq!(record["turns"][1]["subagents"][0]["state"], "working", "{record}");
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        assert_eq!(record["turns"][2]["state"], if quiet { "stopped" } else { "working" });
        rig.harness.push_event(reader(&thread, "fresh", "done"));
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        let record = rig.record();
        assert_eq!(record["turns"][1]["subagents"][0]["state"], "done", "{record}");
        assert_eq!(record["turns"][2]["state"], "stopped", "{record}");
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], quiet);
    }
}

fn reader_with_turn(thread: &str, session: &str, state: &str, turn: Option<u64>) -> HarnessEvent {
    HarnessEvent::SubagentUpdated {
        thread_id: thread.into(),
        harness_subagent_id: session.into(),
        title: Some("Reader".into()),
        state: Some(state.into()),
        error: None,
        launch: turn.map(|turn| crowbar_lever::harness::SubagentLaunch {
            turn: Some(turn),
            ..Default::default()
        }),
    }
}

#[test]
fn a_finished_helper_does_not_stop_a_nested_helper_in_a_new_message() {
    for turn in [None, Some(2)] {
        let mut rig = held_after_stop(Duration::from_millis(300), false);
        let thread = rig.thread.clone();
        let send = json!({"op":"send","thread":thread,"text":"From a thread."});
        assert_eq!(
            rig.svc
                .handle_thread_request(2, true, &thread, &send, &mut rig.log)
                .reply
                .unwrap()["reply"],
            "sent"
        );
        rig.harness.take_calls();
        rig.harness.register_subagent("nested", Some("parent"));
        rig.harness
            .push_event(reader_with_turn(&thread, "parent", "completed", turn));
        rig.heard();
        rig.harness
            .push_event(reader_with_turn(&thread, "nested", "working", turn));
        rig.heard();
        assert!(
            task_cancellations(&rig.harness).is_empty(),
            "nested helper was cancelled for {turn:?}"
        );
        assert_eq!(rig.record()["turns"][1]["state"], "working");
    }
}

#[test]
fn a_late_report_that_keeps_streaming_under_a_held_stop_is_one_turn_with_one_deadline() {
    let timeout = Duration::from_secs(1);
    let mut rig = held_after_stop(timeout, false);
    for text in ["The ", "build ", "passed."] {
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: rig.thread.clone(),
            text: text.into(),
        });
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
    }
    let record = rig.record();
    assert_eq!(record["turns"].as_array().unwrap().len(), 2, "{record}");
    assert_eq!(record["turns"][1]["answer"], "The build passed.", "{record}");
    assert_eq!(record["turns"][1]["state"], "working", "{record}");
    std::thread::sleep(timeout);
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
    assert_eq!(rig.record()["turns"][1]["state"], "stopped");
}

#[test]
fn a_late_report_keeps_its_response_time_when_its_command_moves_to_the_background() {
    let mut rig = held_after_stop(Duration::from_secs(1), false);
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "Report.".into(),
    });
    rig.act("working");
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(task_cancellations(&rig.harness), ["s-1"]);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    assert_eq!(rig.record()["turns"][1]["state"], "working");
    rig.act("background");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    let record = rig.record();
    assert_eq!(record["turns"][1]["acts"][0]["state"], "background", "{record}");
}

#[test]
fn a_late_reports_helper_gets_the_reports_response_time() {
    let mut rig = held_after_stop(Duration::from_secs(1), false);
    rig.harness.push_events([
        HarnessEvent::TextChunk {
            thread_id: rig.thread.clone(),
            text: "Report.".into(),
        },
        HarnessEvent::SubagentUpdated {
            thread_id: rig.thread.clone(),
            harness_subagent_id: "fresh".into(),
            title: Some("Reader".into()),
            state: Some("working".into()),
            error: None,
            launch: Some(crowbar_lever::harness::SubagentLaunch {
                turn: Some(2),
                ..Default::default()
            }),
        },
    ]);
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["s-1", "fresh"]);
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    let record = rig.record();
    assert_eq!(record["turns"][1]["subagents"][0]["state"], "working", "{record}");
}

#[derive(Clone, Copy)]
enum HeldReportFailure {
    End,
    Read,
    Insert,
    None,
}

fn begin_held_report(rig: &mut Rig, failure: HeldReportFailure) -> rusqlite::Connection {
    let event = HarnessEvent::TextChunk {
        thread_id: rig.thread.clone(),
        text: "REPORT-WORDS".into(),
    };
    begin_report(rig, failure, event)
}

fn begin_report(rig: &mut Rig, failure: HeldReportFailure, event: HarnessEvent) -> rusqlite::Connection {
    let thread = rig.thread.clone();
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    fail_turn_end(&db, failure);
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 2);
    assert_eq!(rig.record()["turns"][1]["state"], "done");
    fail_report_start(&db, failure);
    rig.harness.take_calls();
    rig.harness.take_cancelled_prompts();
    rig.harness.push_event(event);
    rig.heard();
    db
}

fn fail_turn_end(db: &rusqlite::Connection, failure: HeldReportFailure) {
    if matches!(failure, HeldReportFailure::End) {
        db.execute_batch("CREATE TRIGGER deny_end BEFORE UPDATE OF state ON turns WHEN NEW.state='done' BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
            .unwrap();
    }
}

fn fail_report_start(db: &rusqlite::Connection, failure: HeldReportFailure) {
    match failure {
        HeldReportFailure::Read => db
            .execute_batch("ALTER TABLE threads RENAME TO offline_threads")
            .unwrap(),
        HeldReportFailure::Insert => db
            .execute_batch(
                "CREATE TRIGGER deny_begin BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap(),
        HeldReportFailure::End | HeldReportFailure::None => {}
    }
}

fn restore_held_report_db(db: &rusqlite::Connection, failure: HeldReportFailure) {
    match failure {
        HeldReportFailure::Read => db
            .execute_batch("ALTER TABLE offline_threads RENAME TO threads")
            .unwrap(),
        HeldReportFailure::End => db.execute_batch("DROP TRIGGER deny_end").unwrap(),
        HeldReportFailure::Insert => db.execute_batch("DROP TRIGGER deny_begin").unwrap(),
        HeldReportFailure::None => {}
    }
}

fn held_report_with_recording_failure(failure: HeldReportFailure, helper: bool) -> Rig {
    let mut rig = held_after_stop(Duration::ZERO, false);
    send_independent_message(&mut rig);
    if helper {
        rig.harness.push_event(reader(&rig.thread, "fresh", "working"));
        rig.heard();
    }
    let db = begin_held_report(&mut rig, failure);
    restore_held_report_db(&db, failure);
    rig.svc.on_wake(&mut rig.log);
    rig
}

fn assert_held_report_recording_failure(failure: HeldReportFailure) {
    let mut rig = held_report_with_recording_failure(failure, true);
    let record = rig.record();
    assert_eq!(record["turns"][1]["answer"], "ok-2", "{record}");
    assert_eq!(record["turns"][1]["subagents"][0]["state"], "working", "{record}");
    let calls = rig.harness.take_calls();
    assert_eq!(
        calls
            .iter()
            .filter_map(|call| match call {
                RecordedCall::CancelSession { session_id } => Some(session_id.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        ["s-1"]
    );
    assert!(
        !calls.iter().any(|call| matches!(call, RecordedCall::KilledTree)),
        "{calls:?}"
    );
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
}

#[test]
fn a_held_report_that_cannot_be_saved_stops_without_further_output() {
    for failure in [
        HeldReportFailure::End,
        HeldReportFailure::Read,
        HeldReportFailure::Insert,
    ] {
        let mut rig = held_report_with_recording_failure(failure, false);
        assert_eq!(rig.record()["turns"][1]["answer"], "ok-2");
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
    }
}

#[test]
fn an_unrecorded_report_loses_its_deadline_only_when_confirmed() {
    for confirmed in [false, true] {
        let mut rig = held_report_with_recording_failure(HeldReportFailure::Insert, true);
        let thread = rig.thread.clone();
        if confirmed {
            rig.harness.push_event(HarnessEvent::OwnTurnFinished {
                thread_id: thread.clone(),
                outcome: TurnOutcome::Stopped,
            });
        }
        rig.harness.push_event(reader(&thread, "fresh", "done"));
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], confirmed);
        assert_eq!(rig.record()["turns"][1]["subagents"][0]["state"], "done");
        if confirmed {
            send_independent_message(&mut rig);
            rig.act("working");
            rig.act("background");
            assert!(rig.harness.take_stopped_commands().is_empty());
        }
    }
}

#[test]
fn a_wider_stop_keeps_the_unrecorded_reports_deadline() {
    let mut rig = held_report_with_recording_failure(HeldReportFailure::Insert, true);
    let thread = rig.thread.clone();
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    rig.harness.push_event(reader(&thread, "fresh", "cancelled"));
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
}

#[test]
fn a_wider_stop_spares_the_helpers_grace_period_after_another_failed_write() {
    let mut rig = independent_message_with_helper(Duration::from_secs(1));
    let thread = rig.thread.clone();
    let _db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread,
        text: "report.".into(),
    });
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    assert!(rig.harness.take_cancelled_prompts().is_empty());
}

#[test]
fn a_held_report_spares_a_scheduled_job_until_it_finishes() {
    let mut rig = held_after_stop(Duration::ZERO, false);
    send_independent_message(&mut rig);
    let thread = rig.thread.clone();
    rig.harness.set_session_wait(Some(
        serde_json::from_value(json!({"wait":"w-s","thread":thread,"on":"session","what":"Scheduled job"})).unwrap(),
    ));
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 2);
    rig.harness.take_cancelled_prompts();
    for text in ["Held ", "report."] {
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: text.into(),
        });
        rig.heard();
    }
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    rig.harness.set_session_wait(None);
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.record()["turns"][2]["state"], "stopped");
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
}

#[test]
fn a_held_report_waiting_for_confirmation_is_still_working() {
    let mut rig = held_after_stop(Duration::from_secs(1), false);
    send_independent_message(&mut rig);
    let thread = rig.thread.clone();
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    db.execute_batch("DROP TRIGGER deny_begin").unwrap();
    assert!(rig.works());
    rig.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: thread,
        outcome: TurnOutcome::Stopped,
    });
    rig.heard();
    assert!(!rig.works());
}

fn follow_up_after_stopping_goal(rig: &mut Rig) {
    let db = rusqlite::Connection::open(&rig.db).unwrap();
    let thread = &rig.thread;
    record_stopped_goal(&db, thread);
    let sent = rig.ask(&json!({"op":"send","thread":thread,"text":"Person follow-up."}));
    assert_eq!(sent["reply"], "sent", "{sent}");
}

fn record_stopped_goal(db: &rusqlite::Connection, thread: &str) {
    db.execute_batch(&format!(
        "INSERT INTO projects (id, name) VALUES ('p-1', 'proj');
         INSERT INTO project_conversations (project, thread) VALUES ('p-1', '{thread}');
         INSERT INTO project_goals (id, project, thread, turn) VALUES ('g-1', 'p-1', '{thread}', 1);
         INSERT INTO goal_keys (key_hash) VALUES (X'01'), (X'02');
         INSERT INTO goal_revisions (goal, revision, text, state, actor, action, changed, key_hash, digest)
           VALUES ('g-1', 1, 'goal', 'open', 'drawer', 'add', 1, X'01', X'11'),
                  ('g-1', 2, 'goal', 'stopped', 'drawer', 'stop', 2, X'02', X'22');
         INSERT INTO goal_turns (id, thread, turn, goal, revision) VALUES (1, '{thread}', 1, 'g-1', 1);"
    ))
    .unwrap();
}

fn delayed_report(rig: &Rig) -> HarnessEvent {
    HarnessEvent::OwnTurnBegan {
        thread_id: rig.thread.clone(),
        message: "Delayed report.".into(),
        source: crowbar_lever::harness::OwnTurnSource::Report {
            turn: 1,
            reference: "report".into(),
        },
    }
}

#[test]
fn a_held_report_cannot_wait_for_a_prompt_parked_behind_it() {
    for (own_turns, stopped_goal) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut rig = if own_turns {
            held_after_stop_with_own_turns(Duration::ZERO, false)
        } else {
            held_after_stop(Duration::ZERO, false)
        };
        if stopped_goal {
            follow_up_after_stopping_goal(&mut rig);
        } else {
            send_independent_message(&mut rig);
        }
        rig.harness.take_cancelled_prompts();
        rig.harness.push_event(delayed_report(&rig));
        rig.heard();
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: rig.thread.clone(),
            text: "Still streaming.".into(),
        });
        rig.heard();
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        rig.svc.on_wake(&mut rig.log);
        let record = rig.record();
        assert_eq!(record["turns"][2]["state"], "stopped", "{record}");
        assert_eq!(record["turns"][1]["state"], "interrupted", "{record}");
    }
}

#[test]
fn a_held_report_with_an_unsaved_end_stops_only_its_parent() {
    assert_held_report_recording_failure(HeldReportFailure::End);
}

#[test]
fn a_held_report_with_unreadable_metadata_stops_only_its_parent() {
    assert_held_report_recording_failure(HeldReportFailure::Read);
}

#[test]
fn a_held_report_with_an_unsaved_turn_stops_only_its_parent() {
    assert_held_report_recording_failure(HeldReportFailure::Insert);
}

#[test]
fn a_held_report_stops_only_its_parent_when_recording_succeeds() {
    assert_held_report_recording_failure(HeldReportFailure::None);
}

#[test]
fn a_held_report_reopened_after_recording_failure_keeps_its_deadline() {
    let mut rig = independent_message_with_helper(Duration::from_millis(100));
    let thread = rig.thread.clone();
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
    std::thread::sleep(Duration::from_millis(120));
    db.execute_batch("DROP TRIGGER deny_begin").unwrap();
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread,
        text: "second".into(),
    });
    rig.heard();
    let record = rig.record();
    assert_eq!(record["turns"][1]["answer"], "ok-2", "{record}");
    assert!(rig.harness.take_cancelled_prompts().is_empty());
    assert_eq!(record["turns"][2]["answer"], "second", "{record}");
    assert_eq!(record["turns"][2]["state"], "working", "{record}");
    rig.act("working");
    rig.act("background");
    assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
    rig.harness.push_event(reader(&rig.thread, "fresh", "done"));
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.record()["turns"][2]["state"], "stopped");
}

#[test]
fn a_prompt_waits_for_an_unrecorded_reports_confirmation() {
    for confirmed in [false, true] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let thread = rig.thread.clone();
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        db.execute_batch("DROP TRIGGER deny_begin").unwrap();
        let sent = rig.ask(&json!({"op":"send","thread":thread,"text":"New prompt."}));
        let calls = rig.harness.take_calls();
        assert!(
            !calls.iter().any(|c| matches!(c, RecordedCall::SendPrompt { .. })),
            "{sent} {calls:?}"
        );
        assert_eq!(sent["code"], "working", "{sent}");
        rig.svc.on_wake(&mut rig.log);
        assert!(
            !rig.harness
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
        );
        if !confirmed {
            rig.harness.push_event(HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: "Still reporting.".into(),
            });
            rig.heard();
            let record = rig.record();
            assert_eq!(record["turns"][2]["answer"], "Still reporting.", "{record}");
            assert_eq!(record["turns"][2]["origin"], "harness", "{record}");
        }
        rig.harness.push_event(HarnessEvent::OwnTurnFinished {
            thread_id: thread.clone(),
            outcome: TurnOutcome::Stopped,
        });
        rig.heard();
        let sent = rig.ask(&json!({"op":"send","thread":thread,"text":"New prompt."}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let next = if confirmed { 3 } else { 4 };
        wait_for_project_prompt(&mut rig.svc, &rig.harness, &mut rig.log, &thread, next);
        finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, next);
        let record = rig.record();
        let prompt = record["turns"].as_array().unwrap().last().unwrap();
        assert_eq!(prompt["message"], "New prompt.", "{record}");
        assert_eq!(prompt["answer"], format!("ok-{next}"), "{record}");
    }
}

fn with_unrecorded_report(mut check: impl FnMut(&mut Rig, &rusqlite::Connection, HeldReportFailure)) {
    for own in [false, true] {
        for failure in [
            HeldReportFailure::End,
            HeldReportFailure::Read,
            HeldReportFailure::Insert,
        ] {
            let mut rig = if own {
                held_after_stop_with_own_turns(Duration::ZERO, false)
            } else {
                held_after_stop(Duration::ZERO, false)
            };
            send_independent_message(&mut rig);
            let db = begin_held_report(&mut rig, failure);
            rig.harness.take_calls();
            check(&mut rig, &db, failure);
        }
    }
}

#[test]
fn an_unrecorded_report_cannot_be_taken_over_by_another_thread() {
    with_unrecorded_report(|rig, db, failure| {
        restore_held_report_db(db, failure);
        let thread = rig.thread.clone();
        let send = json!({"op":"send","thread":thread,"text":"Another thread."});
        let sent = rig
            .svc
            .handle_thread_request(2, true, &thread, &send, &mut rig.log)
            .reply
            .unwrap();
        assert_eq!(sent["code"], "working", "{sent}");
        assert!(
            !rig.harness
                .take_calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { .. }))
        );
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread,
            text: "More.".into(),
        });
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        let record = rig.record();
        assert_eq!(record["turns"][1]["answer"], "ok-2", "{record}");
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false, "{record}");
    });
}

#[test]
fn an_unrecorded_reports_new_helper_obeys_its_stop() {
    for restored in [false, true] {
        with_unrecorded_report(|rig, db, failure| {
            if restored {
                restore_held_report_db(db, failure);
            }
            rig.harness.push_event(reader(&rig.thread, "report-helper", "working"));
            rig.heard();
            if !restored {
                restore_held_report_db(db, failure);
            }
            rig.harness.push_event(reader(&rig.thread, "report-helper", "working"));
            rig.heard();
            assert_eq!(task_cancellations(&rig.harness), ["report-helper"], "{}", rig.record());
            assert_eq!(rig.record()["turns"][1]["subagents"], json!([]));
            rig.svc.on_wake(&mut rig.log);
            assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
        });
    }
}

#[test]
fn an_unrecorded_reports_new_command_obeys_its_stop() {
    for restored in [false, true] {
        with_unrecorded_report(|rig, db, failure| {
            rig.act("working");
            if restored {
                restore_held_report_db(db, failure);
            }
            rig.act("background");
            if !restored {
                restore_held_report_db(db, failure);
            }
            rig.act("background");
            assert_eq!(rig.harness.take_stopped_commands(), ["check"], "{}", rig.record());
            assert_eq!(rig.record()["turns"][1]["acts"], json!([]));
            rig.svc.on_wake(&mut rig.log);
            assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
        });
    }
}

#[test]
fn an_unrecorded_reports_children_are_distinct_from_an_independent_helper() {
    for recorded in [false, true] {
        let mut rig = independent_message_with_helper(Duration::ZERO);
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        let thread = rig.thread.clone();
        rig.harness.take_calls();
        rig.harness.push_events([
            reader(&thread, "report-helper", "working"),
            reader(&thread, "fresh", "working"),
        ]);
        rig.act("working");
        rig.act("background");
        restore_held_report_db(&db, HeldReportFailure::Insert);
        assert_eq!(task_cancellations(&rig.harness), ["report-helper"]);
        assert_eq!(rig.harness.take_stopped_commands(), ["check"]);
        if recorded {
            rig.harness.push_event(HarnessEvent::TextChunk {
                thread_id: thread.clone(),
                text: "More.".into(),
            });
            rig.heard();
            let record = rig.record();
            assert_eq!(record["turns"][2]["subagents"][0]["state"], "working", "{record}");
            assert_eq!(record["turns"][2]["acts"][0]["state"], "background", "{record}");
            rig.harness.push_event(reader(&thread, "report-helper", "working"));
            rig.act("background");
        }
        rig.harness.push_event(HarnessEvent::OwnTurnFinished {
            thread_id: thread.clone(),
            outcome: TurnOutcome::Stopped,
        });
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        assert!(task_cancellations(&rig.harness).is_empty());
        assert!(rig.harness.take_stopped_commands().is_empty());
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
        let record = rig.record();
        assert_eq!(record["turns"][1]["subagents"].as_array().unwrap().len(), 1, "{record}");
        assert_eq!(record["turns"][1]["subagents"][0]["state"], "working", "{record}");
        assert_eq!(record["turns"][1]["acts"], json!([]), "{record}");
        rig.harness.push_event(reader(&thread, "fresh", "done"));
        rig.heard();
        assert!(rig.works());
        rig.harness.push_event(reader(&thread, "report-helper", "cancelled"));
        rig.act("stopped");
        assert!(!rig.works());
    }
}

#[test]
fn an_unrecorded_report_applies_its_stop_to_a_helpers_command_once() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    let thread = rig.thread.clone();
    let command = |state: &str| HarnessEvent::SubagentAct {
        thread_id: thread.clone(),
        harness_subagent_id: "report-helper".into(),
        subagent_title: None,
        harness_call_id: "child-call".into(),
        kind: Some("command".into()),
        title: Some("check".into()),
        state: Some(state.into()),
        detail: None,
    };
    rig.harness.take_calls();
    rig.harness.push_events([command("working"), command("background")]);
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["report-helper"]);
    assert_eq!(rig.harness.take_stopped_commands(), ["child-call"]);
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "More.".into(),
    });
    rig.heard();
    let record = rig.record();
    assert_eq!(
        record["turns"][2]["subagents"][0]["acts"][0]["state"], "background",
        "{record}"
    );
    rig.harness.push_event(command("background"));
    rig.heard();
    assert!(task_cancellations(&rig.harness).is_empty());
    assert!(rig.harness.take_stopped_commands().is_empty());
}

#[test]
fn an_unrecorded_report_does_not_own_a_new_use_of_an_ended_call() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    rig.act("working");
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: rig.thread.clone(),
        outcome: TurnOutcome::Stopped,
    });
    rig.heard();
    send_independent_message(&mut rig);
    rig.act("working");
    rig.act("background");
    assert!(rig.harness.take_stopped_commands().is_empty());
    let record = rig.record();
    assert_eq!(record["turns"][2]["acts"][0]["state"], "background", "{record}");
}

#[test]
fn an_unrecorded_report_spares_an_earlier_command_and_nested_helper() {
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let thread = rig.thread.clone();
    rig.act("working");
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    rig.harness.take_calls();
    rig.harness.register_subagent("nested", Some("fresh"));
    rig.harness.push_event(reader(&thread, "nested", "working"));
    rig.act("background");
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.svc.on_wake(&mut rig.log);
    assert!(task_cancellations(&rig.harness).is_empty());
    assert!(rig.harness.take_stopped_commands().is_empty());
    let record = rig.record();
    assert_eq!(record["turns"][1]["subagents"].as_array().unwrap().len(), 2, "{record}");
    assert_eq!(record["turns"][1]["acts"][0]["state"], "background", "{record}");
    rig.harness
        .push_events([reader(&thread, "nested", "done"), reader(&thread, "fresh", "done")]);
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], true);
    rig.act("done");
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
}

fn assert_session_calls_across_report(fail: bool) {
    use crowbar_lever::harness::{LaunchEvent, SubagentLaunch};
    let mut rig = held_after_stop(Duration::from_millis(100), false);
    send_independent_message(&mut rig);
    let thread = rig.thread.clone();
    rig.harness.push_event(sent_call(&thread, 100));
    rig.heard();
    let db = begin_held_report(
        &mut rig,
        if fail {
            HeldReportFailure::Insert
        } else {
            HeldReportFailure::None
        },
    );
    rig.harness.push_event(sent_call(&thread, 101));
    rig.heard();
    if fail {
        db.execute_batch("DROP TRIGGER deny_begin").unwrap();
    }
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "second".into(),
    });
    rig.heard();
    let record = rig.record();
    assert_eq!(
        record["turns"][2]["answer"],
        if fail { "second" } else { "REPORT-WORDSsecond" },
        "{record}"
    );
    rig.harness.take_calls();
    let started = |run, call| HarnessEvent::Launch {
        thread_id: thread.clone(),
        event: LaunchEvent::Started { run, calls: vec![call] },
    };
    let helper = |session: &str, run| HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: session.into(),
        title: Some(session.into()),
        state: Some("working".into()),
        error: None,
        launch: Some(SubagentLaunch {
            run: Some(run),
            ..Default::default()
        }),
    };
    rig.harness.push_events([
        started(102, 100),
        helper("independent-helper", 102),
        started(103, 101),
        helper("report-helper", 103),
    ]);
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["report-helper"], "{}", rig.record());
}

#[test]
fn an_unrecorded_report_claims_only_its_own_session_launches() {
    for fail in [false, true] {
        assert_session_calls_across_report(fail);
    }
}

fn sent_call(thread: &str, call: u64) -> HarnessEvent {
    HarnessEvent::Launch {
        thread_id: thread.into(),
        event: crowbar_lever::harness::LaunchEvent::Sent {
            call,
            sender: crowbar_lever::harness::LaunchSender::Session,
        },
    }
}

fn reopened_harness_turn(stop_timeout: Duration, earlier_call: Option<u64>) -> Rig {
    let dir = TempDir::new();
    let (svc, harness, log, db) = build_with_timeouts(
        &dir,
        full_capabilities(),
        None,
        fake_config(),
        stop_timeout,
        Duration::ZERO,
    );
    let mut rig = Rig {
        svc,
        harness,
        log,
        db,
        thread: String::new(),
        dir,
    };
    rig.send();
    rig.start();
    let thread = rig.thread.clone();
    let helper = |session: &str, state: &str, owner| HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: session.into(),
        title: Some(session.into()),
        state: Some(state.into()),
        error: None,
        launch: (state == "working").then(|| crowbar_lever::harness::SubagentLaunch {
            turn: Some(owner),
            ..Default::default()
        }),
    };
    let report = || HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "Report.".into(),
    };
    rig.harness.push_event(helper("old", "working", 1));
    finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &thread, 1);
    rig.harness.push_events([helper("old", "done", 1), report()]);
    rig.heard();
    rig.svc.on_wake(&mut rig.log);
    assert_eq!(rig.record()["turns"][1]["state"], "done");
    rig.harness
        .push_events([helper("old", "working", 1), helper("new", "working", 2)]);
    rig.heard();
    if let Some(call) = earlier_call {
        rig.harness.push_event(sent_call(&thread, call));
        rig.heard();
    }
    rig.harness.take_calls();
    assert_eq!(rig.ask(&json!({"op":"stop","thread":thread,"turn":2}))["reply"], "ok");
    assert_eq!(task_cancellations(&rig.harness), ["new", "s-1"]);
    rig.harness
        .push_events([helper("new", "cancelled", 2), helper("old", "done", 1), report()]);
    rig.heard();
    let record = rig.record();
    assert_eq!(record["turns"].as_array().unwrap().len(), 2, "{record}");
    assert_eq!(record["turns"][1]["state"], "working", "{record}");
    rig
}

#[test]
fn a_finished_helpers_late_command_escalates_on_the_first_wake_after_the_turn_reopens() {
    let timeout = Duration::from_millis(150);
    let mut rig = reopened_harness_turn(timeout, None);
    let thread = rig.thread.clone();
    std::thread::sleep(timeout);
    rig.harness.push_event(HarnessEvent::SubagentAct {
        thread_id: thread.clone(),
        harness_subagent_id: "new".into(),
        subagent_title: None,
        harness_call_id: "late".into(),
        kind: Some("command".into()),
        title: Some("check".into()),
        state: Some("background".into()),
        detail: None,
    });
    rig.heard();
    assert_eq!(rig.harness.take_stopped_commands(), ["late"]);
    rig.svc.on_wake(&mut rig.log);
    let saved = rig.record();
    assert_eq!(saved["turns"][1]["state"], "working", "{saved}");
    let act = &saved["turns"][1]["subagents"][0]["acts"][0];
    assert_eq!(act["state"], "background", "{saved}");
    assert!(
        act["detail"]
            .as_str()
            .is_some_and(|v| v.contains("hasn’t stopped this command")),
        "{saved}"
    );
}

#[test]
fn a_reopened_harness_turn_receives_its_own_stop_when_the_older_helper_has_finished() {
    use crowbar_lever::harness::{LaunchEvent, SubagentLaunch};

    let mut rig = reopened_harness_turn(DEFAULT_STOP_TIMEOUT, Some(101));
    let thread = rig.thread.clone();
    let launch = |event| HarnessEvent::Launch {
        thread_id: thread.clone(),
        event,
    };
    let started = |run, call| launch(LaunchEvent::Started { run, calls: vec![call] });
    let reader = |session: &str, run| HarnessEvent::SubagentUpdated {
        thread_id: thread.clone(),
        harness_subagent_id: session.into(),
        title: Some(session.into()),
        state: Some("working".into()),
        error: None,
        launch: Some(SubagentLaunch {
            run: Some(run),
            ..Default::default()
        }),
    };
    rig.harness.push_events([
        sent_call(&thread, 102),
        started(103, 101),
        reader("late", 103),
        started(104, 102),
        reader("fresh", 104),
    ]);
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["late"]);
    let stop = json!({"op":"stop","thread":thread});
    assert_eq!(rig.ask(&stop)["reply"], "ok");
    assert_eq!(task_cancellations(&rig.harness), ["fresh", "s-1"]);
    assert_eq!(rig.ask(&stop)["reply"], "ok");
    assert!(task_cancellations(&rig.harness).is_empty());
}

#[test]
fn a_restart_settles_a_command_that_was_running_in_the_background() {
    let rig = Rig::moved_after_its_turn(DEFAULT_STOP_TIMEOUT);
    let store = Store::open(&rig.db, unix_now()).unwrap();
    let record = store.get_thread(&rig.thread).unwrap().unwrap();
    let act = &record.turns[0].acts[0];
    assert_eq!(act.state.as_str(), "failed");
    assert_eq!(act.detail.as_deref(), Some("Lever stopped before the command ended."));
}

#[test]
fn a_message_whose_fate_cannot_be_saved_is_told_as_uncertain_and_stays_so() {
    let mut rig = Rig::new(DEFAULT_STOP_TIMEOUT);
    let thread = rig.thread.clone();
    let saved = rig.ask(&json!({"op":"send","thread":thread,"text":"How is it going?"}));
    assert_eq!(saved["state"], "steering", "{saved}");
    let steer = rig
        .harness
        .take_calls()
        .into_iter()
        .find_map(|call| match call {
            RecordedCall::Steer { steer, .. } => Some(steer),
            _ => None,
        })
        .unwrap();
    rusqlite::Connection::open(&rig.db)
        .unwrap()
        .execute_batch("CREATE TRIGGER full BEFORE UPDATE ON queued BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
        .unwrap();
    rig.harness.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("The turn ended.".into()),
    });
    let told = rig.heard();
    let told = told
        .iter()
        .find(|message| message["event"] == "queued")
        .expect("its sender hears of it");
    assert_eq!(
        (&told["queued"], &told["state"]),
        (&saved["queued"], &json!("uncertain"))
    );
    let shown = &rig.record()["turns"][0]["queued"][0];
    assert_eq!(shown["state"], "uncertain", "{shown}");
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Work {
    Nothing,
    Turn,
    Subagent,
    MovedCommand,
    OwnBackground,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operation {
    NextMessage,
    MessageToAnotherHarness,
    ModelOfAnotherHarness,
    SettingsWithTheNextMessage,
    SettingsNow,
    IdleStop,
    IdleCompaction,
    AutomaticTurn,
    Retry,
    Finish,
    Delete,
}

impl Rig {
    fn beside(work: Work, operation: Operation) -> Self {
        let idle_timeout = match operation {
            Operation::IdleStop => Duration::ZERO,
            _ => DEFAULT_IDLE_TIMEOUT,
        };
        let mut rig = Self::open(HarnessKind::ClaudeCode, idle_timeout, DEFAULT_STOP_TIMEOUT);
        let mut instance = rig.ask(&json!({"op":"instances"}))["instances"][0].clone();
        instance["background_compaction"] = json!(true);
        let other = json!({"id":"other","name":"Other","kind":"acp","program":"example"});
        for change in [
            json!({"op":"update-instance","instance":instance}),
            json!({"op":"add-instance","instance":other}),
        ] {
            assert_eq!(rig.ask(&change)["reply"], "instance");
        }
        catalog::settle_instances(&mut rig.svc, &mut rig.log);
        rig.send();
        rig.start();
        let mut turn = 1;
        if operation == Operation::AutomaticTurn {
            finish_turn(&mut rig.svc, &rig.harness, &mut rig.log, &rig.thread, turn);
            rig.start_lever_again_with_a_timer_that_is_due();
            turn += 1;
        }
        rig.harness.take_calls();
        let thread = rig.thread.clone();
        rig.harness.push_events([
            HarnessEvent::Commands {
                thread_id: Some(thread.clone()),
                commands: vec![HarnessCommand {
                    name: "compact".into(),
                    ..Default::default()
                }],
            },
            HarnessEvent::ContextUsage {
                session_id: "s-1".into(),
                usage: Some(ContextUsage {
                    used: 800,
                    window: 1000,
                    compact_at: Some(1000),
                }),
            },
        ]);
        match work {
            Work::Nothing | Work::Turn => {}
            Work::Subagent => rig.harness.push_event(HarnessEvent::SubagentUpdated {
                thread_id: thread.clone(),
                harness_subagent_id: "helper".into(),
                title: Some("Helper".into()),
                state: Some("working".into()),
                error: None,
                launch: None,
            }),
            Work::MovedCommand => {
                rig.act("working");
                rig.act("background");
            }
            Work::OwnBackground => rig.harness.set_background_work(true),
        }
        if work != Work::Turn {
            rig.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: thread,
                turn,
                outcome: match operation {
                    Operation::Retry => TurnOutcome::Failed("Connection reset".into()),
                    _ => TurnOutcome::Done,
                },
            });
        }
        rig.heard();
        rig
    }

    fn start_lever_again_with_a_timer_that_is_due(&mut self) {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .execute(
                "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
                 VALUES ('w-clock',?1,'time','{\"every\":null,\"note\":\"Check the build log.\"}','Look again',0,1,1)",
                [&self.thread],
            )
            .unwrap();
        let config = HarnessConfig {
            kind: HarnessKind::ClaudeCode,
            ..fake_config()
        };
        self.svc = service(
            &self.dir,
            &self.harness,
            config,
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_STOP_TIMEOUT,
        );
        let sent = json!({"op":"send","thread":self.thread,"text":"go on"});
        assert_eq!(self.ask(&sent)["reply"], "sent");
        self.start();
    }

    fn change_settings(&mut self) {
        let mut instance = self.ask(&json!({"op":"instances"}))["instances"][0].clone();
        instance["env"] = json!({"DEMO_CHANGE":"1"});
        let saved = self.ask(&json!({"op":"update-instance","instance":instance}));
        assert_eq!(saved["reply"], "instance", "{saved}");
    }

    fn harness_ended(&mut self) -> bool {
        self.harness
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::Stopped | RecordedCall::KilledTree))
    }

    fn accepts(&mut self, request: &Value) -> bool {
        let reply = self
            .svc
            .handle_request(PERSON, true, false, request, &mut self.log)
            .reply;
        let Some(reply) = reply.filter(|reply| !reply["code"].is_null()) else {
            return true;
        };
        assert_eq!(reply["code"], "working", "{reply}");
        false
    }

    fn goes_ahead(&mut self, operation: Operation) -> bool {
        let thread = self.thread.clone();
        let next = json!({"op":"send","thread":thread,"text":"And now?"});
        match operation {
            Operation::NextMessage => self.accepts(&next) && !self.harness_ended(),
            Operation::MessageToAnotherHarness => {
                self.accepts(&json!({"op":"send","thread":thread,"text":"And now?","instance":"other"}))
            }
            Operation::ModelOfAnotherHarness => {
                self.accepts(&json!({"op":"set-model","thread":thread,"instance":"other","model":"alpha"}))
            }
            Operation::SettingsWithTheNextMessage => {
                self.change_settings();
                assert!(self.accepts(&next));
                self.harness_ended()
            }
            Operation::SettingsNow => {
                self.change_settings();
                self.svc.on_wake(&mut self.log);
                self.harness_ended()
            }
            Operation::IdleStop => {
                self.svc.on_wake(&mut self.log);
                self.svc.on_wake(&mut self.log);
                self.harness_ended()
            }
            Operation::IdleCompaction => {
                self.svc.on_wake(&mut self.log);
                let after = Duration::from_secs(31);
                !self.svc.compact_after_idle(after, &mut self.log).is_empty()
            }
            Operation::AutomaticTurn => {
                self.svc.on_wake(&mut self.log);
                self.harness
                    .take_calls()
                    .iter()
                    .any(|call| matches!(call, RecordedCall::SendPrompt { text, .. } if text.starts_with("Check the build log.\n\n[A wait you set came: At ") && text.contains(r#""at":1,"#)))
            }
            Operation::Retry => {
                self.accepts(&json!({"op":"send","thread":thread,"text":"","retry":{"turn":1,"repeat":true}}))
            }
            Operation::Finish => self.accepts(&json!({"op":"finish-thread","thread":thread,"turns":1,"finished":true})),
            Operation::Delete => self.accepts(&json!({"op":"delete","thread":thread})),
        }
    }
}

#[test]
fn each_operation_waits_for_what_the_thread_still_works_on() {
    use Operation::*;
    use Work::*;
    let shown = [Turn, Subagent, MovedCommand];
    let anything = [Turn, Subagent, MovedCommand, OwnBackground];
    let table: [(Operation, &[Work]); 11] = [
        (NextMessage, &[]),
        (MessageToAnotherHarness, &shown),
        (ModelOfAnotherHarness, &shown),
        (SettingsWithTheNextMessage, &shown),
        (SettingsNow, &anything),
        (IdleStop, &anything),
        (IdleCompaction, &anything),
        (AutomaticTurn, &shown),
        (Retry, &shown),
        (Finish, &shown),
        (Delete, &shown),
    ];
    let checks = table.map(|(operation, waits_for)| {
        let waits_for = waits_for.to_vec();
        let check = move || {
            for work in [Nothing, Turn, Subagent, MovedCommand, OwnBackground] {
                if operation == Retry && work == Turn {
                    continue;
                }
                let goes_ahead = Rig::beside(work, operation).goes_ahead(operation);
                assert_eq!(goes_ahead, !waits_for.contains(&work), "{operation:?} beside {work:?}");
            }
        };
        (operation, std::thread::spawn(check))
    });
    for (operation, check) in checks {
        check.join().unwrap_or_else(|_| panic!("{operation:?}"));
    }
}

#[test]
fn a_stopped_goals_report_spares_an_independent_helper_during_a_storage_failure() {
    for failure in [
        HeldReportFailure::None,
        HeldReportFailure::Insert,
        HeldReportFailure::End,
        HeldReportFailure::Read,
    ] {
        let mut rig = held_after_stop(Duration::ZERO, false);
        follow_up_after_stopping_goal(&mut rig);
        rig.harness.push_event(reader(&rig.thread, "fresh", "working"));
        rig.heard();
        let report = delayed_report(&rig);
        let db = begin_report(&mut rig, failure, report);
        restore_held_report_db(&db, failure);
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: rig.thread.clone(),
            text: "Still reporting.".into(),
        });
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        let record = rig.record();
        assert_eq!(record["turns"][1]["answer"], "ok-2", "{record}");
        assert_eq!(record["turns"][1]["subagents"][0]["state"], "working", "{record}");
        assert!(rig.harness.take_cancelled_prompts().is_empty());
        rig.harness.push_event(reader(&rig.thread, "fresh", "done"));
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
    }
}

#[test]
fn a_wider_stop_on_a_held_report_cannot_be_blocked_by_a_scheduled_job() {
    for failure in [HeldReportFailure::None, HeldReportFailure::Insert] {
        let mut rig = independent_message_with_helper_from(held_after_stop_with_own_turns(Duration::ZERO, false));
        let db = begin_held_report(&mut rig, failure);
        restore_held_report_db(&db, failure);
        rig.svc.on_wake(&mut rig.log);
        let thread = rig.thread.clone();
        assert_eq!(rig.ask(&json!({"op":"stop","thread":thread}))["reply"], "ok");
        rig.harness.set_session_wait(Some(
            serde_json::from_value(json!({"wait":"w-s","thread":thread,"on":"session","what":"Scheduled job"}))
                .unwrap(),
        ));
        rig.harness.push_event(reader(&thread, "fresh", "cancelled"));
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
        assert_eq!(rig.ask(&json!({"op":"status"}))["harness_started"], false);
    }
}

#[test]
fn a_second_report_after_a_quiet_wake_gets_its_own_cancellation() {
    for failure in [
        HeldReportFailure::None,
        HeldReportFailure::End,
        HeldReportFailure::Insert,
        HeldReportFailure::Read,
    ] {
        let mut rig = held_report_with_recording_failure(failure, true);
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        rig.svc.on_wake(&mut rig.log);
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: rig.thread.clone(),
            text: "Second report.".into(),
        });
        rig.heard();
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        assert_eq!(rig.record()["turns"][1]["subagents"][0]["state"], "working");
    }
}

#[test]
fn continued_output_or_an_expected_end_keeps_the_same_report_cancellation() {
    for own_turns in [false, true] {
        let mut rig = if own_turns {
            independent_message_with_helper_from(held_after_stop_with_own_turns(Duration::ZERO, false))
        } else {
            independent_message_with_helper(Duration::ZERO)
        };
        let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
        assert_eq!(rig.harness.take_cancelled_prompts(), [("s-1".into(), None)]);
        if !own_turns {
            rig.harness.push_event(HarnessEvent::TextChunk {
                thread_id: rig.thread.clone(),
                text: "More.".into(),
            });
            rig.heard();
        }
        rig.svc.on_wake(&mut rig.log);
        restore_held_report_db(&db, HeldReportFailure::Insert);
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: rig.thread.clone(),
            text: "Still reporting.".into(),
        });
        rig.heard();
        assert!(rig.harness.take_cancelled_prompts().is_empty());
        assert_eq!(rig.record()["turns"][1]["subagents"][0]["state"], "working");
    }
}

fn retained_report_helper(failure: HeldReportFailure, ended: bool, recovered: bool) -> Rig {
    let mut rig = independent_message_with_helper_from(held_after_stop_with_own_turns(Duration::ZERO, false));
    let db = begin_held_report(&mut rig, failure);
    let thread = rig.thread.clone();
    rig.harness.take_calls();
    rig.harness.push_event(reader(&thread, "report-helper", "working"));
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["report-helper"]);
    if ended {
        rig.harness.push_event(reader(&thread, "report-helper", "cancelled"));
        rig.heard();
    }
    restore_held_report_db(&db, failure);
    if recovered {
        rig.harness.push_event(HarnessEvent::TextChunk {
            thread_id: thread.clone(),
            text: "More.".into(),
        });
        rig.heard();
        assert_eq!(rig.record()["turns"][2]["origin"], "harness");
    }
    rig.harness.push_event(HarnessEvent::OwnTurnFinished {
        thread_id: thread,
        outcome: TurnOutcome::Stopped,
    });
    rig.heard();
    send_independent_message(&mut rig);
    rig
}

fn check_nested_report_helper(ended: bool, recovered: bool) {
    for failure in [HeldReportFailure::None, HeldReportFailure::Insert] {
        let mut rig = retained_report_helper(failure, ended, recovered);
        rig.harness.register_subagent("nested", Some("report-helper"));
        rig.harness.push_event(reader(&rig.thread, "nested", "working"));
        rig.heard();
        let record = rig.record();
        assert_eq!(task_cancellations(&rig.harness), ["nested"], "{record}");
        assert_eq!(
            record["turns"].as_array().unwrap().last().unwrap()["subagents"],
            json!([]),
            "{record}"
        );
        if recovered || matches!(failure, HeldReportFailure::None) {
            assert!(
                record["turns"][2]["subagents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|sub| sub["state"] == "working"),
                "{record}"
            );
        }
    }
}

#[test]
fn a_finished_retained_report_helper_keeps_its_children_on_the_same_stop() {
    for recovered in [false, true] {
        check_nested_report_helper(true, recovered);
    }
}

#[test]
fn a_live_retained_report_helper_owns_its_children_after_recovery() {
    for recovered in [true, false] {
        check_nested_report_helper(false, recovered);
    }
}

#[test]
fn a_finished_retained_report_helper_keeps_its_delayed_commands_on_the_same_stop() {
    for failure in [HeldReportFailure::None, HeldReportFailure::Insert] {
        for recovered in [false, true] {
            let mut rig = retained_report_helper(failure, true, recovered);
            rig.harness.push_event(HarnessEvent::SubagentAct {
                thread_id: rig.thread.clone(),
                harness_subagent_id: "report-helper".into(),
                subagent_title: None,
                harness_call_id: "child-call".into(),
                kind: Some("command".into()),
                title: Some("check".into()),
                state: Some("background".into()),
                detail: None,
            });
            rig.heard();
            let record = rig.record();
            assert_eq!(rig.harness.take_stopped_commands(), ["child-call"], "{record}");
            assert_eq!(
                record["turns"].as_array().unwrap().last().unwrap()["subagents"],
                json!([]),
                "{record}"
            );
            assert!(task_cancellations(&rig.harness).is_empty());
        }
    }
}

#[test]
fn a_retained_report_helper_can_be_launched_again_on_an_independent_turn() {
    for recovered in [false, true] {
        let mut rig = retained_report_helper(HeldReportFailure::Insert, true, recovered);
        let turn = if recovered { 4 } else { 3 };
        rig.harness
            .push_event(reader_with_turn(&rig.thread, "report-helper", "working", Some(turn)));
        rig.heard();
        rig.harness.register_subagent("nested", Some("report-helper"));
        rig.harness.push_event(reader(&rig.thread, "nested", "working"));
        rig.heard();
        let record = rig.record();
        assert!(task_cancellations(&rig.harness).is_empty(), "{record}");
        assert_eq!(
            record["turns"].as_array().unwrap().last().unwrap()["subagents"]
                .as_array()
                .unwrap()
                .len(),
            2,
            "{record}"
        );
    }
}

#[test]
fn a_matched_launch_keeps_its_held_report_owner_until_recovery() {
    matched_report_helper(false);
}

fn matched_report_helper(finished_call: bool) {
    use crowbar_lever::harness::{LaunchEvent, SubagentLaunch};
    let mut rig = independent_message_with_helper(Duration::ZERO);
    let thread = rig.thread.clone();
    rig.harness.push_event(sent_call(&thread, 100));
    rig.heard();
    let db = begin_held_report(&mut rig, HeldReportFailure::Insert);
    rig.harness.take_calls();
    rig.harness.push_events([
        sent_call(&thread, 101),
        HarnessEvent::Launch {
            thread_id: thread.clone(),
            event: LaunchEvent::Started {
                run: 102,
                calls: vec![100, 101],
            },
        },
        HarnessEvent::SubagentUpdated {
            thread_id: thread.clone(),
            harness_subagent_id: "matched".into(),
            title: Some("matched".into()),
            state: Some("working".into()),
            error: None,
            launch: Some(SubagentLaunch {
                run: Some(102),
                ..Default::default()
            }),
        },
        HarnessEvent::Launch {
            thread_id: thread.clone(),
            event: LaunchEvent::Matched { run: 102, call: 101 },
        },
    ]);
    rig.heard();
    assert_eq!(task_cancellations(&rig.harness), ["matched"], "{}", rig.record());
    if finished_call {
        rig.harness.push_event(HarnessEvent::Launch {
            thread_id: thread.clone(),
            event: LaunchEvent::Finished {
                call: 101,
                unresolved: Vec::new(),
            },
        });
        rig.heard();
        rig.svc.on_wake(&mut rig.log);
    }
    restore_held_report_db(&db, HeldReportFailure::Insert);
    rig.harness.push_event(HarnessEvent::TextChunk {
        thread_id: thread.clone(),
        text: "More.".into(),
    });
    rig.heard();
    let record = rig.record();
    assert_eq!(record["turns"][1]["subagents"].as_array().unwrap().len(), 1, "{record}");
    assert_eq!(record["turns"][2]["subagents"][0]["title"], "matched", "{record}");
}

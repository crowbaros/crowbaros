use super::*;
use serde_json::Value;

const PERSON: u64 = 1;

struct Rig {
    svc: Service,
    harness: FakeHarnessHandle,
    log: Log,
    db: PathBuf,
    thread: String,
    _dir: TempDir,
}

impl Rig {
    fn new(stop_timeout: Duration) -> Self {
        let dir = TempDir::new();
        let db = dir.0.join("lever.db");
        let harness = FakeHarnessHandle::new(full_capabilities());
        let mut log = Log::open(dir.0.join("lever.log")).unwrap();
        let mut svc = Service::new(
            Store::open(&db, unix_now()).unwrap(),
            Some(fake_config()),
            Box::new(harness.factory()),
            None,
            None,
            dir.0.join("tool.sock"),
            DEFAULT_IDLE_TIMEOUT,
            stop_timeout,
            DEFAULT_WAKE_QUIET,
            DEFAULT_DISCOVERY_DEBOUNCE,
        );
        let sent = json!({"op":"send","text":"run the tests"});
        let sent = svc.handle_request(PERSON, true, false, &sent, &mut log).reply.unwrap();
        let thread = sent["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(&mut svc, &harness, &mut log, &thread, "s-1", "ask-first");
        Self {
            svc,
            harness,
            log,
            db,
            thread,
            _dir: dir,
        }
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
        assert_eq!(rig.harness.take_stopped_moved_work(), 0);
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
        assert_eq!(rig.harness.take_stopped_moved_work(), 1, "all: {all}");
        assert!(rig.works(), "it works until the harness says that it ended");
        rig.act("failed");
        assert!(!rig.works());
        let _ = if all {
            rig.ask(&json!({"op":"stop-all"}))
        } else {
            rig.ask(&json!({"op":"stop","thread":thread}))
        };
        assert_eq!(
            rig.harness.take_stopped_moved_work(),
            usize::from(!all),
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
        let why = if asked {
            "Stopped."
        } else {
            "The harness ended before the command did."
        };
        assert_eq!((&act["state"], &act["detail"]), (&json!("failed"), &json!(why)));
    }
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

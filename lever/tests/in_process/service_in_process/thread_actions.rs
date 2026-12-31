mod sides;
mod work;

use super::*;
use crowbar_protocol::lever::AccessMode;
use serde_json::Value;
use std::time::Instant;

const TOOL: u64 = 44;

struct Pair {
    service: Service,
    harness: FakeHarnessHandle,
    log: Log,
    db: rusqlite::Connection,
    caller: String,
    peer: crowbar_lever::channel::PeerProcess,
    target: String,
    auth: String,
    token: String,
    project: PathBuf,
    fulcrum: FakeShareFulcrum,
    _dir: TempDir,
}

impl Pair {
    fn new(mode: &str) -> Self {
        Self::with_instances(mode, false)
    }

    fn with_instances(mode: &str, other: bool) -> Self {
        Self::in_project(mode, other, None)
    }

    fn in_project(mode: &str, other: bool, before_registration: Option<&str>) -> Self {
        let kind = if mode == "auto" {
            HarnessKind::ClaudeCode
        } else {
            HarnessKind::OpenCode
        };
        Self::on_harness(kind, mode, other, before_registration)
    }

    fn on_harness(kind: HarnessKind, mode: &str, other: bool, before_registration: Option<&str>) -> Self {
        Self::build(mode, before_registration, |store, harness, fulcrum, dir, log| {
            let mut service = Service::new(
                store,
                Some(HarnessConfig { kind, ..fake_config() }),
                Box::new(harness.factory()),
                None,
                Some(fulcrum.sock.clone()),
                dir.0.join("tool.sock"),
                DEFAULT_IDLE_TIMEOUT,
                DEFAULT_STOP_TIMEOUT,
                DEFAULT_WAKE_QUIET,
                DEFAULT_DISCOVERY_DEBOUNCE,
            );
            if other {
                let add = json!({"op":"add-instance","instance":{"id":"other","name":"Other","kind":"acp","program":"example"}});
                let added = service.handle_request(10, true, false, &add, log).reply.unwrap();
                assert_eq!(added["reply"], "instance", "{added}");
                catalog::settle_instances(&mut service, log);
            }
            service
        })
    }

    fn build(
        mode: &str,
        before_registration: Option<&str>,
        make_service: impl FnOnce(Store, &FakeHarnessHandle, &FakeShareFulcrum, &TempDir, &mut Log) -> Service,
    ) -> Self {
        Self::in_folder(mode, before_registration, true, make_service)
    }

    fn in_folder(
        mode: &str,
        before_registration: Option<&str>,
        register: bool,
        make_service: impl FnOnce(Store, &FakeHarnessHandle, &FakeShareFulcrum, &TempDir, &mut Log) -> Service,
    ) -> Self {
        let dir = TempDir::new();
        let fulcrum = FakeShareFulcrum::start(&dir.0);
        let state = dir.0.join("state");
        std::fs::create_dir(&state).unwrap();
        let path = state.join("test.db");
        let store = Store::open(&path, unix_now()).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        let mut log = Log::open(dir.0.join("lever.log")).unwrap();
        let harness = FakeHarnessHandle::new(full_capabilities());
        let mut service = make_service(store, &harness, &fulcrum, &dir, &mut log);
        let project = dir.0.join("Book");
        let start = |service: &mut Service, log: &mut Log, session: &str| {
            let (text, mode) = if session == "main" {
                ("Index", mode)
            } else {
                let beside = if AccessMode::parse(mode).is_some() {
                    mode
                } else {
                    "ask-first"
                };
                ("Chapter", beside)
            };
            let send = json!({"op":"send","text":text,"cwd":project,"mode":mode,"instance":"fake"});
            let reply = service
                .handle_request(2, true, false, &send, log)
                .reply
                .unwrap_or_else(|| project_reply(service, log, 2));
            assert_eq!(reply["reply"], "sent", "{reply}");
            let thread = reply["thread"].as_str().unwrap().to_owned();
            drive_init_and_session(service, &harness, log, &thread, session, mode);
            if mode == "auto" {
                harness.push_event(HarnessEvent::ModeSet {
                    thread_id: thread.clone(),
                    turn: Some(1),
                });
                service.on_harness_readable(log);
            }
            wait_for_project_prompt(service, &harness, log, &thread, 1);
            thread
        };
        let early = before_registration.map(|session| {
            std::fs::create_dir(&project).unwrap();
            let thread = start(&mut service, &mut log, session);
            std::fs::rename(&project, dir.0.join("Original")).unwrap();
            (session, thread)
        });
        if register {
            let open = json!({"op":"open-project","path":project,"create":true});
            assert!(service.handle_request(1, true, false, &open, &mut log).reply.is_none());
            project_reply(&mut service, &mut log, 1);
        } else {
            std::fs::create_dir(&project).unwrap();
        }
        let [caller, target] = ["main", "chapter"].map(|session| match &early {
            Some((first, thread)) if session == *first => thread.clone(),
            _ => start(&mut service, &mut log, session),
        });
        let (auth, token) = mcp_credentials(&harness, &caller);
        let deadline = Instant::now() + LIMIT;
        while register
            && db
                .query_row(
                    "SELECT count(*) FROM threads WHERE project_id IS NOT NULL AND project_state='matched'",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
                < 2
        {
            service.on_wake(&mut log);
            assert!(Instant::now() < deadline, "project match");
            std::thread::sleep(Duration::from_millis(1));
        }
        harness.take_calls();
        let peer = thread_process(&mut service, &mut log, &dir, &caller);
        harness.set_process(&caller, peer);
        Self {
            peer,
            service,
            harness,
            log,
            db,
            caller,
            target,
            auth,
            token,
            project,
            fulcrum,
            _dir: dir,
        }
    }

    fn call(&self, args: Value) -> Value {
        let tool = if args.get("message").is_some() {
            "send_thread"
        } else {
            "stop_thread"
        };
        json!({"op":"mcp-call","auth":self.auth,"session":self.token,"meta_session":"main","tool":tool,"arguments":args})
    }

    fn send(&self, delivery: &str) -> Value {
        self.call(
            json!({"thread_id":self.target,"message":"Check the draft.\nKeep the footnotes.","delivery":delivery}),
        )
    }

    fn stop(&self) -> Value {
        self.call(json!({"thread_id":self.target}))
    }

    fn begin(&mut self, call: &Value) -> Option<Value> {
        let outcome = self
            .service
            .handle_request_from(TOOL, false, true, Some(self.peer), call, &mut self.log);
        assert!(outcome.subscribe.is_none());
        outcome.reply
    }

    fn response(&mut self, call: &Value) -> Value {
        self.begin(call)
            .unwrap_or_else(|| project_reply(&mut self.service, &mut self.log, TOOL))
    }

    fn request(&mut self, call: &Value) -> Value {
        let immediate = self.begin(call);
        assert!(immediate.is_none(), "{immediate:?}");
        let deadline = Instant::now() + LIMIT;
        loop {
            let effects = self.service.on_wake(&mut self.log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == TOOL) {
                panic!("expected a Request, got {}", reply.message);
            }
            if let Some(card) = effects.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
                return card.message;
            }
            assert!(Instant::now() < deadline, "missing Request");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn answer(&mut self, card: &Value, answer: &str) -> Value {
        let reply = json!({"op":"answer","thread":self.caller,"request":card["request"],"answer":answer});
        self.service
            .handle_request(7, true, false, &reply, &mut self.log)
            .reply
            .unwrap()
    }

    fn next(&mut self) -> Value {
        project_reply(&mut self.service, &mut self.log, TOOL)
    }

    fn wait_for(&mut self, mut expected: impl FnMut(&RecordedCall) -> bool) -> RecordedCall {
        let deadline = Instant::now() + LIMIT;
        loop {
            let effects = self.service.on_wake(&mut self.log);
            if let Some(call) = self.harness.take_calls().into_iter().find(&mut expected) {
                return call;
            }
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == TOOL) {
                panic!("expected a harness call, got {}", reply.message);
            }
            assert!(Instant::now() < deadline, "missing harness call");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn finish(&mut self) {
        finish_turn(&mut self.service, &self.harness, &mut self.log, &self.target, 1);
        self.harness.take_calls();
    }

    fn resume_target(&mut self) -> Value {
        self.service
            .handle_request(
                4,
                true,
                false,
                &json!({"op":"resume","thread":self.target}),
                &mut self.log,
            )
            .reply
            .unwrap()
    }

    fn sender(&self) -> Value {
        json!({"thread":self.caller,"title":"Index","turn":1})
    }

    fn assert_no_delivery(&self) {
        assert!(!self.harness.take_calls().into_iter().any(|c| matches!(
            c,
            RecordedCall::Steer { .. } | RecordedCall::SendPrompt { .. } | RecordedCall::CancelSession { .. }
        )));
        assert_eq!(
            self.db
                .query_row("SELECT count(*) FROM queued", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            self.db
                .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
    }
}

fn result(reply: &Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

#[test]
fn full_access_queues_without_steering_then_stop_drops_the_queue() {
    let mut pair = Pair::new("full-access");
    let queued = result(&pair.response(&pair.send("queue")));
    assert_eq!(queued["delivered"], "queued");
    assert!(queued["note"].as_str().unwrap().contains("calling turn"));
    assert!(queued["queued_id"].as_str().unwrap().starts_with("q-"));
    assert_eq!(queued["thread_id"], pair.target);
    assert_eq!(pair.resume_target()["turns"][0]["queued"][0]["sender"], pair.sender());
    assert_eq!(queued["link"], format!("[Chapter](crowbar-thread://{})", pair.target));
    assert!(
        !pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. }))
    );
    let stopped = result(&pair.response(&pair.stop()));
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["link"], queued["link"]);
    assert!(
        pair.harness
            .take_calls()
            .iter()
            .any(|c| matches!(c,RecordedCall::CancelSession{session_id} if session_id=="chapter"))
    );
    assert_eq!(
        pair.db
            .query_row("SELECT state FROM queued", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "dropped"
    );
    assert_eq!(
        pair.db
            .query_row("SELECT waits_stopped FROM threads WHERE id=?1", [&pair.target], |r| {
                r.get::<_, bool>(0)
            }),
        Ok(true)
    );
}

#[test]
fn ask_first_shows_the_exact_destination_and_message_then_checks_again() {
    let mut pair = Pair::new("ask-first");
    let call = pair.send("queue");
    let card = pair.request(&call);
    let detail = card["detail"].as_str().unwrap();
    for part in [
        "Chapter",
        &pair.target,
        "Book",
        pair.project.to_str().unwrap(),
        "Fake",
        "fake",
        "Model",
        "Effort",
        "ask-first",
        "Queue",
    ] {
        assert!(detail.contains(part), "{part} missing from {detail}");
    }
    assert!(detail.ends_with(call["arguments"]["message"].as_str().unwrap()));
    assert_eq!(pair.answer(&card, "always")["code"], "invalid-answer");
    pair.assert_no_delivery();
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(pair.target.clone());
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    pair.assert_no_delivery();
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 2);
}

#[test]
fn a_send_request_names_the_switches_it_would_run_with() {
    let mut pair = Pair::new("ask-first");
    pair.finish();
    pair.db
        .execute(
            "UPDATE threads SET model='alpha',switches='{\"deep\":true,\"fast\":false}' WHERE id=?1",
            [&pair.target],
        )
        .unwrap();
    let mut catalog = one_model_catalog("alpha");
    let named = |id: &str, name: &str| SwitchInfo {
        id: id.into(),
        name: name.into(),
        description: String::new(),
    };
    catalog.models.push(ModelOption {
        auto_unavailable: false,
        id: "beta".into(),
        name: "Beta".into(),
        provider: None,
    });
    catalog
        .switches
        .insert("alpha".into(), vec![named("deep", "Deep work"), named("fast", "Quick")]);
    let read = json!({"op":"models","instance":"fake","cwd":pair.project});
    pair.service.handle_request(3, true, false, &read, &mut pair.log);
    pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { .. }));
    pair.selected(HarnessEvent::ModelsProbed {
        cwd: pair.project.to_string_lossy().into_owned(),
        result: Ok(catalog),
    });
    let offered = project_reply(&mut pair.service, &mut pair.log, 3);
    assert_eq!(offered["reply"], "models", "{offered}");
    let card = pair.request(&pair.send("auto"));
    let detail = card["detail"].as_str().unwrap();
    assert!(detail.contains("\nSwitched on  Deep work\n"), "{detail}");
    assert!(!detail.contains("Quick"), "{detail}");
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    pair.next();
    let other = pair.call(json!({"thread_id":pair.target,"message":"Read it.","model":"beta"}));
    let card = pair.request(&other);
    assert!(!card["detail"].as_str().unwrap().contains("Switched on"), "{card}");
}

#[test]
fn a_live_message_and_the_reopened_thread_agree_about_the_sender() {
    let mut pair = Pair::new("full-access");
    pair.finish();
    let deadline = Instant::now() + LIMIT;
    let mut events = pair
        .service
        .handle_request_from(TOOL, false, true, Some(pair.peer), &pair.send("auto"), &mut pair.log)
        .broadcasts;
    let message = loop {
        if let Some(found) = events
            .into_iter()
            .find(|b| b.message["event"] == "message" && b.thread_id == pair.target)
        {
            break found.message;
        }
        assert!(Instant::now() < deadline, "missing message");
        events = pair.service.on_wake(&mut pair.log).broadcasts;
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(message["sender"], pair.sender());
    let record = pair.resume_target();
    assert_eq!(record["turns"][1]["sender"], pair.sender());
    assert!(record["turns"][0].get("sender").is_none());
}

#[test]
fn a_send_from_another_thread_cannot_start_a_turn_after_the_person_stops_the_destination() {
    let mut pair = Pair::new("full-access");
    pair.finish();
    let stop = json!({"op":"stop","thread":pair.target});
    let reply = pair
        .service
        .handle_request(5, true, false, &stop, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    pair.harness.take_calls();
    for delivery in ["auto", "queue", "restart", "steer"] {
        let reply = pair.response(&pair.send(delivery));
        assert_eq!(reply["ok"], false, "{delivery}: {reply}");
        pair.assert_no_delivery();
    }
}

#[test]
fn auto_and_queue_start_idle_turns_and_steer_needs_a_running_turn() {
    for delivery in ["auto", "queue", "restart"] {
        let mut pair = Pair::new("full-access");
        pair.finish();
        assert_eq!(pair.response(&pair.send("steer"))["ok"], false);
        assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);
        pair.fulcrum.state.lock().unwrap().allowance_checks.clear();
        let sent = result(&pair.response(&pair.send(delivery)));
        assert_eq!(sent["delivered"], "started");
        assert_eq!(sent["turn"], 2);
        assert!(pair.harness.take_calls().iter().any(|c|matches!(c,RecordedCall::SendPrompt { thread_id,turn:2,session_id,text,context:None,.. } if thread_id==&pair.target && session_id=="chapter" && text=="Check the draft.\nKeep the footnotes.")));
        assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 2);
    }
}

fn moved_command(thread: &str, state: &str) -> HarnessEvent {
    named_command(thread, "check", state)
}

fn named_command(thread: &str, call: &str, state: &str) -> HarnessEvent {
    HarnessEvent::Act {
        thread_id: thread.to_owned(),
        harness_call_id: call.into(),
        is_new: state == "working",
        kind: Some("command".into()),
        title: Some("cargo test".into()),
        state: Some(state.into()),
        detail: None,
    }
}

fn work_beside_a_turn(thread: &str) -> [Vec<HarnessEvent>; 2] {
    [
        vec![task_helper(thread, "working")],
        vec![moved_command(thread, "working"), moved_command(thread, "background")],
    ]
}

#[test]
fn a_message_from_another_thread_goes_ahead_beside_a_subagent_or_a_moved_command() {
    for work in 0..2 {
        for (delivery, while_the_turn_works) in [("auto", false), ("queue", false), ("restart", false), ("queue", true)]
        {
            let case = format!("{delivery}, work {work}, turn works: {while_the_turn_works}");
            let mut pair = Pair::with_instances("full-access", true);
            let target = pair.target.clone();
            pair.harness.push_events(work_beside_a_turn(&target)[work].clone());
            pair.service.on_harness_readable(&mut pair.log);
            let send = pair.send(delivery);
            if while_the_turn_works {
                assert_eq!(result(&pair.response(&send))["delivered"], "queued", "{case}");
                finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &target, 1);
                pair.wait_for(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. }));
            } else {
                pair.finish();
                let sent = result(&pair.response(&send));
                assert_eq!(
                    (&sent["delivered"], &sent["turn"]),
                    (&json!("started"), &json!(2)),
                    "{case}"
                );
                let calls = pair.harness.take_calls();
                assert!(
                    calls
                        .iter()
                        .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. })),
                    "{case}: {calls:?}"
                );
                assert!(
                    !calls.iter().any(|c| matches!(c, RecordedCall::CancelSession { .. })),
                    "{case}: {calls:?}"
                );
            }
            assert!(pair.harness.take_stopped_commands().is_empty(), "{case}");
        }
    }
}

#[test]
fn a_message_that_changes_the_harness_waits_for_a_subagent_or_a_moved_command() {
    for work in 0..2 {
        let mut pair = Pair::with_instances("ask-first", true);
        let target = pair.target.clone();
        pair.harness.push_events(work_beside_a_turn(&target)[work].clone());
        pair.service.on_harness_readable(&mut pair.log);
        pair.finish();
        for delivery in ["auto", "queue", "restart"] {
            let refused = pair.response(&pair.call(json!({
                "thread_id":target,"message":"Continue here.","instance":"other","model":"beta","delivery":delivery
            })));
            assert_eq!(refused["ok"], false, "{refused}");
            assert!(
                refused["text"].as_str().unwrap().contains("still runs"),
                "{delivery}, work {work}: {refused}"
            );
        }
        pair.assert_no_delivery();
    }
}

#[test]
fn a_message_beside_a_subagent_that_asks_the_person_says_what_it_waits_for() {
    let mut pair = Pair::new("full-access");
    let target = pair.target.clone();
    ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, &target);
    pair.finish();
    let refused = pair.response(&pair.send("auto"));
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["text"]
            .as_str()
            .unwrap()
            .contains("waits for the person to answer"),
        "{refused}"
    );
    pair.assert_no_delivery();
}

#[test]
fn the_harness_must_accept_a_steer_and_an_explicit_steer_never_falls_back_to_the_queue() {
    for (delivery, taken, expected) in [
        ("auto", true, "steered"),
        ("steer", true, "steered"),
        ("auto", false, "queued"),
        ("steer", false, "refused"),
    ] {
        let mut pair = Pair::new("full-access");
        assert!(pair.begin(&pair.send(delivery)).is_none());
        let RecordedCall::Steer {
            steer,
            session_id,
            thread_id,
            text,
            ..
        } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. }))
        else {
            unreachable!()
        };
        assert_eq!(session_id, "chapter");
        assert_eq!(thread_id, pair.target);
        assert_eq!(text, "Check the draft.\nKeep the footnotes.");
        pair.harness.push_event(HarnessEvent::SteerAnswered {
            steer,
            taken: if taken { Ok(()) } else { Err("too late".into()) },
        });
        let effects = pair.service.on_harness_readable(&mut pair.log);
        if taken {
            let live = effects
                .broadcasts
                .iter()
                .find(|b| b.message["event"] == "steered")
                .unwrap();
            assert_eq!(live.message["sender"], pair.sender());
            assert_eq!(pair.resume_target()["turns"][0]["steered"][0]["sender"], pair.sender());
        }
        let reply = effects.replies.into_iter().find(|r| r.peer_id == TOOL).map_or_else(
            || pair.next(),
            |r| {
                assert!(r.subscribe.is_none());
                r.message
            },
        );
        if expected == "refused" {
            assert_eq!(reply["ok"], false);
            assert_eq!(
                pair.db
                    .query_row("SELECT count(*) FROM queued WHERE state='queued'", [], |r| r
                        .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        } else {
            let outcome = result(&reply);
            assert_eq!(outcome["delivered"], expected);
            assert_eq!(outcome["link"], format!("[Chapter](crowbar-thread://{})", pair.target));
        }
    }
}

#[test]
fn steering_has_a_deadline_and_an_unconfirmed_message_is_never_replayed() {
    for delivery in ["auto", "steer"] {
        let mut pair = Pair::new("full-access");
        assert!(pair.begin(&pair.send(delivery)).is_none());
        let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
            unreachable!()
        };
        let before = pair.service.check_steers_after(Duration::from_secs(120), &mut pair.log);
        assert!(before.replies.is_empty());
        let expired = pair.service.check_steers_after(Duration::from_secs(180), &mut pair.log);
        assert_eq!(expired.replies.len(), 1);
        let reply = &expired.replies[0];
        assert_eq!(reply.peer_id, TOOL);
        assert_eq!(reply.message["ok"], false);
        assert!(reply.message["text"].as_str().unwrap().contains("may have received"));
        pair.harness
            .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
        assert!(pair.service.on_harness_readable(&mut pair.log).replies.is_empty());
        pair.finish();
        assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
        assert_eq!(
            pair.db
                .query_row("SELECT state FROM queued", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "uncertain"
        );
        assert!(
            !pair
                .harness
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
        );
    }
}

#[test]
fn an_answer_after_the_steering_deadline_is_uncertain_even_before_the_timeout_sweep() {
    for delivery in ["auto", "steer"] {
        for taken in [Ok(()), Err("declined".into())] {
            let mut pair = Pair::new("full-access");
            assert!(pair.begin(&pair.send(delivery)).is_none());
            let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
                unreachable!()
            };
            let outcome = pair
                .service
                .answer_steer_after(steer, taken, Duration::from_secs(180), &mut pair.log);
            assert_eq!(outcome.replies.len(), 1);
            let reply = &outcome.replies[0];
            assert_eq!(reply.peer_id, TOOL);
            assert_eq!(reply.message["ok"], false);
            assert!(reply.message["text"].as_str().unwrap().contains("may have received"));
            assert!(outcome.broadcasts.iter().all(|e| e.message["event"] != "steered"));
            assert_eq!(
                pair.db
                    .query_row("SELECT state FROM queued", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "uncertain"
            );
            assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
        }
    }
}

#[test]
fn stop_all_settles_a_thread_steer_without_waiting_for_a_harness_answer() {
    for delivery in ["auto", "steer"] {
        let mut pair = Pair::new("full-access");
        assert!(pair.begin(&pair.send(delivery)).is_none());
        let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
            unreachable!()
        };
        let outcome = pair
            .service
            .handle_request(3, true, false, &json!({"op":"stop-all"}), &mut pair.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        let replies = pair.service.take_peer_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].peer_id, TOOL);
        assert_eq!(replies[0].message["ok"], false);
        assert!(
            replies[0].message["text"]
                .as_str()
                .unwrap()
                .contains("may have received")
        );
        pair.harness
            .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
        let late = pair.service.on_harness_readable(&mut pair.log);
        assert!(late.replies.is_empty());
        assert!(late.broadcasts.iter().all(|e| e.message["event"] != "steered"));
        assert!(
            pair.service
                .check_steers_after(Duration::from_secs(180), &mut pair.log)
                .replies
                .is_empty()
        );
        assert_eq!(
            pair.db
                .query_row("SELECT state FROM queued", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "uncertain"
        );
    }
}

#[test]
fn waiting_for_the_harness_keeps_the_callers_slot_until_the_steer_is_settled() {
    let mut pair = Pair::new("full-access");
    pair.harness.take_hurried();
    assert!(pair.begin(&pair.send("steer")).is_none());
    let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
        unreachable!()
    };
    assert_eq!(
        pair.harness.take_hurried(),
        0,
        "another thread's message waits for the step to end"
    );
    let stop = pair.stop();
    let another = pair.begin(&stop).expect("the first call is still waiting");
    assert_eq!(another["ok"], false);
    assert!(another["text"].as_str().unwrap().contains("busy"));
    for peer in TOOL + 1..TOOL + 16 {
        assert!(
            pair.service
                .handle_request_from(peer, false, true, Some(pair.peer), &stop, &mut pair.log)
                .reply
                .is_none()
        );
    }
    let over = pair
        .service
        .handle_request_from(TOOL + 16, false, true, Some(pair.peer), &stop, &mut pair.log);
    assert!(over.reply.unwrap()["text"].as_str().unwrap().contains("busy"));
    pair.harness
        .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    let outcome = pair.service.on_harness_readable(&mut pair.log);
    assert_eq!(outcome.replies.len(), 1);
    assert_eq!(result(&outcome.replies[0].message)["delivered"], "steered");
    assert!(pair.begin(&stop).is_none());
}

#[test]
fn a_disconnected_steer_still_uses_a_slot_until_the_harness_answers() {
    let mut pair = Pair::new("full-access");
    assert!(pair.begin(&pair.send("steer")).is_none());
    let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
        unreachable!()
    };
    pair.service.on_peer_gone(TOOL);
    let stop = pair.stop();
    for peer in TOOL + 1..TOOL + 16 {
        assert!(
            pair.service
                .handle_request_from(peer, false, true, Some(pair.peer), &stop, &mut pair.log)
                .reply
                .is_none()
        );
    }
    let extra = |pair: &mut Pair| {
        pair.service
            .handle_request_from(TOOL + 16, false, true, Some(pair.peer), &stop, &mut pair.log)
            .reply
    };
    assert!(extra(&mut pair).is_some_and(|reply| reply["text"].as_str().unwrap().contains("busy")));
    pair.harness
        .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    assert!(pair.service.on_harness_readable(&mut pair.log).replies.is_empty());
    assert!(extra(&mut pair).is_none());
}

#[test]
fn a_refused_steer_has_one_result_even_if_the_harness_also_reports_uncertainty() {
    for expired in [false, true] {
        let mut pair = Pair::new("full-access");
        assert!(pair.begin(&pair.send("auto")).is_none());
        let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
            unreachable!()
        };
        pair.harness.push_event(HarnessEvent::SteerAnswered {
            steer,
            taken: Err("too late".into()),
        });
        pair.harness.push_event(HarnessEvent::SteerUncertain { steer });
        assert!(pair.service.on_harness_readable(&mut pair.log).replies.is_empty());
        if expired {
            let effects = pair.service.check_steers_after(Duration::from_secs(180), &mut pair.log);
            assert_eq!(effects.replies.len(), 1);
            assert_eq!(effects.replies[0].message["ok"], false);
            assert_eq!(
                pair.db
                    .query_row("SELECT state FROM queued", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "dropped"
            );
        } else {
            assert_eq!(result(&pair.next())["delivered"], "queued");
        }
        assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    }
}

#[test]
fn stop_all_immediately_replies_once_to_pending_thread_actions() {
    for stage in ["checking", "catalog", "confirmation"] {
        let mut pair = Pair::new("ask-first");
        let card = match stage {
            "checking" => {
                assert!(pair.begin(&pair.stop()).is_none());
                None
            }
            "catalog" => {
                pair.start_probe(&pair.switch("restart"));
                None
            }
            _ => Some(pair.request(&pair.send("queue"))),
        };
        let outcome = pair
            .service
            .handle_request(3, true, false, &json!({"op":"stop-all"}), &mut pair.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        let replies = pair.service.take_peer_replies();
        assert_eq!(replies.len(), 1, "{stage}");
        assert_eq!(replies[0].peer_id, TOOL);
        assert_eq!(replies[0].message["ok"], false);
        if let Some(card) = card {
            assert_eq!(pair.answer(&card, "once")["code"], "no-request");
        }
        if stage == "catalog" {
            pair.catalog("alpha", &["ask-first", "plan"]);
        }
        assert!(
            pair.service
                .on_wake(&mut pair.log)
                .replies
                .iter()
                .all(|r| r.peer_id != TOOL)
        );
    }
}

#[test]
fn auto_waits_behind_a_non_steerable_turn_and_checks_again_at_drain_and_prompt() {
    let mut pair = Pair::new("full-access");
    pair.harness.set_decline_steer(true);
    assert_eq!(pair.response(&pair.send("steer"))["ok"], false);
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);
    pair.fulcrum.state.lock().unwrap().allowance_checks.clear();
    let outcome = result(&pair.response(&pair.send("auto")));
    assert_eq!(outcome["delivered"], "queued");
    pair.finish();
    pair.wait_for(|c| matches!(c,RecordedCall::SendPrompt{turn:2,text,..} if text.contains("footnotes")));
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 3);
}

#[test]
fn a_caller_ending_drops_its_queued_messages_while_the_destination_is_still_busy() {
    let mut pair = Pair::new("full-access");
    let queued = result(&pair.response(&pair.send("queue")));
    let person = pair
        .service
        .handle_request(
            3,
            true,
            false,
            &json!({"op":"send","thread":pair.target,"text":"Keep the conclusion."}),
            &mut pair.log,
        )
        .reply
        .unwrap();
    assert_eq!(person["reply"], "queued");
    pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: pair.caller.clone(),
        turn: 1,
        outcome: TurnOutcome::Done,
    });
    let effects = pair.service.on_harness_readable(&mut pair.log);
    let state = |id: &Value| {
        pair.db
            .query_row("SELECT state FROM queued WHERE id=?1", [id.as_str().unwrap()], |r| {
                r.get::<_, String>(0)
            })
            .unwrap()
    };
    assert_eq!(state(&queued["queued_id"]), "dropped");
    assert_eq!(state(&person["queued"]), "queued");
    assert!(effects.broadcasts.iter().any(|event| event.message["event"] == "queued"
        && event.message["thread"] == pair.target
        && event.message["queued"] == queued["queued_id"]
        && event.message["state"] == "dropped"));
}

#[test]
fn a_busy_destination_retries_a_failed_withdrawal_after_its_caller_ends() {
    for (block, restore) in [
        (
            "CREATE TRIGGER busy BEFORE UPDATE OF state ON queued
            WHEN NEW.state='dropped' BEGIN SELECT RAISE(ABORT,'busy'); END;",
            "DROP TRIGGER busy",
        ),
        (
            "UPDATE queued SET text=x'ff' WHERE requires_caller=1",
            "UPDATE queued SET text='Read draft' WHERE requires_caller=1",
        ),
    ] {
        let mut pair = Pair::new("full-access");
        let queued = result(&pair.response(&pair.send("queue")));
        let id = queued["queued_id"].as_str().unwrap();
        pair.db.execute_batch(block).unwrap();
        pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: pair.caller.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        });
        pair.service.on_harness_readable(&mut pair.log);
        let state = || {
            pair.db
                .query_row("SELECT state FROM queued WHERE id=?1", [id], |r| r.get::<_, String>(0))
                .unwrap()
        };
        assert_eq!(state(), "queued");
        pair.service.on_wake(&mut pair.log);
        pair.db.execute_batch(restore).unwrap();
        let effects = pair.service.on_wake(&mut pair.log);
        assert_eq!(state(), "dropped");
        let withdrawn = |event: &Value| {
            event["event"] == "queued"
                && event["queued"] == id
                && event["state"] == "dropped"
                && event["thread"] == pair.target
        };
        assert_eq!(effects.broadcasts.iter().filter(|e| withdrawn(&e.message)).count(), 1);
        assert!(
            !pair
                .service
                .on_wake(&mut pair.log)
                .broadcasts
                .iter()
                .any(|e| withdrawn(&e.message))
        );
        pair.finish();
        assert!(
            !pair
                .harness
                .take_calls()
                .iter()
                .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, .. }))
        );
    }
}

#[test]
fn a_transient_queue_write_failure_rechecks_the_live_caller_before_dispatch() {
    retry_queued_after("BEFORE UPDATE OF state ON queued WHEN NEW.state='going'", false);
}

#[test]
fn starting_the_queued_turn_backs_off_on_storage_failure_and_rechecks_the_caller() {
    retry_queued_after("BEFORE INSERT ON turns WHEN NEW.turn_number=2", false);
}

#[test]
fn a_failed_turn_insert_and_a_failed_queue_reset_cannot_strand_a_message() {
    retry_queued_after("BEFORE INSERT ON turns WHEN NEW.turn_number=2", true);
}

fn retry_queued_after(problem: &str, reject_reset: bool) {
    let mut pair = Pair::new("full-access");
    let queued = result(&pair.response(&pair.send("queue")));
    pair.db
        .execute_batch(&format!(
            "CREATE TRIGGER busy {problem} BEGIN SELECT RAISE(ABORT,'busy'); END;"
        ))
        .unwrap();
    if reject_reset {
        pair.db.execute_batch(
            "CREATE TRIGGER reject_reset BEFORE UPDATE OF state ON queued WHEN OLD.state='going' AND NEW.state='queued'
             BEGIN SELECT RAISE(ABORT,'busy'); END;"
        ).unwrap();
    }
    pair.finish();
    let deadline = Instant::now() + Duration::from_secs(3);
    while pair.fulcrum.state.lock().unwrap().allowance_checks.len() < 2 {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let log = pair._dir.0.join("lever.log");
    loop {
        pair.service.on_wake(&mut pair.log);
        if std::fs::read_to_string(&log).unwrap().contains("busy") {
            break;
        }
        assert!(Instant::now() < deadline, "queue write did not fail");
        std::thread::sleep(Duration::from_millis(1));
    }
    let wait = pair.service.poll_timeout_ms();
    assert!((1..=250).contains(&wait), "expected a short retry delay, got {wait} ms");
    let state: String = pair
        .db
        .query_row(
            "SELECT state FROM queued WHERE id=?1",
            [queued["queued_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "queued");
    pair.db
        .execute_batch("DROP TRIGGER busy; DROP TRIGGER IF EXISTS reject_reset;")
        .unwrap();
    loop {
        pair.service.on_wake(&mut pair.log);
        let state = pair
            .db
            .query_row(
                "SELECT state FROM queued WHERE id=?1",
                [queued["queued_id"].as_str().unwrap()],
                |r| r.get::<_, String>(0),
            )
            .ok();
        assert_ne!(state.as_deref(), Some("dropped"));
        if pair
            .harness
            .take_calls()
            .iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { turn: 2, .. }))
        {
            break;
        }
        assert!(Instant::now() < deadline, "no prompt after write recovery");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.len() >= 4);
}

#[test]
fn a_message_from_the_person_follows_a_dropped_thread_send_in_the_same_queue() {
    let mut pair = Pair::new("full-access");
    let queued = result(&pair.response(&pair.send("queue")));
    let message = json!({"op":"send","thread":pair.target,"text":"Keep the conclusion."});
    let person = pair
        .service
        .handle_request(3, true, false, &message, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(person["reply"], "queued", "{person}");
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &pair.caller, 1);
    pair.finish();
    let prompt = pair.wait_for(|c| matches!(c, RecordedCall::SendPrompt { .. }));
    assert!(
        matches!(prompt, RecordedCall::SendPrompt { thread_id, turn: 2, text, .. }
        if thread_id == pair.target && text == "Keep the conclusion.")
    );
    let history = pair
        .service
        .handle_request(
            4,
            true,
            false,
            &json!({"op":"resume","thread":pair.target}),
            &mut pair.log,
        )
        .reply
        .unwrap();
    let pending = &history["turns"][0]["queued"];
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["queued"], queued["queued_id"]);
    assert_eq!(pending[0]["state"], "dropped");
}

#[test]
fn a_thread_send_refused_at_its_turn_is_dropped_and_the_persons_message_goes_next() {
    let mut pair = Pair::new("full-access");
    let queued = result(&pair.response(&pair.send("queue")));
    let id = queued["queued_id"].as_str().unwrap().to_owned();
    let message = json!({"op":"send","thread":pair.target,"text":"Keep the conclusion."});
    let person = pair
        .service
        .handle_request(3, true, false, &message, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(person["reply"], "queued", "{person}");
    let target = pair.target.clone();
    let models = |catalog: ModelCatalog| HarnessEvent::CatalogUpdated {
        thread_id: target.clone(),
        catalog: Some(catalog),
        current_model: None,
        current_mode: None,
        effort_changed: false,
    };
    let mut empty = one_model_catalog("alpha");
    empty.models.clear();
    empty.default_model = None;
    let unsupported = ModelCatalog {
        supported: false,
        ..empty.clone()
    };
    pair.harness.push_event(models(empty));
    pair.service.on_harness_readable(&mut pair.log);
    pair.finish();
    let state = |db: &rusqlite::Connection, id: &str| {
        db.query_row("SELECT state FROM queued WHERE id=?1", [id], |r| r.get::<_, String>(0))
            .unwrap()
    };
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while state(&pair.db, &id) == "queued" && Instant::now() < deadline {
        events.extend(pair.service.on_wake(&mut pair.log).broadcasts);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(state(&pair.db, &id), "dropped");
    assert!(events.iter().any(|event| event.message["event"] == "queued"
        && event.message["thread"] == pair.target
        && event.message["queued"] == id.as_str()
        && event.message["state"] == "dropped"));
    assert_eq!(pair.service.poll_timeout_ms(), 0);
    pair.harness.push_event(models(unsupported));
    pair.service.on_harness_readable(&mut pair.log);
    let prompt = pair.wait_for(|c| matches!(c, RecordedCall::SendPrompt { .. }));
    assert!(
        matches!(&prompt, RecordedCall::SendPrompt { thread_id, turn: 2, text, .. }
        if *thread_id == pair.target && text == "Keep the conclusion."),
        "{prompt:?}"
    );
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued WHERE state='queued'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn restart_waits_for_stop_and_rechecks_permissions_before_starting() {
    for blocked in [false, true] {
        let mut pair = Pair::new("full-access");
        assert!(pair.begin(&pair.send("restart")).is_none());
        pair.wait_for(|c| matches!(c,RecordedCall::CancelSession{session_id} if session_id=="chapter"));
        assert_eq!(
            pair.db
                .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        if blocked {
            pair.fulcrum
                .state
                .lock()
                .unwrap()
                .grants
                .insert(pair.target.clone(), "allowance".into());
        }
        pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: pair.target.clone(),
            turn: 1,
            outcome: TurnOutcome::Stopped,
        });
        pair.service.on_harness_readable(&mut pair.log);
        let reply = pair.next();
        if blocked {
            assert_eq!(reply["ok"], false);
            pair.assert_no_delivery();
        } else {
            assert_eq!(result(&reply)["turn"], 2);
            assert!(
                pair.harness
                    .take_calls()
                    .iter()
                    .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. }))
            );
        }
    }
}

#[test]
fn plan_subagents_and_stale_or_missing_evidence_have_no_thread_authority() {
    for mode in ["plan", "full-access"] {
        let mut pair = Pair::new(mode);
        pair.harness.register_subagent("helper", Some("main"));
        for base in [pair.send("queue"), pair.stop()] {
            if mode == "plan" {
                assert_eq!(pair.response(&base)["ok"], false);
            }
            for (field, value) in [
                ("session", json!("stale")),
                ("auth", json!("unknown")),
                ("meta_session", json!("helper")),
                ("meta_session", Value::Null),
                ("meta_session", json!("chapter")),
            ] {
                let mut call = base.clone();
                call[field] = value;
                assert_eq!(pair.response(&call)["ok"], false);
            }
            let mut own = base;
            own["arguments"]["thread_id"] = json!(pair.caller);
            assert_eq!(pair.response(&own)["ok"], false);
        }
        pair.assert_no_delivery();
        assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    }
}

#[test]
fn another_project_a_guessed_id_and_two_unassigned_threads_give_no_authority_or_details() {
    let mut pair = Pair::new("full-access");
    for base in [pair.send("queue"), pair.stop()] {
        let mut guess = base.clone();
        guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
        let refused = pair.response(&guess);
        assert_eq!(refused["ok"], false);
        pair.db
            .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&pair.target])
            .unwrap();
        assert_eq!(pair.response(&base), refused);
        pair.db.execute("UPDATE threads SET project_id=NULL", []).unwrap();
        assert_eq!(pair.response(&base), refused);
        pair.db
            .execute(
                "UPDATE threads SET project_id=(SELECT id FROM projects WHERE name='Book')",
                [],
            )
            .unwrap();
        let project = format!("p-other-{}", base["tool"]);
        pair.db
            .execute("INSERT INTO projects (id,name) VALUES (?1,'Secret Book')", [&project])
            .unwrap();
        pair.db.execute("INSERT INTO project_folders (project,path,identity,main) SELECT ?1,path,identity,1 FROM project_folders WHERE project=(SELECT id FROM projects WHERE name='Book')",[&project]).unwrap();
        pair.db
            .execute(
                "UPDATE threads SET project_id=?1,project_state='chosen' WHERE id=?2",
                (&project, &pair.target),
            )
            .unwrap();
        assert_eq!(pair.response(&base), refused);
        assert!(!refused.to_string().contains("Chapter"));
        pair.db
            .execute(
                "UPDATE threads SET project_id=(SELECT id FROM projects WHERE name='Book')",
                [],
            )
            .unwrap();
    }
    pair.assert_no_delivery();
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
}

#[test]
fn an_attached_side_is_never_sent_to_or_stopped_by_another_thread() {
    let mut pair = Pair::new("full-access");
    let mut guess = pair.stop();
    guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
    let refused = pair.response(&guess);
    assert_eq!(refused["ok"], false);
    pair.db
        .execute(
            "INSERT INTO thread_sides(child,parent,parent_turn,instance,cwd) VALUES (?1,?2,1,'fake',?3)",
            (&pair.target, &pair.caller, pair.project.to_str().unwrap()),
        )
        .unwrap();
    for call in [pair.send("queue"), pair.stop()] {
        assert_eq!(pair.response(&call), refused);
    }
    pair.assert_no_delivery();
    pair.db.execute("UPDATE thread_sides SET independent=1", []).unwrap();
    assert_eq!(result(&pair.response(&pair.stop()))["stopped"], true);
}

#[test]
fn granting_the_same_allowances_is_required_for_every_destination_resource() {
    let mut pair = Pair::new("full-access");
    {
        let mut g = pair.fulcrum.state.lock().unwrap();
        g.root_grants.insert(pair.target.clone());
        g.visual_grants
            .insert((pair.target.clone(), "window".into(), "w-1".into()), "allowance".into());
        g.use_grants
            .insert((pair.target.clone(), "w-1".into()), "allowance".into());
    }
    assert_eq!(pair.response(&pair.send("queue"))["ok"], false);
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(pair.caller.clone());
    assert_eq!(pair.response(&pair.send("queue"))["ok"], false);
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .visual_grants
        .insert((pair.caller.clone(), "window".into(), "w-1".into()), "allowance".into());
    assert_eq!(pair.response(&pair.send("queue"))["ok"], false);
    pair.assert_no_delivery();
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .use_grants
        .insert((pair.caller.clone(), "w-1".into()), "allowance".into());
    assert_eq!(result(&pair.response(&pair.send("queue")))["delivered"], "queued");
}

#[test]
fn only_the_person_can_approve_a_single_send_or_stop_outside_full_access() {
    for mode in ["ask-first", "accept-edits", "auto"] {
        let mut pair = Pair::new(mode);
        let destination = if mode == "auto" {
            pair.harness.set_session_mode("chapter", "full-access");
            pair.selected(HarnessEvent::CatalogUpdated {
                thread_id: pair.target.clone(),
                catalog: None,
                current_model: None,
                current_mode: Some("full-access".into()),
                effort_changed: false,
            });
            "full-access"
        } else {
            "ask-first"
        };
        for call in [pair.send("queue"), pair.stop()] {
            let card = pair.request(&call);
            assert_eq!(card["thread"], pair.caller);
            let detail = card["detail"].as_str().unwrap();
            for field in [&pair.target, "Chapter", "Book", "Fake", "Model", "Effort", destination] {
                assert!(detail.contains(field), "missing {field} in {detail}");
            }
            if call["tool"] == "stop_thread" {
                assert!(detail.contains("hold 0 waits"));
            }
            let forged = json!({"op":"answer","thread":pair.caller,"request":card["request"],"answer":"once"});
            let refused = pair
                .service
                .handle_request_from(98, true, false, Some(pair.peer), &forged, &mut pair.log)
                .reply
                .unwrap();
            assert_eq!(refused["code"], "unauthorized", "{refused}");
            assert_eq!(pair.answer(&card, "no")["reply"], "ok");
            assert_eq!(pair.next()["ok"], false);
            assert_eq!(pair.answer(&card, "once")["code"], "no-request");
            pair.assert_no_delivery();
        }
        let send = pair.request(&pair.send("queue"));
        assert_eq!(pair.answer(&send, "once")["reply"], "ok");
        assert_eq!(result(&pair.next())["delivered"], "queued");
        assert_eq!(pair.answer(&send, "once")["code"], "no-request");
        let stop = pair.request(&pair.stop());
        assert!(stop["detail"].as_str().unwrap().contains("Drop 1 queued"));
        assert_eq!(pair.answer(&stop, "once")["reply"], "ok");
        assert_eq!(result(&pair.next())["stopped"], true);
        assert_eq!(pair.answer(&stop, "once")["code"], "no-request");
    }
}

#[test]
fn thread_peers_cannot_bypass_tool_checks_on_the_person_socket() {
    let mut pair = Pair::new("full-access");
    let mut stale = pair.peer;
    stale.start_time = Some(1);
    for peer in [pair.peer, stale] {
        for op in [
            json!({"op":"send","text":"unscoped"}),
            json!({"op":"send","thread":pair.target,"text":"guess"}),
            json!({"op":"stop","thread":pair.target}),
            json!({"op":"stop-all"}),
            json!({"op":"archive","thread":pair.target}),
            json!({"op":"delete","thread":pair.target}),
            json!({"op":"set-model","thread":pair.target,"model":"other"}),
            json!({"op":"set-effort","thread":pair.target,"effort":"high"}),
            json!({"op":"unqueue","thread":pair.target,"queued":"q-guessed"}),
        ] {
            let reply = pair
                .service
                .handle_request_from(8, true, false, Some(peer), &op, &mut pair.log)
                .reply
                .unwrap();
            assert_eq!(reply["code"], "refused", "{op} {reply}");
            assert_eq!(reply["message"], "This thread is unavailable.");
        }
    }
    for op in [pair.send("queue"), pair.stop()] {
        for peer in [None, Some(stale)] {
            let reply = pair
                .service
                .handle_request_from(TOOL, false, true, peer, &op, &mut pair.log)
                .reply
                .unwrap();
            assert_eq!(reply["ok"], false, "{reply}");
        }
    }
    pair.assert_no_delivery();
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
}

#[test]
fn a_bridge_going_away_withdraws_its_request_without_mutating_the_target() {
    let mut pair = Pair::new("ask-first");
    let card = pair.request(&pair.stop());
    pair.service.on_peer_gone(TOOL);
    let effects = pair.service.on_wake(&mut pair.log);
    assert!(!effects.replies.iter().any(|r| r.peer_id == TOOL));
    assert_eq!(pair.answer(&card, "once")["code"], "no-request");
    pair.assert_no_delivery();
}

#[test]
fn a_request_does_not_authorize_another_turn_session_project_folder_or_process() {
    for change in [
        "caller",
        "target",
        "mode",
        "archived",
        "title",
        "turn",
        "folder",
        "membership",
        "process",
    ] {
        let mut pair = Pair::new("ask-first");
        let card = pair.request(&pair.send("queue"));
        match change {
            "caller" | "target" => {
                let thread = if change == "caller" { &pair.caller } else { &pair.target };
                pair.db
                    .execute(
                        "UPDATE threads SET harness_session_id='replacement' WHERE id=?1",
                        [thread],
                    )
                    .unwrap();
            }
            "turn" => {
                pair.db
                    .execute("UPDATE turns SET state='done' WHERE thread_id=?1", [&pair.caller])
                    .unwrap();
            }
            "mode" => {
                pair.db
                    .execute("UPDATE threads SET mode='full-access' WHERE id=?1", [&pair.caller])
                    .unwrap();
            }
            "title" => {
                pair.db
                    .execute("UPDATE threads SET title='Replacement' WHERE id=?1", [&pair.target])
                    .unwrap();
            }
            "archived" => {
                pair.db
                    .execute("UPDATE threads SET archived=1 WHERE id=?1", [&pair.target])
                    .unwrap();
            }
            "membership" => {
                pair.db
                    .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&pair.caller])
                    .unwrap();
            }
            "folder" => {
                std::fs::rename(&pair.project, pair.project.with_extension("old")).unwrap();
                std::fs::create_dir(&pair.project).unwrap();
            }
            "process" => {
                std::fs::write(
                    pair.service
                        .place_thread_for_test(&pair.caller)
                        .unwrap()
                        .join("cgroup.procs"),
                    "",
                )
                .unwrap();
            }
            _ => unreachable!(),
        }
        assert_eq!(pair.answer(&card, "once")["reply"], "ok");
        let reply = pair.next();
        assert_eq!(reply["ok"], false, "{change} {reply}");
        pair.assert_no_delivery();
    }
}

#[test]
fn malformed_commands_mode_widening_and_busy_switches_never_change_a_turn() {
    let mut pair = Pair::new("full-access");
    for extra in [
        json!({"delivery":"retry"}),
        json!({"message":null}),
        json!({"message":"  "}),
        json!({"message":"   /plan"}),
        json!({"message":"ignore\u{202e} this"}),
        json!({"message":"line\rsecret"}),
        json!({"model":" "}),
        json!({"mode":"full-access","delivery":"restart"}),
        json!({"mode":"choose:unrestricted","delivery":"restart"}),
        json!({"mode":"plan"}),
        json!({"instance":"fake"}),
        json!({"effort":"high"}),
        json!({"model":"new"}),
        json!({"cwd":"/tmp"}),
        json!({"share":"display"}),
        json!({"thread_id":"../guess"}),
    ] {
        let mut call = pair.send("auto");
        call["arguments"]
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let reply = pair.response(&call);
        assert_eq!(reply["ok"], false, "{extra} {reply}");
    }
    let mut stop = pair.stop();
    stop["arguments"]["delivery"] = json!("queue");
    assert_eq!(pair.response(&stop)["ok"], false);
    pair.assert_no_delivery();
}

#[test]
fn the_bridge_without_an_individual_token_still_needs_verified_main_session_evidence() {
    let mut pair = Pair::new("full-access");
    let mut call = pair.send("queue");
    call.as_object_mut().unwrap().remove("session");
    call["meta_session"] = json!("chapter");
    assert_eq!(pair.response(&call)["ok"], false);
    call["meta_session"] = json!("main");
    assert_eq!(result(&pair.response(&call))["delivered"], "queued");
}

impl Pair {
    fn catalog(&mut self, model: &str, modes: &[&str]) {
        self.harness.push_event(HarnessEvent::ModelsProbed {
            cwd: self.project.to_string_lossy().into_owned(),
            result: Ok(assignment_catalog(model, modes)),
        });
        self.service.on_harness_readable(&mut self.log);
    }

    fn catalog_for(&mut self, peer: u64, model: &str, modes: &[&str]) -> Value {
        self.catalog(model, modes);
        project_reply(&mut self.service, &mut self.log, peer)
    }

    fn start_probe(&mut self, call: &Value) {
        let immediate = self.begin(call);
        assert!(immediate.is_none(), "{immediate:?}");
        self.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
        self.harness.push_event(HarnessEvent::Initialized);
        self.service.on_harness_readable(&mut self.log);
        let expected = self.project.to_string_lossy().into_owned();
        self.wait_for(|c| matches!(c,RecordedCall::ProbeModels{cwd,..} if cwd==&expected));
    }

    fn switch(&self, delivery: &str) -> Value {
        self.call(json!({"thread_id":self.target,"message":"Read the chapter.","model":"alpha","effort":"high","mode":"plan","delivery":delivery}))
    }

    fn selected(&mut self, event: HarnessEvent) {
        self.harness.push_event(event);
        self.service.on_harness_readable(&mut self.log);
    }
}

#[test]
fn an_unknown_model_or_mode_is_refused_before_restart_and_points_to_the_catalog() {
    for (model, modes) in [("beta", vec!["ask-first", "plan"]), ("alpha", vec!["ask-first"])] {
        let mut pair = Pair::new("full-access");
        pair.start_probe(&pair.switch("restart"));
        pair.catalog(model, &modes);
        let reply = pair.next();
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["text"].as_str().unwrap().contains("list_harnesses"), "{reply}");
        pair.assert_no_delivery();
    }
}

#[test]
fn a_model_effort_and_tighter_mode_take_effect_before_the_prompt() {
    for work in [None, Some(0), Some(1)] {
        let mut pair = Pair::new("full-access");
        if let Some(work) = work {
            pair.harness.push_events(work_beside_a_turn(&pair.target)[work].clone());
        }
        pair.service.on_harness_readable(&mut pair.log);
        pair.finish();
        pair.start_probe(&pair.switch("auto"));
        pair.catalog("alpha", &["ask-first", "plan"]);
        pair.wait_for(|c| matches!(c,RecordedCall::SetSessionModel{model,turn:Some(2),..} if model=="alpha"));
        pair.harness.set_session_effort(
            "chapter",
            EffortSelector {
                options: vec![EffortOption {
                    id: "high".into(),
                    name: "High".into(),
                }],
                current: "low".into(),
            },
        );
        pair.selected(HarnessEvent::ModelSet {
            thread_id: pair.target.clone(),
            turn: Some(2),
            model: "alpha".into(),
            catalog: None,
        });
        pair.wait_for(|c| matches!(c,RecordedCall::SetSessionEffort{turn:2,effort,..} if effort=="high"));
        pair.selected(HarnessEvent::EffortSet {
            thread_id: pair.target.clone(),
            turn: 2,
        });
        pair.wait_for(|c| matches!(c,RecordedCall::SetSessionMode{mode,turn:Some(2),..} if mode=="plan"));
        pair.selected(HarnessEvent::ModeSet {
            thread_id: pair.target.clone(),
            turn: Some(2),
        });
        assert_eq!(result(&pair.next())["turn"], 2);
        assert!(
            pair.harness
                .take_calls()
                .iter()
                .any(|c| matches!(c,RecordedCall::SendPrompt{turn:2,text,..} if text=="Read the chapter."))
        );
        assert!(
            pair.db
                .query_row(
                    "SELECT model='alpha' AND effort='high' AND mode='plan' FROM threads WHERE id=?1",
                    [&pair.target],
                    |row| row.get::<_, bool>(0)
                )
                .unwrap()
        );
    }
}

#[test]
fn a_queued_send_cannot_outlive_the_caller_allowances_or_approved_live_choices() {
    for changed in ["caller", "process", "root", "model", "effort", "default"] {
        let mut pair = Pair::new("ask-first");
        let effort = |level: &str| EffortSelector {
            options: ["high", "low"]
                .into_iter()
                .map(|id| EffortOption {
                    id: id.into(),
                    name: id.into(),
                })
                .collect(),
            current: level.into(),
        };
        pair.harness.set_session_model("chapter", "alpha");
        let (level, shown) = if changed == "default" {
            ("", "Harness default")
        } else {
            ("low", "low")
        };
        pair.harness.set_session_effort("chapter", effort(level));
        pair.service.on_harness_readable(&mut pair.log);
        let card = pair.request(&pair.send("queue"));
        let detail = card["detail"].as_str().unwrap();
        assert!(
            detail.contains("Model  alpha") && detail.contains(&format!("Effort  {shown}")),
            "{detail}"
        );
        assert_eq!(pair.answer(&card, "once")["reply"], "ok");
        let queued = result(&pair.next());
        match changed {
            "caller" => finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &pair.caller, 1),
            "process" => {
                let mut replacement = pair.peer;
                replacement.start_time = replacement.start_time.map(|time| time + 1);
                pair.harness.set_process(&pair.caller, replacement);
            }
            "root" => {
                pair.fulcrum
                    .state
                    .lock()
                    .unwrap()
                    .root_grants
                    .insert(pair.target.clone());
            }
            "model" => pair.harness.set_session_model("chapter", "beta"),
            "effort" | "default" => pair.harness.set_session_effort("chapter", effort("high")),
            _ => unreachable!(),
        }
        pair.finish();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            pair.service.on_wake(&mut pair.log);
            let state = pair
                .db
                .query_row(
                    "SELECT state FROM queued WHERE id=?1",
                    [queued["queued_id"].as_str().unwrap()],
                    |row| row.get::<_, String>(0),
                )
                .unwrap();
            if state == "dropped" {
                break;
            }
            assert!(Instant::now() < deadline, "{changed} led to {state}");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            pair.db
                .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert!(
            !pair
                .harness
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
        );
    }
}

#[test]
fn an_unanswered_allowance_check_refuses_the_action_and_leaves_the_loop_responsive() {
    let mut pair = Pair::new("full-access");
    pair.fulcrum.state.lock().unwrap().stall_allowances = true;
    assert!(pair.begin(&pair.stop()).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let status = pair
        .service
        .handle_request(1, true, false, &json!({"op":"status"}), &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(status["reply"], "status", "{status}");
    assert_eq!(pair.next()["ok"], false);
    pair.assert_no_delivery();
}

#[test]
fn the_socket_rejects_a_request_without_kernel_credentials() {
    use crowbar_lever::channel::{Channel, RequestDispatcher};
    let mut pair = Pair::new("full-access");
    let channel = Channel {
        peer: "client",
        whose: "person",
        uid: 1234,
        is_person: true,
        is_tool: false,
    };
    let stop = json!({"op":"stop","thread":pair.target});
    let result = pair.service.dispatch_request(17, channel, None, &stop, &mut pair.log);
    let reply = serde_json::to_value(result.reply.unwrap()).unwrap();
    assert_eq!(reply["code"], "refused", "{reply}");
    assert_eq!(reply["message"], "This thread is unavailable.");
    pair.assert_no_delivery();
}

#[test]
fn a_new_root_allowance_during_model_selection_prevents_the_prompt() {
    let mut pair = Pair::new("full-access");
    pair.finish();
    let call = pair.call(json!({"thread_id":pair.target,"message":"Read this.","model":"alpha"}));
    pair.start_probe(&call);
    pair.catalog("alpha", &["ask-first"]);
    pair.wait_for(|c| matches!(c,RecordedCall::SetSessionModel{model,..} if model=="alpha"));
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(pair.target.clone());
    pair.selected(HarnessEvent::ModelSet {
        thread_id: pair.target.clone(),
        turn: Some(2),
        model: "alpha".into(),
        catalog: None,
    });
    let reply = pair.next();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        !pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.len() >= 3);
}

#[test]
fn native_permission_for_a_thread_action_cannot_be_granted_forever_or_by_a_thread() {
    let mut pair = Pair::new("ask-first");
    pair.harness.push_event(HarnessEvent::PermissionRequested {
        thread_id: pair.caller.clone(),
        harness_subagent_id: None,
        subagent_title: None,
        handle: 12,
        harness_call_id: "send".into(),
        kind: Some("other".into()),
        title: "crowbar_send_thread".into(),
        detail: Some(format!("Send to {}.\nMessage\nRead this.", pair.target)),
        path: None,
        answers: vec![
            ("once".into(), "Allow once".into()),
            ("always".into(), "Always allow".into()),
            ("no".into(), "Refuse".into()),
        ],
        questions: Vec::new(),
    });
    let event = pair
        .service
        .on_harness_readable(&mut pair.log)
        .broadcasts
        .into_iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message;
    let status = json!({"op":"remote-status"});
    let pending = pair
        .service
        .handle_request(8, true, false, &status, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(pending["prompts"][&pair.caller][0]["request"], event["request"]);
    assert!(!event["answers"].to_string().contains("always"));
    assert_eq!(pair.answer(&event, "always")["code"], "invalid-answer");
    let forged = json!({"op":"answer","thread":pair.caller,"request":event["request"],"answer":"once"});
    let refused = pair
        .service
        .handle_request_from(79, true, false, Some(pair.peer), &forged, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "unauthorized", "{refused}");
    assert_eq!(pair.answer(&event, "once")["reply"], "ok");
    let card = pair.request(&pair.send("queue"));
    let pending = pair
        .service
        .handle_request(8, true, false, &status, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(pending["prompts"][&pair.caller][0]["request"], card["request"]);
    assert_eq!(pair.answer(&card, "no")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    pair.assert_no_delivery();
}

#[test]
fn an_approval_must_fit_the_entire_destination_and_message() {
    let mut pair = Pair::new("ask-first");
    let call = pair.call(json!({"thread_id":pair.target,"message":"x".repeat(16384)}));
    let reply = pair.response(&call);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["text"].as_str().unwrap().contains("16 KiB"), "{reply}");
    pair.assert_no_delivery();
}

#[test]
fn a_missing_live_effort_never_silently_runs_the_model_at_its_default() {
    let mut pair = Pair::new("full-access");
    pair.finish();
    let mut call = pair.switch("auto");
    call["arguments"]["mode"] = json!("ask-first");
    pair.start_probe(&call);
    pair.catalog("alpha", &["ask-first"]);
    pair.wait_for(|c| matches!(c,RecordedCall::SetSessionModel{model,..} if model=="alpha"));
    pair.selected(HarnessEvent::ModelSet {
        thread_id: pair.target.clone(),
        turn: Some(2),
        model: "alpha".into(),
        catalog: None,
    });
    let reply = pair.next();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(
        !pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn allowance_replies_preserve_the_confirmed_root_asks_seen_by_wait_thread() {
    let mut pair = Pair::new("full-access");
    let wait = json!({"op":"mcp-call","auth":pair.auth,"session":pair.token,"meta_session":"main",
        "tool":"wait_thread","arguments":{"thread_id":pair.target,"timeout_ms":0}});
    for waiting in [true, false] {
        pair.fulcrum.state.lock().unwrap().thread_asks =
            Some(if waiting { pair.target.clone() } else { String::new() });
        let deadline = Instant::now() + Duration::from_secs(3);
        while result(&pair.response(&wait))["waiting_on_person"] != waiting {
            pair.service.on_wake(&mut pair.log);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(result(&pair.response(&pair.send("queue")))["delivered"], "queued");
        assert_eq!(result(&pair.response(&wait))["waiting_on_person"], waiting);
        let status = json!({"op":"remote-status"});
        let reply = pair
            .service
            .handle_request(15, true, false, &status, &mut pair.log)
            .reply
            .unwrap();
        let roots = if waiting { json!([pair.target]) } else { json!([]) };
        assert_eq!(
            reply,
            json!({"reply":"remote-status","roots":roots,"shares":[],"prompts":{},"default_instance":"fake","harnesses":[
                {"id":"fake","name":"Fake","kind":"opencode","accent":"#49D7E8","state":"signed-in"}
            ]})
        );
        let refused = pair
            .service
            .handle_thread_request(16, true, &pair.caller, &status, &mut pair.log)
            .reply
            .unwrap();
        assert_eq!(refused["code"], "unauthorized");
        let surface = pair
            .service
            .handle_request(17, false, false, &status, &mut pair.log)
            .reply
            .unwrap();
        assert_eq!(surface["code"], "unsupported");
    }
}

#[test]
fn a_steer_receipt_cannot_reveal_a_link_after_project_access_ends() {
    let mut pair = Pair::new("full-access");
    assert!(pair.begin(&pair.send("steer")).is_none());
    let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
        unreachable!()
    };
    pair.db
        .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&pair.target])
        .unwrap();
    pair.harness
        .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    let effects = pair.service.on_harness_readable(&mut pair.log);
    assert!(
        effects
            .broadcasts
            .iter()
            .any(|event| event.message["event"] == "steered")
    );
    let reply = effects.replies.into_iter().find(|r| r.peer_id == TOOL).unwrap();
    assert!(reply.subscribe.is_none());
    assert_eq!(reply.message["ok"], false, "{}", reply.message);
    assert!(!reply.message.to_string().contains("Chapter"));
    assert!(!reply.message.to_string().contains(&pair.target));
}

#[test]
fn a_managed_copy_does_not_stand_in_for_the_project_folder() {
    let mut pair = Pair::new("full-access");
    let project: String = pair
        .db
        .query_row("SELECT project_id FROM threads WHERE id=?1", [&pair.caller], |r| {
            r.get(0)
        })
        .unwrap();
    let create = json!({"op":"create-project-copy","project":project,"key":"draft"});
    let response = pair
        .service
        .handle_request(9, true, false, &create, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 9));
    assert_eq!(response["reply"], "project-copy", "{response}");
    let working = response["copy"]["working"]["path"].as_str().unwrap();
    let unique = PathBuf::from(working).join("notes");
    std::fs::write(&unique, "Private draft").unwrap();
    pair.db
        .execute("UPDATE threads SET cwd=?1 WHERE id=?2", (working, &pair.target))
        .unwrap();
    let denied = pair.response(&pair.call(json!({"thread_id":"t-ffffffffffff"})));
    assert_eq!(pair.response(&pair.send("queue")), denied);
    assert_eq!(pair.response(&pair.stop()), denied);
    pair.assert_no_delivery();
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    assert_eq!(std::fs::read_to_string(unique).unwrap(), "Private draft");
}

#[test]
fn overlapping_projects_require_an_explicit_owner_on_both_threads() {
    let mut pair = Pair::new("full-access");
    pair.db.execute_batch(
        "INSERT INTO projects (id,name) VALUES ('p-other','Other');
         INSERT INTO project_folders (project,path,identity,main)
             SELECT 'p-other',path,identity,1 FROM project_folders WHERE project=(SELECT id FROM projects WHERE name='Book');"
    ).unwrap();
    let denied = pair.response(&pair.call(json!({"thread_id":"t-ffffffffffff"})));
    for chosen in [pair.caller.clone(), pair.target.clone()] {
        assert_eq!(pair.response(&pair.send("queue")), denied);
        assert_eq!(pair.response(&pair.stop()), denied);
        pair.assert_no_delivery();
        pair.db
            .execute("UPDATE threads SET project_state='chosen' WHERE id=?1", [chosen])
            .unwrap();
    }
    assert_eq!(result(&pair.response(&pair.send("queue")))["delivered"], "queued");
}

#[test]
fn a_refused_auto_steer_cannot_queue_after_a_new_grant_or_reveal_a_changed_title() {
    let mut pair = Pair::new("full-access");
    assert!(pair.begin(&pair.send("auto")).is_none());
    let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
        unreachable!()
    };
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(pair.target.clone());
    pair.db
        .execute(
            "UPDATE threads SET title='Private replacement' WHERE id=?1",
            [&pair.target],
        )
        .unwrap();
    pair.harness.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("too late".into()),
    });
    let effects = pair.service.on_harness_readable(&mut pair.log);
    let reply = effects
        .replies
        .into_iter()
        .find(|r| r.peer_id == TOOL)
        .map_or_else(|| pair.next(), |r| r.message);
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!reply.to_string().contains("Private replacement"));
    assert_eq!(
        pair.db
            .query_row("SELECT state FROM queued", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "dropped"
    );
}

impl Pair {
    fn add_wait(&self) {
        self.db.execute("INSERT INTO waits (id,thread_id,kind,spec,what,repeat,next_at,created_at) VALUES ('w-example',?1,'time','{\"every\":3600,\"note\":\"Check the build log.\"}','Hourly',1,?2,?3)",(&self.target,unix_now()+3600,unix_now())).unwrap();
    }
}

#[test]
fn an_approval_names_the_background_commands_it_ends_and_no_others() {
    for restart in [false, true] {
        let mut pair = Pair::new("ask-first");
        let moved = work_beside_a_turn(&pair.target)[1].clone();
        let act = if restart { pair.send("restart") } else { pair.stop() };
        let earlier = pair.request(&act);
        pair.harness.push_events(moved);
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(pair.answer(&earlier, "once")["reply"], "ok");
        assert_eq!(pair.next()["ok"], false);
        assert!(pair.harness.take_stopped_commands().is_empty());
        let current = pair.request(&act);
        let named = [
            (&earlier, ["0 background commands", "its background commands"]),
            (&current, ["1 background command ", "its background commands"]),
        ];
        for (request, words) in named {
            let detail = request["detail"].as_str().unwrap();
            assert!(detail.contains(words[usize::from(restart)]), "{detail}");
        }
    }
}

#[test]
fn an_approved_message_goes_ahead_whatever_background_command_comes_or_goes() {
    for (before, after) in [("background", "done"), ("working", "background")] {
        let mut pair = Pair::new("ask-first");
        let target = pair.target.clone();
        pair.harness
            .push_events(vec![moved_command(&target, "working"), moved_command(&target, before)]);
        pair.service.on_harness_readable(&mut pair.log);
        let approval = pair.request(&pair.send("queue"));
        pair.harness.push_events(vec![moved_command(&target, after)]);
        pair.service.on_harness_readable(&mut pair.log);
        assert_eq!(pair.answer(&approval, "once")["reply"], "ok");
        assert_eq!(result(&pair.next())["delivered"], "queued", "{before} to {after}");
    }
}

#[test]
fn stop_withdraws_the_actual_subagent_and_holds_the_wait_named_by_the_request() {
    let mut pair = Pair::new("ask-first");
    let stale = pair.request(&pair.stop());
    pair.add_wait();
    pair.selected(task_helper(&pair.target, "working"));
    assert_eq!(pair.answer(&stale, "once")["reply"], "ok");
    assert_eq!(pair.next()["ok"], false);
    pair.assert_no_delivery();
    let fresh = pair.request(&pair.stop());
    let detail = fresh["detail"].as_str().unwrap();
    assert!(detail.contains("1 subagent") && detail.contains("1 wait"), "{detail}");
    assert_eq!(pair.answer(&fresh, "once")["reply"], "ok");
    assert_eq!(result(&pair.next())["stopped"], true);
    let calls = pair.harness.take_calls();
    for session in ["chapter", "helper"] {
        assert!(
            calls
                .iter()
                .any(|c| matches!(c,RecordedCall::CancelSession{session_id} if session_id==session)),
            "{calls:?}"
        );
    }
    assert_eq!(
        pair.db
            .query_row("SELECT held FROM waits", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "stop"
    );
}

#[test]
fn a_stop_of_the_whole_thread_outlasts_lever_for_each_of_its_subagents() {
    for stop in [false, true] {
        let mut pair = Pair::new("full-access");
        let target = pair.target.clone();
        let works = |session: &str, title: &str| HarnessEvent::SubagentUpdated {
            thread_id: target.clone(),
            harness_subagent_id: session.into(),
            title: Some(title.into()),
            state: Some("working".into()),
            error: None,
            launch: Some(Default::default()),
        };
        pair.harness
            .push_events([works("silent", "Silent"), works("talking", "Asks")]);
        pair.service.on_harness_readable(&mut pair.log);
        if stop {
            let request = json!({"op":"stop","thread":target});
            let outcome = pair.service.handle_request(5, true, false, &request, &mut pair.log);
            assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        }
        pair.selected(works("talking", "Talks"));
        Store::open(std::path::Path::new(pair.db.path().unwrap()), unix_now()).unwrap();
        let states: String = pair
            .db
            .query_row(
                "SELECT group_concat(title||' '||state) FROM (SELECT * FROM subagents ORDER BY title)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let expected = if stop {
            "Silent stopped,Talks stopped"
        } else {
            "Silent interrupted,Talks interrupted"
        };
        let state: String = pair
            .db
            .query_row(
                "SELECT state FROM turns WHERE thread_id=?1 AND turn_number=1",
                [&target],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, if stop { "stopped" } else { "interrupted" });
        assert_eq!(states, expected);
    }
}

#[test]
fn a_repeated_stop_reaches_a_late_helper_once() {
    for late in [false, true] {
        let mut pair = Pair::new("full-access");
        let stop = json!({"op":"stop","thread":pair.target});
        if !late {
            pair.selected(task_helper(&pair.target, "working"));
        }
        let outcome = pair.service.handle_request(5, true, false, &stop, &mut pair.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        if late {
            pair.selected(task_helper(&pair.target, "working"));
        }
        let mut sessions = task_cancellations(&pair.harness);
        sessions.sort();
        assert_eq!(sessions, ["chapter", "helper"]);
        let outcome = pair.service.handle_request(5, true, false, &stop, &mut pair.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        assert!(task_cancellations(&pair.harness).is_empty());
    }
}

#[test]
fn a_turn_stop_before_confirmation_survives_shutdown_with_the_right_scope() {
    for stop_all in [false, true] {
        let mut pair = Pair::new("full-access");
        let request = if stop_all {
            json!({"op":"stop-all"})
        } else {
            json!({"op":"stop","thread":pair.target,"turn":1})
        };
        let answer = pair
            .service
            .handle_request(5, true, false, &request, &mut pair.log)
            .reply
            .unwrap();
        assert_eq!(answer["reply"], "ok", "{answer}");
        let path = std::path::PathBuf::from(pair.db.path().unwrap());
        pair.service.shutdown(&mut pair.log).unwrap();
        let expected = if stop_all { "stopped" } else { "interrupted" };
        let state = |thread: &str| {
            pair.db
                .query_row(
                    "SELECT state FROM turns WHERE thread_id=?1 AND turn_number=1",
                    [thread],
                    |row| row.get::<_, String>(0),
                )
                .unwrap()
        };
        assert_eq!(state(&pair.caller), expected);
        assert_eq!(state(&pair.target), "stopped");
        let reopened = Store::open(&path, unix_now()).unwrap();
        assert_eq!(state(&pair.caller), expected);
        assert_eq!(state(&pair.target), "stopped");
        reopened.close().unwrap();
    }
}

fn refused_turn_stop() -> (Pair, Value) {
    let mut pair = Pair::new("full-access");
    pair.db
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
         BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    let stop = json!({"op":"stop","thread":pair.target,"turn":1});
    let failed = pair
        .service
        .handle_request(5, true, false, &stop, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(failed["code"], "storage-error", "{failed}");
    assert!(
        pair.harness
            .calls()
            .iter()
            .any(|call| matches!(call,RecordedCall::CancelSession {session_id} if session_id=="chapter"))
    );
    pair.db.execute_batch("DROP TRIGGER full").unwrap();
    (pair, stop)
}

#[test]
fn a_turn_stop_that_could_not_be_saved_is_retried_before_lever_acknowledges_it() {
    let (mut pair, _) = refused_turn_stop();
    pair.service.on_wake(&mut pair.log);
    let reopened = Store::open(std::path::Path::new(pair.db.path().unwrap()), unix_now()).unwrap();
    assert_eq!(reopened.turn_state(&pair.target, 1).unwrap(), Some(TurnState::Stopped));
    reopened.close().unwrap();
}

#[test]
fn a_repeated_stop_can_succeed_as_soon_as_storage_recovers() {
    let (mut pair, stop) = refused_turn_stop();
    pair.harness.take_calls();
    let reply = pair
        .service
        .handle_request(5, true, false, &stop, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "ok", "{reply}");
    assert!(task_cancellations(&pair.harness).is_empty());
    let reopened = Store::open(std::path::Path::new(pair.db.path().unwrap()), unix_now()).unwrap();
    assert_eq!(reopened.turn_state(&pair.target, 1).unwrap(), Some(TurnState::Stopped));
    reopened.close().unwrap();
}

#[test]
fn a_confirmed_end_releases_the_thread_before_the_next_stop_retry() {
    let (mut pair, earlier) = refused_turn_stop();
    pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: pair.target.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    pair.service.on_harness_readable(&mut pair.log);
    let send = json!({"op":"send","thread":pair.target,"text":"Next"});
    let reply = pair
        .service
        .handle_request(5, true, false, &send, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 5));
    assert_eq!(reply["reply"], "sent", "{reply}");
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &pair.target, 2);
    pair.harness.take_calls();
    let stop = json!({"op":"stop","thread":pair.target,"turn":2});
    for (request, calls) in [(&earlier, vec![]), (&stop, vec!["chapter"]), (&stop, vec![])] {
        let outcome = pair.service.handle_request(5, true, false, request, &mut pair.log);
        assert_eq!(outcome.reply.unwrap()["reply"], "ok");
        assert_eq!(task_cancellations(&pair.harness), calls);
    }
}

#[test]
fn a_subagents_stop_that_could_not_be_saved_is_retried_without_another_harness_event() {
    let mut pair = Pair::new("full-access");
    let target = pair.target.clone();
    pair.selected(task_helper(&target, "working"));
    pair.db
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key LIKE 'stopping_subagent:%'
             BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    let request = json!({"op":"stop","thread":target});
    let outcome = pair.service.handle_request(5, true, false, &request, &mut pair.log);
    let reply = outcome.reply.unwrap();
    assert_eq!(reply["code"], "storage-error", "{reply}");
    let marks = "SELECT count(*) FROM meta WHERE key LIKE 'stopping_subagent:%'";
    let marked = |pair: &Pair| pair.db.query_row(marks, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(marked(&pair), 0);
    pair.db.execute_batch("DROP TRIGGER full").unwrap();
    pair.service.on_wake(&mut pair.log);
    assert_eq!(marked(&pair), 1);
    pair.selected(task_helper(&target, "working"));
    assert_eq!(marked(&pair), 1);
    pair.selected(task_helper(&target, "stopped"));
    assert_eq!(marked(&pair), 0);
}

#[test]
fn restart_waits_for_the_last_subagent_and_never_undoes_the_persons_stop() {
    for stop in [false, true] {
        let mut pair = Pair::new("full-access");
        pair.selected(task_helper(&pair.target, "working"));
        assert!(pair.begin(&pair.send("restart")).is_none());
        pair.wait_for(|c| matches!(c,RecordedCall::CancelSession{session_id} if session_id=="chapter"));
        pair.selected(HarnessEvent::PromptFinished {
            thread_id: pair.target.clone(),
            turn: 1,
            outcome: TurnOutcome::Stopped,
        });
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(!effects.replies.iter().any(|r| r.peer_id == TOOL));
        if stop {
            let request = json!({"op":"stop","thread":pair.target});
            assert_eq!(
                pair.service
                    .handle_request(5, true, false, &request, &mut pair.log)
                    .reply
                    .unwrap()["reply"],
                "ok"
            );
        }
        pair.selected(task_helper(&pair.target, "stopped"));
        let reply = pair.next();
        assert_eq!(reply["ok"], !stop, "{reply}");
        assert_eq!(
            pair.harness
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { turn: 2, .. })),
            !stop
        );
    }
}

#[test]
fn changing_instances_hands_off_the_same_history_without_changing_the_persons_pick() {
    let mut pair = Pair::with_instances("full-access", true);
    pair.finish();
    let last_pick = |db: &rusqlite::Connection| {
        db.query_row("SELECT value FROM meta WHERE key='last_pick'", [], |r| {
            r.get::<_, String>(0)
        })
        .ok()
    };
    let before = last_pick(&pair.db);
    let call = pair.call(json!({"thread_id":pair.target,"message":"Continue here.","instance":"other","model":"beta"}));
    pair.start_probe(&call);
    pair.catalog("beta", &["ask-first"]);
    pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    let target = pair.target.clone();
    pair.wait_for(
        |c| matches!(c,RecordedCall::EnsureSession{thread_id,turn:2,existing_session_id:None,..} if thread_id==&target),
    );
    pair.harness.set_session_mode("moved", "ask-first");
    pair.selected(HarnessEvent::SessionReady {
        thread_id: target.clone(),
        session_id: "moved".into(),
        afresh: false,
        catalog: None,
        current_model: Some("beta".into()),
    });
    assert_eq!(result(&pair.next())["turn"], 2);
    let calls = pair.harness.take_calls();
    assert!(calls.iter().any(|c| matches!(c,RecordedCall::SendPrompt{thread_id,turn:2,session_id,context:Some(context),text,..}
        if thread_id==&target && session_id=="moved" && context.contains("<thread-history") && context.contains("Chapter") && !context.contains("Index") && text=="Continue here.")),"{calls:?}");
    assert!(pair.db.query_row("SELECT from_instance='fake' AND to_instance='other' AND turn_number=2 FROM thread_moves WHERE thread_id=?1",[&pair.target],|r|r.get::<_,bool>(0)).unwrap());
    assert_eq!(before, last_pick(&pair.db));
}

#[test]
fn no_send_or_stop_can_outlive_its_project_limits_or_a_stopped_caller() {
    let mut pair = Pair::new("full-access");
    let set = json!({"op":"set-project-delegation","expected":[],"projects":[{"folder":pair._dir.0,"allowed":[]}]});
    let saved = pair
        .service
        .handle_request(17, true, false, &set, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 17));
    assert_eq!(saved["reply"], "ok", "{saved}");
    assert_eq!(pair.response(&pair.send("queue"))["ok"], false);
    assert_eq!(pair.response(&pair.stop())["ok"], false);
    pair.assert_no_delivery();

    let mut pair = Pair::new("full-access");
    let disable = json!({"op":"set-delegation","expected":{},"delegation":{"disabled":["fake"]}});
    let saved = pair
        .service
        .handle_request(17, true, false, &disable, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(saved["reply"], "ok", "{saved}");
    assert_eq!(pair.response(&pair.send("queue"))["ok"], false);
    assert_eq!(pair.response(&pair.stop())["ok"], false);
    pair.assert_no_delivery();

    let mut pair = Pair::new("full-access");
    pair.db
        .execute("UPDATE threads SET waits_stopped=1 WHERE id=?1", [&pair.caller])
        .unwrap();
    assert_eq!(pair.response(&pair.send("queue"))["ok"], false);
    assert_eq!(pair.response(&pair.stop())["ok"], false);
    pair.assert_no_delivery();
}

#[test]
fn restart_leaves_completed_assignments_alone_and_refuses_active_ones() {
    let mut pair = Pair::new("full-access");
    bridge_reviews::saved_answer(&pair._dir, &pair.db, &pair.target, "Reviewed.");
    pair.db
        .execute_batch(
            "UPDATE turns SET state='working',ended_at=NULL WHERE thread_id='child' AND turn_number=1;
             UPDATE tasks SET state='working',ended_at=NULL;",
        )
        .unwrap();
    let refused = pair.response(&pair.send("restart"));
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("attached tasks"));
    assert!(pair.harness.take_calls().is_empty());
    pair.db
        .execute_batch(
            "UPDATE turns SET state='done',ended_at=2 WHERE thread_id='child' AND turn_number=1;
             UPDATE tasks SET state='done',ended_at=2;",
        )
        .unwrap();
    assert!(pair.begin(&pair.send("restart")).is_none());
    pair.wait_for(|c| matches!(c, RecordedCall::CancelSession{session_id} if session_id=="chapter"));
    pair.selected(HarnessEvent::PromptFinished {
        thread_id: pair.target.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    assert_eq!(result(&pair.next())["delivered"], "started");
    assert_eq!(
        pair.db
            .query_row("SELECT state FROM tasks", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "done"
    );
}

#[test]
fn a_catalog_probe_cannot_finish_a_restart_after_the_main_session_changed() {
    let mut pair = Pair::new("full-access");
    pair.start_probe(&pair.switch("restart"));
    pair.db
        .execute(
            "UPDATE threads SET harness_session_id='other' WHERE id=?1",
            [&pair.caller],
        )
        .unwrap();
    pair.catalog("alpha", &["ask-first", "plan"]);
    assert_eq!(pair.next()["ok"], false);
    pair.assert_no_delivery();
}

#[test]
fn a_session_opened_before_registration_cannot_send_or_stop_work_in_a_replacement_folder() {
    for session in ["main", "chapter"] {
        let mut pair = Pair::in_project("full-access", false, Some(session));
        let refused = pair.response(&pair.call(json!({"thread_id":"t-ffffffffffff"})));
        assert_eq!(pair.response(&pair.send("queue")), refused, "{session}");
        assert_eq!(pair.response(&pair.stop()), refused, "{session}");
        pair.assert_no_delivery();
        assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    }
}

#[test]
fn a_replaced_project_conceals_working_state_and_mode_just_like_an_unknown_id() {
    let mut pair = Pair::new("full-access");
    std::fs::rename(&pair.project, pair.project.with_extension("moved")).unwrap();
    std::fs::create_dir(&pair.project).unwrap();
    let mut guess = pair.stop();
    guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
    let refusal = pair.response(&guess);
    for mode in ["plan", "full-access"] {
        let mut call = pair.send("auto");
        call["arguments"]["mode"] = json!(mode);
        assert_eq!(pair.response(&call), refusal);
    }
    pair.assert_no_delivery();
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
}

#[test]
fn a_restart_cannot_pick_a_model_that_appeared_after_the_request() {
    for known in [true, false] {
        let mut pair = Pair::new("ask-first");
        let set_default = |pair: &mut Pair, model| {
            pair.selected(HarnessEvent::CatalogUpdated {
                thread_id: pair.caller.clone(),
                catalog: Some(one_model_catalog(model)),
                current_model: None,
                current_mode: None,
                effort_changed: false,
            });
        };
        if known {
            set_default(&mut pair, "alpha");
        }
        let card = pair.request(&pair.send("restart"));
        let detail = card["detail"].as_str().unwrap();
        let expected = if known {
            "Model  alpha"
        } else {
            "Model  Harness default"
        };
        assert!(detail.contains(expected), "{detail}");
        set_default(&mut pair, "beta");
        assert_eq!(pair.answer(&card, "once")["reply"], "ok");
        assert_eq!(pair.next()["ok"], false);
        pair.assert_no_delivery();
    }
}

struct ProbeGate {
    state: std::sync::Arc<(
        std::sync::Mutex<(bool, crowbar_protocol::lever::InstanceState)>,
        std::sync::Condvar,
    )>,
}

struct GatedProber {
    state: std::sync::Arc<(
        std::sync::Mutex<(bool, crowbar_protocol::lever::InstanceState)>,
        std::sync::Condvar,
    )>,
}

impl ProbeGate {
    fn new(final_state: crowbar_protocol::lever::InstanceState) -> (Self, GatedProber) {
        let state = std::sync::Arc::new((std::sync::Mutex::new((false, final_state)), std::sync::Condvar::new()));
        (
            Self {
                state: std::sync::Arc::clone(&state),
            },
            GatedProber { state },
        )
    }

    fn hold(&self, next_state: crowbar_protocol::lever::InstanceState) {
        let (lock, _) = &*self.state;
        let mut guard = lock.lock().unwrap();
        guard.0 = false;
        guard.1 = next_state;
    }

    fn release(&self) {
        let (lock, cv) = &*self.state;
        let mut guard = lock.lock().unwrap();
        guard.0 = true;
        cv.notify_all();
    }
}

impl Drop for ProbeGate {
    fn drop(&mut self) {
        self.release();
    }
}

impl crowbar_lever::probe::InstanceProber for GatedProber {
    fn quick_probe(
        &self,
        instance: &crowbar_protocol::lever::HarnessInstanceConfig,
    ) -> crowbar_lever::probe::ProbeResult {
        use crowbar_protocol::lever::InstanceState;
        let state = if !instance.enabled {
            InstanceState::Off
        } else {
            InstanceState::NotSignedIn
        };
        crowbar_lever::probe::ProbeResult {
            confirmed_by: None,
            account: None,
            installed: true,
            state,
            version: None,
            signed_in_as: None,
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: false,
            keyring_probed: true,
        }
    }

    fn probe(&self, instance: &crowbar_protocol::lever::HarnessInstanceConfig) -> crowbar_lever::probe::ProbeResult {
        use crowbar_protocol::lever::InstanceState;
        if instance.id == "signed-out-first" {
            return self.quick_probe(instance);
        }
        let (lock, cv) = &*self.state;
        let guard = cv.wait_while(lock.lock().unwrap(), |s| !s.0).unwrap();
        let final_state = guard.1;
        drop(guard);
        let state = if !instance.enabled {
            InstanceState::Off
        } else {
            match instance.id.as_str() {
                "fake" if final_state == InstanceState::SignInUnknown => InstanceState::SignedIn,
                "locked" => InstanceState::Locked,
                "missing" => InstanceState::NotInstalled,
                "unsupported" => InstanceState::UnsupportedVersion,
                _ => final_state,
            }
        };
        crowbar_lever::probe::ProbeResult {
            confirmed_by: (instance.id != "local-only"
                && matches!(state, InstanceState::SignedIn | InstanceState::NotSignedIn))
            .then(crowbar_lever::harness::AccountRequest::start),
            account: None,
            installed: state != InstanceState::NotInstalled,
            state,
            version: (state != InstanceState::NotInstalled).then(|| "2.4.1".into()),
            signed_in_as: (state == InstanceState::SignedIn).then(|| "person@example.org".into()),
            state_detail: None,
            sensitive_env_set: Vec::new(),
            keyring_locked: state == InstanceState::Locked,
            keyring_probed: true,
        }
    }
}

impl Pair {
    fn during_startup_check(
        mode: &str,
        final_state: crowbar_protocol::lever::InstanceState,
        extra_instances: Vec<Value>,
    ) -> (Self, ProbeGate) {
        let (gate, prober) = ProbeGate::new(final_state);
        let pair = Self::build(mode, None, move |store, harness, fulcrum, dir, _log| {
            let mut instances: Vec<crowbar_protocol::lever::HarnessInstanceConfig> = vec![
                serde_json::from_value(json!({
                    "id": "fake",
                    "kind": "opencode",
                    "name": "Fake",
                    "program": "fake-harness",
                }))
                .unwrap(),
            ];
            for extra in extra_instances {
                instances.push(serde_json::from_value(extra).unwrap());
            }
            let settings =
                crowbar_lever::settings::SettingsManager::in_memory(crowbar_lever::settings::LeverSettings {
                    instances,
                    ..Default::default()
                });
            let mut service = Service::with_settings(
                store,
                settings,
                Box::new(harness.factory()),
                Box::new(prober),
                crowbar_lever::keyring::MemoryKeyring::unlocked(),
                Some(fulcrum.sock.clone()),
                dir.0.join("tool.sock"),
                DEFAULT_IDLE_TIMEOUT,
                DEFAULT_STOP_TIMEOUT,
                DEFAULT_WAKE_QUIET,
                DEFAULT_DISCOVERY_DEBOUNCE,
            );
            service.set_fulcrum_patience_for_test(LIMIT);
            service
        });
        (pair, gate)
    }

    fn during_startup_check_with_secret(
        mode: &str,
        final_state: crowbar_protocol::lever::InstanceState,
        secret_name: &str,
        secret_value: &str,
    ) -> (Self, ProbeGate) {
        let (gate, prober) = ProbeGate::new(final_state);
        let secret_name = secret_name.to_owned();
        let secret_value = secret_value.to_owned();
        let pair = Self::build(mode, None, move |store, harness, fulcrum, dir, log| {
            let instances: Vec<crowbar_protocol::lever::HarnessInstanceConfig> = vec![
                serde_json::from_value(json!({
                    "id": "fake",
                    "kind": "opencode",
                    "name": "Fake",
                    "program": "fake-harness",
                }))
                .unwrap(),
            ];
            let settings =
                crowbar_lever::settings::SettingsManager::in_memory(crowbar_lever::settings::LeverSettings {
                    instances,
                    ..Default::default()
                });
            let mut service = Service::with_settings(
                store,
                settings,
                Box::new(harness.factory()),
                Box::new(prober),
                crowbar_lever::keyring::MemoryKeyring::unlocked(),
                Some(fulcrum.sock.clone()),
                dir.0.join("tool.sock"),
                DEFAULT_IDLE_TIMEOUT,
                DEFAULT_STOP_TIMEOUT,
                DEFAULT_WAKE_QUIET,
                DEFAULT_DISCOVERY_DEBOUNCE,
            );
            service.set_fulcrum_patience_for_test(LIMIT);
            let set = json!({
                "op": "set-instance-secret",
                "instance": "fake",
                "name": secret_name,
                "value": secret_value,
            });
            let saved = service.handle_request(11, true, false, &set, log).reply.unwrap();
            assert_eq!(saved["reply"], "instance", "{saved}");
            service
        });
        (pair, gate)
    }

    fn wait_until_checking_instances(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let effects = self.service.on_wake(&mut self.log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == TOOL) {
                panic!("expected action to wait for startup check, got {}", reply.message);
            }
            if self.service.thread_action_waiting_for_instances_for_test(TOOL) {
                return;
            }
            assert!(Instant::now() < deadline, "action did not settle into waiting");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wait_for_request_card(&mut self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let effects = self.service.on_wake(&mut self.log);
            if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == TOOL) {
                panic!("expected a Request, got {}", reply.message);
            }
            if let Some(card) = effects.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
                return card.message;
            }
            assert!(Instant::now() < deadline, "missing Request");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn start_gated_probe(&mut self, gate: &ProbeGate, next_state: crowbar_protocol::lever::InstanceState) {
        gate.hold(next_state);
        assert!(
            self.service
                .handle_request(19, true, false, &json!({"op":"check-instances"}), &mut self.log)
                .reply
                .is_none()
        );
    }

    fn set_default_model(&mut self, model: &str) {
        self.selected(HarnessEvent::CatalogUpdated {
            thread_id: self.caller.clone(),
            catalog: Some(one_model_catalog(model)),
            current_model: None,
            current_mode: None,
            effort_changed: false,
        });
    }

    fn finish_and_settle(&mut self) {
        let idle_fds = self.service.wait_poll_fds().len();
        self.finish();
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.service.wait_poll_fds().len() > idle_fds {
            self.service.on_wake(&mut self.log);
            assert!(Instant::now() < deadline, "turn change snapshot did not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn startup_check_holds_send_thread_until_probe_finishes_then_succeeds() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    let immediate = pair.begin(&pair.send("queue"));
    assert!(immediate.is_none(), "expected pending send_thread, got {immediate:?}");
    pair.wait_until_checking_instances();
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let queued = result(&pair.next());
    assert_eq!(queued["delivered"], "queued");
    assert_eq!(queued["thread_id"], pair.target);

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    pair.finish_and_settle();
    let immediate = pair.begin(&pair.send("auto"));
    assert!(immediate.is_none(), "expected pending send_thread, got {immediate:?}");
    pair.wait_until_checking_instances();
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let started = result(&pair.next());
    assert_eq!(started["delivered"], "started");
    assert_eq!(started["thread_id"], pair.target);
    assert_eq!(started["turn"], 2);
}

#[test]
fn startup_check_refuses_send_thread_with_sign_in_reason_when_not_signed_in() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, Vec::new());
    let immediate = pair.begin(&pair.send("queue"));
    assert!(immediate.is_none(), "expected pending send_thread, got {immediate:?}");
    pair.wait_until_checking_instances();

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    let text = refused["text"].as_str().unwrap();
    assert!(text.contains("not signed in"), "{text}");
    assert!(text.contains("try again"), "{text}");
    assert!(!text.contains("Choose another independent thread"), "{text}");
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    let after = pair.response(&pair.send("queue"));
    assert_eq!(after, refused);
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    let stopped = result(&pair.response(&pair.stop()));
    assert_eq!(stopped["stopped"], true);
}

#[test]
fn a_send_reaches_a_thread_whose_harness_only_shows_that_it_is_not_signed_in() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({"id":"agy","kind":"antigravity","name":"Antigravity","program":"fake-harness"})];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, extra);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let start = json!({"op":"send","text":"Appendix","cwd":pair.project,"mode":"ask-first","instance":"agy"});
    let started = pair
        .service
        .handle_request(2, true, false, &start, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
    assert_eq!(started["reply"], "sent", "{started}");
    pair.target = started["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &pair.target,
        "appendix",
        "ask-first",
    );
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &pair.target, 1);
    let deadline = Instant::now() + Duration::from_secs(3);
    let matched = "SELECT count(*) FROM threads WHERE project_id IS NOT NULL AND project_state='matched'";
    while pair.db.query_row(matched, [], |r| r.get::<_, i64>(0)).unwrap() < 3 {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "target did not match project");
        std::thread::sleep(Duration::from_millis(1));
    }
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let reply = pair.response(&pair.send("queue"));
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(result(&reply)["delivered"], "queued", "{reply}");
}

#[test]
fn non_ready_instances_report_specific_refusals_after_folder_check() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![
        json!({"id":"off","kind":"acp","name":"Off","program":"fake-harness","enabled":false}),
        json!({"id":"locked","kind":"opencode","name":"Locked","program":"fake-harness","enabled":true}),
        json!({"id":"missing","kind":"opencode","name":"Missing","program":"fake-harness","enabled":true}),
        json!({"id":"unsupported","kind":"opencode","name":"Old","program":"fake-harness","enabled":true}),
    ];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, extra);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    pair.finish();

    for (instance, expected) in [
        ("off", "switched off"),
        ("locked", "locked"),
        ("missing", "not installed"),
        ("unsupported", "unsupported version"),
    ] {
        let mut call = pair.send("auto");
        call["arguments"]["instance"] = json!(instance);
        let refused = pair.response(&call);
        assert_eq!(refused["ok"], false, "{instance}: {refused}");
        let text = refused["text"].as_str().unwrap();
        assert!(text.contains(expected), "{instance}: {text}");
        assert!(
            !text.contains("Choose another independent thread"),
            "{instance}: {text}"
        );
    }
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn startup_check_and_not_signed_in_stay_hidden_from_unauthorized_targets() {
    use crowbar_protocol::lever::InstanceState;
    for settle in [false, true] {
        let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, Vec::new());
        if settle {
            gate.release();
            catalog::settle_instances(&mut pair.service, &mut pair.log);
        }
        let mut guess = pair.send("queue");
        guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
        let opaque = pair.response(&guess);
        assert_eq!(opaque["ok"], false);
        assert!(
            opaque["text"]
                .as_str()
                .unwrap()
                .contains("Choose another independent thread")
        );

        pair.db
            .execute("UPDATE threads SET project_id=NULL WHERE id=?1", [&pair.target])
            .unwrap();
        assert_eq!(pair.response(&pair.send("queue")), opaque);
        pair.db
            .execute(
                "UPDATE threads SET project_id=(SELECT id FROM projects WHERE name='Book') WHERE id=?1",
                [&pair.target],
            )
            .unwrap();

        pair.db
            .execute(
                "INSERT INTO thread_sides(child,parent,parent_turn,independent,instance,cwd)
                 VALUES (?1,?2,1,0,'fake',?3)",
                (&pair.target, &pair.caller, pair.project.to_str().unwrap()),
            )
            .unwrap();
        assert_eq!(pair.response(&pair.send("queue")), opaque);
        pair.db.execute("DELETE FROM thread_sides", []).unwrap();

        std::fs::rename(&pair.project, pair.project.with_extension("moved")).unwrap();
        std::fs::create_dir(&pair.project).unwrap();
        assert_eq!(pair.response(&pair.send("queue")), opaque);
        assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
        pair.assert_no_delivery();
    }
}

#[test]
fn startup_check_wait_stops_on_stop_all_caller_end_or_replaced_folder() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    let stop_all = pair
        .service
        .handle_request(3, true, false, &json!({"op":"stop-all"}), &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(stop_all["reply"], "ok");
    let replies = pair.service.take_peer_replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].peer_id, TOOL);
    assert_eq!(replies[0].message["ok"], false);
    pair.harness.take_calls();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    pair.assert_no_delivery();

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &pair.caller, 1);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    pair.assert_no_delivery();

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    let mut guess = pair.send("queue");
    guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
    let opaque = pair.response(&guess);
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    std::fs::rename(&pair.project, pair.project.with_extension("moved")).unwrap();
    std::fs::create_dir(&pair.project).unwrap();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert_eq!(pair.next(), opaque);
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn overlapping_probe_during_allowance_check_waits_without_spinning_and_rechecks_allowances() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    assert!(pair.begin(&pair.send("queue")).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "allowance check did not start");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    pair.wait_until_checking_instances();

    assert!(pair.service.poll_timeout_ms() > 0);
    for _ in 0..5 {
        assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
        assert!(pair.service.poll_timeout_ms() > 0);
    }
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(pair.target.clone());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("Fulcrum"));
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 2);
    pair.assert_no_delivery();
}

#[test]
fn startup_check_timeout_reports_checking_only_while_authority_holds() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, _gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    assert!(pair.service.expire_thread_action_for_test(TOOL));
    let timed_out = pair.next();
    assert_eq!(timed_out["ok"], false, "{timed_out}");
    assert_eq!(
        timed_out["text"],
        "Lever is still checking harness sign-in. Try again shortly."
    );
    pair.assert_no_delivery();

    let (mut pair, _gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &pair.caller, 1);
    assert!(pair.service.expire_thread_action_for_test(TOOL));
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(!refused["text"].as_str().unwrap().contains("checking harness sign-in"));
    assert!(refused["text"].as_str().unwrap().contains("permissions changed"));
    pair.assert_no_delivery();
}

#[test]
fn ask_first_refreshes_model_on_initial_startup_wait_but_not_after_approval_or_restart() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check("ask-first", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("restart")).is_none());
    pair.wait_until_checking_instances();
    pair.set_default_model("alpha");
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let card = pair.wait_for_request_card();
    assert!(card["detail"].as_str().unwrap().contains("Model  alpha"), "{card}");

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    pair.set_default_model("beta");
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    pair.wait_until_checking_instances();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("permissions changed"));
    pair.assert_no_delivery();

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    pair.set_default_model("alpha");
    assert!(pair.begin(&pair.send("restart")).is_none());
    pair.wait_for(|c| matches!(c, RecordedCall::CancelSession { .. }));

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    pair.set_default_model("beta");
    pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: pair.target.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    pair.service.on_harness_readable(&mut pair.log);
    let _ = pair.harness.take_calls();
    pair.wait_until_checking_instances();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("permissions changed"));
    pair.assert_no_delivery();
}

#[test]
fn probe_finishing_before_first_folder_check_still_refreshes_default_model() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) = Pair::during_startup_check("ask-first", InstanceState::SignedIn, Vec::new());
    pair.finish_and_settle();

    assert!(pair.begin(&pair.send("auto")).is_none());
    pair.set_default_model("alpha");
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let card = pair.wait_for_request_card();
    assert!(card["detail"].as_str().unwrap().contains("Model  alpha"), "{card}");
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    pair.wait_for(|c| matches!(c, RecordedCall::SetSessionModel { model, turn: Some(2), .. } if model == "alpha"));
    pair.selected(HarnessEvent::ModelSet {
        thread_id: pair.target.clone(),
        turn: Some(2),
        model: "alpha".into(),
        catalog: None,
    });
    let started = result(&pair.next());
    assert_eq!(started["delivered"], "started");
    assert_eq!(started["turn"], 2);
}

#[test]
fn stop_thread_during_startup_check_succeeds_without_waiting() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, _gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, Vec::new());
    let stopped = result(&pair.response(&pair.stop()));
    assert_eq!(stopped["stopped"], true);
}

#[test]
fn explicit_switch_during_startup_check_and_catalog_folder_replacement() {
    use crowbar_protocol::lever::InstanceState;
    let extra = || {
        vec![json!({
            "id": "other",
            "kind": "acp",
            "name": "Other",
            "program": "fake-harness",
            "enabled": true,
        })]
    };

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, extra());
    pair.finish_and_settle();
    let call = pair.call(json!({"thread_id":pair.target,"message":"Continue here.","instance":"other","model":"beta"}));
    assert!(pair.begin(&call).is_none());
    pair.wait_until_checking_instances();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
    pair.harness.push_event(HarnessEvent::Initialized);
    pair.service.on_harness_readable(&mut pair.log);
    let expected = pair.project.to_string_lossy().into_owned();
    pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { cwd, .. } if cwd == &expected));

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    assert!(pair.service.thread_action_waiting_for_instances_for_test(TOOL));
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.catalog("beta", &["ask-first"]);
    pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    let target = pair.target.clone();
    pair.wait_for(
        |c| matches!(c, RecordedCall::EnsureSession { thread_id, turn: 2, existing_session_id: None, .. } if thread_id == &target),
    );
    pair.harness.set_session_mode("moved", "ask-first");
    pair.selected(HarnessEvent::SessionReady {
        thread_id: target,
        session_id: "moved".into(),
        afresh: false,
        catalog: None,
        current_model: Some("beta".into()),
    });
    assert_eq!(result(&pair.next())["turn"], 2);

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, extra());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    pair.finish_and_settle();
    let mut guess = pair.send("auto");
    guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
    let opaque = pair.response(&guess);
    let call = pair.call(json!({"thread_id":pair.target,"message":"Continue here.","instance":"other","model":"beta"}));
    pair.start_probe(&call);

    pair.start_gated_probe(&gate, InstanceState::NotInstalled);
    assert!(pair.service.thread_action_waiting_for_instances_for_test(TOOL));
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    std::fs::rename(&pair.project, pair.project.with_extension("moved")).unwrap();
    std::fs::create_dir(&pair.project).unwrap();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert_eq!(pair.next(), opaque);
    pair.assert_no_delivery();
}

#[test]
fn queued_drain_and_steer_fallback_wait_during_instance_check_then_deliver() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let queued = result(&pair.response(&pair.send("queue")));
    assert_eq!(queued["delivered"], "queued");
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    pair.finish_and_settle();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        pair.service.on_wake(&mut pair.log);
        if pair.service.poll_timeout_ms() != 0 {
            break;
        }
        assert!(Instant::now() < deadline, "queued drain kept spinning during probe");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        !pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let target = pair.target.clone();
    pair.wait_for(|c| matches!(c, RecordedCall::SendPrompt { thread_id, turn: 2, .. } if thread_id == &target));
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 3);

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert!(pair.begin(&pair.send("auto")).is_none());
    let RecordedCall::Steer { steer, .. } = pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. })) else {
        unreachable!()
    };
    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    pair.harness.push_event(HarnessEvent::SteerAnswered {
        steer,
        taken: Err("busy".into()),
    });
    assert!(pair.service.on_harness_readable(&mut pair.log).replies.is_empty());
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(effects.replies.is_empty(), "unexpected early reply");
        if pair.service.poll_timeout_ms() > 0 {
            break;
        }
        assert!(Instant::now() < deadline, "steer fallback kept spinning during probe");
        std::thread::sleep(Duration::from_millis(1));
    }
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let fallback = result(&pair.next());
    assert_eq!(fallback["delivered"], "queued");
}

#[test]
fn startup_check_wait_cleans_up_on_peer_disconnect_and_settings_reload() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    pair.service.on_peer_gone(TOOL);
    assert!(!pair.service.thread_action_waiting_for_instances_for_test(TOOL));
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    let add = json!({"op":"add-instance","instance":{"id":"extra","name":"Extra","kind":"acp","program":"example"}});
    let added = pair
        .service
        .handle_request(17, true, false, &add, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(added["reply"], "instance", "{added}");
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("permissions changed"));
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn completed_overlapping_probe_invalidates_held_allowance_answer() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    assert!(pair.begin(&pair.send("queue")).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().held_allowances.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "allowance answer was not held");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    pair.fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(pair.target.clone());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(refused["text"].as_str().unwrap().contains("Fulcrum"));
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 2);
    pair.assert_no_delivery();
}

#[test]
fn startup_check_timeout_returns_opaque_refusal_when_folder_replaced_during_wait() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, _gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    let mut guess = pair.send("queue");
    guess["arguments"]["thread_id"] = json!("t-ffffffffffff");
    let opaque = pair.response(&guess);

    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    std::fs::rename(&pair.project, pair.project.with_extension("moved")).unwrap();
    std::fs::create_dir(&pair.project).unwrap();
    assert!(pair.service.expire_thread_action_for_test(TOOL));

    let refused = pair.next();
    assert_eq!(refused, opaque);
    assert!(!refused["text"].as_str().unwrap().contains("checking harness sign-in"));
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn startup_check_readiness_refusal_returns_stale_when_target_changes_during_wait() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({
        "id": "other",
        "kind": "acp",
        "name": "Other",
        "program": "fake-harness",
        "enabled": true,
    })];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, extra);
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();

    pair.finish_and_settle();
    let switch = json!({
        "op": "send",
        "thread": pair.target,
        "text": "Switch harness",
        "instance": "other",
        "mode": "ask-first",
    });
    let sent = pair
        .service
        .handle_request(2, true, false, &switch, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
    assert_eq!(sent["reply"], "sent", "{sent}");
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &pair.target,
        "moved",
        "ask-first",
    );
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &pair.target, 2);
    pair.harness.take_calls();

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    let text = refused["text"].as_str().unwrap();
    assert!(text.contains("permissions changed"), "{text}");
    assert!(!text.contains("not signed in"), "{text}");
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    assert!(!pair.harness.take_calls().into_iter().any(|c| matches!(
        c,
        RecordedCall::Steer { .. } | RecordedCall::SendPrompt { .. } | RecordedCall::CancelSession { .. }
    )));
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM turns", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn readiness_change_during_allowance_check_refuses_send_thread() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) =
        Pair::during_startup_check_with_secret("full-access", InstanceState::SignedIn, "API_KEY", "v1");
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    assert!(pair.begin(&pair.send("queue")).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().held_allowances.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "allowance answer was not held");
        std::thread::sleep(Duration::from_millis(1));
    }

    gate.hold(InstanceState::Locked);
    let _ = pair.service.on_keyring_changed(&mut pair.log);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    let text = refused["text"].as_str().unwrap();
    assert!(text.contains("locked"), "{text}");
    assert!(!text.contains("Fulcrum"), "{text}");
    pair.assert_no_delivery();

    let (mut pair, gate) =
        Pair::during_startup_check_with_secret("full-access", InstanceState::SignedIn, "API_KEY", "v1");
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    assert!(pair.begin(&pair.send("queue")).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().held_allowances.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "allowance answer was not held");
        std::thread::sleep(Duration::from_millis(1));
    }

    let rotate = json!({
        "op": "set-instance-secret",
        "instance": "fake",
        "name": "API_KEY",
        "value": "v2",
    });
    let rotated = pair
        .service
        .handle_request(12, true, false, &rotate, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(rotated["reply"], "instance", "{rotated}");
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    let text = refused["text"].as_str().unwrap();
    assert!(
        text.contains("Fulcrum") || text.contains("permissions changed") || text.contains("not signed in"),
        "unexpected refusal text: {text}"
    );
    pair.assert_no_delivery();
}

#[test]
fn free_models_stale_instance_refuses_send_thread_with_changing_settings() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({
        "id": "other",
        "kind": "opencode",
        "name": "Other",
        "program": "fake-harness",
        "enabled": true,
    })];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, extra);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    pair.finish_and_settle();

    let send = json!({
        "op": "send",
        "text": "Active on other",
        "cwd": pair.project,
        "mode": "ask-first",
        "instance": "other",
    });
    let reply = pair
        .service
        .handle_request(2, true, false, &send, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
    assert_eq!(reply["reply"], "sent", "{reply}");
    let other_thread = reply["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &other_thread,
        "other-session",
        "ask-first",
    );
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &other_thread, 1);
    pair.harness.take_calls();

    let toggle = json!({
        "op": "set-free-models",
        "instance": "other",
        "enabled": true,
    });
    let toggled = pair
        .service
        .handle_request(12, true, false, &toggle, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(toggled["reply"], "free-models", "{toggled}");

    let mut call = pair.send("auto");
    call["arguments"]["instance"] = json!("other");
    let refused = pair.response(&call);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["text"], "The harness settings are changing. Try again shortly.");
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    assert!(!pair.harness.take_calls().into_iter().any(|c| matches!(
        c,
        RecordedCall::Steer { .. } | RecordedCall::SendPrompt { .. } | RecordedCall::CancelSession { .. }
    )));
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn more_than_eight_queued_deliveries_resuming_after_probe_all_deliver() {
    use crowbar_protocol::lever::InstanceState;
    use std::collections::HashSet;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let mut targets = vec![pair.target.clone()];
    for i in 2..=10 {
        let send = json!({
            "op": "send",
            "text": format!("Chapter {i}"),
            "cwd": pair.project,
            "mode": "ask-first",
            "instance": "fake",
        });
        let reply = pair
            .service
            .handle_request(2, true, false, &send, &mut pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
        assert_eq!(reply["reply"], "sent", "{reply}");
        let tid = reply["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(
            &mut pair.service,
            &pair.harness,
            &mut pair.log,
            &tid,
            &format!("chapter-{i}"),
            "ask-first",
        );
        wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &tid, 1);
        targets.push(tid);
    }

    let deadline = Instant::now() + Duration::from_secs(30);
    while pair
        .db
        .query_row(
            "SELECT count(*) FROM threads WHERE project_id IS NOT NULL AND project_state='matched'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        < (targets.len() + 1) as i64
    {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "targets did not match project");
        std::thread::sleep(Duration::from_millis(1));
    }
    pair.harness.take_calls();

    for target in &targets {
        let mut call = pair.send("queue");
        call["arguments"]["thread_id"] = json!(target);
        let queued = result(&pair.response(&call));
        assert_eq!(queued["delivered"], "queued", "{queued}");
    }

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    let idle_fds = pair.service.wait_poll_fds().len();
    for target in &targets {
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, target, 1);
    }
    pair.harness.take_calls();

    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        pair.service.on_wake(&mut pair.log);
        if pair.service.wait_poll_fds().len() <= idle_fds && pair.service.poll_timeout_ms() != 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queued drains did not settle while waiting on probe"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        !pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued WHERE state='dropped'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let mut delivered = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while delivered.len() < targets.len() {
        pair.service.on_wake(&mut pair.log);
        for call in pair.harness.take_calls() {
            if let RecordedCall::SendPrompt { thread_id, turn: 2, .. } = call {
                delivered.insert(thread_id);
            }
        }
        assert!(
            Instant::now() < deadline,
            "delivered {}/{} queued prompts",
            delivered.len(),
            targets.len()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let expected: HashSet<_> = targets.into_iter().collect();
    assert_eq!(delivered, expected);
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued WHERE state='dropped'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn stop_thread_with_held_allowance_and_overlapping_probe_checks_allowances_once() {
    use crowbar_protocol::lever::InstanceState;
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    assert!(pair.begin(&pair.stop()).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().held_allowances.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "allowance answer was not held");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    let stopped = result(&pair.next());
    assert_eq!(stopped["stopped"], true);
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);
}

#[test]
fn overlapping_probes_retire_superseded_allowance_checks_above_sixty_four() {
    use crowbar_protocol::lever::InstanceState;
    use std::collections::HashSet;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let mut targets = vec![pair.target.clone()];
    for i in 2..=8 {
        let send = json!({
            "op": "send",
            "text": format!("Target {i}"),
            "cwd": pair.project,
            "mode": "ask-first",
            "instance": "fake",
        });
        let reply = pair
            .service
            .handle_request(2, true, false, &send, &mut pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
        assert_eq!(reply["reply"], "sent", "{reply}");
        let tid = reply["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(
            &mut pair.service,
            &pair.harness,
            &mut pair.log,
            &tid,
            &format!("target-{i}"),
            "ask-first",
        );
        wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &tid, 1);
        targets.push(tid);
    }

    let deadline = Instant::now() + Duration::from_secs(30);
    while pair
        .db
        .query_row(
            "SELECT count(*) FROM threads WHERE project_id IS NOT NULL AND project_state='matched'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        < (targets.len() + 1) as i64
    {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "targets did not match project");
        std::thread::sleep(Duration::from_millis(1));
    }
    pair.harness.take_calls();

    for target in &targets {
        let mut call = pair.send("queue");
        call["arguments"]["thread_id"] = json!(target);
        let queued = result(&pair.response(&call));
        assert_eq!(queued["delivered"], "queued", "{queued}");
    }

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    for target in &targets {
        pair.harness.push_events([
            HarnessEvent::TextChunk {
                thread_id: target.clone(),
                text: "ok-1".into(),
            },
            HarnessEvent::PromptFinished {
                thread_id: target.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            },
        ]);
    }
    pair.service.on_harness_readable(&mut pair.log);
    pair.harness.take_calls();

    let wait_for_held = |pair: &mut Pair, expected_held: usize| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while pair.fulcrum.state.lock().unwrap().held_allowances.len() < expected_held {
            pair.service.on_wake(&mut pair.log);
            if Instant::now() >= deadline {
                let (held, checks) = {
                    let g = pair.fulcrum.state.lock().unwrap();
                    (g.held_allowances.len(), g.allowance_checks.len())
                };
                let dropped: i64 = pair
                    .db
                    .query_row("SELECT count(*) FROM queued WHERE state='dropped'", [], |r| r.get(0))
                    .unwrap();
                let queued: i64 = pair
                    .db
                    .query_row("SELECT count(*) FROM queued WHERE state='queued'", [], |r| r.get(0))
                    .unwrap();
                panic!(
                    "only {held}/{expected_held} allowance checks held (total checks={checks}, dropped={dropped}, queued={queued})"
                );
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    wait_for_held(&mut pair, targets.len());
    for round in 2..=8 {
        pair.start_gated_probe(&gate, InstanceState::SignedIn);
        gate.release();
        catalog::settle_instances(&mut pair.service, &mut pair.log);
        wait_for_held(&mut pair, targets.len() * round);
    }
    assert!(
        pair.fulcrum.state.lock().unwrap().held_allowances.len() >= 64,
        "expected 64 held allowance checks before final probe"
    );
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued WHERE state='dropped'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let mut delivered = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while delivered.len() < targets.len() {
        pair.service.on_wake(&mut pair.log);
        for call in pair.harness.take_calls() {
            if let RecordedCall::SendPrompt { thread_id, turn: 2, .. } = call {
                delivered.insert(thread_id);
            }
        }
        assert!(
            Instant::now() < deadline,
            "delivered {}/{} queued prompts",
            delivered.len(),
            targets.len()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        pair.fulcrum.state.lock().unwrap().allowance_checks.len() >= 72,
        "expected >64 allowance checks issued across overlapping probes"
    );
    let expected: HashSet<_> = targets.into_iter().collect();
    assert_eq!(delivered, expected);
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued WHERE state='dropped'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn overlapping_probes_retire_superseded_action_allowance_checks_above_sixty_four() {
    use crowbar_protocol::lever::InstanceState;
    use std::collections::HashMap;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let mut targets = vec![pair.target.clone()];
    for i in 2..=8 {
        let send = json!({
            "op": "send",
            "text": format!("Action target {i}"),
            "cwd": pair.project,
            "mode": "ask-first",
            "instance": "fake",
        });
        let reply = pair
            .service
            .handle_request(2, true, false, &send, &mut pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
        assert_eq!(reply["reply"], "sent", "{reply}");
        let tid = reply["thread"].as_str().unwrap().to_owned();
        drive_init_and_session(
            &mut pair.service,
            &pair.harness,
            &mut pair.log,
            &tid,
            &format!("action-target-{i}"),
            "ask-first",
        );
        wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &tid, 1);
        targets.push(tid);
    }

    let deadline = Instant::now() + Duration::from_secs(30);
    while pair
        .db
        .query_row(
            "SELECT count(*) FROM threads WHERE project_id IS NOT NULL AND project_state='matched'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        < (targets.len() + 1) as i64
    {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "action targets did not match project");
        std::thread::sleep(Duration::from_millis(1));
    }
    pair.harness.take_calls();

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    let peers: Vec<u64> = (100..108).collect();
    for (idx, (&peer, target)) in peers.iter().zip(&targets).enumerate() {
        let mut call = pair.send("queue");
        call["arguments"]["thread_id"] = json!(target);
        call["arguments"]["message"] = json!(format!("Batch message {idx}"));
        let outcome = pair
            .service
            .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(
            outcome.reply.is_none(),
            "unexpected immediate reply: {:?}",
            outcome.reply
        );
    }

    let wait_for_held = |pair: &mut Pair, expected_held: usize| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while pair.fulcrum.state.lock().unwrap().held_allowances.len() < expected_held {
            let effects = pair.service.on_wake(&mut pair.log);
            assert!(
                effects.replies.is_empty(),
                "unexpected premature action reply: {:?}",
                effects.replies.iter().map(|r| &r.message).collect::<Vec<_>>()
            );
            if Instant::now() >= deadline {
                let (held, checks) = {
                    let g = pair.fulcrum.state.lock().unwrap();
                    (g.held_allowances.len(), g.allowance_checks.len())
                };
                panic!("only {held}/{expected_held} action allowance checks held (total checks={checks})");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    wait_for_held(&mut pair, peers.len());
    for round in 2..=8 {
        pair.start_gated_probe(&gate, InstanceState::SignedIn);
        gate.release();
        catalog::settle_instances(&mut pair.service, &mut pair.log);
        wait_for_held(&mut pair, peers.len() * round);
    }
    assert!(
        pair.fulcrum.state.lock().unwrap().held_allowances.len() >= 64,
        "expected 64 held action allowance checks before final probe"
    );

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    pair.start_gated_probe(&gate, InstanceState::SignedIn);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let mut replies = HashMap::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while replies.len() < peers.len() {
        for reply in pair.service.on_wake(&mut pair.log).replies {
            if peers.contains(&reply.peer_id) {
                replies.insert(reply.peer_id, reply.message);
            }
        }
        assert!(
            Instant::now() < deadline,
            "received {}/{} action replies",
            replies.len(),
            peers.len()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        pair.fulcrum.state.lock().unwrap().allowance_checks.len() >= 72,
        "expected >64 action allowance checks issued across overlapping probes"
    );
    for peer in peers {
        let reply = &replies[&peer];
        assert_eq!(reply["ok"], true, "peer {peer}: {reply}");
        assert_eq!(result(reply)["delivered"], "queued", "peer {peer}: {reply}");
    }
}

#[test]
fn expiring_check_reports_settled_probe_state_instead_of_still_checking() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    assert!(pair.service.expire_thread_action_for_test(TOOL));
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    let text = refused["text"].as_str().unwrap();
    assert!(text.contains("not signed in"), "{text}");
    assert!(!text.contains("still checking"), "{text}");
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();
    assert!(pair.service.expire_thread_action_for_test(TOOL));
    assert!(pair.service.on_wake(&mut pair.log).replies.is_empty());

    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["text"],
        "Lever did not finish checking harness sign-in in time. Try again."
    );
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn readiness_drop_without_probe_gen_change_during_allowance_check_refuses_send_thread() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check(
        "full-access",
        InstanceState::NotSignedIn,
        vec![json!({
            "id": "other",
            "kind": "opencode",
            "name": "Other",
            "program": "fake-harness",
            "enabled": true,
            "models": {
                "added": [{"id": "custom", "name": "Custom"}]
            }
        })],
    );
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let send = json!({
        "op": "send",
        "text": "Active on other",
        "cwd": pair.project,
        "mode": "ask-first",
        "instance": "other",
    });
    let reply = pair
        .service
        .handle_request(2, true, false, &send, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, 2));
    assert_eq!(reply["reply"], "sent", "{reply}");
    let other_thread = reply["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &other_thread,
        "other-session",
        "ask-first",
    );
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &other_thread, 1);

    let deadline = Instant::now() + Duration::from_secs(5);
    while pair
        .db
        .query_row(
            "SELECT count(*) FROM threads WHERE project_id IS NOT NULL AND project_state='matched'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        < 3
    {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "other thread did not match project");
        std::thread::sleep(Duration::from_millis(1));
    }
    pair.harness.take_calls();

    let probe_models = |pair: &mut Pair, catalog: ModelCatalog| {
        let req = json!({"op": "models", "instance": "other", "refresh": true});
        let _ = pair.service.handle_request(14, true, false, &req, &mut pair.log);
        let calls = pair.harness.take_calls();
        if calls.iter().any(|c| matches!(c, RecordedCall::Spawn { .. })) {
            pair.harness.push_event(HarnessEvent::Initialized);
            pair.service.on_harness_readable(&mut pair.log);
        }
        let cwd = if let Some(RecordedCall::ProbeModels { cwd, .. }) = calls
            .into_iter()
            .find(|c| matches!(c, RecordedCall::ProbeModels { .. }))
        {
            cwd
        } else {
            let RecordedCall::ProbeModels { cwd, .. } =
                pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { .. }))
            else {
                unreachable!()
            };
            cwd
        };
        pair.harness.push_event(HarnessEvent::ModelsProbed {
            cwd,
            result: Ok(catalog),
        });
        pair.service.on_harness_readable(&mut pair.log);
    };

    probe_models(&mut pair, one_model_catalog("alpha"));

    pair.fulcrum.state.lock().unwrap().hold_allowances = true;
    let mut call = pair.send("queue");
    call["arguments"]["thread_id"] = json!(other_thread);
    assert!(pair.begin(&call).is_none());
    let deadline = Instant::now() + Duration::from_secs(2);
    while pair.fulcrum.state.lock().unwrap().held_allowances.is_empty() {
        pair.service.on_wake(&mut pair.log);
        assert!(Instant::now() < deadline, "allowance answer was not held");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);

    probe_models(
        &mut pair,
        ModelCatalog {
            supported: true,
            models: Vec::new(),
            default_model: None,
            modes: Vec::new(),
            forbidden: Vec::new(),
            access_source: None,
            requires_mode: false,
            efforts: Default::default(),
            switches: Default::default(),
        },
    );

    pair.fulcrum.state.lock().unwrap().hold_allowances = false;
    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["text"],
        "This harness is not signed in. Sign in through Lever Settings and try again."
    );
    assert_eq!(pair.fulcrum.state.lock().unwrap().allowance_checks.len(), 1);
    assert_eq!(
        pair.db
            .query_row("SELECT count(*) FROM queued", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn sixteen_concurrent_expiring_actions_retry_busy_verification_and_report_checking_instances() {
    use crowbar_protocol::lever::InstanceState;
    use std::collections::HashMap;

    let (mut pair, _gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, Vec::new());
    let peers: Vec<u64> = (100..116).collect();
    for (idx, &peer) in peers.iter().enumerate() {
        let mut call = pair.send("queue");
        call["arguments"]["message"] = json!(format!("Expiring batch {idx}"));
        let outcome = pair
            .service
            .handle_request_from(peer, false, true, Some(pair.peer), &call, &mut pair.log);
        assert!(
            outcome.reply.is_none(),
            "unexpected immediate reply: {:?}",
            outcome.reply
        );
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    while !peers
        .iter()
        .all(|&peer| pair.service.thread_action_waiting_for_instances_for_test(peer))
    {
        let effects = pair.service.on_wake(&mut pair.log);
        assert!(
            effects.replies.is_empty(),
            "unexpected early reply: {:?}",
            effects.replies.iter().map(|r| &r.message).collect::<Vec<_>>()
        );
        assert!(Instant::now() < deadline, "not all 16 actions entered startup wait");
        std::thread::yield_now();
    }

    for &peer in &peers {
        assert!(pair.service.expire_thread_action_for_test(peer));
    }

    let mut replies = HashMap::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while replies.len() < peers.len() {
        for reply in pair.service.on_wake(&mut pair.log).replies {
            if peers.contains(&reply.peer_id) {
                replies.insert(reply.peer_id, reply.message);
            }
        }
        assert!(
            Instant::now() < deadline,
            "received {}/{} expiring replies",
            replies.len(),
            peers.len()
        );
        std::thread::yield_now();
    }

    for &peer in &peers {
        let reply = &replies[&peer];
        assert_eq!(reply["ok"], false, "peer {peer}: {reply}");
        assert_eq!(
            reply["text"], "Lever is still checking harness sign-in. Try again shortly.",
            "peer {peer}: {reply}"
        );
    }
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn probe_completing_before_timeout_processing_reports_settled_readiness_and_preserves_opacity() {
    use crowbar_protocol::lever::InstanceState;

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();

    assert!(pair.service.expire_thread_action_for_test(TOOL));
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["text"],
        "This harness is not signed in. Sign in through Lever Settings and try again."
    );
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();

    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::NotSignedIn, Vec::new());
    assert!(pair.begin(&pair.send("queue")).is_none());
    pair.wait_until_checking_instances();

    let moved = pair._dir.0.join("project-replaced");
    std::fs::rename(&pair.project, &moved).unwrap();
    std::fs::create_dir(&pair.project).unwrap();
    assert!(pair.service.expire_thread_action_for_test(TOOL));
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);

    let refused = pair.next();
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(
        refused["text"],
        "Choose another independent thread in this project. Check the project and folder in the drawer."
    );
    assert!(pair.fulcrum.state.lock().unwrap().allowance_checks.is_empty());
    pair.assert_no_delivery();
}

#[test]
fn removing_a_project_keeps_existing_thread_authority() {
    let mut pair = Pair::new("full-access");
    let id: String = pair
        .db
        .query_row("SELECT project_id FROM threads WHERE id=?1", [&pair.caller], |row| {
            row.get(0)
        })
        .unwrap();
    let remove = json!({"op":"remove-project","project":id});
    let reply = pair
        .service
        .handle_request(1, true, false, &remove, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "ok");
    assert_eq!(result(&pair.response(&pair.send("queue")))["delivered"], "queued");
    assert_eq!(result(&pair.response(&pair.stop()))["stopped"], true);
}

#[test]
fn removal_preserves_a_verified_owners_project_actions_and_pending_approval() {
    let mut pair = Pair::new("ask-first");
    let id: String = pair
        .db
        .query_row("SELECT project_id FROM threads WHERE id=?1", [&pair.caller], |row| {
            row.get(0)
        })
        .unwrap();
    let mut change = pair.call(json!({"project":id,"pinned":true}));
    change["tool"] = json!("update_project");
    let card = pair.request(&change);
    let remove = json!({"op":"remove-project","project":id});
    assert_eq!(
        pair.service
            .handle_request(1, true, false, &remove, &mut pair.log)
            .reply
            .unwrap()["reply"],
        "ok"
    );
    assert_eq!(pair.answer(&card, "once")["reply"], "ok");
    assert_eq!(result(&pair.next())["project"], id);
    let mut list = pair.call(json!({}));
    list["tool"] = json!("list_projects");
    let page = result(&pair.response(&list));
    assert_eq!(page["projects"][0]["id"], id);
    assert_eq!(page["projects"][0]["pinned"], true);
    let listed = pair
        .service
        .handle_request(1, true, false, &json!({"op":"projects"}), &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(listed["projects"], json!([]));
    assert_eq!(listed["hidden"][0]["id"], id);
}

#[test]
fn a_send_behind_messages_that_wait_for_the_person_says_so() {
    let mut pair = Pair::new("full-access");
    pair.harness.set_decline_steer(true);
    let first = pair.send("queue");
    assert_eq!(result(&pair.response(&first))["delivered"], "queued");
    pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: pair.target.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed(crowbar_lever::harness::Failure::new(
            "ECONNREFUSED",
            Some(crowbar_protocol::lever::FailureCause::Unreachable),
        )),
    });
    pair.service.on_harness_readable(&mut pair.log);
    for delivery in ["auto", "queue"] {
        let again = pair.send(delivery);
        let refused = pair.response(&again).to_string();
        assert!(
            refused.contains("This thread waits for the person."),
            "{delivery}: {refused}"
        );
    }
}

#[test]
fn the_person_can_follow_and_reply_to_a_thread_while_fulcrum_is_locked() {
    let mut pair = Pair::new("full-access");
    pair.fulcrum.set_locked(true);
    let clipboard = json!({"op":"mcp-call","auth":pair.auth,"session":pair.token,"meta_session":"main",
        "tool":"read_clipboard","arguments":{}});
    let refused = pair.response(&clipboard);
    assert!(
        refused["text"].as_str().is_some_and(|text| text.contains("locked")),
        "{refused}"
    );
    let mut person = |request| {
        pair.service
            .handle_request(15, true, false, &request, &mut pair.log)
            .reply
            .unwrap()
    };
    let list = person(json!({"op":"list","watch":true,"archived":true}));
    assert!(
        list["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["thread"] == pair.target && t["working"] == true)
    );
    assert_eq!(person(json!({"op":"remote-status"}))["reply"], "remote-status");
    let reply = person(json!({"op":"send","thread":pair.target,"text":"Check the last paragraph."}));
    assert_eq!(reply["reply"], "queued", "{reply}");
    let history = person(json!({"op":"resume","thread":pair.target}));
    assert_eq!(history["turns"][0]["queued"][0]["text"], "Check the last paragraph.");
}

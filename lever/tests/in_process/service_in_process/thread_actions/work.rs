mod notes;

use super::*;

mod above;
mod after_start;
mod asking;
mod authors;
mod branches;
mod copies;
mod experiments;
mod groups;
mod held;
mod in_copies;
mod integration;
mod messages;
mod on_the_phone;
mod order;
mod orders;
mod overlaps;
mod places;
mod removal;
mod roles;
mod starts;
mod undo;
mod versions;

const PERSON: u64 = 5;
const MODEL: &str = "example";

struct Working {
    pair: Pair,
    parent: String,
    child: String,
}

fn replacing(work: &Working, group: usize, position: usize, mut assignment: Value) -> Value {
    let task: String = work
        .pair
        .db
        .query_row(
            "SELECT id FROM tasks WHERE position=?1 AND group_id=(
                SELECT id FROM task_groups WHERE parent_thread=?2 ORDER BY seq LIMIT 1 OFFSET ?3)",
            (position as i64, &work.parent, group as i64),
            |row| row.get(0),
        )
        .unwrap();
    assignment["replaces_task"] = json!(task);
    assignment
}

struct Keyed(std::sync::Arc<crowbar_lever::keyring::MemoryKeyring>);

impl crowbar_lever::probe::InstanceProber for Keyed {
    fn probe(&self, instance: &crowbar_protocol::lever::HarnessInstanceConfig) -> crowbar_lever::probe::ProbeResult {
        use crowbar_lever::keyring::{Keyring, KeyringStatus};
        use crowbar_protocol::lever::InstanceState;
        let mut probe = catalog::Version("9.0.0").probe(instance);
        if instance.name == "Signed out" {
            probe.state = InstanceState::NotSignedIn;
        }
        if !instance.sensitive_env.is_empty() {
            match self.0.status(&instance.id, &instance.sensitive_env) {
                KeyringStatus::Unlocked { set } => probe.sensitive_env_set = set,
                KeyringStatus::Locked(_) => {
                    probe.keyring_locked = true;
                    probe.state = InstanceState::Locked;
                }
            }
        }
        probe
    }
}

fn person(pair: &mut Pair, request: &Value) -> Value {
    pair.service
        .handle_request(PERSON, false, false, request, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, PERSON))
}

fn offer_models(pair: &mut Pair, instance: &str) {
    let read = json!({"op":"models","instance":instance,"cwd":pair.project});
    pair.service.handle_request(3, true, false, &read, &mut pair.log);
    pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { .. }));
    let offered = pair.catalog_for(3, MODEL, &["ask-first", "full-access", "plan"]);
    assert_eq!(offered["reply"], "models", "{offered}");
}

fn parent(mode: &str) -> Pair {
    let mut pair = Pair::new(mode);
    offer_models(&mut pair, "fake");
    pair.harness.take_calls();
    pair
}

fn offer_high(pair: &Pair, session: &str) {
    pair.harness.set_session_effort(
        session,
        EffortSelector {
            current: "high".into(),
            options: vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }],
        },
    );
}

fn tool(pair: &Pair, session: &str, name: &str, arguments: Value) -> Value {
    json!({"op":"mcp-call","auth":pair.auth,"session":pair.token,"meta_session":session,"tool":name,"arguments":arguments})
}

fn give(pair: &Pair, key: &str, reuse: Option<&str>) -> Value {
    let mut assignment =
        json!({"instance":"fake","model":MODEL,"effort":"high","brief":"Fix the count in chapter two."});
    if let Some(child) = reuse {
        assignment["continue_child"] = json!(child);
    }
    tool(pair, "main", "delegate", json!({"key":key,"assignments":[assignment]}))
}

/// The card a call raises before anything else happens.
fn asked(pair: &mut Pair, call: &Value) -> Value {
    let outcome = pair
        .service
        .handle_request_from(TOOL, false, true, Some(pair.peer), call, &mut pair.log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    outcome
        .broadcasts
        .into_iter()
        .find(|event| event.message["event"] == "request")
        .expect("a request")
        .message
}

fn accepted(reply: &Value) -> String {
    assert_eq!(reply["ok"], true, "{reply}");
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["reply"], "delegated", "{receipt}");
    receipt["tasks"][0]["child"].as_str().unwrap().to_owned()
}

fn refused(reply: &Value, reason: &str) {
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["text"].as_str().unwrap().contains(reason), "{reply}");
}

impl Working {
    fn new(mode: &str) -> Self {
        Self::from_pair(parent(mode), mode)
    }

    fn from_pair(mut pair: Pair, mode: &str) -> Self {
        let call = give(&pair, "one", None);
        let reply = if mode == "full-access" {
            pair.response(&call)
        } else {
            let card = asked(&mut pair, &call);
            assert_eq!(pair.answer(&card, "once")["reply"], "ok");
            pair.next()
        };
        let child = accepted(&reply);
        let parent = pair.caller.clone();
        let mut working = Self { pair, parent, child };
        working.open(1, mode);
        working
    }

    /// Opens the child's session in `mode` and gives the prompt it was sent,
    /// or none when the turn ended first.
    fn open(&mut self, turn: u64, mode: &str) -> Option<String> {
        let child = self.child.clone();
        let pair = &mut self.pair;
        offer_high(pair, "child");
        drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, &child, "child", mode);
        self.prompt(turn)
    }

    fn prompt(&mut self, turn: u64) -> Option<String> {
        let child = self.child.clone();
        self.prompt_in(&child, turn)
    }

    fn prompt_in(&mut self, thread: &str, turn: u64) -> Option<String> {
        let deadline = Instant::now() + LIMIT;
        let mut answered = 0;
        loop {
            let calls = self.pair.harness.calls();
            for call in &calls[answered..] {
                let event = match call {
                    RecordedCall::SendPrompt {
                        thread_id,
                        turn: t,
                        text,
                        context,
                        ..
                    } if thread_id == thread && *t == turn => {
                        return Some(format!("{text}\n{}", context.as_deref().unwrap_or_default()));
                    }
                    RecordedCall::SetSessionMode {
                        thread_id,
                        turn: Some(t),
                        ..
                    } if thread_id == thread => HarnessEvent::ModeSet {
                        thread_id: thread.to_owned(),
                        turn: Some(*t),
                    },
                    RecordedCall::SetSessionModel {
                        thread_id,
                        turn: Some(t),
                        model,
                        ..
                    } if thread_id == thread => HarnessEvent::ModelSet {
                        thread_id: thread.to_owned(),
                        turn: Some(*t),
                        model: model.clone(),
                        catalog: None,
                    },
                    RecordedCall::SetSessionEffort { thread_id, turn: t, .. } if thread_id == thread => {
                        HarnessEvent::EffortSet {
                            thread_id: thread.to_owned(),
                            turn: *t,
                        }
                    }
                    _ => continue,
                };
                self.pair.harness.push_event(event);
            }
            answered = calls.len();
            self.pair.service.on_harness_readable(&mut self.pair.log);
            self.pair.service.on_wake(&mut self.pair.log);
            let ended: bool = self
                .pair
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND state<>'working')",
                    (thread, turn as i64),
                    |row| row.get(0),
                )
                .unwrap();
            if ended {
                return None;
            }
            assert!(
                Instant::now() < deadline,
                "no prompt for {thread}: {:?}",
                self.pair.harness.calls()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn act_as_child(&mut self) {
        let child = self.child.clone();
        let pair = &mut self.pair;
        (pair.auth, pair.token) = mcp_credentials(&pair.harness, &child);
        pair.caller.clone_from(&child);
        pair.peer = thread_process(&mut pair.service, &mut pair.log, &pair._dir, &child);
        pair.harness.set_process(&child, pair.peer);
    }

    fn end(&mut self, thread: &str, turn: u64) {
        let pair = &mut self.pair;
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, thread, turn);
        self.settle(thread);
    }

    fn settle(&mut self, thread: &str) {
        let deadline = Instant::now() + LIMIT;
        while self.state(thread) == "working" || thread == self.child && self.task() == "working" {
            assert!(Instant::now() < deadline, "{thread} did not end");
            self.pair.service.on_wake(&mut self.pair.log);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn stopped(&mut self, turn: u64) {
        self.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: self.child.clone(),
            turn,
            outcome: TurnOutcome::Stopped,
        });
        self.pair.service.on_harness_readable(&mut self.pair.log);
        let child = self.child.clone();
        self.settle(&child);
    }

    fn reports(&mut self, thread: &str, session: &str, mode: &str) {
        self.pair.harness.set_session_mode(session, mode);
        self.pair.harness.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.to_owned(),
            catalog: None,
            current_model: None,
            current_mode: Some(mode.into()),
            effort_changed: false,
        });
        self.pair.service.on_harness_readable(&mut self.pair.log);
    }

    fn restart(self) -> Self {
        self.restart_as(|store, harness, fulcrum, dir, _| {
            Service::new(
                store,
                Some(HarnessConfig {
                    kind: HarnessKind::OpenCode,
                    ..fake_config()
                }),
                Box::new(harness.factory()),
                None,
                Some(fulcrum.sock.clone()),
                dir.0.join("restarted.sock"),
                DEFAULT_IDLE_TIMEOUT,
                DEFAULT_STOP_TIMEOUT,
                DEFAULT_WAKE_QUIET,
                DEFAULT_DISCOVERY_DEBOUNCE,
            )
        })
    }

    fn restart_as(
        self,
        make_service: impl FnOnce(Store, &FakeHarnessHandle, &FakeShareFulcrum, &TempDir, &mut Log) -> Service,
    ) -> Self {
        let Self {
            mut pair,
            parent,
            child,
        } = self;
        let path = pair.db.path().unwrap().to_owned();
        pair.service
            .shutdown(&mut Log::open(pair._dir.0.join("before.log")).unwrap())
            .unwrap();
        pair.harness = FakeHarnessHandle::new(full_capabilities());
        let store = Store::open(std::path::Path::new(&path), unix_now()).unwrap();
        pair.service = make_service(store, &pair.harness, &pair.fulcrum, &pair._dir, &mut pair.log);
        Self { pair, parent, child }
    }

    /// Asks for a mode as the drawer does, and answers the harness.
    fn choose_mode(&mut self, thread: &str, mode: &str) -> Value {
        let request = json!({"op":"set-mode","thread":thread,"mode":mode});
        let mut reply = self
            .pair
            .service
            .handle_request(PERSON, false, false, &request, &mut self.pair.log)
            .reply;
        let deadline = Instant::now() + LIMIT;
        let mut answered = false;
        while reply.is_none() {
            assert!(Instant::now() < deadline, "no reply to {request}");
            if !answered
                && self.pair.harness.calls().iter().any(
                    |c| matches!(c, RecordedCall::SetSessionMode { thread_id, turn: None, .. } if thread_id == thread),
                )
            {
                answered = true;
                self.pair.harness.push_event(HarnessEvent::ModeSet {
                    thread_id: thread.to_owned(),
                    turn: None,
                });
            }
            let read = self.pair.service.on_harness_readable(&mut self.pair.log).replies;
            let woken = self.pair.service.on_wake(&mut self.pair.log).replies;
            reply = read
                .into_iter()
                .chain(woken)
                .find(|r| r.peer_id == PERSON)
                .map(|r| r.message);
        }
        reply.unwrap()
    }

    fn promote(&mut self) -> Value {
        let task = self.text(
            "SELECT id FROM tasks WHERE child_thread=?1 ORDER BY child_turn DESC LIMIT 1",
            &self.child,
        );
        let request = json!({"op":"promote","thread":self.child,"task":task});
        person(&mut self.pair, &request)
    }

    fn text(&self, sql: &str, id: &str) -> String {
        self.pair
            .db
            .query_row(sql, [id], |row| row.get::<_, Option<String>>(0))
            .unwrap()
            .unwrap_or_default()
    }

    fn state(&self, thread: &str) -> String {
        self.text(
            "SELECT state FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
            thread,
        )
    }

    fn comparing(&self, thread: &str, turn: u64) -> bool {
        self.pair
            .service
            .comparisons_for_test()
            .contains(&(thread.to_owned(), turn))
    }

    fn mode(&self) -> String {
        self.text("SELECT mode FROM threads WHERE id=?1", &self.child)
    }

    fn task(&self) -> String {
        self.text(
            "SELECT state FROM tasks WHERE child_thread=?1 ORDER BY child_turn DESC LIMIT 1",
            &self.child,
        )
    }

    fn result(&mut self) -> Value {
        let task = self.text("SELECT id FROM tasks WHERE child_thread=?1", &self.child);
        let call = tool(&self.pair, "main", "task_result", json!({"task":task}));
        let reply = self.pair.response(&call);
        assert_eq!(reply["ok"], true, "{reply}");
        serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
    }

    fn cancelled(&self) -> bool {
        self.pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "child"))
    }
}

#[test]
fn usage_limit_a_retry_after_stop_gets_new_delegates_reports_and_leaves_old_groups_stopped() {
    use crate::service_in_process::retry::{account_limit, at_reset, make_retry_due};
    let mut work = Working::new("full-access");
    let (thread, old) = (work.parent.clone(), work.child.clone());
    work.end(&old, 1);
    let at = unix_now() + 3600;
    work.pair.selected(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed(account_limit(Some(at))),
    });
    work.settle(&thread);
    assert_eq!(work.state(&thread), "failed");
    work.pair.harness.mark_exited(&thread);
    work.pair.service.on_wake(&mut work.pair.log);
    work.pair.harness.take_calls();
    let stopped = person(&mut work.pair, &json!({"op":"stop","thread":thread}));
    assert_eq!(stopped["reply"], "ok", "{stopped}");
    let group = "SELECT delivery FROM task_groups WHERE parent_thread=?1 AND parent_turn=1";
    assert_eq!(work.text(group, &thread), "suppressed");
    let mut choose = at_reset(&thread, 1, at);
    choose["retry"]["repeat"] = json!(true);
    let scheduled = person(&mut work.pair, &choose);
    assert_eq!(scheduled["reply"], "ok", "{scheduled}");
    make_retry_due(&work.pair.db);
    let pair = &mut work.pair;
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        &thread,
        "main",
        "full-access",
    );
    pair.harness.set_process(&thread, pair.peer);
    (pair.auth, pair.token) = mcp_credentials(&pair.harness, &thread);
    assert!(work.prompt_in(&thread, 2).unwrap().contains("Index"));
    let pair = &mut work.pair;
    pair.harness.take_calls();
    let refresh = json!({"op":"models","instance":"fake","cwd":pair.project,"refresh":true});
    pair.service.handle_request(3, true, false, &refresh, &mut pair.log);
    asking::answer_models_asked(pair, MODEL);
    let targets = person(pair, &json!({"op":"delegate-targets","thread":thread}));
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    let call = give(&work.pair, "two", None);
    let child = accepted(&work.pair.response(&call));
    assert_ne!(child, old);
    assert_eq!(
        work.text(
            "SELECT delivery FROM task_groups WHERE parent_thread=?1 AND parent_turn=2",
            &thread
        ),
        "collecting"
    );
    work.child = child.clone();
    offer_high(&work.pair, "second-child");
    drive_init_and_session(
        &mut work.pair.service,
        &work.pair.harness,
        &mut work.pair.log,
        &child,
        "second-child",
        "full-access",
    );
    assert!(work.prompt(1).is_some());
    work.end(&thread, 2);
    work.pair.harness.push_event(HarnessEvent::TextChunk {
        thread_id: child.clone(),
        text: "Found the new index.".into(),
    });
    work.end(&child, 1);
    let report = work.prompt_in(&thread, 3).unwrap();
    assert!(
        report.contains("Results for turn 2.") && report.contains("Found the new index."),
        "{report}"
    );
    assert_eq!(work.text(group, &thread), "suppressed");
    assert_eq!(
        work.text(
            "SELECT delivery FROM task_groups WHERE parent_thread=?1 AND parent_turn=2",
            &thread
        ),
        "delivered"
    );
}

#[test]
fn delegate_targets_distinguishes_the_first_sign_in_check_from_a_signed_out_harness() {
    use crowbar_protocol::lever::InstanceState;
    for (answer, expected) in [
        (InstanceState::SignedIn, "signed-in"),
        (InstanceState::NotSignedIn, "not-signed-in"),
        (InstanceState::SignInUnknown, "sign-in-unknown"),
    ] {
        let extra = vec![json!({"id":"slow","name":"Slow","kind":"codex","program":"example"})];
        let (mut pair, gate) = Pair::during_startup_check("full-access", answer, extra);
        let status = |pair: &mut Pair| person(pair, &json!({"op":"status"}))["harnesses"][1]["state"].clone();
        let targets = |pair: &mut Pair, args| result(&pair.response(&tool(pair, "main", "delegate_targets", args)));
        assert_eq!(status(&mut pair), "checking-sign-in");
        let only = targets(&mut pair, json!({"instance":"slow"}));
        assert_eq!(only["targets"], json!([]), "{only}");
        assert!(only["message"].as_str().unwrap().contains("checking sign-in"), "{only}");
        assert!(only["message"].as_str().unwrap().contains("again"), "{only}");
        offer_models(&mut pair, "fake");
        let all = targets(&mut pair, json!({}));
        assert_eq!(all["targets"][0]["status"], "available", "{all}");
        let slow = &all["targets"][1];
        assert_eq!(slow["status"], "checking-sign-in", "{all}");
        assert!(slow["detail"].as_str().unwrap().contains("again"), "{all}");
        assert!(slow.get("access").is_none(), "{all}");
        gate.release();
        catalog::settle_instances(&mut pair.service, &mut pair.log);
        assert_eq!(status(&mut pair), expected);
        let settled = targets(&mut pair, json!({}));
        let target = &settled["targets"][1];
        let expected_target = if answer == InstanceState::SignedIn {
            "catalog-unknown"
        } else {
            expected
        };
        assert_eq!(target["status"], expected_target, "{settled}");
        if answer == InstanceState::SignInUnknown {
            let only = targets(&mut pair, json!({"instance":"slow"}));
            assert_eq!(only["targets"], json!([]), "{only}");
            assert_eq!(only["message"], target["detail"]);
            assert!(only["message"].as_str().unwrap().contains("Check harnesses"), "{only}");
            assert!(target.get("access").is_none(), "{settled}");
            assert_eq!(settled["targets"][0]["status"], "available");
        }
        pair.start_gated_probe(&gate, answer);
        assert_eq!(status(&mut pair), expected);
    }
}

#[test]
fn a_live_session_confirming_sign_in_after_a_timeout_restarts_a_waiting_queue() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({"id":"work","name":"Work","kind":"claude-code","program":"example"})];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignInUnknown, extra);
    let start = json!({"op":"send","instance":"work","text":"Read the index","mode":"ask-first","cwd":pair.project});
    let first = person(&mut pair, &start);
    let thread = first["thread"].as_str().unwrap();
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        thread,
        "first",
        "ask-first",
    );
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, thread, 1);
    pair.harness.set_decline_steer(true);
    let follow = json!({"op":"send","thread":thread,"text":"Now read the chapter."});
    assert_eq!(person(&mut pair, &follow)["reply"], "queued");
    let late = person(&mut pair, &start);
    let other = late["thread"].as_str().unwrap();
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let status = |pair: &mut Pair| person(pair, &json!({"op":"status"}))["harnesses"][1]["state"].clone();
    assert_eq!(status(&mut pair), "sign-in-unknown");
    finish_turn(&mut pair.service, &pair.harness, &mut pair.log, thread, 1);
    pair.service.on_wake(&mut pair.log);
    assert_eq!(pair.count("queued WHERE state='queued'"), 1);
    pair.harness.confirm_account("person@example.org");
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        other,
        "second",
        "ask-first",
    );
    assert_eq!(status(&mut pair), "signed-in");
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, thread, 2);
    assert_eq!(pair.count("queued WHERE state='queued'"), 0);
}

fn codex_offer_before_timeout() -> Pair {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({"id":"work","name":"Work","kind":"codex","program":"example"})];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignInUnknown, extra);
    let models = json!({"op":"models","instance":"work","cwd":pair.project});
    assert!(
        pair.service
            .handle_request(PERSON, false, false, &models, &mut pair.log)
            .reply
            .is_none()
    );
    pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
    pair.selected(HarnessEvent::Initialized);
    pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { .. }));
    let offered = pair.catalog_for(PERSON, MODEL, &["read-only"]);
    assert_eq!(offered["reply"], "models");
    assert_eq!(offered["steering"], true);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let status = person(&mut pair, &json!({"op":"status"}));
    assert_eq!(status["harnesses"][1]["state"], "sign-in-unknown");
    pair.harness.take_calls();
    pair
}

#[test]
fn an_unanswered_sign_in_check_keeps_the_saved_steering_offer_without_probing() {
    let mut pair = codex_offer_before_timeout();
    let mut models = json!({"op":"models","instance":"work","cwd":pair.project});
    let cached = person(&mut pair, &models);
    assert_eq!(cached["reply"], "models", "{}", cached["code"]);
    assert_eq!(cached["steering"], true);
    assert_eq!(cached["models"][0]["id"], MODEL);
    models["refresh"] = json!(true);
    assert_eq!(person(&mut pair, &models)["code"], "refused");
    let miss = json!({"op":"models","instance":"work"});
    assert_eq!(person(&mut pair, &miss)["code"], "refused");
    assert!(pair.harness.take_calls().is_empty());
}

#[test]
fn an_unanswered_sign_in_check_allows_remembering_only_an_offered_mode() {
    let mut pair = codex_offer_before_timeout();
    let mut request =
        json!({"op":"remember-mode","instance":"work","cwd":pair.project,"model":MODEL,"mode":"read-only"});
    let answer = person(&mut pair, &request);
    assert_eq!(answer["reply"], "ok", "{}", answer["code"]);
    request["mode"] = json!("workspace-write");
    assert_eq!(person(&mut pair, &request)["code"], "invalid-mode");
    assert_eq!(
        pair.service.settings_snapshot().new_thread.remembered_modes["work"],
        "read-only"
    );
    assert!(pair.harness.take_calls().is_empty());
}

#[test]
fn an_unanswered_sign_in_check_keeps_an_active_turns_access_choice_open() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({"id":"work","name":"Work","kind":"claude-code","program":"example"})];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignInUnknown, extra);
    let send = json!({"op":"send","instance":"work","text":"Read the index","mode":"auto","cwd":pair.project});
    let sent = person(&mut pair, &send);
    assert_eq!(sent["reply"], "sent");
    let thread = sent["thread"].as_str().unwrap();
    drive_init_and_session(
        &mut pair.service,
        &pair.harness,
        &mut pair.log,
        thread,
        "held",
        "ask-first",
    );
    pair.selected(HarnessEvent::ModeSetFailed {
        thread_id: thread.into(),
        turn: Some(1),
        message: "Auto disabled.".into(),
    });
    let record = person(&mut pair, &json!({"op":"resume","thread":thread}));
    let choice = &record["turns"][0]["requests"][0];
    assert_eq!(choice["kind"], "choose-access");
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let status = person(&mut pair, &json!({"op":"status"}));
    assert_eq!(status["harnesses"][1]["state"], "sign-in-unknown");
    let answer = json!({"op":"answer","thread":thread,"request":choice["request"],"answer":"ask-first"});
    assert_eq!(person(&mut pair, &answer)["reply"], "ok");
    wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, thread, 1);
}

#[test]
fn an_unanswered_refresh_preserves_the_account_until_a_real_sign_out() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![json!({"id":"slow","name":"Slow","kind":"codex","program":"example"})];
    let (mut pair, gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, extra);
    gate.release();
    catalog::settle_instances(&mut pair.service, &mut pair.log);
    let account = |pair: &mut Pair| {
        pair.service
            .handle_request(PERSON, true, false, &json!({"op":"instances"}), &mut pair.log)
            .reply
            .unwrap()["instances"][1]
            .clone()
    };
    let signed_in = account(&mut pair);
    assert_eq!(signed_in["state"], "signed-in");
    assert_eq!(signed_in["signed_in_as"], "person@example.org");
    for answer in [InstanceState::SignInUnknown, InstanceState::NotSignedIn] {
        pair.start_gated_probe(&gate, answer);
        gate.release();
        catalog::settle_instances(&mut pair.service, &mut pair.log);
        let current = account(&mut pair);
        if answer == InstanceState::SignInUnknown {
            assert_eq!(current, signed_in);
        } else {
            assert_eq!(current["state"], "not-signed-in", "{current}");
            assert!(current["signed_in_as"].is_null());
        }
    }
}

#[test]
fn a_signed_out_answer_reaches_subscribers_while_another_sign_in_is_pending() {
    use crowbar_protocol::lever::InstanceState;
    let extra = vec![
        json!({"id":"slow","name":"Slow","kind":"codex","program":"example"}),
        json!({"id":"signed-out-first","name":"First","kind":"claude-code","program":"example"}),
    ];
    let (mut pair, _gate) = Pair::during_startup_check("full-access", InstanceState::SignedIn, extra);
    let deadline = Instant::now() + LIMIT;
    let snapshot = loop {
        let effects = pair.service.on_probe_ready(&mut pair.log);
        if let Some(event) = effects
            .broadcasts
            .iter()
            .find(|event| event.message["event"] == "instances")
        {
            break event.message["instances"].clone();
        }
        assert!(Instant::now() < deadline, "no update after the first answer");
        std::thread::yield_now();
    };
    assert_eq!(snapshot[1]["state"], "checking-sign-in", "{snapshot}");
    assert_eq!(snapshot[2]["state"], "not-signed-in", "{snapshot}");
    let request = json!({"op":"delegate-targets","thread":pair.caller});
    let targets = person(&mut pair, &request);
    assert_eq!(targets["targets"][1]["status"], "checking-sign-in", "{targets}");
    assert_eq!(targets["targets"][2]["status"], "not-signed-in", "{targets}");
}

#[test]
fn a_child_works_with_its_parents_access_and_its_answer_comes_back_once() {
    let mut pair = parent("full-access");
    let targets = pair.response(&tool(&pair, "main", "delegate_targets", json!({})));
    let targets: Value = serde_json::from_str(targets["text"].as_str().unwrap()).unwrap();
    assert_eq!(targets["parent_mode"], "full-access", "{targets}");
    let target = &targets["targets"][0];
    assert_eq!(
        (&target["status"], &target["access"]),
        (&json!("available"), &json!("parent")),
        "{target}"
    );
    assert_eq!(target["mode"], "full-access", "{target}");
    assert!(
        target["allows"].as_str().unwrap().starts_with("Can change files"),
        "{target}"
    );
    assert!(target.get("why").is_none(), "{target}");

    let call = give(&pair, "one", None);
    let child = accepted(&pair.response(&call));
    assert_eq!(accepted(&pair.response(&call)), child, "a retry gives the same child");
    let projects: Vec<String> = [&pair.caller, &child]
        .iter()
        .map(|thread| {
            pair.db
                .query_row(
                    "SELECT project_id||project_state FROM threads WHERE id=?1",
                    [thread],
                    |row| row.get(0),
                )
                .unwrap()
        })
        .collect();
    assert_eq!(
        projects[0], projects[1],
        "a child works in its parent's project from the start"
    );
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: child.clone(),
    };
    let prompt = working.open(1, "full-access").unwrap();
    assert!(
        prompt.starts_with("Fix the count in chapter two.\n<delegated-task>"),
        "{prompt}"
    );
    assert_eq!(
        working.text("SELECT message FROM turns WHERE thread_id=?1", &child),
        "Fix the count in chapter two."
    );
    for part in [
        "Fix the count in chapter two.",
        "files, commands, network",
        "keep changes you did not make",
    ] {
        assert!(prompt.contains(part), "{prompt}");
    }
    assert_eq!(working.mode(), "full-access");
    assert_eq!(
        working.text("SELECT access FROM tasks WHERE child_thread=?1", &child),
        "full-access"
    );
    working.end(&child, 1);
    assert_eq!(working.task(), "done");
    let parent = working.parent.clone();
    working.end(&parent, 1);
    assert!(working.prompt_in(&parent, 2).is_some());
    let reports: Vec<_> = working
        .pair
        .harness
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            RecordedCall::SendPrompt { thread_id, text, .. } if thread_id == parent => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].starts_with("Results for turn 1."), "{reports:?}");
}

#[test]
fn a_child_can_give_work_but_reaches_no_other_thread_and_leaves_the_project_alone() {
    let mut working = Working::new("full-access");
    let other = working.pair.target.clone();
    working.act_as_child();
    let pair = &mut working.pair;
    let listed = pair
        .service
        .handle_request_from(
            TOOL,
            false,
            true,
            Some(pair.peer),
            &json!({"op":"mcp-list-tools","auth":pair.auth}),
            &mut pair.log,
        )
        .reply
        .unwrap();
    let names: Vec<_> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for name in ["delegate", "delegate_targets", "task_result", "cancel_task"] {
        assert!(names.contains(&name), "{name}");
    }
    for (name, arguments) in [
        ("launch_thread", json!({"plain_talk":true})),
        ("send_thread", json!({"thread_id":other,"message":"Hello"})),
        ("stop_thread", json!({"thread_id":working.parent})),
        ("update_project", json!({})),
        ("run_project_script", json!({"script":"test"})),
        ("integrate_task", json!({"task":"another"})),
        ("make_project", json!({"name":"Elsewhere"})),
    ] {
        assert!(name == "make_project" || !names.contains(&name), "{name}");
        let call = tool(pair, "child", name, arguments);
        refused(&pair.response(&call), "A child can’t start independent threads");
    }
    let child = working.child.clone();
    for request in [
        json!({"op":"delegate","thread":child,"turn":1,"key":"k","assignments":[
            {"instance":"fake","model":MODEL,"effort":"high","brief":"b","access":"parent"}]}),
        json!({"op":"delegate","thread":child,"turn":1,"key":"k","assignments":[
            {"instance":"fake","model":MODEL,"effort":"high","brief":"b","access":"commands"}]}),
        json!({"op":"launch-thread","plain_talk":true,"message":"Go","request_id":"one"}),
        json!({"op":"send","text":"New thread"}),
        json!({"op":"send","thread":working.parent,"text":"Hello"}),
        json!({"op":"send","thread":other,"text":"Hello"}),
        json!({"op":"delegate-targets","thread":child}),
        json!({"op":"promote","thread":child,"task":"task"}),
        json!({"op":"answer","thread":child,"request":"r-1","answer":"once"}),
        json!({"op":"stop","thread":working.parent}),
    ] {
        let reply = pair
            .service
            .handle_request_from(8, true, false, Some(pair.peer), &request, &mut pair.log)
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "error", "{request} {reply}");
    }
    let by_person = person(pair, &json!({"op":"delegate-targets","thread":child}));
    assert_eq!(by_person["reply"], "delegate-targets", "{by_person}");
    for name in ["read_thread", "list_threads"] {
        let call = tool(pair, "child", name, json!({}));
        assert_eq!(pair.response(&call)["ok"], false, "{name}");
    }
    let threads: i64 = pair
        .db
        .query_row("SELECT count(*) FROM threads", [], |row| row.get(0))
        .unwrap();
    assert_eq!(threads, 3);
}

#[test]
fn a_limited_parent_asks_the_person_first_and_a_planning_one_gives_its_own_access() {
    let mut pair = parent("ask-first");
    let call = give(&pair, "one", None);
    let card = asked(&mut pair, &call);
    assert_eq!(card["title"], "Give this work to another thread?", "{card}");
    let detail = card["detail"].as_str().unwrap();
    for part in ["Fix the count in chapter two.", MODEL, "high", "Ask first", "Book"] {
        assert!(detail.contains(part), "{part}: {detail}");
    }
    pair.answer(&card, "no");
    assert_eq!(pair.next()["ok"], false);
    let children = |pair: &Pair| -> i64 {
        pair.db
            .query_row("SELECT count(*) FROM tasks", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(children(&pair), 0);

    let working = Working::from_pair(pair, "ask-first");
    assert_eq!(working.mode(), "ask-first");
    assert_eq!(working.state(&working.child), "working");

    let mut pair = parent("plan");
    let call = tool(&pair, "main", "delegate_targets", json!({}));
    let targets = pair.response(&call);
    let targets: Value = serde_json::from_str(targets["text"].as_str().unwrap()).unwrap();
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    assert_eq!(targets["targets"][0]["mode"], "plan", "{targets}");
    let allows = targets["targets"][0]["allows"].as_str().unwrap();
    assert!(allows.starts_with("Can read files but not change them"), "{allows}");
    let mut request = json!({"op":"delegate","thread":pair.caller,"turn":1,"key":"k","assignments":[
        {"instance":"fake","model":MODEL,"effort":"high","brief":"Fix it","access":"parent"}]});
    assert_eq!(person(&mut pair, &request)["code"], "unsupported");
    let by_person = |pair: &mut Pair, request: &Value| {
        pair.service
            .handle_request(PERSON, true, false, request, &mut pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, PERSON))
    };
    request["assignments"][0]["files"] = json!(["chapter-two.md"]);
    let refusal = by_person(&mut pair, &request);
    assert_eq!(refusal["code"], "refused", "{refusal}");
    assert!(
        refusal["message"].as_str().unwrap().contains("could only read"),
        "{refusal}"
    );
    assert_eq!(children(&pair), 0);
    request["assignments"][0].as_object_mut().unwrap().remove("files");
    let reply = by_person(&mut pair, &request);
    assert_eq!(reply["reply"], "delegated", "{reply}");
    let mut planning = Working {
        parent: pair.caller.clone(),
        pair,
        child: reply["tasks"][0]["child"].as_str().unwrap().to_owned(),
    };
    assert_eq!(planning.mode(), "plan");
    let prompt = planning.open(1, "plan").unwrap();
    assert!(prompt.contains("You can’t change files"), "{prompt}");
}

#[test]
fn a_child_lowered_to_planning_takes_no_files_to_change_and_is_told_so() {
    let mut working = Working::new("full-access");
    let child = working.child.clone();
    working.end(&child, 1);
    assert_eq!(working.choose_mode(&child, "plan")["reply"], "mode-set");
    let mut again = give(&working.pair, "two", Some(&child));
    again["arguments"]["assignments"][0]["files"] = json!(["chapter-two.md"]);
    refused(&working.pair.response(&again), "could only read");
    let again = give(&working.pair, "three", Some(&child));
    assert_eq!(accepted(&working.pair.response(&again)), child);
    working.pair.harness.set_session_mode("child", "plan");
    let prompt = working.prompt(2).unwrap();
    assert!(prompt.contains("You can’t change files"), "{prompt}");
}

#[test]
fn a_child_whose_session_reports_other_access_never_gets_its_brief() {
    let mut pair = parent("ask-first");
    let call = give(&pair, "one", None);
    let card = asked(&mut pair, &call);
    pair.answer(&card, "once");
    let child = accepted(&pair.next());
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: child.clone(),
    };
    working.pair.harness.set_planning(&child, true);
    assert_eq!(working.open(1, "ask-first"), None);
    working.settle(&child);
    assert!(
        !working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { thread_id, .. } if *thread_id == child))
    );
    assert_eq!(working.state(&child), "failed");
    assert_eq!(working.task(), "failed");
}

#[test]
fn a_brief_whose_check_is_not_on_record_is_never_sent() {
    let mut pair = parent("full-access");
    pair.db
        .execute_batch(
            "CREATE TRIGGER forget_check AFTER UPDATE OF started_from ON turns WHEN NEW.started_from IS NOT NULL
             BEGIN UPDATE turns SET started_from=NULL WHERE id=NEW.id; END;",
        )
        .unwrap();
    let call = give(&pair, "one", None);
    let child = accepted(&pair.response(&call));
    let mut working = Working {
        parent: pair.caller.clone(),
        pair,
        child: child.clone(),
    };
    assert_eq!(working.open(1, "full-access"), None);
    let calls = working.pair.harness.calls();
    assert!(!calls.iter().any(|call| matches!(call, RecordedCall::SendPrompt { .. })));
    let result = working.result();
    assert_eq!(result["state"], "failed", "{result}");
    assert_eq!(result["prompt_sent"], false, "{result}");
    assert!(
        result["error"].as_str().unwrap().ends_with("Nothing was sent."),
        "{result}"
    );
}

#[test]
fn a_parent_that_gets_less_access_stops_the_work_and_holds_the_child_to_it() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.pair.harness.take_calls();
    working.reports(&parent, "main", "ask-first");
    assert!(working.cancelled());
    working.stopped(1);
    assert_eq!(working.state(&child), "stopped");
    assert_eq!(working.task(), "stopped");
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.mode(), "ask-first");
    let wider = json!({"op":"set-mode","thread":child,"mode":"full-access"});
    assert_eq!(person(&mut working.pair, &wider)["code"], "invalid-mode");
    let sent = json!({"op":"send","thread":child,"mode":"full-access","text":"Go on"});
    assert_eq!(person(&mut working.pair, &sent)["code"], "invalid-mode");
}

#[test]
fn a_child_session_that_reports_more_access_than_its_parent_stops() {
    let mut working = Working::new("ask-first");
    let child = working.child.clone();
    working.pair.harness.take_calls();
    working.reports(&child, "child", "full-access");
    assert!(working.cancelled());
}

#[test]
fn stop_on_the_parent_the_child_or_everything_ends_the_work() {
    for target in ["parent", "child", "all"] {
        let mut working = Working::new("full-access");
        let (parent, child) = (working.parent.clone(), working.child.clone());
        working.pair.harness.take_calls();
        let request = match target {
            "parent" => json!({"op":"stop","thread":parent}),
            "child" => json!({"op":"stop","thread":child}),
            _ => json!({"op":"stop-all"}),
        };
        assert_eq!(person(&mut working.pair, &request)["reply"], "ok", "{target}");
        assert!(working.cancelled(), "{target}");
        working.stopped(1);
        assert_eq!(working.task(), "stopped", "{target}");
        let parent_stopped = working
            .pair
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "main"));
        assert_eq!(parent_stopped, target != "child", "{target}");
    }
}

#[test]
fn a_continued_child_resumes_its_session_once_after_losing_an_idle_connection() {
    let mut working = Working::new("full-access");
    let child = working.child.clone();
    working.end(&child, 1);
    assert!(working.pair.service.lose_idle_connection_for_test(&child, "child"));
    let starts = working.pair.harness.spawns();
    working.pair.harness.take_calls();
    let again = give(&working.pair, "again", Some(&child));
    assert_eq!(accepted(&working.pair.response(&again)), child);
    assert!(working.open(2, "full-access").unwrap().contains("Fix the count"));
    assert_eq!(working.pair.harness.spawns(), starts + 1);
    let calls = working.pair.harness.take_calls();
    let (_, images) = second_prompt(&calls, &child, "child", true);
    assert!(images.is_empty());
    working.end(&child, 2);
    assert_eq!(working.task(), "done");
}

#[test]
fn a_correction_goes_to_the_same_child_and_never_turns_a_reader_into_a_writer() {
    let mut working = Working::new("full-access");
    let child = working.child.clone();
    let busy = give(&working.pair, "two", Some(&child));
    refused(&working.pair.response(&busy), "This child is busy");
    working.end(&child, 1);
    let again = give(&working.pair, "three", Some(&child));
    assert_eq!(accepted(&working.pair.response(&again)), child);
    assert!(working.prompt(2).unwrap().contains("Fix the count"));
    working.end(&child, 2);
    assert_eq!(working.task(), "done");

    let less = tool(
        &working.pair,
        "main",
        "delegate",
        json!({"key":"four","assignments":[{"instance":"fake","model":MODEL,"effort":"high","brief":"Read it",
            "continue_child":child,"access":"files-only"}]}),
    );
    refused(&working.pair.response(&less), "has its parent’s access");
    working
        .pair
        .db
        .execute(
            "UPDATE tasks SET limited_to='files-only' WHERE child_thread=?1",
            [&child],
        )
        .unwrap();
    let mut reader = give(&working.pair, "five", Some(&child));
    refused(&working.pair.response(&reader), "No harness can take this task");
    reader["arguments"]["key"] = json!("six");
    reader["arguments"]["assignments"][0]["files"] = json!(["chapter-two.md"]);
    refused(&working.pair.response(&reader), "No harness can take this task");
    let turns = "SELECT CAST(count(*) AS TEXT) FROM turns WHERE thread_id=?1";
    assert_eq!(working.text(turns, &child), "2");
}

#[test]
fn an_independent_child_keeps_its_access_when_the_parent_gets_less() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    let promoted = person(&mut working.pair, &json!({"op":"promote","thread":child,"task":task}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    working.reports(&parent, "main", "ask-first");
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.mode(), "full-access");
}

#[test]
fn work_a_restart_interrupts_keeps_its_place_and_is_never_sent_again() {
    let Working {
        mut pair,
        parent,
        child,
    } = Working::new("full-access").restart();
    let tasks = person(&mut pair, &json!({"op":"tasks","thread":parent}));
    let task = &tasks["tasks"][0];
    assert_eq!(task["state"], "interrupted", "{tasks}");
    assert_eq!(task["recovery"]["state"], "held", "{tasks}");
    let (group, revision) = (task["group"].clone(), task["recovery"]["revision"].clone());
    for action in [
        json!({"kind":"resume-remaining"}),
        json!({"kind":"send-again","task":task["id"]}),
    ] {
        let recover = json!({"op":"recover-tasks","thread":parent,"group":group,"revision":revision,"action":action});
        let reply = person(&mut pair, &recover);
        assert_eq!(reply["reply"], "error", "{action} {reply}");
    }
    for _ in 0..50 {
        pair.service.on_wake(&mut pair.log);
        std::thread::sleep(Duration::from_millis(1));
    }
    let sent = pair.harness.calls().iter().any(
        |call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if *thread_id == child || *thread_id == parent),
    );
    assert!(!sent);
}

#[test]
fn replacing_the_delegate_the_person_named_still_says_the_child_can_change_files() {
    for mode in ["ask-first", "full-access"] {
        let mut pair = parent(mode);
        let named = json!({"access":"files-only","instance":"fake","name":"Fake","model":MODEL,"effort":"low"});
        pair.db
            .execute(
                "UPDATE turns SET delegate=?1 WHERE thread_id=?2",
                (named.to_string(), &pair.caller),
            )
            .unwrap();
        let call = give(&pair, "one", None);
        let card = asked(&mut pair, &call);
        assert_eq!(card["title"], "Give this work to another thread?", "{mode} {card}");
        let detail = card["detail"].as_str().unwrap();
        for part in ["Requested:", "Fix the count in chapter two.", "Access:", "Book"] {
            assert!(detail.contains(part), "{mode} {part}: {detail}");
        }
    }
}

#[test]
fn replacing_a_chosen_work_target_that_failed_asks_the_person_first() {
    let pair = parent("full-access");
    let named = json!({"access":"parent","instance":"fake","name":"Fake","model":MODEL,"effort":"high"});
    pair.db
        .execute(
            "UPDATE turns SET delegate=?1 WHERE thread_id=?2",
            (named.to_string(), &pair.caller),
        )
        .unwrap();
    let mut working = Working::from_pair(pair, "full-access");
    let (child, parent) = (working.child.clone(), working.parent.clone());
    let chosen: Option<bool> = working
        .pair
        .db
        .query_row("SELECT person_chose FROM tasks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(chosen, Some(true));
    working.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: child.clone(),
        turn: 1,
        outcome: TurnOutcome::Failed("Private failure".into()),
    });
    working.pair.service.on_harness_readable(&mut working.pair.log);
    working.settle(&child);
    working.end(&parent, 1);
    assert!(working.prompt_in(&parent, 2).is_some());
    let mut other = give(&working.pair, "other", None);
    let assignment = &mut other["arguments"]["assignments"][0];
    assignment["effort"] = json!("low");
    assignment["replaces_task"] = json!(working.task_id(&child));
    let card = asked(&mut working.pair, &other);
    assert_eq!(card["title"], "Give this work to another thread?", "{card}");
    let detail = card["detail"].as_str().unwrap();
    assert!(
        detail.starts_with("Requested: Fake · example · high\nProposed: fake · example · low\n"),
        "{detail}"
    );
    assert_eq!(working.pair.answer(&card, "no")["reply"], "ok");
    refused(&working.pair.next(), "declined");
}

#[test]
fn a_correction_keeps_the_stricter_mode_the_person_chose_and_not_a_limit_that_has_passed() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working.reports(&parent, "main", "ask-first");
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.mode(), "ask-first");
    working.reports(&parent, "main", "full-access");
    let again = give(&working.pair, "two", Some(&child));
    assert_eq!(accepted(&working.pair.response(&again)), child);
    assert_eq!(working.mode(), "full-access");
    working.open(2, "full-access");
    working.end(&child, 2);

    working.pair.harness.take_calls();
    assert_eq!(working.choose_mode(&child, "ask-first")["reply"], "mode-set");
    assert_eq!(working.mode(), "ask-first");
    let mut whole = give(&working.pair, "whole", Some(&child));
    whole["arguments"]["assignments"][0]["access"] = json!("parent");
    refused(
        &working.pair.response(&whole),
        "This child has less access than this thread.",
    );
    let third = give(&working.pair, "three", Some(&child));
    assert_eq!(accepted(&working.pair.response(&third)), child);
    assert_eq!(working.mode(), "ask-first");
}

fn set_mode(pair: &Pair, thread: &str, mode: &str) {
    pair.db
        .execute("UPDATE threads SET mode=?2 WHERE id=?1", [thread, mode])
        .unwrap();
}

fn move_to_another_harness(pair: &mut Pair, thread: &str) {
    let add = json!({"op":"add-instance","instance":{"id":"agy","name":"Antigravity","kind":"antigravity","program":"example"}});
    let added = pair
        .service
        .handle_request(10, true, false, &add, &mut pair.log)
        .reply
        .unwrap();
    assert_eq!(added["reply"], "instance", "{added}");
    pair.db
        .execute(
            "UPDATE threads SET harness_instance='agy',session_instance='agy' WHERE id=?1",
            [thread],
        )
        .unwrap();
}

#[test]
fn a_working_child_stops_when_its_parent_moves_to_a_harness_lever_cannot_compare() {
    let mut working = Working::new("ask-first");
    let parent = working.parent.clone();
    working.end(&parent, 1);
    working.pair.harness.take_calls();
    working.pair.service.on_wake(&mut working.pair.log);
    assert!(!working.cancelled());
    move_to_another_harness(&mut working.pair, &parent);
    working.pair.service.on_wake(&mut working.pair.log);
    assert!(working.cancelled());
    working.stopped(1);
    assert_eq!(working.task(), "stopped");
}

#[test]
fn full_access_on_another_harness_covers_a_working_child_until_the_parent_gets_less() {
    let mut working = Working::new("full-access");
    let parent = working.parent.clone();
    working.end(&parent, 1);
    working.pair.harness.take_calls();
    move_to_another_harness(&mut working.pair, &parent);
    working.pair.service.on_wake(&mut working.pair.log);
    assert!(!working.cancelled());
    assert_eq!(working.task(), "working");
    set_mode(&working.pair, &parent, "ask-first");
    working.pair.service.on_wake(&mut working.pair.log);
    assert!(working.cancelled());
    working.stopped(1);
    assert_eq!(working.task(), "stopped");
}

#[test]
fn a_parent_that_moved_to_a_harness_lever_cannot_compare_holds_its_child() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    set_mode(&working.pair, &parent, "ask-first");
    move_to_another_harness(&mut working.pair, &parent);
    for mode in ["full-access", "ask-first"] {
        let sent = json!({"op":"send","thread":child,"mode":mode,"text":"Go on"});
        let reply = person(&mut working.pair, &sent);
        assert_eq!(reply["reply"], "error", "{mode} {reply}");
    }
    let reply = person(&mut working.pair, &json!({"op":"send","thread":child,"text":"Go on"}));
    assert_eq!(reply["reply"], "error", "{reply}");
    assert_eq!(working.mode(), "full-access");
    assert_eq!(working.promote()["reply"], "ok");
    assert_eq!(working.mode(), "ask-first");
}

#[test]
fn the_person_can_lower_the_parents_mode_while_work_runs_and_that_stops_the_work() {
    for mode in ["ask-first", "plan"] {
        let mut working = Working::new("full-access");
        let parent = working.parent.clone();
        working.end(&parent, 1);
        working.pair.harness.take_calls();
        let reply = working.choose_mode(&parent, mode);
        assert_eq!(reply["reply"], "mode-set", "{mode} {reply}");
        assert!(working.cancelled(), "{mode}");
        working.stopped(1);
        assert_eq!(working.task(), "stopped", "{mode}");
    }
}

#[test]
fn an_idle_child_is_lowered_with_its_parent_even_after_a_restart_and_stays_lowered_when_independent() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working.end(&parent, 1);
    assert!(working.prompt_in(&parent, 2).is_some());
    working.end(&parent, 2);
    let mut working = working.restart();
    assert_eq!(working.choose_mode(&parent, "ask-first")["reply"], "mode-set");
    assert_eq!(working.mode(), "ask-first");
    let archived = person(&mut working.pair, &json!({"op":"archive","thread":parent}));
    assert_eq!(archived["reply"], "archived", "{archived}");
    assert_eq!(working.promote()["reply"], "ok");
    assert_eq!(working.mode(), "ask-first");
}

#[test]
fn a_mode_chosen_for_a_move_that_has_not_happened_gives_a_child_nothing() {
    let mut working = Working::new("ask-first");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working
        .pair
        .db
        .execute(
            "UPDATE threads SET harness_instance='other',mode='full-access',pre_move_mode='ask-first' WHERE id=?1",
            [&parent],
        )
        .unwrap();
    let wider = json!({"op":"set-mode","thread":child,"mode":"full-access"});
    assert_eq!(person(&mut working.pair, &wider)["code"], "invalid-mode");
    assert_eq!(working.mode(), "ask-first");
}

#[test]
fn saved_results_of_interrupted_work_return_to_a_parent_in_any_mode() {
    for mode in ["full-access", "ask-first"] {
        let mut working = Working::new(mode);
        let parent = working.parent.clone();
        working.end(&parent, 1);
        let mut working = working.restart();
        let tasks = person(&mut working.pair, &json!({"op":"tasks","thread":parent}));
        let task = &tasks["tasks"][0];
        assert_eq!(task["state"], "interrupted", "{tasks}");
        let recover = json!({"op":"recover-tasks","thread":parent,"group":task["group"],
            "revision":task["recovery"]["revision"],"action":{"kind":"return-results"}});
        let reply = person(&mut working.pair, &recover);
        assert_eq!(reply["reply"], "ok", "{mode} {reply}");
    }
}

#[test]
fn a_thread_that_began_as_a_child_can_give_work_as_a_thread_of_its_own() {
    let mut working = Working::new("full-access");
    let child = working.child.clone();
    working.end(&child, 1);
    assert_eq!(working.promote()["reply"], "ok");
    let targets = person(&mut working.pair, &json!({"op":"delegate-targets","thread":child}));
    assert_eq!(targets["targets"][0]["access"], "parent", "{targets}");
    assert_eq!(targets["capacity"]["level"], 0, "{targets}");
}

#[test]
fn a_thread_that_began_as_a_child_reaches_no_other_thread_and_leaves_its_project_alone() {
    let mut working = Working::new("full-access");
    let (parent, child, other) = (
        working.parent.clone(),
        working.child.clone(),
        working.pair.target.clone(),
    );
    working.end(&child, 1);
    assert_eq!(working.promote()["reply"], "ok");
    let sent = person(&mut working.pair, &json!({"op":"send","thread":child,"text":"Go on"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert!(working.prompt(2).is_some());
    working.act_as_child();
    for (name, arguments) in [
        ("launch_thread", json!({"plain_talk":true})),
        ("send_thread", json!({"thread_id":other,"message":"Hello"})),
        ("stop_thread", json!({"thread_id":parent})),
        ("update_project", json!({})),
        ("run_project_script", json!({"script":"test"})),
        ("make_project", json!({"name":"Elsewhere"})),
    ] {
        let call = tool(&working.pair, "child", name, arguments);
        refused(&working.pair.response(&call), "This thread began as a child");
    }
    for thread in [&parent, &other] {
        let call = tool(&working.pair, "child", "read_thread", json!({"thread_id":thread}));
        let reply = working.pair.response(&call);
        assert_eq!(reply["ok"], false, "{reply}");
    }
}

#[test]
fn guidance_lists_only_what_a_child_can_use_and_says_why() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    let guidance = |working: &mut Working, thread: &str| {
        let reply = person(&mut working.pair, &json!({"op":"guidance","thread":thread}));
        reply["capabilities"].to_string()
    };
    let parent = guidance(&mut working, &parent);
    assert!(
        parent.contains("delegate") && parent.contains("make_project"),
        "{parent}"
    );
    let attached = guidance(&mut working, &child);
    assert!(
        attached.contains("A child can’t start independent threads"),
        "{attached}"
    );
    assert_eq!(working.promote()["reply"], "ok");
    let former = guidance(&mut working, &child);
    assert!(former.contains("This thread began as a child"), "{former}");
    for text in [attached, former] {
        assert!(text.contains("\"delegate\""), "{text}");
        for tool in ["launch_thread", "make_project", "update_project", "message_thread"] {
            assert!(!text.contains(&format!("\"{tool}\"")), "{tool}: {text}");
        }
        assert!(!text.contains("Side can’t"), "{text}");
    }
}

#[test]
fn an_open_delegate_keeps_the_persons_mode_through_a_parent_limit_and_can_widen_it_after_detaching() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working.pair.harness.take_calls();
    assert_eq!(working.choose_mode(&child, "ask-first")["reply"], "mode-set");
    assert_eq!(working.mode(), "ask-first");
    working.reports(&parent, "main", "plan");
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.mode(), "plan");
    let wider = working.choose_mode(&child, "full-access");
    assert_eq!(wider["code"], "invalid-mode", "{wider}");
    assert!(
        wider["message"]
            .as_str()
            .unwrap()
            .contains("more access than its parent"),
        "{wider}"
    );
    assert_eq!(working.mode(), "plan");
    working.reports(&parent, "main", "full-access");
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.mode(), "ask-first");
    working.reports(&parent, "main", "ask-first");
    working.pair.service.on_wake(&mut working.pair.log);
    assert_eq!(working.promote()["reply"], "ok");
    working.pair.harness.take_calls();
    assert_eq!(working.choose_mode(&child, "full-access")["reply"], "mode-set");
    assert_eq!(working.mode(), "full-access");
}

#[test]
fn a_mode_the_person_picks_holds_even_when_the_child_is_already_in_it() {
    for by_message in [false, true] {
        let mut working = Working::new("full-access");
        let (parent, child) = (working.parent.clone(), working.child.clone());
        working.end(&child, 1);
        working.reports(&parent, "main", "ask-first");
        working.pair.service.on_wake(&mut working.pair.log);
        assert_eq!(working.mode(), "ask-first");
        if by_message {
            let sent = json!({"op":"send","thread":child,"mode":"ask-first","text":"Go on"});
            assert_eq!(person(&mut working.pair, &sent)["reply"], "sent");
            assert!(working.open(2, "ask-first").is_some());
            working.end(&child, 2);
        } else {
            working.pair.harness.take_calls();
            assert_eq!(working.choose_mode(&child, "ask-first")["reply"], "mode-set");
        }
        working.reports(&parent, "main", "full-access");
        working.pair.service.on_wake(&mut working.pair.log);
        assert_eq!(working.mode(), "ask-first", "by message: {by_message}");
    }
}

#[test]
fn independence_never_widens_a_child_that_plans() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working.pair.harness.take_calls();
    assert_eq!(working.choose_mode(&child, "plan")["reply"], "mode-set");
    move_to_another_harness(&mut working.pair, &parent);
    assert_eq!(working.promote()["reply"], "ok");
    assert_eq!(working.mode(), "plan");
}

fn archive(working: &mut Working, thread: &str, archived: bool) {
    let request = json!({"op":"archive","thread":thread,"archived":archived});
    let reply = person(&mut working.pair, &request);
    assert_eq!(reply["reply"], "archived", "{reply}");
}

#[test]
fn machine_activity_can_stop_a_working_parent_with_an_archived_child() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    archive(&mut working, &child, true);
    let request = |query: Value| json!({"op":"inspect-activity","request":7,"query":query});
    let preview = person(&mut working.pair, &request(json!({"action":"preview","thread":parent})));
    let report = &preview["report"];
    assert_eq!(report["view"], "preview", "{report}");
    assert_eq!(report["targets"].as_array().unwrap().len(), 1);
    assert_eq!(report["targets"][0]["thread"], parent);
    assert_eq!(report["targets"][0]["turn"], 1);
    let confirm = request(json!({"action":"stop","thread":parent,"preview":report["preview"]}));
    assert_eq!(person(&mut working.pair, &confirm)["report"]["view"], "stopped");
    assert_eq!(
        working.text("SELECT archived||'' FROM threads WHERE id=?1", &child),
        "1"
    );
}

#[test]
fn an_archived_child_or_parent_is_checked_again_when_it_is_restored() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    archive(&mut working, &child, true);
    working.reports(&parent, "main", "ask-first");
    working.pair.service.on_wake(&mut working.pair.log);
    archive(&mut working, &child, false);
    assert_eq!(working.mode(), "ask-first");

    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    working.end(&parent, 1);
    assert!(working.prompt_in(&parent, 2).is_some());
    working.end(&parent, 2);
    archive(&mut working, &parent, true);
    working
        .pair
        .db
        .execute("UPDATE threads SET mode='ask-first' WHERE id=?1", [&parent])
        .unwrap();
    assert_eq!(working.promote()["reply"], "ok");
    assert_eq!(
        working.mode(),
        "ask-first",
        "an archived parent still limits the child it had"
    );
}

#[test]
fn a_refused_independence_changes_nothing_and_a_lowered_mode_is_announced() {
    let mut working = Working::new("full-access");
    let (parent, child) = (working.parent.clone(), working.child.clone());
    working.end(&child, 1);
    archive(&mut working, &child, true);
    working
        .pair
        .db
        .execute("UPDATE threads SET mode='ask-first' WHERE id=?1", [&parent])
        .unwrap();
    assert_eq!(working.promote()["reply"], "error");
    assert_eq!(working.mode(), "full-access");
    let task = working.text("SELECT id FROM tasks WHERE child_thread=?1", &child);
    working
        .pair
        .db
        .execute("UPDATE threads SET archived=0 WHERE id=?1", [&child])
        .unwrap();
    let request = json!({"op":"promote","thread":child,"task":task});
    let outcome = working
        .pair
        .service
        .handle_request(PERSON, false, false, &request, &mut working.pair.log);
    assert_eq!(outcome.reply.unwrap()["reply"], "ok");
    assert_eq!(working.mode(), "ask-first");
    let told = outcome
        .broadcasts
        .iter()
        .any(|event| event.message["event"] == "thread-updated" && event.message["mode"] == "ask-first");
    assert!(told);
}

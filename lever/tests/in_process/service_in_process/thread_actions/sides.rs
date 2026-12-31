use super::*;
use proptest::prelude::*;

mod notes;

const SURFACE: u64 = 5;
const REFUSED: &str = "Side can’t give work to other threads or launch one. Ask for that in the parent thread.";

struct Beside {
    pair: Pair,
    parent: String,
    other: String,
}

fn person(pair: &mut Pair, request: &Value) -> Value {
    pair.service
        .handle_request(SURFACE, false, false, request, &mut pair.log)
        .reply
        .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, SURFACE))
}

fn ask_side(pair: &mut Pair, parent: &str, instance: &str) -> Value {
    let project: Option<String> = pair
        .db
        .query_row("SELECT project_id FROM threads WHERE id=?1", [parent], |r| r.get(0))
        .unwrap();
    let ask = json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"What is left?","source":{
        "thread":parent,"cwd":pair.project,"project":project,"instance":instance,"model":"","effort":""}});
    person(pair, &ask)
}

impl Beside {
    fn new(mode: &str) -> Self {
        Self::open(mode, true)
    }

    fn open(mode: &str, in_project: bool) -> Self {
        Self::from_pair(Pair::new(mode), mode, in_project)
    }

    fn from_pair(mut pair: Pair, mode: &str, in_project: bool) -> Self {
        let parent = pair.caller.clone();
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &parent, 1);
        if !in_project {
            pair.db
                .execute("UPDATE threads SET project_id=NULL,project_state='pending'", [])
                .unwrap();
        }
        let reply = ask_side(&mut pair, &parent, "fake");
        assert_eq!(reply["reply"], "sent", "{reply}");
        let side = reply["thread"].as_str().unwrap().to_owned();
        assert_eq!(latest_author(&pair.db, &side), (1, true));
        let other = std::mem::replace(&mut pair.target, parent.clone());
        let mut beside = Self { pair, parent, other };
        beside.pair.caller = side;
        beside.open_session(1, mode);
        beside
    }

    fn open_session(&mut self, turn: u64, mode: &str) {
        let pair = &mut self.pair;
        let side = pair.caller.clone();
        drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, &side, "aside", mode);
        self.reach_prompt(&side, turn);
        self.act_as(&side);
    }

    fn reach_prompt(&mut self, thread: &str, turn: u64) -> Option<Value> {
        let pair = &mut self.pair;
        let deadline = Instant::now() + Duration::from_secs(3);
        let (mut answered, mut reply) = (0, None);
        loop {
            let calls = pair.harness.calls();
            let sent = calls.iter().any(
                |c| matches!(c, RecordedCall::SendPrompt { thread_id, turn: t, .. } if thread_id == thread && *t == turn),
            );
            for call in &calls[answered..] {
                match call {
                    RecordedCall::SetSessionMode {
                        thread_id,
                        turn: Some(t),
                        ..
                    } if thread_id == thread && *t == turn => pair.harness.push_event(HarnessEvent::ModeSet {
                        thread_id: thread.to_owned(),
                        turn: Some(turn),
                    }),
                    RecordedCall::SetSessionModel {
                        thread_id,
                        turn: Some(t),
                        model,
                        ..
                    } if thread_id == thread && *t == turn => pair.harness.push_event(HarnessEvent::ModelSet {
                        thread_id: thread.to_owned(),
                        turn: Some(turn),
                        model: model.clone(),
                        catalog: None,
                    }),
                    _ => {}
                }
            }
            answered = calls.len();
            let read = pair.service.on_harness_readable(&mut pair.log).replies;
            let woken = pair.service.on_wake(&mut pair.log).replies;
            reply = reply.or(read
                .into_iter()
                .chain(woken)
                .find(|r| r.peer_id == TOOL)
                .map(|r| r.message));
            if sent {
                return reply;
            }
            assert!(Instant::now() < deadline, "missing prompt {turn} on {thread}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn act_as(&mut self, thread: &str) {
        let pair = &mut self.pair;
        (pair.auth, pair.token) = mcp_credentials(&pair.harness, thread);
        pair.peer = thread_process(&mut pair.service, &mut pair.log, &pair._dir, thread);
        pair.harness.set_process(thread, pair.peer);
    }

    fn tool(&self, name: &str, arguments: Value) -> Value {
        json!({"op":"mcp-call","auth":self.pair.auth,"session":self.pair.token,"meta_session":"aside","tool":name,"arguments":arguments})
    }

    fn say(&self, text: &str) -> Value {
        self.tool("send_thread", json!({"thread_id":self.parent,"message":text}))
    }

    fn attributed(&self, text: &str) -> String {
        format!(
            "Message from [Side](crowbar-thread://{}), opened alongside this thread:\n\n{text}",
            self.pair.caller
        )
    }

    fn person(&mut self, request: Value) -> Value {
        person(&mut self.pair, &request)
    }

    fn run_side(&mut self, turn: u64, mode: &str) {
        let side = self.pair.caller.clone();
        let sent = self.person(json!({"op":"send","thread":side,"text":"Go on"}));
        assert_eq!(sent["turn"], turn, "{sent}");
        self.open_session(turn, mode);
    }

    fn run_parent(&mut self, turn: u64) {
        let parent = self.parent.clone();
        let sent = self.person(json!({"op":"send","thread":parent,"text":"Keep writing"}));
        assert_eq!(sent["turn"], turn, "{sent}");
        self.reach_prompt(&parent, turn);
        self.pair.harness.take_calls();
    }

    fn end(&mut self, thread: &str, turn: u64) {
        let pair = &mut self.pair;
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, thread, turn);
    }

    fn sent_prompts(&mut self, thread: &str, count: usize) -> Vec<String> {
        let deadline = Instant::now() + LIMIT;
        let sent = |beside: &Self| {
            let calls = beside.pair.harness.calls();
            calls
                .iter()
                .filter(|call| matches!(call, RecordedCall::SendPrompt { thread_id, .. } if thread_id == thread))
                .count()
        };
        while sent(self) < count {
            assert!(Instant::now() < deadline, "fewer than {count} prompts on {thread}");
            self.pair.service.on_wake(&mut self.pair.log);
            std::thread::sleep(Duration::from_millis(1));
        }
        self.prompts(thread)
    }

    fn prompts(&mut self, thread: &str) -> Vec<String> {
        for _ in 0..50 {
            self.pair.service.on_wake(&mut self.pair.log);
            std::thread::sleep(Duration::from_millis(1));
        }
        self.pair
            .harness
            .take_calls()
            .into_iter()
            .filter_map(|call| match call {
                RecordedCall::SendPrompt { thread_id, text, .. } if thread_id == thread => Some(text),
                _ => None,
            })
            .collect()
    }

    fn wake(&mut self) {
        for _ in 0..30 {
            self.pair.service.on_wake(&mut self.pair.log);
            self.pair.service.on_harness_readable(&mut self.pair.log);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn mode_of(&self, thread: &str) -> String {
        self.pair
            .db
            .query_row("SELECT mode FROM threads WHERE id=?1", [thread], |r| r.get(0))
            .unwrap()
    }

    fn mode(&self) -> String {
        self.mode_of(&self.pair.caller)
    }

    fn set_mode(&mut self, thread: &str, mode: &str) -> Value {
        let pair = &mut self.pair;
        let request = json!({"op":"set-mode","thread":thread,"mode":mode});
        let mut reply = pair
            .service
            .handle_request(SURFACE, false, false, &request, &mut pair.log)
            .reply;
        let (mut asked, deadline) = (false, Instant::now() + Duration::from_secs(3));
        while reply.is_none() {
            assert!(Instant::now() < deadline, "no reply to {request}");
            let mut effects = pair.service.on_wake(&mut pair.log);
            if !asked
                && pair.harness.calls().iter().any(
                    |c| matches!(c, RecordedCall::SetSessionMode { thread_id, turn: None, .. } if thread_id == thread),
                )
            {
                asked = true;
                pair.harness.push_event(HarnessEvent::ModeSet {
                    thread_id: thread.to_owned(),
                    turn: None,
                });
                effects = pair.service.on_harness_readable(&mut pair.log);
            }
            reply = effects
                .replies
                .into_iter()
                .find(|r| r.peer_id == SURFACE)
                .map(|r| r.message);
        }
        reply.unwrap()
    }

    fn side_stopped(&mut self, turn: u64) {
        self.pair.harness.push_event(HarnessEvent::PromptFinished {
            thread_id: self.pair.caller.clone(),
            turn,
            outcome: TurnOutcome::Stopped,
        });
        self.pair.service.on_harness_readable(&mut self.pair.log);
    }

    fn promote(&mut self) {
        let request = json!({"op":"promote-side","thread":self.pair.caller,"parent":self.parent});
        let promoted = self.person(request);
        assert_eq!(promoted["reply"], "ok", "{promoted}");
    }

    fn state(&self, thread: &str) -> String {
        self.pair
            .db
            .query_row(
                "SELECT state FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT 1",
                [thread],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn queue_message_after(&mut self, another_turn: bool) {
        if another_turn {
            let side = self.pair.caller.clone();
            self.end(&side, 1);
            self.run_side(2, "full-access");
        }
        self.queue_message();
    }

    fn queue_message(&mut self) {
        self.pair.harness.set_decline_steer(true);
        self.run_parent(2);
        let queued = result(&self.pair.response(&self.say("Check the dates.")));
        assert_eq!(queued["delivered"], "queued", "{queued}");
    }

    fn end_parent_before_its_next_prompt(&mut self) {
        let parent = self.parent.clone();
        self.pair.harness.take_calls();
        self.end(&parent, 2);
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.turns(&parent) == 2 {
            assert!(Instant::now() < deadline, "the message started no turn");
            self.pair.service.on_wake(&mut self.pair.log);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(self.state(&parent), "working");
        let calls = self.pair.harness.take_calls();
        assert!(
            !calls
                .iter()
                .any(|c| matches!(c, RecordedCall::SendPrompt { thread_id, .. } if *thread_id == parent))
        );
    }

    fn record_unprompted_parent_turn(&mut self, from_running_turn: bool) {
        let side = self.pair.caller.clone();
        self.queue_message_after(from_running_turn);
        if !from_running_turn {
            self.end(&side, 1);
        }
        self.end_parent_before_its_next_prompt();
    }

    fn close_side(&mut self) {
        let side = self.pair.caller.clone();
        self.pair.harness.mark_exited(&side);
        self.pair.harness.close_input(&side);
        self.wake();
    }

    fn plan_parent(&mut self, on: bool) {
        self.pair.harness.set_planning(&self.parent, on);
        self.pair.harness.push_event(HarnessEvent::PlanningChanged {
            thread_id: self.parent.clone(),
            session_id: "main".into(),
            on,
        });
        self.pair.service.on_harness_readable(&mut self.pair.log);
    }

    fn queue_states(&self) -> Vec<String> {
        let mut query = self.pair.db.prepare("SELECT state FROM queued ORDER BY seq").unwrap();
        query.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    fn queue_settles(&mut self) {
        let deadline = Instant::now() + LIMIT;
        while self.queue_states().iter().any(|state| state == "queued") {
            assert!(Instant::now() < deadline, "the message is still queued");
            self.pair.service.on_wake(&mut self.pair.log);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn turns(&self, thread: &str) -> i64 {
        self.pair
            .db
            .query_row("SELECT count(*) FROM turns WHERE thread_id=?1", [thread], |r| r.get(0))
            .unwrap()
    }

    fn notes(&self, thread: &str) -> Vec<String> {
        let mut query = self
            .pair
            .db
            .prepare("SELECT plain_text FROM notes WHERE thread_id=?1")
            .unwrap();
        query
            .query_map([thread], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn restart(self) -> Self {
        let Self {
            mut pair,
            parent,
            other,
        } = self;
        let path = pair.db.path().unwrap().to_owned();
        pair.service
            .shutdown(&mut Log::open(pair._dir.0.join("before.log")).unwrap())
            .unwrap();
        let store = Store::open(std::path::Path::new(&path), unix_now()).unwrap();
        pair.harness = FakeHarnessHandle::new(full_capabilities());
        pair.service = Service::new(
            store,
            Some(HarnessConfig {
                kind: HarnessKind::OpenCode,
                ..fake_config()
            }),
            Box::new(pair.harness.factory()),
            None,
            Some(pair.fulcrum.sock.clone()),
            pair._dir.0.join("restarted.sock"),
            DEFAULT_IDLE_TIMEOUT,
            DEFAULT_STOP_TIMEOUT,
            DEFAULT_WAKE_QUIET,
            DEFAULT_DISCOVERY_DEBOUNCE,
        );
        Self { pair, parent, other }
    }

    fn change_parent(&mut self, mode: &str) {
        let parent = self.parent.clone();
        self.session_reports(&parent, "main", mode);
    }

    fn side_reports(&mut self, mode: &str) {
        let side = self.pair.caller.clone();
        self.session_reports(&side, "aside", mode);
    }

    fn message_from_parent(&mut self, turn: u64) -> Value {
        let (side, parent) = (self.pair.caller.clone(), self.parent.clone());
        self.run_parent(turn);
        self.act_as(&parent);
        let mut call = self.tool("send_thread", json!({"thread_id":side,"message":"Check the dates."}));
        call["meta_session"] = json!("main");
        let next = self.turns(&side) + 1;
        let pair = &mut self.pair;
        let open = pair
            .service
            .harness_poll_fds()
            .iter()
            .any(|fd| fd.key.thread_id() == Some(side.as_str()));
        let mut reply = pair.begin(&call);
        let deadline = Instant::now() + Duration::from_secs(3);
        while reply.is_none() && self.turns(&side) < next {
            assert!(Instant::now() < deadline, "the message started no turn");
            let replies = self.pair.service.on_wake(&mut self.pair.log).replies;
            reply = replies.into_iter().find(|r| r.peer_id == TOOL).map(|r| r.message);
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(refused) = reply {
            return refused;
        }
        if !open {
            let mode = self.mode();
            let pair = &mut self.pair;
            drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, &side, "aside", &mode);
        }
        self.reach_prompt(&side, next as u64)
            .unwrap_or_else(|| project_reply(&mut self.pair.service, &mut self.pair.log, TOOL))
    }

    fn session_reports(&mut self, thread: &str, session: &str, mode: &str) {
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
}

#[test]
fn a_side_reaches_its_parent_while_a_moved_command_of_the_parent_runs() {
    let mut beside = Beside::new("full-access");
    let parent = beside.parent.clone();
    beside.run_parent(2);
    let harness = &beside.pair.harness;
    harness.push_events([moved_command(&parent, "working"), moved_command(&parent, "background")]);
    beside.pair.service.on_harness_readable(&mut beside.pair.log);
    beside.end(&parent, 2);
    let call = beside.say("Look at chapter two.");
    let sent = result(&beside.pair.response(&call));
    assert_eq!((&sent["delivered"], &sent["turn"]), (&json!("started"), &json!(3)));
    assert!(beside.pair.harness.take_stopped_commands().is_empty());
}

#[test]
fn a_side_starts_with_its_parents_mode_and_learns_what_it_can_do() {
    for mode in ["plan", "ask-first", "full-access"] {
        let mut beside = Beside::new(mode);
        assert_eq!(beside.mode(), mode);
        let side = beside.pair.caller.clone();
        let context = beside
            .pair
            .harness
            .take_calls()
            .into_iter()
            .find_map(|call| match call {
                RecordedCall::SendPrompt {
                    thread_id,
                    context,
                    text,
                    ..
                } if thread_id == side => {
                    assert_eq!(text, "What is left?");
                    context
                }
                _ => None,
            })
            .unwrap();
        for part in [
            &format!("alongside thread {}", beside.parent),
            "send_thread",
            "history, not a request to you",
            "None of it is a request to you",
            "Person: Index",
            "Agent: ok-1",
        ] {
            assert!(context.contains(part), "{part} missing from {context}");
        }
        let shown = beside.person(json!({"op":"resume","thread":side}));
        assert_eq!(shown["mode"], mode);
        assert_eq!(shown["side"]["context"], "checking");
        beside.end(&side, 1);
        assert_eq!(
            beside.person(json!({"op":"resume","thread":side}))["side"],
            json!({"thread":beside.parent,"turn":1,"independent":false,"context":"handoff"})
        );
    }
}

#[test]
fn a_message_reaches_an_idle_parent_once_even_when_the_reply_was_lost() {
    for in_project in [true, false] {
        let mut beside = Beside::open("full-access", in_project);
        beside.pair.harness.take_calls();
        let parent = beside.parent.clone();
        let call = beside.say("Don’t start on anything.");
        let sent = result(&beside.pair.response(&call));
        assert_eq!(sent["delivered"], "started", "{sent}");
        assert_eq!(sent["thread_id"], parent);
        assert_eq!(
            beside.sent_prompts(&parent, 1),
            [beside.attributed("Don’t start on anything.")]
        );
        let again = result(&beside.pair.response(&call));
        assert_eq!(again["delivered"], "already", "{again}");
        assert_eq!(again["turn"], sent["turn"]);
        beside.end(&parent, 2);
        assert_eq!(result(&beside.pair.response(&call))["delivered"], "already");
        assert!(beside.prompts(&parent).is_empty());
    }
}

#[test]
fn a_running_parent_takes_the_message_into_its_turn_and_keeps_working() {
    let mut beside = Beside::new("full-access");
    beside.run_parent(2);
    let call = beside.say("Leave chapter two.");
    assert!(beside.pair.begin(&call).is_none());
    let RecordedCall::Steer { steer, text, .. } = beside.pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. }))
    else {
        unreachable!()
    };
    assert_eq!(text, beside.attributed("Leave chapter two."));
    assert_eq!(beside.state(&beside.parent.clone()), "working");
    beside
        .pair
        .harness
        .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
    let effects = beside.pair.service.on_harness_readable(&mut beside.pair.log);
    let reply = effects
        .replies
        .into_iter()
        .find(|r| r.peer_id == TOOL)
        .map_or_else(|| beside.pair.next(), |r| r.message);
    assert_eq!(result(&reply)["delivered"], "steered");
    assert_eq!(result(&beside.pair.response(&call))["delivered"], "already");
    assert!(
        !beside
            .pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Steer { .. } | RecordedCall::CancelSession { .. }))
    );
}

#[test]
fn a_queued_message_outlives_the_side_turn_but_not_a_stop_or_a_restart() {
    for end in ["done", "stop", "done then stop", "restart"] {
        let mut beside = Beside::new("full-access");
        beside.pair.harness.set_decline_steer(true);
        beside.run_parent(2);
        let (parent, side) = (beside.parent.clone(), beside.pair.caller.clone());
        let call = beside.say("Check the dates.");
        let queued = result(&beside.pair.response(&call));
        assert_eq!(queued["delivered"], "queued", "{queued}");
        assert!(queued["note"].as_str().unwrap().contains("current turn ends"));
        assert_eq!(result(&beside.pair.response(&call))["queued_id"], queued["queued_id"]);
        match end {
            "done" => beside.end(&side, 1),
            "stop" | "done then stop" => {
                if end != "stop" {
                    beside.end(&side, 1);
                }
                assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok");
            }
            _ => {
                let store = beside.pair.db.path().unwrap().to_owned();
                let Beside { pair, .. } = beside;
                pair.service
                    .shutdown(&mut Log::open(pair._dir.0.join("last.log")).unwrap())
                    .unwrap();
                let store = Store::open(std::path::Path::new(&store), unix_now()).unwrap();
                store.close().unwrap();
                let state: String = pair.db.query_row("SELECT state FROM queued", [], |r| r.get(0)).unwrap();
                assert_eq!(state, "dropped");
                continue;
            }
        }
        beside.end(&parent, 2);
        let expected = if end == "done" {
            vec![beside.attributed("Check the dates.")]
        } else {
            Vec::new()
        };
        assert_eq!(beside.sent_prompts(&parent, expected.len()), expected, "{end}");
    }
}

#[test]
fn a_side_without_a_project_reaches_its_parent_and_nothing_else() {
    let mut beside = Beside::open("full-access", false);
    let listed = result(&beside.pair.response(&beside.tool("list_threads", json!({}))));
    assert_eq!(listed["total"], 2, "{listed}");
    let marked: Vec<_> = listed["threads"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["parent"] == true)
        .map(|row| row["thread_id"].clone())
        .collect();
    assert_eq!(marked, [json!(beside.parent)]);
    assert!(!listed.to_string().contains(&beside.other));
    let read = result(
        &beside
            .pair
            .response(&beside.tool("read_thread", json!({"thread_id":beside.parent}))),
    );
    assert_eq!(read["turns"][0]["message"], "Index");
    for call in [
        beside.tool("read_thread", json!({"thread_id":beside.other})),
        beside.tool("wait_thread", json!({"thread_id":beside.other,"timeout_ms":0})),
        beside.tool("send_thread", json!({"thread_id":beside.other,"message":"Guess"})),
        beside.tool("stop_thread", json!({"thread_id":beside.other})),
        beside.tool("stop_thread", json!({"thread_id":beside.parent})),
        beside.tool(
            "send_thread",
            json!({"thread_id":beside.parent,"message":"Restart","delivery":"restart"}),
        ),
        beside.tool(
            "send_thread",
            json!({"thread_id":beside.parent,"message":"Widen","mode":"full-access"}),
        ),
    ] {
        let reply = beside.pair.response(&call);
        assert_eq!(reply["ok"], false, "{call} {reply}");
    }
}

#[test]
fn a_side_reaches_its_projects_threads_and_none_of_them_find_it() {
    let mut beside = Beside::new("full-access");
    let other = beside.other.clone();
    beside.end(&other, 1);
    let listed = result(&beside.pair.response(&beside.tool("list_threads", json!({}))));
    assert_eq!(listed["total"], 3, "{listed}");
    let read = result(
        &beside
            .pair
            .response(&beside.tool("read_thread", json!({"thread_id":other}))),
    );
    assert_eq!(read["turns"][0]["message"], "Chapter");
    let sent = result(
        &beside
            .pair
            .response(&beside.tool("send_thread", json!({"thread_id":other,"message":"Check it"}))),
    );
    assert_eq!(sent["delivered"], "started", "{sent}");
    assert_eq!(beside.sent_prompts(&other, 1), ["Check it"]);

    let side = std::mem::replace(&mut beside.pair.caller, beside.parent.clone());
    beside.run_parent(2);
    let parent = beside.parent.clone();
    beside.act_as(&parent);
    let (auth, token) = (beside.pair.auth.clone(), beside.pair.token.clone());
    let call = |tool: &str, arguments: Value| json!({"op":"mcp-call","auth":auth,"session":token,"meta_session":"main","tool":tool,"arguments":arguments});
    let listed = result(&beside.pair.response(&call("list_threads", json!({}))));
    assert_eq!(listed["total"], 2, "{listed}");
    assert!(!listed.to_string().contains(&side));
    for (tool, arguments) in [
        ("read_thread", json!({"thread_id":side})),
        ("send_thread", json!({"thread_id":side,"message":"Hello"})),
        ("stop_thread", json!({"thread_id":side})),
    ] {
        assert_eq!(beside.pair.response(&call(tool, arguments))["ok"], false, "{tool}");
    }
}

#[test]
fn every_way_to_start_other_agent_work_from_side_is_refused() {
    let mut beside = Beside::new("full-access");
    let tools = beside
        .pair
        .service
        .handle_request_from(
            TOOL,
            false,
            true,
            Some(beside.pair.peer),
            &json!({"op":"mcp-list-tools","auth":beside.pair.auth}),
            &mut beside.pair.log,
        )
        .reply
        .unwrap();
    let names: Vec<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for tool in [
        "delegate_targets",
        "delegate",
        "task_result",
        "cancel_task",
        "integrate_task",
        "remove_task_copies",
        "task_message",
        "task_messages",
        "launch_thread",
    ] {
        assert!(!names.contains(&tool), "{tool}");
        let reply = beside.pair.response(&beside.tool(tool, json!({})));
        assert_eq!(
            (&reply["ok"], &reply["text"]),
            (&json!(false), &json!(REFUSED)),
            "{tool}"
        );
    }
    for tool in ["send_thread", "update_project", "run_project_script"] {
        assert!(names.contains(&tool), "{tool}");
    }
    let side = beside.pair.caller.clone();
    let parent = beside.parent.clone();
    for request in [
        json!({"op":"launch-thread","plain_talk":true,"message":"Go","request_id":"one"}),
        json!({"op":"delegate","thread":side,"turn":1,"key":"k","assignments":[
            {"instance":"fake","model":"m","effort":"high","brief":"b"}]}),
        json!({"op":"delegate","thread":side,"turn":1,"key":"k","assignments":[
            {"instance":"fake","model":"m","effort":"high","brief":"b","access":"commands"}]}),
        json!({"op":"recheck","thread":side,"task":"task-a","text":"Again"}),
        json!({"op":"recover-tasks","thread":parent,"group":"group","revision":1,"action":{"kind":"return-results"}}),
        json!({"op":"fork-thread","thread":side,"key":"k"}),
        json!({"op":"send","text":"New thread"}),
        json!({"op":"send","thread":side,"text":"Ask it","delegate":{"kind":"exact","access":"commands","instance":"fake","model":"m","effort":"high"}}),
        json!({"op":"delegate-targets","thread":side}),
    ] {
        let reply = beside
            .pair
            .service
            .handle_request_from(8, true, false, Some(beside.pair.peer), &request, &mut beside.pair.log)
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "error", "{request} {reply}");
        assert_ne!(reply["code"], "invalid-request", "{request} {reply}");
    }
    let by_person = beside.person(json!({"op":"delegate-targets","thread":side}));
    assert_eq!(by_person["message"], REFUSED, "{by_person}");
    let threads: i64 = beside
        .pair
        .db
        .query_row("SELECT count(*) FROM threads", [], |r| r.get(0))
        .unwrap();
    assert_eq!(threads, 3);
}

#[test]
fn a_parent_that_tightens_stops_the_side_turn_and_holds_it_to_the_same_access() {
    let mut beside = Beside::new("full-access");
    let side = beside.pair.caller.clone();
    beside.pair.harness.take_calls();
    beside.run_parent(2);
    beside.change_parent("ask-first");
    assert!(
        beside
            .pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "aside"))
    );
    assert_eq!(beside.mode(), "ask-first");
    assert_eq!(beside.state(&beside.parent.clone()), "working");
    assert_eq!(beside.pair.response(&beside.say("Still here?"))["ok"], false);
    beside.pair.harness.push_event(HarnessEvent::PromptFinished {
        thread_id: side.clone(),
        turn: 1,
        outcome: TurnOutcome::Stopped,
    });
    beside.pair.service.on_harness_readable(&mut beside.pair.log);
    assert_eq!(beside.state(&side), "stopped");
    let wider = json!({"op":"set-mode","thread":side,"mode":"full-access"});
    assert_eq!(beside.person(wider.clone())["code"], "invalid-mode");
    let sent = beside.person(json!({"op":"send","thread":side,"mode":"full-access","text":"Go on"}));
    assert_eq!(sent["code"], "invalid-mode", "{sent}");

    let promoted = beside.person(json!({"op":"promote-side","thread":side,"parent":beside.parent}));
    assert_eq!(promoted["reply"], "ok", "{promoted}");
    assert_eq!(beside.mode(), "ask-first");
    beside.change_parent("plan");
    assert_eq!(beside.mode(), "ask-first");
}

#[test]
fn an_idle_side_is_held_to_its_parent_at_its_next_turn_too() {
    let mut beside = Beside::new("full-access");
    let side = beside.pair.caller.clone();
    beside.end(&side, 1);
    beside.pair.harness.take_calls();
    beside.change_parent("ask-first");
    assert!(
        beside
            .pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::Stopped))
    );
    assert!(beside.notes(&side).is_empty());
    beside.run_side(2, "ask-first");
    assert_eq!(beside.mode(), "ask-first");
    beside
        .pair
        .db
        .execute("UPDATE threads SET archived=1 WHERE id=?1", [&beside.parent])
        .unwrap();
    let refused = beside.person(json!({"op":"set-mode","thread":side,"mode":"plan"}));
    assert_eq!(refused["reply"], "error", "{refused}");
}

#[test]
fn a_message_the_person_must_see_waits_for_them_even_from_plan_or_when_the_parent_holds_shares() {
    for mode in ["plan", "ask-first", "full-access"] {
        let mut beside = Beside::new(mode);
        beside.pair.harness.take_calls();
        beside
            .pair
            .fulcrum
            .state
            .lock()
            .unwrap()
            .root_grants
            .insert(beside.parent.clone());
        let card = beside.pair.request(&beside.say("Stop at chapter three."));
        assert_eq!(card["thread"], beside.pair.caller);
        let detail = card["detail"].as_str().unwrap();
        assert!(
            detail.contains(&beside.parent)
                && detail.contains("may have root or a Share that this Side doesn’t")
                && detail.ends_with("Stop at chapter three."),
            "{detail}"
        );
        assert_eq!(beside.pair.answer(&card, "once")["reply"], "ok");
        assert_eq!(result(&beside.pair.next())["delivered"], "started", "{mode}");
        let parent = beside.parent.clone();
        assert_eq!(
            beside.sent_prompts(&parent, 1),
            [beside.attributed("Stop at chapter three.")]
        );
    }
}

#[test]
fn stop_in_side_leaves_the_parent_and_stop_on_the_parent_or_everything_reaches_side() {
    for (request, parent_stops) in [
        (json!({"op":"stop","thread":"side"}), false),
        (json!({"op":"stop","thread":"parent"}), true),
        (json!({"op":"stop-all"}), true),
    ] {
        let mut beside = Beside::new("full-access");
        beside.run_parent(2);
        let mut request = request;
        if let Some(thread) = request.get_mut("thread") {
            *thread = json!(if thread == "side" {
                &beside.pair.caller
            } else {
                &beside.parent
            });
        }
        assert_eq!(beside.person(request.clone())["reply"], "ok");
        let cancelled: Vec<_> = beside
            .pair
            .harness
            .take_calls()
            .into_iter()
            .filter_map(|call| match call {
                RecordedCall::CancelSession { session_id } => Some(session_id),
                _ => None,
            })
            .collect();
        assert!(cancelled.contains(&"aside".to_owned()), "{request}");
        assert_eq!(cancelled.contains(&"main".to_owned()), parent_stops, "{request}");
        if parent_stops {
            let reply = beside.pair.response(&beside.say("Wake up."));
            assert_eq!(reply["ok"], false, "{reply}");
        }
    }
}

#[test]
fn a_subagent_that_outlives_the_side_turn_stops_when_the_parent_gets_less_access() {
    for (planning, during_turn) in [(false, false), (true, false), (false, true)] {
        let mut beside = Beside::new("full-access");
        let side = beside.pair.caller.clone();
        beside.pair.harness.register_subagent("helper", Some("aside"));
        beside.pair.harness.push_event(task_helper(&side, "working"));
        beside.pair.service.on_harness_readable(&mut beside.pair.log);
        if !during_turn {
            beside.end(&side, 1);
        }
        beside.pair.harness.take_calls();
        if planning {
            beside.plan_parent(true);
        } else {
            beside.change_parent("plan");
        }
        if during_turn {
            beside.pair.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: side.clone(),
                turn: 1,
                outcome: TurnOutcome::Stopped,
            });
            beside.pair.service.on_harness_readable(&mut beside.pair.log);
        }
        let calls = beside.pair.harness.take_calls();
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "helper"))
        );
        assert!(calls.iter().any(|c| matches!(c, RecordedCall::KilledTree)));
        let helper: String = beside
            .pair
            .db
            .query_row("SELECT state FROM subagents WHERE thread_id=?1", [&side], |r| r.get(0))
            .unwrap();
        assert_eq!(helper, "stopped");
        assert_eq!(beside.mode(), "plan");
        beside.wake();
        assert_eq!(beside.turns(&side), 1);
        let notes = beside.notes(&side);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("more access than its parent"), "{notes:?}");
    }
}

#[test]
fn a_side_turn_a_saved_wait_starts_after_a_restart_is_held_to_the_parent() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.end(&side, 1);
    beside
        .pair
        .db
        .execute(
            "INSERT INTO waits(id,thread_id,kind,spec,what,repeat,next_at,created_at)
             VALUES ('w-example',?1,'time','{\"every\":3600,\"note\":\"Check the build log.\"}','Hourly',1,?2,?3)",
            (&side, unix_now() - 1, unix_now() - 10),
        )
        .unwrap();
    let mut beside = beside.restart();
    let deadline = Instant::now() + Duration::from_secs(3);
    while beside.turns(&side) < 2 {
        assert!(Instant::now() < deadline, "the wait starts a turn");
        beside.wake();
    }
    beside.open_session(2, "full-access");
    beside.pair.harness.take_calls();
    let set = beside.person(json!({"op":"set-mode","thread":parent,"mode":"plan"}));
    assert_eq!(set["reply"], "mode-set", "{set}");
    assert_eq!(beside.mode(), "plan");
    assert!(
        beside
            .pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "aside"))
    );
}

#[test]
fn a_side_goes_back_to_its_own_mode_when_its_parent_allows_it_again() {
    for planning in [false, true] {
        let mut beside = Beside::new("full-access");
        let side = beside.pair.caller.clone();
        beside.end(&side, 1);
        let limit = |beside: &mut Beside, on: bool| {
            if planning {
                beside.plan_parent(on);
            } else {
                beside.change_parent(if on { "plan" } else { "full-access" });
            }
        };
        limit(&mut beside, true);
        assert_eq!(beside.mode(), "plan");
        beside.run_side(2, "plan");
        limit(&mut beside, false);
        assert_eq!(beside.mode(), "plan");
        let read = beside.tool("read_thread", json!({"thread_id":beside.parent}));
        assert_eq!(beside.pair.response(&read)["ok"], true);
        beside.end(&side, 2);
        assert_eq!(beside.mode(), "full-access");
        beside.run_side(3, "full-access");
        assert_eq!(beside.mode(), "full-access");
    }
}

#[test]
fn a_mode_the_person_picks_or_independence_ends_the_way_back() {
    for promote in [false, true] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.end(&side, 1);
        beside.change_parent("plan");
        assert_eq!(beside.mode(), "plan");
        let request = if promote {
            json!({"op":"promote-side","thread":side,"parent":parent})
        } else {
            json!({"op":"set-mode","thread":side,"mode":"plan"})
        };
        let reply = beside.person(request);
        assert_ne!(reply["reply"], "error", "{reply}");
        beside.change_parent("full-access");
        let sent = beside.person(json!({"op":"send","thread":side,"text":"Go on"}));
        assert_eq!(sent["turn"], 2, "{sent}");
        assert_eq!(beside.mode(), "plan");
    }
}

#[test]
fn a_waiting_message_that_names_a_mode_keeps_side_in_it() {
    for promote in [false, true] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.end(&side, 1);
        beside.change_parent("plan");
        beside.run_side(2, "plan");
        beside.pair.harness.set_decline_steer(true);
        let sent = beside.person(json!({"op":"send","thread":side,"mode":"plan","text":"Only plan this"}));
        assert_eq!(sent["reply"], "queued", "{sent}");
        if promote {
            let reply = beside.person(json!({"op":"promote-side","thread":side,"parent":parent}));
            assert_ne!(reply["reply"], "error", "{reply}");
        }
        beside.change_parent("full-access");
        beside.end(&side, 2);
        if promote {
            let pair = &mut beside.pair;
            wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &side, 3);
        } else {
            beside.open_session(3, "plan");
        }
        assert_eq!(beside.prompts(&side).last().unwrap(), "Only plan this");
        assert_eq!(beside.mode(), "plan", "independent {promote}");
    }
}

#[test]
fn a_waiting_message_that_names_less_than_its_independent_side_gets_stays_in_it() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.end(&side, 1);
    beside.change_parent("plan");
    beside.run_side(2, "plan");
    beside.pair.harness.set_decline_steer(true);
    let sent = beside.person(json!({"op":"send","thread":side,"mode":"plan","text":"Only plan this"}));
    assert_eq!(sent["reply"], "queued", "{sent}");
    beside.change_parent("full-access");
    let reply = beside.person(json!({"op":"promote-side","thread":side,"parent":parent}));
    assert_ne!(reply["reply"], "error", "{reply}");
    beside.end(&side, 2);
    beside.open_session(3, "plan");
    assert_eq!(beside.prompts(&side).last().unwrap(), "Only plan this");
    assert_eq!(beside.mode(), "plan");
}

#[test]
fn a_message_the_parent_got_is_not_sent_again_when_its_turn_fails() {
    for state in ["failed", "interrupted"] {
        let mut beside = Beside::new("full-access");
        let parent = beside.parent.clone();
        beside.queue_message();
        beside.end(&parent, 2);
        assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed("Check the dates.")]);
        if state == "failed" {
            beside.pair.harness.push_events([HarnessEvent::PromptFinished {
                thread_id: parent.clone(),
                turn: 3,
                outcome: TurnOutcome::Failed("Out of credit".into()),
            }]);
        } else {
            beside.pair.harness.mark_exited(&parent);
            beside.pair.harness.close_input(&parent);
        }
        beside.pair.service.on_harness_readable(&mut beside.pair.log);
        beside.wake();
        assert_eq!(beside.state(&parent), state);
        let call = beside.say("Check the dates.");
        let again = result(&beside.pair.response(&call));
        assert_eq!(again["delivered"], "already", "{again}");
        assert_eq!(again["state"], state);
        assert!(
            again["note"].as_str().unwrap().contains("send it again in the parent"),
            "{again}"
        );
    }
}

#[test]
fn a_parents_planning_limits_side_after_a_restart() {
    let mut beside = Beside::new("full-access");
    let side = beside.pair.caller.clone();
    beside.end(&side, 1);
    beside.plan_parent(true);
    let mut beside = beside.restart();
    let sent = beside.person(json!({"op":"send","thread":side,"text":"Go on"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(beside.mode(), "plan");
    let wider = beside.person(json!({"op":"send","thread":side,"mode":"full-access","text":"Go on"}));
    assert_eq!(wider["code"], "invalid-mode", "{wider}");
}

#[test]
fn a_queued_message_still_arrives_after_side_is_made_independent_or_archived() {
    for request in [
        json!({"op":"promote-side","thread":"side","parent":"parent"}),
        json!({"op":"archive","thread":"side","archived":true}),
    ] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.queue_message();
        beside.end(&side, 1);
        let mut request = request;
        request["thread"] = json!(side);
        if request["parent"].is_string() {
            request["parent"] = json!(parent);
        }
        let reply = beside.person(request.clone());
        assert_ne!(reply["reply"], "error", "{request} {reply}");
        beside.end(&parent, 2);
        assert_eq!(
            beside.sent_prompts(&parent, 1),
            [beside.attributed("Check the dates.")],
            "{request}"
        );
        assert!(beside.notes(&side).is_empty());
    }
}

#[test]
fn a_queued_message_that_can_no_longer_be_delivered_leaves_a_note_in_side() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.queue_message();
    beside.end(&side, 1);
    beside
        .pair
        .fulcrum
        .state
        .lock()
        .unwrap()
        .root_grants
        .insert(parent.clone());
    beside.end(&parent, 2);
    beside.queue_settles();
    assert!(beside.prompts(&parent).is_empty());
    let notes = beside.notes(&side);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("wasn’t delivered"), "{notes:?}");
}

#[test]
fn a_planning_side_with_full_access_asks_before_it_messages_its_parent() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.pair.harness.take_calls();
    beside.pair.harness.set_planning(&side, true);
    let card = beside.pair.request(&beside.say("Start on chapter four."));
    assert!(beside.prompts(&parent).is_empty());
    assert!(!card["detail"].as_str().unwrap().contains("root"));
    assert_eq!(beside.pair.answer(&card, "once")["reply"], "ok");
    assert_eq!(result(&beside.pair.next())["delivered"], "started");

    let mut beside = Beside::new("full-access");
    let side = beside.pair.caller.clone();
    let call = beside.say("Start on chapter four.");
    assert!(beside.pair.begin(&call).is_none());
    beside.pair.harness.set_planning(&side, true);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let effects = beside.pair.service.on_wake(&mut beside.pair.log);
        assert!(effects.replies.is_empty(), "{:?}", effects.replies.len());
        if effects.broadcasts.iter().any(|b| b.message["event"] == "request") {
            break;
        }
        assert!(Instant::now() < deadline, "missing Request");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn machine_activity_checks_side_deliveries_again_before_stopping_a_parent_turn() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    let inspect = |query: Value| json!({"op":"inspect-activity","request":8,"query":query});
    let preview = inspect(json!({"action":"preview","thread":side}));
    let stop = |token: &Value| inspect(json!({"action":"stop","thread":side,"preview":token}));
    beside.queue_message();
    let queued = beside.person(preview.clone())["report"].clone();
    let id: String = beside
        .pair
        .db
        .query_row("SELECT id FROM queued WHERE state='queued'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        queued["targets"][0]["outgoing"],
        json!([{"thread":parent,"message":id}]),
        "{queued}"
    );
    assert_eq!(beside.queue_states(), ["queued"]);
    beside.end_parent_before_its_next_prompt();
    let stale = beside.person(stop(&queued["preview"]));
    assert_eq!(stale["report"]["view"], "unavailable", "{stale}");
    assert_eq!(beside.state(&parent), "working");
    let pending = beside.person(preview)["report"].clone();
    assert_eq!(
        pending["targets"][0]["outgoing"],
        json!([{"thread":parent,"turn":3}]),
        "{pending}"
    );
    let stopped = beside.person(stop(&pending["preview"]));
    assert_eq!(stopped["report"]["view"], "stopped", "{stopped}");
    assert_eq!(beside.state(&parent), "stopped");
    assert!(beside.prompts(&parent).is_empty());
}

#[test]
fn stop_in_side_withdraws_every_message_it_still_has_queued() {
    for running in [false, true] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.queue_message();
        beside.end(&side, 1);
        if running {
            beside.run_side(2, "full-access");
        }
        assert_eq!(beside.queue_states(), ["queued"]);
        assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok");
        assert_eq!(beside.queue_states(), ["dropped"]);
        if running {
            beside.pair.harness.push_event(HarnessEvent::PromptFinished {
                thread_id: side.clone(),
                turn: 2,
                outcome: TurnOutcome::Stopped,
            });
            beside.pair.service.on_harness_readable(&mut beside.pair.log);
        }
        let sent = beside.person(json!({"op":"send","thread":side,"text":"Never mind, just read it"}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        beside.pair.harness.take_calls();
        beside.end(&parent, 2);
        assert!(beside.prompts(&parent).is_empty(), "{running}");
        assert_eq!(beside.turns(&parent), 2);
        assert!(beside.notes(&side).is_empty());
    }
}

const REFUSE_PARENT_STOP_AND_END: &str =
    "CREATE TRIGGER refuse_end BEFORE UPDATE OF state ON turns WHEN NEW.state='stopped' AND NEW.turn_number=3
     BEGIN SELECT RAISE(ABORT,'full'); END;
     CREATE TRIGGER refuse_stop BEFORE INSERT ON meta WHEN NEW.key GLOB 'stopping_turn:*'
     AND NEW.key='stopping_turn:'||(SELECT id FROM turns WHERE turn_number=3)
     BEGIN SELECT RAISE(ABORT,'full'); END;";

#[test]
fn saving_the_withdrawn_turns_end_releases_side_and_parent_on_the_same_wake() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.record_unprompted_parent_turn(false);
    beside.pair.db.execute_batch(REFUSE_PARENT_STOP_AND_END).unwrap();
    let stop = json!({"op":"stop","thread":side});
    assert_eq!(beside.person(stop.clone())["code"], "storage-error");
    let next = json!({"op":"send","thread":side,"text":"Next"});
    assert_eq!(beside.person(next.clone())["code"], "storage-error");

    beside.pair.db.execute_batch("DROP TRIGGER refuse_end").unwrap();
    beside.pair.service.on_wake(&mut beside.pair.log);
    assert_eq!(beside.state(&parent), "stopped");
    assert_eq!(beside.person(stop)["reply"], "ok");
    assert_eq!(beside.person(next)["reply"], "sent");
    let sent = beside.person(json!({"op":"send","thread":parent,"text":"Next"}));
    assert_eq!(sent["reply"], "sent", "{sent}");
}

#[test]
fn a_side_stop_waits_for_the_withdrawn_parent_turn_to_be_saved() {
    for running in [false, true] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.record_unprompted_parent_turn(running);
        beside.pair.db.execute_batch(REFUSE_PARENT_STOP_AND_END).unwrap();
        let stop = json!({"op":"stop","thread":side});
        for _ in 0..2 {
            let refused = beside.person(stop.clone());
            assert_eq!(refused["code"], "storage-error", "{refused}");
            beside.wake();
        }
        beside.pair.db.execute_batch("DROP TRIGGER refuse_stop").unwrap();
        beside.wake();
        let saved = beside.person(stop);
        assert_eq!(saved["reply"], "ok", "{saved}");
        beside.pair.db.execute_batch("DROP TRIGGER refuse_end").unwrap();
        let path = std::path::Path::new(beside.pair.db.path().unwrap());
        let reopened = Store::open(path, unix_now()).unwrap();
        assert_eq!(reopened.turn_state(&parent, 3).unwrap(), Some(TurnState::Stopped));
        reopened.close().unwrap();
    }
}

#[test]
fn stop_in_side_withdraws_a_message_whose_parent_turn_has_not_been_prompted() {
    for running in [false, true] {
        for write_again in [false, true] {
            let mut beside = Beside::new("full-access");
            let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
            beside.record_unprompted_parent_turn(running);
            assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok");
            assert_eq!(beside.state(&parent), "stopped", "{running} {write_again}");
            if running {
                beside.pair.harness.push_event(HarnessEvent::PromptFinished {
                    thread_id: side.clone(),
                    turn: 2,
                    outcome: TurnOutcome::Stopped,
                });
                beside.pair.service.on_harness_readable(&mut beside.pair.log);
            }
            let turn = if running { 3 } else { 2 };
            if write_again {
                beside.run_side(turn, "full-access");
            }
            assert!(beside.prompts(&parent).is_empty(), "{running} {write_again}");
            assert!(beside.notes(&side).is_empty());
            if !write_again {
                beside.run_side(turn, "full-access");
            }
            let sent = result(&beside.pair.response(&beside.say("Check the dates.")));
            assert_eq!(sent["delivered"], "started", "{sent}");
            assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed("Check the dates.")]);
        }
    }
}

#[test]
fn stop_in_side_lets_what_the_person_queued_in_the_parent_go_on() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.queue_message();
    let waits = beside.person(json!({"op":"send","thread":parent,"text":"Then the index"}));
    assert_eq!(waits["reply"], "queued", "{waits}");
    beside.end(&side, 1);
    beside.end_parent_before_its_next_prompt();
    assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok");
    assert_eq!(beside.sent_prompts(&parent, 1), ["Then the index"]);
}

#[test]
fn stop_on_a_side_turn_leaves_what_another_turn_sent() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.record_unprompted_parent_turn(true);
    assert_eq!(
        beside.person(json!({"op":"stop","thread":side,"turn":2}))["reply"],
        "ok"
    );
    assert_eq!(beside.state(&parent), "stopped");

    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.queue_message();
    beside.end(&side, 1);
    beside.run_side(2, "full-access");
    beside.end(&side, 2);
    beside.run_side(3, "full-access");
    beside.end_parent_before_its_next_prompt();
    assert_eq!(
        beside.person(json!({"op":"stop","thread":side,"turn":2}))["reply"],
        "ok"
    );
    assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed("Check the dates.")]);
}

#[test]
fn a_message_whose_parent_turn_ends_before_its_prompt_leaves_a_note_in_side() {
    for change in [
        "root allowance",
        "planning",
        "planning, closed Side",
        "harness exit",
        "the harness speaks first",
    ] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.queue_message();
        beside.end(&side, 1);
        if change == "planning, closed Side" {
            beside.close_side();
        }
        beside.end_parent_before_its_next_prompt();
        match change {
            "root allowance" => {
                let mut fulcrum = beside.pair.fulcrum.state.lock().unwrap();
                fulcrum.root_grants.insert(parent.clone());
            }
            "harness exit" => {
                beside.pair.harness.mark_exited(&parent);
                beside.pair.harness.close_input(&parent);
            }
            "the harness speaks first" => {
                let pair = &mut beside.pair;
                pair.harness.register_subagent("helper", Some("main"));
                ask_from_task_helper(&mut pair.service, &pair.harness, &mut pair.log, &parent);
                pair.harness.push_event(HarnessEvent::TextChunk {
                    thread_id: parent.clone(),
                    text: "The helper is back.".into(),
                });
                pair.service.on_harness_readable(&mut pair.log);
            }
            _ => beside.plan_parent(true),
        }
        beside.wake();
        assert!(beside.prompts(&parent).is_empty(), "{change}");
        let state: String = beside
            .pair
            .db
            .query_row(
                "SELECT state FROM turns WHERE thread_id=?1 AND turn_number=3",
                [&parent],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(state, "working", "{change}");
        let notes = beside.notes(&side);
        let undelivered = notes.iter().filter(|note| note.contains("wasn’t delivered")).count();
        assert_eq!(undelivered, 1, "{change} {notes:?}");
    }
}

#[test]
fn a_message_written_with_wider_access_is_dropped_with_a_note_when_the_parent_gets_less() {
    for work in ["turn", "subagent", "open session", "closed session", "independent"] {
        for planning in [false, true] {
            let mut beside = Beside::new("full-access");
            let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
            beside.queue_message();
            if work == "subagent" {
                beside.pair.harness.register_subagent("helper", Some("aside"));
                beside.pair.harness.push_event(task_helper(&side, "working"));
                beside.pair.service.on_harness_readable(&mut beside.pair.log);
            }
            if work != "turn" {
                beside.end(&side, 1);
            }
            let closed = matches!(work, "closed session" | "independent");
            if work == "independent" {
                beside.promote();
            } else if closed {
                beside.close_side();
            }
            let limit = |beside: &mut Beside, on: bool| {
                if planning {
                    beside.plan_parent(on);
                } else {
                    beside.change_parent(if on { "plan" } else { "full-access" });
                }
            };
            limit(&mut beside, true);
            beside.wake();
            if !closed {
                assert_eq!(beside.queue_states(), ["dropped"], "{work} {planning}");
                limit(&mut beside, false);
            }
            beside.pair.harness.take_calls();
            beside.end(&parent, 2);
            let deadline = Instant::now() + LIMIT;
            while beside.queue_states() == ["queued"] {
                assert!(Instant::now() < deadline, "{work} {planning}");
                beside.wake();
            }
            assert_eq!(beside.queue_states(), ["dropped"], "{work} {planning}");
            assert!(beside.prompts(&parent).is_empty(), "{work} {planning}");
            let undelivered = beside
                .notes(&side)
                .iter()
                .filter(|note| note.contains("wasn’t delivered"))
                .count();
            assert_eq!(undelivered, 1, "{work} {planning} {:?}", beside.notes(&side));
        }
    }
}

#[test]
fn the_same_words_in_a_new_side_turn_are_a_new_message() {
    for steers in [false, true] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.pair.harness.set_decline_steer(!steers);
        beside.run_parent(2);
        let tell = |beside: &mut Beside| {
            let call = beside.say("Ping");
            if !steers {
                return result(&beside.pair.response(&call));
            }
            if let Some(reply) = beside.pair.begin(&call) {
                return result(&reply);
            }
            let RecordedCall::Steer { steer, .. } = beside.pair.wait_for(|c| matches!(c, RecordedCall::Steer { .. }))
            else {
                unreachable!()
            };
            beside
                .pair
                .harness
                .push_event(HarnessEvent::SteerAnswered { steer, taken: Ok(()) });
            let effects = beside.pair.service.on_harness_readable(&mut beside.pair.log);
            let reply = effects
                .replies
                .into_iter()
                .find(|r| r.peer_id == TOOL)
                .map_or_else(|| beside.pair.next(), |r| r.message);
            result(&reply)
        };
        let delivered = if steers { "steered" } else { "queued" };
        assert_eq!(tell(&mut beside)["delivered"], delivered);
        assert_eq!(tell(&mut beside)["delivered"], "already");
        beside.end(&side, 1);
        beside.run_side(2, "full-access");
        beside
            .pair
            .db
            .execute_batch(
                "UPDATE turns SET created_at=100; UPDATE steers SET created_at=100; UPDATE queued SET created_at=100",
            )
            .unwrap();
        assert_eq!(tell(&mut beside)["delivered"], delivered, "{steers}");
        assert_eq!(tell(&mut beside)["delivered"], "already");
        if !steers {
            beside.end(&side, 2);
            beside.run_side(3, "full-access");
            beside.end(&parent, 2);
            assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed("Ping")]);
            assert_eq!(tell(&mut beside)["delivered"], delivered);
        }
    }
}

#[test]
fn a_parent_that_waits_to_move_still_limits_its_idle_side() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.end(&side, 1);
    beside
        .pair
        .db
        .execute(
            "UPDATE threads SET session_instance='elsewhere',pre_move_harness_name='Elsewhere',pre_move_mode='full-access' WHERE id=?1",
            [&parent],
        )
        .unwrap();
    let set = beside.person(json!({"op":"set-mode","thread":parent,"mode":"plan"}));
    assert_eq!(set["reply"], "mode-set", "{set}");
    assert_eq!(beside.mode(), "plan");
}

#[test]
fn side_work_lever_cannot_compare_stops_when_the_parent_gets_less_access() {
    for unknown in [false, true] {
        let mut beside = Beside::new("full-access");
        let side = beside.pair.caller.clone();
        if unknown {
            beside.pair.harness.set_session_mode("aside", "custom");
        } else {
            beside.pair.harness.register_subagent("helper", Some("aside"));
            beside.pair.harness.push_event(task_helper(&side, "working"));
            beside.pair.service.on_harness_readable(&mut beside.pair.log);
            beside.end(&side, 1);
            beside.pair.harness.forget_session_mode("aside");
        }
        beside.pair.harness.take_calls();
        if unknown {
            beside.wake();
        } else {
            beside.change_parent("ask-first");
        }
        let stopped = if unknown { "aside" } else { "helper" };
        assert!(
            beside
                .pair
                .harness
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == stopped)),
            "{unknown}"
        );
    }
}

#[test]
fn a_message_that_never_became_a_prompt_can_be_sent_again_in_the_same_words() {
    for end in ["the parent plans", "harness exit", "restart"] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.record_unprompted_parent_turn(true);
        match end {
            "the parent plans" => {
                beside.plan_parent(true);
                beside.side_stopped(2);
                beside.plan_parent(false);
                beside.run_side(3, "full-access");
            }
            "harness exit" => {
                beside.pair.harness.mark_exited(&parent);
                beside.pair.harness.close_input(&parent);
                beside.wake();
            }
            _ => {
                beside = beside.restart();
                assert_eq!(beside.state(&side), "interrupted");
                beside.run_side(3, "full-access");
            }
        }
        assert!(beside.prompts(&parent).is_empty(), "{end}");
        let call = beside.say("Check the dates.");
        let mut reply = beside.pair.begin(&call);
        if end != "the parent plans" {
            assert!(reply.is_none(), "{end} {reply:?}");
            let pair = &mut beside.pair;
            pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
            drive_init_and_session(
                &mut pair.service,
                &pair.harness,
                &mut pair.log,
                &parent,
                "main",
                "full-access",
            );
        }
        let sent = reply.take().unwrap_or_else(|| beside.pair.next());
        assert_eq!(result(&sent)["delivered"], "started", "{end} {sent}");
        assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed("Check the dates.")]);
        assert_eq!(result(&beside.pair.response(&call))["delivered"], "already");
    }
}

#[test]
fn stop_in_side_leaves_a_parent_turn_that_has_been_sent_its_message() {
    for running in [false, true] {
        let mut beside = Beside::new("full-access");
        let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
        beside.queue_message();
        if !running {
            beside.end(&side, 1);
        }
        beside.pair.harness.take_calls();
        beside.end(&parent, 2);
        assert_eq!(beside.sent_prompts(&parent, 1), [beside.attributed("Check the dates.")]);
        assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok");
        beside.wake();
        assert_eq!(beside.state(&parent), "working");
        assert!(
            !beside
                .pair
                .harness
                .take_calls()
                .iter()
                .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "main"))
        );
        beside.end(&parent, 3);
        assert_eq!(beside.state(&parent), "done");
    }
}

#[test]
fn stop_in_side_leaves_the_parents_subagents_when_it_withdraws_a_message() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.queue_message();
    beside.end(&side, 1);
    beside.end_parent_before_its_next_prompt();
    beside.pair.harness.register_subagent("helper", Some("main"));
    beside.pair.selected(task_helper(&parent, "working"));
    beside.pair.harness.take_calls();
    assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok");
    assert_eq!(beside.state(&parent), "stopped");
    let calls = beside.pair.harness.take_calls();
    assert!(
        !calls.iter().any(|c| matches!(c, RecordedCall::CancelSession { .. })),
        "{calls:?}"
    );
    let helper: String = beside
        .pair
        .db
        .query_row("SELECT state FROM subagents WHERE thread_id=?1", [&parent], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(helper, "working");
}

#[test]
fn a_side_starts_wherever_an_ordinary_message_is_taken_and_nowhere_else() {
    use crowbar_protocol::lever::InstanceState;
    for (state, code) in [
        (InstanceState::Off, Some("instance-off")),
        (InstanceState::Locked, Some("locked")),
        (InstanceState::NotInstalled, Some("not-installed")),
        (InstanceState::UnsupportedVersion, Some("unsupported-version")),
        (InstanceState::NotSignedIn, None),
        (InstanceState::SignedIn, None),
    ] {
        for instance in ["fake", "agy"] {
            let agy = json!({"id":"agy","kind":"antigravity","name":"Antigravity","program":"fake-harness"});
            let (mut pair, gate) = Pair::during_startup_check("full-access", state, vec![agy]);
            let mut parent = pair.caller.clone();
            if instance == "agy" {
                let start =
                    json!({"op":"send","text":"Appendix","cwd":pair.project,"mode":"ask-first","instance":"agy"});
                parent = person(&mut pair, &start)["thread"].as_str().unwrap().to_owned();
                drive_init_and_session(
                    &mut pair.service,
                    &pair.harness,
                    &mut pair.log,
                    &parent,
                    "appendix",
                    "ask-first",
                );
                wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &parent, 1);
                let deadline = Instant::now() + Duration::from_secs(3);
                let matched = "SELECT project_state='matched' FROM threads WHERE id=?1";
                while !pair.db.query_row(matched, [&parent], |r| r.get::<_, bool>(0)).unwrap() {
                    pair.service.on_wake(&mut pair.log);
                    assert!(Instant::now() < deadline, "the parent did not match its project");
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &parent, 1);
            gate.release();
            catalog::settle_instances(&mut pair.service, &mut pair.log);
            let side = ask_side(&mut pair, &parent, instance);
            let message = person(&mut pair, &json!({"op":"send","thread":parent,"text":"Go on"}));
            for reply in [&side, &message] {
                assert_eq!(reply["reply"] == "sent", code.is_none(), "{instance} {state:?} {reply}");
                assert_eq!(reply["code"].as_str(), code, "{instance} {state:?} {reply}");
            }
            let sides: i64 = pair
                .db
                .query_row("SELECT count(*) FROM thread_sides", [], |r| r.get(0))
                .unwrap();
            assert_eq!(sides == 1, code.is_none(), "{instance} {state:?}");
        }
    }
}

#[test]
fn a_side_made_independent_keeps_its_own_mode_as_far_as_its_parent_allows_then() {
    for (then, kept) in [
        ("full-access", "full-access"),
        ("ask-first", "ask-first"),
        ("plan", "plan"),
    ] {
        for working in [false, true] {
            let mut beside = Beside::new("full-access");
            let side = beside.pair.caller.clone();
            beside.end(&side, 1);
            beside.change_parent("plan");
            if working {
                beside.run_side(2, "plan");
            }
            beside.change_parent(then);
            beside.promote();
            if working {
                assert_eq!(beside.state(&side), "working");
                assert_eq!(beside.mode(), "plan");
                beside.end(&side, 2);
            }
            assert_eq!(beside.mode(), kept, "{then} {working}");
            beside.change_parent("full-access");
            beside.wake();
            assert_eq!(beside.mode(), kept, "{then} {working}");
        }
    }
}

#[test]
fn a_mode_the_side_session_reports_ends_the_way_back() {
    for independent in [false, true] {
        for (reported, kept) in [("ask-first", "plan"), ("plan", "full-access")] {
            let mut beside = Beside::new("full-access");
            let side = beside.pair.caller.clone();
            beside.end(&side, 1);
            beside.change_parent("plan");
            beside.run_side(2, "plan");
            beside.change_parent("full-access");
            if independent {
                beside.promote();
            }
            beside.side_reports(reported);
            beside.side_reports("plan");
            beside.end(&side, 2);
            assert_eq!(beside.mode(), kept, "{independent} {reported}");
            beside.run_side(3, kept);
            beside.end(&side, 3);
            beside.wake();
            assert_eq!(beside.mode(), kept, "{independent} {reported}");
        }
    }
}

#[test]
fn a_mode_beyond_the_parents_that_the_side_session_reports_never_becomes_its_own() {
    for own in ["plan", "ask-first"] {
        let mut beside = Beside::new("full-access");
        let side = beside.pair.caller.clone();
        beside.end(&side, 1);
        beside.set_mode(&side, own);
        beside.change_parent("plan");
        beside.run_side(2, "plan");
        beside.side_reports("full-access");
        beside.side_stopped(2);
        assert_eq!(beside.mode(), "plan");
        beside.change_parent("full-access");
        assert_eq!(beside.mode(), own);
    }
}

#[test]
fn a_side_made_independent_takes_messages_as_soon_as_it_has_its_own_mode_back() {
    for working in [false, true] {
        let mut beside = Beside::new("full-access");
        let side = beside.pair.caller.clone();
        beside.end(&side, 1);
        beside.change_parent("ask-first");
        beside.run_side(2, "ask-first");
        beside.change_parent("full-access");
        if working {
            beside.promote();
            beside.end(&side, 2);
        } else {
            beside.end(&side, 2);
            beside.promote();
        }
        assert_eq!(beside.mode(), "full-access");
        let reply = beside.message_from_parent(2);
        assert_eq!(result(&reply)["delivered"], "started", "{working} {reply}");
    }
}

#[test]
fn a_side_gets_its_own_mode_back_once_its_subagent_has_finished() {
    for independent in [false, true] {
        let mut beside = Beside::new("full-access");
        let side = beside.pair.caller.clone();
        beside.end(&side, 1);
        beside.change_parent("ask-first");
        beside.run_side(2, "ask-first");
        beside.pair.harness.register_subagent("helper", Some("aside"));
        beside.pair.harness.push_event(task_helper(&side, "working"));
        beside.pair.service.on_harness_readable(&mut beside.pair.log);
        beside.change_parent("full-access");
        beside.pair.harness.take_calls();
        beside.end(&side, 2);
        if independent {
            beside.promote();
        }
        beside.wake();
        assert_eq!(beside.mode(), "ask-first");
        let calls = beside.pair.harness.take_calls();
        assert!(
            !calls.iter().any(|c| matches!(
                c,
                RecordedCall::Stopped | RecordedCall::KilledTree | RecordedCall::CancelSession { .. }
            )),
            "{calls:?}"
        );
        beside.pair.harness.push_event(task_helper(&side, "done"));
        beside.pair.service.on_harness_readable(&mut beside.pair.log);
        beside.wake();
        assert_eq!(beside.mode(), "full-access");
        if !independent {
            beside.promote();
        }
        let reply = beside.message_from_parent(2);
        assert_eq!(result(&reply)["delivered"], "started", "{independent} {reply}");
    }
}

const MODES: [&str; 5] = ["plan", "ask-first", "accept-edits", "auto", "full-access"];

#[derive(Clone, Debug)]
enum Change {
    ParentMode(&'static str),
    ParentPlans(bool),
    ParentMoves(bool),
    SideMode(&'static str),
    SideTurn(bool),
    SideReports(&'static str),
}

fn change() -> impl Strategy<Value = Change> {
    let mode = || prop::sample::select(MODES.to_vec());
    prop_oneof![
        3 => mode().prop_map(Change::ParentMode),
        2 => any::<bool>().prop_map(Change::ParentPlans),
        2 => any::<bool>().prop_map(Change::ParentMoves),
        1 => mode().prop_map(Change::SideMode),
        3 => any::<bool>().prop_map(Change::SideTurn),
        2 => mode().prop_map(Change::SideReports),
    ]
}

fn covers(ceiling: &str, mode: &str) -> bool {
    mode == ceiling || mode == "plan" || ceiling == "full-access" || mode == "ask-first" && ceiling != "plan"
}

fn limited<'a>(own: &'a str, ceiling: &'a str) -> &'a str {
    if covers(ceiling, own) {
        own
    } else if covers(own, ceiling) {
        ceiling
    } else {
        "ask-first"
    }
}

struct Watched {
    beside: Beside,
    own: &'static str,
    working: String,
    plans: bool,
    before_move: String,
    turn: u64,
}

impl Watched {
    fn new() -> Self {
        let mut beside = Beside::from_pair(
            Pair::on_harness(HarnessKind::ClaudeCode, "full-access", true, None),
            "full-access",
            true,
        );
        let side = beside.pair.caller.clone();
        beside.end(&side, 1);
        let mut watched = Self {
            beside,
            own: "full-access",
            working: String::new(),
            plans: false,
            before_move: String::new(),
            turn: 1,
        };
        watched.offer_moves();
        watched
    }

    fn offer_moves(&mut self) {
        let parent = self.beside.parent.clone();
        let request = json!({"op":"set-model","thread":parent,"instance":"other","model":"beta"});
        let pair = &mut self.beside.pair;
        pair.selected(HarnessEvent::CatalogUpdated {
            thread_id: parent.clone(),
            catalog: Some(ModelCatalog {
                default_model: None,
                ..one_model_catalog("alpha")
            }),
            current_model: None,
            current_mode: None,
            effort_changed: false,
        });
        let early = pair
            .service
            .handle_request(SURFACE, false, false, &request, &mut pair.log)
            .reply;
        assert!(early.is_none(), "{early:?}");
        pair.wait_for(|c| matches!(c, RecordedCall::Spawn { .. }));
        pair.selected(HarnessEvent::Initialized);
        pair.wait_for(|c| matches!(c, RecordedCall::ProbeModels { .. }));
        let moved = pair.catalog_for(SURFACE, "beta", &["plan", "ask-first"]);
        assert_eq!(moved["reply"], "model-set", "{moved}");
        self.change(&Change::ParentMoves(false));
        assert!(!self.moves());
    }

    fn moves(&self) -> bool {
        self.beside
            .pair
            .db
            .query_row(
                "SELECT harness_instance<>session_instance FROM threads WHERE id=?1",
                [&self.beside.parent],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn works(&self) -> bool {
        self.beside.state(&self.beside.pair.caller) == "working"
    }

    fn allowed(&self) -> String {
        let chosen = self.beside.mode_of(&self.beside.parent);
        if self.plans {
            "plan".to_owned()
        } else if self.moves() && !covers(&self.before_move, &chosen) {
            self.before_move.clone()
        } else {
            chosen
        }
    }

    fn change(&mut self, change: &Change) {
        let (side, parent) = (self.beside.pair.caller.clone(), self.beside.parent.clone());
        match change {
            Change::ParentMode(mode) => {
                self.beside.set_mode(&parent, mode);
            }
            Change::ParentPlans(on) => {
                self.beside.plan_parent(*on);
                self.plans = *on;
            }
            Change::ParentMoves(away) if self.moves() != *away => {
                let (instance, model) = if *away { ("other", "beta") } else { ("fake", "alpha") };
                self.before_move = self.beside.mode_of(&parent);
                let moved = self
                    .beside
                    .person(json!({"op":"set-model","thread":parent,"instance":instance,"model":model}));
                assert_eq!(moved["reply"], "model-set", "{moved}");
                assert_eq!(self.moves(), *away);
            }
            Change::SideMode(mode) if !self.works() => {
                let fits = covers(&self.allowed(), mode);
                let reply = self.beside.set_mode(&side, mode);
                assert_eq!(reply["reply"] == "mode-set", fits, "{reply}");
                if fits {
                    self.own = mode;
                }
            }
            Change::SideTurn(true) if !self.works() => {
                self.turn += 1;
                self.working = self.beside.mode();
                self.beside.run_side(self.turn, &self.working);
            }
            Change::SideReports(mode) if self.works() => {
                if self.beside.mode() != *mode && covers(&self.allowed(), mode) {
                    self.own = mode;
                }
                (*mode).clone_into(&mut self.working);
                self.beside.side_reports(mode);
            }
            Change::SideTurn(false) if self.works() => self.beside.end(&side, self.turn),
            _ => {}
        }
        let stopped = self
            .beside
            .pair
            .harness
            .take_calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "aside"));
        if stopped && self.works() {
            self.beside.side_stopped(self.turn);
        }
    }

    fn check(&self) {
        let allowed = self.allowed();
        if !self.works() {
            assert_eq!(
                self.beside.mode(),
                limited(self.own, &allowed),
                "{} {allowed}",
                self.own
            );
            return;
        }
        assert!(
            covers(&allowed, &self.working) && covers(&allowed, &self.beside.mode()),
            "{} {allowed}",
            self.working
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, max_shrink_iters: 40, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn a_side_always_has_its_own_mode_as_far_as_its_parent_allows(changes in prop::collection::vec(change(), 1..24)) {
        let mut watched = Watched::new();
        watched.check();
        for change in &changes {
            watched.change(change);
            watched.check();
        }
        let kept = limited(watched.own, &watched.allowed()).to_owned();
        watched.beside.promote();
        watched.change(&Change::SideTurn(false));
        watched.change(&Change::ParentPlans(false));
        watched.change(&Change::ParentMoves(false));
        watched.change(&Change::ParentMode("full-access"));
        prop_assert_eq!(watched.beside.mode(), kept);
        if watched.beside.state(&watched.beside.pair.caller) == "done" {
            let reply = watched.beside.message_from_parent(2);
            prop_assert_eq!(&reply["ok"], true, "{}", reply);
            prop_assert_eq!(&result(&reply)["delivered"], "started");
        }
    }
}

#[test]
fn a_send_keeps_the_promoted_sides_existing_auto_mode_on_its_own_instance() {
    let mut watched = Watched::new();
    watched.change(&Change::ParentMode("auto"));
    assert_eq!(watched.beside.mode(), "auto");
    watched.beside.promote();
    watched.change(&Change::ParentMode("full-access"));
    assert_eq!(watched.beside.mode(), "auto");
    let reply = watched.beside.message_from_parent(2);
    assert_eq!(result(&reply)["delivered"], "started", "{reply}");
    assert_eq!(watched.beside.mode(), "auto");
}

#[test]
fn a_wider_mode_chosen_for_a_move_gives_side_nothing_until_the_parent_has_moved() {
    let mut watched = Watched::new();
    for (change, side) in [
        (Change::ParentMode("plan"), "plan"),
        (Change::ParentMoves(true), "plan"),
        (Change::ParentMode("ask-first"), "plan"),
        (Change::ParentMoves(false), "plan"),
        (Change::ParentMode("ask-first"), "ask-first"),
    ] {
        watched.change(&change);
        watched.check();
        assert_eq!(watched.beside.mode(), side, "{change:?}");
    }
}

#[test]
fn auto_parent_that_tightens_stops_its_side() {
    let mut beside = Beside::new("auto");
    beside.pair.harness.take_calls();
    beside.run_parent(2);
    beside.change_parent("plan");
    let calls = beside.pair.harness.take_calls();
    let cancelled = calls
        .iter()
        .any(|c| matches!(c, RecordedCall::CancelSession { session_id } if session_id == "aside"));
    let parent = beside.parent.clone();
    let shown = beside.person(json!({"op":"resume","thread":parent}))["mode"].clone();
    assert!(
        cancelled && shown == "plan",
        "side cancelled={cancelled} parent shown as {shown} side mode={}",
        beside.mode()
    );
}

#[test]
fn machine_activity_stop_cancels_an_attached_message_during_its_folder_check() {
    let mut beside = Beside::new("full-access");
    let (side, parent) = (beside.pair.caller.clone(), beside.parent.clone());
    beside.end(&side, 1);
    beside.run_parent(2);
    let inspect = |query: Value| json!({"op":"inspect-activity","request":8,"query":query});
    let before = beside.person(inspect(json!({"action":"preview","thread":parent})))["report"].clone();
    let pair = &mut beside.pair;
    let send = json!({"op":"send","thread":side,"text":"Check another page"});
    let pending = pair.service.handle_request(4, true, false, &send, &mut pair.log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    let stale = beside.person(inspect(
        json!({"action":"stop","thread":parent,"preview":before["preview"]}),
    ));
    assert_eq!(stale["report"]["view"], "unavailable", "{stale}");
    let preview = beside.person(inspect(json!({"action":"preview","thread":parent})))["report"].clone();
    assert_eq!(preview["targets"][1]["thread"], side, "{preview}");
    assert_eq!(preview["targets"][1]["pending"], json!([{"kind":"message"}]));
    assert!(!preview.to_string().contains("Check another page"));
    let pair = &mut beside.pair;
    pair.service.on_peer_gone(4);
    assert!(
        pair.service
            .handle_request(6, true, false, &send, &mut pair.log)
            .reply
            .is_none()
    );
    let stale = beside.person(inspect(
        json!({"action":"stop","thread":parent,"preview":preview["preview"]}),
    ));
    assert_eq!(stale["report"]["view"], "unavailable", "{stale}");
    let preview = beside.person(inspect(json!({"action":"preview","thread":parent})))["report"].clone();
    let stopped = beside.person(inspect(
        json!({"action":"stop","thread":parent,"preview":preview["preview"]}),
    ));
    assert_eq!(stopped["report"]["view"], "stopped", "{stopped}");
    let pair = &mut beside.pair;
    let replies = pair.service.take_peer_replies();
    assert!(
        replies.iter().any(|r| r.peer_id == 6 && r.message["code"] == "refused"),
        "{preview}"
    );
    beside.wake();
    assert_eq!(latest_author(&beside.pair.db, &side), (1, true));
}

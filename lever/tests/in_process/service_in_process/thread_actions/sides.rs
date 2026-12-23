use super::*;

const SURFACE: u64 = 5;
const REFUSED: &str =
    "Side can’t give tasks, reviews or research to other threads or launch one. Ask for that in the parent thread.";

struct Beside {
    pair: Pair,
    parent: String,
    other: String,
}

impl Beside {
    fn new(mode: &str) -> Self {
        Self::open(mode, true)
    }

    fn open(mode: &str, in_project: bool) -> Self {
        let mut pair = Pair::new(mode);
        let parent = pair.caller.clone();
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, &parent, 1);
        if !in_project {
            pair.db
                .execute("UPDATE threads SET project_id=NULL,project_state='pending'", [])
                .unwrap();
        }
        let project: Option<String> = pair
            .db
            .query_row("SELECT project_id FROM threads WHERE id=?1", [&parent], |r| r.get(0))
            .unwrap();
        let ask = json!({"op":"ask-side","draft_key":format!("{:032x}", 1),"text":"What is left?","source":{
            "thread":parent,"cwd":pair.project,"project":project,"instance":"fake","model":"","effort":""}});
        let reply = pair
            .service
            .handle_request(SURFACE, false, false, &ask, &mut pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut pair.service, &mut pair.log, SURFACE));
        assert_eq!(reply["reply"], "sent", "{reply}");
        let side = reply["thread"].as_str().unwrap().to_owned();
        let other = std::mem::replace(&mut pair.target, parent.clone());
        let mut beside = Self { pair, parent, other };
        beside.pair.caller = side;
        beside.settle(1, "aside", mode);
        beside
    }

    fn settle(&mut self, turn: u64, session: &str, mode: &str) {
        let pair = &mut self.pair;
        let side = pair.caller.clone();
        if turn == 1 {
            drive_init_and_session(&mut pair.service, &pair.harness, &mut pair.log, &side, session, mode);
        }
        wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &side, turn);
        self.act_as(&side);
    }

    fn act_as(&mut self, thread: &str) {
        let pair = &mut self.pair;
        let _ = std::fs::remove_dir_all(pair._dir.0.join("simulated-groups"));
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
        self.pair
            .service
            .handle_request(SURFACE, false, false, &request, &mut self.pair.log)
            .reply
            .unwrap_or_else(|| project_reply(&mut self.pair.service, &mut self.pair.log, SURFACE))
    }

    fn run_parent(&mut self, turn: u64) {
        let parent = self.parent.clone();
        let sent = self.person(json!({"op":"send","thread":parent,"text":"Keep writing"}));
        assert_eq!(sent["turn"], turn, "{sent}");
        let pair = &mut self.pair;
        wait_for_project_prompt(&mut pair.service, &pair.harness, &mut pair.log, &parent, turn);
        pair.harness.take_calls();
    }

    fn end(&mut self, thread: &str, turn: u64) {
        let pair = &mut self.pair;
        finish_turn(&mut pair.service, &pair.harness, &mut pair.log, thread, turn);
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

    fn mode(&self) -> String {
        self.pair
            .db
            .query_row("SELECT mode FROM threads WHERE id=?1", [&self.pair.caller], |r| {
                r.get(0)
            })
            .unwrap()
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

    fn change_parent(&mut self, mode: &str) {
        self.pair.harness.set_session_mode("main", mode);
        self.pair.harness.push_event(HarnessEvent::CatalogUpdated {
            thread_id: self.parent.clone(),
            catalog: None,
            current_model: None,
            current_mode: Some(mode.into()),
            effort_changed: false,
        });
        self.pair.service.on_harness_readable(&mut self.pair.log);
    }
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
        assert_eq!(beside.prompts(&parent), [beside.attributed("Don’t start on anything.")]);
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
    for end in ["done", "stop", "restart"] {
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
            "stop" => assert_eq!(beside.person(json!({"op":"stop","thread":side}))["reply"], "ok"),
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
        assert_eq!(beside.prompts(&parent), expected, "{end}");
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
    assert_eq!(beside.prompts(&other), ["Check it"]);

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
        "review_targets",
        "delegate",
        "task_result",
        "cancel_task",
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
    for request in [
        json!({"op":"launch-thread","plain_talk":true,"message":"Go","request_id":"one"}),
        json!({"op":"review","thread":side,"turn":1,"key":"k","instance":"fake","model":"m","effort":"high","brief":"b"}),
        json!({"op":"research","thread":side,"turn":1,"key":"k","instance":"fake","model":"m","effort":"high","brief":"b"}),
        json!({"op":"send","text":"New thread"}),
        json!({"op":"review-targets","thread":side}),
    ] {
        let reply = beside
            .pair
            .service
            .handle_request_from(8, true, false, Some(beside.pair.peer), &request, &mut beside.pair.log)
            .reply
            .unwrap();
        assert_eq!(reply["message"], REFUSED, "{request} {reply}");
    }
    let by_person = beside.person(json!({"op":"review-targets","thread":side}));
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
    beside
        .pair
        .db
        .execute("UPDATE threads SET mode='ask-first' WHERE id=?1", [&beside.parent])
        .unwrap();
    let sent = beside.person(json!({"op":"send","thread":side,"text":"Go on"}));
    assert_eq!(sent["turn"], 2, "{sent}");
    assert_eq!(beside.mode(), "ask-first");
    beside.pair.wait_for(
        |c| matches!(c, RecordedCall::SetSessionMode { session_id, mode, .. } if session_id == "aside" && mode == "ask-first"),
    );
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
            detail.contains(&beside.parent) && detail.ends_with("Stop at chapter three."),
            "{detail}"
        );
        assert_eq!(beside.pair.answer(&card, "once")["reply"], "ok");
        assert_eq!(result(&beside.pair.next())["delivered"], "started", "{mode}");
        let parent = beside.parent.clone();
        assert_eq!(beside.prompts(&parent), [beside.attributed("Stop at chapter three.")]);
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

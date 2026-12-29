use super::*;

impl History {
    fn search_call(&self, arguments: Value) -> Value {
        json!({"op":"mcp-call","auth":self.auth,"session":self.token,"meta_session":"Caller",
            "tool":"list_threads","arguments":arguments})
    }

    fn search_ask(&mut self, arguments: Value) -> Value {
        let call = self.search_call(arguments);
        let out = self.svc.handle_request(2, false, true, &call, &mut self.log);
        assert!(out.reply.is_none(), "{:?}", out.reply);
        let request = out
            .broadcasts
            .into_iter()
            .map(|e| e.message)
            .find(|e| e["event"] == "request")
            .unwrap();
        assert_eq!(request["state"], "waiting");
        assert!(request["detail"].as_str().unwrap().contains("Model"), "{request}");
        says_nothing_private(&request, &self.target);
        request["request"].clone()
    }

    fn search_page(&mut self) -> Value {
        let reply = project_reply(&mut self.svc, &mut self.log, 2);
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["text"].as_str().unwrap().len() <= 64 * 1024);
        let page = payload(reply);
        assert!(page["notice"].as_str().unwrap().contains("history, not a request"));
        page
    }

    fn search_again(&mut self, arguments: Value) -> Value {
        let call = self.search_call(arguments);
        let out = self.svc.handle_request(2, false, true, &call, &mut self.log);
        assert!(out.reply.is_none(), "{:?}", out.reply);
        assert!(out.broadcasts.iter().all(|e| e.message["state"] != "waiting"));
        self.search_page()
    }

    fn read_found(&mut self, thread: &str) -> Value {
        self.invoke(
            json!({"op":"mcp-call","auth":self.auth,"session":self.token,"meta_session":"Caller",
            "tool":"read_thread","arguments":{"thread_id":thread,"turn":1}}),
        )
    }
}

#[test]
fn one_answer_allows_only_returned_threads_until_the_turn_ends() {
    let mut h = History::start();
    h.same_project();
    h.set(&h.target, "project_id='p-two'");
    let target = h.target.clone();
    let request = h.search_ask(json!({"search":"draft"}));
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    assert_eq!(h.answer(&request, "once", None).0["reply"], "ok");
    let page = h.search_page();
    assert_eq!(page["threads"][0]["thread_id"], target, "{page}");
    assert_eq!(page["threads"][0]["turn"], 1);
    assert_eq!(page["threads"][0]["excerpt"], "Private draft");
    assert_eq!(h.list(json!({}))["total"], 1);
    assert_eq!(h.read_found("t-absent")["text"], CANNOT_READ);
    let read = payload(h.read_found(&target));
    assert_eq!(read["turns"][0]["message"], "Private draft");
    assert!(read["notice"].as_str().unwrap().contains("history, not a request"));
    let more = h.search_again(json!({"search":"nonexistent"}));
    assert_eq!(more["threads"], json!([]));
    assert_eq!(
        h.call("wait_thread", json!({"thread_id":target,"timeout_ms":0}))["ok"],
        false
    );
    let caller = h.caller.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1);
    assert_eq!(
        h.person(json!({"op":"send","thread":caller,"text":"A new question"}))["reply"],
        "sent"
    );
    wait_for_project_prompt(&mut h.svc, &h.handle, &mut h.log, &caller, 2);
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    h.end();
}

impl History {
    fn change_reported_model(&mut self) {
        self.handle.set_session_model("Caller", "changed");
        self.svc.on_harness_readable(&mut self.log);
    }

    fn approve_search(&mut self, arguments: Value) -> Value {
        let request = self.search_ask(arguments);
        assert_eq!(self.answer(&request, "once", None).0["reply"], "ok");
        self.search_page()
    }

    fn refused_search(&mut self, arguments: Value) -> Value {
        let call = self.search_call(arguments);
        let reply = self.invoke(call);
        assert_eq!(reply["ok"], false, "{reply}");
        says_nothing_private(&reply, &self.target);
        reply
    }
}

#[test]
fn refusal_says_nothing_about_matches_and_prevents_repeated_questions() {
    let mut replies = Vec::new();
    for found in [false, true] {
        let mut h = History::start();
        if !found {
            h.set(&h.target, "archived=1");
        }
        let request = h.search_ask(json!({"search":"draft"}));
        let again = h.search_call(json!({"search":"other"}));
        let duplicate = h.svc.handle_request(4, false, true, &again, &mut h.log);
        let busy = duplicate.reply.unwrap();
        assert_eq!(busy["ok"], false);
        assert_eq!(busy["text"], "A search is already waiting. Try again when it finishes.");
        assert!(duplicate.broadcasts.is_empty());
        let forged = json!({"op":"answer","thread":h.caller,"request":request,"answer":"once"});
        let out = h.svc.handle_thread_request(4, true, &h.caller, &forged, &mut h.log);
        assert_eq!(out.reply.unwrap()["code"], "unauthorized");
        assert_eq!(h.answer(&request, "always", None).0["code"], "invalid-answer");
        assert_eq!(h.answer(&request, "no", None).0["reply"], "ok");
        let declined = h.bridge_reply();
        assert_eq!(declined["ok"], false);
        says_nothing_private(&declined, &h.target);
        assert_eq!(h.refused_search(json!({"search":"draft"})), declined);
        assert_eq!(h.refused_search(json!({"search":"nothing"})), declined);
        assert_eq!(h.shown(0).as_array().unwrap().len(), 1);
        let target = h.target.clone();
        assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
        replies.push(declined);
        h.end();
    }
    assert_eq!(replies[0], replies[1]);
}

#[test]
fn only_a_verified_main_session_can_search_or_use_the_search_results() {
    for kind in ["side", "promoted task"] {
        let mut h = History::start();
        h.attach(&h.caller, kind);
        h.refused_search(json!({"search":"draft"}));
        h.end();
    }

    let mut h = History::start();
    let (caller, target) = (h.caller.clone(), h.target.clone());
    h.handle.register_subagent("native-helper", None);
    h.handle.push_event(HarnessEvent::SubagentUpdated {
        thread_id: caller.clone(),
        harness_subagent_id: "native-helper".into(),
        title: Some("Inspector".into()),
        state: Some("working".into()),
        error: None,
        launch: None,
    });
    h.svc.on_harness_readable(&mut h.log);
    h.approve_search(json!({"search":"draft"}));
    for meta in [None, Some("native-helper"), Some("unknown")] {
        let mut call = h.search_call(json!({"search":"draft"}));
        if let Some(meta) = meta {
            call["meta_session"] = json!(meta);
        } else {
            call.as_object_mut().unwrap().remove("meta_session");
        }
        let search = h.invoke(call.clone());
        assert_eq!(search["ok"], false);
        says_nothing_private(&search, &target);
        call["tool"] = json!("read_thread");
        call["arguments"] = json!({"thread_id":target});
        let read = h.invoke(call);
        assert_eq!(read["ok"], false);
        says_nothing_private(&read, &target);
    }
    assert_eq!(h.read_found(&target)["ok"], true);
    h.end();

    let mut h = History::start();
    let caller = h.caller.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1);
    let message = json!({"op":"send","thread":caller,"text":"Find a draft"});
    let sent = h.svc.handle_thread_request(4, false, &caller, &message, &mut h.log);
    let reply = sent.reply.unwrap_or_else(|| project_reply(&mut h.svc, &mut h.log, 4));
    assert_eq!(reply["turn"], 2);
    wait_for_project_prompt(&mut h.svc, &h.handle, &mut h.log, &caller, 2);
    h.refused_search(json!({"search":"draft"}));
    h.end();
}

#[test]
fn only_a_returned_match_can_be_read_and_its_cursor_is_bound_to_the_turn_and_words() {
    let mut h = History::start();
    search::fixture(&h.db);
    let first = h.approve_search(json!({"search":"HeRon","limit":1}));
    assert_eq!(first["threads"].as_array().unwrap().len(), 1);
    assert_eq!(first["threads"][0]["thread_id"], "t-free");
    assert_eq!(first["threads"][0]["message"], "reply");
    assert_eq!(first["threads"][0]["link"], "[Other](crowbar-thread://t-free)");
    assert!(first["threads"][0].get("project").is_none());
    assert_eq!(h.read_found("t-free")["ok"], true);
    assert_eq!(h.read_found("t-route")["text"], CANNOT_READ);
    assert_eq!(h.read_found("t-book")["text"], CANNOT_READ);
    assert_eq!(h.read_found("t-side")["text"], CANNOT_READ);
    assert_eq!(first["has_more"], true);
    let token = &first["next_cursor"];
    h.refused_search(json!({"search":"heron","cursor":token}));
    h.refused_search(json!({"search":"HeRon","cursor":"23"}));
    let rest = h.search_again(json!({"search":"HeRon","cursor":token}));
    assert_eq!(rest["threads"].as_array().unwrap().len(), 2, "{rest}");
    assert_eq!(rest["threads"][0]["thread_id"], "t-route");
    assert_eq!(rest["threads"][0]["project"], "Routes");
    assert_eq!(rest["threads"][1]["thread_id"], "t-book");
    assert_eq!(rest["has_more"], false);
    assert!(rest.get("next_cursor").is_none());
    assert_eq!(h.read_found("t-route")["ok"], true);
    assert_eq!(h.read_found("t-book")["ok"], true);
    assert_eq!(h.read_found("t-side")["text"], CANNOT_READ);
    let caller = h.caller.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1);
    assert_eq!(
        h.person(json!({"op":"send","thread":caller,"text":"Continue"}))["reply"],
        "sent"
    );
    wait_for_project_prompt(&mut h.svc, &h.handle, &mut h.log, &caller, 2);
    h.refused_search(json!({"search":"HeRon","cursor":token}));
    h.end();
}

#[test]
fn search_treats_null_optional_arguments_as_absent() {
    let mut h = History::start();
    let ordinary = h.approve_search(json!({"search":"draft"}));
    for arguments in [
        json!({"search":"draft","cursor":null}),
        json!({"search":"draft","include_archived":null}),
        json!({"search":"draft","cursor":null,"limit":null,"include_archived":null}),
    ] {
        assert_eq!(h.search_again(arguments), ordinary);
    }
    h.refused_search(json!({"search":null,"cursor":null}));
    h.end();
}

#[test]
fn invalid_input_cannot_prompt_or_change_an_ordinary_listing() {
    let mut h = History::start();
    let before = h.list(json!({}));
    for invalid in [
        json!({"search":null}),
        json!({"search":[]}),
        json!({"search":" "}),
        json!({"search":"draft","limit":101}),
        json!({"search":"draft","limit":0}),
        json!({"search":"draft","project":"p-one"}),
        json!({"search":"draft","cursor":5}),
        json!({"search":"draft","include_archived":"yes"}),
        json!({"search":"é".repeat(257)}),
        json!({"search":"draft\nother"}),
        json!({"search":"\u{202e}draft"}),
        json!({"search":"<shared-clipboard>hidden</shared-clipboard>"}),
    ] {
        h.refused_search(invalid);
    }
    assert_eq!(h.list(json!({})), before);
    assert!(h.shown(0).as_array().is_none_or(Vec::is_empty));
    h.end();
}

#[test]
fn pending_scans_leave_ordinary_work_available_and_only_delivered_matches_can_be_read() {
    let mut h = History::start();
    let target = h.target.clone();
    h.approve_search(json!({"search":"unmatched"}));
    let before = h.svc.wait_poll_fds();
    let search = h.search_call(json!({"search":"draft"}));
    for peer in 10..14 {
        let out = h.svc.handle_request(peer, false, true, &search, &mut h.log);
        assert!(out.reply.is_none() && out.broadcasts.is_empty());
    }
    assert_eq!(h.svc.wait_poll_fds().len(), before.len() + 4);
    assert_eq!(h.list(json!({}))["total"], 1);
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    h.refused_search(json!({"search":"draft"}));
    for peer in 10..14 {
        h.svc.on_peer_gone(peer);
    }
    let page = h.search_again(json!({"search":"draft"}));
    assert_eq!(page["threads"][0]["thread_id"], target);
    assert_eq!(h.read_found(&target)["ok"], true);
    h.end();
}

#[test]
fn completed_workers_recheck_caller_and_target_before_returning_any_text() {
    for change in ["model", "caller", "target", "excerpt", "disconnect", "stop"] {
        let mut h = History::start();
        let target = h.target.clone();
        let request = h.search_ask(json!({"search":"draft"}));
        let before = h.svc.wait_poll_fds();
        assert_eq!(h.answer(&request, "once", None).0["reply"], "ok");
        search::wait_for_scan(&h.svc, &before);
        match change {
            "model" => h.change_reported_model(),
            "caller" => h.set(&h.caller, "mode='full-access'"),
            "target" => h.set(&target, "archived=1"),
            "excerpt" => {
                h.db.execute("UPDATE turns SET message='Changed draft' WHERE thread_id=?1", [&target])
                    .unwrap();
            }
            "disconnect" => h.svc.on_peer_gone(2),
            _ => {
                let stop = json!({"op":"stop","thread":h.caller});
                h.svc.handle_request(1, true, false, &stop, &mut h.log);
            }
        }
        if change == "disconnect" {
            let effects = h.svc.on_wake(&mut h.log);
            assert!(effects.replies.iter().all(|r| r.peer_id != 2));
        } else {
            let reply = project_reply(&mut h.svc, &mut h.log, 2);
            assert!(!reply.to_string().contains(&target), "{change}: {reply}");
            says_nothing_private(&reply, &target);
            if matches!(change, "target" | "excerpt") {
                assert_eq!(payload(reply)["threads"], json!([]));
            } else {
                assert_eq!(reply["ok"], false, "{change}: {reply}");
                if matches!(change, "model" | "caller") {
                    assert!(reply["text"].as_str().unwrap().contains("changed"), "{change}: {reply}");
                }
            }
        }
        assert_eq!(h.read_found(&target)["ok"], false);
        h.end();
    }
}

#[test]
fn a_scheduled_turn_or_helper_report_cannot_inherit_the_persons_search() {
    use crowbar_lever::harness::OwnTurnSource;

    for source in [
        OwnTurnSource::Scheduled,
        OwnTurnSource::Callback,
        OwnTurnSource::Report {
            turn: 1,
            reference: "report-1".into(),
        },
    ] {
        let mut h = History::start();
        let (caller, target) = (h.caller.clone(), h.target.clone());
        h.approve_search(json!({"search":"draft"}));
        assert_eq!(h.read_found(&target)["ok"], true);
        finish_turn(&mut h.svc, &h.handle, &mut h.log, &caller, 1);
        h.handle.report_own_turns();
        h.handle.push_event(HarnessEvent::OwnTurnBegan {
            thread_id: caller.clone(),
            source,
            message: "Work continued".into(),
        });
        h.svc.on_harness_readable(&mut h.log);
        let saved = h.person(json!({"op":"resume","thread":caller}));
        assert_eq!(saved["turns"][1]["origin"], "harness", "{saved}");
        assert_eq!(h.list(json!({}))["total"], 1);
        h.refused_search(json!({"search":"draft"}));
        assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
        h.end();
    }
}

#[test]
fn a_wait_cannot_start_a_search_even_with_full_access() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path) = build_service(&dir, full_capabilities(), None);
    let thread = set_wait_between_turns(
        &mut svc,
        &handle,
        &mut log,
        &dir.0,
        json!({"on":"time","in_minutes":600,"note":"Look for an earlier decision."}),
    );
    let db = Connection::open(path).unwrap();
    db.execute("UPDATE waits SET next_at=1 WHERE thread_id=?1", [&thread])
        .unwrap();
    wait_for_project_prompt(&mut svc, &handle, &mut log, &thread, 2);
    let (auth, session) = mcp_credentials(&handle, &thread);
    let request = json!({"op":"mcp-call","auth":auth,"session":session,"meta_session":"watch",
        "tool":"list_threads","arguments":{"search":"watch"}});
    let out = svc.handle_request(2, false, true, &request, &mut log);
    assert_eq!(out.reply.unwrap()["ok"], false);
    assert!(out.broadcasts.is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn taking_back_one_result_blocks_its_next_page_and_omits_it_from_later_searches() {
    let mut h = History::start();
    search::fixture(&h.db);
    h.approve_search(json!({"search":"heron"}));
    assert_eq!(h.read_found("t-free")["ok"], true);
    assert_eq!(h.read_found("t-free")["ok"], true);
    let saved = h.shown(0);
    assert_eq!(saved.as_array().unwrap().len(), 2);
    let read = &saved[1];
    assert_eq!(read["kind"], "read_thread");
    assert_eq!(read["choice"]["readable"], true);
    assert_eq!(read["choice"]["chosen"]["thread_id"], "t-free");
    let (reply, events) = h.answer(&read["request"], "take-back", None);
    assert_eq!(reply["reply"], "ok");
    assert_eq!(events.len(), 1);
    assert!(events[0]["choice"].get("readable").is_none());
    assert_eq!(h.read_found("t-free")["text"], CANNOT_READ);
    let page = h.search_again(json!({"search":"heron"}));
    assert!(!page.to_string().contains("t-free"));
    assert_eq!(h.read_found("t-free")["text"], CANNOT_READ);
    assert_eq!(h.read_found("t-route")["ok"], true);
    let own = payload(h.call("read_thread", json!({"view":"activity"})));
    for hidden in ["heron", "t-route", "Routes", "t-free"] {
        assert!(!own.to_string().contains(hidden), "{own}");
    }
    h.end();
}

#[test]
fn a_search_does_not_change_reads_that_already_belong_to_this_project() {
    let mut h = History::start();
    h.same_project();
    let target = h.target.clone();
    h.approve_search(json!({"search":"draft"}));
    assert_eq!(h.read_found(&target)["ok"], true);
    let shown = h.shown(0);
    let receipt = &shown[1];
    assert_eq!(receipt["choice"]["chosen"]["thread_id"], target);
    assert!(receipt["choice"].get("readable").is_none());
    assert_eq!(h.answer(&receipt["request"], "take-back", None).0["code"], "no-request");
    assert!(h.reads(&target));
    h.end();
}

#[test]
fn matching_the_callers_folder_to_a_project_preserves_its_search_question_and_reads() {
    for waiting in [false, true] {
        let mut h = History::with_caller_in("Work");
        h.db.execute(
            "INSERT INTO projects (id, name) VALUES ('p-work','Work'),('p-book','Book')",
            [],
        )
        .unwrap();
        h.set(&h.target, "project_state='chosen',project_id='p-book'");
        let target = h.target.clone();
        let request = h.search_ask(json!({"search":"draft"}));
        let allow = |h: &mut History| {
            assert_eq!(h.answer(&request, "once", None).0["reply"], "ok");
            assert_eq!(h.search_page()["threads"][0]["thread_id"], target);
            assert_eq!(h.read_found(&target)["ok"], true);
        };
        if !waiting {
            allow(&mut h);
        }
        h.set(&h.caller, "project_state='matched',project_id='p-work'");
        h.svc.on_wake(&mut h.log);
        if waiting {
            allow(&mut h);
        }
        assert_eq!(h.read_found(&target)["ok"], true);
        h.set(&h.caller, "project_state='chosen'");
        h.svc.on_wake(&mut h.log);
        assert_eq!(h.read_found(&target)["ok"], true);
        assert_eq!(h.shown(0)[1]["choice"]["readable"], true);
        h.end();
    }
}

#[test]
fn a_result_still_belongs_to_its_folder_when_the_person_confirms_the_project_match() {
    for opened in [false, true] {
        let mut h = History::with_caller_in("Work");
        let target = h.target.clone();
        h.approve_search(json!({"search":"draft"}));
        if opened {
            assert_eq!(h.read_found(&target)["ok"], true);
        }
        for folder in ["Work", "Manual"] {
            h.project(json!({"op":"open-project","path":h.dir.0.join(folder)}));
        }
        h.matched("project_id IS NOT NULL");
        h.set(&target, "project_state='chosen'");
        h.svc.on_wake(&mut h.log);
        assert_eq!(h.read_found(&target)["ok"], true);
        assert_eq!(h.shown(0)[1]["choice"]["readable"], true);
        h.db.execute("INSERT INTO projects (id,name) VALUES ('p-trip','Trips')", [])
            .unwrap();
        h.set(&target, "project_id='p-trip'");
        h.svc.on_wake(&mut h.log);
        assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
        assert!(h.shown(0)[1]["choice"].get("readable").is_none());
        h.end();
    }
}

#[test]
fn losing_the_recipient_permanently_ends_search_but_keeps_independent_reads() {
    for change in ["mode", "session", "model"] {
        let mut h = History::start();
        h.same_project();
        let target = h.target.clone();
        h.set(&target, "project_id='p-two'");
        h.add_thread("t-other", "Other");
        let chosen = h.allow("t-other");
        h.approve_search(json!({"search":"draft"}));
        assert_eq!(h.read_found(&target)["ok"], true);
        let before = h.shown(0);
        let receipt = &before[2]["request"];
        let model = h.handle.session_current_model("Caller");
        match change {
            "mode" => h.handle.set_session_mode("Caller", "full-access"),
            "session" => h.set(&h.caller, "harness_session_id='other'"),
            _ => h.handle.set_session_model("Caller", "another"),
        }
        let effects = h.svc.on_harness_readable(&mut h.log);
        let resumed = h.shown(0);
        assert_eq!(resumed[0]["request"], chosen);
        assert_eq!(resumed[0]["choice"]["readable"], true);
        assert!(resumed[2]["choice"].get("readable").is_none(), "{change}: {resumed}");
        assert!(
            effects.broadcasts.iter().any(|event| {
                event.message["event"] == "request"
                    && event.message["request"] == *receipt
                    && event.message["choice"].get("readable").is_none()
            }),
            "{change}"
        );
        match change {
            "mode" => h.handle.set_session_mode("Caller", "ask-first"),
            "session" => h.set(&h.caller, "harness_session_id='Caller'"),
            _ => match model {
                Some(model) => h.handle.set_session_model("Caller", &model),
                None => h.handle.forget_session_model("Caller"),
            },
        }
        h.svc.on_harness_readable(&mut h.log);
        assert_eq!(h.read_found(&target)["ok"], false);
        let refusal = h.refused_search(json!({"search":"draft"}));
        assert!(
            refusal["text"].as_str().unwrap().contains("changed"),
            "{change} {refusal}"
        );
        assert!(h.reads("t-other"));
        let caller = h.caller.clone();
        assert!(h.reads(&caller));
        h.end();
    }
}

#[test]
fn a_search_read_after_a_move_out_of_the_project_can_be_taken_back() {
    let mut h = History::start();
    let source = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    let dest = h.project(json!({"op":"open-project","path":h.dir.0.join("Book"),"create":true}));
    h.matched("project_id IS NOT NULL");
    let target = h.target.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &target, 1);
    let from = h.place(&source, "Manual/Pictures");
    let to = h.place(&dest, "Book");
    h.approve_search(json!({"search":"draft"}));
    assert_eq!(h.read_found(&target)["ok"], true);
    assert!(h.shown(0)[1]["choice"].get("readable").is_none());
    let request = json!({"op":"move-to-project","thread":target,"turns":1,"from":from,"to":to});
    assert_eq!(h.project(request), dest);
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    let page = h.search_again(json!({"search":"draft"}));
    assert_eq!(page["threads"][0]["thread_id"], target);
    assert_eq!(h.read_found(&target)["ok"], true);
    let shown = h.shown(0);
    let receipt = &shown[2];
    assert_eq!(receipt["choice"]["readable"], true, "{shown}");
    assert_eq!(receipt["choice"]["chosen"]["thread_id"], target);
    assert_eq!(h.answer(&receipt["request"], "take-back", None).0["reply"], "ok");
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    h.end();
}

#[test]
fn a_search_read_stops_showing_as_readable_when_the_model_changes() {
    let mut h = History::start();
    h.same_project();
    h.set(&h.target, "project_id='p-two'");
    let target = h.target.clone();
    h.approve_search(json!({"search":"draft"}));
    assert_eq!(h.read_found(&target)["ok"], true);
    let before = h.shown(0);
    assert_eq!(before[1]["choice"]["readable"], true);
    h.handle.set_session_model("Caller", "changed");
    let effects = h.svc.on_harness_readable(&mut h.log);
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    let resumed = h.shown(0);
    assert!(resumed[1]["choice"].get("readable").is_none(), "{resumed}");
    assert!(effects.broadcasts.iter().any(|event| {
        event.message["event"] == "request"
            && event.message["request"] == before[1]["request"]
            && event.message["choice"].get("readable").is_none()
    }));
    h.end();
}

#[test]
fn the_next_page_checks_the_model_session_mode_and_both_places() {
    for change in [
        "model",
        "mode",
        "caller",
        "move",
        "archive",
        "side",
        "promoted task",
        "delete",
    ] {
        let mut h = History::start();
        h.same_project();
        h.set(&h.target, "project_id='p-two'");
        let target = h.target.clone();
        h.approve_search(json!({"search":"draft"}));
        assert_eq!(h.read_found(&target)["ok"], true);
        match change {
            "model" => h.change_reported_model(),
            "mode" => {
                h.handle.set_session_mode("Caller", "full-access");
                h.svc.on_harness_readable(&mut h.log);
            }
            "caller" => h.set(&h.caller, "cwd='/other'"),
            "move" => h.set(&target, "project_id=NULL"),
            "archive" => h.set(&target, "archived=1"),
            "delete" => {
                h.db.execute("DELETE FROM threads WHERE id=?1", [&target]).unwrap();
            }
            kind => h.attach(&target, kind),
        }
        let refused = h.read_found(&target);
        assert_eq!(refused["ok"], false, "{change} {refused}");
        says_nothing_private(&refused, &target);
        h.end();
    }
}

#[test]
fn approval_expires_and_cannot_follow_a_model_change_or_a_lost_connection() {
    for action in ["timeout", "disconnect", "model", "stop"] {
        let mut h = History::start();
        let target = h.target.clone();
        let request = h.search_ask(json!({"search":"draft"}));
        match action {
            "timeout" => {
                h.svc.expire_thread_requests_for_test();
                let effects = h.svc.on_wake(&mut h.log);
                assert_eq!(effects.replies[0].message["ok"], false);
                says_nothing_private(&effects.replies[0].message, &target);
                assert_eq!(h.shown(0)[0]["answer"], "timed_out");
            }
            "disconnect" => {
                h.svc.on_peer_gone(2);
                h.svc.on_wake(&mut h.log);
            }
            "model" => {
                h.handle.set_session_model("Caller", "changed");
                let effects = h.svc.on_harness_readable(&mut h.log);
                assert_eq!(effects.replies.len(), 1);
                assert_eq!(effects.replies[0].peer_id, 2);
                let denied = &effects.replies[0].message;
                assert_eq!(denied["ok"], false);
                says_nothing_private(denied, &target);
                assert_eq!(h.answer(&request, "once", None).0["code"], "no-request");
                assert!(h.svc.take_peer_replies().is_empty());
            }
            _ => {
                let stop = json!({"op":"stop","thread":h.caller});
                h.svc.handle_request(1, true, false, &stop, &mut h.log);
            }
        }
        assert_eq!(h.answer(&request, "once", None).0["code"], "no-request");
        if matches!(action, "timeout" | "disconnect" | "model") {
            h.refused_search(json!({"search":"another word"}));
            assert_eq!(h.shown(0).as_array().unwrap().len(), 1);
        }
        assert_eq!(h.read_found(&target)["ok"], false);
        h.end();
    }
}

#[test]
fn hidden_matches_never_count_toward_a_page_or_grant_a_read() {
    let mut h = History::start();
    search::fixture(&h.db);
    h.set("t-route", "archived=1");
    h.attach("t-free", "promoted task");
    h.db.execute_batch(
        "UPDATE turns SET answer='<shared-clipboard>heron</shared-clipboard>' WHERE thread_id='t-book';
         UPDATE turns SET message='heron',origin='wait' WHERE thread_id='t-book';
         INSERT INTO steers(thread_id,seq,turn_number,text,at,created_at)
         VALUES ('t-book',1,1,'A blue HERON',0,1);",
    )
    .unwrap();
    let visible = h.approve_search(json!({"search":"heron","limit":1,"include_archived":true}));
    assert_eq!(visible["threads"].as_array().unwrap().len(), 1);
    assert_eq!(visible["threads"][0]["thread_id"], "t-book");
    assert_eq!(visible["threads"][0]["excerpt"], "A blue HERON");
    assert_eq!(visible["has_more"], false);
    assert!(visible.get("next_cursor").is_none());
    for thread in ["t-route", "t-side", "t-free"] {
        assert_eq!(h.read_found(thread)["text"], CANNOT_READ);
    }
    h.end();
}

#[test]
fn a_page_reaches_older_matches_when_newer_ones_disappear_before_delivery() {
    let mut h = History::start();
    search::fixture(&h.db);
    h.db.execute_batch(
        "UPDATE turns SET message='Page in progress' WHERE thread_id='t-free';
         WITH RECURSIVE n(i) AS (VALUES(2) UNION ALL SELECT i+1 FROM n WHERE i<50)
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         SELECT 't-route',i,'Page of directions','','done',i,i FROM n;
         INSERT INTO turns(thread_id,turn_number,message,answer,state,created_at,ended_at)
         VALUES ('t-free',2,'New page','','done',2,2);",
    )
    .unwrap();
    let request = h.search_ask(json!({"search":"page","limit":2}));
    let before = h.svc.wait_poll_fds();
    assert_eq!(h.answer(&request, "once", None).0["reply"], "ok");
    search::wait_for_scan(&h.svc, &before);
    h.set("t-route", "archived=1");
    let page = h.search_page();
    assert_eq!(page["threads"][0]["excerpt"], "New page");
    assert_eq!(page["threads"][1]["excerpt"], "Page in progress");
    assert!(!page.to_string().contains("t-route"));
    assert_eq!(h.read_found("t-route")["text"], CANNOT_READ);
    assert_eq!(h.read_found("t-book")["text"], CANNOT_READ);
    let next = h.search_again(json!({"search":"page","limit":1,"cursor":page["next_cursor"]}));
    assert_eq!(next["threads"][0]["thread_id"], "t-book");
    h.end();
}

#[test]
fn a_page_fits_the_byte_and_message_limits_and_visits_each_hit_once() {
    let mut h = History::start();
    search::fixture(&h.db);
    h.db.execute("UPDATE threads SET title=?1 WHERE id='t-book'", ["📚".repeat(256)])
        .unwrap();
    let mut page = h.approve_search(json!({"search":"Page","limit":100}));
    let mut seen = std::collections::HashSet::new();
    loop {
        let hits = page["threads"].as_array().unwrap();
        assert!((1..=32).contains(&hits.len()));
        for hit in hits {
            assert!(seen.insert((hit["turn"].as_u64().unwrap(), hit["message"].to_string())));
        }
        if page["has_more"] == false {
            break;
        }
        page = h.search_again(json!({"search":"Page","limit":100,"cursor":page["next_cursor"]}));
    }
    assert_eq!(seen.len(), 319);
    h.end();
}

#[test]
fn moving_then_returning_an_unopened_match_requires_a_fresh_search() {
    let mut h = History::with_caller_in("Unrelated");
    h.project(json!({"op":"open-project","path":h.dir.0.join("Unrelated")}));
    let source = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
    let dest = h.project(json!({"op":"open-project","path":h.dir.0.join("Book"),"create":true}));
    h.matched("project_id IS NOT NULL");
    let target = h.target.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &target, 1);
    let from = h.place(&source, "Manual/Pictures");
    let to = h.place(&dest, "Book");
    let page = h.approve_search(json!({"search":"draft"}));
    assert_eq!(page["threads"][0]["thread_id"], target);
    let request = json!({"op":"move-to-project","thread":target,"turns":1,"from":from,"to":to});
    assert_eq!(h.project(request), dest);
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    let undo = json!({"op":"move-to-project","thread":target,"turns":1,"from":to,"to":from});
    assert_eq!(h.project(undo), source);
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    let page = h.search_again(json!({"search":"draft"}));
    assert_eq!(page["threads"][0]["thread_id"], target);
    assert_eq!(h.read_found(&target)["ok"], true);
    h.end();
}

#[test]
fn a_new_model_withdraws_the_waiting_search_question() {
    let mut h = History::start();
    let request = h.search_ask(json!({"search":"draft"}));
    assert_eq!(h.shown(0)[0]["state"], "waiting");
    h.handle.set_session_model("Caller", "changed");
    let effects = h.svc.on_harness_readable(&mut h.log);
    let shown = h.shown(0);
    let answer = h.answer(&request, "once", None).0;
    assert_eq!(shown[0]["state"], "withdrawn", "{shown} {answer}");
    assert_eq!(answer["code"], "no-request");
    let events = effects
        .broadcasts
        .iter()
        .map(|event| &event.message)
        .filter(|event| event["event"] == "request" && event["request"] == request)
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["state"], shown[0]["state"]);
    for ended in [events[0], &shown[0]] {
        assert!(ended["answer"].is_null(), "{ended}");
        assert_eq!(ended["detail"], shown[0]["detail"]);
        says_nothing_private(ended, &h.target);
    }
    assert_eq!(effects.replies.len(), 1);
    assert_eq!(effects.replies[0].peer_id, 2);
    let denied = &effects.replies[0].message;
    assert_eq!(denied["ok"], false);
    assert!(denied["text"].as_str().unwrap().contains("changed"), "{denied}");
    says_nothing_private(denied, &h.target);
    assert!(h.svc.on_wake(&mut h.log).replies.is_empty());
    let target = h.target.clone();
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    h.end();
}

#[test]
fn a_search_ended_by_a_model_change_explains_the_loss_of_access() {
    let mut h = History::start();
    h.approve_search(json!({"search":"draft"}));
    h.change_reported_model();
    let reply = h.refused_search(json!({"search":"draft"}));
    assert!(reply["text"].as_str().unwrap().contains("changed"), "{reply}");
    h.end();
}

#[test]
fn restoring_a_thread_or_its_project_never_restores_an_unopened_match() {
    for (whole_project, opened) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut h = History::with_caller_in("Work");
        let target = h.target.clone();
        h.project(json!({"op":"open-project","path":h.dir.0.join("Work")}));
        let project = h.project(json!({"op":"open-project","path":h.dir.0.join("Manual")}));
        h.matched("project_id IS NOT NULL");
        finish_turn(&mut h.svc, &h.handle, &mut h.log, &target, 1);
        assert_eq!(
            h.approve_search(json!({"search":"draft"}))["threads"][0]["thread_id"],
            target
        );
        if opened {
            assert_eq!(h.read_found(&target)["ok"], true);
            assert_eq!(h.shown(0)[1]["choice"]["readable"], true);
        }
        if whole_project {
            let preview = h.person(json!({"op":"preview-project-archive","project":project}));
            let archived = h.person(json!({"op":"archive-project","project":project,"revision":preview["revision"]}));
            assert_eq!(archived["reply"], "project-archived", "{archived}");
            let restored = h.person(json!({"op":"restore-project","project":project,"archive":archived["archive"]}));
            assert_eq!(restored["reply"], "project-archived", "{restored}");
        } else {
            for archived in [true, false] {
                let result = h.person(json!({"op":"archive","thread":target,"archived":archived}));
                assert_eq!(result["reply"], "archived", "{result}");
            }
        }
        if opened {
            assert!(h.shown(0)[1]["choice"].get("readable").is_none());
        }
        assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
        assert_eq!(
            h.search_again(json!({"search":"draft"}))["threads"][0]["thread_id"],
            target
        );
        assert_eq!(h.read_found(&target)["ok"], true);
        let read = h.shown(0)[1 + usize::from(opened)]["request"].clone();
        assert_eq!(h.answer(&read, "take-back", None).0["reply"], "ok");
        assert_eq!(h.search_again(json!({"search":"draft"}))["threads"], json!([]));
        h.end();
    }
}

#[test]
fn a_failed_delete_does_not_restore_an_unopened_match() {
    let mut h = History::start();
    let target = h.target.clone();
    finish_turn(&mut h.svc, &h.handle, &mut h.log, &target, 1);
    assert_eq!(
        h.approve_search(json!({"search":"draft"}))["threads"][0]["thread_id"],
        target
    );
    let request = json!({"op":"delete","thread":target});
    assert!(
        h.svc
            .handle_request(1, true, false, &request, &mut h.log)
            .reply
            .is_none()
    );
    h.handle.push_event(HarnessEvent::SessionDeleted {
        thread_id: target.clone(),
        result: Err("Could not remove this session.".into()),
    });
    let effects = h.svc.on_harness_readable(&mut h.log);
    assert!(effects.replies.iter().any(|r| r.message["reply"] == "error"));
    assert_eq!(h.read_found(&target)["text"], CANNOT_READ);
    assert_eq!(
        h.search_again(json!({"search":"draft"}))["threads"][0]["thread_id"],
        target
    );
    assert_eq!(h.read_found(&target)["ok"], true);
    h.end();
}

#[test]
fn an_answer_cannot_approve_a_stale_search_before_the_next_wake() {
    for answer in ["once", "no"] {
        let mut h = History::start();
        let request = h.search_ask(json!({"search":"draft"}));
        h.set(&h.caller, "model='changed'");
        let (reply, events) = h.answer(&request, answer, None);
        assert_eq!(reply["code"], "no-request", "{reply}");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["request"], request);
        assert_eq!(events[0]["state"], "withdrawn");
        let denied = h.bridge_reply();
        assert_eq!(denied["ok"], false);
        says_nothing_private(&denied, &h.target);
        assert_eq!(h.shown(0)[0]["state"], "withdrawn");
        assert!(h.svc.on_wake(&mut h.log).replies.is_empty());
        assert_eq!(h.answer(&request, "once", None).0["code"], "no-request");
        assert!(h.svc.take_peer_replies().is_empty());
        h.end();
    }
}

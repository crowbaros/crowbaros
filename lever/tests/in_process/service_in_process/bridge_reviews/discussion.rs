use super::*;

fn ask(svc: &mut Service, log: &mut Log, frame: Value) -> Value {
    svc.handle_request(22, false, true, &frame, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 22))
}

fn delegate(auth: &str, key: &str, options: &Value) -> Value {
    let target = json!({"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Check the fruit.",
        "access":"commands"});
    let mut call = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate","arguments":{
        "key":key,"assignments":[target, target]
    }});
    for (option, value) in options.as_object().unwrap() {
        call["arguments"][option] = value.clone();
    }
    call
}

#[test]
fn only_explicit_collaboration_opens_a_discussion_and_the_retry_cannot_change_its_scope() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let group = delegate(&auth, "pair", &json!({"messages":true}));
    for options in [
        json!({"messages":null}),
        json!({"messages":true,"earlier_turns":true}),
        json!({"messages":true,"earlier_turns":false}),
        json!({"messages":true,"continue_child":"other"}),
        json!({"messages":true,"context":"chosen"}),
        json!({"messages":true,"history":"unverified"}),
        json!({"messages":true,"grants":["window"]}),
    ] {
        assert_eq!(ask(&mut svc, &mut log, delegate(&auth, "pair", &options))["ok"], false);
    }
    let reply = ask(&mut svc, &mut log, group.clone());
    assert_eq!(reply["ok"], true, "{reply}");
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["reply"], "delegated");
    assert_eq!(receipt["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(ask(&mut svc, &mut log, group), reply);
    for options in [json!({}), json!({"messages":false})] {
        let changed = ask(&mut svc, &mut log, delegate(&auth, "pair", &options));
        assert_eq!(changed["ok"], false, "{options} {changed}");
        assert!(
            changed["text"].as_str().unwrap().contains("different task"),
            "{changed}"
        );
    }
    let history = svc
        .handle_request(1, true, false, &json!({"op":"tasks","thread":parent}), &mut log)
        .reply
        .unwrap();
    assert_eq!(history["tasks"][0]["discussion"]["messages"], json!([]));
    assert!(history["tasks"][1].get("discussion").is_none());
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_groups", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    svc.shutdown(&mut log).unwrap();
}

fn tool(auth: &str, name: &str, args: Value) -> Value {
    json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":name,"arguments":args})
}

fn payload(reply: Value) -> Value {
    assert_eq!(reply["ok"], true, "{reply}");
    serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
}

#[test]
fn the_parent_and_person_see_the_same_group_and_messages_cannot_convey_authority() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let accepted = payload(ask(
        &mut svc,
        &mut log,
        delegate(&auth, "pair", &json!({"messages":true})),
    ));
    let group = &accepted["group"];
    let read = tool(&auth, "task_messages", json!({"group":group}));
    let page = payload(ask(&mut svc, &mut log, read.clone()));
    assert_eq!(page["members"].as_array().unwrap().len(), 2);
    assert_eq!(page["untrusted_evidence"], true);
    assert_eq!(page["open"], true);
    let send = tool(
        &auth,
        "task_message",
        json!({"group":group,"to":"group","key":"note","text":"Check chapter 3."}),
    );
    for (key, value) in [
        ("grant", json!("full-access")),
        ("access", json!("read-only")),
        ("request", json!("protected")),
        ("answer", json!("allow")),
        ("share", json!("clipboard")),
        ("shares", json!(["window"])),
        ("kind", json!("permission")),
        ("kind", json!("answer")),
        ("origin", json!("one")),
        ("sender", json!("two")),
        ("text", json!("📄".repeat(257))),
        ("text", json!("/review")),
        ("text", json!("a\u{0000}b")),
        ("text", json!("<shared-selection>Selected text</shared-selection>")),
        ("group", json!("another")),
        ("reply_to", Value::Null),
        ("reply_to", json!(42)),
        ("to", json!("parent")),
    ] {
        let mut invalid = send.clone();
        invalid["arguments"][key] = value;
        let refused = ask(&mut svc, &mut log, invalid);
        assert_eq!(refused["ok"], false, "{key}: {refused}");
    }
    for (key, value) in [("session", "different"), ("meta_session", "helper")] {
        let mut invalid = send.clone();
        invalid[key] = json!(value);
        assert_eq!(ask(&mut svc, &mut log, invalid)["ok"], false);
    }
    assert_eq!(payload(ask(&mut svc, &mut log, read.clone()))["messages"], json!([]));
    assert!(svc.handle_request(22, false, true, &send, &mut log).reply.is_none());
    let (reply, events) = project_result(&mut svc, &mut log, 22);
    let posted = payload(reply);
    assert_eq!(posted["sender"], json!({"thread":parent,"turn":1}));
    assert_eq!(posted["origin"], posted["sender"]);
    assert_eq!(posted, payload(ask(&mut svc, &mut log, send)));
    let history = svc
        .handle_request(1, true, false, &json!({"op":"tasks","thread":parent}), &mut log)
        .reply
        .unwrap();
    let discussion = &history["tasks"][0]["discussion"];
    assert_eq!(discussion["messages"], json!([posted]));
    assert!(
        events
            .iter()
            .any(|event| event.thread_id == parent && &event.message["task"]["discussion"] == discussion)
    );
    assert_eq!(
        discussion["messages"],
        payload(ask(&mut svc, &mut log, read.clone()))["messages"]
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.execute("UPDATE task_groups SET folder_id='different'", []).unwrap();
    assert_eq!(ask(&mut svc, &mut log, read)["ok"], false);
    svc.shutdown(&mut log).unwrap();
}

fn supply_private_input(
    dir: &TempDir,
    svc: &mut Service,
    log: &mut Log,
    parent: &str,
    auth: &str,
    token: &str,
    sample: &str,
) -> (TempDir, Value) {
    use std::os::unix::fs::DirBuilderExt;
    let runtime = PathBuf::from("/dev/shm").join(dir.0.file_name().unwrap());
    std::fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
    let runtime = TempDir(runtime);
    svc.set_secret_runtime_dir_for_test(runtime.0.clone());
    let mut prompt = tool(auth, "request_secret", json!({"label":"Example","reason":"Sign in"}));
    prompt["session"] = json!(token);
    let pending = svc.handle_request(2, false, true, &prompt, log);
    let id = &pending
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message["request"];
    let answer = json!({"op":"answer-secret","thread":parent,"request":id,"values":{"secret":sample}});
    let supplied = svc.handle_request(3, false, false, &answer, log);
    assert_eq!(supplied.reply.unwrap()["reply"], "ok");
    let delivery = payload(svc.take_peer_replies().pop().unwrap().message);
    (runtime, delivery)
}

fn direct_group(parent: &str, key: &str) -> Value {
    let mut request = delegate("", key, &json!({}))["arguments"].take();
    request["op"] = json!("delegate");
    request["thread"] = json!(parent);
    request["turn"] = json!(1);
    request
}

fn direct_reply(svc: &mut Service, log: &mut Log, request: &Value) -> Value {
    svc.handle_request(1, true, false, request, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 1))
}

#[test]
fn a_terminal_retry_keeps_its_receipt_when_its_context_later_matches_private_input() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, token) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let sample = "example-private-field";
    let mut request = direct_group(&parent, "original");
    request["assignments"][1]["context"] = json!(sample);
    let receipt = direct_reply(&mut svc, &mut log, &request);
    assert_eq!(receipt["reply"], "delegated");
    let _input = supply_private_input(&dir, &mut svc, &mut log, &parent, &auth, &token, sample);
    assert_eq!(direct_reply(&mut svc, &mut log, &request), receipt);
    request["key"] = json!("fresh");
    let refused = direct_reply(&mut svc, &mut log, &request);
    assert!(refused["message"].as_str().unwrap().contains("private input"));
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_groups", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn assignment_field_names_and_terminal_routing_are_not_text_sent_to_a_child() {
    for sample in ["effort", "delegate"] {
        let dir = TempDir::new();
        let (mut svc, _, mut log, _db, parent, auth, token) = setup_caller(&dir, HarnessKind::OpenCode, true);
        let _input = supply_private_input(&dir, &mut svc, &mut log, &parent, &auth, &token, sample);
        let mut request = direct_group(&parent, "ordinary");
        request["assignments"].as_array_mut().unwrap().truncate(1);
        request["assignments"][0]["context"] = json!("Check the pear count.");
        let mut call = delegate(&auth, "chosen", &json!({}));
        call["arguments"]["assignments"] = request["assignments"].clone();
        let mut private = call.clone();
        private["arguments"]["assignments"][0]["context"] = json!(sample);
        let refused = ask(&mut svc, &mut log, private);
        assert_eq!(refused["ok"], false);
        assert!(refused["text"].as_str().unwrap().contains("private input"));
        let direct = direct_reply(&mut svc, &mut log, &request);
        let agent = ask(&mut svc, &mut log, call);
        assert_eq!(direct["reply"], "delegated", "{sample} {direct} {agent}");
        assert_eq!(payload(agent)["reply"], "delegated");
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_field_name_matching_private_input_does_not_hide_the_assignment_card() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, token) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let when = json!({"op":"set-delegation","expected":{},"delegation":{"when":"only-when-i-ask"}});
    assert_eq!(
        svc.handle_request(1, true, false, &when, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let _input = supply_private_input(&dir, &mut svc, &mut log, &parent, &auth, &token, "effort");
    let mut call = delegate(&auth, "chosen", &json!({}));
    call["arguments"]["assignments"][0]["context"] = json!("Check the pear count.");
    let result = svc.handle_request(22, false, true, &call, &mut log);
    assert!(result.reply.is_none(), "{:?}", result.reply);
    let card = result
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap();
    assert!(
        card.message["detail"]
            .as_str()
            .unwrap()
            .contains("Check the pear count.")
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_groups", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let yes = json!({"op":"answer","thread":parent,"request":card.message["request"],"answer":"once"});
    assert_eq!(
        svc.handle_request(1, true, false, &yes, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    assert_eq!(payload(project_reply(&mut svc, &mut log, 22))["reply"], "delegated");
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn context_that_becomes_private_before_the_group_is_saved_stays_with_the_parent() {
    for (role, terminal) in [(true, false), (true, true), (false, false), (false, true)] {
        let dir = TempDir::new();
        let (mut svc, _, mut log, db, parent, auth, token) = setup_caller(&dir, HarnessKind::OpenCode, true);
        let sample = "example-private-field";
        let mut request = if terminal {
            direct_group(&parent, "pending")
        } else {
            delegate(&auth, "pending", &json!({}))
        };
        let fields = if terminal {
            &mut request
        } else {
            &mut request["arguments"]
        };
        fields["assignments"][1]["context"] = json!(sample);
        if role {
            svc.use_agent_home_for_test(dir.0.clone());
            let edit = json!({"op":"agent-home","action":"edit","path":"global/roles/reviewer.md","text":"Check every number."});
            assert_eq!(direct_reply(&mut svc, &mut log, &edit)["result"], "saved");
            fields["assignments"][0]["role"] = json!("reviewer");
        }
        assert!(
            svc.handle_request(22, terminal, !terminal, &request, &mut log)
                .reply
                .is_none()
        );
        let _input = supply_private_input(&dir, &mut svc, &mut log, &parent, &auth, &token, sample);
        let refused = project_reply(&mut svc, &mut log, 22);
        let message = if terminal { "message" } else { "text" };
        assert!(
            refused[message]
                .as_str()
                .is_some_and(|text| text.contains("private input")),
            "role={role} terminal={terminal} {refused}"
        );
        assert!(!refused.to_string().contains(sample));
        assert_eq!(
            db.query_row("SELECT count(*) FROM task_groups", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn private_input_and_its_file_stay_out_of_briefs_context_and_messages() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, token) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let sample = "example-private-field";
    let (_runtime, delivery) = supply_private_input(&dir, &mut svc, &mut log, &parent, &auth, &token, sample);
    let file = delivery["file"].as_str().unwrap();
    for private in [sample, file] {
        for field in ["context", "brief"] {
            let mut request = direct_group(&parent, "direct");
            request["assignments"][1][field] = json!(private);
            let rejected = direct_reply(&mut svc, &mut log, &request);
            assert_eq!(rejected["reply"], "error");
            assert!(rejected["message"].as_str().unwrap().contains("private input"));
            assert!(!rejected.to_string().contains(private));
        }
    }
    let accepted = payload(ask(
        &mut svc,
        &mut log,
        delegate(&auth, "pair", &json!({"messages":true})),
    ));
    for private in [sample, file] {
        let mut brief = delegate(&auth, "new", &json!({"messages":true}));
        let mut context = brief.clone();
        context["arguments"]["assignments"][0]["context"] = json!(private);
        brief["arguments"]["assignments"][0]["brief"] = json!(private);
        for call in [
            tool(
                &auth,
                "task_message",
                json!({"group":accepted["group"],"key":"note","to":"group","text":private}),
            ),
            context,
            brief,
        ] {
            let rejected = ask(&mut svc, &mut log, call);
            assert_eq!(rejected["ok"], false);
            let text = rejected["text"].as_str().unwrap();
            assert!(text.contains("private input") && !text.contains(private));
        }
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM task_groups", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn the_parent_cannot_read_a_blind_delegate_or_use_a_sibling_groups_id() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, _) = caller(&dir, HarnessKind::OpenCode);
    saved_answer(&dir, &db, &parent, "A review.");
    for (name, args) in [
        ("task_messages", json!({"group":"group"})),
        (
            "task_message",
            json!({"group":"group","key":"notify","text":"Hello","to":"child"}),
        ),
    ] {
        assert_eq!(ask(&mut svc, &mut log, tool(&auth, name, args))["ok"], false);
    }
    db.execute_batch("INSERT INTO task_discussions(group_id) VALUES('group');")
        .unwrap();
    let closed = payload(ask(
        &mut svc,
        &mut log,
        tool(&auth, "task_messages", json!({"group":"group"})),
    ));
    assert_eq!(closed["open"], false);
    assert!(closed["messages"].as_array().unwrap().is_empty());
    assert_eq!(
        ask(
            &mut svc,
            &mut log,
            tool(
                &auth,
                "task_message",
                json!({"group":"group","key":"notify","text":"Hello","to":"child"})
            )
        )["ok"],
        false
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn blind_delegates_cannot_use_a_live_bridge_to_reach_a_peer_in_either_group_of_the_same_project() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, child, auth, token) = caller(&dir, HarnessKind::OpenCode);
    for id in ["parent", "sibling", "other"] {
        db.execute(
            "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES (?1,'fake','Fake','ask-first','Private draft',?2,1,1)",
            (id, dir.0.to_str().unwrap()),
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns(thread_id,turn_number,message,state,created_at) VALUES (?1,1,'Private brief','working',1)",
            [id],
        )
        .unwrap();
    }
    db.execute_batch(
        "INSERT INTO projects(id,name) VALUES ('book','Book');
         UPDATE threads SET project_state='chosen',project_id='book';
         INSERT INTO task_groups(id,folder_id,parent_thread,parent_turn,caller_key,request_hash,created_at,delivery)
         VALUES ('first','folder','parent',1,'one','hash',1,'collecting'),('second','folder','parent',1,'two','hash',1,'collecting');",
    )
    .unwrap();
    let request = |name, args| {
        let mut call = tool(&auth, name, args);
        call["session"] = json!(token);
        call
    };
    let read = request("read_thread", json!({"thread_id":"sibling"}));
    assert!(
        payload(ask(&mut svc, &mut log, read))
            .to_string()
            .contains("Private brief")
    );
    handle.take_calls();
    for (id, group, position) in [
        (child.as_str(), "first", 0),
        ("sibling", "first", 1),
        ("other", "second", 0),
    ] {
        db.execute(
            "INSERT INTO tasks(id,effort,at,seq,person_chose,group_id,position,instance,model,cwd,access,limited_to,state,created_at,child_thread,child_turn)
             SELECT id,'high',0,1,0,?2,?3,'fake','example',cwd,'read-only+never','commands','working',1,id,1 FROM threads WHERE id=?1",
            (id, group, position),
        )
        .unwrap();
    }
    let missing = ask(
        &mut svc,
        &mut log,
        request("read_thread", json!({"thread_id":"missing"})),
    );
    let list = ask(&mut svc, &mut log, json!({"op":"mcp-list-tools","auth":auth}));
    assert_eq!(list["complete"], true);
    assert_eq!(list["tools"], json!([]));
    for (group, target) in [("first", "sibling"), ("second", "other")] {
        for name in ["read_thread", "wait_thread"] {
            assert_eq!(
                ask(&mut svc, &mut log, request(name, json!({"thread_id":target}))),
                missing
            );
        }
        for call in [
            request("task_messages", json!({"group":group})),
            request(
                "task_message",
                json!({"group":group,"to":target,"key":"note","text":"Compare drafts."}),
            ),
            request("task_result", json!({"task":target})),
            request("send_thread", json!({"thread_id":target,"message":"Compare drafts."})),
        ] {
            let reply = ask(&mut svc, &mut log, call);
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(!reply.to_string().contains("Private"));
        }
        for person in [true, false] {
            for frame in [
                json!({"op":"resume","thread":target}),
                json!({"op":"tasks","thread":"parent"}),
                json!({"op":"send","thread":target,"text":"Compare drafts."}),
            ] {
                let result = svc.handle_thread_request(8, person, &child, &frame, &mut log);
                assert!(result.subscribe.is_none() && result.broadcasts.is_empty());
                assert_eq!(result.reply.unwrap()["code"], "refused");
            }
        }
    }
    assert!(handle.take_calls().is_empty());
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn archiving_the_parent_ends_its_wait_and_closes_the_discussion_after_a_restore() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let accepted = payload(ask(
        &mut svc,
        &mut log,
        delegate(&auth, "pair", &json!({"messages":true})),
    ));
    let group = &accepted["group"];
    let read = tool(&auth, "task_messages", json!({"group":group,"wait_ms":30000}));
    assert!(svc.handle_request(23, false, true, &read, &mut log).reply.is_none());
    for _ in 0..20 {
        assert!(!svc.on_wake(&mut log).replies.iter().any(|r| r.peer_id == 23));
        std::thread::sleep(Duration::from_millis(1));
    }
    let archive = |archived: bool| json!({"op":"archive","thread":parent,"archived":archived});
    let reply = svc
        .handle_request(1, true, false, &archive(true), &mut log)
        .reply
        .unwrap();
    assert_eq!(reply["reply"], "archived", "{reply}");
    let ended = project_reply(&mut svc, &mut log, 23);
    assert_eq!(ended["ok"], false, "{ended}");
    let late = tool(
        &auth,
        "task_message",
        json!({"group":group,"key":"late","text":"Hello","to":"group"}),
    );
    for restored in [false, true] {
        if restored {
            svc.handle_request(1, true, false, &archive(false), &mut log);
        }
        let refused = svc.handle_request(24, false, true, &late, &mut log).reply.unwrap();
        assert_ne!(refused["ok"], true, "{refused}");
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn a_group_stop_breaks_a_wait_and_withholds_late_messages_without_waking_the_parent() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let accepted = payload(ask(
        &mut svc,
        &mut log,
        delegate(&auth, "pair", &json!({"messages":true})),
    ));
    let group = &accepted["group"];
    let read = tool(&auth, "task_messages", json!({"group":group,"wait_ms":30000}));
    assert!(svc.handle_request(23, false, true, &read, &mut log).reply.is_none());
    for _ in 0..20 {
        assert!(!svc.on_wake(&mut log).replies.iter().any(|r| r.peer_id == 23));
        std::thread::sleep(Duration::from_millis(1));
    }
    let stop = svc.handle_request(
        1,
        true,
        false,
        &json!({"op":"stop-group","thread":parent,"group":group}),
        &mut log,
    );
    assert_eq!(stop.reply.unwrap()["reply"], "ok");
    let page = payload(project_reply(&mut svc, &mut log, 23));
    assert_eq!(page["open"], false);
    assert_eq!(page["messages"], json!([]));
    let late = tool(
        &auth,
        "task_message",
        json!({"group":group,"key":"late","text":"Hello","to":"group"}),
    );
    assert_eq!(ask(&mut svc, &mut log, late)["ok"], false);
    assert_eq!(
        db.query_row(
            "SELECT delivery FROM task_groups WHERE id=?1",
            [group.as_str().unwrap()],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "suppressed"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM turns WHERE thread_id=?1", [&parent], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn waiting_for_a_message_ends_at_the_deadline_and_rechecks_the_folder_before_delivery() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, _, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let accepted = payload(ask(
        &mut svc,
        &mut log,
        delegate(&auth, "pair", &json!({"messages":true})),
    ));
    let group = &accepted["group"];
    for options in [
        json!({"group":group,"wait_ms":30001}),
        json!({"group":group,"after":u64::MAX}),
        json!({"group":group,"thread":"another"}),
        json!({"group":group,"sender":"another"}),
        json!({"group":group,"wait_ms":-1}),
    ] {
        assert_eq!(
            ask(&mut svc, &mut log, tool(&auth, "task_messages", options))["ok"],
            false
        );
    }
    let started = std::time::Instant::now();
    let read = tool(&auth, "task_messages", json!({"group":group,"wait_ms":30}));
    let page = payload(ask(&mut svc, &mut log, read));
    assert!(started.elapsed() >= Duration::from_millis(30));
    assert_eq!(page["open"], true);
    assert_eq!(page["messages"], json!([]));
    let read = tool(&auth, "task_messages", json!({"group":group,"wait_ms":30000}));
    for peer in [23, 24] {
        assert!(svc.handle_request(peer, false, true, &read, &mut log).reply.is_none());
    }
    for _ in 0..20 {
        assert!(
            !svc.on_wake(&mut log)
                .replies
                .iter()
                .any(|r| matches!(r.peer_id, 23 | 24))
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    svc.on_peer_gone(24);
    db.execute_batch("UPDATE task_groups SET folder_id='replacement'; UPDATE task_discussions SET limited=1;")
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let replies = svc.on_wake(&mut log).replies;
        assert!(!replies.iter().any(|r| r.peer_id == 24));
        if let Some(reply) = replies.into_iter().find(|r| r.peer_id == 23) {
            assert_eq!(reply.message["ok"], false);
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    svc.shutdown(&mut log).unwrap();
}

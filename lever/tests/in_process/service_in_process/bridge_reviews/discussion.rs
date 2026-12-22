use super::*;

fn ask(svc: &mut Service, log: &mut Log, frame: Value) -> Value {
    svc.handle_request(22, false, true, &frame, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 22))
}

fn delegate(auth: &str, key: &str, research: Value) -> Value {
    let target = json!({"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Check the fruit."});
    json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate","arguments":{
        "key":key,"assignments":[target, target],"research":research
    }})
}

#[test]
fn only_explicit_collaboration_opens_a_discussion_and_the_retry_cannot_change_its_scope() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let group = delegate(&auth, "pair", json!({"collaborate":true}));
    for options in [
        json!({}),
        json!({"collaborate":false}),
        json!({"collaborate":null}),
        json!({"collaborate":true,"inherit":"yes"}),
        json!({"collaborate":true, "reuse_child":"other"}),
        json!({"collaborate":true,"context":"chosen","inherit":true}),
        json!({"collaborate":true,"history":"unverified"}),
        json!({"collaborate":true,"grants":["window"]}),
    ] {
        assert_eq!(ask(&mut svc, &mut log, delegate(&auth, "pair", options))["ok"], false);
    }
    let reply = ask(&mut svc, &mut log, group.clone());
    assert_eq!(reply["ok"], true, "{reply}");
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["reply"], "research-accepted");
    assert_eq!(receipt["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(ask(&mut svc, &mut log, group), reply);
    let changed = delegate(&auth, "pair", json!({"collaborate":true,"inherit":true}));
    assert_eq!(ask(&mut svc, &mut log, changed)["ok"], false);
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
        delegate(&auth, "pair", json!({"collaborate":true})),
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

#[test]
fn the_parent_cannot_read_a_blind_review_or_use_a_sibling_groups_id() {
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
    db.execute_batch("UPDATE task_groups SET kind='research'; INSERT INTO task_discussions(group_id) VALUES('group');")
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
fn a_group_stop_breaks_a_wait_and_withholds_late_messages_without_waking_the_parent() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, db, parent, auth, _) = setup_caller(&dir, HarnessKind::OpenCode, true);
    let accepted = payload(ask(
        &mut svc,
        &mut log,
        delegate(&auth, "pair", json!({"collaborate":true})),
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
        delegate(&auth, "pair", json!({"collaborate":true})),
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

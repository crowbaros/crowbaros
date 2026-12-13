use super::*;

fn caller(
    dir: &TempDir,
    kind: HarnessKind,
) -> (
    Service,
    FakeHarnessHandle,
    Log,
    rusqlite::Connection,
    String,
    String,
    String,
) {
    let (mut svc, handle, mut log, path) =
        build_with_config(dir, full_capabilities(), None, HarnessConfig { kind, ..fake_config() });
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Check my work","cwd":dir.0,"mode":"full-access"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_string();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "full-access");
    let (auth, token) = mcp_credentials(&handle, &thread);
    (
        svc,
        handle,
        log,
        rusqlite::Connection::open(path).unwrap(),
        thread,
        auth,
        token,
    )
}

fn give(auth: &str) -> serde_json::Value {
    json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"delegate","arguments":{
        "key":"answer","assignments":[{"instance":"fake","model":"example","effort":"high","brief":"Read the file."}]
    }})
}

#[test]
fn review_tools_require_a_verified_adapter_owner_and_live_main_turn() {
    for kind in [HarnessKind::Acp, HarnessKind::OpenCode] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db, thread, auth, token) = caller(&dir, kind);
        let list = json!({"op":"mcp-list-tools","auth":auth});
        let listed = svc.handle_request(2, false, true, &list, &mut log).reply.unwrap();
        let eligible = kind == HarnessKind::OpenCode;
        let tools = listed["tools"].as_array().unwrap();
        for name in ["delegate", "cancel_task", "task_result", "review_targets"] {
            assert_eq!(tools.iter().any(|t| t["name"] == name), eligible, "{name}");
        }
        let targets = json!({"op":"mcp-call","auth":auth,"meta_session":"main","tool":"review_targets","arguments":{}});
        let ask = |svc: &mut Service, log: &mut Log, frame: &serde_json::Value| {
            svc.handle_request(3, false, true, frame, log).reply.unwrap()
        };
        let reply = ask(&mut svc, &mut log, &targets);
        assert_eq!(reply["ok"], eligible, "{reply}");
        if eligible {
            let mut fallback = targets.clone();
            fallback["meta_session"] = json!(null);
            fallback["session"] = json!(token);
            assert_eq!(ask(&mut svc, &mut log, &fallback)["ok"], false);
            fallback["meta_session"] = json!("main");
            fallback["session"] = json!("wrong");
            assert_eq!(ask(&mut svc, &mut log, &fallback)["ok"], false);
            db.execute("UPDATE threads SET harness_session_id='other' WHERE id=?1", [&thread])
                .unwrap();
            assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], false);
            db.execute("UPDATE threads SET harness_session_id='main' WHERE id=?1", [&thread])
                .unwrap();
            db.execute(
                "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at)
                       VALUES ('group',?1,1,'check','identity',1)",
                [&thread],
            )
            .unwrap();
            db.execute("INSERT INTO tasks (id,group_id,position,instance,model,cwd,access,state,created_at,child_thread,child_turn)
                       VALUES('item','group',0,'fake','example','/tmp','read-only','working',2,?1,1)",[&thread]).unwrap();
            let nested = ask(&mut svc, &mut log, &list);
            assert!(
                !nested["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == "delegate")
            );
            assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], false);
            db.execute("DELETE FROM tasks WHERE id='item'", []).unwrap();
            assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], true);
        }
        finish_turn(&mut svc, &handle, &mut log, &thread, 1);
        assert_eq!(ask(&mut svc, &mut log, &targets)["ok"], false);
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn a_review_folder_check_cannot_authorize_a_different_turn() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db, thread, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let pending = svc.handle_request(2, false, true, &give(&auth), &mut log);
    assert!(pending.reply.is_none(), "{:?}", pending.reply);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Something else"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["turn"], 2, "{sent}");
    let error = project_reply(&mut svc, &mut log, 2);
    assert_eq!(error["reply"], "mcp-result", "{error}");
    assert_eq!(error["ok"], false);
    assert!(error["text"].as_str().unwrap().contains("current turn"), "{error}");
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn review_confirmation_belongs_to_the_person_and_expires_with_the_bridge() {
    let dir = TempDir::new();
    let (mut svc, _handle, mut log, db, thread, auth, _) = caller(&dir, HarnessKind::OpenCode);
    let when = json!({"op":"set-delegation","expected":{},"delegation":{"when":"only-when-i-ask"}});
    assert_eq!(
        svc.handle_request(1, true, false, &when, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let ask = svc.handle_request(2, false, true, &give(&auth), &mut log);
    assert!(ask.reply.is_none(), "{:?}", ask.reply);
    let request = &ask
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .unwrap()
        .message["request"];
    let yes = json!({"op":"answer","thread":thread,"request":request,"answer":"once"});
    let peer = crowbar_lever::channel::PeerProcess {
        pid: std::process::id(),
        start_time: Some(1),
    };
    let refused = svc
        .handle_request_from(3, true, false, Some(peer), &yes, &mut log)
        .reply
        .unwrap();
    assert_eq!(refused["code"], "unauthorized", "{refused}");
    svc.on_peer_gone(2);
    let late = svc.handle_request(1, true, false, &yes, &mut log).reply.unwrap();
    assert_eq!(late["code"], "no-request", "{late}");
    let ended = svc.on_wake(&mut log);
    assert!(
        ended
            .broadcasts
            .iter()
            .any(|b| b.message["request"] == *request && b.message["state"] == "withdrawn")
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    svc.shutdown(&mut log).unwrap();
}

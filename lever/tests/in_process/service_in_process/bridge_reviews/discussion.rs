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
        json!({"collaborate":true, "reuse_child":"other"}),
        json!({"collaborate":true,"context":"chosen","inherit":true}),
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

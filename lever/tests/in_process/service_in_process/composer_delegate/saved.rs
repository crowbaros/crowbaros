use super::*;

fn choice() -> Value {
    let pick = |role: &str| {
        json!({
            "role": role,
            "target": {"instance":"review-codex","model":"gpt-5.4","effort":"high"},
            "access":"commands"
        })
    };
    json!({"kind":"saved","choice":{"team":"second-look","members":[pick("researcher"), pick("reviewer")]}})
}

fn send(svc: &mut Service, log: &mut Log, thread: &str, delegate: &Value) -> Value {
    let request = json!({"op":"send","thread":thread,"text":"Check the total.","delegate":delegate});
    svc.handle_request(1, true, false, &request, log)
        .reply
        .unwrap_or_else(|| project_reply(svc, log, 1))
}

#[test]
fn a_message_with_a_team_checks_the_whole_pick_and_keeps_the_persons_limits() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path, thread, auth) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(&path).unwrap();
    let whenever = json!({"op":"set-delegation","expected":{},"delegation":{"when":"whenever-useful"}});
    assert_eq!(
        svc.handle_request(1, true, false, &whenever, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let mut pick = choice();
    for (field, wrong) in [("model", "missing"), ("instance", "missing"), ("effort", "missing")] {
        let mut old = pick.clone();
        old["choice"]["members"][1]["target"][field] = json!(wrong);
        let reply = send(&mut svc, &mut log, &thread, &old);
        assert_eq!(reply["code"], "refused", "{reply}");
        assert_eq!(turn_count(&db, &thread), 1);
    }
    for field in ["role", "continue_child", "source"] {
        let mut old = pick.clone();
        old["choice"]["members"][1][field] = json!(if field == "source" {
            "global/roles/reviewer.md"
        } else {
            "missing"
        });
        assert_eq!(send(&mut svc, &mut log, &thread, &old)["code"], "refused");
        assert_eq!(turn_count(&db, &thread), 1);
    }
    let mut incomplete = pick.clone();
    incomplete["choice"]["members"].as_array_mut().unwrap().pop();
    assert_eq!(send(&mut svc, &mut log, &thread, &incomplete)["code"], "refused");
    pick["choice"]["members"][0]["access"] = json!("parent");
    handle.take_calls();
    let sent = send(&mut svc, &mut log, &thread, &pick);
    assert_eq!(sent["reply"], "sent", "{sent}");
    let ctx = drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2).unwrap();
    let section = ctx
        .split_once("<delegation-target>")
        .unwrap()
        .1
        .split_once("</delegation-target>")
        .unwrap()
        .0;
    for expected in [
        r#""team":"second-look""#,
        r#""role":"researcher""#,
        r#""role":"reviewer""#,
        r#""access":"commands""#,
    ] {
        assert!(section.contains(expected), "{section}");
    }
    assert!(!section.contains(r#""access":"parent""#));
    let record = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert_eq!(record["turns"][1]["delegate"]["saved"], pick["choice"]);
    assert_eq!(task_count(&db), 0);
    let member = |role: &str| json!({"role":role,"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Check the total."});
    let mut call = delegate_call(&auth, "exact", json!([member("researcher"), member("reviewer")]));
    call["arguments"]["team"] = json!("second-look");
    let reply = svc
        .handle_request(2, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
    assert_eq!(reply["ok"], true, "{reply}");
    let receipt: Value = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(receipt["tasks"][0]["access"], "parent", "{receipt}");
    assert_eq!(receipt["tasks"][1]["access"], "commands", "{receipt}");
    assert_eq!(task_count(&db), 2);
    let chosen: i64 = db
        .query_row("SELECT count(*) FROM tasks WHERE person_chose", [], |r| r.get(0))
        .unwrap();
    assert_eq!(chosen, 2);
}

#[test]
fn a_substitute_role_on_the_same_model_still_needs_confirmation() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, path, thread, auth) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(path).unwrap();
    let whenever = json!({"op":"set-delegation","expected":{},"delegation":{"when":"whenever-useful"}});
    assert_eq!(
        svc.handle_request(1, true, false, &whenever, &mut log).reply.unwrap()["reply"],
        "ok"
    );
    let member = &choice()["choice"]["members"][1];
    let role = json!({"kind":"saved","choice":{"members":[member]}});
    assert_eq!(send(&mut svc, &mut log, &thread, &role)["reply"], "sent");
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2).unwrap();
    let changed = delegate_call(
        &auth,
        "changed",
        json!([{"role":"researcher","instance":"review-codex","model":"gpt-5.4","effort":"high","access":"commands","brief":"Read the table."}]),
    );
    let asked = svc.handle_request(2, false, true, &changed, &mut log);
    assert!(asked.reply.is_none(), "{:?}", asked.reply);
    let deadline = std::time::Instant::now() + LIMIT;
    loop {
        let effects = svc.on_wake(&mut log);
        assert!(effects.replies.iter().all(|reply| reply.peer_id != 2));
        if let Some(card) = effects.broadcasts.into_iter().find(|b| b.message["event"] == "request") {
            let text = card.message["detail"].as_str().unwrap();
            assert!(
                text.contains("Requested: Role reviewer") && text.contains("Role researcher"),
                "{text}"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(task_count(&db), 0);
}

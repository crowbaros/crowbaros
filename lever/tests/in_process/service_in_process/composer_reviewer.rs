use super::*;
use serde_json::Value;

fn multi_model_catalog(models: &[(&str, &str)], default: &str) -> ModelCatalog {
    ModelCatalog {
        supported: true,
        models: models
            .iter()
            .map(|(id, name)| ModelOption {
                id: (*id).into(),
                name: (*name).into(),
                provider: None,
            })
            .collect(),
        default_model: Some(default.into()),
        modes: vec!["ask-first".into(), "full-access".into()],
        efforts: Default::default(),
    }
}

fn setup_review_environment(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, PathBuf, String, String) {
    let cwd = dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path) = build_with_config(
        dir,
        full_capabilities(),
        None,
        HarnessConfig {
            id: "fake".into(),
            name: "Fake OpenCode".into(),
            kind: HarnessKind::OpenCode,
            ..fake_config()
        },
    );
    let add_reviewer = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "add-instance",
                "instance": {
                    "id": "review-codex",
                    "name": "Review Codex",
                    "kind": "codex",
                    "program": "/bin/true"
                }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(add_reviewer["reply"], "instance", "{add_reviewer}");

    let read_reviewer = json!({"op":"models","instance":"review-codex","cwd":cwd});
    assert!(
        svc.handle_request(3, true, false, &read_reviewer, &mut log)
            .reply
            .is_none()
    );
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: cwd.clone(),
            result: Ok(multi_model_catalog(
                &[("gpt-5.4", "GPT 5.4"), ("gpt-5.4-mini", "GPT 5.4 Mini")],
                "gpt-5.4",
            )),
        },
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(&cwd, "gpt-5.4"),
            result: Ok(vec![
                EffortOption {
                    id: "low".into(),
                    name: "Low".into(),
                },
                EffortOption {
                    id: "high".into(),
                    name: "High".into(),
                },
            ]),
        },
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(&cwd, "gpt-5.4-mini"),
            result: Ok(vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }]),
        },
    ]);
    svc.on_harness_readable(&mut log);

    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Parent setup","cwd":cwd,"mode":"full-access"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "full-access");
    let (auth, _) = mcp_credentials(&handle, &thread);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);

    let targets = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"review-targets","thread":thread,"instance":"review-codex"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    (svc, handle, log, db_path, thread, auth)
}

fn drive_turn_prompt(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    thread: &str,
    turn: u64,
) -> Option<String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        for call in handle.take_calls() {
            match call {
                RecordedCall::SendPrompt {
                    thread_id,
                    turn: t,
                    context,
                    ..
                } if thread_id == thread && t == turn => return context,
                RecordedCall::SetSessionModel {
                    thread_id,
                    turn: t,
                    model,
                    ..
                } if thread_id == thread => {
                    handle.push_event(HarnessEvent::ModelSet {
                        thread_id,
                        turn: t,
                        model,
                        catalog: None,
                    });
                }
                RecordedCall::SetSessionEffort { thread_id, turn: t, .. } if thread_id == thread => {
                    handle.push_event(HarnessEvent::EffortSet { thread_id, turn: t });
                }
                RecordedCall::SetSessionMode { thread_id, turn: t, .. } if thread_id == thread => {
                    handle.push_event(HarnessEvent::ModeSet { thread_id, turn: t });
                }
                _ => {}
            }
        }
        svc.on_harness_readable(log);
        svc.on_wake(log);
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("timed out waiting for SendPrompt on {thread} turn {turn}");
}

fn delegate_call(auth: &str, key: &str, assignments: Value) -> Value {
    json!({
        "op": "mcp-call",
        "auth": auth,
        "meta_session": "main",
        "tool": "delegate",
        "arguments": {
            "key": key,
            "assignments": assignments
        }
    })
}

fn turn_count(db: &rusqlite::Connection, thread: &str) -> i64 {
    db.query_row("SELECT count(*) FROM turns WHERE thread_id = ?1", [thread], |row| {
        row.get(0)
    })
    .unwrap()
}

fn task_count(db: &rusqlite::Connection) -> i64 {
    db.query_row("SELECT count(*) FROM tasks", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn composer_reviewer_resolves_live_targets_and_refuses_bad_names_without_starting_a_turn() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path, thread, _) = setup_review_environment(&dir);
    let db = rusqlite::Connection::open(&db_path).unwrap();

    let threadless = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "review-targets",
                "cwd": cwd,
                "parent_instance": "fake",
                "parent_mode": "full-access",
                "instance": "review-codex"
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(threadless["reply"], "review-targets", "{threadless}");
    assert_eq!(threadless["targets"][0]["status"], "available", "{threadless}");

    let turns_before = turn_count(&db, &thread);
    handle.take_calls();

    for (label, reviewer) in [
        ("unknown", json!({"kind":"named","name":"missing/model/high"})),
        ("ambiguous", json!({"kind":"named","name":"review-codex"})),
        ("ambiguous-model", json!({"kind":"named","name":"review-codex/gpt-5.4"})),
        (
            "stale-model",
            json!({"kind":"exact","instance":"review-codex","model":"removed-model","effort":"high"}),
        ),
        (
            "stale-effort",
            json!({"kind":"exact","instance":"review-codex","model":"gpt-5.4-mini","effort":"low"}),
        ),
        ("file-ref", json!({"kind":"named","name":"\"/tmp/notes.md\""})),
    ] {
        let reply = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","thread":thread,"text":"Review this","reviewer":reviewer}),
                &mut log,
            )
            .reply
            .unwrap();
        assert_eq!(reply["reply"], "error", "{label}: {reply}");
        assert!(
            !reply["message"].as_str().unwrap_or_default().is_empty(),
            "{label}: {reply}"
        );
    }
    assert_eq!(turn_count(&db, &thread), turns_before);
    assert!(handle.take_calls().is_empty());

    let disabled = json!({"disabled":["review-codex"]});
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"set-delegation","expected":{},"delegation":disabled}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );
    let refused_disabled = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Review this",
                "reviewer": {"kind":"named","name":"review-codex/gpt-5.4-mini/high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(refused_disabled["code"], "refused", "{refused_disabled}");
    assert!(
        refused_disabled["message"]
            .as_str()
            .unwrap()
            .contains("delegation is off"),
        "{refused_disabled}"
    );
    assert_eq!(turn_count(&db, &thread), turns_before);

    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"set-delegation","expected":disabled,"delegation":{}}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );

    let text_with_file_ref = "@\"/tmp/notes.md\" Please check the edge cases.";
    let outcome = svc.handle_request(
        1,
        true,
        false,
        &json!({
            "op": "send",
            "thread": thread,
            "text": text_with_file_ref,
            "reviewer": {"kind":"named","name":"review-codex/gpt-5.4-mini/high"}
        }),
        &mut log,
    );
    let reply = outcome.reply.unwrap();
    assert_eq!(reply["reply"], "sent", "{reply}");
    let msg_event = outcome
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "message")
        .unwrap();
    assert_eq!(msg_event.message["text"], text_with_file_ref);
    assert_eq!(
        msg_event.message["reviewer"],
        json!({
            "instance": "review-codex",
            "name": "Review Codex",
            "model": "gpt-5.4-mini",
            "effort": "high"
        })
    );

    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let stored = resumed["turns"].as_array().unwrap().last().unwrap();
    assert_eq!(stored["message"], text_with_file_ref);
    assert_eq!(
        stored["reviewer"],
        json!({
            "instance": "review-codex",
            "name": "Review Codex",
            "model": "gpt-5.4-mini",
            "effort": "high"
        })
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn scripted_parent_delegates_exact_target_asks_before_substituting_and_keeps_parent_settings() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path, thread, auth) = setup_review_environment(&dir);
    let db = rusqlite::Connection::open(&db_path).unwrap();

    let whenever = json!({"when":"whenever-useful"});
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"set-delegation","expected":{},"delegation":whenever}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );

    let before = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let parent_instance = before["instance"].clone();
    let parent_model = before["model"].clone();
    let parent_effort = before["effort"].clone();
    let parent_mode = before["mode"].clone();

    handle.take_calls();
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Review the parser",
                "reviewer": {
                    "kind": "exact",
                    "instance": "review-codex",
                    "model": "gpt-5.4",
                    "effort": "high"
                }
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    assert_eq!(sent["turn"], 2);

    let ctx = drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2)
        .expect("prompt context should carry reviewer target");
    assert!(ctx.contains("<reviewer-target>"), "{ctx}");
    assert!(ctx.contains("review-codex"), "{ctx}");
    assert!(ctx.contains("gpt-5.4"), "{ctx}");

    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert_eq!(resumed["instance"], parent_instance);
    assert_eq!(resumed["model"], parent_model);
    assert_eq!(resumed["effort"], parent_effort);
    assert_eq!(resumed["mode"], parent_mode);

    let sub_call = delegate_call(
        &auth,
        "sub-1",
        json!([{"instance":"review-codex","model":"gpt-5.4","effort":"low","brief":"Check parser."}]),
    );
    let ask = svc.handle_request(2, false, true, &sub_call, &mut log);
    assert!(ask.reply.is_none(), "{:?}", ask.reply);
    let req = ask
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .expect("substituting reviewer must ask person first");
    assert_eq!(req.message["title"], "Replace requested reviewer", "{}", req.message);
    let detail = req.message["detail"].as_str().unwrap();
    assert!(detail.contains("Review Codex · gpt-5.4 · high"), "{detail}");
    assert!(detail.contains("review-codex · gpt-5.4 · low"), "{detail}");
    let req_id = req.message["request"].as_str().unwrap().to_owned();

    let deny = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"answer","thread":thread,"request":req_id,"answer":"no"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(deny["reply"], "ok", "{deny}");
    let refused_sub = project_reply(&mut svc, &mut log, 2);
    assert_eq!(refused_sub["ok"], false, "{refused_sub}");
    assert_eq!(task_count(&db), 0);

    let group_call = delegate_call(
        &auth,
        "group-1",
        json!([
            {"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"One."},
            {"instance":"review-codex","model":"gpt-5.4-mini","effort":"high","brief":"Two."}
        ]),
    );
    let ask_group = svc.handle_request(3, false, true, &group_call, &mut log);
    assert!(ask_group.reply.is_none(), "{:?}", ask_group.reply);
    let group_req = ask_group
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .expect("expanding to a group must ask person first");
    assert_eq!(group_req.message["title"], "Replace requested reviewer");
    let group_req_id = group_req.message["request"].as_str().unwrap().to_owned();
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"answer","thread":thread,"request":group_req_id,"answer":"no"}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );
    let refused_group = project_reply(&mut svc, &mut log, 3);
    assert_eq!(refused_group["ok"], false, "{refused_group}");
    assert_eq!(task_count(&db), 0);

    let exact_call = delegate_call(
        &auth,
        "exact-1",
        json!([{"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Review parser edge cases."}]),
    );
    let exact = svc.handle_request(4, false, true, &exact_call, &mut log);
    let exact_reply = exact.reply.unwrap_or_else(|| project_reply(&mut svc, &mut log, 4));
    assert_eq!(exact_reply["ok"], true, "{exact_reply}");
    let receipt: Value = serde_json::from_str(exact_reply["text"].as_str().unwrap()).unwrap();
    let task_id = receipt["task"].as_str().expect("single assignment receipt");
    assert!(receipt["child"].as_str().is_some(), "{receipt}");
    assert_eq!(task_count(&db), 1);

    let after = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let turn2_tasks = after["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["turn"] == 2)
        .unwrap()["tasks"]
        .as_array()
        .unwrap();
    assert_eq!(turn2_tasks.len(), 1);
    assert_eq!(turn2_tasks[0]["id"], task_id);
    assert_eq!(turn2_tasks[0]["instance"], "review-codex");
    assert_eq!(turn2_tasks[0]["model"], "gpt-5.4");
    assert_eq!(turn2_tasks[0]["effort"], "high");
    assert_eq!(after["instance"], parent_instance);
    assert_eq!(after["model"], parent_model);
    assert_eq!(after["effort"], parent_effort);
    assert_eq!(after["mode"], parent_mode);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn composer_reviewer_enforces_delegation_setting_access_limit_folder_limit_and_capacity() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path, thread, auth) = setup_review_environment(&dir);
    let db = rusqlite::Connection::open(&db_path).unwrap();

    let ask_mode = json!({"when":"ask-before-delegating"});
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"set-delegation","expected":{},"delegation":ask_mode}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );
    handle.take_calls();
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Review under ask-before-delegating",
                "reviewer": {"kind":"exact","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2);

    let exact_call = delegate_call(
        &auth,
        "ask-check",
        json!([{"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Check diff."}]),
    );
    let ask = svc.handle_request(2, false, true, &exact_call, &mut log);
    assert!(ask.reply.is_none(), "Ask before delegating must still confirm");
    let req = ask
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .expect("confirmation request expected");
    assert_eq!(req.message["title"], "delegate");
    let req_id = req.message["request"].as_str().unwrap().to_owned();
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"answer","thread":thread,"request":req_id,"answer":"no"}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );
    let declined = project_reply(&mut svc, &mut log, 2);
    assert_eq!(declined["ok"], false, "{declined}");
    assert_eq!(task_count(&db), 0);
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);

    let narrow = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Narrow parent","cwd":cwd,"mode":"ask-first"}),
            &mut log,
        )
        .reply
        .unwrap();
    let narrow_thread = narrow["thread"].as_str().unwrap().to_owned();
    drive_init_and_session(&mut svc, &handle, &mut log, &narrow_thread, "narrow", "ask-first");
    finish_turn(&mut svc, &handle, &mut log, &narrow_thread, 1);

    let refused_access = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": narrow_thread,
                "text": "Review from narrow parent",
                "reviewer": {"kind":"exact","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(refused_access["code"], "refused", "{refused_access}");
    assert_eq!(turn_count(&db, &narrow_thread), 1);

    let restrict = json!([{"folder": cwd, "allowed": []}]);
    let set_limit = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"set-project-delegation","expected":[],"projects":restrict}),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(set_limit["reply"], "ok", "{set_limit}");
    let turns_before_limit = turn_count(&db, &thread);
    let refused_folder = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Review blocked by folder limit",
                "reviewer": {"kind":"exact","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(refused_folder["code"], "refused", "{refused_folder}");
    assert_eq!(turn_count(&db, &thread), turns_before_limit);

    let clear_limit = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"set-project-delegation","expected":restrict,"projects":[]}),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(clear_limit["reply"], "ok", "{clear_limit}");

    db.execute(
        "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,created_at,delivery,folder_id)
         VALUES ('cap-group',?1,2,'cap','hash',10,'collecting',?2)",
        (&thread, folder_identity(&dir.0)),
    )
    .unwrap();
    for i in 0..3 {
        let child_id = format!("cap-child-{i}");
        db.execute(
            "INSERT INTO threads (id,title,cwd,created_at,updated_at) VALUES (?1,'Busy',?2,10,10)",
            (&child_id, &cwd),
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES (?1,1,'Busy','working',10)",
            [&child_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO tasks (id,group_id,position,instance,model,effort,cwd,access,state,created_at,child_thread,child_turn)
             VALUES (?1,'cap-group',?2,'review-codex','gpt-5.4','high',?3,'read-only+never','working',10,?4,1)",
            rusqlite::params![format!("cap-task-{i}"), i, &cwd, &child_id],
        )
        .unwrap();
    }
    let refused_cap = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Review at capacity",
                "reviewer": {"kind":"exact","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(refused_cap["code"], "refused", "{refused_cap}");
    assert_eq!(turn_count(&db, &thread), turns_before_limit);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn composer_reviewer_persists_across_retry_stop_and_lever_restart_with_one_delivery() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path, thread, auth) = setup_review_environment(&dir);

    let whenever = json!({"when":"whenever-useful"});
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"set-delegation","expected":{},"delegation":whenever}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );

    handle.take_calls();
    let send = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Review persistence",
                "reviewer": {"kind":"exact","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(send["reply"], "sent", "{send}");
    assert_eq!(send["turn"], 2);
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2);

    let call = delegate_call(
        &auth,
        "retry-key",
        json!([{"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Inspect diff."}]),
    );
    let first_reply = svc
        .handle_request(2, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
    assert_eq!(first_reply["ok"], true, "{first_reply}");
    let first_receipt: Value = serde_json::from_str(first_reply["text"].as_str().unwrap()).unwrap();

    let retry_reply = svc
        .handle_request(3, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 3));
    assert_eq!(retry_reply["ok"], true, "{retry_reply}");
    let retry_receipt: Value = serde_json::from_str(retry_reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(first_receipt, retry_receipt);

    let stop = svc
        .handle_request(1, true, false, &json!({"op":"stop","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert_eq!(stop["reply"], "ok", "{stop}");
    svc.shutdown(&mut log).unwrap();

    let reopened_store = Store::open(&db_path, unix_now()).unwrap();
    let restarted_handle = FakeHarnessHandle::new(full_capabilities());
    let mut restarted = Service::new(
        reopened_store,
        Some(HarnessConfig {
            id: "fake".into(),
            name: "Fake OpenCode".into(),
            kind: HarnessKind::OpenCode,
            ..fake_config()
        }),
        Box::new(restarted_handle.factory()),
        None,
        None,
        dir.0.join("tool.sock"),
        DEFAULT_IDLE_TIMEOUT,
        DEFAULT_STOP_TIMEOUT,
        DEFAULT_WAKE_QUIET,
        DEFAULT_DISCOVERY_DEBOUNCE,
    );

    let resumed = restarted
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let turns = resumed["turns"].as_array().unwrap();
    let turn2 = turns.iter().find(|t| t["turn"] == 2).expect("turn 2 persisted");
    assert_eq!(
        turn2["reviewer"],
        json!({
            "instance": "review-codex",
            "name": "Review Codex",
            "model": "gpt-5.4",
            "effort": "high"
        })
    );
    let tasks = turn2["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1, "retry with same key must keep one task");
    assert_eq!(tasks[0]["id"], first_receipt["task"]);
    assert_eq!(tasks[0]["instance"], "review-codex");
    assert_eq!(tasks[0]["model"], "gpt-5.4");
    assert_eq!(tasks[0]["effort"], "high");
    assert_eq!(tasks[0]["child"]["thread"], first_receipt["child"]);

    let db = rusqlite::Connection::open(&db_path).unwrap();
    assert_eq!(task_count(&db), 1);
    let deliveries: i64 = db
        .query_row(
            "SELECT count(*) FROM turns WHERE thread_id = ?1 AND origin = 'task-result'",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert!(deliveries <= 1, "at most one delivery across retry, stop, and restart");
    restarted.shutdown(&mut log).unwrap();
}

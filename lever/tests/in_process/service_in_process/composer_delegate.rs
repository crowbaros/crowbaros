mod saved;

use super::*;
use serde_json::Value;

fn multi_model_catalog(models: &[(&str, &str)], default: &str) -> ModelCatalog {
    ModelCatalog {
        supported: true,
        models: models
            .iter()
            .map(|(id, name)| ModelOption {
                auto_unavailable: false,
                id: (*id).into(),
                name: (*name).into(),
                provider: None,
            })
            .collect(),
        default_model: Some(default.into()),
        modes: vec!["ask-first".into(), "full-access".into()],
        forbidden: Vec::new(),
        access_source: None,
        requires_mode: false,
        efforts: Default::default(),
        switches: Default::default(),
    }
}

fn delegate_catalog() -> ModelCatalog {
    multi_model_catalog(&[("gpt-5.4", "GPT 5.4"), ("gpt-5.4-mini", "GPT 5.4 Mini")], "gpt-5.4")
}

pub(super) fn add_delegate_instance(svc: &mut Service, handle: &FakeHarnessHandle, log: &mut Log, cwd: &str) {
    let add_delegate_instance = svc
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
            log,
        )
        .reply
        .unwrap();
    assert_eq!(add_delegate_instance["reply"], "instance", "{add_delegate_instance}");

    let read_delegate_instance = json!({"op":"models","instance":"review-codex","cwd":cwd});
    assert!(
        svc.handle_request(3, true, false, &read_delegate_instance, log)
            .reply
            .is_none()
    );
    handle.push_events([
        HarnessEvent::Initialized,
        HarnessEvent::ModelsProbed {
            cwd: cwd.to_string(),
            result: Ok(delegate_catalog()),
        },
        HarnessEvent::EffortsProbed {
            target: EffortTarget::new(cwd, "gpt-5.4"),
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
            target: EffortTarget::new(cwd, "gpt-5.4-mini"),
            result: Ok(vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }]),
        },
    ]);
    svc.on_harness_readable(log);
}

fn setup_delegate_environment(dir: &TempDir) -> (Service, FakeHarnessHandle, Log, PathBuf, String, String) {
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
    add_delegate_instance(&mut svc, &handle, &mut log, &cwd);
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
            &json!({"op":"delegate-targets","thread":thread,"instance":"review-codex"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(targets["targets"][0]["status"], "available", "{targets}");
    (svc, handle, log, db_path, thread, auth)
}

pub(super) fn drive_turn_prompt(
    svc: &mut Service,
    handle: &FakeHarnessHandle,
    log: &mut Log,
    thread: &str,
    turn: u64,
) -> Option<String> {
    let deadline = std::time::Instant::now() + LIMIT;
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
fn a_read_only_child_works_on_under_any_known_mode_and_stops_under_one_lever_cannot_read() {
    for (mode, stops) in [("ask-first", false), ("plan", false), ("custom", true)] {
        let dir = TempDir::new();
        let (mut svc, handle, mut log, db_path, thread, _) = setup_delegate_environment(&dir);
        let request = json!({"op":"delegate","thread":thread,"turn":1,"key":"one","assignments":[
            {"instance":"review-codex","model":"gpt-5.4","effort":"high",
             "brief":"Check the diff.","access":"commands"}]});
        let given = svc
            .handle_request(1, true, false, &request, &mut log)
            .reply
            .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
        assert_eq!(given["reply"], "delegated", "{given}");
        handle.push_event(HarnessEvent::CatalogUpdated {
            thread_id: thread.clone(),
            catalog: None,
            current_model: None,
            current_mode: Some(mode.into()),
            effort_changed: false,
        });
        svc.on_harness_readable(&mut log);
        let db = rusqlite::Connection::open(&db_path).unwrap();
        let state: String = db
            .query_row(
                "SELECT coalesce(stop_scope,state) FROM tasks WHERE id=?1",
                [given["tasks"][0]["task"].as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state != "working", stops, "{mode} {state}");
        svc.shutdown(&mut log).unwrap();
    }
}

#[test]
fn composer_delegate_resolves_live_targets_and_refuses_bad_names_without_starting_a_turn() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path, thread, _) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(&db_path).unwrap();

    let threadless = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "delegate-targets",
                "cwd": cwd,
                "parent_instance": "fake",
                "parent_mode": "full-access",
                "instance": "review-codex"
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(threadless["reply"], "delegate-targets", "{threadless}");

    let default_folder_targets = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "delegate-targets",
                "parent_instance": "fake",
                "parent_mode": "full-access"
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(
        default_folder_targets["reply"], "delegate-targets",
        "{default_folder_targets}"
    );
    assert_eq!(default_folder_targets["thread"], "");
    assert_eq!(threadless["targets"][0]["status"], "available", "{threadless}");
    assert_eq!(threadless["targets"][0]["read_only"]["access"], json!(["commands"]));

    let turns_before = turn_count(&db, &thread);
    handle.take_calls();

    for (label, delegate) in [
        ("unknown", json!({"kind":"named","name":"missing/model/high"})),
        ("ambiguous", json!({"kind":"named","name":"review-codex"})),
        ("ambiguous-model", json!({"kind":"named","name":"review-codex/gpt-5.4"})),
        (
            "stale-access",
            json!({"kind":"exact","access":"files-only","instance":"review-codex","model":"gpt-5.4","effort":"high"}),
        ),
        (
            "stale-model",
            json!({"kind":"exact","access":"commands","instance":"review-codex","model":"removed-model","effort":"high"}),
        ),
        (
            "stale-effort",
            json!({"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4-mini","effort":"low"}),
        ),
        ("file-ref", json!({"kind":"named","name":"\"/tmp/notes.md\""})),
    ] {
        let reply = svc
            .handle_request(
                1,
                true,
                false,
                &json!({"op":"send","thread":thread,"text":"Review this","delegate":delegate}),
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
                "delegate": {"kind":"named","name":"review-codex/gpt-5.4-mini/high"}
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
            "delegate": {"kind":"named","name":"review-codex/gpt-5.4-mini/high"}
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
        msg_event.message["delegate"],
        json!({
            "instance": "review-codex",
            "name": "Review Codex",
            "access": "parent",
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
        stored["delegate"],
        json!({
            "instance": "review-codex",
            "name": "Review Codex",
            "access": "parent",
            "model": "gpt-5.4-mini",
            "effort": "high"
        })
    );
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn scripted_parent_delegates_exact_target_asks_before_substituting_and_keeps_parent_settings() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path, thread, auth) = setup_delegate_environment(&dir);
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
                "delegate": {
                    "kind": "exact",
                    "access": "commands",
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
    assert!(ctx.contains("<delegation-target>"), "{ctx}");
    assert!(ctx.contains("review-codex"), "{ctx}");
    assert!(ctx.contains("gpt-5.4"), "{ctx}");
    assert!(ctx.contains("\"access\":\"commands\""), "{ctx}");

    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    assert_eq!(resumed["instance"], parent_instance);
    assert_eq!(resumed["model"], parent_model);
    assert_eq!(resumed["effort"], parent_effort);
    assert_eq!(resumed["mode"], parent_mode);
    assert_eq!(resumed["turns"][1]["delegate"]["access"], "commands");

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
    assert_eq!(
        req.message["title"], "Give this work to another thread?",
        "{}",
        req.message
    );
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
    assert_eq!(group_req.message["title"], "Give this work to 2 threads?");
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
    let task_id = receipt["tasks"][0]["task"].as_str().expect("single assignment receipt");
    assert!(receipt["tasks"][0]["child"].as_str().is_some(), "{receipt}");
    assert_eq!(task_count(&db), 1);

    let same_key_retry = svc.handle_request(5, false, true, &exact_call, &mut log);
    let same_key_reply = same_key_retry
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 5));
    assert_eq!(same_key_reply["ok"], true, "{same_key_reply}");
    let retry_receipt: Value = serde_json::from_str(same_key_reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(retry_receipt, receipt);
    assert_eq!(task_count(&db), 1);

    let second_call = delegate_call(
        &auth,
        "exact-2",
        json!([{"instance":"review-codex","model":"gpt-5.4","effort":"high","brief":"Second review pass."}]),
    );
    let widen_second = svc.handle_request(6, false, true, &second_call, &mut log);
    assert!(
        widen_second.reply.is_none(),
        "a second delegate call with a new key on the same turn must ask first"
    );
    let widen_req = widen_second
        .broadcasts
        .iter()
        .find(|b| b.message["event"] == "request")
        .expect("confirmation request expected for second assignment on the same turn");
    assert_eq!(widen_req.message["title"], "Give this work to another thread?");
    assert!(
        widen_req.message["detail"]
            .as_str()
            .is_some_and(|d| d.contains("additional assignment")),
        "{}",
        widen_req.message
    );
    let widen_req_id = widen_req.message["request"].as_str().unwrap().to_owned();
    assert_eq!(
        svc.handle_request(
            1,
            true,
            false,
            &json!({"op":"answer","thread":thread,"request":widen_req_id,"answer":"no"}),
            &mut log,
        )
        .reply
        .unwrap()["reply"],
        "ok"
    );
    let refused_second = project_reply(&mut svc, &mut log, 6);
    assert_eq!(refused_second["ok"], false, "{refused_second}");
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
fn composer_delegate_enforces_delegation_setting_access_limit_folder_limit_and_capacity() {
    let dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path, thread, auth) = setup_delegate_environment(&dir);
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
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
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
    assert_eq!(req.message["title"], "Give this work to another thread?");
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
    db.execute("UPDATE threads SET mode='configured' WHERE id=?1", [&narrow_thread])
        .unwrap();

    let refused_access = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": narrow_thread,
                "text": "Review from narrow parent",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(refused_access["code"], "refused", "{refused_access}");
    assert_eq!(turn_count(&db, &narrow_thread), 1);

    db.execute("UPDATE threads SET mode='ask-first' WHERE id=?1", [&narrow_thread])
        .unwrap();
    let named = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": narrow_thread,
                "text": "Review from narrow parent",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(named["reply"], "sent", "{named}");

    let turns_before = turn_count(&db, &thread);
    let refused_thread_caller = svc
        .handle_thread_request(
            9,
            false,
            &thread,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Non-person reviewer attempt",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(refused_thread_caller["code"], "unauthorized", "{refused_thread_caller}");
    assert_eq!(
        refused_thread_caller["message"],
        "Only the person can name a delegate target on a message."
    );
    assert_eq!(turn_count(&db, &thread), turns_before);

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
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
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
            "INSERT INTO threads (id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at) VALUES (?1,'fake','Fake','ask-first','Busy',?2,10,10)",
            (&child_id, &cwd),
        )
        .unwrap();
        db.execute(
            "INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES (?1,1,'Busy','working',10)",
            [&child_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO tasks (id,at,seq,person_chose,group_id,position,instance,model,effort,cwd,access,limited_to,state,created_at,child_thread,child_turn)
             VALUES (?1,0,1,0,'cap-group',?2,'review-codex','gpt-5.4','high',?3,'read-only+never','commands','working',10,?4,1)",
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
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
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
fn composer_delegate_persists_across_retry_stop_and_lever_restart_with_one_delivery() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path, thread, auth) = setup_delegate_environment(&dir);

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

    let cwd = dir.0.to_str().unwrap().to_owned();
    let draft_key = "0123456789abcdef0123456789abcdef";
    let draft_send = svc
        .handle_request(
            1,
            false,
            false,
            &json!({
                "op": "send",
                "draft_key": draft_key,
                "cwd": cwd,
                "mode": "full-access",
                "text": "First message with draft key",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(draft_send["reply"], "sent", "{draft_send}");
    let draft_thread = draft_send["thread"].as_str().unwrap().to_owned();
    let dup_draft = svc
        .handle_request(
            1,
            false,
            false,
            &json!({
                "op": "send",
                "draft_key": draft_key,
                "cwd": cwd,
                "mode": "full-access",
                "text": "First message with draft key",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(dup_draft["code"], "refused", "{dup_draft}");
    drive_init_and_session(&mut svc, &handle, &mut log, &draft_thread, "draft-1", "full-access");
    finish_turn(&mut svc, &handle, &mut log, &draft_thread, 1);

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
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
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
    let child_thread = first_receipt["tasks"][0]["child"].as_str().unwrap().to_owned();

    let retry_reply = svc
        .handle_request(3, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 3));
    assert_eq!(retry_reply["ok"], true, "{retry_reply}");
    let retry_receipt: Value = serde_json::from_str(retry_reply["text"].as_str().unwrap()).unwrap();
    assert_eq!(first_receipt, retry_receipt);

    drive_init_and_session(&mut svc, &handle, &mut log, &child_thread, "child-1", "read-only+never");
    finish_turn(&mut svc, &handle, &mut log, &child_thread, 1);

    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for task-result delivery"
        );
        let effects = svc.on_wake(&mut log);
        if effects
            .broadcasts
            .iter()
            .any(|b| b.thread_id == thread && b.message["event"] == "message" && b.message["origin"] == "task-result")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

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
    let _ = restarted.on_wake(&mut log);

    let resumed = restarted
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let turns = resumed["turns"].as_array().unwrap();
    let turn2 = turns.iter().find(|t| t["turn"] == 2).expect("turn 2 persisted");
    assert_eq!(
        turn2["delegate"],
        json!({
            "instance": "review-codex",
            "name": "Review Codex",
            "access": "commands",
            "model": "gpt-5.4",
            "effort": "high"
        })
    );
    let tasks = turn2["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1, "retry with same key must keep one task");
    assert_eq!(tasks[0]["id"], first_receipt["tasks"][0]["task"]);
    assert_eq!(tasks[0]["instance"], "review-codex");
    assert_eq!(tasks[0]["model"], "gpt-5.4");
    assert_eq!(tasks[0]["effort"], "high");
    assert_eq!(tasks[0]["child"]["thread"], first_receipt["tasks"][0]["child"]);

    let db = rusqlite::Connection::open(&db_path).unwrap();
    assert_eq!(task_count(&db), 1);
    let deliveries: i64 = db
        .query_row(
            "SELECT count(*) FROM turns WHERE thread_id = ?1 AND origin = 'task-result'",
            [&thread],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(deliveries, 1, "exactly one delivery across retry, stop, and restart");
    restarted.shutdown(&mut log).unwrap();
}

fn queued_reply(svc: &mut Service, log: &mut Log, peer_id: u64) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let effects = svc.on_wake(log);
        if let Some(reply) = effects.replies.into_iter().find(|r| r.peer_id == peer_id) {
            return reply.message;
        }
        assert!(std::time::Instant::now() < deadline, "missing reply for peer {peer_id}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn queued_delegate_drains_with_project_delegation_rules_and_drops_when_disallowed() {
    let dir = TempDir::new();
    let other_dir = TempDir::new();
    let cwd = dir.0.to_str().unwrap().to_owned();
    let other_cwd = other_dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path, thread, _auth) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(&db_path).unwrap();

    let unrelated_rule = json!([{"folder": other_cwd, "allowed": ["fake"]}]);
    let set_rule = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"set-project-delegation","expected":[],"projects":unrelated_rule}),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(set_rule["reply"], "ok", "{set_rule}");

    handle.take_calls();
    let busy_turn = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Hold thread busy"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(busy_turn["reply"], "sent", "{busy_turn}");
    assert_eq!(busy_turn["turn"], 2);
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2);

    let queued = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Queued review after busy turn",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| queued_reply(&mut svc, &mut log, 1));
    assert_eq!(queued["reply"], "queued", "{queued}");

    handle.take_calls();
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut context = None;
    while context.is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "queued reviewer message was not drained into turn 3"
        );
        let _ = svc.on_wake(&mut log);
        context = handle.calls().into_iter().find_map(|c| match c {
            RecordedCall::SendPrompt {
                thread_id,
                turn,
                context,
                ..
            } if thread_id == thread && turn == 3 => context,
            _ => None,
        });
        if context.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let ctx = context.unwrap();
    assert!(ctx.contains("<delegation-target>"), "{ctx}");
    assert!(ctx.contains("review-codex"), "{ctx}");

    let resumed = svc
        .handle_request(1, true, false, &json!({"op":"resume","thread":thread}), &mut log)
        .reply
        .unwrap();
    let turn3 = resumed["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["turn"] == 3)
        .expect("turn 3 persisted");
    assert_eq!(turn3["delegate"]["instance"], "review-codex");
    assert_eq!(turn3["delegate"]["access"], "commands");

    let queued_blocked = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Queued review that becomes disallowed",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| queued_reply(&mut svc, &mut log, 1));
    assert_eq!(queued_blocked["reply"], "queued", "{queued_blocked}");

    let block_cwd = json!([{"folder": cwd, "allowed": []}]);
    let set_block = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"set-project-delegation","expected":unrelated_rule,"projects":block_cwd}),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(set_block["reply"], "ok", "{set_block}");

    finish_turn(&mut svc, &handle, &mut log, &thread, 3);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "disallowed queued reviewer was not dropped"
        );
        let effects = svc.on_wake(&mut log);
        if effects
            .broadcasts
            .iter()
            .any(|b| b.thread_id == thread && b.message["event"] == "queued" && b.message["state"] == "dropped")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(turn_count(&db, &thread), 3);
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn retryable_delegate_drain_defers_with_backoff_instead_of_spinning() {
    let dir = TempDir::new();
    let other_dir = TempDir::new();
    let other_cwd = other_dir.0.to_str().unwrap().to_owned();
    let (mut svc, handle, mut log, db_path, thread, _auth) = setup_delegate_environment(&dir);
    let db = rusqlite::Connection::open(&db_path).unwrap();

    let unrelated_rule = json!([{"folder": other_cwd, "allowed": ["fake"]}]);
    let set_rule = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"set-project-delegation","expected":[],"projects":unrelated_rule}),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 1));
    assert_eq!(set_rule["reply"], "ok", "{set_rule}");

    handle.take_calls();
    let busy_turn = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","thread":thread,"text":"Busy turn"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(busy_turn["reply"], "sent", "{busy_turn}");
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2);

    let queued = svc
        .handle_request(
            1,
            true,
            false,
            &json!({
                "op": "send",
                "thread": thread,
                "text": "Retryable queued review",
                "delegate": {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
            }),
            &mut log,
        )
        .reply
        .unwrap_or_else(|| queued_reply(&mut svc, &mut log, 1));
    assert_eq!(queued["reply"], "queued", "{queued}");

    db.execute_batch(
        "CREATE TRIGGER deny_turn_insert BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    let baseline_fds = svc.wait_poll_fds().len();
    finish_turn(&mut svc, &handle, &mut log, &thread, 2);
    assert_eq!(
        svc.wait_poll_fds().len(),
        baseline_fds + 1,
        "DrainDelegate project check should be in flight"
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        assert!(std::time::Instant::now() < deadline, "DrainDelegate never completed");
        let _ = svc.on_wake(&mut log);
        if svc.wait_poll_fds().len() == baseline_fds {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        svc.wait_poll_fds().len(),
        baseline_fds,
        "retryable Drain::Delegate must not immediately spawn another DrainDelegate"
    );
    let timeout = svc.poll_timeout_ms();
    assert!(
        (1..=250).contains(&timeout),
        "expected UNSAVED_RETRY backoff timeout, got {timeout}"
    );
    assert_eq!(turn_count(&db, &thread), 2);

    db.execute_batch("DROP TRIGGER deny_turn_insert;").unwrap();
    let _ = svc.on_wake(&mut log);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while turn_count(&db, &thread) < 3 {
        assert!(
            std::time::Instant::now() < deadline,
            "queued review did not drain after trigger cleared"
        );
        let _ = svc.on_wake(&mut log);
        std::thread::sleep(Duration::from_millis(5));
    }
    svc.shutdown(&mut log).unwrap();
}

#[test]
fn sending_a_message_again_asks_for_the_same_delegate_after_checking_it_afresh() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, _, thread, _) = setup_delegate_environment(&dir);
    let delegate =
        json!({"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"});
    let ask = |svc: &mut Service, log: &mut Log, request: &Value| {
        let outcome = svc.handle_request(1, true, false, request, log);
        outcome.reply.unwrap_or_else(|| project_reply(svc, log, 1))
    };
    let send = json!({"op":"send","thread":thread,"text":"Check the parser","delegate":delegate});
    assert_eq!(ask(&mut svc, &mut log, &send)["turn"], 2);
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed("Session ended".into()),
    });
    svc.on_harness_readable(&mut log);
    let retry = |turn: u64| json!({"op":"send","thread":thread,"text":"","retry":{"turn":turn}});
    let again = ask(&mut svc, &mut log, &retry(2));
    assert_eq!(
        (&again["reply"], &again["turn"]),
        (&json!("sent"), &json!(3)),
        "{again}"
    );
    let record = ask(&mut svc, &mut log, &json!({"op":"resume","thread":thread}));
    let turns = record["turns"].as_array().unwrap();
    assert_eq!(turns[2]["message"], "Check the parser");
    assert_eq!(turns[2]["delegate"], turns[1]["delegate"]);
    assert_eq!(turns[2]["delegate"]["instance"], "review-codex", "{record}");
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 3,
        outcome: TurnOutcome::Failed("Session ended".into()),
    });
    svc.on_harness_readable(&mut log);
    let off = json!({"op":"remove-instance","id":"review-codex"});
    let removed = ask(&mut svc, &mut log, &off);
    assert_ne!(removed["reply"], "error", "{removed}");
    let refused = ask(&mut svc, &mut log, &retry(3));
    assert_eq!(refused["reply"], "error", "{refused}");
}

struct Parent {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    db: rusqlite::Connection,
    thread: String,
    auth: String,
}

fn target(model: &str) -> Value {
    json!([{"instance":"review-codex","model":model,"effort":"high","brief":"Check the parser.","access":"commands"}])
}

fn replacing(receipt: &Value, mut assignments: Value) -> Value {
    assignments[0]["replaces_task"] = receipt["tasks"][0]["task"].clone();
    assignments
}

impl Parent {
    fn new(dir: &TempDir) -> Self {
        let (svc, handle, log, db_path, thread, auth) = setup_delegate_environment(dir);
        Self {
            svc,
            handle,
            log,
            db: rusqlite::Connection::open(db_path).unwrap(),
            thread,
            auth,
        }
    }

    fn ask(&mut self, request: &Value) -> Value {
        let outcome = self.svc.handle_request(1, true, false, request, &mut self.log);
        outcome
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 1))
    }

    fn begins(&mut self, turn: u64, delegate: Option<&str>) {
        let mut send = json!({"op":"send","thread":self.thread,"text":"Review the parser"});
        if let Some(model) = delegate {
            send["delegate"] =
                json!({"kind":"exact","access":"commands","instance":"review-codex","model":model,"effort":"high"});
        }
        let sent = self.ask(&send);
        assert_eq!(sent["turn"], turn, "{sent}");
        self.prompted(turn);
    }

    fn prompted(&mut self, turn: u64) {
        let thread = self.thread.clone();
        drive_turn_prompt(&mut self.svc, &self.handle, &mut self.log, &thread, turn);
    }

    fn gives(&mut self, key: &str, assignments: Value) -> Value {
        let call = delegate_call(&self.auth, key, assignments);
        let outcome = self.svc.handle_request(2, false, true, &call, &mut self.log);
        let reply = outcome
            .reply
            .unwrap_or_else(|| project_reply(&mut self.svc, &mut self.log, 2));
        assert_eq!(reply["ok"], true, "{key}: {reply}");
        serde_json::from_str(reply["text"].as_str().unwrap()).unwrap()
    }

    fn must_ask(&mut self, key: &str, assignments: Value, answer: &str) -> Value {
        let call = delegate_call(&self.auth, key, assignments);
        self.asks_for(key, &call, answer).1
    }

    fn asks_for(&mut self, key: &str, call: &Value, answer: &str) -> (String, Value) {
        let before = task_count(&self.db);
        let ask = self.svc.handle_request(2, false, true, call, &mut self.log);
        assert!(ask.reply.is_none(), "{key}: {:?}", ask.reply);
        let card = &ask
            .broadcasts
            .iter()
            .find(|b| b.message["event"] == "request")
            .unwrap()
            .message;
        let title = card["title"].as_str().unwrap();
        assert!(title.starts_with("Give this work to "), "{key}: {card}");
        let detail = card["detail"].as_str().unwrap().to_owned();
        assert!(
            detail.starts_with("Requested: Review Codex · gpt-5.4 · high\nProposed: "),
            "{key}: {detail}"
        );
        let request = card["request"].clone();
        let answered = self.ask(&json!({"op":"answer","thread":self.thread,"request":request,"answer":answer}));
        assert_eq!(answered["reply"], "ok", "{answered}");
        let reply = project_reply(&mut self.svc, &mut self.log, 2);
        assert_eq!(reply["ok"], answer == "once", "{key}: {reply}");
        assert_eq!(task_count(&self.db), before + i64::from(answer == "once"));
        let receipt = serde_json::from_str(reply["text"].as_str().unwrap()).unwrap_or_default();
        (detail, receipt)
    }

    fn card(&mut self, key: &str, assignments: Value) -> (String, Value) {
        let call = delegate_call(&self.auth, key, assignments);
        let asked = self.svc.handle_request(2, false, true, &call, &mut self.log);
        assert!(asked.reply.is_none(), "{key}: {:?}", asked.reply);
        let mut events = asked.broadcasts.iter().map(|event| &event.message);
        let card = events.find(|event| event["event"] == "request").unwrap();
        (card["title"].as_str().unwrap().to_owned(), card["request"].clone())
    }

    fn answers(&mut self, request: &Value, answer: &str) -> Value {
        let answered = self.ask(&json!({"op":"answer","thread":self.thread,"request":request,"answer":answer}));
        assert_eq!(answered["reply"], "ok", "{answered}");
        project_reply(&mut self.svc, &mut self.log, 2)
    }

    fn ends(&mut self, turn: u64) {
        let thread = self.thread.clone();
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &thread, turn);
    }

    fn child_works(&mut self, receipt: &Value) -> Option<String> {
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        let effort = EffortSelector {
            current: "high".into(),
            options: vec![EffortOption {
                id: "high".into(),
                name: "High".into(),
            }],
        };
        let session = format!("session-{child}");
        self.handle.set_session_mode(&session, "read-only+never");
        self.handle.set_session_effort(&session, effort);
        drive_harness_start(&mut self.svc, &mut self.log, child);
        self.handle.push_events([
            HarnessEvent::Initialized,
            HarnessEvent::SessionReady {
                thread_id: child.into(),
                session_id: session,
                afresh: false,
                catalog: Some(delegate_catalog()),
                current_model: Some("gpt-5.4".into()),
            },
        ]);
        drive_turn_prompt(&mut self.svc, &self.handle, &mut self.log, child, 1)
    }

    fn child_exits(&mut self, receipt: &Value) {
        self.handle.mark_exited(receipt["tasks"][0]["child"].as_str().unwrap());
        self.svc.on_harness_readable(&mut self.log);
        self.svc.on_wake(&mut self.log);
        let held = "SELECT count(*) FROM task_groups WHERE delivery='held'";
        let held: i64 = self.db.query_row(held, [], |row| row.get(0)).unwrap();
        assert_eq!(held, 1);
    }

    fn child_ends(&mut self, receipt: &Value, outcome: TurnOutcome) {
        let child = receipt["tasks"][0]["child"].as_str().unwrap();
        drive_init_and_session(
            &mut self.svc,
            &self.handle,
            &mut self.log,
            child,
            &format!("session-{child}"),
            receipt["tasks"][0]["mode"].as_str().unwrap(),
        );
        self.handle.push_event(HarnessEvent::PromptFinished {
            thread_id: child.into(),
            turn: 1,
            outcome,
        });
        self.svc.on_harness_readable(&mut self.log);
    }

    fn reported(&mut self, turn: u64) -> (String, Value) {
        let thread = self.thread.clone();
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &thread, turn);
        self.prompted(turn + 1);
        let record = self.ask(&json!({"op":"resume","thread":thread}));
        let report = record["turns"].as_array().unwrap().last().unwrap();
        assert_eq!(
            (&report["turn"], &report["origin"]),
            (&json!(turn + 1), &json!("task-result"))
        );
        let message = report["message"].as_str().unwrap();
        let results: Value = serde_json::from_str(message.lines().last().unwrap()).unwrap();
        (message.to_owned(), results[0].clone())
    }

    fn chose(&self, receipt: &Value) -> bool {
        let task = receipt["tasks"][0]["task"].as_str().unwrap();
        self.db
            .query_row("SELECT person_chose FROM tasks WHERE id=?1", [task], |row| row.get(0))
            .unwrap()
    }
}

fn failed() -> TurnOutcome {
    TurnOutcome::Failed("Private failure".into())
}

#[test]
fn a_chosen_target_that_failed_is_replaced_only_with_approval_across_reports() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, Some("gpt-5.4"));
    let first = parent.gives("first", target("gpt-5.4"));
    assert!(parent.chose(&first));
    parent.child_ends(&first, failed());
    let (message, result) = parent.reported(2);
    assert_eq!(result["state"], "failed", "{result}");
    assert_eq!(result["person_chose_target"], true, "{result}");
    assert!(message.contains("ask before using another"), "{message}");
    assert!(message.contains("replaces_task"), "{message}");
    assert_eq!(result["id"], first["tasks"][0]["task"]);
    parent.must_ask("other", replacing(&first, target("gpt-5.4-mini")), "no");
    let mut mixed = replacing(&first, target("gpt-5.4"));
    mixed.as_array_mut().unwrap().push(target("gpt-5.4-mini")[0].clone());
    parent.must_ask("mixed", mixed, "no");

    let again = parent.gives("again", replacing(&first, target("gpt-5.4")));
    assert!(parent.chose(&again));
    parent.child_ends(&again, failed());
    let (_, result) = parent.reported(3);
    assert_eq!(result["id"], again["tasks"][0]["task"]);
    assert_eq!(result["person_chose_target"], true, "{result}");
    let approved = parent.must_ask("approved", replacing(&again, target("gpt-5.4-mini")), "once");
    assert!(parent.chose(&approved));
    parent.child_ends(&approved, TurnOutcome::Done);
    let (message, result) = parent.reported(4);
    assert_eq!(result["state"], "done", "{result}");
    assert!(!message.contains("ask before using another"), "{message}");
    let next = parent.gives("next", target("gpt-5.4"));
    assert!(!parent.chose(&next));
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_target_the_parent_chose_is_replaced_after_a_failure_without_a_card() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, None);
    let first = parent.gives("first", target("gpt-5.4"));
    assert!(!parent.chose(&first));
    parent.child_ends(&first, failed());
    let (message, result) = parent.reported(2);
    assert_eq!(result["person_chose_target"], false, "{result}");
    assert!(
        message.contains("another available target can take the work"),
        "{message}"
    );
    let other = parent.gives("other", target("gpt-5.4-mini"));
    assert!(!parent.chose(&other));
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_direct_request_keeps_its_target() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    let direct = json!({"op":"delegate","thread":parent.thread,"turn":1,"key":"direct",
        "assignments":target("gpt-5.4")});
    let first = parent.ask(&direct);
    assert_eq!(first["reply"], "delegated", "{first}");
    assert!(parent.chose(&first));
    assert_eq!(parent.ask(&direct), first);
    parent.child_ends(&first, failed());
    parent.prompted(2);
    parent.must_ask("other", replacing(&first, target("gpt-5.4-mini")), "no");
    let again = parent.gives("again", replacing(&first, target("gpt-5.4")));
    assert!(parent.chose(&again));
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn a_chosen_target_that_failed_is_kept_on_the_turns_before_its_report() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, Some("gpt-5.4"));
    let first = parent.gives("first", target("gpt-5.4"));
    parent.child_ends(&first, failed());
    parent.svc.on_wake(&mut parent.log);
    let thread = parent.thread.clone();
    finish_turn(&mut parent.svc, &parent.handle, &mut parent.log, &thread, 2);
    parent.begins(3, None);
    parent.must_ask("other", replacing(&first, target("gpt-5.4-mini")), "no");
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn an_approval_replaces_a_chosen_target_only_if_its_card_said_so_and_its_work_was_saved() {
    for what in ["started", "refused", "not saved", "a card about something else"] {
        let dir = TempDir::new();
        let mut parent = Parent::new(&dir);
        parent.begins(2, Some("gpt-5.4"));
        let first = parent.gives("first", target("gpt-5.4"));
        let _ = parent.child_works(&first);
        parent.ends(2);
        parent.begins(3, None);
        let unrelated = what == "a card about something else";
        if unrelated {
            let ask = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
            assert_eq!(parent.ask(&ask)["reply"], "ok");
        } else {
            parent.child_exits(&first);
        }
        if what == "not saved" {
            let refuse = "CREATE TRIGGER no_task BEFORE INSERT ON tasks BEGIN SELECT RAISE(ABORT,'full'); END";
            parent.db.execute_batch(refuse).unwrap();
        }
        let model = if what == "refused" { "missing" } else { "gpt-5.4-mini" };
        let assignments = if unrelated {
            target(model)
        } else {
            replacing(&first, target(model))
        };
        let (title, request) = parent.card("other", assignments);
        if unrelated {
            parent.child_exits(&first);
        }
        assert_eq!(title, "Give this work to another thread?", "{what}");
        let given = parent.answers(&request, "once");
        assert_eq!(given["ok"], unrelated || what == "started", "{what}: {given}");
        if unrelated {
            let receipt = serde_json::from_str(given["text"].as_str().unwrap()).unwrap();
            assert!(!parent.chose(&receipt), "{receipt}");
        }
        if what == "not saved" {
            parent.db.execute_batch("DROP TRIGGER no_task").unwrap();
        }
        parent.ends(3);
        parent.begins(4, None);
        if what == "started" {
            parent.gives("next", target("gpt-5.4-mini"));
        } else {
            parent.must_ask("next", target("gpt-5.4-mini"), "no");
        }
        parent.svc.shutdown(&mut parent.log).unwrap();
    }
}

#[test]
fn a_late_failure_from_an_earlier_turn_can_change_a_retry_on_a_mixed_card() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, Some("gpt-5.4"));
    let first = parent.gives("first", target("gpt-5.4"));
    let _ = parent.child_works(&first);
    parent.ends(2);
    parent.begins(3, None);
    let ask = json!({"op":"set-delegation","expected":{},"delegation":{"when":"ask-before-delegating"}});
    assert_eq!(parent.ask(&ask)["reply"], "ok");
    let mut mixed = target("gpt-5.4");
    mixed.as_array_mut().unwrap().push(target("gpt-5.4-mini")[0].clone());
    let (_, card) = parent.card("mixed", mixed);
    parent.child_exits(&first);
    let reply = parent.answers(&card, "once");
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(task_count(&parent.db), 1);
    parent.svc.shutdown(&mut parent.log).unwrap();
}

fn chosen_target(model: &str) -> Value {
    json!([{"instance":"review-codex","model":model,"effort":"high","brief":"Check the parser."}])
}

#[test]
fn a_target_picked_as_read_only_stays_so_until_the_person_agrees_to_more() {
    for queued in [false, true] {
        let dir = TempDir::new();
        let mut parent = Parent::new(&dir);
        let send = json!({"op":"send","thread":parent.thread,"text":"Review the parser","delegate":
            {"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}});
        let mut turn = 2;
        if queued {
            parent.begins(2, None);
            assert_eq!(parent.ask(&send)["reply"], "queued");
            parent.ends(2);
            turn = 3;
        } else {
            assert_eq!(parent.ask(&send)["reply"], "sent");
        }
        parent.prompted(turn);
        let mut more = chosen_target("gpt-5.4");
        more[0]["access"] = json!("parent");
        let (_, request) = parent.card("more", more.clone());
        assert_eq!(parent.answers(&request, "no")["ok"], false);
        let first = parent.gives("first", chosen_target("gpt-5.4"));
        assert_eq!(first["tasks"][0]["access"], "commands", "{queued} {first}");
        parent.child_ends(&first, failed());
        parent.reported(turn);
        let call = delegate_call(&parent.auth, "again", replacing(&first, more));
        let asked = parent.svc.handle_request(2, false, true, &call, &mut parent.log);
        let card = asked
            .broadcasts
            .iter()
            .find(|event| event.message["event"] == "request")
            .unwrap();
        let detail = card.message["detail"].as_str().unwrap();
        assert!(
            detail.contains(
                "Access: Full access\nCan run commands and write anywhere your account can. Network enabled. \
                 No sandbox requests.\nThis is more than you chose for it: Read-only commands"
            ),
            "{detail}"
        );
        let request = card.message["request"].clone();
        assert_eq!(parent.answers(&request, "no")["ok"], false);
        let again = parent.gives("retry", replacing(&first, chosen_target("gpt-5.4")));
        assert_eq!(again["tasks"][0]["access"], "commands", "{queued} {again}");
        parent.svc.shutdown(&mut parent.log).unwrap();
    }
}

#[test]
fn a_queued_target_whose_access_changed_is_dropped_with_the_reason() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, None);
    let send = json!({"op":"send","thread":parent.thread,"text":"Review the parser","delegate":
        {"kind":"exact","access":"parent","instance":"review-codex","model":"gpt-5.4","effort":"high"}});
    assert_eq!(parent.ask(&send)["reply"], "queued");
    parent.handle.set_session_mode("main", "ask-first");
    parent.handle.push_event(HarnessEvent::CatalogUpdated {
        thread_id: parent.thread.clone(),
        catalog: None,
        current_model: None,
        current_mode: Some("ask-first".into()),
        effort_changed: false,
    });
    parent.svc.on_harness_readable(&mut parent.log);
    parent.ends(2);
    parent.svc.on_wake(&mut parent.log);
    let record = parent.ask(&json!({"op":"resume","thread":parent.thread})).to_string();
    assert!(record.contains("This target’s access changed."), "{record}");
    assert_eq!(turn_count(&parent.db, &parent.thread), 2);
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn unavailable_auto_never_turns_into_a_read_only_delegation() {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_with_config(
        &dir,
        full_capabilities(),
        None,
        HarnessConfig {
            kind: HarnessKind::ClaudeCode,
            ..fake_config()
        },
    );
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Review","mode":"auto"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    let mut catalog = multi_model_catalog(&[("main", "Main"), ("other", "Other")], "main");
    catalog.modes.push("auto".into());
    catalog.models[1].auto_unavailable = true;
    handle.set_session_mode("main", "auto");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "main".into(),
        afresh: false,
        catalog: Some(catalog),
        current_model: Some("main".into()),
    });
    svc.on_harness_readable(&mut log);
    let (auth, _) = mcp_credentials(&handle, &thread);
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 1);
    let call = delegate_call(
        &auth,
        "check",
        json!([{"instance":"fake","model":"other","effort":"high","brief":"Review the report."}]),
    );
    let denied = svc
        .handle_request(2, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 2));
    assert_eq!(denied["ok"], false, "{denied}");
    assert!(
        denied.to_string().contains(crowbar_protocol::lever::MODEL_WITHOUT_AUTO),
        "{denied}"
    );
    let db = rusqlite::Connection::open(&db_path).unwrap();
    assert_eq!(task_count(&db), 0);
    assert!(
        !handle
            .calls()
            .iter()
            .any(|c| matches!(c, RecordedCall::SendPrompt { .. }))
    );
}

#[test]
fn a_delegate_waits_for_auto_and_returns_the_late_refusal() {
    delegate_refusal(false);
}

#[test]
fn a_delegate_rechecks_auto_when_the_harness_exits_after_accepting_it() {
    delegate_refusal(true);
}

fn delegate_refusal(retry: bool) {
    let dir = TempDir::new();
    let (mut svc, handle, mut log, db_path) = build_with_config(
        &dir,
        full_capabilities(),
        None,
        HarnessConfig {
            kind: HarnessKind::ClaudeCode,
            ..fake_config()
        },
    );
    let sent = svc
        .handle_request(
            1,
            true,
            false,
            &json!({"op":"send","text":"Review","mode":"auto"}),
            &mut log,
        )
        .reply
        .unwrap();
    assert_eq!(sent["reply"], "sent", "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_owned();
    let mut catalog = multi_model_catalog(&[("main", "Main"), ("other", "Other")], "main");
    catalog.modes.push("auto".into());
    catalog.efforts.insert(
        "other".into(),
        vec![EffortOption {
            id: "high".into(),
            name: "High".into(),
        }],
    );
    handle.set_session_mode("main", "auto");
    handle.push_event(HarnessEvent::Initialized);
    svc.on_harness_readable(&mut log);
    handle.push_event(HarnessEvent::SessionReady {
        thread_id: thread.clone(),
        session_id: "main".into(),
        afresh: false,
        catalog: Some(catalog),
        current_model: Some("main".into()),
    });
    svc.on_harness_readable(&mut log);
    let (auth, _) = mcp_credentials(&handle, &thread);
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 1);
    let call = delegate_call(
        &auth,
        "check",
        json!([{"instance":"fake","model":"other","effort":"high","brief":"Review the report."}]),
    );
    let outcome = svc.handle_request(2, false, true, &call, &mut log);
    assert!(outcome.reply.is_none(), "{:?}", outcome.reply);
    assert!(
        !outcome
            .broadcasts
            .iter()
            .any(|event| event.message["event"] == "request")
    );
    let db = rusqlite::Connection::open(db_path).unwrap();
    let reply = access_choice::refuse_start(&mut svc, &handle, &mut log, &db, 2, "other", retry);
    assert_eq!(reply["ok"], false, "{reply}");
    let replay = svc
        .handle_request(3, false, true, &call, &mut log)
        .reply
        .unwrap_or_else(|| project_reply(&mut svc, &mut log, 3));
    assert_eq!(replay, reply);
    assert_eq!(
        db.query_row("SELECT count(*) FROM tasks", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn usage_limit_named_delegate_needs_a_person_to_check_access_before_retrying() {
    use super::retry::{account_limit, at_reset};

    let dir = TempDir::new();
    let (mut svc, handle, mut log, _, thread, _) = setup_delegate_environment(&dir);
    let call = |svc: &mut Service, log: &mut Log, request: Value| {
        svc.handle_request(1, true, false, &request, log)
            .reply
            .unwrap_or_else(|| project_reply(svc, log, 1))
    };
    let sent = call(
        &mut svc,
        &mut log,
        json!({
            "op":"send","thread":thread,"text":"Review the report",
            "delegate":{"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}
        }),
    );
    assert_eq!(sent["turn"], 2, "{sent}");
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 2);
    let at = unix_now() + 3600;
    handle.push_event(HarnessEvent::PromptFinished {
        thread_id: thread.clone(),
        turn: 2,
        outcome: TurnOutcome::Failed(account_limit(Some(at))),
    });
    svc.on_harness_readable(&mut log);
    let record = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(record["turns"][1]["delegate"]["instance"], "review-codex", "{record}");
    let mut timed = at_reset(&thread, 2, at);
    timed["retry"]["repeat"] = json!(true);
    let moved = json!({"op":"send","thread":thread,"retry":{"turn":2,"repeat":true,
        "move_to":{"instance":"review-codex","model":"gpt-5.4","cwd":dir.0,"mode":"full-access"}}});
    for request in [timed, moved] {
        let response = call(&mut svc, &mut log, request);
        assert_eq!(response["code"], "refused", "{response}");
        assert_eq!(
            response["message"],
            "This message names a delegate. Choose Retry to check its folder and access again."
        );
    }
    let waits = call(&mut svc, &mut log, json!({"op":"waits","thread":thread}));
    assert_eq!(waits["waits"], json!([]));
    let retry = json!({"op":"send","thread":thread,"retry":{"turn":2,"repeat":true}});
    let response = call(&mut svc, &mut log, retry);
    assert_eq!(response["turn"], 3, "{response}");
    drive_turn_prompt(&mut svc, &handle, &mut log, &thread, 3);
    let retried = call(&mut svc, &mut log, json!({"op":"resume","thread":thread}));
    assert_eq!(retried["turns"].as_array().unwrap().len(), 3);
    assert_eq!(retried["turns"][2]["delegate"], record["turns"][1]["delegate"]);
    assert_eq!(retried["turns"][2]["message"], "Review the report");
}

#[test]
fn private_attachment_cannot_be_given_to_a_limited_delegate() {
    let dir = TempDir::new();
    let (mut svc, _, mut log, _, thread, _) = setup_delegate_environment(&dir);
    let runtime = TempDir::mounted();
    std::fs::set_permissions(&runtime.0, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    svc.set_secret_runtime_dir_for_test(runtime.0.clone());
    let message = json!({"op":"send","thread":thread,"text":"Review","secrets":{"KEY":"dummy-example"},
        "delegate":{"kind":"exact","access":"commands","instance":"review-codex","model":"gpt-5.4","effort":"high"}});
    let answer = svc.handle_request(1, true, false, &message, &mut log).reply.unwrap();
    assert_eq!(answer["code"], "refused");
    assert!(answer["message"].as_str().unwrap().contains("secret"));
    assert_eq!(std::fs::read_dir(&runtime.0).unwrap().count(), 0);
}

#[test]
fn machine_activity_shows_a_real_assignment_deadline_or_none_and_never_stops_or_replays_at_the_due_time() {
    use crowbar_protocol::lever::ActivityReport;
    for given in [None, Some("2001-06-01T18:00:00Z"), Some("9998-12-31T23:59:59Z")] {
        let dir = TempDir::new();
        let mut parent = Parent::new(&dir);
        parent.begins(2, Some("gpt-5.4"));
        let mut assignments = target("gpt-5.4");
        if let Some(due) = given {
            assignments[0]["deadline"] = json!(due);
        }
        let first = parent.gives("deadline", assignments.clone());
        let child = first["tasks"][0]["child"].as_str().unwrap();
        let context = parent.child_works(&first).expect("assignment timing");
        assert!(context.contains("elapsed"), "{context}");
        assert!(context.contains("Stop ends the turn"), "{context}");
        assert!(!context.contains("idle timeout"));
        assert!(!context.contains("compact"));
        let retry = parent.gives("deadline", assignments.clone());
        assert_eq!(retry["tasks"][0]["task"], first["tasks"][0]["task"]);
        assignments[0]["deadline"] = json!("2030-01-01T00:00:00Z");
        let changed = delegate_call(&parent.auth, "deadline", assignments);
        let refused = parent
            .svc
            .handle_request(2, false, true, &changed, &mut parent.log)
            .reply
            .unwrap();
        assert_eq!(refused["ok"], false, "{refused}");
        assert!(
            refused["text"].as_str().unwrap().contains("different task"),
            "{refused}"
        );
        assert_eq!(task_count(&parent.db), 1);
        let ActivityReport::Machine { threads, .. } =
            super::activity::read(&mut parent.svc, &mut parent.log, 13, json!({"action":"read"}))
        else {
            panic!()
        };
        let row = threads.iter().find(|t| t.thread == child).unwrap();
        assert!(row.working);
        let timing = row.timing.as_ref().unwrap();
        assert!(!timing.ended);
        assert!(timing.elapsed_seconds.is_some());
        assert_eq!(timing.deadline.as_ref().map(|d| d.due_utc.as_str()), given);
        if let Some(due) = given {
            assert!(context.contains(due), "{context}");
            assert!(context.contains("leaves work running"), "{context}");
            assert_eq!(context.contains("overdue"), due.starts_with("2001"), "{context}");
            assert_eq!(
                timing.deadline.as_ref().unwrap().seconds_until_due < 0,
                due.starts_with("2001")
            );
        } else {
            assert!(context.contains("No deadline"), "{context}");
            assert!(serde_json::to_value(timing).unwrap().get("deadline").is_none());
        }
        assert_eq!(turn_count(&parent.db, child), 1);
        assert!(task_cancellations(&parent.handle).is_empty());
        parent.svc.shutdown(&mut parent.log).unwrap();
    }
}

#[test]
fn machine_activity_rejects_ambiguous_or_impossible_due_times_before_assigning_work() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, Some("gpt-5.4"));
    for deadline in [
        json!(null),
        json!(0),
        json!(""),
        json!("tomorrow"),
        json!("2028-02-30T12:00:00Z"),
        json!("2028-02-29T12:00:00"),
        json!("2028-01-02T12:00:00Z\n"),
    ] {
        let mut assignments = target("gpt-5.4");
        assignments[0]["deadline"] = deadline.clone();
        let request = json!({"op":"delegate","thread":parent.thread,"turn":2,"key":"check","assignments":assignments});
        let response = parent.ask(&request);
        assert_eq!(response["code"], "invalid-request", "{deadline} {response}");
        assert_eq!(task_count(&parent.db), 0);
    }
    parent.svc.shutdown(&mut parent.log).unwrap();
}

#[test]
fn machine_activity_shows_a_deadline_on_the_approval_before_the_brief_can_leave() {
    let dir = TempDir::new();
    let mut parent = Parent::new(&dir);
    parent.begins(2, Some("gpt-5.4"));
    let mut choices = target("gpt-5.4-mini");
    choices[0]["deadline"] = json!("2030-06-01T18:00:00Z");
    let call = delegate_call(&parent.auth, "proposal", choices);
    let (detail, _) = parent.asks_for("proposal", &call, "no");
    assert!(detail.contains("Due in UTC (work can continue afterward)"), "{detail}");
    assert!(detail.contains("2030-06-01T18:00:00Z"), "{detail}");
    assert_eq!(task_count(&parent.db), 0);
    parent.svc.shutdown(&mut parent.log).unwrap();
}
